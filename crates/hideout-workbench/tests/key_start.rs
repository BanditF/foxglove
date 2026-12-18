//! Conversations with the user's own API key (W3-4b), driven whole through the app: window-free
//! and mock-only. A fake hub with a fake secret store answers `secrets.get` and `secrets.set`; the
//! key is a clearly fake string built here; the engine is the fake ACP agent (a pinned copy in a
//! scratch install folder), never `claude`; the machine of the local route is a recorder (no
//! server, no tool, no GPU); nothing reaches a network, a real Credential Manager, the registry,
//! LM Studio or `lms`; scratch folders are next to the test binary (never %TEMP%).
//!
//! What must hold:
//! - A key conversation reads the key from the hub for its start only, checks its shape, and the
//!   key reaches the engine's child through its environment and nowhere else: not an argument,
//!   not a page, a message, a log line, a file, a failure's words. The child also gets
//!   `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB=1`, no base address, no other key, and no parent
//!   `ANTHROPIC_*` value. The key is read again at every start.
//! - No key, an app not allowed to read it, a key that can't be read, and a saved value that is
//!   not an API key each end the start with the plan's words and Retry, and nothing is started
//!   (no child environment is even built).
//! - Gaming mode never stops a key start, never closes or relabels a key conversation, and a
//!   start on this PC is still refused; the local route's loads, locks, queue and ownership
//!   record are never touched by a key conversation, and its pages wake nothing on this PC.
//! - "Runs on" is drawn only with a usable key, defaults to This PC until Anthropic is picked
//!   once, and remembers the last pick; a conversation keeps the engine it began with; titles
//!   tell the two apart.
//! - Stop works on a key conversation, also while its key is being read.
//! - Replacing or removing the key closes idle key engines at once and a running one when its
//!   reply ends; a swap on this PC never closes a key engine.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, Once, OnceLock};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::Session;
use hideout_acp::engine::FilePin;
use hideout_acp::model::{Failure, Item, TurnEnd};
use hideout_acp::scenario::{from_transcript, Scenario, Step};
use hideout_acp::{Auth, ChildEnv, EngineEvent, EngineSpec, Lifecycle, Limits, Secret};
use hideout_workbench::conversation::Phase;
use hideout_workbench::key;
use hideout_workbench::keyroute;
use hideout_workbench::live::{Input, Setup};
use hideout_workbench::route_local::warm::{Alarm, Warm, Warmth};
use hideout_workbench::route_local::{Held, LocalRoute, LocalSpec, Machine, Ran, Readiness};
use hideout_workbench::service::{self, Engine, Service, PANEL};
use hideout_workbench::store::Store;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const WAIT: Duration = Duration::from_secs(30);
const MODEL: &str = "qwen/qwen4-35b-a3b";
const FAKE: &str = "hideout-fake-acp.exe";
const A0_S1: &str = include_str!("../../hideout-acp/tests/a0/acp-s1.jsonl");

/// A fake key of the accepted shape. Never a real one; built here, not stored in any file.
fn fake_key() -> String {
    format!("sk-ant-api03-FAKE-CANARY-{}", "zQ9_x7-Lm2".repeat(4))
}

/// The key a Replace puts in its place.
fn second_key() -> String {
    format!("sk-ant-api03-SECOND-CANARY-{}", "Rt4-w8_Kp1".repeat(4))
}

/// A key the process's own environment might hold, said by the fake parent: it must never arrive.
fn parent_key() -> String {
    format!("sk-ant-api03-PARENT-CANARY-{}", "Hh5_u3-Vb7".repeat(4))
}

/// What a test may find nowhere: the whole key, its first 8 characters and a stretch after the
/// prefix every key shares (the prefix itself is in the app's own words about the shape).
fn needles(key: &str) -> Vec<String> {
    vec![
        key.to_string(),
        key[..8].to_string(),
        key[13..25].to_string(),
    ]
}

/// The one-way figure the fake agent says of the key it got: length and FNV-1a.
fn fingerprint(key: &str) -> String {
    let h = key.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
    });
    format!("len={} fnv={h:016x}", key.len())
}

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-keystart-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// ---- A logger that keeps every line, for the canary.
static LOG: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

struct Keep;
impl log::Log for Keep {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, r: &log::Record) {
        LOG.get_or_init(Default::default)
            .lock()
            .unwrap()
            .push(format!("{} {}", r.level(), r.args()));
    }
    fn flush(&self) {}
}

fn keep_logs() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = log::set_logger(&Keep);
        log::set_max_level(log::LevelFilter::Trace);
    });
}

// ---------------------------------------------------------------------------------------------
// The machine the local route acts on: one server with the route's model and a tool that loads
// and unloads. It counts what must stay zero for a key conversation: reads, loads, locks.

struct Fake {
    models: Mutex<Vec<Value>>,
    runs: Mutex<Vec<Vec<String>>>,
    ran: Condvar,
    locks: AtomicUsize,
    lists: AtomicUsize,
    gaming: AtomicBool,
    /// True while a load waits (a wake that is still going).
    held: Mutex<bool>,
    held_cv: Condvar,
}

impl Fake {
    fn new() -> Fake {
        Fake {
            models: Mutex::new(vec![json!({"key": MODEL, "size_bytes": 21u64 << 30,
                                          "loaded_instances": []})]),
            runs: Mutex::new(vec![]),
            ran: Condvar::new(),
            locks: AtomicUsize::new(0),
            lists: AtomicUsize::new(0),
            gaming: AtomicBool::new(false),
            held: Mutex::new(false),
            held_cv: Condvar::new(),
        }
    }

    /// Holds every load until [`Fake::let_go`].
    fn hold_loads(&self) {
        *self.held.lock().unwrap() = true;
    }

    fn let_go(&self) {
        *self.held.lock().unwrap() = false;
        self.held_cv.notify_all();
    }

    fn count(&self, verb: &str) -> usize {
        self.runs
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r[0] == verb)
            .count()
    }

    /// Nothing was read, loaded or locked, by anything.
    fn assert_untouched(&self, what: &str) {
        assert!(self.runs.lock().unwrap().is_empty(), "{what}: the tool ran");
        assert_eq!(self.lists.load(Ordering::SeqCst), 0, "{what}: a list read");
        assert_eq!(self.locks.load(Ordering::SeqCst), 0, "{what}: a lock");
    }
}

impl Machine for Fake {
    fn list(&self, _: Duration) -> Option<Value> {
        self.lists.fetch_add(1, Ordering::SeqCst);
        Some(json!({"models": self.models.lock().unwrap().clone()}))
    }
    fn tool_present(&self) -> bool {
        true
    }
    fn run_tool(&self, args: &[String], _: Duration) -> Ran {
        if args.first().map(String::as_str) == Some("load") {
            let g = self.held.lock().unwrap();
            let _g = self.held_cv.wait_while(g, |held| *held).unwrap();
        }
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
        if purpose.contains("load a model") {
            self.locks.fetch_add(1, Ordering::SeqCst);
        }
        Some(Held::new(()))
    }
}

// ---------------------------------------------------------------------------------------------
// The fake hub's secret store.

#[derive(Default)]
struct Vault {
    value: Option<String>,
    /// `secrets.get` answers with this error code instead (5: not allowed; 6: it failed).
    fail: Option<i64>,
    /// `secrets.get` answers with this instead of the stored value (an odd answer).
    raw: Option<Value>,
    gets: usize,
    writes: Vec<Option<String>>,
}

#[derive(Clone)]
struct World {
    root: PathBuf,
    data: PathBuf,
    den: PathBuf,
    spec: EngineSpec,
    install: PathBuf,
    machine: Arc<Fake>,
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

/// The session's answer as the real engine gives it on the key route: Claude's own models,
/// never the local model's name.
fn claude_session() -> Value {
    let mut session = from_transcript(A0_S1)[0].session.clone();
    if let Some(options) = session["configOptions"].as_array_mut() {
        for o in options.iter_mut().filter(|o| o["id"] == "model") {
            o["currentValue"] = json!("default");
            o["options"] = json!([
                {"value": "default", "name": "Default (recommended)", "description": "Claude Sonnet"},
                {"value": "opus", "name": "Opus", "description": "Most capable"},
                {"value": "haiku", "name": "Haiku", "description": "Fastest"}
            ]);
        }
    }
    session
}

fn chunk(t: &str) -> Step {
    Step::Update(
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}}),
    )
}

/// One turn that says what the child was started with, then "fox".
fn child_scenario() -> Scenario {
    Scenario {
        session: claude_session(),
        resume: true,
        load: true,
        close: Some("ok".into()),
        echo_env: true,
        turns: vec![
            vec![
                Step::EchoChild,
                chunk(
                    "
fox",
                ),
            ],
            vec![
                Step::EchoChild,
                chunk(
                    "
again",
                ),
            ],
        ],
        ..Scenario::default()
    }
}

/// Plain quick replies.
fn quick() -> Scenario {
    Scenario {
        session: claude_session(),
        resume: true,
        load: true,
        close: Some("ok".into()),
        turns: vec![
            vec![chunk("One.")],
            vec![chunk("Two.")],
            vec![chunk("Three.")],
        ],
        ..Scenario::default()
    }
}

/// Quick replies on this PC: the local route's own session (the model on this PC by name).
fn local_quick() -> Scenario {
    Scenario {
        session: from_transcript(A0_S1)[0].session.clone(),
        ..quick()
    }
}

/// A reply that never ends until it is stopped.
fn stalling() -> Scenario {
    Scenario {
        turns: vec![vec![chunk("Working."), Step::Stall]],
        ..quick()
    }
}

// ---------------------------------------------------------------------------------------------
// The rig: the app, a hub session, the fake vault.

struct Rig {
    app: Service,
    s: Session<io::Empty, Vec<u8>>,
    w: World,
    vault: Vault,
    seen: usize,
    /// Every message the app sent, as the hub got it (a write's value taken out).
    sent: Vec<Value>,
    /// Hold the answers to `secrets.get` back.
    hold: bool,
    held: Vec<(i64, String, Value)>,
    /// How many times the engine's environment was looked up in the parent: zero until a child's
    /// block is built.
    env_calls: Arc<AtomicUsize>,
    warm: Option<Warm>,
}

impl Rig {
    fn new(name: &str, sc: &Scenario, key: Option<String>) -> Rig {
        Rig::build(name, sc, key, false, None)
    }

    fn build(
        name: &str,
        sc: &Scenario,
        key: Option<String>,
        warm: bool,
        lifecycle: Option<Lifecycle>,
    ) -> Rig {
        Rig::build_in(world(name), sc, key, warm, lifecycle)
    }

    /// The same data folder and scenario, a new app (a restart): its rows are read from the
    /// disk, its warm-up is cold.
    fn again(old: Rig, warm: bool) -> Rig {
        let sc: Scenario =
            serde_json::from_str(&std::fs::read_to_string(old.w.root.join("sc.json")).unwrap())
                .unwrap();
        let (w, key) = (old.w.clone(), old.vault.value.clone());
        drop(old);
        Rig::build_in(w, &sc, key, warm, None)
    }

    fn build_in(
        w: World,
        sc: &Scenario,
        key: Option<String>,
        warm: bool,
        lifecycle: Option<Lifecycle>,
    ) -> Rig {
        keep_logs();
        let path = w.root.join("sc.json");
        std::fs::write(&path, serde_json::to_string(sc).unwrap()).unwrap();
        let env_calls = Arc::new(AtomicUsize::new(0));
        let mut parent: BTreeMap<String, OsString> = ["SYSTEMROOT", "PATH"]
            .into_iter()
            .filter_map(|n| std::env::var_os(n).map(|v| (n.to_string(), v)))
            .collect();
        // What a parent might hold: none of it may reach the child.
        parent.insert("ANTHROPIC_API_KEY".into(), parent_key().into());
        parent.insert("ANTHROPIC_BASE_URL".into(), "https://parent.invalid".into());
        parent.insert("CLAUDE_CODE_OAUTH_TOKEN".into(), "oat-parent".into());
        let counted = env_calls.clone();
        let route = Arc::new(Mutex::new(
            LocalRoute::new(LocalSpec::shipped()).with_record(w.data.join("local-loads.json")),
        ));
        let setup = Setup {
            spec: w.spec.clone(),
            install: Some(w.install.clone()),
            lookup: None,
            config_dir: w.root.join("engine-config"),
            extra_args: vec![path.display().to_string()],
            parent: Some(Arc::new(move |n: &str| {
                counted.fetch_add(1, Ordering::SeqCst);
                parent.get(n).cloned()
            })),
            limits: Limits {
                call: WAIT,
                ..Limits::default()
            },
            route: route.clone(),
            machine: w.machine.clone(),
            search: None,
            settings: None,
        };
        let mut app = Service::live(
            Store::open(&w.data).0,
            Engine::claude_local(MODEL),
            "i1",
            setup,
        );
        if let Some(l) = lifecycle {
            app.set_lifecycle(l);
        }
        let mut warm_handle = None;
        if warm {
            let tx = app.sender();
            let warm = Warm::shared(
                route,
                w.machine.clone(),
                Arc::new(move || {
                    let _ = tx.send(Input::Wake);
                }),
                Arc::new(Instant::now),
            );
            warm_handle = Some(warm.clone());
            app = app.with_local(warm, Alarm::default());
        }
        let mut rig = Rig {
            app,
            s: Session::new(io::empty(), Vec::new()),
            w,
            vault: Vault {
                value: key,
                ..Vault::default()
            },
            seen: 0,
            sent: Vec::new(),
            hold: false,
            held: Vec::new(),
            env_calls,
            warm: warm_handle,
        };
        rig.app.key_start();
        rig.settle();
        rig
    }

