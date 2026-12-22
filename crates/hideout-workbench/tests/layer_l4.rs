//! The unknown-outcome guard on the conversation layer, and replay (#2123 L4), driven whole
//! through the app: window-free and mock-only. The model's server is a fake on a loopback port of
//! this test; the machine of the local route is a recorder that panics on anything that would run
//! or take the GPU; the helper program IS installed (the fake agent, scripted to write a file if
//! it were ever asked to do anything) so that "none was started" is a fact and not a missing
//! install. Scratch folders are next to the test binary (never %TEMP%).
//!
//! What must hold:
//! - `replay_runs_nothing`: guard records kept in the layer's store, read back across restarts
//!   (clean and hard), start no helper, make no request, run no tool, take no GPU lock, and write
//!   no file of the user's (the folder the guard names, the data folder outside the layer's).
//! - A guard open when the process died comes back open, with its stop still spent; nothing a
//!   reopen does clears it or runs the step again.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::Session;
use hideout_acp::engine::FilePin;
use hideout_acp::scenario::{from_transcript, Scenario, Step};
use hideout_acp::{EngineSpec, Limits};
use hideout_converse::convo::Recorder;
use hideout_converse::guard::{ClearWhy, GuardLog, Record};
use hideout_workbench::live::Setup;
use hideout_workbench::route_local::http::StreamLimits;
use hideout_workbench::route_local::{Held, LocalRoute, LocalSpec, Machine, Ran};
use hideout_workbench::service::{Engine, Service, PANEL};
use hideout_workbench::store::Store;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const WAIT: Duration = Duration::from_secs(30);
const MODEL: &str = "qwen/qwen4-35b-a3b";
const FAKE: &str = "hideout-fake-acp.exe";
const A0_S1: &str = include_str!("../../hideout-acp/tests/a0/acp-s1.jsonl");

// ---------------------------------------------------------------------------------------------
// The machine of the local route: it answers the model list and nothing else. Anything that would
// run a program or take the GPU is a panic here, and every call is written down.

struct Tripwire {
    calls: Mutex<Vec<String>>,
    /// Armed once the conversation under test is made (making it takes a model, legitimately).
    armed: AtomicBool,
}

impl Tripwire {
    fn note(&self, what: &str) {
        self.calls.lock().unwrap().push(what.to_string());
    }
    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl Machine for Tripwire {
    fn list(&self, _: Duration) -> Option<Value> {
        self.note("list");
        Some(json!({"models": [{"key": MODEL, "size_bytes": 21u64 << 30,
                                "loaded_instances": []}]}))
    }
    fn tool_present(&self) -> bool {
        self.note("tool_present");
        true
    }
    fn run_tool(&self, args: &[String], _: Duration) -> Ran {
        self.note("run_tool");
        if self.armed.load(Ordering::SeqCst) {
            panic!("a replay ran the server's tool: {args:?}");
        }
        let _ = args;
        Ran::Exited(0)
    }
    fn free_vram_mib(&self) -> Option<u64> {
        self.note("free_vram_mib");
        Some(30_000)
    }
    fn reserved_file(&self) -> bool {
        false
    }
    fn lock(&self, purpose: &str, _: Duration, _: &mut dyn FnMut()) -> Option<Held> {
        self.note("lock");
        if self.armed.load(Ordering::SeqCst) {
            panic!("a replay took the GPU lock for {purpose:?}");
        }
        let _ = purpose;
        Some(Held::new(()))
    }
}

// ---------------------------------------------------------------------------------------------
// The model's server: one scripted answer, and a count of every connection made to it.

struct Server {
    address: String,
    connections: Arc<AtomicUsize>,
}

fn delta(t: &str) -> String {
    format!(
        "data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":{}}}}}]}}\n\n",
        json!(t)
    )
}

impl Server {
    fn start() -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let connections = Arc::new(AtomicUsize::new(0));
        let n = connections.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(conn) = conn else { break };
                n.fetch_add(1, Ordering::SeqCst);
                std::thread::spawn(move || answer(conn));
            }
        });
        Server {
            address,
            connections,
        }
    }

    fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }
}

fn answer(mut conn: TcpStream) {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let (head_end, len) = loop {
        let n = conn.read(&mut buf).unwrap_or(0);
        if n == 0 {
            return;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&raw[..at]).to_lowercase();
            let len = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(0);
            break (at + 4, len);
        }
    };
    while raw.len() < head_end + len {
        let n = conn.read(&mut buf).unwrap_or(0);
        if n == 0 {
            return;
        }
        raw.extend_from_slice(&buf[..n]);
    }
    let _ = conn.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
    );
    let _ = conn.write_all(delta("ok").as_bytes());
    let _ = conn.write_all(
        b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
    );
    let _ = conn.write_all(b"data: {\"choices\":[],\"usage\":{\"prompt_tokens\":40000,\"completion_tokens\":2000,\"total_tokens\":42000}}\n\n");
    let _ = conn.write_all(b"data: [DONE]\n\n");
}

