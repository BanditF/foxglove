//! The local route's warm-up, its server start through the hub, and its idle end (plan A3 S2b,
//! #1762), against a recorded machine and a hand-set clock: no server, no tool, no GPU, no lock
//! file, no hub and no window. The hub's side (the allowlist, the record) is
//! crates/hideout-services/tests/local.rs.
//!
//! What must hold:
//! - A page in sight with the local route asks the hub to start a server that doesn't answer,
//!   then loads the model under the lock; the status line says "Starting local model…", then
//!   ready. A server that answers already is never asked for.
//! - Nothing warms while the GPU is set aside (the fact or the file); an API-key route never does.
//! - Send during the warm-up waits for it and gets what it got ready.
//! - The hub refusing or failing the start falls back to S2's refusal (Retry).
//! - Idle: after ttl_s (600 s) with no turn, the model loaded here is unloaded, and the server is
//!   stopped through the hub only when the hub said it started it and no model is loaded.
//! - The loop's feed: a wake and the deadline are empty lines; the pipe's end is the end.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hideout_acp::model::Failure;
use hideout_workbench::route_local::warm::{
    self, prewarms, words, Ask, Fed, Feed, Server, Warm, Warmth,
};
use hideout_workbench::route_local::{Held, LocalRoute, LocalSpec, Machine, NotPrepared, Ran};
use serde_json::{json, Value};

const QWEN4: &str = "qwen/qwen4-35b-a3b";
const WAIT: Duration = Duration::from_secs(10);

/// A machine that records what the route asks of it.
#[derive(Default)]
struct Fake {
    up: AtomicBool,
    reserved_file: AtomicBool,
    /// Loads of the Workbench's own, by identifier; and another job's load.
    loaded: Mutex<BTreeSet<String>>,
    other_loaded: AtomicBool,
    /// Free graphics memory in MiB (0: the usual 30,000), and the context our last load was
    /// asked for, which the server then reports (0: 262,144).
    free: AtomicU64,
    asked: AtomicU64,
    runs: Mutex<Vec<Vec<String>>>,
    lists: Mutex<usize>,
}

impl Fake {
    fn runs(&self) -> Vec<Vec<String>> {
        self.runs.lock().unwrap().clone()
    }

    fn asked_context(&self) -> u64 {
        match self.asked.load(Ordering::SeqCst) {
            0 => 262_144,
            n => n,
        }
    }

    fn lists(&self) -> usize {
        *self.lists.lock().unwrap()
    }
}

impl Machine for Fake {
    fn list(&self, _limit: Duration) -> Option<Value> {
        *self.lists.lock().unwrap() += 1;
        if !self.up.load(Ordering::SeqCst) {
            return None;
        }
        let mut instances: Vec<Value> = self
            .loaded
            .lock()
            .unwrap()
            .iter()
            .map(|i| json!({"id": i, "config": {"context_length": self.asked_context()}}))
            .collect();
        if self.other_loaded.load(Ordering::SeqCst) {
            instances.push(json!({"id": QWEN4, "config": {"context_length": 8192}}));
        }
        Some(json!({"models": [
            {"key": QWEN4, "size_bytes": 21u64 << 30, "loaded_instances": instances}
        ]}))
    }

    fn tool_present(&self) -> bool {
        true
    }

    fn run_tool(&self, args: &[String], _limit: Duration) -> Ran {
        self.runs.lock().unwrap().push(args.to_vec());
        match args[0].as_str() {
            "load" => {
                let at = args.iter().position(|a| a == "--context-length").unwrap();
                self.asked
                    .store(args[at + 1].parse().unwrap(), Ordering::SeqCst);
                self.loaded.lock().unwrap().insert(args[3].clone());
            }
            "unload" => {
                self.loaded.lock().unwrap().remove(&args[1]);
            }
            _ => {}
        }
        Ran::Exited(0)
    }