    /// Sends what the app has queued, reads what it wrote and answers the key's calls, until
    /// nothing more is asked.
    fn settle(&mut self) {
        loop {
            self.app.flush(&mut self.s).unwrap();
            let fresh = self.s.writer_mut()[self.seen..].to_vec();
            self.seen += fresh.len();
            let lines: Vec<Value> = String::from_utf8(fresh)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            if lines.is_empty() {
                return;
            }
            let mut answered = false;
            for mut m in lines {
                let method = m["method"].as_str().unwrap_or_default().to_string();
                if method == "secrets.get" || method == "secrets.set" {
                    let id = m["id"].as_i64().unwrap();
                    let params = m["params"].clone();
                    // The one place a key may be: taken out of the record.
                    if method == "secrets.set" && params["value"].is_string() {
                        m["params"]["value"] = json!("[the write]");
                    }
                    self.sent.push(m);
                    if self.hold && method == "secrets.get" {
                        self.held.push((id, method, params));
                    } else {
                        self.answer(id, &method, &params);
                        answered = true;
                    }
                } else {
                    self.sent.push(m);
                }
            }
            if !answered {
                return;
            }
        }
    }

    fn answer(&mut self, id: i64, method: &str, params: &Value) {
        let msg = if method == "secrets.get" {
            self.vault.gets += 1;
            match (self.vault.fail, &self.vault.raw) {
                (Some(code), _) => json!({"jsonrpc": "2.0", "id": id,
                    "error": {"code": code, "message": "the hub says no"}}),
                (None, Some(raw)) => json!({"jsonrpc": "2.0", "id": id, "result": raw.clone()}),
                (None, None) => {
                    json!({"jsonrpc": "2.0", "id": id, "result": {"value": self.vault.value}})
                }
            }
        } else {
            let v = params["value"].as_str().map(str::to_string);
            self.vault.writes.push(v.clone());
            self.vault.value = v;
            json!({"jsonrpc": "2.0", "id": id, "result": {}})
        };
        self.app.hub_line(&mut self.s, &msg.to_string()).unwrap();
    }

    /// Answers every held request, in order.
    fn release(&mut self) {
        self.hold = false;
        for (id, method, params) in std::mem::take(&mut self.held) {
            self.answer(id, &method, &params);
        }
        self.settle();
    }

    fn msg(&mut self, msg: Value) -> Value {
        self.app.hub_line(&mut self.s, &msg.to_string()).unwrap();
        self.settle();
        // The answer, not the app's own request: its ids count up from 1 and reach 7 too (#2083).
        self.sent
            .iter()
            .rev()
            .find(|m| m["id"] == 7 && m.get("method").is_none())
            .cloned()
            .unwrap_or(Value::Null)
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.msg(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        self.msg(json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params}))
    }

    /// An event on child `id`'s page (or the Workbench page when `id` is empty).
    fn event(&mut self, id: &str, node: &str, kind: &str, value: Value) -> Value {
        let panel = if id.is_empty() {
            PANEL.to_string()
        } else {
            format!("{PANEL}.{id}")
        };
        self.call(
            "ui.event",
            json!({"panel": panel, "node": node, "kind": kind, "value": value}),
        )
    }

    fn gaming(&mut self, on: bool) {
        self.notify(
            "facts.changed",
            json!({"subscription": 2, "key": "hub.gaming", "value": on}),
        );
    }

    fn new_draft(&mut self) -> String {
        let out = self.call("ui.child.open", json!({"panel": PANEL, "new": true}));
        assert!(out.get("error").is_none(), "{out:?}");
        let id = out["result"]["child"].as_str().unwrap().to_string();
        let den = self.w.den.display().to_string();
        let out = self.event(&id, "wb-pick", "picked", json!(den));
        assert!(out.get("error").is_none(), "{out:?}");
        id
    }

    /// The draft's page as the app would send it now.
    fn draft(&mut self, id: &str) -> Value {
        let out = self.call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")}));
        out["result"]["tree"].clone()
    }

    fn pick_key(&mut self, id: &str) {
        let out = self.event(id, keyroute::CHOICE, "change", json!(keyroute::KEY_OPTION));
        assert!(out.get("error").is_none(), "{out:?}");
    }

    fn pick_local(&mut self, id: &str) {
        let words = keyroute::local_option(MODEL);
        let out = self.event(id, keyroute::CHOICE, "change", json!(words));
        assert!(out.get("error").is_none(), "{out:?}");
    }

    /// Sends `text` on `id`'s page (a draft's first message makes the conversation).
    fn send(&mut self, id: &str, text: &str) {
        let out = self.event(id, "wb-composer", "submit", json!(text));
        assert!(out.get("error").is_none(), "{out:?}");
    }

    /// A conversation on `route` ("key" or "local"), its first message sent.
    fn conversation(&mut self, key: bool, text: &str) -> String {
        let id = self.new_draft();
        if key {
            self.pick_key(&id);
        }
        self.send(&id, text);
        id
    }

    /// [`WAIT`] bounds silence, not the whole wait: a long reply on a loaded PC takes far longer
    /// than on an idle one while it keeps arriving (#2083). A hang still fails, and so does input
    /// that never stops: the whole wait is capped at ten times [`WAIT`].
    fn until(&mut self, what: &str, mut done: impl FnMut(&Rig) -> bool) {
        let mut end = Instant::now() + WAIT;
        let hard = Instant::now() + 10 * WAIT;
        loop {
            self.settle();
            if done(self) {
                return;
            }
            assert!(Instant::now() < end, "timed out waiting for {what}");
            assert!(
                Instant::now() < hard,
                "input kept coming for {:?} and still waiting for {what}",
                10 * WAIT
            );
            if self.app.pump(Duration::from_millis(50)) {
                end = Instant::now() + WAIT;
            }
        }
    }

    fn ended(&mut self, id: &str, n: usize) -> TurnEnd {
        let id = id.to_string();
        self.until("the turn to end", |r| end_of(&r.app, &id, n).is_some());
        end_of(&self.app, &id, n).unwrap()
    }

    fn page(&self) -> Value {
        self.app.page_tree()
    }

    fn tree(&self, id: &str) -> Value {
        service::conversation_tree(self.app.conversation(id).expect("a conversation"))
    }

    /// Everything the app's loop has been told is handled (twice nothing came in a row).
    fn drain(&mut self) {
        let mut quiet = 0;
        while quiet < 2 {
            self.settle();
            quiet = if self.app.pump(Duration::from_millis(100)) {
                0
            } else {
                quiet + 1
            };
        }
    }
}

/// Opens a conversation's page the way the hub does, in an app that was just started.
fn open_page(app: &mut Service, panel: &str) -> Value {
    let mut s = Session::new(io::empty(), Vec::new());
    let msg = json!({"jsonrpc": "2.0", "id": 7, "method": "ui.child.open",
                     "params": {"panel": panel}});
    app.hub_line(&mut s, &msg.to_string()).unwrap();
    app.flush(&mut s).unwrap();
    let out: Vec<Value> = String::from_utf8(s.writer_mut().clone())
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    out.iter().find(|m| m["id"] == 7).unwrap()["result"]["tree"].clone()
}