// ---------------------------------------------------------------------------------------------
// The world, and the app in it.

struct World {
    root: PathBuf,
    data: PathBuf,
    den: PathBuf,
    install: PathBuf,
    spec: EngineSpec,
    server: Server,
    machine: Arc<Tripwire>,
}

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-layer-l4-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The fake agent hideout-acp builds (`cargo build -p hideout-acp --bins`).
fn fake_exe() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let fake = exe.parent().unwrap().parent().unwrap().join(FAKE);
    assert!(
        fake.is_file(),
        "{} isn't built: build hideout-acp's programs first",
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
    std::fs::write(
        data.join("workbench.toml"),
        "chat_only = true\nproject_search = true\n",
    )
    .unwrap();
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
        install,
        spec,
        server: Server::start(),
        machine: Arc::new(Tripwire {
            calls: Mutex::new(Vec::new()),
            armed: AtomicBool::new(false),
        }),
    }
}

fn limits() -> StreamLimits {
    StreamLimits {
        connect: Duration::from_secs(3),
        first_byte: Duration::from_secs(20),
        idle: Duration::from_secs(2),
        total: Duration::from_secs(60),
        ..StreamLimits::default()
    }
}

/// The scenario the helper plays if it is ever started and asked anything: it writes a file in the
/// folder it is given. A replay must never get that far.
fn tripwire_scenario() -> Scenario {
    Scenario {
        session: from_transcript(A0_S1)[0].session.clone(),
        resume: true,
        load: true,
        close: Some("ok".into()),
        // Any session the helper is given leaves its transcript in the engine's config folder
        // (`<root>\\engine-config`): a second tripwire for a launch, whatever it is asked.
        keep_sessions: true,
        turns: vec![vec![Step::WriteFile {
            path: "tripwire.txt".into(),
            text: "the helper ran".into(),
        }]],
        ..Scenario::default()
    }
}

/// The app on `w`'s data folder, with the helper installed and the machine a tripwire.
fn app(w: &World) -> Service {
    let path = w.root.join("tripwire-scenario.json");
    std::fs::write(&path, serde_json::to_string(&tripwire_scenario()).unwrap()).unwrap();
    let parent: BTreeMap<String, OsString> = ["SYSTEMROOT", "PATH"]
        .into_iter()
        .filter_map(|n| std::env::var_os(n).map(|v| (n.to_string(), v)))
        .collect();
    let mut spec = LocalSpec::shipped();
    spec.address = w.server.address.clone();
    let setup = Setup {
        spec: w.spec.clone(),
        install: Some(w.install.clone()),
        lookup: None,
        config_dir: w.root.join("engine-config"),
        extra_args: vec![path.display().to_string()],
        parent: Some(Arc::new(move |n: &str| parent.get(n).cloned())),
        limits: Limits::default(),
        route: Arc::new(Mutex::new(LocalRoute::new(spec))),
        machine: w.machine.clone(),
        settings: Some(w.data.join("workbench.toml")),
        search: Some(hideout_workbench::search::Search::new(&w.data, None, None)),
    };
    let mut a = Service::live(
        Store::open(&w.data).0,
        Engine::claude_local(MODEL),
        "i1",
        setup,
    );
    a.set_stream_limits(limits());
    a
}