    fn free_vram_mib(&self) -> Option<u64> {
        Some(match self.free.load(Ordering::SeqCst) {
            0 => 30_000,
            n => n,
        })
    }

    fn reserved_file(&self) -> bool {
        self.reserved_file.load(Ordering::SeqCst)
    }

    fn lock(&self, _purpose: &str, _wait: Duration, _waiting: &mut dyn FnMut()) -> Option<Held> {
        Some(Held::new(()))
    }
}

struct Rig {
    warm: Warm,
    fake: Arc<Fake>,
    woken: Receiver<()>,
    now: Arc<Mutex<Instant>>,
}

fn rig(up: bool) -> Rig {
    let fake = Arc::new(Fake::default());
    fake.up.store(up, Ordering::SeqCst);
    let (tx, woken) = mpsc::channel();
    let tx = Mutex::new(tx);
    let now = Arc::new(Mutex::new(Instant::now()));
    let clock = now.clone();
    let warm = Warm::new(
        LocalRoute::new(LocalSpec::shipped()),
        fake.clone(),
        Arc::new(move || {
            let _ = tx.lock().unwrap().send(());
        }),
        Arc::new(move || *clock.lock().unwrap()),
    );
    Rig {
        warm,
        fake,
        woken,
        now,
    }
}

impl Rig {
    /// Waits (woken, never slept) until `done` holds.
    fn until(&self, what: &str, done: impl Fn(&Warm) -> bool) {
        let end = Instant::now() + WAIT;
        while !done(&self.warm) {
            let left = end.saturating_duration_since(Instant::now());
            assert!(
                self.woken.recv_timeout(left).is_ok(),
                "{what}: {:?}",
                self.warm.warmth()
            );
        }
    }

    fn asks_until(&self, want: &[Ask]) -> Vec<Ask> {
        let got = Mutex::new(Vec::new());
        self.until("asks", |w| {
            let mut g = got.lock().unwrap();
            g.extend(w.take_asks());
            g.len() >= want.len()
        });
        got.into_inner().unwrap()
    }

    fn ready(&self) -> bool {
        matches!(self.warm.warmth(), Warmth::Ready { .. })
    }

    fn advance(&self, secs: u64) {
        *self.now.lock().unwrap() += Duration::from_secs(secs);
    }
}

#[test]
fn a_page_in_sight_starts_the_server_through_the_hub_then_loads() {
    let r = rig(false);
    assert!(r.warm.visibility("workbench", "visible"));
    assert_eq!(
        r.warm.words(),
        Some((words::STARTING.to_string(), "active")),
        "the status line while warming"
    );
    assert_eq!(r.asks_until(&[Ask::Start]), [Ask::Start]);
    // Nothing is loaded before the hub's last word.
    assert!(r.fake.runs().is_empty());
    r.warm.on_server(Server::Starting, true);
    r.fake.up.store(true, Ordering::SeqCst);
    r.warm.on_server(Server::Running, true);
    r.until("ready", |_| r.ready());
    assert!(r.warm.ours(), "the hub said it started it");
    let runs = r.fake.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0][0], "load");
    assert!(runs[0].contains(&"600".to_string()), "S2's TTL: {runs:?}");
    assert_eq!(r.warm.words().unwrap().0, words::ready(QWEN4), "then ready");
    // In sight again: it is ready, nothing more starts.
    assert!(!r.warm.visibility("workbench.c1", "visible"));
}

#[test]
fn a_server_that_answers_already_is_never_asked_for_and_never_stopped() {
    let r = rig(true);
    assert!(r.warm.visibility("workbench", "visible"));
    r.until("ready", |_| r.ready());
    assert!(
        r.warm.take_asks().is_empty(),
        "no start for a running server"
    );
    assert!(!r.warm.ours());
    // Idle: the model loaded here is unloaded; the server is not ours, so no stop.
    r.advance(600);
    assert!(r.warm.tick());
    r.until("idle", |w| {
        w.deadline().is_none() && r.fake.runs().len() == 2
    });
    assert_eq!(r.fake.runs()[1][0], "unload");
    assert!(
        r.warm.take_asks().is_empty(),
        "a server the hub didn't start is never stopped"
    );
    // The hub's answer that it runs but isn't the hub's keeps it so.
    r.warm.on_server(Server::Running, false);
    assert!(!r.warm.ours());
}

