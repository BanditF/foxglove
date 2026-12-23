//! Sending in a chat-only copy of a legacy conversation (#2123 L3e, slice e2), driven whole
//! through the app: window-free and mock-only. The model's server is a fake that answers on a
//! loopback port of this test (never LM Studio, never a real model); the local route's machine is
//! a recorder (no server, no tool, no GPU); no helper program is installed. Scratch folders are
//! next to the test binary (never %TEMP%).
//!
//! What must hold (the UX plan's checks):
//! - A request from a copy holds the user's messages and the replies' text and one fixed line,
//!   no `tools` key; steps, notes, card answers, gap marks and "Hideout closed" lines are never
//!   in its bytes.
//! - A copy of a conversation that Hideout closed during sends without running anything, and its
//!   guard stays open (never cleared by sending, never shown to the model).
//! - A conversation the model can't read at once says so, with no Retry; the message is kept.
//! - Deleting the copy or the original says what it said; a message sent in the copy lives in the
//!   copy's rows only and is gone with it.
//! - The one-time line goes after the first message; the switch off holds the copy.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::Session;
use hideout_acp::model::{Answer, TurnEnd};
use hideout_acp::Limits;
use hideout_workbench::layer_page::words as lw;
use hideout_workbench::live::Setup;
use hideout_workbench::route_local::http::StreamLimits;
use hideout_workbench::route_local::{Held, LocalRoute, LocalSpec, Machine, Ran};
use hideout_workbench::service::{Engine, Service, PANEL};
use hideout_workbench::store::{Entry, ModelPin, Store, TitleFrom};
use hideout_workbench::transcript as tr;
use serde_json::{json, Value};

const WAIT: Duration = Duration::from_secs(30);
const MODEL: &str = "qwen/qwen4-35b-a3b";

// ---------------------------------------------------------------------------------------------
// The machine of the local route: one server with the route's model, a tool that loads it. It
// counts what is asked of it.

#[derive(Default)]
struct Machines {
    tools: Mutex<Vec<String>>,
    locks: AtomicUsize,
    loaded: Mutex<bool>,
}