fn end_of(app: &Service, id: &str, n: usize) -> Option<TurnEnd> {
    app.conversation(id)
        .and_then(|c| c.thread.turns.get(n))
        .and_then(|t| t.end.clone())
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

/// What the engine said in turn `n`, all its text.
fn reply(app: &Service, id: &str, n: usize) -> String {
    let c = app.conversation(id).expect("a conversation");
    c.thread.turns[n]
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("")
}

/// The line `name: ...` of the child's own account of how it was started.
fn child_says(app: &Service, id: &str, n: usize, name: &str) -> String {
    reply(app, id, n)
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{name}: ")))
        .unwrap_or_else(|| panic!("no {name} line in {:?}", reply(app, id, n)))
        .to_string()
}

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

/// Everything the tests can capture, and `key` in none of it (only the child's environment, which
/// the fake says of itself as a figure, has it).
fn assert_no_key(r: &Rig, key: &str, ids: &[&str]) {
    let mut hay: Vec<(String, String)> = Vec::new();
    for m in &r.sent {
        hay.push(("a message to the hub".into(), m.to_string()));
    }
    hay.push(("the Workbench page".into(), r.page().to_string()));
    for id in ids {
        if r.app.conversation(id).is_some() {
            hay.push((format!("page of {id}"), r.tree(id).to_string()));
        }
    }
    for line in LOG.get_or_init(Default::default).lock().unwrap().iter() {
        hay.push(("a log line".into(), line.clone()));
    }
    let mut files = Vec::new();
    files_under(&r.w.root, &mut files);
    for f in files {
        // The scenario file and the fake program are the test's own.
        if f.file_name().is_some_and(|n| n == "sc.json" || n == FAKE) {
            continue;
        }
        let bytes = std::fs::read(&f).unwrap_or_default();
        hay.push((
            f.display().to_string(),
            String::from_utf8_lossy(&bytes).into(),
        ));
    }
    for (what, text) in &hay {
        for n in needles(key) {
            assert!(!text.contains(&n), "{n:?} is in {what}");
        }
    }
}

// ---------------------------------------------------------------------------------------------

#[test]
fn a_key_conversation_starts_with_the_key_only_in_the_childs_environment() {
    let mut r = Rig::new("child", &child_scenario(), Some(fake_key()));
    assert!(r.app.key_row().has_key());
    let before = std::fs::read(r.w.data.join("local-loads.json")).ok();
    let gets_before = r.vault.gets;
    let id = r.conversation(true, "Reply with the single word fox.");
    let end = r.ended(&id, 0);
    assert!(matches!(end, TurnEnd::Stopped(_)), "{end:?}");
    assert_eq!(reply(&r.app, &id, 0).lines().last(), Some("fox"));

    // The key is read for the start: exactly one more `secrets.get`.
    assert_eq!(r.vault.gets, gets_before + 1);
    // It arrived in the child's environment, as the child's own figure of it says...
    assert_eq!(child_says(&r.app, &id, 0, "key"), fingerprint(&fake_key()));
    // ...with the engine's own commands kept from it...
    assert_eq!(child_says(&r.app, &id, 0, "scrub"), "1");
    // ...and nowhere else: not an argument.
    let args = child_says(&r.app, &id, 0, "args");
    assert!(!args.contains("sk-ant"), "{args:?}");
    // The block is exactly the Windows list, the spec's own, the config folder, the scrub and the
    // key: no base address, no token, no parent value.
    let names = child_says(&r.app, &id, 0, "names");
    let allowed: Vec<String> = hideout_acp::env::WINDOWS_VARS
        .iter()
        .map(|s| s.to_string())
        .chain(
            [
                "CLAUDE_AGENT_ACP_PROTOCOL",
                "CLAUDE_CONFIG_DIR",
                "ANTHROPIC_API_KEY",
                "CLAUDE_CODE_SUBPROCESS_ENV_SCRUB",
            ]
            .map(String::from),
        )
        .collect();
    for n in names
        .split(',')
        .filter(|n| !n.is_empty() && !n.starts_with('='))
    {
        assert!(
            allowed.iter().any(|a| a.eq_ignore_ascii_case(n)),
            "{n} reached the child"
        );
    }
    for never in [
        "ANTHROPIC_BASE_URL",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "ANTHROPIC_AUTH_TOKEN",
    ] {
        assert!(!names.contains(never), "{never}: {names}");
    }
    assert!(!names.contains("CLAUDE_CODE_USE_"), "{names}");

    // The conversation kept its engine, its title says so, its cost is shown where the engine
    // gave one, and the key is in no output the tests can capture.
    assert_eq!(r.app.store().get(&id).unwrap().route, "key");
    let c = r.app.conversation(&id).unwrap();
    assert!(c.key_route && c.show_cost);
    assert_eq!(
        find(&r.tree(&id), "wb-title").unwrap()["props"]["text"],
        "fox den · Claude with your API key"
    );
    assert_no_key(&r, &fake_key(), &[&id]);
    assert_no_key(&r, &parent_key(), &[&id]);
    // The same key as a block's `Debug`, `Auth` and `Secret`.
    let env = ChildEnv::build(
        &r.w.spec,
        Some(r.w.root.join("engine-config")),
        Auth::ApiKey(Secret::new(fake_key())),
        |_| None,
    )
    .unwrap();
    for text in [
        format!("{env:?}"),
        format!("{:?}", Auth::ApiKey(Secret::new(fake_key()))),
        format!("{:?}", Secret::new(fake_key())),
    ] {
        assert!(
            !text.contains("CANARY") && !text.contains("sk-ant-a"),
            "{text}"
        );
    }

    // Nothing of the local route was touched: no read of the server, no tool, no lock, no
    // ownership record written, no warm-up.
    r.w.machine.assert_untouched("a key conversation");
    assert_eq!(
        std::fs::read(r.w.data.join("local-loads.json")).ok(),
        before
    );
}

#[test]
fn the_key_is_read_again_at_every_start_and_a_replaced_key_is_the_next_ones() {
    let mut r = Rig::new("reread", &child_scenario(), Some(fake_key()));
    let id = r.conversation(true, "First.");
    r.ended(&id, 0);
    assert_eq!(child_says(&r.app, &id, 0, "key"), fingerprint(&fake_key()));
    // Replace the key (the row's own flow): the idle engine is closed at once.
    r.event("", key::REPLACE, "click", Value::Null);
    r.event("", key::FIELD, "submit", json!(second_key()));
    assert_eq!(r.vault.writes, vec![Some(second_key())]);
    assert!(
        r.app.conversation(&id).unwrap().phase == Phase::Closed,
        "the idle engine closed: {:?}",
        r.app.conversation(&id).unwrap().phase
    );
    assert!(!r.app.conversation(&id).unwrap().engine_live);
    // The next message starts again and reads the new key.
    let gets = r.vault.gets;
    r.send(&id, "Second.");
    r.ended(&id, 1);
    assert!(r.vault.gets > gets, "the key is read for the new start");
    assert_eq!(
        child_says(&r.app, &id, 1, "key"),
        fingerprint(&second_key())
    );
    // The record of what was sent has neither key.
    assert_no_key(&r, &fake_key(), &[&id]);
    assert_no_key(&r, &second_key(), &[&id]);
}

#[test]
fn removing_the_key_lets_a_running_reply_finish_and_then_closes_its_engine() {
    let mut r = Rig::new("remove", &stalling(), Some(fake_key()));
    let id = r.conversation(true, "Work.");
    r.until("the reply to run", |r| {
        r.app
            .conversation(&id)
            .is_some_and(|c| c.phase == Phase::Working)
    });
    r.event("", key::REMOVE, "click", Value::Null);
    r.event("", key::REMOVE_YES, "click", Value::Null);
    assert_eq!(r.vault.writes, vec![None]);
    // Not cut: the reply still runs, and its engine is still there.
    let c = r.app.conversation(&id).unwrap();
    assert_eq!(c.phase, Phase::Working, "a running reply is not cut");
    assert!(c.engine_live);
    // Its end (Stop) closes the engine.
    r.event(&id, "wb-stop", "click", Value::Null);
    r.until("the engine to close", |r| {
        r.app
            .conversation(&id)
            .is_some_and(|c| !c.engine_live && c.phase == Phase::Closed)
    });
    // With no key the next Send says so.
    r.send(&id, "Again.");
    assert_eq!(r.ended(&id, 1), TurnEnd::Failed(Failure::NeedsKey));
}

#[test]
fn a_swap_on_this_pc_never_closes_a_key_engine() {
    let mut r = Rig::new("swap", &quick(), Some(fake_key()));
    let id = r.conversation(true, "Hello.");
    r.ended(&id, 0);
    assert!(r.app.conversation(&id).unwrap().engine_live);
    let (ack, done) = mpsc::channel();
    r.app
        .sender()
        .send(Input::CloseIdle {
            except: "someone-else".into(),
            ack,
        })
        .unwrap();
    r.until("the swap's close to be handled", |_| {
        done.try_recv().is_ok()
    });
    assert!(
        r.app.conversation(&id).unwrap().engine_live,
        "the key engine is not a model's holder"
    );
}

// ---- The start's failures.

fn failing(name: &str, setup: impl FnOnce(&mut Vault)) -> (Rig, String) {
    let mut r = Rig::new(name, &quick(), Some(fake_key()));
    setup(&mut r.vault);
    let id = r.conversation(true, "Hello.");
    r.until("the start to fail", |r| end_of(&r.app, &id, 0).is_some());
    (r, id)
}

/// The failed turn's line and its Retry, as the page draws them.
fn failed_words(r: &Rig, id: &str) -> (String, String, bool) {
    let t = r.tree(id);
    let why = find(&t, "t0-why").expect("the failure's line");
    (
        why["props"]["text"].as_str().unwrap().to_string(),
        why["props"]["tone"].as_str().unwrap().to_string(),
        find(&t, "t0-retry").is_some_and(|b| b["props"]["label"] == "Retry"),
    )
}

#[test]
fn no_key_not_allowed_unreadable_or_not_an_api_key_start_nothing_and_say_what_to_do() {
    type Case = (
        &'static str,
        Box<dyn FnOnce(&mut Vault)>,
        Failure,
        &'static str,
    );
    let cases: Vec<Case> = vec![
        (
            "none",
            Box::new(|v: &mut Vault| v.value = None),
            Failure::NeedsKey,
            "Claude with your API key needs a key first. Open Engines on the Workbench page, paste your key and press Save, then press Retry here.",
        ),
        (
            "denied",
            Box::new(|v: &mut Vault| v.fail = Some(5)),
            Failure::KeyNotAllowed,
            "The app can't use your API key until you allow it in Hideout. Press Allow on the Workbench's card on Hideout's Apps page, then press Retry here. If this still shows after you pressed Allow, restart Hideout.",
        ),
        (
            "broken",
            Box::new(|v: &mut Vault| v.fail = Some(6)),
            Failure::KeyUnreadable,
            "The app couldn't read your API key on this PC. Press Retry. If it happens again, restart Hideout, then press Retry here.",
        ),
        (
            "oldhub",
            Box::new(|v: &mut Vault| v.fail = Some(-32601)),
            Failure::KeyUnreadable,
            "The app couldn't read your API key on this PC. Press Retry. If it happens again, restart Hideout, then press Retry here.",
        ),
        (
            "odd",
            Box::new(|v: &mut Vault| v.raw = Some(json!("x"))),
            Failure::KeyUnreadable,
            "The app couldn't read your API key on this PC. Press Retry. If it happens again, restart Hideout, then press Retry here.",
        ),
        (
            "signin",
            Box::new(|v: &mut Vault| {
                v.value = Some("sk-ant-oat01-FAKE-SIGNIN-CODE-0123456789abcdef".into())
            }),
            Failure::KeyNotApiKey,
            "The saved key isn't an API key. Open Engines on the Workbench page, press Replace key and paste an API key from your Claude Console account (platform.claude.com, under API keys), then press Retry here.",
        ),
        (
            "shape",
            Box::new(|v: &mut Vault| v.value = Some("sk-test".into())),
            Failure::KeyNotApiKey,
            "The saved key isn't an API key. Open Engines on the Workbench page, press Replace key and paste an API key from your Claude Console account (platform.claude.com, under API keys), then press Retry here.",
        ),
    ];
    for (name, setup, failure, words) in cases {
        let (r, id) = failing(&format!("fail-{name}"), setup);
        assert_eq!(
            end_of(&r.app, &id, 0),
            Some(TurnEnd::Failed(failure)),
            "{name}"
        );
        let (text, tone, retry) = failed_words(&r, &id);
        assert_eq!(text, words, "{name}");
        assert_eq!(tone, "attention", "{name}");
        assert!(retry, "{name}: Retry");
        // The message stays in the transcript; nothing was started: no block was even built, no
        // session opened, the local route untouched.
        let lines = r.app.store().read_transcript(&id).unwrap();
        assert!(lines.iter().any(|l| l["text"] == "Hello."), "{name}");
        assert!(!lines.iter().any(|l| l["kind"] == "opened"), "{name}");
        assert_eq!(
            r.env_calls.load(Ordering::SeqCst),
            0,
            "{name}: a child's block"
        );
        assert!(r.app.conversation(&id).unwrap().session.is_none(), "{name}");
        r.w.machine.assert_untouched(name);
        // The words never carry a value: a sign-in code and a wrong shape are never echoed.
        for n in ["FAKE-SIGNIN", "sk-test", "sk-ant-oat"] {
            assert!(!text.contains(n), "{name}: {n}");
        }
        assert_no_key(&r, &fake_key(), &[&id]);
    }
}

#[test]
fn retry_after_the_key_is_saved_starts_and_a_key_with_white_space_around_it_is_trimmed() {
    let mut r = Rig::new("retry", &child_scenario(), Some(fake_key()));
    // The key goes after the page drew the choice (removed elsewhere, not yet noticed here).
    r.vault.value = None;
    let id = r.conversation(true, "Hello.");
    r.until("the start to fail", |r| end_of(&r.app, &id, 0).is_some());
    assert_eq!(
        end_of(&r.app, &id, 0),
        Some(TurnEnd::Failed(Failure::NeedsKey))
    );
    // The key is saved (on the Apps page, with white space around it).
    r.vault.value = Some(format!(
        "  {}
",
        fake_key()
    ));
    let out = r.event(&id, "t0-retry", "click", Value::Null);
    assert!(out.get("error").is_none(), "{out:?}");
    r.until("the retry to end", |r| {
        matches!(end_of(&r.app, &id, 1), Some(TurnEnd::Stopped(_)))
    });
    // It started, with the trimmed key.
    assert_eq!(child_says(&r.app, &id, 1, "key"), fingerprint(&fake_key()));
    assert_no_key(&r, &fake_key(), &[&id]);
}

// ---- Gaming mode.

#[test]
fn gaming_never_stops_a_key_start_and_a_start_on_this_pc_is_still_refused() {
    let mut r = Rig::new("gating", &quick(), Some(fake_key()));
    r.gaming(true);
    // A start on this PC: refused with the gaming words, nothing loaded.
    let local = r.conversation(false, "Hello.");
    r.until("the refusal", |r| end_of(&r.app, &local, 0).is_some());
    assert_eq!(
        end_of(&r.app, &local, 0),
        Some(TurnEnd::Failed(Failure::Gaming))
    );
    r.w.machine
        .assert_untouched("a start on this PC while gaming");
    // A key start in the same state: runs, and the model server is never read.
    let key = r.conversation(true, "Hello.");
    let end = r.ended(&key, 0);
    assert!(matches!(end, TurnEnd::Stopped(_)), "{end:?}");
    assert_eq!(reply(&r.app, &key, 0), "One.");
    r.w.machine.assert_untouched("a key start while gaming");
    // And again, on the running engine, still gaming.
    r.send(&key, "More.");
    assert!(matches!(r.ended(&key, 1), TurnEnd::Stopped(_)));
    // Its page says nothing of gaming.
    let words = r.tree(&key).to_string();
    assert!(!words.contains("gaming"), "{words}");
}

#[test]
fn gaming_beginning_closes_the_idle_engine_on_this_pc_and_leaves_the_key_one() {
    let mut r = Rig::new("idle", &quick(), Some(fake_key()));
    let local = r.conversation(false, "Hello.");
    r.ended(&local, 0);
    let key = r.conversation(true, "Hello.");
    r.ended(&key, 0);
    assert!(r.app.conversation(&local).unwrap().engine_live);
    assert!(r.app.conversation(&key).unwrap().engine_live);
    r.gaming(true);
    r.until("the engine on this PC to close", |r| {
        r.app.conversation(&local).is_some_and(|c| !c.engine_live)
    });
    let c = r.app.conversation(&key).unwrap();
    assert!(c.engine_live, "the key conversation's engine was closed");
    assert_eq!(c.phase, Phase::Ready);
    // Nothing relabelled it: no gaming words anywhere on its page.
    assert!(!r.tree(&key).to_string().contains("gaming"));
    // The key conversation goes on without a restart.
    r.send(&key, "More.");
    assert!(matches!(r.ended(&key, 1), TurnEnd::Stopped(_)));
}

#[test]
fn a_key_reply_that_fails_while_gaming_says_its_real_cause() {
    let sc = Scenario {
        turns: vec![vec![Step::Error(hideout_acp::scenario::RpcError {
            code: -32603,
            message: "fetch failed: ECONNREFUSED".into(),
        })]],
        ..quick()
    };
    let mut r = Rig::new("cause", &sc, Some(fake_key()));
    r.gaming(true);
    let id = r.conversation(true, "Hello.");
    // Offline, as it is: not "Paused while you're gaming".
    assert_eq!(r.ended(&id, 0), TurnEnd::Failed(Failure::Offline));
    let (text, _, retry) = failed_words(&r, &id);
    assert!(!text.contains("gaming"), "{text}");
    assert!(retry);
}

// ---- Stop.

#[test]
fn stop_works_on_a_key_conversation_while_it_works_and_while_its_key_is_read() {
    let mut r = Rig::new("stop", &stalling(), Some(fake_key()));
    let id = r.conversation(true, "Work.");
    r.until("the reply to run", |r| {
        r.app
            .conversation(&id)
            .is_some_and(|c| c.phase == Phase::Working)
    });
    assert!(find(&r.tree(&id), "wb-stop").is_some());
    r.event(&id, "wb-stop", "click", Value::Null);
    let end = r.ended(&id, 0);
    assert!(matches!(end, TurnEnd::Stopped(_)), "{end:?}");

    // While the hub has not answered the read: Stop frees the page, and the answer, when it
    // comes, starts nothing and holds no key.
    let mut r = Rig::new("stop-read", &quick(), Some(fake_key()));
    r.hold = true;
    let id = r.conversation(true, "Hello.");
    assert_eq!(r.held.len(), 1, "one read is waiting for the hub");
    assert!(find(&r.tree(&id), "wb-stop").is_some());
    r.event(&id, "wb-stop", "click", Value::Null);
    assert!(matches!(end_of(&r.app, &id, 0), Some(TurnEnd::Stopped(_))));
    assert!(find(&r.tree(&id), "wb-stop").is_none());
    r.release();
    assert_eq!(r.env_calls.load(Ordering::SeqCst), 0, "nothing was started");
    assert!(r.app.conversation(&id).unwrap().session.is_none());
    assert_no_key(&r, &fake_key(), &[&id]);
}

// ---- The choice.

#[test]
fn runs_on_is_a_choice_only_with_a_usable_key_defaults_to_this_pc_and_remembers_the_pick() {
    let mut r = Rig::new("choice", &quick(), None);
    let id = r.new_draft();
    // No key: today's line, no choice, no disabled option.
    let t = r.draft(&id);
    let line = find(&t, "wb-route").unwrap();
    assert_eq!(line["type"], "label");
    assert_eq!(
        line["props"]["text"],
        "Runs on this PC with qwen/qwen4-35b-a3b."
    );
    // The key arrives (saved on the Apps page; the page is seen again).
    r.vault.value = Some(fake_key());
    r.notify("ui.visibility", json!({"panel": PANEL, "state": "visible"}));
    let t = r.draft(&id);
    let choice = find(&t, "wb-route").unwrap();
    assert_eq!(choice["type"], "choice");
    assert_eq!(choice["props"]["label"], "Runs on");
    assert_eq!(
        choice["props"]["options"],
        json!([
            "This PC (qwen/qwen4-35b-a3b)",
            "Anthropic, with your API key"
        ])
    );
    // Default: This PC.
    assert_eq!(choice["props"]["value"], "This PC (qwen/qwen4-35b-a3b)");
    assert_eq!(keyroute::last_pick(&r.w.data), keyroute::Route::Local);
    // A press the page doesn't offer is refused and the page is drawn again.
    let out = r.event(&id, keyroute::CHOICE, "change", json!("Somewhere else"));
    assert!(out.get("error").is_some(), "{out:?}");
    // Anthropic: saved as the next default, drawn with no line about this PC.
    r.pick_key(&id);
    let t = r.draft(&id);
    assert_eq!(
        find(&t, "wb-route").unwrap()["props"]["value"],
        "Anthropic, with your API key"
    );
    assert!(find(&t, "wb-local").is_none());
    assert_eq!(keyroute::last_pick(&r.w.data), keyroute::Route::Key);
    let text = std::fs::read_to_string(r.w.data.join("workbench.toml")).unwrap();
    assert!(text.contains("new_route = \"key\""), "{text}");
    // The next new conversation starts on Anthropic, and a start of this PC again is remembered.
    let next = r.new_draft();
    let t = r.draft(&next);
    assert_eq!(
        find(&t, "wb-route").unwrap()["props"]["value"],
        "Anthropic, with your API key"
    );
    r.pick_local(&next);
    assert_eq!(keyroute::last_pick(&r.w.data), keyroute::Route::Local);
    let third = r.new_draft();
    let t = r.draft(&third);
    assert_eq!(
        find(&t, "wb-route").unwrap()["props"]["value"],
        "This PC (qwen/qwen4-35b-a3b)"
    );
    // Picking leaves the other keys of the file alone and nothing else in the data folder.
    assert!(!text.contains("sk-ant"));
    // The key goes: a draft left on Anthropic is on this PC again, said by today's line.
    r.pick_key(&id);
    r.vault.value = None;
    r.notify("ui.visibility", json!({"panel": PANEL, "state": "visible"}));
    let t = r.draft(&id);
    assert_eq!(find(&t, "wb-route").unwrap()["type"], "label");
    let out = r.event(&id, keyroute::CHOICE, "change", json!(keyroute::KEY_OPTION));
    assert!(out.get("error").is_some(), "no key, no pick: {out:?}");
}

#[test]
fn a_conversation_keeps_its_engine_and_the_titles_tell_the_two_apart() {
    let mut r = Rig::new("titles", &quick(), Some(fake_key()));
    let key = r.conversation(true, "On the key.");
    r.ended(&key, 0);
    // The default is now Anthropic; a conversation made on this PC says so.
    let local = r.new_draft();
    r.pick_local(&local);
    r.send(&local, "On this PC.");
    r.ended(&local, 0);
    let title = |r: &Rig, id: &str| find(&r.tree(id), "wb-title").unwrap()["props"]["text"].clone();
    assert_eq!(title(&r, &key), "fox den · Claude with your API key");
    assert_eq!(title(&r, &local), "fox den · Claude on this PC");
    assert_eq!(r.app.store().get(&key).unwrap().route, "key");
    assert_eq!(r.app.store().get(&local).unwrap().route, "local");
    // Picking another engine for the next conversation changes neither.
    let next = r.new_draft();
    r.pick_local(&next);
    assert_eq!(r.app.store().get(&key).unwrap().route, "key");
    // No Memory choice, no note about a model on this PC, no name or pin of ours on a key
    // conversation: the engine's own list of Claude models says which model runs.
    let t = r.tree(&key);
    assert!(find(&t, hideout_workbench::memory::HEADER).is_none());
    assert!(find(&t, "wb-memory-short").is_none() && find(&t, "wb-memory-next").is_none());
    assert!(find(&t, "wb-route-note").is_none());
    assert!(find(&t, "wb-mode").is_some());
    let entry = r.app.store().get(&key).unwrap();
    assert!(entry.model.pin.is_none() && entry.model.name.is_empty());
    // After a restart (a new app on the same data) both still read as they were made.
    let data = r.w.data.clone();
    drop(r);
    let mut app = Service::new(Store::open(&data).0, Engine::claude_local(MODEL), "i2");
    for (id, key_route, words) in [
        (&key, true, "fox den · Claude with your API key"),
        (&local, false, "fox den · Claude on this PC"),
    ] {
        let opened = open_page(&mut app, &format!("{PANEL}.{id}"));
        assert_eq!(
            find(&opened, "wb-title").unwrap()["props"]["text"],
            words,
            "{id}"
        );
        assert_eq!(app.conversation(id).unwrap().key_route, key_route);
        assert_eq!(app.conversation(id).unwrap().show_cost, key_route);
    }
}

// ---- The local route's pages.

#[test]
fn the_pages_of_a_key_conversation_wake_nothing_on_this_pc_and_a_local_page_does() {
    let mut r = Rig::build("wake", &quick(), Some(fake_key()), true, None);
    let key = r.conversation(true, "Hello.");
    r.ended(&key, 0);
    r.w.machine.assert_untouched("a key conversation");
    let panel = format!("{PANEL}.{key}");
    for state in ["hidden", "visible"] {
        r.notify("ui.visibility", json!({"panel": panel, "state": state}));
    }
    for kind in ["focus", "typing"] {
        r.notify(
            "ui.activity",
            json!({"panel": panel, "node": "wb-composer", "kind": kind}),
        );
    }
    // A draft on Anthropic opened and typed in: nothing either.
    let draft = r.new_draft();
    r.pick_key(&draft);
    let dpanel = format!("{PANEL}.{draft}");
    r.notify(
        "ui.visibility",
        json!({"panel": dpanel, "state": "visible"}),
    );
    r.notify(
        "ui.activity",
        json!({"panel": dpanel, "node": "wb-composer", "kind": "typing"}),
    );
    r.w.machine
        .assert_untouched("the pages of key conversations");
    assert_eq!(
        r.warm.as_ref().unwrap().warmth(),
        Warmth::Cold,
        "the warm-up never began"
    );
    // Control: the same notifications on a page of this PC do wake it.
    r.pick_local(&draft);
    r.until("the warm-up to read the server", |r| {
        r.w.machine.lists.load(Ordering::SeqCst) > 0
    });
}

#[test]
fn a_key_engine_closing_never_unloads_what_the_warm_up_loaded() {
    let mut r = Rig::build("holds", &quick(), Some(fake_key()), true, None);
    let warm = r.warm.clone().unwrap();
    r.notify("ui.visibility", json!({"panel": PANEL, "state": "visible"}));
    warm.begin(); // (#1946) the page in sight starts none: stand in for the user's wake
    r.until("the warm-up", |_| {
        matches!(warm.warmth(), Warmth::Ready { .. })
    });
    assert_eq!(r.w.machine.count("load"), 1);
    // A key conversation runs beside the model and is let go (the key is replaced): with no
    // engine of this PC left, a close that counted would unload the model.
    let id = r.conversation(true, "Hello.");
    r.ended(&id, 0);
    r.event("", key::REPLACE, "click", Value::Null);
    r.event("", key::FIELD, "submit", json!(second_key()));
    r.until("the key engine to close", |r| {
        r.app.conversation(&id).is_some_and(|c| !c.engine_live)
    });
    r.drain();
    assert_eq!(r.w.machine.count("unload"), 0, "the model was let go");
    assert!(matches!(warm.warmth(), Warmth::Ready { .. }));
    r.app.shutdown();
}

// ---- Words.

#[test]
fn the_start_words_use_the_apps_own_words() {
    use hideout_workbench::page::failure_words_for;
    let all = [
        Failure::NeedsKey,
        Failure::KeyNotAllowed,
        Failure::KeyUnreadable,
        Failure::KeyNotApiKey,
        Failure::KeyRefused,
        Failure::OutOfCredit,
        Failure::Offline,
        Failure::RateLimited,
        Failure::Overloaded,
        Failure::AccountRefused,
        Failure::Other("odd".into()),
    ]
    .map(|f| failure_words_for(&f, "Claude", true));
    // The plan's words for the lines a key conversation can end with, word for word.
    assert_eq!(
        all[4],
        "Anthropic didn't accept your API key. Open Engines on the Workbench page, press Replace key and paste a new key from your Claude Console account, then press Retry here."
    );
    assert_eq!(
        all[5],
        "Your Anthropic account is out of credit. Add credit in your Claude Console account (platform.claude.com, under Billing), then press Retry."
    );
    assert_eq!(
        all[6],
        "Can't reach Anthropic. Check this PC's internet connection, then press Retry."
    );
    assert_eq!(
        all[7],
        "Anthropic is limiting how fast this account can send. Wait a minute, then press Retry. If this keeps coming back, check the limits in your Claude Console account (platform.claude.com, under Limits)."
    );
    assert_eq!(
        all[8],
        "Anthropic's service is busy right now. Wait a few minutes, then press Retry."
    );
    assert_eq!(all[9], "Anthropic says your account can't do this with your API key right now. Sign in to your Claude Console account (platform.claude.com) to see why, then press Retry.");
    assert_eq!(
        all[10],
        "Claude stopped with an error: odd. Press Retry. If the same error comes back, start a new conversation in this folder; this one stays here to read."
    );
    assert_eq!(
        all[1],
        "The app can't use your API key until you allow it in Hideout. Press Allow on the Workbench's card on Hideout's Apps page, then press Retry here. If this still shows after you pressed Allow, restart Hideout."
    );
    assert_eq!(
        all[2],
        "The app couldn't read your API key on this PC. Press Retry. If it happens again, restart Hideout, then press Retry here."
    );
    // No line sends the user to a button that isn't there.
    assert!(all.iter().all(|t| !t.contains("press Test")), "{all:?}");
    // On this PC the needs-a-key line doesn't say "with your API key".
    let local = failure_words_for(&Failure::NeedsKey, "Claude", false);
    assert!(!local.contains("with your API key"), "{local}");
    for text in all.iter().chain([&local]) {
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
            "credential",
        ] {
            assert!(
                !lower
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|w| w == banned),
                "{text}"
            );
        }
        // "API" only inside "API key".
        assert_eq!(
            text.matches("API").count(),
            text.matches("API key").count(),
            "{text}"
        );
        assert!(text.ends_with('.'), "{text}");
        // Every one says the step, with Retry.
        assert!(text == &local || text.contains("Retry"), "{text}");
    }
}

