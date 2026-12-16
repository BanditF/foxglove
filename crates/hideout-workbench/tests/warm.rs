//! The local route's warm-up, its server start through the hub, and its idle end (plan A3 S2b,
//! #1762), against a recorded machine and a hand-set clock: no server, no tool, no GPU, no lock
//! file, no hub and no window. The hub's side (the allowlist, the record) is
//! crates/hideout-services/tests/local.rs.
//!
//! What must hold:
//! - A page in sight with the local route asks the hub to start a server that doesn't answer,
//!   then loads the model under the lock; the status line says "Waking Claude on this PC…", then
//!   ready. A server that answers already is never asked for.
//! - Nothing warms while the GPU is set aside (the fact or the file); an API-key route never does.
//! - Send during the warm-up waits for it and gets what it got ready.
//! - The hub refusing or failing the start falls back to S2's refusal (Retry).
//! - Idle: after idle_s (120 s) with no turn, the model loaded here is unloaded, and the server is
//!   stopped through the hub only when the hub said it started it and no model is loaded.
//! - (SD1) The idle time is the route's `idle_s`, counted from the last input; a turn (a reply, a
//!   tool, an open card), a start or Retry in progress, a conversation waiting for room and a
//!   reload each hold it; a spindown is cancelled by a Send, a Retry, a page or a hold until its
//!   unload runs, finished once it has, and the Send after it loads again straight away; only
//!   what this app loaded is unloaded; gaming at any step loads nothing.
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
use hideout_workbench::route_local::{
    Held, LocalRoute, LocalSpec, Machine, NotPrepared, Ran, Reload, LOCAL_TOML,
};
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
    /// Gaming mode, as the app tells the machine.
    gaming: AtomicBool,
    /// Run while an unload runs (the route's lock is held, the spindown has begun).
    in_unload: Mutex<Option<Box<dyn FnMut() + Send>>>,
    /// Run when a lock for `purpose` (a substring) is asked for.
    on_lock: Mutex<Option<LockHook>>,
    /// Told when a lock for the server's stop is let go (the decision is made by then).
    stop_lock_released: Mutex<Option<mpsc::Sender<()>>>,
    /// Run while a load runs.
    in_load: Mutex<Option<Box<dyn FnMut() + Send>>>,
}

/// The purpose a lock is asked for (a substring), and what runs then.
type LockHook = (String, Box<dyn FnMut() + Send>);

/// A GPU lock that says when it is let go.
struct Signal(mpsc::Sender<()>);

impl Drop for Signal {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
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
                if let Some(f) = self.in_load.lock().unwrap().as_mut() {
                    f();
                }
            }
            "unload" => {
                if let Some(f) = self.in_unload.lock().unwrap().as_mut() {
                    f();
                }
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

    fn gaming(&self) -> bool {
        self.gaming.load(Ordering::SeqCst)
    }

    fn set_gaming(&self, on: bool) {
        self.gaming.store(on, Ordering::SeqCst);
    }

    fn lock(&self, purpose: &str, _wait: Duration, _waiting: &mut dyn FnMut()) -> Option<Held> {
        if let Some((want, f)) = self.on_lock.lock().unwrap().as_mut() {
            if purpose.contains(want.as_str()) {
                f();
            }
        }
        if purpose.contains("stop its server") {
            if let Some(tx) = self.stop_lock_released.lock().unwrap().clone() {
                return Some(Held::new(Signal(tx)));
            }
        }
        Some(Held::new(()))
    }
}

struct Rig {
    warm: Warm,
    route: Arc<Mutex<LocalRoute>>,
    fake: Arc<Fake>,
    woken: Receiver<()>,
    now: Arc<Mutex<Instant>>,
}

fn rig(up: bool) -> Rig {
    rig_with(up, LocalSpec::shipped())
}