#[test]
fn idle_unloads_after_the_ttl_and_stops_only_a_server_the_hub_started() {
    let r = rig(false);
    r.warm.visibility("workbench", "visible");
    r.asks_until(&[Ask::Start]);
    r.fake.up.store(true, Ordering::SeqCst);
    r.warm.on_server(Server::Running, true);
    r.until("ready", |_| r.ready());
    let at = r.warm.deadline().expect("idle counts once ready");
    // One deadline, 600 s after the last use; nothing before it.
    r.advance(599);
    assert!(!r.warm.tick());
    assert_eq!(r.warm.deadline(), Some(at));
    r.advance(1);
    assert!(r.warm.tick());
    assert_eq!(
        r.warm.deadline(),
        None,
        "the timer is spent while idle ends"
    );
    let asks = r.asks_until(&[Ask::Stop]);
    assert_eq!(asks, [Ask::Stop]);
    assert_eq!(r.fake.runs().last().unwrap()[0], "unload");
    assert_eq!(r.warm.warmth(), Warmth::Cold);
    assert!(!r.warm.ours());
    // The hub's own word after it stopped it.
    r.warm.on_server(Server::Stopped, true);
    assert!(!r.warm.ours());
    assert_eq!(r.warm.deadline(), None, "no timer once nothing is ours");
}

#[test]
fn a_turn_holds_idle_off_and_another_jobs_model_keeps_the_server() {
    let r = rig(false);
    r.warm.visibility("workbench", "visible");
    r.asks_until(&[Ask::Start]);
    r.fake.up.store(true, Ordering::SeqCst);
    r.warm.on_server(Server::Running, true);
    r.until("ready", |_| r.ready());
    let p = r.warm.for_turn(WAIT).unwrap();
    assert_eq!(p.model, QWEN4);
    r.advance(10_000);
    assert_eq!(r.warm.deadline(), None, "no idle while a turn runs");
    assert!(!r.warm.tick());
    r.warm.turn_ended();
    r.advance(599);
    assert!(!r.warm.tick(), "idle counts from the turn's end");
    r.advance(1);
    // Another job loaded a model on the server meanwhile: ours is unloaded, the server stays.
    r.fake.other_loaded.store(true, Ordering::SeqCst);
    assert!(r.warm.tick());
    r.until("idle", |_| r.fake.runs().last().unwrap()[0] == "unload");
    r.until("idle done", |w| w.deadline().is_some());
    assert!(r.warm.take_asks().is_empty());
    assert!(r.warm.ours());
    // Looked at again one ttl_s later, not before: the job's model is gone, the server stops.
    assert!(!r.warm.tick());
    r.fake.other_loaded.store(false, Ordering::SeqCst);
    r.advance(600);
    assert!(r.warm.tick());
    assert_eq!(r.asks_until(&[Ask::Stop]), [Ask::Stop]);
}

#[test]
fn send_during_the_warm_up_waits_for_it() {
    let r = rig(false);
    r.warm.visibility("workbench", "visible");
    r.asks_until(&[Ask::Start]);
    let (tx, got) = mpsc::channel();
    let w = r.warm.clone();
    std::thread::spawn(move || {
        let _ = tx.send(w.for_turn(WAIT));
    });
    // Still warming: Send has no answer yet.
    assert!(got.recv_timeout(Duration::from_millis(200)).is_err());
    assert_eq!(r.warm.warmth(), Warmth::Starting);
    r.fake.up.store(true, Ordering::SeqCst);
    r.warm.on_server(Server::Running, true);
    let p = got.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(p.model, QWEN4);
    assert!(p.api_id.starts_with("hideout-workbench-"), "{}", p.api_id);
    assert_eq!(
        r.fake.runs().iter().filter(|a| a[0] == "load").count(),
        1,
        "one load for the warm-up and the Send together"
    );
}