// ---- Model, deletes, cost, Replace.

#[test]
fn a_key_conversations_model_choice_lists_claudes_own_models_never_the_one_on_this_pc() {
    let mut r = Rig::new("models", &quick(), Some(fake_key()));
    let id = r.conversation(true, "Hello.");
    r.ended(&id, 0);
    let t = r.tree(&id);
    let model = find(&t, "wb-model").expect("the model choice");
    assert_eq!(model["type"], "choice");
    assert_eq!(
        model["props"]["options"],
        json!(["Default (recommended)", "Opus", "Haiku"])
    );
    assert!(!t.to_string().contains("qwen"), "{t}");
    // The index holds no name of a model on this PC for it either.
    let entry = r.app.store().get(&id).unwrap();
    assert!(entry.model.pin.is_none() && entry.model.name.is_empty());
}

#[test]
fn a_delete_during_the_key_read_leaves_nothing_parked_and_the_hubs_end_drops_the_reads() {
    let mut r = Rig::new("delete-read", &quick(), Some(fake_key()));
    r.hold = true;
    let id = r.conversation(true, "Hello.");
    assert_eq!(r.held.len(), 1, "the read waits for the hub");
    let out = r.call("ui.child.action", json!({"panel": format!("{PANEL}.{id}")}));
    assert!(out.get("error").is_none(), "{out:?}");
    // The answer comes after the delete: it starts nothing, and the delete's cleanup is not
    // left waiting for a start that never reports.
    r.release();
    r.until("the cleanup", |r| !r.app.cleaning());
    assert!(r.app.store().get(&id).is_none());
    assert_eq!(r.env_calls.load(Ordering::SeqCst), 0, "no block was built");
    assert_eq!(r.app.key_reads_pending(), 0);
    assert_no_key(&r, &fake_key(), &[&id]);

    // The hub's end drops every read still waiting; a late answer starts nothing.
    let mut r = Rig::new("hub-end", &quick(), Some(fake_key()));
    r.hold = true;
    let id = r.conversation(true, "Hello.");
    assert_eq!(r.app.key_reads_pending(), 1);
    r.app.shutdown();
    assert_eq!(r.app.key_reads_pending(), 0);
    r.release();
    assert_eq!(r.env_calls.load(Ordering::SeqCst), 0);
    assert!(r.app.conversation(&id).unwrap().session.is_none());
}

#[test]
fn the_cost_never_falls_when_an_engine_closes_and_another_picks_the_conversation_up() {
    let cost = |r: &Rig, id: &str| {
        find(&r.tree(id), "wb-cost").map(|n| n["props"]["text"].as_str().unwrap().to_string())
    };
    let mut r = Rig::new("cost", &costed(), Some(fake_key()));
    let id = r.conversation(true, "First.");
    r.ended(&id, 0);
    r.drain();
    assert_eq!(cost(&r, &id).as_deref(), Some("Cost so far: $0.51"));
    // The engine is let go (the key replaced) and the next message starts a new one, which
    // counts from zero: the conversation's total is the sum.
    r.event("", key::REPLACE, "click", Value::Null);
    r.event("", key::FIELD, "submit", json!(second_key()));
    r.until("the engine to close", |r| {
        r.app.conversation(&id).is_some_and(|c| !c.engine_live)
    });
    assert_eq!(cost(&r, &id).as_deref(), Some("Cost so far: $0.51"));
    r.send(&id, "Again.");
    r.ended(&id, 1);
    r.drain();
    assert_eq!(cost(&r, &id).as_deref(), Some("Cost so far: $1.02"));
    // After a restart the same total is read back from the transcript.
    let again = Rig::again(r, false);
    let mut app = again.app;
    let t = open_page(&mut app, &format!("{PANEL}.{id}"));
    assert_eq!(
        find(&t, "wb-cost").unwrap()["props"]["text"],
        "Cost so far: $1.02"
    );
}

#[test]
fn replacing_the_key_lets_a_running_reply_finish_and_closes_the_engine_after_it() {
    let mut r = Rig::new("replace-running", &stalling(), Some(fake_key()));
    let id = r.conversation(true, "Work.");
    r.until("the reply to run", |r| {
        r.app
            .conversation(&id)
            .is_some_and(|c| c.phase == Phase::Working)
    });
    r.event("", key::REPLACE, "click", Value::Null);
    r.event("", key::FIELD, "submit", json!(second_key()));
    let c = r.app.conversation(&id).unwrap();
    assert!(
        c.phase == Phase::Working && c.engine_live,
        "the reply is not cut"
    );
    r.event(&id, "wb-stop", "click", Value::Null);
    r.until("the engine to close", |r| {
        r.app.conversation(&id).is_some_and(|c| !c.engine_live)
    });
    assert_no_key(&r, &second_key(), &[&id]);
}