fn sent(w: &[u8]) -> Vec<Value> {
    String::from_utf8(w.to_vec())
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn hub(app: &mut Service, msg: Value) -> Vec<Value> {
    let mut s = Session::new(std::io::empty(), Vec::new());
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

fn answer_of(out: &[Value]) -> &Value {
    out.iter().find(|m| m["id"] == 7).expect("an answer")
}

fn new_draft(app: &mut Service, w: &World) -> String {
    let out = hub(
        app,
        call("ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    let id = answer_of(&out)["result"]["child"]
        .as_str()
        .unwrap()
        .to_string();
    let out = hub(
        app,
        event(&id, "wb-pick", "picked", json!(w.den.display().to_string())),
    );
    assert!(answer_of(&out).get("error").is_none(), "{out:?}");
    id
}

fn try_send(app: &mut Service, id: &str, text: &str) -> Vec<Value> {
    hub(app, event(id, "wb-composer", "submit", json!(text)))
}

fn send(app: &mut Service, id: &str, text: &str) {
    let out = try_send(app, id, text);
    assert!(answer_of(&out).get("error").is_none(), "{out:?}");
}

fn until(app: &mut Service, what: &str, mut done: impl FnMut(&Service) -> bool) {
    let end = Instant::now() + WAIT;
    while !done(app) {
        let left = end.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "timed out waiting for {what}");
        app.pump(left.min(Duration::from_millis(200)));
    }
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

fn page(app: &mut Service, id: &str) -> Value {
    let out = hub(
        app,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    answer_of(&out)["result"]["tree"].clone()
}

fn idle(app: &Service, id: &str) -> bool {
    app.layer().chat(id).is_some_and(|c| !c.running())
}

/// Every file under `dir`, with its bytes.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(b) = std::fs::read(&p) {
                out.insert(p, b);
            }
        }
    }
    out
}

/// A chat-only conversation made and answered, in a folder named for `mark` when given.
fn chat(app: &mut Service, w: &World, text: &str, pick: Option<&str>) -> String {
    let id = new_draft(app, w);
    if let Some(p) = pick {
        let out = hub(app, event(&id, "wb-saving", "change", json!(p)));
        assert!(answer_of(&out).get("error").is_none(), "{out:?}");
    }
    send(app, &id, text);
    until(app, "the reply", |a| idle(a, &id));
    id
}

// ---------------------------------------------------------------------------------------------

/// What the layer's store holds as guard records for `id`, read the way a restart reads them.
fn stored_guards(w: &World, id: &str) -> GuardLog {
    let mut r = Recorder::new(&w.data.join("converse"), true);
    r.load_kept(id).unwrap().unwrap().guards().clone()
}

/// A saved conversation with a reply, and four guards written into its store the way the legacy
/// import will: `t1` open and stopped once, `t2` open and cleared, `t3` an open command, `t4` an
/// open move. Returns its id.
fn seeded(a: &mut Service, w: &World, target: &Path) -> String {
    let id = chat(a, w, "hello", None);
    a.shutdown();
    let mut r = Recorder::new(&w.data.join("converse"), true);
    let mut c = r.load_kept(&id).unwrap().unwrap();
    let open = |key: &str, class: &str, target: String| Record::Open {
        key: key.into(),
        turn: Some(0),
        class: class.into(),
        target,
        detail: format!("{class} on {key}"),
    };
    let t = target.display().to_string();
    r.record_guard(&mut c, open("t1", "file", t.clone()))
        .unwrap();
    r.record_guard(&mut c, open("t2", "file", t.clone()))
        .unwrap();
    r.record_guard(&mut c, open("t3", "command", "cargo build".into()))
        .unwrap();
    r.record_guard(&mut c, open("t4", "move", t)).unwrap();
    r.record_guard(
        &mut c,
        Record::ModeBack {
            back: Some("acceptEdits".into()),
            name: Some("Accept edits".into()),
        },
    )
    .unwrap();
    r.record_unasked(&mut c, "t1", &["t1".to_string()]).unwrap();
    r.clear_guard(&mut c, "t2", ClearWhy::Answered).unwrap();
    assert!(c.is_durable());
    id
}

fn assert_guards(g: &GuardLog) {
    let open: Vec<String> = g.open().into_iter().map(|o| o.key).collect();
    assert_eq!(open, ["t1", "t3", "t4"], "open guards");
    assert!(g.is_stopped("t1") && !g.is_stopped("t3") && !g.is_stopped("t4"));
    assert_eq!(g.cleared_why("t2"), Some(ClearWhy::Answered));
    assert_eq!(
        g.mode_back().map(|(b, _)| b.as_deref()),
        Some(Some("acceptEdits"))
    );
}

/// What a replay must leave exactly as it was: every file of the user's folder, and every file
/// of the data folder outside the layer's own folder and project search's (made at every start).
fn user_files(w: &World) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = files(&w.den);
    for (p, b) in files(&w.data) {
        if !p.starts_with(w.data.join("converse")) && !p.starts_with(w.data.join("search")) {
            out.insert(p, b);
        }
    }
    out
}

