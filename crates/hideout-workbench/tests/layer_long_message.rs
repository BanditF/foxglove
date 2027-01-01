//! A long message in the chat-only layer against a model loaded with a small window (#2123),
//! driven whole through the app: window-free and mock-only. The model's server is a fake on a
//! loopback port of this test; the local route's machine is a recorder whose model list says
//! what size the model is loaded with, and that can change after the first start. Scratch
//! folders are next to the test binary (never %TEMP%).
//!
//! What must hold:
//! - A server that read only the first part of a long message (its own count of what it read far
//!   below what was sent) leaves the reply kept and finished, the page saying so, and no Retry.
//! - A usual count, or no count at all, says nothing.
//! - A model loaded smaller after the start is read once at the next send: a message that can't
//!   fit is refused in the too-long words and nothing is sent; a list that can't be read, or a
//!   model that fits, never refuses.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::Session;
use hideout_acp::Limits;
use hideout_workbench::layer_page::words as lw;
use hideout_workbench::live::{Input, Setup};
use hideout_workbench::route_local::http::StreamLimits;
use hideout_workbench::route_local::warm::{Alarm, Warm, Warmth};
use hideout_workbench::route_local::{Held, LocalRoute, LocalSpec, Machine, Ran};
use hideout_workbench::service::{Engine, Service, PANEL};
use hideout_workbench::store::Store;
use serde_json::{json, Value};

const WAIT: Duration = Duration::from_secs(30);
const MODEL: &str = "qwen/qwen4-35b-a3b";

// ---------------------------------------------------------------------------------------------
// The machine of the local route: the model is loaded with the size `context` says, read by
// every list. 0 makes the list's answer unreadable (None); `Some(-)` in `no_value` drops the
// field from the instance.

struct Fake {
    loaded: Mutex<bool>,
    context: AtomicU64,
    no_field: Mutex<bool>,
    lists: AtomicUsize,
    /// Another program's instance of the same model, at this size (0: none).
    other: AtomicU64,
    /// The identifier our load was given.
    ours: Mutex<String>,
}

impl Fake {
    fn new(context: u64) -> Fake {
        Fake {
            loaded: Mutex::new(false),
            context: AtomicU64::new(context),
            no_field: Mutex::new(false),
            lists: AtomicUsize::new(0),
            other: AtomicU64::new(0),
            ours: Mutex::new("m1".into()),
        }
    }
}

impl Machine for Fake {
    fn list(&self, _: Duration) -> Option<Value> {
        self.lists.fetch_add(1, Ordering::SeqCst);
        let c = self.context.load(Ordering::SeqCst);
        if c == 0 {
            return None;
        }
        let ours = self.ours.lock().unwrap().clone();
        let inst = if *self.no_field.lock().unwrap() {
            json!({"id": ours})
        } else {
            json!({"id": ours, "config": {"context_length": c}})
        };
        let mut all = vec![inst];
        let o = self.other.load(Ordering::SeqCst);
        if o > 0 {
            all.insert(0, json!({"id": "other", "config": {"context_length": o}}));
        }
        let loaded = if *self.loaded.lock().unwrap() {
            json!(all)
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
        if args.first().map(String::as_str) == Some("load") {
            if let Some(at) = args.iter().position(|a| a == "--identifier") {
                *self.ours.lock().unwrap() = args[at + 1].clone();
            }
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
        Some(Held::new(()))
    }
}

// ---------------------------------------------------------------------------------------------
// The model's server: one streamed answer whose usage line is as the test says.

struct Server {
    address: String,
    /// The usage line: None sends none.
    usage: Arc<Mutex<Option<&'static str>>>,
    requests: Arc<AtomicUsize>,
}

fn delta(t: &str) -> String {
    format!(
        "data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":{}}}}}]}}\n\n",
        json!(t)
    )
}

impl Server {
    fn start(usage: Option<&'static str>) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let usage = Arc::new(Mutex::new(usage));
        let requests = Arc::new(AtomicUsize::new(0));
        let (u, r) = (usage.clone(), requests.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(conn) = conn else { break };
                let (u, r) = (u.clone(), r.clone());
                std::thread::spawn(move || answer(conn, u, r));
            }
        });
        Server {
            address,
            usage,
            requests,
        }
    }

    fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