/// The `claude.exe` the engine spec pins, as On-call checked it for the scrub switch.
const SCRUB_CHECKED: &str = "22c67de30d21ccd540329b9c81d045f023338be79ebfbce700be8656bae44a9a";

#[test]
fn the_pinned_claude_program_is_the_one_the_scrub_check_covered() {
    let spec = hideout_acp::claude_agent();
    let pin = spec
        .files
        .iter()
        .find(|f| f.path == "claude.exe")
        .expect("the spec pins claude.exe");
    assert_eq!(
        pin.sha256, SCRUB_CHECKED,
        "the pinned claude.exe changed: On-call checks again that it honours CLAUDE_CODE_SUBPROCESS_ENV_SCRUB=1 (documented option list or strings, never a run), then this constant follows"
    );
}

// ---- The pages, kept for the hub's render tests.

const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-keyroute.json";

fn costed() -> Scenario {
    let turn = vec![
        chunk("Here is the answer."),
        Step::Update(
            json!({"sessionUpdate": "usage_update", "used": 1200, "size": 200000,
                   "cost": {"amount": 0.51, "currency": "USD"}}),
        ),
    ];
    Scenario {
        turns: vec![turn.clone(), turn],
        ..quick()
    }
}

fn contract_panel(tree: &Value) -> hideout_contract::panel::Panel {
    serde_json::from_value(
        json!({"id": "workbench", "slot": "page", "title": "Workbench", "icon": "chat",
               "tree": tree}),
    )
    .unwrap()
}

#[test]
fn the_pages_pass_the_contract_and_are_kept_for_the_hubs_render_tests() {
    let mut kept = serde_json::Map::new();
    let mut dens = Vec::new();

    // No key: today's line.
    let mut r = Rig::new("v-nokey", &quick(), None);
    dens.push(r.w.den.display().to_string());
    let d = r.new_draft();
    kept.insert("new_no_key".into(), r.draft(&d));

    // On this PC, the model still waking: the choice and the waking line.
    let mut r = Rig::build("v-wake", &quick(), Some(fake_key()), true, None);
    dens.push(r.w.den.display().to_string());
    let warm = r.warm.clone().unwrap();
    r.w.machine.hold_loads();
    let d = r.new_draft();
    r.notify("ui.visibility", json!({"panel": PANEL, "state": "visible"}));
    warm.begin(); // (#1946) the page in sight starts none: stand in for the user's wake
    r.until("the wake to begin", |_| warm.warmth() == Warmth::Starting);
    kept.insert("new_runs_on_local".into(), r.draft(&d));
    r.w.machine.let_go();
    r.until("the warm-up", |_| {
        matches!(warm.warmth(), Warmth::Ready { .. })
    });
    r.app.shutdown();

    // On Anthropic: no waking line; Gaming mode changes nothing on the page.
    let mut r = Rig::new("v-draft", &quick(), Some(fake_key()));
    dens.push(r.w.den.display().to_string());
    let d = r.new_draft();
    r.pick_key(&d);
    kept.insert("new_runs_on_key".into(), r.draft(&d));
    r.gaming(true);
    kept.insert("new_gaming_key".into(), r.draft(&d));

    // A key conversation: its header while it starts, then a reply with the cost.
    let mut r = Rig::build("v-key", &costed(), Some(fake_key()), true, None);
    dens.push(r.w.den.display().to_string());
    let key = r.conversation(true, "Summarise this folder.");
    kept.insert("conv_key_header".into(), r.tree(&key));
    r.ended(&key, 0);
    r.drain();
    kept.insert("conv_key_reply".into(), r.tree(&key));
    // The Workbench page with a conversation of each kind after a restart: the model on this
    // PC is asleep.
    let local = r.new_draft();
    r.pick_local(&local);
    r.send(&local, "Summarise this folder.");
    r.ended(&local, 0);
    r.drain();
    r.app.shutdown();
    let mut r = Rig::again(r, true);
    r.app.on_input(Input::Tested(Readiness::Ready));
    kept.insert("workbench_both".into(), r.page());

    // A key reply in progress while Gaming mode is on: Stop, and nothing paused.
    let mut r = Rig::new("v-gaming", &stalling(), Some(fake_key()));
    dens.push(r.w.den.display().to_string());
    let key = r.conversation(true, "Summarise this folder.");
    r.until("the reply to be written", |r| {
        r.tree(&key).to_string().contains("Working.")
    });
    r.gaming(true);
    kept.insert("conv_key_gaming".into(), r.tree(&key));
    r.app.shutdown();

    // (W3-4e) Still waiting for Anthropic: on a first message, and part-way through a reply
    // (words and the cost so far shown, then 45 s of nothing).
    let (mut r, key) = quiet_rig("v-quiet-first", &silent(), true);
    dens.push(r.w.den.display().to_string());
    r.app.wake(r.app.quiet_deadline(&key).unwrap());
    kept.insert("conv_key_still_waiting_first".into(), r.tree(&key));
    r.app.shutdown();
    let mut turn = costed().turns[0].clone();
    turn.push(Step::Stall);
    let sc = Scenario {
        turns: vec![turn],
        ..costed()
    };
    let mut r = Rig::new("v-quiet-mid", &sc, Some(fake_key()));
    dens.push(r.w.den.display().to_string());
    let key = r.conversation(true, "Summarise this folder.");
    r.until("the reply to begin", |r| {
        r.tree(&key).to_string().contains("Cost so far")
    });
    r.drain();
    r.app.wake(r.app.quiet_deadline(&key).unwrap());
    kept.insert("conv_key_still_waiting_mid".into(), r.tree(&key));
    r.app.shutdown();

    // A conversation on this PC: its title and its own model.
    let mut r = Rig::new("v-local", &local_quick(), Some(fake_key()));
    dens.push(r.w.den.display().to_string());
    let local = r.conversation(false, "Summarise this folder.");
    r.ended(&local, 0);
    r.drain();
    kept.insert("conv_local_title".into(), r.tree(&local));
    r.app.shutdown();

    for (name, tree) in &kept {
        hideout_contract::panel::validate(&contract_panel(tree), &hideout_contract::panel::LIMITS)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
    }
    let v = json!({"reply": {"panel": "none", "text": ""}, "pages": kept.clone()});
    let mut text = serde_json::to_string_pretty(&v).unwrap() + "\n";
    // The scratch folder is this run's own: the pages keep a fixed folder.
    for den in dens {
        let escaped = serde_json::to_string(&den).unwrap();
        let fixed = serde_json::to_string(r"C:\Users\fox\fox den").unwrap();
        let (escaped, fixed) = (&escaped[1..escaped.len() - 1], &fixed[1..fixed.len() - 1]);
        // The page also shows the folder shortened from the left, behind an ellipsis.
        let cut = escaped.char_indices().map(|(k, _)| k);
        for k in cut.filter(|k| escaped.len() - k >= 20) {
            text = text.replace(&format!("\u{2026}{}", &escaped[k..]), fixed);
        }
        text = text.replace(escaped, fixed);
    }
    // A folder's group id is a hash of its path: fixed too.
    let mut from = 0;
    while let Some(at) = text[from..].find("wb-lc-f-").map(|k| from + k) {
        text.replace_range(at + 8..at + 24, "0000000000000000");
        from = at + 24;
    }
    assert!(!text.contains("keystart"), "a scratch path is in the pages");
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(VECTORS);
    if std::env::var_os("HIDEOUT_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        on_disk.replace("\r\n", "\n") == text,
        "{} is not what the pages are now; run with HIDEOUT_BLESS=1 and review the diff",
        path.display()
    );
    for n in needles(&fake_key()) {
        assert!(!text.contains(&n), "{n}");
    }
    assert!(text.contains("fox den · Claude with your API key"));
    assert!(text.contains("Cost so far: $0.51"));
    assert!(text.contains("Ready, asleep"));
    // A key conversation's pages never name the model on this PC.
    for page in ["conv_key_header", "conv_key_reply", "conv_key_gaming"] {
        assert!(!kept[page].to_string().contains("qwen"), "{page}");
    }
}

// ---------------------------------------------------------------------------------------------
// (W3-4c) The engine's errors, sorted, in words, and masked.

/// A scenario whose first turn ends with the engine's error `message`, then a plain reply.
fn erroring(message: &str, local: bool) -> Scenario {
    let base = if local { local_quick() } else { quick() };
    Scenario {
        turns: vec![
            vec![Step::Error(hideout_acp::scenario::RpcError {
                code: -32603,
                message: message.into(),
            })],
            vec![chunk("Fine.")],
        ],
        ..base
    }
}

/// A key conversation whose first turn ends with `message`: what it ended with and what the
/// page says (line, tone, Retry).
fn errored(name: &str, message: &str) -> (Rig, String, TurnEnd, (String, String, bool)) {
    let mut r = Rig::new(name, &erroring(message, false), Some(fake_key()));
    let id = r.conversation(true, "Hello.");
    let end = r.ended(&id, 0);
    let words = failed_words(&r, &id);
    (r, id, end, words)
}

/// One failed turn's line: exactly `line`, in `attention`, with Retry, and no key anywhere.
fn assert_error_line(name: &str, message: &str, want: Failure, line: &str) {
    let (r, id, end, (text, tone, retry)) = errored(name, message);
    assert_eq!(end, TurnEnd::Failed(want), "{message}");
    assert_eq!(text, line);
    assert_eq!(tone, "attention");
    assert!(retry, "Retry is drawn");
    // The page's accessible label is the visible text.
    let t = r.tree(&id);
    assert_eq!(find(&t, "t0-why").unwrap()["props"]["text"], line);
    assert_no_key(&r, &fake_key(), &[&id]);
}

#[test]
fn a_rate_limit_says_to_wait_a_minute_and_press_retry() {
    assert_error_line(
        "e429",
        "API Error: 429 {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\"}}",
        Failure::RateLimited,
        "Anthropic is limiting how fast this account can send. Wait a minute, then press Retry. If this keeps coming back, check the limits in your Claude Console account (platform.claude.com, under Limits).",
    );
}

#[test]
fn an_overloaded_service_says_to_wait_a_few_minutes_and_press_retry() {
    assert_error_line(
        "e529",
        "API Error: 529 overloaded_error",
        Failure::Overloaded,
        "Anthropic's service is busy right now. Wait a few minutes, then press Retry.",
    );
}

#[test]
fn a_connect_failure_says_this_pcs_internet_connection() {
    assert_error_line(
        "econnect",
        "Unable to connect to API (ConnectionRefused)",
        Failure::Offline,
        "Can't reach Anthropic. Check this PC's internet connection, then press Retry.",
    );
}

#[test]
fn a_request_that_timed_out_says_this_pcs_internet_connection_too() {
    assert_error_line(
        "etimeout",
        "Request timed out.",
        Failure::Offline,
        "Can't reach Anthropic. Check this PC's internet connection, then press Retry.",
    );
}

#[test]
fn a_refused_key_says_replace_it_and_engines_says_so_until_a_reply_works() {
    let (mut r, id, end, (text, tone, retry)) = errored(
        "e401",
        "API Error: 401 {\"error\":{\"message\":\"invalid x-api-key\"}}",
    );
    assert_eq!(end, TurnEnd::Failed(Failure::KeyRefused));
    assert_eq!(
        text,
        "Anthropic didn't accept your API key. Open Engines on the Workbench page, press Replace key and paste a new key from your Claude Console account, then press Retry here."
    );
    assert_eq!((tone.as_str(), retry), ("attention", true));
    // Engines carries the refusal (the saved key is unchanged, so Replace and Remove stay).
    let page = r.page().to_string();
    assert!(page.contains(key::NOT_ACCEPTED), "{page}");
    // A reply that works ends it.
    r.send(&id, "Again.");
    let end = r.ended(&id, 1);
    assert!(matches!(end, TurnEnd::Stopped(_)), "{end:?}");
    r.drain();
    let page = r.page().to_string();
    assert!(!page.contains(key::NOT_ACCEPTED), "{page}");
    assert_no_key(&r, &fake_key(), &[&id]);
}

#[test]
fn a_disabled_organization_or_a_403_is_the_account_not_the_key_and_engines_keeps_key_saved() {
    for (name, message) in [
        ("edisabled", "This organization has been disabled."),
        ("edisabled2", "Error: disabled organization"),
        ("edisabled3", "disabled api key authentication"),
        (
            "e403",
            "API Error: 403 {\"error\":{\"type\":\"permission_error\"}}",
        ),
    ] {
        let (r, id, end, (text, tone, retry)) = errored(name, message);
        assert_eq!(end, TurnEnd::Failed(Failure::AccountRefused), "{message}");
        assert_eq!(
            text,
            "Anthropic says your account can't do this with your API key right now. Sign in to your Claude Console account (platform.claude.com) to see why, then press Retry."
        );
        assert_eq!((tone.as_str(), retry), ("attention", true));
        // The key is not what is wrong: Engines still says "Key saved".
        let page = r.page().to_string();
        assert!(page.contains("Key saved"), "{page}");
        assert!(!page.contains(key::NOT_ACCEPTED), "{page}");
        assert_no_key(&r, &fake_key(), &[&id]);
    }
}

#[test]
fn a_credit_balance_error_says_to_add_credit() {
    assert_error_line(
        "ecredit",
        "Your credit balance is too low to access the Anthropic API. Please go to Plans & Billing.",
        Failure::OutOfCredit,
        "Your Anthropic account is out of credit. Add credit in your Claude Console account (platform.claude.com, under Billing), then press Retry.",
    );
}