#[test]
fn send_with_nothing_warm_starts_the_warm_up_and_waits() {
    let r = rig(true);
    let p = r.warm.for_turn(WAIT).unwrap();
    assert_eq!(p.model, QWEN4);
    assert!(r.warm.take_asks().is_empty());
}

#[test]
fn a_hub_that_refuses_or_fails_falls_back_to_s2s_refusal() {
    for word in [Server::Refused, Server::Failed] {
        let r = rig(false);
        r.warm.visibility("workbench", "visible");
        r.asks_until(&[Ask::Start]);
        r.warm.on_server(word, false);
        r.until("failed", |w| matches!(w.warmth(), Warmth::Failed(_)));
        assert_eq!(
            r.warm.warmth(),
            Warmth::Failed(NotPrepared::Refused(Failure::ServerDown {
                server: "LM Studio".into()
            })),
            "S2's words, with Retry"
        );
        assert_eq!(r.warm.words().unwrap().0, words::FAILED);
        assert!(r.fake.runs().is_empty());
        assert!(!r.warm.ours());
    }
}

#[test]
fn nothing_warms_while_the_gpu_is_set_aside_for_a_game() {
    // The hub's fact.
    let r = rig(true);
    r.warm.on_reserved(true);
    assert!(!r.warm.visibility("workbench", "visible"));
    assert_eq!(r.warm.warmth(), Warmth::Reserved);
    assert_eq!(r.warm.words().unwrap().0, words::RESERVED);
    assert_eq!(r.fake.lists(), 0, "not even a read");
    assert!(r.warm.take_asks().is_empty());
    assert_eq!(
        r.warm.for_turn(WAIT),
        Err(NotPrepared::Refused(Failure::GpuReserved {
            during_reply: false
        }))
    );
    // Free again with the page in sight: it warms.
    r.warm.on_reserved(false);
    r.until("ready", |_| r.ready());

    // Thicket's file, without the fact.
    let r = rig(true);
    r.fake.reserved_file.store(true, Ordering::SeqCst);
    assert!(!r.warm.visibility("workbench", "visible"));
    assert_eq!(r.warm.warmth(), Warmth::Reserved);
    assert_eq!(r.fake.lists(), 0);
    assert!(r.fake.runs().is_empty());
}

#[test]
fn a_reservation_during_the_start_stops_it_before_the_load() {
    let r = rig(false);
    r.warm.visibility("workbench", "visible");
    r.asks_until(&[Ask::Start]);
    r.warm.on_reserved(true);
    r.until("reserved", |w| w.warmth() == Warmth::Reserved);
    assert!(r.fake.runs().is_empty(), "nothing loaded");
}

#[test]
fn a_reservation_unloads_a_ready_model() {
    let r = rig(true);
    r.warm.visibility("workbench", "visible");
    r.until("ready", |_| r.ready());
    r.warm.on_reserved(true);
    assert_eq!(r.warm.warmth(), Warmth::Reserved);
    let end = Instant::now() + WAIT;
    while r.fake.runs().len() < 2 && Instant::now() < end {
        std::thread::yield_now();
    }
    assert_eq!(r.fake.runs()[1][0], "unload");
}

#[test]
fn only_the_local_route_warms() {
    assert!(prewarms(hideout_acp::ROUTE_LOCAL));
    assert!(!prewarms(hideout_acp::ROUTE_KEY));
}

