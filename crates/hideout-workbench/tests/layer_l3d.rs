//! Chat-only conversations through the conversation layer (#2123 L3d), driven whole through the
//! app: window-free and mock-only. The model's server is a fake that answers on a loopback port
//! of this test (never LM Studio, never a real model); the local route's machine is a recorder
//! (no server, no tool, no GPU); no helper program is installed at all, so a chat-only reply that
//! works proves none was needed. Scratch folders are next to the test binary (never %TEMP%).
//!
//! What must hold (the plan's L3d tests):
//! - Switch off: no database, no folder of the layer, and the index file's bytes never change.
//! - A layer conversation is never written to `conversations.json`; an older reader sees only the
//!   legacy ones.
//! - Delete leaves nothing: restart with a damaged index, no marker in any file of the data folder.
//! - A reply cut off is kept as incomplete and never sent again by itself, also after a restart.
//! - No helper program is started.
//! - Private is kept in memory only: a hard drop, a restart, and the data folder holds no marker.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::Session;
use hideout_acp::Limits;
use hideout_workbench::layer::{Cut, Pick};
use hideout_workbench::live::Input;
use hideout_workbench::live::Setup;
use hideout_workbench::route_local::http::StreamLimits;
use hideout_workbench::route_local::warm::{Alarm, Warm, Warmth};
use hideout_workbench::route_local::{Held, LocalRoute, LocalSpec, Machine, Ran, RUNTIME_TOML};
use hideout_workbench::service::{Engine, Service, PANEL};
use hideout_workbench::store::Store;
use serde_json::{json, Value};

const WAIT: Duration = Duration::from_secs(30);
const MODEL: &str = "qwen/qwen4-35b-a3b";
const QUICK: &str = "acme/quick-mini";

// ---------------------------------------------------------------------------------------------
// The machine of the local route: one server with the route's model, a tool that loads it.

struct Fake {
    models: Mutex<Vec<Value>>,
    /// While true a load waits: a start that is still getting its model.
    held: (Mutex<bool>, Condvar),
}

impl Fake {
    fn new() -> Fake {
        Fake {
            models: Mutex::new(vec![json!({"key": MODEL, "size_bytes": 21u64 << 30,
                                          "loaded_instances": []})]),
            held: (Mutex::new(false), Condvar::new()),
        }
    }

    /// The second model of the two-role data too.
    fn both() -> Fake {
        let f = Fake::new();
        f.models
            .lock()
            .unwrap()
            .push(json!({"key": QUICK, "size_bytes": 14u64 << 30, "loaded_instances": []}));
        f
    }

    fn hold_loads(&self, on: bool) {
        let (flag, cv) = &self.held;
        *flag.lock().unwrap() = on;
        cv.notify_all();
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
                let (flag, cv) = &self.held;
                drop(cv.wait_while(flag.lock().unwrap(), |held| *held).unwrap());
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
// The model's server: answers one chat request at a time on a loopback port, as a script says.

#[derive(Clone)]
enum Script {
    /// Words, then the model says why it stopped, then usage.
    Complete(Vec<&'static str>),
    /// Words, then the connection closes with no reason given.
    Cut(Vec<&'static str>),
    /// Words, then nothing until `release` (or the client leaves).
    Stall(Vec<&'static str>),
}

struct Server {
    address: String,
    script: Arc<Mutex<Script>>,
    requests: Arc<Mutex<Vec<String>>>,
    release: Arc<AtomicBool>,
}

fn delta(t: &str) -> String {
    format!(
        "data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":{}}}}}]}}\n\n",
        json!(t)
    )
}

impl Server {
    fn start(script: Script) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let script = Arc::new(Mutex::new(script));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let release = Arc::new(AtomicBool::new(false));
        let (s, r, rel) = (script.clone(), requests.clone(), release.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(conn) = conn else { break };
                let (s, r, rel) = (s.clone(), r.clone(), rel.clone());
                std::thread::spawn(move || answer(conn, s, r, rel));
            }
        });
        Server {
            address,
            script,
            requests,
            release,
        }
    }

    fn set(&self, script: Script) {
        *self.script.lock().unwrap() = script;
    }

    fn requests(&self) -> Vec<Value> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|b| serde_json::from_str(b).unwrap())
            .collect()
    }
}