/// The key as an engine might echo it back: whole, in capitals, glued to a word.
fn echoed(key: &str) -> String {
    format!(
        "Bad request: x-api-key was {key}, then {}, then key=Bearer-{key}",
        key.to_uppercase()
    )
}

/// No needle of `key` in any case in `hay`.
fn assert_not_in_any_case(hay: &str, key: &str, what: &str) {
    let hay = hay.to_lowercase();
    for n in needles(key) {
        assert!(!hay.contains(&n.to_lowercase()), "{n:?} is in {what}");
    }
}

#[test]
fn an_unknown_error_is_kept_as_today_with_a_key_shaped_word_hidden() {
    let key = fake_key();
    let (r, id, end, (text, tone, retry)) = errored("eother", &echoed(&key));
    let TurnEnd::Failed(Failure::Other(kept)) = end.clone() else {
        panic!("{end:?}")
    };
    // What is kept is masked, not only what is drawn.
    assert!(kept.contains("[hidden]"), "{kept}");
    assert_not_in_any_case(&kept, &key, "the kept failure");
    // Today's line, with the masked text, and Retry.
    assert!(
        text.starts_with("Claude stopped with an error: Bad request: x-api-key was [hidden]"),
        "{text}"
    );
    assert!(
        text.ends_with(
            ". Press Retry. If the same error comes back, start a new conversation in this folder; this one stays here to read."
        ),
        "{text}"
    );
    assert_eq!((tone.as_str(), retry), ("attention", true));
    assert_not_in_any_case(&text, &key, "the failed turn's line");
    assert_no_key(&r, &key, &[&id]);
    // Every file the app wrote, in any case.
    let mut files = Vec::new();
    files_under(&r.w.root, &mut files);
    for f in files {
        if f.file_name().is_some_and(|n| n == "sc.json" || n == FAKE) {
            continue;
        }
        let bytes = std::fs::read(&f).unwrap_or_default();
        assert_not_in_any_case(
            &String::from_utf8_lossy(&bytes),
            &key,
            &f.display().to_string(),
        );
    }
    for line in LOG.get_or_init(Default::default).lock().unwrap().iter() {
        assert_not_in_any_case(line, &key, "a log line");
    }
}

#[test]
fn a_conversation_on_this_pc_masks_its_error_text_too() {
    let key = fake_key();
    let mut r = Rig::new(
        "elocal",
        &erroring(&format!("Server said: {key} is not valid here"), true),
        Some(key.clone()),
    );
    let id = r.conversation(false, "Hello.");
    let end = r.ended(&id, 0);
    let TurnEnd::Failed(Failure::Other(kept)) = &end else {
        panic!("{end:?}")
    };
    assert!(kept.contains("[hidden]"), "{kept}");
    assert_not_in_any_case(kept, &key, "the kept failure");
    let (text, _, retry) = failed_words(&r, &id);
    assert!(text.contains("[hidden]") && retry, "{text}");
    assert_not_in_any_case(&text, &key, "the line");
    assert_no_key(&r, &key, &[&id]);
}

#[test]
fn text_a_log_held_before_the_mask_is_masked_again_at_the_draw() {
    use hideout_workbench::page::failure_words_for;
    let key = fake_key();
    for route in [true, false] {
        let raw = Failure::Other(format!("old line with {} in it", key.to_uppercase()));
        let words = failure_words_for(&raw, "Claude", route);
        assert!(words.contains("[hidden]"), "{words}");
        assert_not_in_any_case(&words, &key, "the line");
    }
}

// ---- The pages kept for the hub's render tests (W3-4c).

const ERROR_VECTORS: &str = "../hideout-panels/tests/vectors/workbench-keyerrors.json";

/// A key conversation whose first turn failed one way, as its page reads then.
fn failed_page(name: &str, sc: &Scenario, vault: impl FnOnce(&mut Vault)) -> (Value, String) {
    let mut r = Rig::new(name, sc, Some(fake_key()));
    vault(&mut r.vault);
    let id = r.conversation(true, "Summarise this folder.");
    r.until("the turn to fail", |r| end_of(&r.app, &id, 0).is_some());
    r.drain();
    let tree = r.tree(&id);
    let den = r.w.den.display().to_string();
    assert_no_key(&r, &fake_key(), &[&id]);
    r.app.shutdown();
    (tree, den)
}

#[test]
fn the_error_pages_pass_the_contract_and_are_kept_for_the_hubs_render_tests() {
    let mut kept = serde_json::Map::new();
    let mut dens = Vec::new();
    let mut add = |key: &str, (tree, den): (Value, String)| {
        kept.insert(key.into(), tree);
        dens.push(den);
    };
    add(
        "needs_key",
        failed_page("v-needs", &quick(), |v| v.value = None),
    );
    add(
        "not_allowed",
        failed_page("v-denied", &quick(), |v| v.fail = Some(5)),
    );
    add(
        "key_unreadable",
        failed_page("v-broken", &quick(), |v| v.fail = Some(6)),
    );
    for (key, message) in [
        ("key_refused", "API Error: 401 invalid x-api-key"),
        (
            "out_of_credit",
            "Your credit balance is too low to access the Anthropic API.",
        ),
        ("offline", "Unable to connect to API (ConnectionRefused)"),
        ("rate_limited", "API Error: 429 rate_limit_error"),
        ("overloaded", "API Error: 529 overloaded_error"),
    ] {
        add(
            key,
            failed_page(&format!("v-{key}"), &erroring(message, false), |_| {}),
        );
    }
    add(
        "account_refused",
        failed_page(
            "v-account",
            &erroring("This organization has been disabled.", false),
            |_| {},
        ),
    );
    // An unknown error that echoed a key-shaped word (the fake one, in capitals too).
    add(
        "other_masked",
        failed_page("v-other", &erroring(&echoed(&fake_key()), false), |_| {}),
    );
    for (name, tree) in &kept {
        hideout_contract::panel::validate(&contract_panel(tree), &hideout_contract::panel::LIMITS)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
    }
    let v = json!({"reply": {"panel": "none", "text": ""}, "pages": kept});
    let mut text = serde_json::to_string_pretty(&v).unwrap() + "\n";
    for den in dens {
        let escaped = serde_json::to_string(&den).unwrap();
        let fixed = serde_json::to_string(r"C:\Users\fox\fox den").unwrap();
        let (escaped, fixed) = (&escaped[1..escaped.len() - 1], &fixed[1..fixed.len() - 1]);
        let cut = escaped.char_indices().map(|(k, _)| k);
        for k in cut.filter(|k| escaped.len() - k >= 20) {
            text = text.replace(&format!("\u{2026}{}", &escaped[k..]), fixed);
        }
        text = text.replace(escaped, fixed);
    }
    assert!(!text.contains("keystart"), "a scratch path is in the pages");
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(ERROR_VECTORS);
    if std::env::var_os("HIDEOUT_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        on_disk.replace("\r\n", "\n") == text,
        "{} is not what the pages are now; run with HIDEOUT_BLESS=1 and review the diff",
        path.display()
    );
    // No key, whole or in part, in any case; only the placeholder shows.
    let lower = text.to_lowercase();
    for n in needles(&fake_key()) {
        assert!(!lower.contains(&n.to_lowercase()), "{n}");
    }
    assert!(text.contains("[hidden]"));
}

// ---- (W3-4c, after review) Routes, replies and the key's generation.

/// A conversation on this PC whose first turn ends with the engine's error `message`.
fn local_error(name: &str, message: &str) -> (Rig, String, TurnEnd, String) {
    let mut r = Rig::new(name, &erroring(message, true), Some(fake_key()));
    let id = r.conversation(false, "Hello.");
    let end = r.ended(&id, 0);
    let (text, tone, retry) = failed_words(&r, &id);
    assert_eq!((tone.as_str(), retry), ("attention", true));
    (r, id, end, text)
}

#[test]
fn a_local_conversation_never_blames_anthropic_or_the_internet_for_its_model() {
    let drop_line = "Claude couldn't reach the model on this PC. Press Retry. If it fails again, open Engines and press Test.";
    let busy_line = "The model on this PC is busy. Wait a moment, then press Retry. If it fails again, open Engines and press Test.";
    for (name, message, want, line) in [
        (
            "l-conn",
            "Unable to connect to API (ConnectionRefused)",
            Failure::Offline,
            drop_line,
        ),
        ("l-time", "Request timed out.", Failure::Offline, drop_line),
        (
            "l-429",
            "API Error: 429 rate_limit_error",
            Failure::RateLimited,
            busy_line,
        ),
        (
            "l-529",
            "API Error: 529 overloaded_error",
            Failure::Overloaded,
            busy_line,
        ),
    ] {
        let (r, id, end, text) = local_error(name, message);
        assert_eq!(end, TurnEnd::Failed(want), "{message}");
        assert_eq!(text, line);
        assert!(
            !text.contains("Anthropic") && !text.contains("internet"),
            "{text}"
        );
        assert_no_key(&r, &fake_key(), &[&id]);
    }
}

#[test]
fn the_key_route_keeps_its_anthropic_lines_and_the_local_route_has_its_own() {
    use hideout_workbench::page::failure_words_for;
    for f in [Failure::Offline, Failure::RateLimited, Failure::Overloaded] {
        let key = failure_words_for(&f, "Claude", true);
        let local = failure_words_for(&f, "Claude", false);
        assert!(key.contains("Anthropic"), "{key}");
        assert!(
            !local.contains("Anthropic") && !local.contains("internet"),
            "{local}"
        );
        assert_ne!(key, local);
    }
}

/// A key conversation whose turns are: refused, an end with no reply, a reply cut at
/// `max_tokens`.
fn refused_then(second: Vec<Step>, third: Vec<Step>) -> Scenario {
    Scenario {
        turns: vec![
            vec![Step::Error(hideout_acp::scenario::RpcError {
                code: -32603,
                message: "API Error: 401 invalid x-api-key".into(),
            })],
            second,
            third,
        ],
        ..quick()
    }
}

#[test]
fn engines_refused_row_clears_only_when_a_reply_came_back() {
    // A fake bad key; turn 2 ends `end_turn` with nothing said, turn 3 says something and is
    // cut at `max_tokens`, turn 4 (below) ends `refusal` after a reply.
    let mut sc = refused_then(
        vec![],
        vec![chunk("Part of an answer."), Step::Stop("max_tokens".into())],
    );
    sc.turns
        .push(vec![chunk("No."), Step::Stop("refusal".into())]);
    sc.turns
        .push(vec![Step::Error(hideout_acp::scenario::RpcError {
            code: -32603,
            message: "API Error: 401 invalid x-api-key".into(),
        })]);
    sc.turns.push(vec![Step::Stop("cancelled".into())]);
    let mut r = Rig::new("refused-clears", &sc, Some(fake_key()));
    let id = r.conversation(true, "Hello.");
    assert_eq!(r.ended(&id, 0), TurnEnd::Failed(Failure::KeyRefused));
    assert!(r.page().to_string().contains(key::NOT_ACCEPTED));
    // An end with no reply says nothing about the key.
    r.send(&id, "Again.");
    assert_eq!(r.ended(&id, 1), TurnEnd::Stopped("end_turn".into()));
    r.drain();
    assert!(
        r.page().to_string().contains(key::NOT_ACCEPTED),
        "a turn with no reply cleared the refused row"
    );
    // A reply cut short still shows Anthropic took the key.
    r.send(&id, "More.");
    assert_eq!(r.ended(&id, 2), TurnEnd::Stopped("max_tokens".into()));
    r.drain();
    assert!(!r.page().to_string().contains(key::NOT_ACCEPTED));
    // Refused again; a `refusal` that carried a reply clears it too.
    r.send(&id, "Third.");
    assert_eq!(r.ended(&id, 3), TurnEnd::Stopped("refusal".into()));
    r.drain();
    assert!(!r.page().to_string().contains(key::NOT_ACCEPTED));
    // And an end that was a cancel with nothing said does not clear a refusal.
    r.send(&id, "Fourth.");
    assert_eq!(r.ended(&id, 4), TurnEnd::Failed(Failure::KeyRefused));
    assert!(r.page().to_string().contains(key::NOT_ACCEPTED));
    r.send(&id, "Fifth.");
    r.ended(&id, 5);
    r.drain();
    assert!(r.page().to_string().contains(key::NOT_ACCEPTED));
    assert_no_key(&r, &fake_key(), &[&id]);
}

#[test]
fn an_old_keys_turn_that_ends_refused_after_a_replace_says_nothing_of_the_new_key() {
    let card = Step::Permission(json!({
    "toolCall": {"toolCallId": "t-write", "title": "Write a.txt", "kind": "edit",
        "content": [{"type": "diff", "path": "a.txt", "oldText": null, "newText": "x\n"}]},
    "options": [
        {"optionId": "a1", "name": "Allow", "kind": "allow_once"},
        {"optionId": "r1", "name": "Reject", "kind": "reject_once"}
    ]}));
    let sc = Scenario {
        turns: vec![vec![
            card,
            Step::Error(hideout_acp::scenario::RpcError {
                code: -32603,
                message: "API Error: 401 invalid x-api-key".into(),
            }),
        ]],
        ..quick()
    };
    let mut r = Rig::new("stale-key", &sc, Some(fake_key()));
    let id = r.conversation(true, "Write a.txt.");
    r.until("the card", |r| {
        r.app
            .conversation(&id)
            .is_some_and(|c| c.thread.waiting() > 0)
    });
    // The user replaces the key while the old key's reply waits.
    r.event("", key::REPLACE, "click", Value::Null);
    r.event("", key::FIELD, "submit", json!(second_key()));
    // The old key's turn then ends refused: it says nothing about the new key.
    r.event(&id, "t0-0-o0", "click", Value::Null);
    assert_eq!(r.ended(&id, 0), TurnEnd::Failed(Failure::KeyRefused));
    r.drain();
    let page = r.page().to_string();
    assert!(!page.contains(key::NOT_ACCEPTED), "{page}");
    assert!(page.contains("Key saved"), "{page}");
    assert_no_key(&r, &fake_key(), &[&id]);
    assert_no_key(&r, &second_key(), &[&id]);
}