#[test]
fn the_hubs_word_is_read_for_this_service_only() {
    let v = json!({"service": "lm-studio", "state": "running", "ours": true});
    assert_eq!(Server::read(&v, "lm-studio"), Some((Server::Running, true)));
    assert_eq!(Server::read(&v, "other"), None);
    let v = json!({"service": "lm-studio", "state": "starting"});
    assert_eq!(
        Server::read(&v, "lm-studio"),
        Some((Server::Starting, false))
    );
    assert_eq!(
        Server::read(
            &json!({"service": "lm-studio", "state": "odd"}),
            "lm-studio"
        ),
        None
    );
}

#[test]
fn the_route_names_the_manifests_service_with_the_same_commands() {
    let m = hideout_contract::module::Module::parse(
        include_str!("../module.toml"),
        &Default::default(),
    )
    .unwrap();
    let spec = LocalSpec::shipped();
    let s = m
        .local_services
        .iter()
        .find(|s| s.id == spec.service.id)
        .expect("the manifest declares the route's server");
    assert_eq!(s.name, spec.name);
    assert_eq!(s.start, spec.service.start);
    assert_eq!(s.stop, spec.service.stop);
    assert_eq!(s.health, spec.service.health);
    assert_eq!(u64::from(s.start_s), spec.service.start_s);
    assert!(m
        .permissions
        .iter()
        .any(|p| p.to_string() == format!("local.service:{}", spec.service.id)));
}

#[test]
fn the_feed_wakes_with_empty_lines_and_rings_once_at_its_deadline() {
    use std::io::BufRead;
    let (tx, rx) = mpsc::channel();
    let (mut feed, wake, alarm) = Feed::new(rx, tx.clone());
    tx.send(Fed::Line(b"{\"a\":1}\n".to_vec())).unwrap();
    let mut line = String::new();
    feed.read_line(&mut line).unwrap();
    assert_eq!(line, "{\"a\":1}\n");
    wake();
    line.clear();
    feed.read_line(&mut line).unwrap();
    assert_eq!(line, "\n");
    alarm.set(Some(Instant::now() + Duration::from_millis(20)));
    line.clear();
    feed.read_line(&mut line).unwrap();
    assert_eq!(line, "\n", "the deadline");
    assert_eq!(alarm.get(), None, "one-shot");
    tx.send(Fed::Closed).unwrap();
    line.clear();
    assert_eq!(feed.read_line(&mut line).unwrap(), 0, "the pipe's end");
}

#[test]
fn the_feed_reads_a_pipe_line_by_line() {
    use std::io::BufRead;
    let (mut feed, _wake, _alarm) = warm::feed(&b"one\ntwo\n"[..], 1024);
    let mut line = String::new();
    feed.read_line(&mut line).unwrap();
    assert_eq!(line, "one\n");
    line.clear();
    feed.read_line(&mut line).unwrap();
    assert_eq!(line, "two\n");
    line.clear();
    assert_eq!(feed.read_line(&mut line).unwrap(), 0);
}

/// A scratch folder next to the test binary, inside the target folder (never %TEMP%).
fn scratch(name: &str) -> std::path::PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-warm-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn texts(tree: &Value, out: &mut Vec<(String, String)>) {
    if let (Some(id), Some(t)) = (tree["id"].as_str(), tree["props"]["value"].as_str()) {
        out.push((id.to_string(), t.to_string()));
    }
    for c in tree["children"].as_array().into_iter().flatten() {
        texts(c, out);
    }
}

fn local_line(tree: &Value) -> Option<String> {
    let mut all = Vec::new();
    texts(tree, &mut all);
    all.into_iter()
        .find(|(id, _)| id == "wb-local")
        .map(|(_, t)| t)
}