fn answer(mut conn: TcpStream, usage: Arc<Mutex<Option<&'static str>>>, n: Arc<AtomicUsize>) {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let (head_end, len) = loop {
        let k = conn.read(&mut buf).unwrap_or(0);
        if k == 0 {
            return;
        }
        raw.extend_from_slice(&buf[..k]);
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
        let k = conn.read(&mut buf).unwrap_or(0);
        if k == 0 {
            return;
        }
        raw.extend_from_slice(&buf[..k]);
    }
    n.fetch_add(1, Ordering::SeqCst);
    let _ = conn.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
    );
    let _ = conn.write_all(delta("Here is the reply.").as_bytes());
    let _ = conn.write_all(
        b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
    );
    if let Some(u) = *usage.lock().unwrap() {
        let _ = conn.write_all(format!("data: {{\"choices\":[],\"usage\":{u}}}\n\n").as_bytes());
    }
    let _ = conn.write_all(b"data: [DONE]\n\n");
}

// ---------------------------------------------------------------------------------------------
// The world and the hub's side, in process.

struct World {
    root: PathBuf,
    data: PathBuf,
    den: PathBuf,
    server: Server,
    machine: Arc<Fake>,
}

fn world(name: &str, usage: Option<&'static str>, context: u64) -> World {
    let exe = std::env::current_exe().unwrap();
    let root = exe.parent().unwrap().join(format!(
        "hideout-workbench-trunc-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let (data, den) = (root.join("data"), root.join("fox den"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&den).unwrap();
    std::fs::write(data.join("workbench.toml"), "chat_only = true\n").unwrap();
    World {
        root,
        data,
        den,
        server: Server::start(usage),
        machine: Arc::new(Fake::new(context)),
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

/// The app with the local route's warm-up, as the app has it: the first start is the warm-up's,
/// and later sends are handed what it got.
fn app(w: &World) -> Service {
    let mut spec = LocalSpec::shipped();
    spec.address = w.server.address.clone();
    let route = Arc::new(Mutex::new(LocalRoute::new(spec)));
    let setup = Setup {
        spec: hideout_acp::claude_agent(),
        install: None,
        lookup: None,
        config_dir: w.root.join("engine-config"),
        extra_args: vec![],
        parent: Some(Arc::new(|_: &str| None)),
        limits: Limits::default(),
        route: route.clone(),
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
    let tx = a.sender();
    let warm = Warm::shared(
        route,
        w.machine.clone(),
        Arc::new(move || {
            let _ = tx.send(Input::Wake);
        }),
        Arc::new(Instant::now),
    );
    let mut a = a.with_local(warm.clone(), Alarm::default());
    warm.begin_for(None);
    until(&mut a, "the warm-up", |a| {
        matches!(a.warm().unwrap().warmth(), Warmth::Ready { .. })
    });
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

// ---------------------------------------------------------------------------------------------

/// `n` words of synthetic text, about 9 bytes each: `n` of 1400 is over 12,000 bytes.
fn long_text(n: usize) -> String {
    (0..n)
        .map(|i| format!("alpha{i:03}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Everything in `n` whose id ends with `suffix`.
fn ids_with(n: &Value, suffix: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![n];
    while let Some(x) = stack.pop() {
        if x["id"].as_str().is_some_and(|i| i.ends_with(suffix)) {
            out.push(x["id"].as_str().unwrap().to_string());
        }
        stack.extend(x["children"].as_array().into_iter().flatten());
    }
    out
}

/// A new chat-only conversation; `text` sent and waited for. Returns its id.
fn say(a: &mut Service, w: &World, text: &str) -> String {
    let id = new_draft(a, w);
    send(a, &id, text);
    until(a, "the reply", |a| idle(a, &id));
    id
}

const USUAL: &str = r#"{"prompt_tokens":3600,"completion_tokens":20,"total_tokens":3620}"#;
const LOW: &str = r#"{"prompt_tokens":1900,"completion_tokens":148,"total_tokens":2048}"#;

#[test]
fn a_server_that_read_only_the_first_part_is_said_under_the_kept_reply_with_no_retry() {
    let w = world("cut", Some(LOW), 262_144);
    let mut a = app(&w);
    let id = say(&mut a, &w, &long_text(1400));
    assert_eq!(w.server.requests(), 1);
    let t = page(&mut a, &id);
    let lines = ids_with(&t, "-cut-input");
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line = find(&t, &lines[0]).unwrap();
    let model = a.layer().chat(&id).unwrap().model.clone();
    assert_eq!(text_of(line), lw::read_a_part(&model));
    assert!(!text_of(line).contains("chat-only conversation with"));
    assert_eq!(line["props"]["tone"], "attention");
    assert_eq!(line["props"]["live"], true);
    // The reply is kept, finished (no unfinished line, no failure), and there is no Retry.
    assert_eq!(text_of(find(&t, "t0-0").unwrap()), "Here is the reply.");
    assert!(ids_with(&t, "-retry").is_empty());
    assert!(ids_with(&t, "-failed-words").is_empty());
    assert!(ids_with(&t, "-incomplete").is_empty());
    assert!(a.layer().chat(&id).unwrap().cut.is_none());
    // A new message starts clean: the line is about the last reply only (the server now counts
    // what it was sent, history included).
    *w.server.usage.lock().unwrap() = Some(USUAL);
    send(&mut a, &id, "short");
    until(&mut a, "the second reply", |a| idle(a, &id));
    let t = page(&mut a, &id);
    assert!(ids_with(&t, "-cut-input").is_empty(), "{t}");
}

#[test]
fn a_usual_count_or_none_or_a_short_message_says_nothing() {
    for (name, usage, words) in [
        ("usual", Some(USUAL), 1400),
        ("nousage", None, 1400),
        // A short request with a low count is never compared.
        ("short", Some(r#"{"prompt_tokens":5,"total_tokens":9}"#), 10),
        // A count of nothing is no reading.
        (
            "zero",
            Some(r#"{"prompt_tokens":0,"total_tokens":0}"#),
            1400,
        ),
    ] {
        let w = world(name, usage, 262_144);
        let mut a = app(&w);
        let id = say(&mut a, &w, &long_text(words));
        assert_eq!(w.server.requests(), 1, "{name}");
        let t = page(&mut a, &id);
        assert!(ids_with(&t, "-cut-input").is_empty(), "{name}");
        assert_eq!(
            text_of(find(&t, "t0-0").unwrap()),
            "Here is the reply.",
            "{name}"
        );
    }
}

#[test]
fn a_model_loaded_smaller_after_the_start_is_read_at_the_send_and_the_message_is_refused() {
    let w = world("smaller", Some(USUAL), 262_144);
    let mut a = app(&w);
    // Loaded again, smaller, by another program after the warm-up.
    w.machine.context.store(2048, Ordering::SeqCst);
    let id = say(&mut a, &w, &long_text(2000));
    assert_eq!(w.server.requests(), 0, "nothing was sent");
    let t = page(&mut a, &id);
    let words = ids_with(&t, "-failed-words");
    assert_eq!(words.len(), 1, "{words:?}");
    let line = find(&t, &words[0]).unwrap();
    let said = text_of(line);
    assert!(
        said.starts_with("This conversation is too long for "),
        "{said}"
    );
    assert!(said.ends_with("To go on, start a new chat-only conversation."));
    assert_eq!(line["props"]["tone"], "attention");
    assert!(ids_with(&t, "-retry").is_empty(), "no Retry");
    assert!(ids_with(&t, "-cut-input").is_empty());
    // The message is kept.
    assert!(find(&t, "t0-you").is_some());
    // A message that fits the new size goes (in a new conversation: the long one is still in
    // this one's history), and the meter reads the size the model has now.
    *w.server.usage.lock().unwrap() =
        Some(r#"{"prompt_tokens":90,"completion_tokens":10,"total_tokens":100}"#);
    let id = say(&mut a, &w, "short one");
    assert_eq!(w.server.requests(), 1);
    let t = page(&mut a, &id);
    assert!(ids_with(&t, "-failed-words").is_empty());
    assert_eq!(
        text_of(find(&t, "wb-context").unwrap()),
        "Active context: 100 of 2K (4%)"
    );
}

#[test]
fn a_size_that_can_t_be_read_never_refuses_and_is_never_zero() {
    for (name, make) in [
        ("nolist", 0u64),
        // No size in the instance: no reading.
        ("nofield", 1u64),
    ] {
        let w = world(name, Some(USUAL), 262_144);
        let mut a = app(&w);
        if make == 0 {
            w.machine.context.store(0, Ordering::SeqCst);
        } else {
            *w.machine.no_field.lock().unwrap() = true;
        }
        let id = say(&mut a, &w, &long_text(2000));
        assert_eq!(w.server.requests(), 1, "{name}: sent");
        let t = page(&mut a, &id);
        assert!(ids_with(&t, "-failed-words").is_empty(), "{name}");
        // The start's own size is what the meter keeps: never 0, never a made-up one.
        let meter = text_of(find(&t, "wb-context").unwrap());
        assert!(meter.starts_with("Active context: "), "{name}: {meter}");
        assert!(!meter.contains("of 0"), "{name}: {meter}");
    }
}

#[test]
fn the_bound_is_on_the_last_message_with_whitespace_and_repeats_collapsed() {
    use hideout_workbench::layer::{collapsed_bytes, floor_tokens, read_only_a_part};
    assert_eq!(collapsed_bytes("a    b\n\n  c"), 5);
    assert_eq!(collapsed_bytes("-------"), 1);
    assert_eq!(collapsed_bytes("\u{4e00}\u{4e01}"), 6);
    // The run-2 message: over the size of a 2048 window, and a 1900 count is below its floor.
    let m = long_text(1400);
    assert!(floor_tokens(&m) > 2048, "{}", floor_tokens(&m));
    assert!(read_only_a_part(1900, &m));
    assert!(!read_only_a_part(floor_tokens(&m), &m));
    assert!(!read_only_a_part(3000, &m));
    // No reading, and short messages, never.
    assert!(!read_only_a_part(0, &m));
    assert!(!read_only_a_part(1, &long_text(100)));
}

#[test]
fn history_cache_or_layout_never_make_a_cut() {
    // A big earlier turn, then a message of about 2.5 KB whose count is low (a cache, or
    // reasoning stripped from the history): the whole body over 6 bytes a unit would call it a
    // cut; the last message alone doesn't.
    let w = world("history", Some(USUAL), 262_144);
    let mut a = app(&w);
    let id = say(&mut a, &w, &long_text(1400));
    *w.server.usage.lock().unwrap() = Some(r#"{"prompt_tokens":1000,"total_tokens":1020}"#);
    let second = "It reads plainly and goes on. ".repeat(90);
    assert!(second.len() > 2500);
    send(&mut a, &id, &second);
    until(&mut a, "the second reply", |a| idle(a, &id));
    let t = page(&mut a, &id);
    assert!(ids_with(&t, "-cut-input").is_empty());
    assert_eq!(w.server.requests(), 2);
}

#[test]
fn a_whitespace_heavy_paste_or_cjk_text_with_a_healthy_count_says_nothing() {
    // Indented code: thousands of bytes of spaces, and a small count as is right for it.
    let code = "        if x:\n            y = 1;\n".repeat(300);
    assert!(code.len() > 8000);
    // CJK: 3 bytes a character, about a unit a character.
    let cjk: String = (0..2600u32)
        .map(|i| char::from_u32(0x4e00 + i).unwrap())
        .collect();
    for (name, text, usage) in [
        (
            "code",
            code,
            r#"{"prompt_tokens":1100,"total_tokens":1200}"#,
        ),
        ("cjk", cjk, r#"{"prompt_tokens":2700,"total_tokens":2800}"#),
    ] {
        let w = world(name, Some(usage), 262_144);
        let mut a = app(&w);
        let id = say(&mut a, &w, &text);
        assert_eq!(w.server.requests(), 1, "{name}");
        let t = page(&mut a, &id);
        assert!(ids_with(&t, "-cut-input").is_empty(), "{name}");
    }
}

#[test]
fn two_instances_the_one_the_request_goes_to_sets_the_window() {
    // Ours at 262K, another program's at 4096: the long message is not refused and the meter
    // reads our size.
    let w = world("two", Some(USUAL), 262_144);
    let mut a = app(&w);
    w.machine.other.store(4096, Ordering::SeqCst);
    let id = say(&mut a, &w, &long_text(2000));
    assert_eq!(w.server.requests(), 1);
    let t = page(&mut a, &id);
    assert!(ids_with(&t, "-failed-words").is_empty());
    assert!(text_of(find(&t, "wb-context").unwrap()).contains("of 262K"));
}