fn answer(
    mut conn: TcpStream,
    script: Arc<Mutex<Script>>,
    log: Arc<Mutex<Vec<String>>>,
    release: Arc<AtomicBool>,
) {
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
    log.lock()
        .unwrap()
        .push(String::from_utf8_lossy(&raw[head_end..head_end + len]).into_owned());
    let script = script.lock().unwrap().clone();
    let _ = conn.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
    );
    match script {
        Script::Complete(words) => {
            for w in words {
                let _ = conn.write_all(delta(w).as_bytes());
            }
            let _ = conn.write_all(
                b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            );
            let _ = conn.write_all(b"data: {\"choices\":[],\"usage\":{\"prompt_tokens\":40000,\"completion_tokens\":2000,\"total_tokens\":42000}}\n\n");
            let _ = conn.write_all(b"data: [DONE]\n\n");
        }
        Script::Cut(words) => {
            for w in words {
                let _ = conn.write_all(delta(w).as_bytes());
            }
        }
        Script::Stall(words) => {
            for w in words {
                let _ = conn.write_all(delta(w).as_bytes());
            }
            let _ = conn.flush();
            let end = Instant::now() + WAIT;
            while !release.load(Ordering::SeqCst) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The world and the hub's side, in process.

struct World {
    root: PathBuf,
    data: PathBuf,
    den: PathBuf,
    server: Server,
}

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-layer-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn world(name: &str, script: Script, on: bool) -> World {
    let root = scratch(name);
    let (data, den) = (root.join("data"), root.join("fox den"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&den).unwrap();
    if on {
        std::fs::write(
            data.join("workbench.toml"),
            "chat_only = true\nproject_search = true\n",
        )
        .unwrap();
    }
    World {
        root,
        data,
        den,
        server: Server::start(script),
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

/// The app on `w`'s data folder. No helper program is installed: `install` is None.
fn app(w: &World) -> Service {
    let mut spec = LocalSpec::shipped();
    spec.address = w.server.address.clone();
    app_with(
        w,
        Arc::new(Mutex::new(LocalRoute::new(spec))),
        Arc::new(Fake::new()),
    )
}

fn app_with(w: &World, route: Arc<Mutex<LocalRoute>>, machine: Arc<Fake>) -> Service {
    let setup = Setup {
        spec: hideout_acp::claude_agent(),
        install: None,
        lookup: None,
        config_dir: w.root.join("engine-config"),
        extra_args: vec![],
        parent: Some(Arc::new(|_: &str| None)),
        limits: Limits::default(),
        route,
        machine,
        settings: Some(w.data.join("workbench.toml")),
        // Project search is wired and on, as it is on a PC that uses it: a chat-only conversation
        // must never reach it (no folder of it, no index, no tool is started for a reply).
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

/// The app with no live side (no request is ever made).
fn app_plain(w: &World) -> Service {
    Service::new(Store::open(&w.data).0, Engine::claude_local(MODEL), "i1")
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
    let tree = answer_of(&out)["result"]["tree"].clone();
    no_asks(&tree);
    tree
}

/// (#2076) The chat-only page asks nothing of a decision: no block of it says `asks`, so its
/// failed and cut-off lines with Retry (cards under the layout rule of a hub 1.18 module) are
/// plain blocks on a hub that reads the mark, and the page keeps following its end.
fn no_asks(n: &Value) {
    assert!(n["props"].get("asks").is_none(), "{} asks", n["id"]);
    for c in n["children"].as_array().into_iter().flatten() {
        no_asks(c);
    }
}

fn text_of(n: &Value) -> String {
    n["props"]["text"]
        .as_str()
        .or_else(|| n["props"]["value"].as_str())
        .unwrap_or_default()
        .to_string()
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

fn marker_in(dir: &Path, marker: &str) -> Vec<PathBuf> {
    files(dir)
        .into_iter()
        .filter(|(p, b)| {
            b.windows(marker.len()).any(|w| w == marker.as_bytes())
                || p.to_string_lossy().contains(marker)
        })
        .map(|(p, _)| p)
        .collect()
}

fn marker() -> String {
    format!(
        "zq-{:x}{:x}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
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

#[test]
fn switch_off_creates_no_db_and_index_byte_identical() {
    let w = world("off", Script::Complete(vec!["x"]), false);
    // One legacy conversation, written the way the store does.
    {
        let (mut store, _) = Store::open(&w.data);
        let now = hideout_workbench::store::now_ms();
        let entry = hideout_workbench::store::Entry {
            id: "0123456789abcdef0123456789abcdef".into(),
            title: "legacy".into(),
            title_from: hideout_workbench::store::TitleFrom::Message,
            folder: w.den.display().to_string(),
            route: "local".into(),
            engine: "claude".into(),
            engine_version: "1".into(),
            model: hideout_workbench::store::ModelPin {
                pin: None,
                name: String::new(),
            },
            session: None,
            user_mode: None,
            created: now,
            last_active: now,
            memory: hideout_workbench::route_local::Memory::Everyday,
            role: None,
            ws: None,
        };
        store.put(entry).unwrap();
    }
    assert!(w.data.join("conversations.json").exists());
    let before = files(&w.data);
    let mut a = app(&w);
    // The page, the list, a new conversation's page and a draft's Saving: none changes a file.
    let _ = hub(
        &mut a,
        call("ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    let kids = a.children();
    let rows: Vec<_> = kids.groups.iter().flat_map(|g| g.rows.iter()).collect();
    assert!(rows
        .iter()
        .any(|r| r.id == "0123456789abcdef0123456789abcdef"));
    assert!(rows.iter().all(|r| r.said.as_deref() != Some("Chat only")));
    let tree = a.page_tree();
    // The switch is there and off; nothing else of the layer is drawn.
    let t = find(&tree, hideout_workbench::layer_page::SWITCH).expect("the switch");
    assert_eq!(t["props"]["value"], false);
    let d = a.draft_tree(Some(&w.den.display().to_string()));
    assert!(
        find(&d, "wb-saving").is_none(),
        "no Saving with the switch off"
    );
    assert!(find(&d, "wb-asks").is_some(), "today's page");
    a.shutdown();
    drop(a);
    // (The pause file of project search is made by that feature at every start, switch or not.)
    let mut after = files(&w.data);
    after.retain(|p, _| !p.starts_with(w.data.join("search")));
    assert_eq!(
        before.keys().collect::<Vec<_>>(),
        after.keys().collect::<Vec<_>>(),
        "no file made"
    );
    for (p, b) in &before {
        assert_eq!(b, &after[p], "{} changed", p.display());
    }
    assert!(!w.data.join("converse").exists(), "no folder of the layer");
}

#[test]
fn layer_chat_never_in_conversations_json() {
    let w = world("never", Script::Complete(vec!["Hello ", "there."]), true);
    let mut a = app(&w);
    let mark = marker();
    let id = chat(&mut a, &w, &format!("say hi {mark}"), None);
    // It answered, with no helper program installed, and the conversation is in the list.
    let chat_ = a.layer().chat(&id).unwrap();
    assert_eq!(chat_.pick(), Some(Pick::Saved));
    assert!(chat_.stored());
    let rows: Vec<_> = a
        .children()
        .groups
        .into_iter()
        .flat_map(|g| g.rows)
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].said.as_deref(), Some("Chat only"));
    // Neither the index nor a transcript was written for it.
    assert!(a.store().get(&id).is_none());
    assert!(!w.data.join("conversations.json").exists());
    let hits = marker_in(&w.data, &mark);
    assert!(
        hits.iter().all(|p| p.starts_with(w.data.join("converse"))),
        "the message is only in the layer's files: {hits:?}"
    );
    assert!(!hits.is_empty());
    // The request carried the message, as one text-only chat request.
    let reqs = a.layer().chat(&id).map(|_| w.server.requests()).unwrap();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0]["stream"], true);
    assert!(reqs[0]["model"].as_str().is_some());
    assert!(reqs[0].get("tools").is_none());
    assert!(reqs[0]["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains(&mark));
}

#[test]
fn layer_chat_starts_no_acp_child() {
    let w = world("nochild", Script::Complete(vec!["ok"]), true);
    let mut a = app(&w);
    let id = chat(&mut a, &w, "hello", None);
    // No engine was started, folded or counted, and no helper is installed to start.
    assert!(a.conversation(&id).is_none());
    assert!(!a.is_live(&id));
    assert_eq!(a.releases_pending(), 0);
    // The reply is whole.
    let t = page(&mut a, &id);
    assert_eq!(text_of(find(&t, "t0-0").unwrap()), "ok");
    assert!(find(&t, "t0-engine").is_some());
    assert_eq!(
        text_of(find(&t, "t0-engine").unwrap()),
        MODEL.to_string().as_str().to_string().as_str()
    );
}

#[test]
fn older_reader_sees_only_legacy() {
    let w = world("older", Script::Complete(vec!["ok"]), true);
    {
        let mut a = app(&w);
        let _ = chat(&mut a, &w, "hello", None);
        a.shutdown();
    }
    // A reader that has no layer code (the store alone) lists no conversation and writes nothing
    // new: the index is not created, and the layer's folder is left as it is.
    let before = files(&w.data.join("converse"));
    let (store, _) = Store::open(&w.data);
    assert!(store.entries().is_empty());
    drop(store);
    assert!(!w.data.join("conversations.json").exists());
    assert_eq!(before, files(&w.data.join("converse")));
}

#[test]
fn layer_delete_restart_damaged_index_no_resurrection() {
    let w = world("delete", Script::Complete(vec!["answer"]), true);
    let mark = marker();
    let folder = w.den.join(&mark);
    std::fs::create_dir_all(&folder).unwrap();
    let mut a = app(&w);
    let id = new_draft(&mut a, &w);
    let out = hub(
        &mut a,
        event(
            &id,
            "wb-pick",
            "picked",
            json!(folder.display().to_string()),
        ),
    );
    assert!(answer_of(&out).get("error").is_none());
    send(&mut a, &id, &format!("title {mark}"));
    until(&mut a, "the reply", |a| idle(a, &id));
    assert!(!marker_in(&w.data, &mark).is_empty());
    // Delete: it leaves the list at once, its page closes, nothing is owed.
    let out = hub(
        &mut a,
        call("ui.child.action", json!({"panel": format!("{PANEL}.{id}")})),
    );
    assert!(answer_of(&out).get("error").is_none(), "{out:?}");
    assert!(a.children().groups.iter().all(|g| g.rows.is_empty()));
    assert!(a.layer().owed().is_empty());
    // The purge runs off the loop thread: the progress line is on the page now, and the clean-up
    // ends on its own.
    let title = format!("title {mark}");
    let tree = a.page_tree();
    assert_eq!(
        text_of(find(&tree, "wb-delete-status").expect("the progress line")),
        hideout_workbench::layer_page::words::deleting(&title)
    );
    until(&mut a, "the purge", |a| {
        let t = a.page_tree();
        find(&t, "wb-delete-status")
            .is_some_and(|n| text_of(n) == hideout_workbench::service::words::deleted(&title))
    });
    assert!(a.layer().owed().is_empty());
    let hits = marker_in(&w.data.join("converse"), &mark);
    assert!(
        hits.is_empty(),
        "the layer's files hold no marker: {hits:?}"
    );
    a.shutdown();
    drop(a);
    // Restart with a damaged legacy index beside it: nothing comes back.
    std::fs::write(w.data.join("conversations.json"), b"{ damaged").unwrap();
    std::fs::write(w.data.join("conversations.json.bak"), b"{ damaged").unwrap();
    let a = app_plain(&w);
    assert!(a.children().groups.iter().all(|g| g.rows.is_empty()));
    assert!(!a.layer().has(&id));
    let hits = marker_in(&w.data.join("converse"), &mark);
    assert!(hits.is_empty(), "marker left: {hits:?}");
}

/// The route's data with two roles: the deep thinker is the first, the quick helper the second.
fn two_roles() -> String {
    format!(
        r#"
[[role]]
id = "reasoner"
words = "deep thinker"

[[role]]
id = "catcher"
words = "quick helper"
wake = true

[[model]]
roles = ["reasoner"]
match = "*qwen4-35b-a3b*"
name = "{MODEL}"
everyday_context = 262144
vram_mib = 28200

[[model]]
roles = ["catcher"]
match = "*quick-mini*"
name = "{QUICK}"
everyday_context = 65536
vram_mib = 20000
"#
    )
}

const QUICK_OPT: &str = "This PC, quick helper (acme/quick-mini)";

/// The app on the two-role data, its first model loaded and both roles offered on the page.
fn roles_app(w: &World) -> (Service, Arc<Fake>) {
    let mut spec = LocalSpec::from_parts(RUNTIME_TOML, &two_roles()).unwrap();
    spec.address = w.server.address.clone();
    let fake = Arc::new(Fake::both());
    let route = Arc::new(Mutex::new(LocalRoute::new(spec)));
    let a = app_with(w, route.clone(), fake.clone());
    // The local route's warm-up, as the app has it: it counts the holds of each role.
    let tx = a.sender();
    let warm = Warm::shared(
        route,
        fake.clone(),
        Arc::new(move || {
            let _ = tx.send(Input::Wake);
        }),
        Arc::new(Instant::now),
    );
    let mut a = a.with_local(warm.clone(), Alarm::default());
    warm.begin_for(None);
    until(&mut a, "the first model", |a| {
        matches!(a.warm().unwrap().warmth(), Warmth::Ready { .. })
    });
    (a, fake)
}

/// [`until`], with what the app queued sent each time round, as the app's loop does.
fn until_sent(app: &mut Service, what: &str, mut done: impl FnMut(&Service) -> bool) {
    let mut s = Session::new(std::io::empty(), Vec::new());
    let end = Instant::now() + WAIT;
    while !done(app) {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        app.pump(Duration::from_millis(50));
        app.flush(&mut s).unwrap();
    }
}

/// Spins (the app's loop is not run, so nothing it was sent is heard) until `done`.
fn spin(what: &str, mut done: impl FnMut() -> bool, state: impl Fn() -> String) {
    let end = Instant::now() + WAIT;
    while !done() {
        assert!(
            Instant::now() < end,
            "timed out waiting for {what}: {}",
            state()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_running_reply_holds_the_model_for_its_own_role_only() {
    let w = world("holds", Script::Stall(vec!["Hi"]), true);
    let (mut a, _fake) = roles_app(&w);
    let warm = a.warm().unwrap().clone();
    assert!(!warm.busy_other("reasoner") && !warm.busy_other("catcher"));
    // A chat-only reply on the first role: the quick helper's page is the one that is refused.
    let deep = new_draft(&mut a, &w);
    send(&mut a, &deep, "think");
    until(&mut a, "the reply to start", |a| {
        a.layer().chat(&deep).is_some_and(|c| c.running()) && warm.busy_other("catcher")
    });
    assert!(
        !warm.busy_other("reasoner"),
        "the deep thinker's own reply doesn't hold the model against itself"
    );
    // It ends: no hold is left for either role.
    w.server.release.store(true, Ordering::SeqCst);
    until(&mut a, "the reply to end", |a| idle(a, &deep));
    until_sent(&mut a, "the hold to go", |_| {
        !warm.busy_other("catcher") && !warm.busy_other("reasoner")
    });
}

#[test]
fn a_start_on_the_second_role_holds_it_and_a_delete_mid_start_hands_the_turn_back_under_it() {
    let w = world("midstart", Script::Complete(vec!["Hi"]), true);
    let (mut a, fake) = roles_app(&w);
    let warm = a.warm().unwrap().clone();
    let quick = new_draft(&mut a, &w);
    // Its model is not loaded yet, and its load waits (picking it already wakes it): the start
    // is in progress.
    fake.hold_loads(true);
    let out = hub(
        &mut a,
        event(
            &quick,
            hideout_workbench::keyroute::CHOICE,
            "change",
            json!(QUICK_OPT),
        ),
    );
    assert!(answer_of(&out).get("error").is_none(), "{out:?}");
    send(&mut a, &quick, "quick one");
    assert_eq!(
        a.layer().chat(&quick).unwrap().role.as_deref(),
        Some("catcher")
    );
    assert!(
        warm.busy_other("reasoner") && !warm.busy_other("catcher"),
        "a start holds the model for the quick helper, not for the deep thinker"
    );
    // It is deleted while the start waits: the hold goes with it.
    let out = hub(
        &mut a,
        call(
            "ui.child.action",
            json!({"panel": format!("{PANEL}.{quick}")}),
        ),
    );
    assert!(answer_of(&out).get("error").is_none(), "{out:?}");
    until(&mut a, "the hold to go", |_| !warm.busy_other("reasoner"));
    // The start's thread finishes anyway and counts its turn on the model. Nothing it sent is
    // heard yet (the loop is not run).
    fake.hold_loads(false);
    spin(
        "the turn to be counted",
        || warm.busy_other("reasoner"),
        || {
            format!(
                "{:?} other-than-reasoner {} other-than-catcher {} requests {}",
                warm.warmth(),
                warm.busy_other("reasoner"),
                warm.busy_other("catcher"),
                w.server.requests().len()
            ) + &format!(" {:?}", w.server.requests())
        },
    );
    // Heard now, it is handed back under the role the start began with, not the first role's.
    until_sent(&mut a, "the turn to be handed back", |_| {
        !warm.busy_other("reasoner")
    });
    assert!(!warm.busy_other("catcher"));
}

/// A purge hook in place of a failing or slow drive: every purge waits until its id is let go,
/// and fails (permission denied) while `fail` is set.
#[derive(Clone, Default)]
struct Gate {
    open: Arc<Mutex<std::collections::BTreeSet<String>>>,
    fail: Arc<AtomicBool>,
    all: Arc<AtomicBool>,
}

impl Gate {
    fn hook(&self) -> hideout_workbench::layer::PurgeHook {
        let g = self.clone();
        hideout_workbench::layer::PurgeHook(Arc::new(move |id: &str| {
            let end = Instant::now() + WAIT;
            while !g.all.load(Ordering::SeqCst)
                && !g.open.lock().unwrap().contains(id)
                && Instant::now() < end
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            if g.fail.load(Ordering::SeqCst) {
                return Err(hideout_converse::store::StoreError::Io(
                    std::io::Error::from(std::io::ErrorKind::PermissionDenied),
                ));
            }
            Ok(())
        }))
    }

    fn let_go(&self, id: &str) {
        self.open.lock().unwrap().insert(id.to_string());
    }
}

fn delete_press(a: &mut Service, id: &str) {
    let out = hub(
        a,
        call("ui.child.action", json!({"panel": format!("{PANEL}.{id}")})),
    );
    assert!(answer_of(&out).get("error").is_none(), "{out:?}");
}

fn status(a: &Service) -> String {
    find(&a.page_tree(), "wb-delete-status")
        .map(text_of)
        .unwrap_or_default()
}

#[test]
fn a_purge_that_fails_is_owed_and_try_again_runs_off_the_loop_with_its_lines() {
    let w = world("owed", Script::Complete(vec!["answer"]), true);
    let (m1, m2) = (marker(), marker());
    let mut a = app(&w);
    let gate = Gate::default();
    gate.all.store(true, Ordering::SeqCst);
    gate.fail.store(true, Ordering::SeqCst);
    a.set_purge_hook(Some(gate.hook()));
    let id1 = chat(&mut a, &w, &format!("one {m1}"), None);
    let id2 = chat(&mut a, &w, &format!("two {m2}"), None);
    delete_press(&mut a, &id1);
    delete_press(&mut a, &id2);
    until(&mut a, "both purges to fail", |a| {
        a.layer().owed().len() == 2
    });
    let owed = a.layer().owed().to_vec();
    let tree = a.page_tree();
    for o in &owed {
        let line = format!("wb-owed-{}", o.id);
        assert!(!o.again);
        assert!(find(&tree, &line).is_some(), "the owed line is on the page");
        assert!(
            find(&tree, &format!("{line}-again")).is_some(),
            "with Try again"
        );
    }
    // Both Try agains run at once: each line says Removing and has no button.
    gate.all.store(false, Ordering::SeqCst);
    gate.fail.store(false, Ordering::SeqCst);
    for o in &owed {
        let out = hub(
            &mut a,
            event_on_page(&format!("wb-owed-{}-again", o.id), "click", json!(null)),
        );
        assert!(answer_of(&out).get("error").is_none(), "{out:?}");
    }
    let tree = a.page_tree();
    for o in &owed {
        let line = format!("wb-owed-{}", o.id);
        assert_eq!(
            text_of(find(&tree, &line).unwrap()),
            hideout_workbench::layer_page::words::removing(&o.title)
        );
        assert!(find(&tree, &format!("{line}-again")).is_none());
    }
    for o in &owed {
        gate.let_go(&o.id);
    }
    until(&mut a, "the purges", |a| a.layer().owed().is_empty());
    assert!(marker_in(&w.data.join("converse"), &m1).is_empty());
    assert!(marker_in(&w.data.join("converse"), &m2).is_empty());
}

#[test]
fn one_delete_ending_never_replaces_the_progress_line_of_another() {
    let w = world("twodel", Script::Complete(vec!["answer"]), true);
    let (m1, m2) = (marker(), marker());
    let mut a = app(&w);
    let gate = Gate::default();
    a.set_purge_hook(Some(gate.hook()));
    let id1 = chat(&mut a, &w, &format!("one {m1}"), None);
    let id2 = chat(&mut a, &w, &format!("two {m2}"), None);
    delete_press(&mut a, &id1);
    let (t1, t2) = (format!("one {m1}"), format!("two {m2}"));
    assert_eq!(
        status(&a),
        hideout_workbench::layer_page::words::deleting(&t1)
    );
    delete_press(&mut a, &id2);
    assert_eq!(
        status(&a),
        hideout_workbench::layer_page::words::deleting(&t2)
    );
    // A ends first: B's line stays.
    gate.let_go(&id1);
    until(&mut a, "A's purge", |_| {
        marker_in(&w.data.join("converse"), &m1).is_empty()
    });
    until(&mut a, "A's end to be heard", |a| {
        a.layer().purges_running() == 1
    });
    assert_eq!(
        status(&a),
        hideout_workbench::layer_page::words::deleting(&t2)
    );
    // B ends: its own end is said.
    gate.let_go(&id2);
    until(&mut a, "B's end", |a| {
        status(a) == hideout_workbench::service::words::deleted(&t2)
    });
    assert!(marker_in(&w.data.join("converse"), &m2).is_empty());
}

#[test]
fn interrupted_stream_not_resent_after_restart() {
    let w = world("cut", Script::Cut(vec!["Half ", "an answ"]), true);
    let mut a = app(&w);
    let id = chat(&mut a, &w, "tell me", None);
    // The part that came is kept, as an unfinished reply, with the plan's line and Retry.
    let t = page(&mut a, &id);
    assert_eq!(text_of(find(&t, "t0-0").unwrap()), "Half an answ");
    let line = find(&t, "t0-incomplete").expect("the line");
    assert_eq!(text_of(line), hideout_workbench::layer_page::words::CUT_OFF);
    assert!(find(&t, "t0-retry").is_some());
    assert_eq!(w.server.requests().len(), 1);
    a.shutdown();
    drop(a);
    // After a restart it is still unfinished, said as such, and nothing is sent by itself.
    let mut a = app(&w);
    let t = page(&mut a, &id);
    assert_eq!(text_of(find(&t, "t0-0").unwrap()), "Half an answ");
    // The way it ended was kept: a cut-off reply is still said to be cut off, and only a turn that
    // was open when the process died says Hideout closed.
    assert_eq!(
        text_of(find(&t, "t0-incomplete").unwrap()),
        hideout_workbench::layer_page::words::CUT_OFF
    );
    std::thread::sleep(Duration::from_millis(400));
    a.pump(Duration::from_millis(100));
    assert_eq!(w.server.requests().len(), 1, "never sent again by itself");
    assert_eq!(a.layer().chat(&id).unwrap().cut, Some(Cut::Off));
    // Retry is a press: one more request, which sends the same message, and now it finishes.
    w.server.set(Script::Complete(vec!["Whole answer."]));
    let out = hub(&mut a, event(&id, "t0-retry", "click", Value::Null));
    assert!(answer_of(&out).get("error").is_none(), "{out:?}");
    until(&mut a, "the retry", |a| idle(a, &id));
    let reqs = w.server.requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0]["messages"], reqs[1]["messages"]);
    let t = page(&mut a, &id);
    assert_eq!(text_of(find(&t, "t0-0").unwrap()), "Whole answer.");
    assert!(find(&t, "t0-incomplete").is_none());
    // A new message does not send the unfinished part.
    send(&mut a, &id, "and then?");
    until(&mut a, "the second reply", |a| idle(a, &id));
    let reqs = w.server.requests();
    let last = reqs.last().unwrap()["messages"].as_array().unwrap().clone();
    assert!(last.iter().all(|m| m["content"] != "Half an answ"));
    assert_eq!(last.last().unwrap()["content"], "and then?");
}

#[test]
fn stop_keeps_the_part_and_records_nothing_as_complete() {
    let w = world("stop", Script::Stall(vec!["First ", "words"]), true);
    let mut a = app(&w);
    let id = new_draft(&mut a, &w);
    send(&mut a, &id, "go on");
    until(&mut a, "some words", |a| {
        a.layer()
            .chat(&id)
            .and_then(|c| c.run.as_ref().map(|r| r.partial.clone()))
            .is_some_and(|p| p.contains("words"))
    });
    let t = a.layer().chat(&id).unwrap();
    assert!(t.running());
    let out = hub(&mut a, event(&id, "wb-stop", "click", Value::Null));
    assert!(answer_of(&out).get("error").is_none());
    until(&mut a, "the stop", |a| idle(a, &id));
    w.server.release.store(true, Ordering::SeqCst);
    let t = page(&mut a, &id);
    assert_eq!(text_of(find(&t, "t0-0").unwrap()), "First words");
    assert_eq!(
        text_of(find(&t, "t0-incomplete").unwrap()),
        hideout_workbench::layer_page::words::STOPPED
    );
    assert!(find(&t, "t0-retry").is_none(), "Stop offers no Retry");
    assert!(!a.layer().chat(&id).unwrap().confirmed(0));
    assert_eq!(
        text_of(find(&t, "wb-context").unwrap()),
        "Active context: no reading for the last reply"
    );
}

#[test]
fn private_marker_through_crash_restart_indexing() {
    let w = world("private", Script::Complete(vec!["fine"]), true);
    let mark = marker();
    let mut a = app(&w);
    let id = chat(&mut a, &w, &format!("secret {mark}"), Some("Private"));
    assert_eq!(a.layer().chat(&id).unwrap().pick(), Some(Pick::Private));
    // Listed (this run), kept in memory only.
    let rows: Vec<_> = a
        .children()
        .groups
        .into_iter()
        .flat_map(|g| g.rows)
        .collect();
    assert_eq!(
        rows[0].said.as_deref(),
        Some("Private \u{b7} gone when Hideout closes")
    );
    assert!(marker_in(&w.data, &mark).is_empty(), "no file holds it");
    assert!(
        !w.data.join("converse").exists(),
        "no database made for a Private chat"
    );
    // A hard drop, no shutdown. Restart: not listed, nothing found anywhere in the folder.
    std::mem::forget(a);
    let a = app_plain(&w);
    assert!(a.children().groups.iter().all(|g| g.rows.is_empty()));
    assert!(marker_in(&w.data, &mark).is_empty());
    assert!(marker_in(&w.root, &mark).is_empty());
}

#[test]
fn saving_rules_and_the_meter_through_the_page() {
    let w = world("saving", Script::Complete(vec!["Hi."]), true);
    let mut a = app(&w);
    let id = new_draft(&mut a, &w);
    // The new page: Saved is the pick, the first-run line shows, no reading yet.
    let d = a.draft_tree(Some(&w.den.display().to_string()));
    assert_eq!(find(&d, "wb-saving").unwrap()["props"]["value"], "Saved");
    assert!(find(&d, "wb-saving-intro").is_some());
    send(&mut a, &id, "hello");
    until(&mut a, "the reply", |a| idle(a, &id));
    let t = page(&mut a, &id);
    assert_eq!(
        text_of(find(&t, "wb-context").unwrap()),
        "Active context: 42K of 262K (16%)"
    );
    // Saved -> Private is refused and snaps back; Saved -> History only goes.
    let out = hub(&mut a, event(&id, "wb-saving", "change", json!("Private")));
    assert_eq!(
        answer_of(&out)["error"]["data"]["reason"],
        hideout_workbench::layer_page::words::SAVED_SHORT
    );
    let t = page(&mut a, &id);
    assert_eq!(find(&t, "wb-saving").unwrap()["props"]["value"], "Saved");
    assert_eq!(
        text_of(find(&t, "wb-saving-said").unwrap()),
        hideout_workbench::layer_page::words::SAVED_LONG
    );
    let out = hub(
        &mut a,
        event(&id, "wb-saving", "change", json!("History only")),
    );
    assert!(answer_of(&out).get("error").is_none(), "{out:?}");
    let t = page(&mut a, &id);
    assert_eq!(
        find(&t, "wb-saving").unwrap()["props"]["value"],
        "History only"
    );
    assert_eq!(
        text_of(find(&t, "wb-saving-said").unwrap()),
        "Saving is now History only."
    );
    // The pick dismissed the first-run line for good.
    assert!(find(&t, "wb-saving-intro").is_none());
    let d = a.draft_tree(None);
    assert!(find(&d, "wb-saving-intro").is_none());
}

#[test]
fn switch_off_holds_the_composer_of_an_existing_chat() {
    let w = world("held", Script::Complete(vec!["Hi."]), true);
    let id;
    {
        let mut a = app(&w);
        id = chat(&mut a, &w, "hello", None);
        a.shutdown();
    }
    std::fs::write(w.data.join("workbench.toml"), "chat_only = false\n").unwrap();
    let mut a = app(&w);
    // Still listed, readable, held, and sending is refused with the plan's hint.
    let t = page(&mut a, &id);
    let composer = find(&t, "wb-composer").unwrap();
    assert_eq!(
        composer["props"]["hint"],
        hideout_workbench::layer_page::words::OFF_HINT
    );
    assert!(composer["props"].get("send").is_none());
    assert_eq!(
        text_of(find(&t, "wb-chatonly-off").unwrap()),
        hideout_workbench::layer_page::words::OFF_LINE
    );
    let out = try_send(&mut a, &id, "again");
    assert_eq!(
        answer_of(&out)["error"]["data"]["reason"],
        hideout_workbench::layer_page::words::OFF_HINT
    );
    // A new conversation is the old kind again.
    let d = a.draft_tree(Some(&w.den.display().to_string()));
    assert!(find(&d, "wb-saving").is_none());
}

#[test]
fn the_switch_is_saved_and_moves_nothing() {
    let w = world("toggle", Script::Complete(vec!["x"]), false);
    let mut a = app_plain(&w);
    let out = hub(
        &mut a,
        event_on_page(hideout_workbench::layer_page::SWITCH, "change", json!(true)),
    );
    assert!(answer_of(&out).get("error").is_none(), "{out:?}");
    assert!(hideout_workbench::layer::switch_on(&w.data));
    let tree = a.page_tree();
    assert_eq!(
        find(&tree, "wb-engine-chatonly").unwrap()["props"]["value"],
        true
    );
    assert_eq!(
        text_of(find(&tree, "wb-engine-chatonly-help").unwrap()),
        hideout_workbench::layer_page::words::SWITCH_ON
    );
    // Still no database: turning it on makes none.
    assert!(!w.data.join("converse").exists());
    let d = a.draft_tree(None);
    assert!(find(&d, "wb-saving").is_some());
}

fn event_on_page(node: &str, kind: &str, value: Value) -> Value {
    call(
        "ui.event",
        json!({"panel": PANEL, "node": node, "kind": kind, "value": value}),
    )
}

/// Every node id of a tree, with a count: the hub rejects a page that uses one twice.
fn ids_of(n: &Value, out: &mut BTreeMap<String, usize>) {
    if let Some(id) = n["id"].as_str() {
        *out.entry(id.to_string()).or_default() += 1;
    }
    for c in n["children"].as_array().into_iter().flatten() {
        ids_of(c, out);
    }
}

fn assert_unique_ids(tree: &Value) {
    let mut ids = BTreeMap::new();
    ids_of(tree, &mut ids);
    let twice: Vec<_> = ids.iter().filter(|(_, n)| **n > 1).collect();
    assert!(twice.is_empty(), "node ids used twice: {twice:?}");
}

#[test]
fn a_retry_that_streams_draws_every_id_once() {
    let w = world("retryids", Script::Cut(vec!["Half ", "an answ"]), true);
    let mut a = app(&w);
    let id = chat(&mut a, &w, "tell me", None);
    assert_unique_ids(&page(&mut a, &id));
    // Retry, and the new try streams while the old part is kept.
    w.server.set(Script::Stall(vec!["New ", "words"]));
    let out = hub(&mut a, event(&id, "t0-retry", "click", Value::Null));
    assert!(answer_of(&out).get("error").is_none(), "{out:?}");
    until(&mut a, "the streamed words", |a| {
        a.layer()
            .chat(&id)
            .and_then(|c| c.run.as_ref().map(|r| r.partial.clone()))
            .is_some_and(|p| p.contains("words"))
    });
    let t = page(&mut a, &id);
    assert_unique_ids(&t);
    assert_eq!(text_of(find(&t, "t0-0").unwrap()), "New words");
    assert!(find(&t, "wb-stop").is_some(), "Stop is there");
    w.server.release.store(true, Ordering::SeqCst);
    let out = hub(&mut a, event(&id, "wb-stop", "click", Value::Null));
    assert!(answer_of(&out).get("error").is_none());
    until(&mut a, "the end", |a| idle(a, &id));
    assert_unique_ids(&page(&mut a, &id));
}

#[test]
fn a_private_draft_is_never_sent_as_a_saved_conversation() {
    for how in ["off", "unreadable"] {
        let w = world(
            &format!("privdraft-{how}"),
            Script::Complete(vec!["x"]),
            true,
        );
        let mut a = app(&w);
        let id = new_draft(&mut a, &w);
        let out = hub(&mut a, event(&id, "wb-saving", "change", json!("Private")));
        assert!(answer_of(&out).get("error").is_none(), "{out:?}");
        match how {
            "off" => std::fs::write(w.data.join("workbench.toml"), "chat_only = false\n").unwrap(),
            _ => std::fs::write(w.data.join("workbench.toml"), b"\xff\xfe not toml [").unwrap(),
        }
        let out = try_send(&mut a, &id, "secret");
        assert_eq!(
            answer_of(&out)["error"]["data"]["reason"],
            hideout_workbench::layer_page::words::PRIVATE_NOT_HERE,
            "{how}"
        );
        // Nothing was started, saved or listed.
        assert!(w.server.requests().is_empty());
        assert!(!w.data.join("conversations.json").exists());
        assert!(!w.data.join("converse").exists());
        assert!(a.layer().rows().is_empty());
        assert!(a.store().entries().is_empty());
    }
}

#[test]
fn a_stop_is_still_a_stop_after_a_restart_and_only_an_open_turn_says_hideout_closed() {
    let w = world("stopkept", Script::Stall(vec!["First ", "words"]), true);
    let id;
    {
        let mut a = app(&w);
        id = new_draft(&mut a, &w);
        send(&mut a, &id, "go on");
        until(&mut a, "some words", |a| {
            a.layer()
                .chat(&id)
                .and_then(|c| c.run.as_ref().map(|r| r.partial.clone()))
                .is_some_and(|p| p.contains("words"))
        });
        let _ = hub(&mut a, event(&id, "wb-stop", "click", Value::Null));
        until(&mut a, "the stop", |a| idle(a, &id));
        w.server.release.store(true, Ordering::SeqCst);
        a.shutdown();
    }
    let mut a = app(&w);
    let t = page(&mut a, &id);
    assert_eq!(
        text_of(find(&t, "t0-incomplete").unwrap()),
        hideout_workbench::layer_page::words::STOPPED
    );
    // A turn that was running when the process died is the one that says Hideout closed.
    w.server.release.store(false, Ordering::SeqCst);
    send(&mut a, &id, "and more");
    until(&mut a, "words again", |a| {
        a.layer()
            .chat(&id)
            .and_then(|c| c.run.as_ref().map(|r| r.partial.clone()))
            .is_some_and(|p| p.contains("words"))
    });
    std::mem::forget(a);
    let mut a = app_plain(&w);
    let t = page(&mut a, &id);
    assert_eq!(
        text_of(find(&t, "t1-incomplete").unwrap()),
        hideout_workbench::layer_page::words::RESTART_EMPTY
    );
    w.server.release.store(true, Ordering::SeqCst);
}

#[test]
fn a_failure_with_no_text_is_not_said_to_be_a_closed_hideout_after_a_restart() {
    let w = world("failkept", Script::Cut(vec![]), true);
    let id;
    {
        let mut a = app(&w);
        id = chat(&mut a, &w, "hello", None);
        a.shutdown();
    }
    let mut a = app(&w);
    let t = page(&mut a, &id);
    assert!(find(&t, "t0-incomplete").is_none(), "not Hideout closed");
    assert!(find(&t, "t0-failed").is_some(), "the failure and Retry");
    assert!(find(&t, "t0-retry").is_some());
    // Not "Ready" when it may not be: nothing is claimed after a failure.
    let status = find(&t, hideout_workbench::page::STATUS).unwrap();
    assert_eq!(status["props"]["value"], "");
}

#[test]
fn the_status_says_waiting_only_when_sending_is_possible() {
    let w = world("status", Script::Complete(vec!["ok"]), true);
    let mut a = app(&w);
    let id = chat(&mut a, &w, "hello", None);
    let t = page(&mut a, &id);
    let value =
        |t: &Value| find(t, hideout_workbench::page::STATUS).unwrap()["props"]["value"].clone();
    assert_eq!(value(&t), hideout_workbench::layer_page::words::WAITING);
    // The switch off holds the composer: no claim of waiting.
    std::fs::write(w.data.join("workbench.toml"), "chat_only = false\n").unwrap();
    let t = page(&mut a, &id);
    assert_eq!(value(&t), "");
}

#[test]
fn a_stopped_reply_stays_on_the_page_while_a_new_message_streams() {
    let w = world("keepstopped", Script::Stall(vec!["First ", "words"]), true);
    let mut a = app(&w);
    let id = new_draft(&mut a, &w);
    send(&mut a, &id, "go on");
    let words_in = |a: &Service| {
        a.layer()
            .chat(&id)
            .and_then(|c| c.run.as_ref().map(|r| r.partial.clone()))
            .is_some_and(|p| p.contains("words"))
    };
    until(&mut a, "some words", words_in);
    let _ = hub(&mut a, event(&id, "wb-stop", "click", Value::Null));
    until(&mut a, "the stop", |a| idle(a, &id));
    // A new message streams: turn 0's kept reply is still there, and every id is used once.
    w.server.release.store(false, Ordering::SeqCst);
    send(&mut a, &id, "and more");
    until(&mut a, "words again", words_in);
    let t = page(&mut a, &id);
    assert_unique_ids(&t);
    assert_eq!(text_of(find(&t, "t0-0").unwrap()), "First words");
    assert_eq!(text_of(find(&t, "t1-0").unwrap()), "First words");
    w.server.release.store(true, Ordering::SeqCst);
}