impl Machine for Machines {
    fn list(&self, _: Duration) -> Option<Value> {
        let on = *self.loaded.lock().unwrap();
        let loaded = if on {
            json!([{"id": "m1", "config": {"context_length": 262_144}}])
        } else {
            json!([])
        };
        Some(json!({"models": [{"key": MODEL, "size_bytes": 21u64 << 30,
                                "loaded_instances": loaded}]}))
    }
    fn tool_present(&self) -> bool {
        true
    }
    fn run_tool(&self, args: &[String], _: Duration) -> Ran {
        self.tools
            .lock()
            .unwrap()
            .push(args.first().cloned().unwrap_or_default());
        if args.first().map(String::as_str) == Some("load") {
            *self.loaded.lock().unwrap() = true;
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
        self.locks.fetch_add(1, Ordering::SeqCst);
        Some(Held::new(()))
    }
}

// ---------------------------------------------------------------------------------------------
// The model's server: answers one chat request at a time on a loopback port, as a script says.

#[derive(Clone)]
enum Script {
    Complete(Vec<&'static str>),
    /// An error answer: the status and the body, as the server wrote them.
    Error(u16, &'static str),
    /// Words, then nothing until `release`.
    Stall(Vec<&'static str>),
    /// A 200 answer that begins to stream and then carries `data` as its (error) event.
    InStream(&'static str),
}

#[derive(Clone, Debug)]
struct Req {
    line: String,
    body: String,
}

struct Server {
    address: String,
    script: Arc<Mutex<Script>>,
    requests: Arc<Mutex<Vec<Req>>>,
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

    fn requests(&self) -> Vec<Req> {
        self.requests.lock().unwrap().clone()
    }
}

fn answer(
    mut conn: TcpStream,
    script: Arc<Mutex<Script>>,
    log: Arc<Mutex<Vec<Req>>>,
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
    let line = String::from_utf8_lossy(&raw)
        .lines()
        .next()
        .unwrap_or_default()
        .to_string();
    log.lock().unwrap().push(Req {
        line,
        body: String::from_utf8_lossy(&raw[head_end..head_end + len]).into_owned(),
    });
    let script = script.lock().unwrap().clone();
    match script {
        Script::Error(status, body) => {
            let _ = conn.write_all(
                format!(
                    "HTTP/1.1 {status} Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
        Script::Complete(words) => {
            let _ = conn.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            );
            for w in words {
                let _ = conn.write_all(delta(w).as_bytes());
            }
            let _ = conn.write_all(
                b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            );
            let _ = conn.write_all(b"data: {\"choices\":[],\"usage\":{\"prompt_tokens\":40000,\"completion_tokens\":2000,\"total_tokens\":42000}}\n\n");
            let _ = conn.write_all(b"data: [DONE]\n\n");
        }
        Script::InStream(data) => {
            let _ = conn.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            );
            let _ = conn.write_all(data.as_bytes());
        }
        Script::Stall(words) => {
            let _ = conn.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            );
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
    /// The older data folder (`<hub>\workbench`).
    old: PathBuf,
    server: Server,
    machine: Arc<Machines>,
}

fn world(name: &str, script: Script, on: bool) -> World {
    let exe = std::env::current_exe().unwrap();
    let root = exe.parent().unwrap().join(format!(
        "hideout-workbench-copy2-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let (data, den, old) = (root.join("data"), root.join("fox den"), root.join("old"));
    for d in [&data, &den, &old] {
        std::fs::create_dir_all(d).unwrap();
    }
    if on {
        std::fs::write(data.join("workbench.toml"), "chat_only = true\n").unwrap();
    }
    World {
        root,
        data,
        den,
        old,
        server: Server::start(script),
        machine: Arc::new(Machines::default()),
    }
}

fn limits() -> StreamLimits {
    limits_with(StreamLimits::default().max_request)
}

fn limits_with(max_request: usize) -> StreamLimits {
    StreamLimits {
        max_request,
        connect: Duration::from_secs(3),
        first_byte: Duration::from_secs(20),
        idle: Duration::from_secs(2),
        total: Duration::from_secs(60),
        ..StreamLimits::default()
    }
}

/// The app on `w`'s data folder: the live side points at the fake server and machine. No helper
/// program is installed.
fn app(w: &World) -> Service {
    app_limited(w, limits())
}

fn app_limited(w: &World, limits: StreamLimits) -> Service {
    app_made(w, limits, MODEL)
}

fn app_with_model(w: &World, model: &str) -> Service {
    app_made(w, limits(), model)
}

fn app_made(w: &World, limits: StreamLimits, model: &str) -> Service {
    let mut spec = LocalSpec::shipped();
    spec.address = w.server.address.clone();
    let setup = Setup {
        spec: hideout_acp::claude_agent(),
        install: None,
        lookup: None,
        config_dir: w.root.join("engine-config"),
        extra_args: vec![],
        parent: Some(Arc::new(|_: &str| None)),
        limits: Limits::default(),
        route: Arc::new(Mutex::new(LocalRoute::new(spec))),
        machine: w.machine.clone(),
        settings: Some(w.data.join("workbench.toml")),
        search: Some(hideout_workbench::search::Search::new(&w.data, None, None)),
    };
    let mut a = Service::live(
        Store::open(&w.data).0,
        Engine::claude_local(model),
        "i1",
        setup,
    )
    .with_old_folder(Some(w.old.clone()));
    a.set_stream_limits(limits);
    a
}

fn id(n: u8) -> String {
    format!("{n:032x}")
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

fn entry(w: &World, n: u8, title: &str, model: &str) -> Entry {
    Entry {
        id: id(n),
        title: title.into(),
        title_from: TitleFrom::Message,
        folder: w.den.display().to_string(),
        route: "local".into(),
        engine: "claude-agent".into(),
        engine_version: "0.115.1".into(),
        model: ModelPin {
            pin: Some("default".into()),
            name: model.into(),
        },
        session: None,
        user_mode: None,
        memory: Default::default(),
        role: None,
        ws: None,
        created: 1,
        last_active: 1_000 + u64::from(n),
    }
}

fn update(u: Value) -> Value {
    json!({"dir": "in", "kind": "update", "update": u})
}

fn say(text: &str) -> Value {
    update(json!({"sessionUpdate": "agent_message_chunk",
                  "content": {"type": "text", "text": text}}))
}

fn step(id: &str, kind: &str, title: &str, status: &str, path: &str) -> Value {
    update(
        json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": title, "kind": kind,
                  "status": status,
                  "content": [{"type": "diff", "path": path, "oldText": null, "newText": "x"}]}),
    )
}

fn end() -> Value {
    tr::end_line(&TurnEnd::Stopped("end_turn".into()))
}

/// The unique texts a fixture carries: each one must reach the model, or must never.
struct Marks {
    user1: String,
    reply1: String,
    reply1b: String,
    user2: String,
    reply2: String,
    /// Only in a step's title, a note, a card's answer.
    step: String,
    note: String,
    answer: String,
    /// Only in the step that was running when Hideout closed.
    open: String,
}

fn marks() -> Marks {
    let m = marker();
    Marks {
        user1: format!("U1-{m}"),
        reply1: format!("R1-{m}"),
        reply1b: format!("R1B-{m}"),
        user2: format!("U2-{m}"),
        reply2: format!("R2-{m}"),
        step: format!("STEP-{m}"),
        note: format!("NOTE-{m}"),
        answer: format!("ANS-{m}"),
        open: format!("OPEN-{m}"),
    }
}

/// A finished conversation: a message, a step that ended, a card answered, a reply, a note, a
/// second message and its reply. Two replies of the first turn have a step between them.
fn finished_lines(k: &Marks) -> Vec<Value> {
    let path = "C:\\fox den\\hello.txt";
    vec![
        tr::prompt_line(&format!("Make hello {}", k.user1)),
        tr::opened_line("s1", "new", Some("default")),
        say(&format!("Sure {}", k.reply1)),
        step(
            "t1",
            "edit",
            &format!("Write hello {}", k.step),
            "pending",
            path,
        ),
        json!({"dir": "in", "kind": "permission", "session": "s1", "ticket": 3,
               "params": {"sessionId": "s1", "toolCall": {"toolCallId": "t1",
                   "title": "Write hello", "kind": "edit"},
                   "options": [{"optionId": "a", "name": format!("Allow {}", k.answer),
                                "kind": "allow_once"},
                               {"optionId": "d", "name": "Deny", "kind": "reject_once"}]}}),
        tr::answer_line(3, "t1", &Answer::Selected("a".into())),
        update(
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1",
                      "status": "completed"}),
        ),
        say(&format!("Done {}", k.reply1b)),
        end(),
        tr::note_line(&format!("Note {}", k.note), &[], &[]),
        tr::prompt_line(&format!("Thanks {}", k.user2)),
        say(&format!("Welcome {}", k.reply2)),
        end(),
    ]
}

/// A conversation that Hideout closed during, with a change running, then reopened.
fn open_step_lines(k: &Marks) -> Vec<Value> {
    vec![
        tr::prompt_line(&format!("Edit it {}", k.user1)),
        tr::opened_line("s1", "new", Some("default")),
        say(&format!("Writing {}", k.reply1)),
        step(
            "t9",
            "edit",
            &format!("Write big-{}.txt", k.open),
            "in_progress",
            &format!("C:\\fox den\\big-{}.txt", k.open),
        ),
        json!({"dir": "in", "kind": "turn_end", "end": {"Stopped": "interrupted"}}),
        tr::opened_line("s1", "load", Some("default")),
        tr::guard_line(Some("default"), None),
        tr::prompt_line(&format!("Did it work {}", k.user2)),
        say(&format!("Let me look {}", k.reply2)),
        end(),
    ]
}

fn jsonl(lines: &[Value]) -> String {
    lines.iter().map(|l| format!("{l}\n")).collect()
}

/// `finished_lines` with one line torn at `at` (a gap in the copy).
fn torn(lines: &[Value], at: usize) -> String {
    let mut text = String::new();
    for (i, l) in lines.iter().enumerate() {
        if i == at {
            text.push_str("{\"dir\":\"in\",\"kind\":\"upd\n");
        }
        text.push_str(&format!("{l}\n"));
    }
    text
}

fn legacy(w: &World, es: &[(Entry, String)]) {
    let (mut store, _) = Store::open(&w.data);
    for (e, text) in es {
        store.put(e.clone()).unwrap();
        let t = w.data.join("transcripts");
        std::fs::create_dir_all(&t).unwrap();
        std::fs::write(t.join(format!("{}.jsonl", e.id)), text).unwrap();
    }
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

fn ok(out: &[Value]) {
    assert!(answer_of(out).get("error").is_none(), "{out:?}");
}

fn press(app: &mut Service, id: &str, node: &str) -> Vec<Value> {
    hub(app, event(id, node, "click", Value::Null))
}

fn page(app: &mut Service, id: &str) -> Value {
    let out = hub(
        app,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    ok(&out);
    answer_of(&out)["result"]["tree"].clone()
}

fn try_send(app: &mut Service, id: &str, text: &str) -> Vec<Value> {
    hub(app, event(id, "wb-composer", "submit", json!(text)))
}

fn send(app: &mut Service, id: &str, text: &str) {
    let out = try_send(app, id, text);
    ok(&out);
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

fn text_of(n: &Value) -> String {
    n["props"]["text"]
        .as_str()
        .or_else(|| n["props"]["value"].as_str())
        .or_else(|| n["props"]["label"].as_str())
        .unwrap_or_default()
        .to_string()
}

fn ids_of(n: &Value, out: &mut BTreeMap<String, usize>) {
    if let Some(id) = n["id"].as_str() {
        *out.entry(id.to_string()).or_default() += 1;
    }
    for c in n["children"].as_array().into_iter().flatten() {
        ids_of(c, out);
    }
}

/// Every id of a page, once.
fn assert_unique_ids(tree: &Value) {
    let mut ids = BTreeMap::new();
    ids_of(tree, &mut ids);
    let twice: Vec<_> = ids.iter().filter(|(_, n)| **n > 1).collect();
    assert!(twice.is_empty(), "node ids used twice: {twice:?}");
}

fn texts(n: &Value, out: &mut Vec<(String, String)>) {
    for key in ["text", "label", "hint", "value"] {
        if let Some(t) = n["props"][key].as_str() {
            out.push((
                n["id"].as_str().unwrap_or_default().to_string(),
                t.to_string(),
            ));
        }
    }
    for c in n["children"].as_array().into_iter().flatten() {
        texts(c, out);
    }
}

/// A layer page says none of the words the plan bans (no "Claude", no "memory" either).
fn assert_words(tree: &Value) {
    let mut all = Vec::new();
    texts(tree, &mut all);
    for (id, t) in &all {
        let low = t.to_lowercase();
        for b in [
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
            "claude",
            "memory",
        ] {
            let hit = low
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w == b || (b.contains(' ') && low.contains(b)));
            assert!(!hit, "{b:?} in {id}: {t:?}");
        }
    }
}

/// A page in any state: its ids are unique and it says no banned word.
fn check(tree: &Value) {
    assert_unique_ids(tree);
    assert_words(tree);
}

fn pump_until(app: &mut Service, what: &str, mut done: impl FnMut(&mut Service) -> bool) {
    let end = Instant::now() + WAIT;
    while !done(app) {
        let left = end.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "timed out waiting for {what}");
        app.pump(left.min(Duration::from_millis(100)));
    }
}

fn idle(app: &Service, id: &str) -> bool {
    app.layer().chat(id).is_some_and(|c| !c.running())
}

/// A message sent in `id` and its answer waited for.
fn say_and_wait(app: &mut Service, id: &str, text: &str) {
    send(app, id, text);
    pump_until(app, "the reply", |a| idle(a, id));
}

fn flushed(app: &mut Service) -> Vec<Value> {
    let mut s = Session::new(std::io::empty(), Vec::new());
    app.flush(&mut s).unwrap();
    sent(s.writer_mut())
}

fn set_tree(out: &[Value], id: &str) -> Option<Value> {
    out.iter()
        .rev()
        .find(|m| m["method"] == "ui.child.set" && m["params"]["panel"] == format!("{PANEL}.{id}"))
        .map(|m| m["params"]["tree"].clone())
}

/// Copies legacy conversation `legacy_id` and waits for the end: the copy's id.
fn copy_it(app: &mut Service, legacy_id: &str) -> String {
    let _ = page(app, legacy_id);
    ok(&press(app, legacy_id, "wb-copy"));
    let out = press(app, legacy_id, "wb-copy-yes");
    ok(&out);
    let mut last = set_tree(&out, legacy_id).expect("the page was drawn");
    pump_until(app, "the copy", |a| {
        if let Some(t) = set_tree(&flushed(a), legacy_id) {
            last = t;
        }
        find(&last, "wb-copy-said").is_some_and(|n| !text_of(n).starts_with("Copying"))
    });
    let said = text_of(find(&last, "wb-copy-said").unwrap());
    assert!(said.starts_with("Copied \""), "{said}");
    app.layer()
        .copy_of(legacy_id)
        .expect("a copy")
        .conversation_id
        .clone()
}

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

fn marker_in(dir: &Path, mark: &str) -> Vec<PathBuf> {
    files(dir)
        .into_iter()
        .filter(|(p, b)| {
            b.windows(mark.len()).any(|w| w == mark.as_bytes())
                || p.to_string_lossy().contains(mark)
        })
        .map(|(p, _)| p)
        .collect()
}

fn is_db(p: &Path) -> bool {
    p.file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with("conversations.sqlite3"))
}

fn count(hay: &str, needle: &str) -> usize {
    hay.matches(needle).count()
}

/// The labels above the replies of a page, in order: `(node id, label)`.
fn engines(tree: &Value) -> Vec<(String, String)> {
    let mut all = Vec::new();
    texts(tree, &mut all);
    all.into_iter()
        .filter(|(id, _)| id.starts_with('t') && id.contains("-engine"))
        .collect()
}

fn header_model(tree: &Value) -> String {
    text_of(find(tree, "wb-model").unwrap())
        .strip_prefix("Model: ")
        .unwrap()
        .to_string()
}

fn ids_with(tree: &Value, part: &str) -> Vec<String> {
    let mut ids = BTreeMap::new();
    ids_of(tree, &mut ids);
    ids.into_keys().filter(|i| i.contains(part)).collect()
}

fn status_of(tree: &Value) -> String {
    text_of(find(tree, "wb-state").unwrap())
}

fn messages(req: &Req) -> Vec<(String, String)> {
    let v: Value = serde_json::from_str(&req.body).unwrap();
    v["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["role"].as_str().unwrap().to_string(),
                m["content"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// What no request from a copy may ever carry.
fn assert_inert_texts_absent(req: &Req, k: &Marks) {
    for never in [
        k.step.as_str(),
        k.note.as_str(),
        k.answer.as_str(),
        k.open.as_str(),
        lw::GAP,
        lw::closed_one(),
        lw::OPEN_STEP_LINE,
        lw::OPEN_STEP_LINE_GONE,
        "May not have finished",
        "Didn't happen",
        "You chose",
        "Hideout closed",
        "Stopped when Hideout closed",
    ] {
        assert!(
            !req.body.contains(never),
            "{never:?} was sent to the model: {}",
            req.body
        );
    }
    let v: Value = serde_json::from_str(&req.body).unwrap();
    assert!(v.get("tools").is_none() && !req.body.contains("\"tools\""));
    assert!(req.line.starts_with("POST ") && req.line.contains("/chat/completions"));
}

// ---------------------------------------------------------------------------------------------

#[test]
fn a_continued_copy_sends_only_messages_and_replies_and_says_where_it_came_from_once() {
    let w = world("request", Script::Complete(vec!["Fine ", "then."]), true);
    let k = marks();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), torn(&finished_lines(&k), 7))]);
    let mut a = app(&w);
    let cid = copy_it(&mut a, &e.id);
    assert_eq!(a.layer().copy_of(&e.id).unwrap().gaps, 1);

    // The page before the first message: waiting, the one-time line (with the gap said), no Retry.
    let t = page(&mut a, &cid);
    check(&t);
    let model = header_model(&t);
    assert_eq!(
        text_of(find(&t, "wb-copy-continue").unwrap()),
        lw::copy_continue(&model, 1)
    );
    assert!(text_of(find(&t, "wb-copy-continue").unwrap())
        .ends_with(" It doesn't get the missing parts either."));
    assert_eq!(status_of(&t), lw::WAITING);
    assert!(ids_with(&t, "-retry").is_empty() && ids_with(&t, "-incomplete").is_empty());
    assert_eq!(
        text_of(find(&t, "wb-route-note").unwrap()),
        lw::route_note(&model, "fox den")
    );
    assert_eq!(text_of(find(&t, "wb-context").unwrap()), lw::NOT_YET);
    let composer = find(&t, "wb-composer").unwrap();
    assert_eq!(composer["props"]["send"], "Send");
    assert_eq!(composer["props"]["hint"], lw::hint(&model));
    // Copied replies keep the name the original stored.
    let before = engines(&t);
    assert!(
        before.len() >= 3 && before.iter().all(|(_, l)| l == "Qwen 27B"),
        "{before:?}"
    );

    // The first message in the copy.
    let mine = marker();
    say_and_wait(&mut a, &cid, &format!("Next {mine}"));
    let reqs = w.server.requests();
    assert_eq!(reqs.len(), 1);
    let first = &reqs[0];
    assert_inert_texts_absent(first, &k);
    let m = messages(first);
    // One fixed line, as a system message ahead of the history; then alternating text.
    assert_eq!(
        m[0],
        ("system".to_string(), lw::COPY_MODEL_LINE.to_string())
    );
    assert_eq!(count(&first.body, lw::COPY_MODEL_LINE), 1);
    assert_eq!(m.iter().filter(|(r, _)| r == "system").count(), 1);
    let roles: Vec<&str> = m.iter().map(|(r, _)| r.as_str()).collect();
    assert_eq!(
        roles,
        ["system", "user", "assistant", "user", "assistant", "user"]
    );
    for (needle, once) in [
        (k.user1.as_str(), 1),
        (k.reply1.as_str(), 1),
        (k.reply1b.as_str(), 1),
        (k.user2.as_str(), 1),
        (k.reply2.as_str(), 1),
        (mine.as_str(), 1),
    ] {
        assert_eq!(count(&first.body, needle), once, "{needle}");
    }
    // The two replies that had a step between them are one message of the model's.
    assert!(m[2].1.contains(&k.reply1) && m[2].1.contains(&k.reply1b));
    assert!(m[2].1.contains("\n\n"));

    // After the first message the line is gone, and a restart does not bring it back.
    let t = page(&mut a, &cid);
    check(&t);
    assert!(find(&t, "wb-copy-continue").is_none());
    assert_eq!(status_of(&t), lw::WAITING);
    assert_ne!(text_of(find(&t, "wb-context").unwrap()), lw::NOT_YET);
    // Labels: copied replies keep their name, the new one shows the model on this PC now.
    let model_now = header_model(&t);
    let labels = engines(&t);
    let mut stored = labels.clone();
    let newest = stored.pop().unwrap();
    assert!(stored.iter().all(|(_, l)| l == "Qwen 27B"), "{labels:?}");
    assert_eq!(newest.1, model_now);
    assert_ne!(newest.1, "Qwen 27B");
    drop(a);

    // A second message, after a restart: the same fixed line, once; the new reply is history now.
    let mut b = app(&w);
    let t = page(&mut b, &cid);
    check(&t);
    assert!(
        find(&t, "wb-copy-continue").is_none(),
        "gone after a restart"
    );
    assert_eq!(engines(&t), labels, "the labels survive a restart");
    say_and_wait(&mut b, &cid, "And again");
    let reqs = w.server.requests();
    assert_eq!(reqs.len(), 2);
    assert_inert_texts_absent(&reqs[1], &k);
    assert_eq!(count(&reqs[1].body, lw::COPY_MODEL_LINE), 1);
    assert!(
        reqs[1].body.contains("Fine then."),
        "the reply made here is read"
    );
    assert!(reqs[1].body.contains(&k.reply2) && reqs[1].body.contains("And again"));
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_copy_of_a_conversation_that_was_closed_during_sends_without_running_anything() {
    let w = world("never", Script::Complete(vec!["Looks fine."]), true);
    let k = marks();
    let e = entry(&w, 1, "Open", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&open_step_lines(&k)))]);
    let den_before = files(&w.den);
    let mut a = app(&w);
    let cid = copy_it(&mut a, &e.id);
    let guards = a.layer().chat(&cid).map(|_| ());
    assert!(guards.is_none(), "not opened yet");
    let t = page(&mut a, &cid);
    check(&t);
    // History: the turn Hideout closed during is no open turn, has no Retry, and the status is
    // the plain one.
    let chat = a.layer().chat(&cid).unwrap();
    assert!(chat.open_turn().is_none());
    assert!(chat
        .graph()
        .nodes()
        .iter()
        .all(|n| !chat.incomplete_reply(n.id)));
    assert_eq!(status_of(&t), lw::WAITING);
    assert!(ids_with(&t, "-retry").is_empty() && ids_with(&t, "-incomplete").is_empty());
    // The note stays, with the original there.
    let line = ids_with(&t, "-o-line");
    assert_eq!(line.len(), 1);
    assert_eq!(text_of(find(&t, &line[0]).unwrap()), lw::OPEN_STEP_LINE);
    // The guard is open, as imported.
    let records = chat.guards().records().to_vec();
    assert!(chat.guards().is_open("t9"), "{records:?}");

    assert_eq!(
        w.machine.locks.load(Ordering::SeqCst),
        0,
        "copying and opening took no lock"
    );
    assert!(
        w.machine.tools.lock().unwrap().is_empty(),
        "copying and opening ran no tool"
    );
    assert!(
        w.server.requests().is_empty(),
        "copying and opening connected to nothing"
    );
    let tools_before = w.machine.tools.lock().unwrap().len();
    for (i, text) in ["one", "two", "three"].iter().enumerate() {
        say_and_wait(&mut a, &cid, text);
        let reqs = w.server.requests();
        assert_eq!(
            reqs.len(),
            i + 1,
            "one request per message and nothing else"
        );
        assert_inert_texts_absent(&reqs[i], &k);
        let chat = a.layer().chat(&cid).unwrap();
        assert_eq!(
            chat.guards().records(),
            records.as_slice(),
            "the guard is as it was"
        );
        assert!(chat.guards().is_open("t9"), "sending never clears it");
        let t = page(&mut a, &cid);
        check(&t);
        assert_eq!(ids_with(&t, "-o-line").len(), 1, "the note stays");
    }
    // The reply of the turn Hideout closed during was shown and kept: it is sent, as history.
    let first = &w.server.requests()[0].body;
    for needle in [
        k.user1.as_str(),
        k.reply1.as_str(),
        k.user2.as_str(),
        k.reply2.as_str(),
    ] {
        assert!(first.contains(needle), "{needle} not sent");
    }
    // Nothing but the model's own request: only its load went to the machine's tool, every
    // connection was the chat request, no folder of the engine was made, the folder is as it was.
    // The route takes its GPU lock once, to load the model for the first reply (as for any
    // chat); the copy, its page and the open step took none, and no later message took another.
    assert_eq!(w.machine.locks.load(Ordering::SeqCst), 1);
    let tools = w.machine.tools.lock().unwrap().clone();
    assert!(
        tools[tools_before..].iter().all(|t| t == "load"),
        "{tools:?}"
    );
    let n = w.server.requests().len();
    assert_eq!(n, 3);
    assert!(w
        .server
        .requests()
        .iter()
        .all(|r| r.line.starts_with("POST ")));
    assert!(!w.root.join("engine-config").exists());
    assert_eq!(files(&w.den), den_before);
    // A restart keeps the guard open and the page as it was.
    drop(a);
    let mut b = app(&w);
    let t = page(&mut b, &cid);
    check(&t);
    assert_eq!(ids_with(&t, "-o-line").len(), 1);
    assert!(b.layer().chat(&cid).unwrap().guards().is_open("t9"));
    assert_eq!(
        b.layer().chat(&cid).unwrap().guards().records(),
        records.as_slice()
    );
    // The original deleted: the note says it, and nothing runs.
    let out = hub(
        &mut b,
        call(
            "ui.child.action",
            json!({"panel": format!("{PANEL}.{}", e.id)}),
        ),
    );
    ok(&out);
    let t = page(&mut b, &cid);
    check(&t);
    let line = ids_with(&t, "-o-line");
    assert_eq!(
        text_of(find(&t, &line[0]).unwrap()),
        lw::OPEN_STEP_LINE_GONE
    );
    assert_eq!(files(&w.den), den_before);
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_conversation_too_long_for_the_model_says_so_with_no_retry_and_keeps_the_message() {
    let body = r#"{"error":"Context size has been exceeded."}"#;
    let w = world("toolong", Script::Error(400, body), true);
    let k = marks();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&finished_lines(&k)))]);
    let mut a = app(&w);
    let cid = copy_it(&mut a, &e.id);
    let _ = page(&mut a, &cid);
    let mine = marker();
    say_and_wait(&mut a, &cid, &format!("Long {mine}"));
    assert_eq!(w.server.requests().len(), 1);
    let t = page(&mut a, &cid);
    check(&t);
    let model = header_model(&t);
    let words = ids_with(&t, "-failed-words");
    assert_eq!(words.len(), 1, "{:?}", ids_with(&t, "-failed"));
    let line = find(&t, &words[0]).unwrap();
    assert_eq!(text_of(line), lw::too_long_for_model(&model, true));
    assert!(text_of(line).ends_with("or keep talking in the original."));
    assert_eq!(line["props"]["tone"], "attention");
    assert_eq!(line["props"]["live"], true, "said now, in this run");
    assert!(ids_with(&t, "-retry").is_empty(), "no Retry");
    assert!(ids_with(&t, "-failed-buttons").is_empty());
    // The message is kept, in the page and in the copy's rows.
    let mut all = Vec::new();
    texts(&t, &mut all);
    assert!(all.iter().any(|(_, x)| x.contains(&format!("Long {mine}"))));
    // A press that arrives anyway is refused with the short words and sends nothing.
    let out = press(&mut a, &cid, "t2-retry");
    assert!(answer_of(&out).get("error").is_some(), "{out:?}");
    assert!(
        serde_json::to_string(&out)
            .unwrap()
            .contains(lw::TOO_LONG_SHORT),
        "{out:?}"
    );
    assert_eq!(w.server.requests().len(), 1);
    drop(a);
    // After a restart: the same words, not announced again, still no Retry.
    let mut b = app(&w);
    let t = page(&mut b, &cid);
    check(&t);
    let words = ids_with(&t, "-failed-words");
    assert_eq!(words.len(), 1);
    let line = find(&t, &words[0]).unwrap();
    assert_eq!(text_of(line), lw::too_long_for_model(&model, true));
    assert_ne!(line["props"]["live"], true);
    assert!(ids_with(&t, "-retry").is_empty());
    // The original deleted: the way on is a new conversation only.
    let out = hub(
        &mut b,
        call(
            "ui.child.action",
            json!({"panel": format!("{PANEL}.{}", e.id)}),
        ),
    );
    ok(&out);
    let t = page(&mut b, &cid);
    check(&t);
    let words = ids_with(&t, "-failed-words");
    assert_eq!(
        text_of(find(&t, &words[0]).unwrap()),
        lw::too_long_for_model(&model, false)
    );
    assert!(!text_of(find(&t, &words[0]).unwrap()).contains("original"));
    // A new message can still be sent. The message that was too long stays in the conversation,
    // so it is sent again with the new one (the words above say as much: start a new one to
    // get away from it); this test only pins what is sent.
    w.server.set(Script::Complete(vec!["Ok."]));
    say_and_wait(&mut b, &cid, "Shorter");
    let reqs = w.server.requests();
    assert_eq!(reqs.len(), 2);
    assert!(reqs[1].body.contains(&format!("Long {mine}")) && reqs[1].body.contains("Shorter"));
    let t = page(&mut b, &cid);
    assert!(ids_with(&t, "-failed-words").is_empty());
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn the_delete_questions_say_what_they_said_and_a_message_sent_in_the_copy_goes_with_it() {
    let w = world("delete", Script::Complete(vec!["Fine."]), true);
    let k = marks();
    let m = marker();
    let e = entry(&w, 1, &format!("Title {m}"), "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&finished_lines(&k)))]);
    let old_t = w.old.join("transcripts");
    std::fs::create_dir_all(&old_t).unwrap();
    std::fs::write(old_t.join(format!("{}.jsonl", e.id)), format!("old {m}")).unwrap();
    let originals: BTreeMap<_, _> = files(&w.root)
        .into_iter()
        .filter(|(p, _)| !is_db(p) && !p.extension().is_some_and(|e| e == "lock"))
        .collect();
    let mut a = app(&w);
    let cid = copy_it(&mut a, &e.id);
    let mine = marker();
    say_and_wait(&mut a, &cid, &format!("Only here {mine}"));
    // The message is in the copy's rows and nowhere else.
    let at = marker_in(&w.root, &mine);
    assert!(!at.is_empty() && at.iter().all(|p| is_db(p)), "{at:?}");
    // The questions, as before.
    let ask_of = |a: &Service, id: &str| {
        a.children()
            .groups
            .iter()
            .flat_map(|g| g.rows.iter())
            .find(|r| r.id == id)
            .and_then(|r| r.action.as_ref())
            .unwrap()
            .ask
            .clone()
    };
    assert_eq!(ask_of(&a, &cid), lw::ask_delete_copy(&format!("Title {m}")),);
    assert_eq!(
        ask_of(&a, &cid),
        format!("Delete the copy \"Title {m}\" forever? Its messages are removed from this PC. The original it was copied from stays as it is. This can't be undone.")
    );
    let original_ask = ask_of(&a, &e.id);
    assert!(
        original_ask.contains("Its chat-only copy and the files Claude changed in fox den stay."),
        "{original_ask}"
    );
    assert!(original_ask.len() <= hideout_workbench::delete::ASK_BYTES);
    // The pages: the original still offers Open copy, never a second copy.
    let t = page(&mut a, &e.id);
    assert_unique_ids(&t);
    assert!(find(&t, "wb-copy").is_none());
    assert_eq!(text_of(find(&t, "wb-copy-open").unwrap()), "Open copy");
    assert!(text_of(find(&t, "wb-copied").unwrap()).ends_with(
        "Messages sent in either one after that aren't in the other. Deleting one leaves the other."
    ));
    // Delete the copy: its rows and the message go; the original and its files are as they were.
    let out = hub(
        &mut a,
        call(
            "ui.child.action",
            json!({"panel": format!("{PANEL}.{cid}")}),
        ),
    );
    ok(&out);
    pump_until(&mut a, "the purge", |_| {
        marker_in(&w.root, &mine).is_empty()
    });
    let after: BTreeMap<_, _> = files(&w.root)
        .into_iter()
        .filter(|(p, _)| {
            !is_db(p)
                && !p.to_string_lossy().contains("search")
                && !p.to_string_lossy().ends_with(".toml")
                && !p.extension().is_some_and(|e| e == "lock")
        })
        .collect();
    let originals: BTreeMap<_, _> = originals
        .into_iter()
        .filter(|(p, _)| !p.to_string_lossy().ends_with(".toml"))
        .collect();
    assert_eq!(after, originals, "the original is byte-identical");
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn the_switch_off_holds_a_copy_and_sends_nothing() {
    let w = world("off", Script::Complete(vec!["Fine."]), true);
    let k = marks();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&finished_lines(&k)))]);
    let mut a = app(&w);
    let cid = copy_it(&mut a, &e.id);
    drop(a);
    std::fs::write(w.data.join("workbench.toml"), "chat_only = false\n").unwrap();
    let mut b = app(&w);
    let t = page(&mut b, &cid);
    check(&t);
    assert_eq!(text_of(find(&t, "wb-chatonly-off").unwrap()), lw::OFF_LINE);
    assert!(find(&t, "wb-copy-continue").is_none());
    assert_ne!(status_of(&t), lw::WAITING);
    let composer = find(&t, "wb-composer").unwrap();
    assert!(composer["props"].get("send").is_none());
    assert_eq!(composer["props"]["hint"], lw::OFF_HINT);
    let out = try_send(&mut b, &cid, "hello?");
    assert!(answer_of(&out).get("error").is_some(), "{out:?}");
    assert!(serde_json::to_string(&out).unwrap().contains(lw::OFF_HINT));
    assert!(w.server.requests().is_empty());
    assert!(!b.layer().chat(&cid).unwrap().said_here());
    // Back on: the copy is as it was, the one-time line included (nothing was sent).
    drop(b);
    std::fs::write(w.data.join("workbench.toml"), "chat_only = true\n").unwrap();
    let mut c = app(&w);
    let t = page(&mut c, &cid);
    check(&t);
    assert!(find(&t, "wb-copy-continue").is_some());
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_reply_named_for_the_engine_is_an_earlier_reply_and_new_replies_name_the_model_now() {
    let w = world("labels", Script::Complete(vec!["Fine."]), true);
    let k = marks();
    let e = entry(&w, 1, "Hello", "Claude Sonnet");
    legacy(&w, &[(e.clone(), jsonl(&finished_lines(&k)))]);
    let mut a = app(&w);
    let cid = copy_it(&mut a, &e.id);
    let t = page(&mut a, &cid);
    check(&t);
    assert!(engines(&t).iter().all(|(_, l)| l == "Earlier reply"));
    say_and_wait(&mut a, &cid, "Hi");
    let t = page(&mut a, &cid);
    check(&t);
    let labels = engines(&t);
    let model = header_model(&t);
    assert_eq!(labels.last().unwrap().1, model);
    assert!(labels[..labels.len() - 1]
        .iter()
        .all(|(_, l)| l == "Earlier reply"));
    assert!(!model.to_lowercase().contains("claude"));
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_copy_made_before_the_count_was_kept_sends_and_keeps_its_copied_nodes_as_history() {
    use hideout_converse::convo::Recorder;
    use hideout_workbench::layer::Pin;
    let w = world("older", Script::Complete(vec!["Fine."]), true);
    let k = marks();
    let e = entry(&w, 1, "Open", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&open_step_lines(&k)))]);
    let mut a = app(&w);
    let cid = copy_it(&mut a, &e.id);
    let _ = page(&mut a, &cid);
    let layer_dir = a.layer().dir().to_path_buf();
    let (title, folder, pin) = {
        let c = a.layer().chat(&cid).unwrap();
        (c.title.clone(), c.folder.clone(), pin_of(c))
    };
    drop(a);
    // The pin as slice e1 wrote it: no count of the nodes that were copied in.
    {
        let mut rec = Recorder::new(&layer_dir, true);
        let convo = rec.load_kept(&cid).unwrap().unwrap();
        let old = Pin {
            imported: None,
            ..pin
        };
        rec.set_meta(&convo, &title, Some(&folder), Some(&old.encode()))
            .unwrap();
    }
    let mut b = app(&w);
    let t = page(&mut b, &cid);
    check(&t);
    assert_eq!(status_of(&t), lw::WAITING);
    assert!(ids_with(&t, "-retry").is_empty());
    assert!(b.layer().chat(&cid).unwrap().open_turn().is_none());
    say_and_wait(&mut b, &cid, "After");
    assert_inert_texts_absent(&w.server.requests()[0], &k);
    assert!(w.server.requests()[0].body.contains(&k.reply1));
    drop(b);
    // The count was kept with the first message: a restart reads the new reply as new.
    let mut c = app(&w);
    let t = page(&mut c, &cid);
    check(&t);
    assert!(find(&t, "wb-copy-continue").is_none());
    assert_eq!(status_of(&t), lw::WAITING);
    say_and_wait(&mut c, &cid, "Again");
    assert_eq!(w.server.requests().len(), 2);
    let _ = std::fs::remove_dir_all(&w.root);
}