#[test]
fn a_short_key_shaped_echo_is_hidden_on_the_page_in_any_case() {
    let (r, id, end, (text, _, _)) = errored(
        "eshort",
        "Bad request: header Bearer-sk-ant-api03-ab and x-SK-ANT-q and key:xsk-ant-api03-zz",
    );
    assert!(matches!(end, TurnEnd::Failed(Failure::Other(_))), "{end:?}");
    assert!(!text.to_lowercase().contains("sk-ant"), "{text}");
    assert_eq!(text.matches("[hidden]").count(), 3, "{text}");
    assert_no_key(&r, &fake_key(), &[&id]);
}

// ---------------------------------------------------------------------------------------------
// (W3-4d) What the engine sends back is masked at one choke point, a key split across stream
// chunks included, on both routes.

fn update_step(v: Value) -> Step {
    Step::Update(v)
}

fn thought(t: &str) -> Step {
    update_step(
        json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": t}}),
    )
}

/// A scenario whose first turn is `steps`.
fn streaming(steps: Vec<Step>) -> Scenario {
    Scenario {
        turns: vec![steps, vec![chunk("Next.")]],
        ..quick()
    }
}

/// A key conversation whose first turn streams `steps`, ended; nothing of the fake key anywhere
/// the test can capture (the page, the hub's messages, the logs, every file of the app), in any
/// case.
fn streamed(name: &str, steps: Vec<Step>) -> (Rig, String) {
    let key = fake_key();
    let mut r = Rig::new(name, &streaming(steps), Some(key.clone()));
    let id = r.conversation(true, "Hello.");
    r.ended(&id, 0);
    r.drain();
    assert_no_key(&r, &key, &[&id]);
    let mut hay = vec![r.page().to_string(), r.tree(&id).to_string()];
    hay.extend(
        LOG.get_or_init(Default::default)
            .lock()
            .unwrap()
            .iter()
            .cloned(),
    );
    let mut files = Vec::new();
    files_under(&r.w.root, &mut files);
    for f in files {
        if f.file_name().is_some_and(|n| n == "sc.json" || n == FAKE) {
            continue;
        }
        hay.push(String::from_utf8_lossy(&std::fs::read(&f).unwrap_or_default()).into());
    }
    for h in &hay {
        assert_not_in_any_case(h, &key, "something the app kept");
    }
    (r, id)
}

fn tool_of(r: &Rig, id: &str) -> hideout_acp::model::ToolCall {
    let c = r.app.conversation(id).unwrap();
    c.thread.turns[0]
        .items
        .iter()
        .find_map(|i| match i {
            Item::Tool(t) => Some(t.clone()),
            _ => None,
        })
        .expect("a tool call")
}

#[test]
fn a_key_in_the_engines_reply_is_hidden_whole_split_in_two_or_three_and_at_the_end() {
    let key = fake_key();
    let (a, b) = key.split_at(5);
    let (b1, b2) = b.split_at(20);
    for (name, steps, want) in [
        (
            "owhole",
            vec![
                chunk("The value is "),
                chunk(&key),
                chunk(" and that is all."),
            ],
            "The value is [hidden] and that is all.",
        ),
        (
            "otwo",
            vec![
                chunk("The value is "),
                chunk(a),
                chunk(b),
                chunk(" and that is all."),
            ],
            "The value is [hidden] and that is all.",
        ),
        (
            "othree",
            vec![
                chunk("The value is "),
                chunk(a),
                chunk(b1),
                chunk(b2),
                chunk(" and that is all."),
            ],
            "The value is [hidden] and that is all.",
        ),
        (
            "oend",
            vec![chunk("The value is "), chunk(a), chunk(b)],
            "The value is [hidden]",
        ),
        (
            "ocase",
            vec![
                chunk("The value is "),
                chunk(&key.to_uppercase()),
                chunk(" ok."),
            ],
            "The value is [hidden] ok.",
        ),
    ] {
        let (r, id) = streamed(name, steps);
        assert_eq!(reply(&r.app, &id, 0), want, "{name}");
    }
}

#[test]
fn a_key_in_a_thought_a_tool_title_terminal_output_and_raw_input_is_hidden() {
    let key = fake_key();
    let (a, b) = key.split_at(9);
    let (r, id) = streamed(
        "otool",
        vec![
            thought("I should print "),
            thought(a),
            thought(b),
            thought(" now."),
            update_step(json!({"sessionUpdate": "tool_call", "toolCallId": "t1",
                "title": format!("Run echo {key}"), "kind": "execute", "status": "in_progress",
                "rawInput": {"command": format!("echo {key}"), "env": {"K": key.clone()}}})),
            update_step(
                json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1",
                "status": "completed",
                "content": [{"type": "content",
                    "content": {"type": "text", "text": format!("out {key}\ndone")}}],
                "rawOutput": {"stdout": format!("{key}\n")},
                "_meta": {"terminal_output": {"terminal_id": "x", "data": format!("data {key}")}}}),
            ),
            chunk("Finished."),
        ],
    );
    let c = r.app.conversation(&id).unwrap();
    let items = &c.thread.turns[0].items;
    assert_eq!(
        items[0],
        Item::Thought("I should print [hidden] now.".into())
    );
    let t = tool_of(&r, &id);
    assert_eq!(t.title, "Run echo [hidden]");
    assert_eq!(t.text, vec!["out [hidden]\ndone".to_string()]);
    assert_eq!(t.raw_input.unwrap()["env"]["K"], "[hidden]");
    assert_eq!(reply(&r.app, &id, 0), "Finished.");
}

#[test]
fn a_long_reply_with_no_key_arrives_whole_in_order_and_ends_at_once() {
    let words: Vec<String> = (0..300).map(|i| format!("word{i} ")).collect();
    let mut steps: Vec<Step> = words.iter().map(|w| chunk(w)).collect();
    // The last chunk ends mid-word and may look like a stem's start: it still arrives, at the end.
    steps.push(chunk("and the end sk"));
    let want = format!("{}and the end sk", words.concat());
    let (r, id) = streamed("olong", steps);
    assert_eq!(reply(&r.app, &id, 0), want);
}

#[test]
fn a_conversation_on_this_pc_masks_the_engines_text_too() {
    let key = fake_key();
    let (a, b) = key.split_at(6);
    let sc = Scenario {
        turns: vec![vec![chunk("Say "), chunk(a), chunk(b), chunk(" please.")]],
        ..local_quick()
    };
    let mut r = Rig::new("olocal", &sc, None);
    let id = r.conversation(false, "Hello.");
    r.ended(&id, 0);
    r.drain();
    assert_eq!(reply(&r.app, &id, 0), "Say [hidden] please.");
    assert_no_key(&r, &key, &[&id]);
}

#[test]
fn words_that_only_look_like_a_key_are_not_mangled_on_the_page() {
    let said = "Keys start with sk-ant- and the word sk-ant alone, task-ant and a hash 4f9c2a7e1b3d5f6a8c0e2b4d6f8a0c1e3b5d7f9a.";
    let (r, id) = streamed("oprose", vec![chunk("Keys start "), chunk(&said[11..])]);
    assert_eq!(reply(&r.app, &id, 0), format!("Keys start {}", &said[11..]));
}

#[test]
fn a_log_kept_before_the_mask_is_drawn_masked_too() {
    use hideout_workbench::conversation::Conversation;
    use hideout_workbench::transcript;
    let key = fake_key();
    let upd = |u: Value| json!({"dir": "in", "kind": "update", "session": "old", "update": u});
    let lines = vec![
        transcript::prompt_line(&format!("my key is {key}")),
        upd(json!({"sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": format!("Said {key} and {}.", key.to_uppercase())}})),
        upd(
            json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "kind": "execute",
            "status": "completed", "title": format!("Run {key}"),
            "rawInput": {"command": format!("echo {key}")},
            "content": [{"type": "content", "content": {"type": "text", "text": format!("out {key}")}}]}),
        ),
        upd(json!({"sessionUpdate": "plan",
            "entries": [{"content": format!("use {key}"), "priority": "high", "status": "pending"}]})),
        transcript::end_line(&TurnEnd::Stopped("end_turn".into())),
    ];
    let mut c = Conversation::new(scratch("oldlog"), "Claude", "default");
    c.session = Some("old".into());
    transcript::fold(&mut c, &lines);
    // The old text really is in the thread as it was kept.
    assert!(format!("{:?}", c.thread).contains(&key));
    let page = service::conversation_tree(&c).to_string();
    assert_not_in_any_case(&page, &key, "the page of an old log");
    assert!(page.matches("[hidden]").count() >= 4, "{page}");
}

// ---- (W3-4e) Still waiting for Anthropic: window-free, a hand clock (the deadline is read and the
// app's `wake` is called with it), no real sleeps. What must hold: a key conversation that is
// working with nothing heard for 45 s says so, once, in the status line, in these words and no
// others; anything the engine says (but not its stderr) puts the line back and starts the count
// again; it is never there for a conversation on this PC, nor while a tool, a card, compaction,
// a start, a wait for room or a pause is the reason for the quiet; Stop, the end of the turn, a
// failure, the engine ending and a delete clear it at once and leave no deadline.

const STILL: &str = "Still waiting for Anthropic. The reply may still come. To give up, press \
                     Stop; your message stays here.";
const FORTY_FIVE: Duration = Duration::from_secs(45);

/// A turn that says nothing until it is stopped.
fn silent() -> Scenario {
    Scenario {
        turns: vec![vec![Step::Stall]],
        ..quick()
    }
}

fn local_silent() -> Scenario {
    Scenario {
        session: local_quick().session,
        ..silent()
    }
}

/// A conversation whose turn is open and whose engine is silent, its deadline set.
fn quiet_rig(name: &str, sc: &Scenario, key: bool) -> (Rig, String) {
    let mut r = Rig::new(name, sc, Some(fake_key()));
    let id = r.conversation(key, "Hello.");
    r.until("the turn to run", |r| {
        r.app.engine_gen(&id).is_some()
            && r.app
                .conversation(&id)
                .is_some_and(|c| c.phase == Phase::Working && c.session.is_some())
    });
    r.drain();
    (r, id)
}

/// Says `ev` as the conversation's engine.
fn tell(r: &mut Rig, id: &str, ev: EngineEvent) {
    let gen = r.app.engine_gen(id).expect("a running engine");
    r.app.on_input(Input::Engine {
        id: id.to_string(),
        gen,
        ev,
    });
}

fn session_of(r: &Rig, id: &str) -> String {
    r.app.conversation(id).unwrap().session.clone().unwrap()
}

fn news(r: &mut Rig, id: &str, update: Value) {
    let session = session_of(r, id);
    tell(r, id, EngineEvent::Update { session, update });
}

/// The status line's words and tone, and whether it is announced.
fn state(r: &Rig, id: &str) -> (String, String) {
    let t = r.tree(id);
    let n = find(&t, "wb-state").expect("the status line");
    assert_eq!(n["props"]["live"], json!(true));
    (
        n["props"]["value"].as_str().unwrap().to_string(),
        n["props"]["tone"].as_str().unwrap().to_string(),
    )
}

fn working(r: &Rig, id: &str) {
    assert_eq!(
        state(r, id),
        ("Claude is working".to_string(), "active".to_string())
    );
}

fn far() -> Instant {
    Instant::now() + Duration::from_secs(3600)
}

fn tool(status: &str) -> Value {
    json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read a file",
           "kind": "read", "status": status})
}

#[test]
fn a_key_conversation_arms_its_quiet_time_when_the_turn_starts() {
    let before = Instant::now();
    let (r, id) = quiet_rig("quiet-arm", &silent(), true);
    let after = Instant::now();
    let d = r.app.quiet_deadline(&id).expect("a deadline");
    assert!(d >= before + FORTY_FIVE && d <= after + FORTY_FIVE, "{d:?}");
    working(&r, &id);
    // It is the app's one next wake (nothing else is due: no held page, no idle close).
    assert!(r.app.next_wake().is_some_and(|w| w <= d));
}