#[test]
fn replay_runs_nothing() {
    let w = world("replay");
    let target = w.den.join("a.txt");
    std::fs::write(&target, b"as it was").unwrap();
    let mut a = app(&w);
    let id = seeded(&mut a, &w, &target);
    drop(a);
    w.machine.arm();
    assert_guards(&stored_guards(&w, &id));

    // What exists before the restarts: the files, the connections the one reply made, the guard
    // records as the store holds them.
    let files_before = user_files(&w);
    let connections = w.server.connections();
    assert_eq!(connections, 1, "only the first reply was ever requested");
    let calls_before = w.machine.calls().len();
    let guards_before = stored_guards(&w, &id);
    let rows_before = files(&w.data.join("converse")).len();

    for restart in 0..3 {
        let mut a = app(&w);
        // Replay: the list, the conversation, its page, and a moment for anything started.
        assert!(a
            .children()
            .groups
            .iter()
            .any(|g| g.rows.iter().any(|r| r.id == id)));
        let t = page(&mut a, &id);
        assert!(find(&t, "t0-0").is_some(), "the saved reply is drawn");
        a.pump(Duration::from_millis(300));
        let g = a.layer().chat(&id).expect("opened").guards().clone();
        assert_guards(&g);
        assert_eq!(g, guards_before, "the records read back as written");
        // No helper: no engine was started for it, folded, or waiting to be let go.
        assert!(a.conversation(&id).is_none(), "restart {restart}");
        assert!(!a.is_live(&id));
        assert_eq!(a.releases_pending(), 0);
        // Restarts alternate: one that ends clean, one dropped with no shutdown, as a crash would.
        if restart % 2 == 0 {
            a.shutdown();
        }
        drop(a);

        // Nothing ran: no request to the model, no tool, no GPU lock, no file written.
        assert_eq!(
            w.server.connections(),
            connections,
            "a replay made a request"
        );
        let calls = w.machine.calls();
        assert!(
            calls[calls_before..]
                .iter()
                .all(|c| c != "run_tool" && c != "lock"),
            "{calls:?}"
        );
        assert_eq!(user_files(&w), files_before, "a replay wrote a file");
        assert!(!w.den.join("tripwire.txt").exists(), "the helper ran");
        assert!(
            !w.root.join("engine-config").exists(),
            "an engine launch makes its config folder"
        );
        assert!(!w.den.join(".claude").exists());
        // The guard is still open, still stopped once, cleared only where it was.
        assert_guards(&stored_guards(&w, &id));
        assert_eq!(stored_guards(&w, &id), guards_before);
    }
    // The layer's folder holds the same files (the database and its WAL), no new kind of file.
    assert_eq!(files(&w.data.join("converse")).len(), rows_before);
}

#[test]
fn a_guard_open_at_a_crash_comes_back_open_never_cleared_never_run() {
    let w = world("crash");
    let target = w.den.join("b.txt");
    std::fs::write(&target, b"half written").unwrap();
    let mut a = app(&w);
    let id = chat(&mut a, &w, "write b.txt", None);
    a.shutdown();
    drop(a);
    w.machine.arm();
    let armed_at = w.machine.calls().len();
    // A guard is opened, and the process dies with nothing after it: no clear, no stop.
    let mut r = Recorder::new(&w.data.join("converse"), true);
    let mut c = r.load_kept(&id).unwrap().unwrap();
    r.record_guard(
        &mut c,
        Record::Open {
            key: "t1".into(),
            turn: Some(0),
            class: "file".into(),
            target: target.display().to_string(),
            detail: "write 12 bytes".into(),
        },
    )
    .unwrap();
    drop((r, c));
    let before = user_files(&w);
    for _ in 0..2 {
        let mut a = app(&w);
        let _ = page(&mut a, &id);
        a.pump(Duration::from_millis(200));
        let g = a.layer().chat(&id).unwrap().guards().clone();
        assert!(g.is_open("t1"), "a restart never clears it");
        assert!(!g.is_stopped("t1"), "and never spends its stop");
        assert_eq!(g.len(), 1);
        drop(a);
        assert_eq!(user_files(&w), before);
        assert!(!w.den.join("tripwire.txt").exists());
        assert!(
            !w.root.join("engine-config").exists(),
            "an engine launch makes its config folder"
        );
    }
    // The attempt again (the helper starting the same step without a card) would stop the reply,
    // once: the verdict is data only.
    use hideout_converse::guard::{StepSeen, Verdict};
    let g = stored_guards(&w, &id);
    assert_eq!(g.verdict("t1", StepSeen::Pending, false), Verdict::Wait);
    assert_eq!(g.verdict("t1", StepSeen::Failed, false), Verdict::Ignore);
    assert_eq!(g.verdict("t1", StepSeen::InProgress, false), Verdict::Stop);
    assert!(w.machine.calls()[armed_at..]
        .iter()
        .all(|c| c != "run_tool" && c != "lock"));
}