/// The pin of a chat as the layer keeps it (without the count of copied nodes).
fn pin_of(c: &hideout_workbench::layer::Chat) -> hideout_workbench::layer::Pin {
    use hideout_workbench::layer::Pin;
    Pin {
        model: c.pinned.clone(),
        role: c.role.clone(),
        end: None,
        replies: c
            .reply_models
            .iter()
            .filter(|(_, m)| **m != c.pinned)
            .map(|(n, m)| (*n, m.clone()))
            .collect(),
        imported: None,
    }
}

#[test]
fn every_state_of_a_copy_page_has_unique_ids_and_none_of_the_banned_words() {
    let w = world("states", Script::Stall(vec!["Thinking "]), true);
    let k = marks();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    let e2 = entry(&w, 2, "Open", "Qwen 27B");
    legacy(
        &w,
        &[
            (e.clone(), torn(&finished_lines(&k), 5)),
            (e2.clone(), jsonl(&open_step_lines(&k))),
        ],
    );
    let mut a = app(&w);
    let cid = copy_it(&mut a, &e.id);
    let cid2 = copy_it(&mut a, &e2.id);
    for id in [&cid, &cid2] {
        check(&page(&mut a, id));
    }
    // While a reply streams.
    send(&mut a, &cid, "Go on");
    pump_until(&mut a, "the first words", |a| {
        a.layer()
            .chat(&cid)
            .and_then(|c| c.run.as_ref())
            .is_some_and(|r| !r.partial.is_empty())
    });
    let t = page(&mut a, &cid);
    check(&t);
    assert!(text_of(find(&t, "wb-state").unwrap()).contains("is answering"));
    assert!(find(&t, "wb-stop").is_some());
    // Stopped.
    ok(&press(&mut a, &cid, "wb-stop"));
    pump_until(&mut a, "the stop", |a| idle(a, &cid));
    w.server.release.store(true, Ordering::SeqCst);
    let t = page(&mut a, &cid);
    check(&t);
    // A failure with no word: Retry is there for a message sent in the copy, and it sends again.
    w.server.set(Script::Error(500, r#"{"error":"boom"}"#));
    send(&mut a, &cid, "Once more");
    pump_until(&mut a, "the failure", |a| idle(a, &cid));
    let t = page(&mut a, &cid);
    check(&t);
    let retry = ids_with(&t, "-retry");
    assert_eq!(retry.len(), 1, "{retry:?}");
    w.server.set(Script::Complete(vec!["Better."]));
    ok(&press(&mut a, &cid, &retry[0]));
    pump_until(&mut a, "the retry", |a| idle(a, &cid));
    let t = page(&mut a, &cid);
    check(&t);
    assert!(ids_with(&t, "-retry").is_empty());
    // The original deleted and the switch off.
    let out = hub(
        &mut a,
        call(
            "ui.child.action",
            json!({"panel": format!("{PANEL}.{}", e.id)}),
        ),
    );
    ok(&out);
    for id in [&cid, &cid2] {
        check(&page(&mut a, id));
    }
    let _ = std::fs::remove_dir_all(&w.root);
}

const IN_STREAM_ERROR: &str = include_str!("fixtures/stream_context_error.sse");
const IN_STREAM_CUT: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Half\"}}]}\n\ndata: {\"error\":{\"message\":\"Model unloaded.\"}}\n\n";

#[test]
fn an_error_inside_a_stream_that_began_is_too_long_only_when_nothing_came_and_it_says_so() {
    let w = world("instream", Script::InStream(IN_STREAM_ERROR), true);
    let k = marks();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&finished_lines(&k)))]);
    let mut a = app(&w);
    let cid = copy_it(&mut a, &e.id);
    let _ = page(&mut a, &cid);
    say_and_wait(&mut a, &cid, "Long");
    let t = page(&mut a, &cid);
    check(&t);
    let model = header_model(&t);
    let words = ids_with(&t, "-failed-words");
    assert_eq!(words.len(), 1);
    assert_eq!(
        text_of(find(&t, &words[0]).unwrap()),
        lw::too_long_for_model(&model, true)
    );
    assert!(ids_with(&t, "-retry").is_empty());
    // An error after words came is a cut reply with Retry, as before.
    w.server.set(Script::InStream(IN_STREAM_CUT));
    say_and_wait(&mut a, &cid, "Again");
    let t = page(&mut a, &cid);
    check(&t);
    assert!(ids_with(&t, "-failed-words").is_empty());
    assert!(!ids_with(&t, "-retry").is_empty());
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_history_over_the_size_of_a_request_is_too_long_and_nothing_is_sent() {
    let w = world("toolarge", Script::Complete(vec!["Never."]), true);
    let k = marks();
    let e = entry(&w, 1, "Big", "Qwen 27B");
    let mut lines = finished_lines(&k);
    lines.push(tr::prompt_line(&"x".repeat(6000)));
    lines.push(say("ok"));
    lines.push(end());
    legacy(&w, &[(e.clone(), jsonl(&lines))]);
    // The size a request may have is scaled down to 4 KiB for the test.
    let mut a = app_limited(&w, limits_with(4096));
    let cid = copy_it(&mut a, &e.id);
    let _ = page(&mut a, &cid);
    say_and_wait(&mut a, &cid, "Go");
    assert!(w.server.requests().is_empty(), "nothing went to the model");
    let t = page(&mut a, &cid);
    check(&t);
    let words = ids_with(&t, "-failed-words");
    assert_eq!(words.len(), 1);
    assert_eq!(
        text_of(find(&t, &words[0]).unwrap()),
        lw::too_long_for_model(&header_model(&t), true)
    );
    assert!(ids_with(&t, "-retry").is_empty());
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_links_read_that_fails_after_a_send_holds_the_conversations_and_keeps_the_count() {
    use hideout_converse::convo::Recorder;
    use hideout_workbench::layer::{Health, Pin};
    let w = world("links", Script::Complete(vec!["Fine."]), true);
    let k = marks();
    let e = entry(&w, 1, "Open", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&open_step_lines(&k)))]);
    let mut a = app(&w);
    let cid = copy_it(&mut a, &e.id);
    let layer_dir = a.layer().dir().to_path_buf();
    let _ = page(&mut a, &cid);
    let count = a.layer().chat(&cid).unwrap().graph().len() as u64;
    say_and_wait(&mut a, &cid, "One");
    hideout_converse::import::break_links_for_tests(&layer_dir).unwrap();
    say_and_wait(&mut a, &cid, "Two");
    // Held, as an unreadable list is: nothing is drawn as a normal conversation.
    assert_eq!(a.layer().health(), Health::Broken);
    // The count that tells copied nodes from new ones is still in the pin.
    let metas = Recorder::new(&layer_dir, true).list_kept().unwrap();
    let meta = metas.iter().find(|m| m.id == cid).expect("kept");
    assert_eq!(
        Pin::parse(meta.model.as_deref().unwrap()).imported,
        Some(count)
    );
    drop(a);
    let b = app(&w);
    assert_eq!(b.layer().health(), Health::Broken);
    assert!(b.layer().chat(&cid).is_none());
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_copy_whose_links_cant_be_read_but_reopens_never_loses_the_count_when_sent_in() {
    use hideout_converse::convo::Recorder;
    use hideout_workbench::layer::{Health, Pin};
    let w = world("links2", Script::Complete(vec!["Fine.", "Again."]), true);
    let k = marks();
    let e = entry(&w, 1, "Open", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&open_step_lines(&k)))]);
    let mut a = app(&w);
    let cid = copy_it(&mut a, &e.id);
    let layer_dir = a.layer().dir().to_path_buf();
    let _ = page(&mut a, &cid);
    let count = a.layer().chat(&cid).unwrap().graph().len() as u64;
    say_and_wait(&mut a, &cid, "One");
    drop(a);
    // The links are gone; a fresh start reads none and opens the conversation with no link
    // (copy: None): the count must be kept as it was, not written as none.
    hideout_converse::import::clear_links_for_tests(&layer_dir).unwrap();
    let mut b = app(&w);
    let _ = page(&mut b, &cid);
    assert_eq!(b.layer().health(), Health::Ok);
    assert!(b.layer().chat(&cid).unwrap().copy.is_none());
    say_and_wait(&mut b, &cid, "Two");
    drop(b);
    let metas = Recorder::new(&layer_dir, true).list_kept().unwrap();
    let meta = metas.iter().find(|m| m.id == cid).expect("kept");
    assert_eq!(
        Pin::parse(meta.model.as_deref().unwrap()).imported,
        Some(count)
    );
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_copy_that_begins_with_replies_sends_from_its_first_message_and_loses_no_text_of_the_user() {
    let w = world("lead", Script::Complete(vec!["Fine."]), true);
    let k = marks();
    let e = entry(&w, 1, "Lead", "Qwen 27B");
    // The first message of the original can't be read: the copy begins with its reply.
    let mut text = String::new();
    for (i, l) in finished_lines(&k).iter().enumerate() {
        if i == 0 {
            text.push_str("{\"dir\":\"out\",\"kind\":\"prom\n");
        } else {
            text.push_str(&format!("{l}\n"));
        }
    }
    legacy(&w, &[(e.clone(), text)]);
    let mut a = app(&w);
    let cid = copy_it(&mut a, &e.id);
    let _ = page(&mut a, &cid);
    say_and_wait(&mut a, &cid, "Next");
    let req = &w.server.requests()[0];
    let m = messages(req);
    assert_eq!(m[0].0, "system");
    // Decided: replies before the first user message are left out, so the history begins with a
    // user turn (templates may refuse an assistant turn there). Nothing the user wrote is lost.
    assert_eq!(m[1].0, "user", "{m:?}");
    assert!(!req.body.contains(&k.reply1));
    assert!(req.body.contains(&k.user2) && req.body.contains(&k.reply2));
    let _ = std::fs::remove_dir_all(&w.root);
}