#[test]
fn news_moves_the_quiet_time_but_a_stderr_line_does_not() {
    let (mut r, id) = quiet_rig("quiet-news", &silent(), true);
    let first = r.app.quiet_deadline(&id).unwrap();

    // A line the engine logs is not progress: nothing moves, however often it comes.
    for _ in 0..3 {
        tell(&mut r, &id, EngineEvent::Stderr("retrying in 8 s".into()));
    }
    assert_eq!(r.app.quiet_deadline(&id), Some(first));

    let session = session_of(&r, &id);
    let kinds: Vec<(&str, Value)> = vec![
        (
            "text",
            json!({"sessionUpdate": "agent_message_chunk",
                   "content": {"type": "text", "text": "Hm."}}),
        ),
        (
            "thought",
            json!({"sessionUpdate": "agent_thought_chunk",
                   "content": {"type": "text", "text": "Let me think."}}),
        ),
        ("tool update", tool("completed")),
        (
            "plan",
            json!({"sessionUpdate": "plan", "entries": [
                {"content": "Look", "priority": "medium", "status": "pending"}]}),
        ),
        (
            "usage",
            json!({"sessionUpdate": "usage_update", "used": 12, "size": 1000}),
        ),
        (
            "mode",
            json!({"sessionUpdate": "current_mode_update", "currentModeId": "default"}),
        ),
        (
            "title",
            json!({"sessionUpdate": "session_info_update", "title": "A title"}),
        ),
    ];
    let mut last = first;
    for (what, update) in kinds {
        let t = Instant::now();
        news(&mut r, &id, update);
        let d = r
            .app
            .quiet_deadline(&id)
            .unwrap_or_else(|| panic!("{what}: no deadline"));
        assert!(d >= t + FORTY_FIVE && d != last, "{what}: did not move");
        last = d;
    }

    // A card clears it (a card is waiting for the user); its expiry arms it again.
    let params = json!({"toolCall": {"toolCallId": "c1", "title": "Edit a file", "kind": "edit",
        "status": "pending"},
        "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                    {"optionId": "reject", "name": "No", "kind": "reject_once"}]});
    tell(
        &mut r,
        &id,
        EngineEvent::Permission {
            session: session.clone(),
            ticket: 41,
            params,
        },
    );
    assert_eq!(r.app.quiet_deadline(&id), None, "a card is waiting");
    let t = Instant::now();
    tell(
        &mut r,
        &id,
        EngineEvent::PermissionExpired {
            session: session.clone(),
            ticket: 41,
        },
    );
    let d = r
        .app
        .quiet_deadline(&id)
        .expect("armed after the card expired");
    assert!(d >= t + FORTY_FIVE);

    // The engine moving the mode or the model by itself is news too (put back, not paused).
    for (what, ev) in [
        (
            "mode",
            EngineEvent::ModeLeft {
                session: session.clone(),
                mode: "auto".into(),
            },
        ),
        (
            "model",
            EngineEvent::ModelLeft {
                session,
                model: "opus".into(),
            },
        ),
    ] {
        let t = Instant::now();
        tell(&mut r, &id, ev);
        assert!(!r.app.conversation(&id).unwrap().held(), "{what}: paused");
        let d = r
            .app
            .quiet_deadline(&id)
            .unwrap_or_else(|| panic!("{what}: no deadline"));
        assert!(d >= t + FORTY_FIVE, "{what}: did not move");
    }
}

#[test]
fn it_says_so_once_at_45_seconds_in_these_words_and_the_next_news_takes_it_back() {
    let (mut r, id) = quiet_rig("quiet-fire", &silent(), true);
    let d = r.app.quiet_deadline(&id).unwrap();
    // One second early: nothing.
    r.app.wake(d - Duration::from_secs(1));
    working(&r, &id);
    assert_eq!(r.app.quiet_deadline(&id), Some(d));

    r.app.wake(d);
    assert_eq!(state(&r, &id), (STILL.to_string(), "active".to_string()));
    // Fires once: no deadline is left, and a later wake changes nothing.
    assert_eq!(r.app.quiet_deadline(&id), None);
    r.app.wake(far());
    assert_eq!(state(&r, &id), (STILL.to_string(), "active".to_string()));
    // Visible text and accessible text are one string; Stop is still there.
    let t = r.tree(&id);
    let n = find(&t, "wb-state").unwrap();
    assert_eq!(n["props"]["value"], json!(STILL));
    assert!(n["props"].get("description").is_none() && n["props"].get("hint").is_none());
    assert!(find(&t, "wb-stop").is_some());
    // Nothing of it is written anywhere: not the transcript, not the page of the list.
    assert!(!r.page().to_string().contains("Still waiting"));
    let mut files = Vec::new();
    files_under(&r.w.root, &mut files);
    for f in files {
        if f.file_name().is_some_and(|n| n == FAKE) {
            continue;
        }
        let text = String::from_utf8_lossy(&std::fs::read(&f).unwrap_or_default()).into_owned();
        assert!(!text.contains("Still waiting"), "{}", f.display());
    }

    // The next thing the engine says puts "working" back and counts 45 s again.
    let t = Instant::now();
    news(
        &mut r,
        &id,
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Hi."}}),
    );
    working(&r, &id);
    assert!(r.app.quiet_deadline(&id).unwrap() >= t + FORTY_FIVE);
    // And it can be said again after another quiet 45 s.
    let d = r.app.quiet_deadline(&id).unwrap();
    r.app.wake(d);
    assert_eq!(state(&r, &id).0, STILL);
}

#[test]
fn a_conversation_on_this_pc_never_says_it() {
    let (mut r, id) = quiet_rig("quiet-local", &local_silent(), false);
    assert!(!r.app.conversation(&id).unwrap().key_route);
    assert_eq!(r.app.quiet_deadline(&id), None);
    r.app.wake(far());
    working(&r, &id);
    news(
        &mut r,
        &id,
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Hi."}}),
    );
    assert_eq!(r.app.quiet_deadline(&id), None);
    r.app.wake(far());
    working(&r, &id);
}

#[test]
fn it_is_never_there_while_a_tool_a_card_or_compaction_runs_or_while_the_reply_cannot_begin() {
    // A tool that is pending or in progress: no deadline; its end arms one again.
    let (mut r, id) = quiet_rig("quiet-tool", &silent(), true);
    for status in ["pending", "in_progress"] {
        news(&mut r, &id, tool(status));
        assert_eq!(r.app.quiet_deadline(&id), None, "{status}");
        r.app.wake(far());
        working(&r, &id);
    }
    news(
        &mut r,
        &id,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed"}),
    );
    assert!(r.app.quiet_deadline(&id).is_some(), "the tool ended");

    // A card waiting for the user.
    let session = session_of(&r, &id);
    let params = json!({"toolCall": {"toolCallId": "c1", "title": "Edit a file", "kind": "edit",
        "status": "pending"},
        "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]});
    tell(
        &mut r,
        &id,
        EngineEvent::Permission {
            session,
            ticket: 9,
            params,
        },
    );
    assert_eq!(r.app.quiet_deadline(&id), None);
    r.app.wake(far());
    assert_eq!(state(&r, &id).0, "Waiting for you: 1 card");

    // Compaction.
    let (mut r, id) = quiet_rig("quiet-compact", &silent(), true);
    news(
        &mut r,
        &id,
        json!({"sessionUpdate": "tool_call", "toolCallId": "k1", "title": "Compact conversation",
               "kind": "think", "status": "in_progress"}),
    );
    assert_eq!(r.app.quiet_deadline(&id), None);
    r.app.wake(far());
    assert_eq!(state(&r, &id).0, "Compacting\u{2026}");

    // Starting: the hub has not yet given the key.
    let mut r = Rig::new("quiet-start", &silent(), Some(fake_key()));
    r.hold = true;
    let id = r.conversation(true, "Hello.");
    assert_eq!(r.app.quiet_deadline(&id), None);
    r.app.wake(far());
    assert_eq!(state(&r, &id).0, "Starting Claude\u{2026}");
    r.event(&id, "wb-stop", "click", Value::Null);

    // Waiting for room: the one live engine is busy with another conversation.
    let mut r = Rig::build(
        "quiet-room",
        &silent(),
        Some(fake_key()),
        false,
        Some(Lifecycle::new(Duration::from_secs(600), 1)),
    );
    let first = r.conversation(true, "One.");
    r.until("the first to run", |r| {
        r.app.quiet_deadline(&first).is_some()
    });
    let second = r.conversation(true, "Two.");
    r.drain();
    assert!(r.app.conversation(&second).unwrap().waiting_room);
    assert_eq!(r.app.quiet_deadline(&second), None);
    r.app.wake(far());
    assert!(!state(&r, &second).0.starts_with("Still waiting"));
    assert!(
        r.app.quiet_deadline(&first).is_none(),
        "the first one fired"
    );
    assert_eq!(state(&r, &first).0, STILL);

    // Paused: the engine left its model and wouldn't go back.
    let sc = Scenario {
        config_error: Some(hideout_acp::scenario::RpcError {
            code: -32602,
            message: "no".into(),
        }),
        ..silent()
    };
    let (mut r, id) = quiet_rig("quiet-paused", &sc, true);
    let session = session_of(&r, &id);
    tell(
        &mut r,
        &id,
        EngineEvent::ModelLeft {
            session,
            model: "opus".into(),
        },
    );
    assert!(r.app.conversation(&id).unwrap().held());
    assert_eq!(r.app.quiet_deadline(&id), None);
    r.app.wake(far());
    assert_eq!(state(&r, &id).0, "Messages paused");
}

#[test]
fn a_deadline_older_than_a_pause_or_a_card_shows_no_line_when_it_comes() {
    use hideout_workbench::conversation::Notice;
    // A pause that began with no word from the engine (the deadline is still armed) is there
    // when the deadline comes: no line, and lifting it later brings none back (the deadline
    // fired once and is gone).
    let (mut r, id) = quiet_rig("quiet-stale-pause", &silent(), true);
    assert!(r.app.quiet_deadline(&id).is_some());
    r.app.conversation_mut(&id).unwrap().notice = Some(Notice::ModelStuck {
        left: "opus".into(),
        back: "sonnet".into(),
    });
    r.app.wake(far());
    assert!(!r.app.conversation(&id).unwrap().still_waiting);
    r.app.conversation_mut(&id).unwrap().notice = None;
    r.app.wake(far());
    assert!(!r.app.conversation(&id).unwrap().still_waiting);
    assert_ne!(state(&r, &id).0, STILL);

    // The route is the same rule.
    let (mut r, id) = quiet_rig("quiet-stale-route", &silent(), true);
    r.app.conversation_mut(&id).unwrap().key_route = false;
    r.app.wake(far());
    assert!(!r.app.conversation(&id).unwrap().still_waiting);
    assert_ne!(state(&r, &id).0, STILL);
}

#[test]
fn wake_shows_no_line_for_a_conversation_that_is_not_working() {
    // The phase guard of the rule, pinned: a deadline is armed, the phase is not Working.
    for phase in [Phase::Ready, Phase::Starting, Phase::Closed] {
        let (mut r, id) = quiet_rig("quiet-not-working", &silent(), true);
        assert!(r.app.quiet_deadline(&id).is_some());
        r.app.conversation_mut(&id).unwrap().phase = phase;
        r.app.wake(far());
        assert!(!r.app.conversation(&id).unwrap().still_waiting, "{phase:?}");
    }
}

#[test]
fn it_goes_at_the_end_of_the_turn_a_failure_and_at_the_press_of_stop() {
    let end = |r: &mut Rig, id: &str, end: TurnEnd| {
        let session = session_of(r, id);
        tell(r, id, EngineEvent::TurnEnded { session, end });
    };
    // A reply that ends.
    let (mut r, id) = quiet_rig("quiet-end", &silent(), true);
    r.app.wake(r.app.quiet_deadline(&id).unwrap());
    assert_eq!(state(&r, &id).0, STILL);
    end(&mut r, &id, TurnEnd::Stopped("end_turn".into()));
    assert_eq!(r.app.quiet_deadline(&id), None);
    assert_ne!(state(&r, &id).0, STILL);
    r.app.wake(far());
    assert_ne!(state(&r, &id).0, STILL);

    // A failure: the failure's line is shown, not this one.
    let (mut r, id) = quiet_rig("quiet-fail", &silent(), true);
    r.app.wake(r.app.quiet_deadline(&id).unwrap());
    end(&mut r, &id, TurnEnd::Failed(Failure::Overloaded));
    assert_eq!(r.app.quiet_deadline(&id), None);
    let (why, tone, retry) = failed_words(&r, &id);
    assert!(
        why.contains("Anthropic's service is busy right now"),
        "{why}"
    );
    assert_eq!((tone.as_str(), retry), ("attention", true));
    assert!(!r.tree(&id).to_string().contains("Still waiting"));

    // Stop: gone at the press, not at the engine's answer.
    let (mut r, id) = quiet_rig("quiet-stop", &silent(), true);
    r.app.wake(r.app.quiet_deadline(&id).unwrap());
    assert_eq!(state(&r, &id).0, STILL);
    r.event(&id, "wb-stop", "click", Value::Null);
    assert_eq!(r.app.quiet_deadline(&id), None);
    assert_ne!(state(&r, &id).0, STILL);
    // News that was already on its way doesn't bring it back.
    news(
        &mut r,
        &id,
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "x"}}),
    );
    assert_eq!(r.app.quiet_deadline(&id), None);
    r.app.wake(far());
    assert_ne!(state(&r, &id).0, STILL);
    let ended = r.ended(&id, 0);
    assert!(matches!(ended, TurnEnd::Stopped(_)), "{ended:?}");
    assert_eq!(r.app.quiet_deadline(&id), None);
}

#[test]
fn no_quiet_time_is_left_when_the_engine_ends_or_the_conversation_is_deleted() {
    // The engine ends under a working conversation.
    let (mut r, id) = quiet_rig("quiet-ended", &silent(), true);
    assert!(r.app.quiet_deadline(&id).is_some());
    tell(&mut r, &id, EngineEvent::Ended);
    assert_eq!(r.app.quiet_deadline(&id), None);
    r.app.wake(far());
    assert_ne!(state(&r, &id).0, STILL);

    // A delete: nothing of it is left in the app's next wake, and a wake finds nothing.
    let (mut r, id) = quiet_rig("quiet-delete", &silent(), true);
    let d = r.app.quiet_deadline(&id).unwrap();
    assert!(r.app.next_wake().is_some_and(|w| w <= d));
    let out = r.call("ui.child.action", json!({"panel": format!("{PANEL}.{id}")}));
    assert!(out.get("error").is_none(), "{out:?}");
    assert_eq!(r.app.quiet_deadline(&id), None);
    assert!(
        r.app.next_wake().is_none_or(|w| w > d),
        "a deadline is left"
    );
    r.app.wake(far());
    r.until("the cleanup", |r| !r.app.cleaning());
    assert!(r.app.conversation(&id).is_none());
}

#[test]
fn the_words_say_no_banned_word_and_no_more_than_the_wait() {
    let lower = STILL.to_lowercase();
    assert_eq!(STILL, hideout_workbench::quiet::STILL_WAITING);
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).collect();
    for banned in [
        "module", "plugin", "hash", "grant", "provider", "runner", "vendor", "thicket", "vram",
        "sdk", "acp", "token", "api", "retry", "engine", "timeout",
    ] {
        assert!(!words.contains(&banned), "{banned}");
    }
    for banned in ["lm studio", "rate limit"] {
        assert!(!lower.contains(banned), "{banned}");
    }
    assert!(!lower.contains("sk-ant") && !lower.contains("lm studio"));
    assert_eq!(STILL.matches("API").count(), 0);
    assert_eq!(hideout_workbench::quiet::STILL_WAITING_AFTER, FORTY_FIVE);
}