fn rig_with(up: bool, spec: LocalSpec) -> Rig {
    let fake = Arc::new(Fake::default());
    fake.up.store(up, Ordering::SeqCst);
    let (tx, woken) = mpsc::channel();
    let tx = Mutex::new(tx);
    let now = Arc::new(Mutex::new(Instant::now()));
    let clock = now.clone();
    let route = Arc::new(Mutex::new(LocalRoute::new(spec)));
    let warm = Warm::shared(
        route.clone(),
        fake.clone(),
        Arc::new(move || {
            let _ = tx.lock().unwrap().send(());
        }),
        Arc::new(move || *clock.lock().unwrap()),
    );
    Rig {
        warm,
        route,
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
    assert!(r.warm.begin());
    assert_eq!(
        r.warm.words(),
        Some((words::WAKING.to_string(), "active")),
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
    assert!(
        runs[0].contains(&"600".to_string()),
        "ttl_s 600 beats idle 120 + a minute: {runs:?}"
    );
    assert_eq!(r.warm.words().unwrap().0, words::ready(QWEN4), "then ready");
    // In sight again: it is ready, nothing more starts.
    assert!(!r.warm.visibility("workbench.c1", "visible"));
}

#[test]
fn a_server_that_answers_already_is_never_asked_for_and_never_stopped() {
    let r = rig(true);
    assert!(r.warm.begin());
    r.until("ready", |_| r.ready());
    assert!(
        r.warm.take_asks().is_empty(),
        "no start for a running server"
    );
    assert!(!r.warm.ours());
    // Idle: the model loaded here is unloaded; the server is not ours, so no stop.
    r.advance(120);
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
    r.warm.begin();
    r.asks_until(&[Ask::Start]);
    r.fake.up.store(true, Ordering::SeqCst);
    r.warm.on_server(Server::Running, true);
    r.until("ready", |_| r.ready());
    let at = r.warm.deadline().expect("idle counts once ready");
    // One deadline, 120 s after the last use; nothing before it.
    r.advance(119);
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
    r.warm.begin();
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
    r.advance(119);
    assert!(!r.warm.tick(), "idle counts from the turn's end");
    r.advance(1);
    // Another job loaded a model on the server meanwhile: ours is unloaded, the server stays.
    r.fake.other_loaded.store(true, Ordering::SeqCst);
    assert!(r.warm.tick());
    r.until("idle", |_| r.fake.runs().last().unwrap()[0] == "unload");
    r.until("idle done", |w| w.deadline().is_some());
    assert!(r.warm.take_asks().is_empty());
    assert!(r.warm.ours());
    // Looked at again one idle time later, not before: the job's model is gone, the server stops.
    assert!(!r.warm.tick());
    r.fake.other_loaded.store(false, Ordering::SeqCst);
    r.advance(120);
    assert!(r.warm.tick());
    assert_eq!(r.asks_until(&[Ask::Stop]), [Ask::Stop]);
}

#[test]
fn send_during_the_warm_up_waits_for_it() {
    let r = rig(false);
    r.warm.begin();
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
        r.warm.begin();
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
    assert!(!r.warm.begin());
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
    assert_eq!(
        r.warm.warmth(),
        Warmth::Cold,
        "(#1946) nothing wakes by itself"
    );
    assert!(r.warm.begin());
    r.until("ready", |_| r.ready());

    // Thicket's file, without the fact.
    let r = rig(true);
    r.fake.reserved_file.store(true, Ordering::SeqCst);
    assert!(!r.warm.begin());
    assert_eq!(r.warm.warmth(), Warmth::Reserved);
    assert_eq!(r.fake.lists(), 0);
    assert!(r.fake.runs().is_empty());
}

#[test]
fn a_reservation_during_the_start_stops_it_before_the_load() {
    let r = rig(false);
    r.warm.begin();
    r.asks_until(&[Ask::Start]);
    r.warm.on_reserved(true);
    r.until("reserved", |w| w.warmth() == Warmth::Reserved);
    assert!(r.fake.runs().is_empty(), "nothing loaded");
}

#[test]
fn a_reservation_unloads_a_ready_model() {
    let r = rig(true);
    r.warm.begin();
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
    assert_eq!(
        s.stop,
        hideout_contract::local_service::Stop::Commands(spec.service.stop.clone())
    );
    assert_eq!(s.health, spec.service.health);
    assert_eq!(u64::from(s.start_s), spec.service.start_s);
    assert_eq!(s.stop_with_app, spec.service.stop_with_app);
    assert!(
        s.stop_with_app,
        "the Workbench's server stops with Hideout when the hub started it"
    );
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
        "nothing said before the user types"
    );
    app.notification(
        "ui.activity",
        json!({"panel": "workbench", "node": "wb-composer", "kind": "typing"}),
    );
    assert_eq!(r.warm.warmth(), Warmth::Starting);
    assert_eq!(local_line(&app.page_tree()).as_deref(), Some(words::WAKING));
    assert_eq!(
        local_line(&app.draft_tree(None)).as_deref(),
        Some(words::WAKING)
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
    // The Workbench page's Engines value announces the awake state (SD3): this line stays quiet
    // for it, and a new conversation's page, with no Engines value, announces it.
    assert_eq!(line["props"]["live"], false);
    let draft = app.draft_tree(None);
    assert_eq!(find(&draft, warm::LINE).unwrap()["props"]["live"], true);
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
        "ui.activity",
        json!({"panel": "workbench", "node": "wb-composer", "kind": "typing"}),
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
    starting.warm.begin();
    starting.asks_until(&[Ask::Start]);
    let ready = rig(true);
    ready.warm.begin();
    ready.until("ready", |_| ready.ready());
    let reserved = rig(true);
    reserved.warm.on_reserved(true);
    reserved.warm.begin();
    let gaming = rig(true);
    gaming.warm.on_gaming(true);
    gaming.warm.begin();
    let failed = rig(false);
    failed.warm.begin();
    failed.asks_until(&[Ask::Start]);
    failed.warm.on_server(Server::Failed, false);
    failed.until("failed", |w| matches!(w.warmth(), Warmth::Failed(_)));
    let denied = rig(false);
    denied.warm.begin();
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
        Some(words::WAKING)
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
        "ui.activity",
        json!({"panel": "workbench", "node": "wb-composer", "kind": "typing"}),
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
    assert_eq!(local_line(&page), Some(words::denied("Workbench")));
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
    assert_eq!(local_line(&app.page_tree()).as_deref(), Some(words::WAKING));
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
    assert!(r.warm.begin());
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

// ---------------------------------------------------------------------------------------------
// SD1: the spindown. Hand clock, recorded machine; the route's lock is held by the test to stand
// a spindown still before its unload (the moment a Send can still cancel it).

use std::sync::MutexGuard;

fn idle_spec(idle: u64) -> LocalSpec {
    LocalSpec::parse(&LOCAL_TOML.replace("idle_s = 120", &format!("idle_s = {idle}"))).unwrap()
}

/// A rig on a running server whose model is loaded and ready, the idle time `idle`.
fn ready_rig(idle: u64) -> Rig {
    let r = rig_with(true, idle_spec(idle));
    r.warm.begin();
    r.until("ready", |_| r.ready());
    r
}

/// A rig whose server the hub started (so phase 2 may stop it), ready.
fn hub_rig(idle: u64) -> Rig {
    let r = rig_with(false, idle_spec(idle));
    r.warm.begin();
    r.asks_until(&[Ask::Start]);
    r.fake.up.store(true, Ordering::SeqCst);
    r.warm.on_server(Server::Running, true);
    r.until("ready", |_| r.ready());
    assert!(r.warm.ours());
    r
}

fn unloads(r: &Rig) -> usize {
    r.fake.runs().iter().filter(|a| a[0] == "unload").count()
}

fn loads(r: &Rig) -> usize {
    r.fake.runs().iter().filter(|a| a[0] == "load").count()
}

fn drain(r: &Rig) {
    while r.woken.try_recv().is_ok() {}
}

/// The timer fires with the route's lock held by the test: the spindown has begun and waits.
fn spin_pending(r: &Rig, idle: u64) -> MutexGuard<'_, LocalRoute> {
    let guard = r.route.lock().unwrap();
    r.advance(idle);
    assert!(r.warm.tick(), "the timer fired");
    guard
}

/// Lets the stalled spindown go and waits until it has decided.
fn let_spin_go(r: &Rig, guard: MutexGuard<'_, LocalRoute>) {
    drain(r);
    drop(guard);
    assert!(r.woken.recv_timeout(WAIT).is_ok(), "the spindown ended");
}

#[test]
fn the_timer_is_the_datas_idle_time_and_every_input_counts_it_again() {
    for idle in [10u64, 30, 600, 3600] {
        let r = ready_rig(idle);
        let at = r.warm.deadline().expect("counting once ready");
        r.advance(idle - 1);
        assert!(!r.warm.tick(), "idle {idle}: not before it");
        // A page coming into sight, a Send or Retry on a ready model, a turn: each is input.
        assert!(!r.warm.visibility("workbench.c1", "visible"));
        let after_page = r.warm.deadline().unwrap();
        assert_eq!(after_page, at + Duration::from_secs(idle - 1));
        r.advance(idle - 1);
        assert!(!r.warm.begin(), "ready: nothing starts");
        assert_eq!(
            r.warm.deadline().unwrap(),
            after_page + Duration::from_secs(idle - 1)
        );
        r.advance(idle - 1);
        r.warm.input();
        r.advance(idle - 1);
        assert!(!r.warm.tick(), "idle {idle}: every input counted it again");
        r.advance(1);
        assert!(r.warm.tick(), "idle {idle}: and then it fires");
        r.until("unloaded", |_| unloads(&r) == 1);
    }
    // A page that stays in sight is not input: `visible` is an edge.
    let r = ready_rig(30);
    r.warm.visibility("workbench", "visible");
    let at = r.warm.deadline().unwrap();
    r.advance(20);
    assert!(!r.warm.visibility("workbench", "visible"));
    assert_eq!(r.warm.deadline(), Some(at));
}

#[test]
fn nothing_unloads_while_a_hold_lasts_and_idle_counts_from_its_end() {
    type Hold = (&'static str, fn(&Rig), fn(&Rig));
    let holds: [Hold; 4] = [
        // A reply, a tool, an open permission card: all inside one counted turn.
        (
            "a turn runs",
            |r| {
                r.warm.for_turn(WAIT).unwrap();
            },
            |r| r.warm.turn_ended(),
        ),
        // A turn on a running engine (a Send on it that was checked and sent).
        (
            "a turn on a running engine",
            |r| r.warm.turn_began(),
            |r| r.warm.turn_ended(),
        ),
        // A start or Retry in progress (the service counts it until its engine is up).
        (
            "a start or Retry is in progress",
            |r| r.warm.set_holds(1, 0),
            |r| r.warm.set_holds(0, 0),
        ),
        // A conversation waiting for room.
        (
            "a conversation waits for room",
            |r| r.warm.set_holds(0, 2),
            |r| r.warm.set_holds(0, 0),
        ),
    ];
    for (what, begin, end) in holds {
        let r = ready_rig(30);
        begin(&r);
        assert_eq!(r.warm.deadline(), None, "{what}: the timer is off");
        r.advance(100_000);
        assert!(!r.warm.tick(), "{what}");
        assert_eq!(
            (unloads(&r), r.warm.warmth()),
            (
                0,
                Warmth::Ready {
                    model: QWEN4.into()
                }
            ),
            "{what}"
        );
        end(&r);
        assert!(r.warm.deadline().is_some(), "{what}: counting again");
        r.advance(29);
        assert!(
            !r.warm.tick(),
            "{what}: idle counts from the hold's end, not before"
        );
        assert_eq!(unloads(&r), 0, "{what}");
        r.advance(1);
        assert!(r.warm.tick(), "{what}");
        r.until("unloaded", |_| unloads(&r) == 1);
    }
    // A start waiting for the server (the warm-up) holds it too: the timer isn't counting.
    let r = rig(false);
    r.warm.begin();
    r.asks_until(&[Ask::Start]);
    r.advance(100_000);
    // (SD3) The only deadline is the long-wake words' one, never an idle time; it rings once.
    assert!(r.warm.deadline().is_some());
    assert!(!r.warm.tick());
    assert!(r.warm.long_wake());
    assert_eq!(r.warm.deadline(), None);
    // Two holds at once: only the last to end re-arms.
    let r = ready_rig(30);
    r.warm.set_holds(1, 1);
    r.advance(1000);
    r.warm.set_holds(0, 1);
    assert_eq!(r.warm.deadline(), None);
    r.warm.set_holds(0, 0);
    assert!(r.warm.deadline().is_some());
}

#[test]
fn a_spindown_is_cancelled_by_any_input_until_its_unload_runs() {
    type Case = (&'static str, fn(&Rig), bool);
    // (input, what it does, whether it holds the timer off afterwards)
    let inputs: [Case; 6] = [
        (
            "Send",
            |r| {
                r.warm.for_turn(WAIT).unwrap();
            },
            true,
        ),
        (
            "Retry on a ready model",
            |r| {
                r.warm.begin();
            },
            false,
        ),
        (
            "a page coming into sight",
            |r| {
                r.warm.visibility("workbench.c1", "visible");
            },
            false,
        ),
        ("a turn on a running engine", |r| r.warm.turn_began(), true),
        ("a Send on a running engine", |r| r.warm.input(), false),
        ("a start beginning", |r| r.warm.set_holds(1, 0), true),
    ];
    for (what, input, holds) in inputs {
        let r = ready_rig(30);
        let guard = spin_pending(&r, 30);
        r.advance(5);
        input(&r);
        let_spin_go(&r, guard);
        assert_eq!(unloads(&r), 0, "{what}: nothing was unloaded");
        assert_eq!(
            r.warm.warmth(),
            Warmth::Ready {
                model: QWEN4.into()
            },
            "{what}"
        );
        assert!(
            r.fake.loaded.lock().unwrap().len() == 1,
            "{what}: the model stays loaded"
        );
        if holds {
            assert_eq!(r.warm.deadline(), None, "{what}");
        } else {
            let at = r.warm.deadline().expect(what);
            assert_eq!(
                at,
                *r.now.lock().unwrap() + Duration::from_secs(30),
                "{what}: re-armed"
            );
            // And the timer then fires again as ever.
            r.advance(30);
            assert!(r.warm.tick(), "{what}");
            r.until("unloaded", |_| unloads(&r) == 1);
        }
    }
}

#[test]
fn a_spindown_that_has_begun_is_finished_and_the_send_loads_again_straight_after() {
    let r = hub_rig(30);
    let first = r
        .fake
        .loaded
        .lock()
        .unwrap()
        .iter()
        .next()
        .cloned()
        .unwrap();
    let (unloading, in_unload) = mpsc::channel();
    let (go, wait_go) = mpsc::channel::<()>();
    *r.fake.in_unload.lock().unwrap() = Some(Box::new(move || {
        let _ = unloading.send(());
        let _ = wait_go.recv_timeout(WAIT);
    }));
    r.advance(30);
    assert!(r.warm.tick());
    in_unload.recv_timeout(WAIT).expect("the unload is running");
    assert_eq!(r.warm.warmth(), Warmth::Cold, "decided: no longer ready");
    // A Send now waits for the unload to end and then loads: never a half-unloaded model.
    let (tx, got) = mpsc::channel();
    let w = r.warm.clone();
    std::thread::spawn(move || {
        let _ = tx.send(w.for_turn(WAIT));
    });
    assert!(
        got.recv_timeout(Duration::from_millis(300)).is_err(),
        "it waits"
    );
    assert_eq!(loads(&r), 1, "nothing loads under the unload");
    go.send(()).unwrap();
    let p = got.recv_timeout(WAIT).unwrap().unwrap();
    let verbs: Vec<_> = r.fake.runs().iter().map(|a| a[0].clone()).collect();
    assert_eq!(verbs, ["load", "unload", "load"], "{verbs:?}");
    assert_ne!(p.api_id, first, "a new load of ours, under its own name");
    assert_eq!(
        r.fake.loaded.lock().unwrap().len(),
        1,
        "one model loaded, no more"
    );
    // The server is the hub's, but a Send began: it is never stopped under it.
    r.warm.turn_ended();
    r.until("the spindown is over", |w| w.deadline().is_some());
    assert!(r.warm.take_asks().is_empty());
    assert!(r.warm.ours());
}

#[test]
fn a_send_before_the_servers_stop_goes_out_cancels_it() {
    // (a) The Send comes while the server's stop is being decided, under the GPU lock.
    let r = hub_rig(30);
    let w = r.warm.clone();
    *r.fake.on_lock.lock().unwrap() = Some((
        "stop its server".into(),
        Box::new(move || {
            w.begin();
        }),
    ));
    r.advance(30);
    assert!(r.warm.tick());
    r.until("warmed again", |_| r.ready() && loads(&r) == 2);
    // The spindown has decided once the timer counts again (it stays off until it has).
    r.until("the spindown ended", |w| w.deadline().is_some());
    assert!(
        r.warm.take_asks().is_empty(),
        "no stop for a server a Send is using"
    );
    assert!(r.warm.ours());
    // (b) The Send comes after the stop was decided and before the loop sends it.
    let r = hub_rig(30);
    let (tx, decided) = mpsc::channel();
    *r.fake.stop_lock_released.lock().unwrap() = Some(tx);
    r.advance(30);
    assert!(r.warm.tick());
    decided
        .recv_timeout(WAIT)
        .expect("decided under the GPU lock");
    assert!(r.warm.begin(), "a Send begins a warm-up");
    assert!(r.warm.take_asks().is_empty(), "the stop is not sent");
    assert!(
        r.warm.ours(),
        "the server is still the hub's and still wanted"
    );
    r.until("ready", |_| r.ready());
    // (c) With no Send the stop goes out exactly once, after the unload.
    let r = hub_rig(30);
    let (tx, decided) = mpsc::channel();
    *r.fake.stop_lock_released.lock().unwrap() = Some(tx);
    r.advance(30);
    assert!(r.warm.tick());
    decided.recv_timeout(WAIT).unwrap();
    assert_eq!(r.warm.take_asks(), [Ask::Stop]);
    assert_eq!(unloads(&r), 1);
    assert!(!r.warm.ours());
}

#[test]
fn another_apps_model_is_never_unloaded_and_a_server_that_isnt_the_hubs_never_stopped() {
    // Another job loaded the model: the warm-up uses it as it is, idle has nothing of ours.
    let r = rig(true);
    r.fake.other_loaded.store(true, Ordering::SeqCst);
    r.warm.begin();
    r.until("ready", |_| r.ready());
    assert_eq!(loads(&r), 0, "used as it is");
    drain(&r);
    r.advance(120);
    assert!(r.warm.tick());
    assert!(r.woken.recv_timeout(WAIT).is_ok(), "the spindown ended");
    assert_eq!(unloads(&r), 0, "{:?}", r.fake.runs());
    assert!(r.fake.other_loaded.load(Ordering::SeqCst));
    assert!(r.warm.take_asks().is_empty());
    // Ours beside another app's instance: only ours is unloaded, by its own name.
    let r = ready_rig(30);
    let ours = r
        .fake
        .loaded
        .lock()
        .unwrap()
        .iter()
        .next()
        .cloned()
        .unwrap();
    r.fake.other_loaded.store(true, Ordering::SeqCst);
    r.advance(30);
    assert!(r.warm.tick());
    r.until("unloaded", |_| unloads(&r) == 1);
    let un: Vec<_> = r
        .fake
        .runs()
        .into_iter()
        .filter(|a| a[0] == "unload")
        .collect();
    assert_eq!(un, [vec!["unload".to_string(), ours]]);
    assert!(
        r.fake.other_loaded.load(Ordering::SeqCst),
        "the other app's load stays"
    );
    // The hub's server with another job's model on it: ours goes, the server stays.
    let r = hub_rig(30);
    r.fake.other_loaded.store(true, Ordering::SeqCst);
    r.advance(30);
    assert!(r.warm.tick());
    r.until("unloaded", |_| unloads(&r) == 1);
    r.until("over", |w| w.deadline().is_some());
    assert!(r.warm.take_asks().is_empty());
}

#[test]
fn gaming_turning_on_at_any_step_of_a_spindown_loads_nothing() {
    // (a) While the spindown waits to unload.
    let r = ready_rig(30);
    let guard = spin_pending(&r, 30);
    r.warm.on_gaming(true);
    let_spin_go(&r, guard);
    r.until("unloaded", |_| {
        unloads(&r) >= 1 && r.fake.loaded.lock().unwrap().is_empty()
    });
    assert_eq!(unloads(&r), 1, "one unload, however many asked");
    assert!(matches!(
        r.warm.for_turn(WAIT),
        Err(NotPrepared::Refused(Failure::Gaming))
    ));
    assert_eq!(loads(&r), 1);
    // (b) While its unload runs: the unload finishes, the Send after it is refused.
    let r = ready_rig(30);
    let w = r.warm.clone();
    *r.fake.in_unload.lock().unwrap() = Some(Box::new(move || w.on_gaming(true)));
    r.advance(30);
    assert!(r.warm.tick());
    r.until("unloaded", |_| {
        unloads(&r) >= 1 && r.fake.loaded.lock().unwrap().is_empty()
    });
    assert!(matches!(
        r.warm.for_turn(WAIT),
        Err(NotPrepared::Refused(Failure::Gaming))
    ));
    assert_eq!(loads(&r), 1);
    // (c) While the server's stop is decided: the stop still goes (it frees nothing to load).
    let r = hub_rig(30);
    let w = r.warm.clone();
    *r.fake.on_lock.lock().unwrap() = Some((
        "stop its server".into(),
        Box::new(move || w.on_gaming(true)),
    ));
    let (tx, decided) = mpsc::channel();
    *r.fake.stop_lock_released.lock().unwrap() = Some(tx);
    r.advance(30);
    assert!(r.warm.tick());
    decided.recv_timeout(WAIT).unwrap();
    assert_eq!(r.warm.take_asks(), [Ask::Stop]);
    assert!(matches!(
        r.warm.for_turn(WAIT),
        Err(NotPrepared::Refused(Failure::Gaming))
    ));
    assert_eq!(loads(&r), 1);
    // (d) The Send after a finished spindown, with the machine's flag alone (the app not told):
    // refused at the route's own read.
    let r = ready_rig(30);
    r.advance(30);
    assert!(r.warm.tick());
    r.until("unloaded", |_| unloads(&r) == 1);
    r.fake.set_gaming(true);
    assert!(matches!(
        r.warm.for_turn(WAIT),
        Err(NotPrepared::Refused(Failure::Gaming))
    ));
    assert_eq!(loads(&r), 1);
    // (e) A Send after the spindown whose load is running when gaming begins: the load that
    // ends after it is refused and unloaded.
    let r = ready_rig(30);
    r.advance(30);
    assert!(r.warm.tick());
    r.until("unloaded", |_| unloads(&r) == 1);
    let w = r.warm.clone();
    *r.fake.in_load.lock().unwrap() = Some(Box::new(move || w.on_gaming(true)));
    assert!(matches!(
        r.warm.for_turn(WAIT),
        Err(NotPrepared::Refused(Failure::Gaming))
    ));
    // The unload runs on a thread of its own that wakes nobody: look until it has (bounded).
    let end = Instant::now() + WAIT;
    while !(r.fake.loaded.lock().unwrap().is_empty() && unloads(&r) == 2) {
        assert!(Instant::now() < end, "unloaded again: {:?}", r.fake.runs());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(r.warm.warmth(), Warmth::Gaming);
}

#[test]
fn a_reload_of_a_running_engines_model_is_the_same_name_and_context_and_refuses_in_a_game() {
    // The model was let go by a spindown (the engine lives on): the next Send loads it again.
    let r = ready_rig(30);
    r.warm.turn_began();
    let p = r.warm.for_turn(WAIT).unwrap();
    r.warm.turn_ended();
    r.warm.turn_ended();
    r.advance(30);
    assert!(r.warm.tick());
    r.until("unloaded", |_| unloads(&r) == 1);
    assert_eq!(r.warm.warmth(), Warmth::Cold);
    r.warm.turn_began();
    let got = r.warm.reload(&p, &AtomicBool::new(false), &mut |_| {});
    assert_eq!(got, Reload::Reloaded);
    let loads_run: Vec<_> = r
        .fake
        .runs()
        .into_iter()
        .filter(|a| a[0] == "load")
        .collect();
    assert_eq!(loads_run.len(), 2);
    assert_eq!(
        loads_run[0], loads_run[1],
        "the same name, context, TTL and share"
    );
    assert_eq!(
        r.warm.warmth(),
        Warmth::Ready {
            model: QWEN4.into()
        },
        "ready again, so idle counts"
    );
    r.warm.turn_ended();
    assert!(r.warm.deadline().is_some());
    // Still loaded: nothing runs.
    r.warm.turn_began();
    assert_eq!(
        r.warm.reload(&p, &AtomicBool::new(false), &mut |_| {}),
        Reload::Present
    );
    assert_eq!(loads(&r), 2);
    r.warm.turn_ended();
    // Gone again, in a game: refused with the words, nothing loads.
    r.fake.loaded.lock().unwrap().clear();
    r.fake.set_gaming(true);
    assert_eq!(
        r.warm.reload(&p, &AtomicBool::new(false), &mut |_| {}),
        Reload::Refused(NotPrepared::Refused(Failure::Gaming))
    );
    assert_eq!(loads(&r), 2);
    // Gaming begins while the reload's load runs: the finished load is unloaded and refused.
    r.fake.set_gaming(false);
    let fake = r.fake.clone();
    *r.fake.in_load.lock().unwrap() =
        Some(Box::new(move || fake.gaming.store(true, Ordering::SeqCst)));
    assert_eq!(
        r.warm.reload(&p, &AtomicBool::new(false), &mut |_| {}),
        Reload::Refused(NotPrepared::Refused(Failure::Gaming))
    );
    assert_eq!(loads(&r), 3);
    assert!(
        r.fake.loaded.lock().unwrap().is_empty(),
        "unloaded, not left on the card"
    );
    // The reservation's fact the same.
    r.fake.gaming.store(false, Ordering::SeqCst);
    *r.fake.in_load.lock().unwrap() = None;
    r.warm.on_reserved(true);
    assert_eq!(
        r.warm.reload(&p, &AtomicBool::new(false), &mut |_| {}),
        Reload::Refused(NotPrepared::Refused(Failure::GpuReserved {
            during_reply: false
        }))
    );
    assert_eq!(loads(&r), 3);
}

#[test]
fn a_begin_from_cold_with_no_runner_cancels_a_spindown_waiting_for_the_lock() {
    // The Engines section's Retry, or a begin after gaming ends, has no start counted by the
    // service: the warm-up itself must cancel the spindown, or it unloads what it just loaded.
    let r = hub_rig(30);
    r.warm.visibility("workbench", "hidden");
    r.warm.on_gaming(true);
    let end = Instant::now() + WAIT;
    while !r.fake.loaded.lock().unwrap().is_empty() {
        assert!(Instant::now() < end, "unloaded for gaming");
        std::thread::sleep(Duration::from_millis(5));
    }
    r.warm.on_gaming(false);
    assert_eq!(
        r.warm.warmth(),
        Warmth::Cold,
        "no page in sight: nothing began"
    );
    assert!(r.warm.ours(), "the hub's server is still up and counted");
    let guard = spin_pending(&r, 30);
    assert!(r.warm.begin(), "a begin with no runner");
    drain(&r);
    drop(guard);
    r.until("ready again", |_| r.ready());
    // The spindown that waited has gone by: nothing unloaded the fresh model.
    r.until("the spindown ended", |w| w.deadline().is_some());
    assert_eq!(unloads(&r), 1, "only gaming's unload: {:?}", r.fake.runs());
    assert_eq!(loads(&r), 2);
    assert_eq!(
        r.fake.loaded.lock().unwrap().len(),
        1,
        "the model stays loaded"
    );
    assert!(
        r.warm.take_asks().is_empty(),
        "and the server is not stopped"
    );
}

#[test]
fn a_hold_found_when_the_reloads_load_ends_ends_the_wake_and_its_deadline_too() {
    // (SD3) The reservation's file shows up while the load runs, before the app was told of it:
    // the load is unloaded and refused, and nothing is left saying "waking".
    let r = ready_rig(30);
    r.warm.turn_began();
    let p = r.warm.for_turn(WAIT).unwrap();
    r.warm.turn_ended();
    r.warm.turn_ended();
    r.advance(30);
    assert!(r.warm.tick());
    r.until("unloaded", |_| unloads(&r) == 1);
    r.warm.turn_began();
    let fake = r.fake.clone();
    *r.fake.in_load.lock().unwrap() = Some(Box::new(move || {
        fake.reserved_file.store(true, Ordering::SeqCst)
    }));
    let got = r.warm.reload(&p, &AtomicBool::new(false), &mut |_| {});
    assert_eq!(
        got,
        Reload::Refused(NotPrepared::Refused(Failure::GpuReserved {
            during_reply: false
        }))
    );
    assert_ne!(r.warm.sleep_state(), Some(warm::Sleep::Waking));
    assert!(!r.warm.long_wake());
    assert_eq!(r.warm.deadline(), None, "no long-wake alarm is left behind");
    r.advance(60);
    assert!(!r.warm.tick() && !r.warm.long_wake(), "it never rings");
    assert_eq!(r.warm.line(false).map(|l| l.text), None);
}

#[test]
fn a_new_sleep_time_is_set_and_counted_under_one_lock_so_no_tick_unloads_on_the_old_clock() {
    // (SD3) Idle for 400 s of 600: a pick of 300 would be "due" against the old last use. It
    // counts again from the pick instead, however a tick falls between the two steps.
    let r = ready_rig(600);
    let stop = Arc::new(AtomicBool::new(false));
    let ticker = {
        let (warm, stop) = (r.warm.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                warm.tick();
            }
        })
    };
    for _ in 0..1500 {
        r.advance(400);
        assert!(r.warm.set_idle_s(300));
        assert!(r.warm.set_idle_s(600));
    }
    stop.store(true, Ordering::SeqCst);
    ticker.join().unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(unloads(&r), 0, "{:?}", r.fake.runs());
}

#[test]
fn the_take_over_not_read_yet_is_no_reading_not_asleep() {
    // (SD3) Before the take-over has read what is loaded, a cold model isn't said to sleep.
    let r = rig(true);
    assert_eq!(r.warm.sleep_state(), Some(warm::Sleep::Asleep));
    r.warm.adopting(true);
    assert_eq!(r.warm.sleep_state(), None);
    r.warm.adopt();
    assert_eq!(r.warm.sleep_state(), Some(warm::Sleep::Asleep));
    r.warm.adopting(true);
    r.warm.adopting(false);
    assert_eq!(r.warm.sleep_state(), Some(warm::Sleep::Asleep));
}

#[test]
fn a_reload_that_finds_the_model_there_never_reads_as_waking() {
    // (SD3) A Send on a running engine whose model is loaded: Cold on the books (a spindown that
    // the app hasn't heard of, say), loaded in fact. No wake begins, so the Engines value never
    // flips to waking.
    let r = ready_rig(30);
    r.warm.turn_began();
    let p = r.warm.for_turn(WAIT).unwrap();
    r.warm.turn_ended();
    r.warm.turn_ended();
    r.advance(30);
    assert!(r.warm.tick());
    r.until("unloaded", |_| unloads(&r) == 1);
    r.fake.loaded.lock().unwrap().insert(p.api_id.clone());
    r.warm.turn_began();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (w, s) = (r.warm.clone(), seen.clone());
    let got = r.warm.reload(&p, &AtomicBool::new(false), &mut |_| {
        s.lock().unwrap().push(w.sleep_state());
    });
    assert_eq!(got, Reload::Present);
    assert!(seen.lock().unwrap().is_empty(), "no step, so no wake");
    assert_ne!(r.warm.sleep_state(), Some(warm::Sleep::Waking));
}

// SD4: the hub's `ui.activity` (the composer took the focus or its text changed) is input and a
// head start for the wake. Hand-set clock, recording machine, no window.

use foxglove_plugin::hideout::Handler as _;

/// The app on `r`'s warm-up, as the app test builds it.
fn app_on(r: &Rig, name: &str) -> (hideout_workbench::service::Service, std::path::PathBuf) {
    use hideout_workbench::service::{Engine, Service};
    use hideout_workbench::store::Store;
    let dir = scratch(name);
    let app = Service::new(Store::open(&dir).0, Engine::claude_local(QWEN4), "i1")
        .with_local(r.warm.clone(), warm::Alarm::default());
    (app, dir)
}

fn activity(panel: &str, node: &str, kind: &str) -> Value {
    json!({"panel": panel, "node": node, "kind": kind})
}

#[test]
fn typing_wakes_a_sleeping_model_but_focus_does_not() {
    {
        // (#1946) The page may focus its composer by itself when it opens.
        let r = rig(true);
        let (mut app, dir) = app_on(&r, "focus");
        app.notification("ui.activity", activity("workbench", "wb-composer", "focus"));
        assert_eq!(r.warm.warmth(), Warmth::Cold);
        assert_eq!(loads(&r), 0);
        assert!(r.fake.runs().is_empty() && r.fake.lists() == 0);
        assert!(r.warm.take_asks().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
    let kind = "typing";
    {
        let r = rig(true);
        let (mut app, dir) = app_on(&r, kind);
        assert_eq!(r.warm.warmth(), Warmth::Cold);
        app.notification("ui.activity", activity("workbench", "wb-composer", kind));
        r.until("ready", |_| r.ready());
        assert_eq!(loads(&r), 1, "{kind}: one load");
        // More of it while ready or waking loads nothing more.
        app.notification("ui.activity", activity("workbench", "wb-composer", kind));
        assert_eq!(loads(&r), 1, "{kind}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_burst_of_activity_starts_one_warm_up_and_asks_the_hub_once() {
    let r = rig(false);
    let (mut app, dir) = app_on(&r, "burst");
    for _ in 0..50 {
        app.notification(
            "ui.activity",
            activity("workbench", "wb-composer", "typing"),
        );
    }
    assert_eq!(r.asks_until(&[Ask::Start]), [Ask::Start]);
    assert!(r.warm.take_asks().is_empty(), "no second ask");
    assert_eq!(r.warm.warmth(), Warmth::Starting);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn activity_never_loads_while_gaming_or_the_gpu_is_set_aside() {
    // Gaming mode, as the hub's fact and as the machine reads it.
    let r = rig(true);
    r.warm.on_gaming(true);
    let (mut app, dir) = app_on(&r, "gaming");
    app.notification("ui.activity", activity("workbench", "wb-composer", "focus"));
    app.notification(
        "ui.activity",
        activity("workbench", "wb-composer", "typing"),
    );
    assert_eq!(r.warm.warmth(), Warmth::Gaming);
    assert_eq!(r.fake.lists(), 0, "not even a read");
    assert!(r.fake.runs().is_empty());
    assert!(r.warm.take_asks().is_empty());
    // The same for the reservation, from the hub's fact.
    let r2 = rig(true);
    r2.warm.on_reserved(true);
    let (mut app2, dir2) = app_on(&r2, "reserved");
    app2.notification(
        "ui.activity",
        activity("workbench", "wb-composer", "typing"),
    );
    assert_eq!(r2.warm.warmth(), Warmth::Reserved);
    assert!(r2.fake.runs().is_empty() && r2.fake.lists() == 0);
    // And Thicket's file.
    let r3 = rig(true);
    r3.fake.reserved_file.store(true, Ordering::SeqCst);
    assert!(!r3.warm.activity());
    assert_eq!(r3.warm.warmth(), Warmth::Reserved);
    assert!(r3.fake.runs().is_empty() && r3.fake.lists() == 0);
    for d in [dir, dir2] {
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[test]
fn a_notification_for_an_unknown_panel_node_or_kind_is_ignored() {
    let r = rig(true);
    let (mut app, dir) = app_on(&r, "stray");
    for params in [
        activity("workbench", "wb-asks", "typing"),
        activity("workbench", "wb-composer", "key"),
        activity("workbench", "wb-composer", ""),
        activity("workbench.nope", "wb-composer", "typing"),
        activity("workbench.c1", "wb-composer", "focus"),
        activity("other.app", "wb-composer", "typing"),
        activity("", "", ""),
        json!({}),
        json!({"panel": "workbench", "node": "wb-composer"}),
    ] {
        app.notification("ui.activity", params);
    }
    assert_eq!(r.warm.warmth(), Warmth::Cold);
    assert_eq!(r.fake.lists(), 0);
    assert!(r.fake.runs().is_empty());
    assert!(r.warm.take_asks().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn activity_counts_the_idle_timer_again_and_cancels_a_spindown_that_has_not_unloaded() {
    let r = ready_rig(30);
    let (mut app, dir) = app_on(&r, "timer");
    let at = r.warm.deadline().unwrap();
    r.advance(20);
    app.notification(
        "ui.activity",
        activity("workbench", "wb-composer", "typing"),
    );
    assert_eq!(
        r.warm.deadline().unwrap(),
        at + Duration::from_secs(20),
        "re-armed from now"
    );
    r.advance(29);
    assert!(!r.warm.tick(), "not before the new time");
    r.advance(1);
    assert!(r.warm.tick());
    r.until("unloaded", |_| unloads(&r) == 1);
    // Cold again: the next typing wakes it, once.
    app.notification(
        "ui.activity",
        activity("workbench", "wb-composer", "typing"),
    );
    r.until("ready again", |_| r.ready());
    assert_eq!(loads(&r), 2);
    // A spindown that waits for the lock is cancelled, and nothing is unloaded or loaded.
    let r = ready_rig(30);
    let guard = spin_pending(&r, 30);
    r.advance(5);
    assert!(!r.warm.activity(), "ready: nothing starts");
    let_spin_go(&r, guard);
    assert_eq!(unloads(&r), 0);
    assert_eq!(loads(&r), 1);
    assert!(r.ready());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn activity_starts_no_load_while_a_turn_runs_and_does_not_retry_a_failed_warm_up() {
    // A running turn: input only, the timer stays off.
    let r = ready_rig(30);
    r.warm.for_turn(WAIT).unwrap();
    let before = r.fake.runs().len();
    assert!(!r.warm.activity());
    assert_eq!(r.fake.runs().len(), before, "no load, no unload");
    assert_eq!(r.warm.deadline(), None, "the turn still holds the timer");
    r.warm.turn_ended();
    assert!(r.warm.deadline().is_some());
    // A failed warm-up is tried again by Retry or Send, not by every key press.
    let r = rig(false);
    r.warm.begin();
    r.asks_until(&[Ask::Start]);
    r.warm.on_server(Server::Failed, false);
    r.until("failed", |w| matches!(w.warmth(), Warmth::Failed(_)));
    let lists = r.fake.lists();
    assert!(!r.warm.activity());
    assert!(matches!(r.warm.warmth(), Warmth::Failed(_)));
    assert!(r.warm.take_asks().is_empty());
    assert_eq!(r.fake.lists(), lists);
}

#[test]
fn activity_before_the_first_gaming_answer_waits_for_it() {
    // Gaming mode turns out to be on: nothing loads, whatever arrived first.
    let r = rig(true);
    r.warm.gaming_wait();
    assert!(!r.warm.activity(), "nothing starts before the answer");
    assert_eq!(r.warm.warmth(), Warmth::Cold);
    assert_eq!(r.fake.lists(), 0);
    r.warm.gaming_answered(true);
    assert_eq!(r.warm.warmth(), Warmth::Gaming);
    assert_eq!(r.fake.lists(), 0, "not even a read");
    assert!(r.fake.runs().is_empty());
    assert!(r.warm.take_asks().is_empty());
    // Not gaming: the wake that was asked for begins once, now.
    let r = rig(true);
    r.warm.gaming_wait();
    assert!(!r.warm.activity());
    assert!(r.fake.runs().is_empty());
    r.warm.gaming_answered(false);
    r.until("ready", |_| r.ready());
    assert_eq!(loads(&r), 1);
}

/// (wake diagnosis) A recorder for the app's diagnostic lines.
fn diag_recorder() -> (hideout_workbench::diag::Sink, Arc<Mutex<Vec<String>>>) {
    let got = Arc::new(Mutex::new(Vec::new()));
    let g = got.clone();
    (
        Arc::new(move |l: &str| g.lock().unwrap().push(l.to_string())),
        got,
    )
}

/// (wake diagnosis) Why the warm-up didn't ask the hub to start the server is one line when the
/// reason changes, never repeated while it stays; an ask is said too, so the same reason after
/// it is said again.
#[test]
fn the_warm_up_says_once_why_it_did_not_ask_the_hub_to_start() {
    // A server that answers already, then a ready model.
    let r = rig(true);
    let (sink, got) = diag_recorder();
    r.warm.set_diag(sink);
    assert!(r.warm.begin());
    r.until("ready", |_| r.ready());
    assert!(!r.warm.visibility("workbench.c1", "visible"));
    assert!(!r.warm.visibility("workbench.c2", "visible"));
    assert_eq!(
        *got.lock().unwrap(),
        vec!["workbench: local start not asked: the server answers already",]
    );

    // The graphics card set aside: said once for two pages; free again, the start is asked.
    let r = rig(false);
    let (sink, got) = diag_recorder();
    r.warm.set_diag(sink);
    r.warm.on_reserved(true);
    assert!(!r.warm.begin());
    assert!(!r.warm.visibility("workbench.c1", "visible"));
    r.warm.on_reserved(false);
    assert!(r.warm.begin());
    r.asks_until(&[Ask::Start]);
    assert_eq!(
        *got.lock().unwrap(),
        vec![
            "workbench: local start not asked: the graphics card is set aside",
            "workbench: local start asked",
        ]
    );
    r.warm.on_server(Server::Failed, false);
    r.until("failed", |w| matches!(w.warmth(), Warmth::Failed(_)));

    // Gaming mode, and a wake already running.
    let r = rig(false);
    let (sink, got) = diag_recorder();
    r.warm.set_diag(sink);
    r.warm.on_gaming(true);
    assert!(!r.warm.begin());
    r.warm.on_gaming(false);
    assert!(r.warm.begin());
    r.asks_until(&[Ask::Start]);
    assert!(!r.warm.begin());
    assert!(!r.warm.begin());
    assert_eq!(
        *got.lock().unwrap(),
        vec![
            "workbench: local start not asked: Gaming mode is on",
            "workbench: local start asked",
            "workbench: local start not asked: a wake already runs",
        ]
    );
    r.warm.on_server(Server::Failed, false);
    r.until("failed", |w| matches!(w.warmth(), Warmth::Failed(_)));
}

/// (wake diagnosis) A hub call that fails, and the hub's failed word on the server, are one
/// bounded line each in the app's log: the method, code, id, and for the local service the
/// hub's own words; never another call's message.
#[test]
fn a_failed_hub_call_and_a_failed_server_are_logged_without_content() {
    use foxglove_plugin::hideout::{Handler, RpcError};
    use hideout_workbench::service::{Engine, Service};
    use hideout_workbench::store::Store;
    let dir = scratch("diag");
    let r = rig(false);
    let (sink, got) = diag_recorder();
    let mut app = Service::new(Store::open(&dir).0, Engine::claude_local(QWEN4), "i1")
        .with_local(r.warm.clone(), warm::Alarm::default())
        .with_diag(sink);
    app.notification(
        "ui.activity",
        json!({"panel": "workbench", "node": "wb-composer", "kind": "typing"}),
    );
    r.asks_until(&[Ask::Start]);
    app.notification(
        warm::STATE,
        json!({"service": "lm-studio", "state": "failed", "ours": false,
               "reason": "C:/t/lms.exe didn't start: it would stay in a job"}),
    );
    r.until("failed", |w| matches!(w.warmth(), Warmth::Failed(_)));
    let refusal = RpcError {
        data: Some(json!({"id": "local.denied", "reason": "Workbench needs permission"})),
        ..RpcError::new(5, "refused")
    };
    app.answered(7, warm::START, Err(refusal));
    let private = RpcError {
        data: Some(json!({"id": "files.denied", "reason": "C:/secret plan.txt"})),
        ..RpcError::new(5, "the words of a file")
    };
    app.answered(8, "files.read", Err(private));
    let lines = got.lock().unwrap().clone();
    assert_eq!(
        lines,
        vec![
            "workbench: local start asked",
            "workbench: local service lm-studio failed: C:/t/lms.exe didn't start: it would \
             stay in a job",
            "workbench: hub call local.service.start failed: code 5 id local.denied: Workbench \
             needs permission",
            "workbench: hub call files.read failed: code 5 id files.denied",
        ]
    );
    assert!(lines
        .iter()
        .all(|l| l.chars().count() <= hideout_workbench::diag::MAX_LINE));
    let _ = std::fs::remove_dir_all(&dir);
}

// (#1946) Opening the Workbench page, or the page of a conversation, loads no model and asks the
// hub for nothing: only a Send (or Retry, or typing) wakes.
#[test]
fn opening_a_page_asks_for_no_server_and_loads_no_model_and_a_send_still_wakes() {
    for server_up in [false, true] {
        for panel in ["workbench", "workbench.c1"] {
            let r = rig(server_up);
            assert!(!r.warm.visibility(panel, "visible"), "{panel}: no warm-up");
            assert_eq!(r.warm.warmth(), Warmth::Cold, "{panel}");
            assert_eq!(r.fake.lists(), 0, "{panel}: not even a read");
            assert!(r.fake.runs().is_empty(), "{panel}: no load");
            assert!(r.warm.take_asks().is_empty(), "{panel}: no hub call");
            // The same page in sight again, and a hidden page: still nothing.
            r.warm.visibility(panel, "hidden");
            assert!(!r.warm.visibility(panel, "visible"));
            assert!(r.fake.runs().is_empty() && r.warm.take_asks().is_empty());
            // A Send still wakes: it starts the warm-up and gets the model.
            let got = std::thread::scope(|s| {
                let h = s.spawn(|| r.warm.for_turn(WAIT));
                if !server_up {
                    assert_eq!(r.asks_until(&[Ask::Start]), [Ask::Start]);
                    r.fake.up.store(true, Ordering::SeqCst);
                    r.warm.on_server(Server::Running, true);
                }
                h.join().unwrap()
            });
            assert!(got.is_ok(), "{panel}: send wakes: {got:?}");
            assert_eq!(loads(&r), 1, "{panel}");
        }
    }
}

#[test]
fn opening_a_page_while_gaming_or_reserved_does_nothing_and_the_end_of_it_loads_nothing() {
    let r = rig(true);
    r.warm.on_gaming(true);
    assert!(!r.warm.visibility("workbench", "visible"));
    assert_eq!(r.fake.lists(), 0, "not even a read");
    assert!(r.fake.runs().is_empty());
    assert!(r.warm.take_asks().is_empty());
    // Gaming mode ends with the page still in sight: cold, nothing loads.
    r.warm.on_gaming(false);
    assert_eq!(r.warm.warmth(), Warmth::Cold);
    assert_eq!(r.fake.lists(), 0);
    assert!(r.fake.runs().is_empty());
    // The same for the reservation.
    r.warm.on_reserved(true);
    r.warm.visibility("workbench", "visible");
    r.warm.on_reserved(false);
    assert_eq!(r.warm.warmth(), Warmth::Cold);
    assert!(r.fake.runs().is_empty() && r.warm.take_asks().is_empty());
    // And a Send while gaming still refuses with Gaming's words, loading nothing.
    r.warm.on_gaming(true);
    assert_eq!(
        r.warm.for_turn(WAIT),
        Err(NotPrepared::Refused(Failure::Gaming))
    );
    assert!(r.fake.runs().is_empty());
}

#[test]
fn the_apps_page_events_for_open_load_nothing() {
    let r = rig(false);
    let (mut app, dir) = app_on(&r, "open");
    for panel in ["workbench", "workbench.c1"] {
        app.notification("ui.visibility", json!({"panel": panel, "state": "visible"}));
    }
    app.notification("ui.activity", activity("workbench", "wb-composer", "focus"));
    assert_eq!(r.warm.warmth(), Warmth::Cold);
    assert_eq!(r.fake.lists(), 0);
    assert!(r.fake.runs().is_empty());
    assert!(r.warm.take_asks().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