#[test]
fn a_refused_send_in_a_copy_does_not_change_the_header_model() {
    let w = world("refused", Script::Complete(vec!["Fine."]), true);
    let k = marks();
    let e = entry(&w, 1, "Hello", "Qwen 27B");
    legacy(&w, &[(e.clone(), jsonl(&finished_lines(&k)))]);
    let mut a = app(&w);
    let cid = copy_it(&mut a, &e.id);
    let layer_dir = a.layer().dir().to_path_buf();
    let t = page(&mut a, &cid);
    let pinned = header_model(&t);
    drop(a);
    // How the copy is saved becomes unreadable: a send is refused (Saving unknown).
    {
        let db = layer_dir.join(hideout_converse::store::DB_FILE);
        let mut bytes = std::fs::read(&db).unwrap();
        let needle = b"standard";
        let at = bytes
            .windows(needle.len())
            .rposition(|x| x == needle)
            .expect("the scope is stored as text");
        bytes[at..at + needle.len()].copy_from_slice(b"mystery!");
        std::fs::write(&db, bytes).unwrap();
    }
    // This PC now answers with another model than the one the copy was made with.
    let mut b = app_with_model(&w, "Another model");
    let t = page(&mut b, &cid);
    assert_eq!(header_model(&t), pinned);
    let out = try_send(&mut b, &cid, "Hi");
    assert!(
        serde_json::to_string(&out)
            .unwrap()
            .contains(lw::UNKNOWN_HINT),
        "{out:?}"
    );
    assert_eq!(w.server.requests().len(), 0);
    let t = page(&mut b, &cid);
    assert_eq!(header_model(&t), pinned, "a refused send changes nothing");
    let _ = std::fs::remove_dir_all(&w.root);
}