#[test]
fn the_app_warms_on_sight_sends_the_hubs_call_and_draws_the_status_line() {
    use foxglove_plugin::hideout::{Handler, Session};
    use hideout_workbench::service::{Engine, Service};
    use hideout_workbench::store::Store;
    let dir = scratch("app");
    let r = rig(false);
    let alarm = warm::Alarm::default();
    let mut app = Service::new(Store::open(&dir).0, Engine::claude_local(QWEN4), "i1")
        .with_local(r.warm.clone(), alarm.clone());
    assert_eq!(
        local_line(&app.page_tree()),
        None,
        "nothing said before it is in sight"
    );
    app.notification(
        "ui.visibility",
        json!({"panel": "workbench", "state": "visible"}),
    );
    assert_eq!(r.warm.warmth(), Warmth::Starting);
    assert_eq!(
        local_line(&app.page_tree()).as_deref(),
        Some(words::STARTING)
    );
    assert_eq!(
        local_line(&app.draft_tree(None)).as_deref(),
        Some(words::STARTING)
    );
    // The loop sends the worker's ask on its own connection.
    let end = Instant::now() + WAIT;
    loop {
        let mut s = Session::new(std::io::empty(), Vec::new());
        app.flush(&mut s).unwrap();
        let sent = String::from_utf8_lossy(s.writer_mut()).to_string();
        if sent.contains(warm::START) {
            assert!(sent.contains("\"service\":\"lm-studio\""), "{sent}");
            break;
        }
        let left = end.saturating_duration_since(Instant::now());
        assert!(r.woken.recv_timeout(left).is_ok(), "no start was asked");
    }
    // The hub's answer and its event reach the warm-up.
    app.response(
        warm::START,
        Ok(json!({"service": "lm-studio", "state": "starting", "ours": true})),
    );
    assert!(r.warm.ours());
    r.fake.up.store(true, Ordering::SeqCst);
    app.notification(
        warm::STATE,
        json!({"service": "lm-studio", "state": "running", "ours": true}),
    );
    r.until("ready", |_| r.ready());
    assert_eq!(local_line(&app.page_tree()), Some(words::ready(QWEN4)));
    // The new conversation's page names the model a line above: ready says only that.
    assert_eq!(
        local_line(&app.draft_tree(None)).as_deref(),
        Some(words::READY)
    );
    // A screen reader hears it change: a live value, its words its name.
    let page = app.page_tree();
    let line = find(&page, warm::LINE).unwrap();
    assert_eq!(line["type"], "value");
    assert_eq!(line["props"]["live"], true);
    assert!(find(&page, warm::RETRY).is_none(), "no Retry while ready");
    // The idle deadline is the loop's alarm.
    let mut s = Session::new(std::io::empty(), Vec::new());
    app.flush(&mut s).unwrap();
    assert_eq!(alarm.get(), r.warm.deadline());
    assert!(alarm.get().is_some());
    // The reservation as the hub tells it.
    app.notification(
        "facts.changed",
        json!({"key": "gpu.reserved", "value": true}),
    );
    assert_eq!(r.warm.warmth(), Warmth::Reserved);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_api_key_route_has_no_warm_up() {
    use hideout_workbench::service::{Engine, Service};
    use hideout_workbench::store::Store;
    let dir = scratch("key");
    let r = rig(false);
    let mut engine = Engine::claude_local(QWEN4);
    engine.route = hideout_acp::ROUTE_KEY.into();
    let mut app = Service::new(Store::open(&dir).0, engine, "i1")
        .with_local(r.warm.clone(), warm::Alarm::default());
    assert!(app.warm().is_none());
    use foxglove_plugin::hideout::Handler;
    app.notification(
        "ui.visibility",
        json!({"panel": "workbench", "state": "visible"}),
    );
    assert_eq!(r.warm.warmth(), Warmth::Cold);
    assert_eq!(r.fake.lists(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The status line's states as the hub draws them, kept as
/// `hideout-panels/tests/vectors/workbench-warm.json` for hideout-shell's
/// `workbench_warm_tests.rs` (the review pictures). `HIDEOUT_BLESS=1` writes it again.
#[test]
fn the_warm_states_pass_the_contract_and_are_kept() {
    use hideout_workbench::service::{Engine, Service, PANEL};
    use hideout_workbench::store::Store;
    const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-warm.json";
    const DEN: &str = r"C:\dev\fox-den";
    const DRAFT: &str = "d0000000000000000000000000000001";
    let dir = scratch("vectors");
    let app = |r: &Rig, n: &str| {
        Service::new(
            Store::open(&dir.join(n)).0,
            Engine::claude_local(QWEN4),
            "i1",
        )
        .with_local(r.warm.clone(), warm::Alarm::default())
    };
    // Starting: the hub was asked and hasn't answered.
    let starting = rig(false);
    starting.warm.visibility("workbench", "visible");
    starting.asks_until(&[Ask::Start]);
    let ready = rig(true);
    ready.warm.visibility("workbench", "visible");
    ready.until("ready", |_| ready.ready());
    let reserved = rig(true);
    reserved.warm.on_reserved(true);
    reserved.warm.visibility("workbench", "visible");
    let gaming = rig(true);
    gaming.warm.on_gaming(true);
    gaming.warm.visibility("workbench", "visible");
    let failed = rig(false);
    failed.warm.visibility("workbench", "visible");
    failed.asks_until(&[Ask::Start]);
    failed.warm.on_server(Server::Failed, false);
    failed.until("failed", |w| matches!(w.warmth(), Warmth::Failed(_)));
    let denied = rig(false);
    denied.warm.visibility("workbench", "visible");
    denied.asks_until(&[Ask::Start]);
    denied.warm.on_server(Server::Denied, false);
    denied.until("denied", |w| matches!(w.warmth(), Warmth::Failed(_)));
    let (s, y, v, f, d, g) = (
        app(&starting, "s"),
        app(&ready, "y"),
        app(&reserved, "v"),
        app(&failed, "f"),
        app(&denied, "d"),
        app(&gaming, "g"),
    );
    let own = json!({"page_starting": s.page_tree(), "page_ready": y.page_tree(),
        "page_reserved": v.page_tree(), "page_failed": f.page_tree(),
        "page_denied": d.page_tree(), "page_gaming": g.page_tree()});
    let draft = |a: &Service| {
        json!({"child": DRAFT, "title": "New conversation",
        "tree": a.draft_tree(Some(DEN))})
    };
    let pages = json!({"new_starting": draft(&s), "new_ready": draft(&y),
        "new_reserved": draft(&v), "new_failed": draft(&f), "new_denied": draft(&d),
        "new_gaming": draft(&g)});
    let lists = json!({"list_empty": serde_json::to_value(s.children()).unwrap()});
    let panel = |tree: &Value| -> hideout_contract::panel::Panel {
        serde_json::from_value(json!({"id": PANEL, "slot": "page", "title": "Workbench",
            "icon": "chat", "tree": tree}))
        .unwrap()
    };
    for tree in own.as_object().unwrap().values() {
        hideout_contract::panel::validate(&panel(tree), &hideout_contract::panel::LIMITS).unwrap();
    }
    for p in pages.as_object().unwrap().values() {
        hideout_contract::panel::validate(&panel(&p["tree"]), &hideout_contract::panel::LIMITS)
            .unwrap();
    }
    assert_eq!(
        local_line(&own["page_starting"]).as_deref(),
        Some(words::STARTING)
    );
    assert_eq!(local_line(&own["page_ready"]), Some(words::ready(QWEN4)));
    assert_eq!(
        local_line(&own["page_reserved"]).as_deref(),
        Some(words::RESERVED)
    );
    assert_eq!(
        local_line(&own["page_gaming"]).as_deref(),
        Some(words::GAMING)
    );
    assert_eq!(
        local_line(&own["page_failed"]).as_deref(),
        Some(words::FAILED)
    );
    let v =
        json!({"reply": {"panel": "none", "text": ""}, "own": own, "lists": lists, "pages": pages});
    let text = serde_json::to_string_pretty(&v).unwrap() + "\n";
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(VECTORS);
    if std::env::var_os("HIDEOUT_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let kept = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        kept.replace("\r\n", "\n") == text,
        "{} is not what the states are now; run with HIDEOUT_BLESS=1 and review the diff",
        path.display()
    );
}

fn find<'a>(tree: &'a Value, id: &str) -> Option<&'a Value> {
    if tree["id"] == id {
        return Some(tree);
    }
    tree["children"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|c| find(c, id))
}

/// #1765 review: a start that failed says Retry and has it; one the hub refused for want of
/// permission says where to allow it; Retry starts again.
#[test]
fn a_failed_start_says_retry_and_a_refused_permission_says_where_to_allow_it() {
    use foxglove_plugin::hideout::{Handler, RpcError, UiEvent};
    use hideout_workbench::service::{Engine, Service};
    use hideout_workbench::store::Store;
    let dir = scratch("retry");
    let r = rig(false);
    let mut app = Service::new(Store::open(&dir).0, Engine::claude_local(QWEN4), "i1")
        .with_local(r.warm.clone(), warm::Alarm::default());
    app.notification(
        "ui.visibility",
        json!({"panel": "workbench", "state": "visible"}),
    );
    r.asks_until(&[Ask::Start]);
    // The hub refuses: no permission.
    let refusal = RpcError {
        data: Some(json!({"id": "local.denied", "reason": "…"})),
        ..RpcError::new(5, "refused")
    };
    app.response(warm::START, Err(refusal));
    r.until("failed", |w| matches!(w.warmth(), Warmth::Failed(_)));
    let page = app.page_tree();
    assert_eq!(
        local_line(&page),
        Some(words::denied("LM Studio", "Workbench"))
    );
    assert_eq!(
        find(&page, warm::RETRY).unwrap()["props"]["label"],
        words::RETRY
    );
    assert_eq!(
        find(&page, warm::RETRY).unwrap()["props"]["focus_after"],
        warm::LINE
    );
    // Retry starts again: the hub is asked again, and the line says starting.
    let press = |panel: &str| -> UiEvent {
        serde_json::from_value(
            json!({"panel": panel, "node": warm::RETRY, "kind": "press", "value": null}),
        )
        .unwrap()
    };
    app.ui_event(press("workbench")).unwrap();
    assert_eq!(r.warm.warmth(), Warmth::Starting);
    assert_eq!(
        local_line(&app.page_tree()).as_deref(),
        Some(words::STARTING)
    );
    r.asks_until(&[Ask::Start]);
    // An older hub (or a lab hub) doesn't serve it: the plain failed line, with Retry.
    app.response(
        warm::START,
        Err(RpcError::new(-32601, "local.service.start: not served")),
    );
    r.until("failed", |w| matches!(w.warmth(), Warmth::Failed(_)));
    assert_eq!(local_line(&app.page_tree()).as_deref(), Some(words::FAILED));
    assert!(find(&app.draft_tree(None), warm::RETRY).is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_warm_up_walks_the_ladder_and_send_gets_the_same_prepared_with_its_line() {
    // 25,000 MiB free: the 65,536 step. The warm-up loads once; Send is handed what it got.
    let r = rig(true);
    r.fake.free.store(25_000, Ordering::SeqCst);
    assert!(r.warm.visibility("workbench", "visible"));
    r.until("ready", |_| r.ready());
    let runs = r.fake.runs();
    assert_eq!(runs.len(), 1, "{runs:?}");
    let at = runs[0]
        .iter()
        .position(|a| a == "--context-length")
        .unwrap();
    assert_eq!(runs[0][at + 1], "65536");
    let p = r.warm.for_turn(WAIT).unwrap();
    assert_eq!(p.context, 65_536);
    let short = p.short.expect("the line");
    assert_eq!((short.asked, short.got), (262_144, 65_536));
    assert_eq!(r.fake.runs().len(), 1, "Send loads nothing more");
    // A second Send is handed the very same Prepared.
    assert_eq!(r.warm.for_turn(WAIT).unwrap(), p);
}
