//! G2a at the app: the choice of which local model a new conversation uses, its note, what a
//! conversation keeps, and the page's words while the other model is working. A recorded
//! machine (no server, no tool, no GPU, no hub, no window); the second model is a placeholder.
//!
//! What must hold:
//! - With one local model listed nothing changes: the label (no key) or the choice with This PC
//!   and Anthropic (a key). With two, the choice has one option per role, in the data's order,
//!   with the note under it (not while Anthropic is picked).
//! - A pick saves only `new_local_role` (and `new_route`); a press the page doesn't show is
//!   refused and the page drawn again; an option that leaves the list falls back to the first.
//! - A conversation keeps the role it began with; the first role writes nothing.
//! - While a conversation holds the other model, a start asks nothing of the machine and the
//!   page says why, until that reply is done.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::Session;
use hideout_acp::model::Failure;
use hideout_workbench::keyroute;
use hideout_workbench::route_local::roles::{switch_time, Offered, SwitchTime};
use hideout_workbench::route_local::warm::{Alarm, Warm, Warmth};
use hideout_workbench::route_local::{
    Held, LocalRoute, LocalSpec, Machine, NotPrepared, Ran, RUNTIME_TOML,
};
use hideout_workbench::service::{Engine, Service, PANEL};
use hideout_workbench::store::Store;
use serde_json::{json, Value};

const QWEN4: &str = "qwen/qwen4-35b-a3b";
const QUICK: &str = "acme/quick-mini";
const QUICK_TWIN: &str = "acme/quick-mini@q4";
const WAIT: Duration = Duration::from_secs(10);

fn models(switch_s: bool) -> String {
    // The deep thinker: usually 15-25 s, up to 110 s; the quick helper: 20-30 s, up to 115 s.
    let (n, q) = if switch_s {
        (
            "switch_min_s = 15
switch_s = 25
switch_max_s = 110",
            "switch_min_s = 20
switch_s = 30
switch_max_s = 115",
        )
    } else {
        ("", "")
    };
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
name = "qwen/qwen4-35b-a3b"
everyday_context = 262144
vram_mib = 28200
{n}

[[model]]
roles = ["catcher"]
match = "*quick-mini*"
name = "acme/quick-mini"
everyday_context = 65536
vram_mib = 20000
{q}
"#
    )
}

/// A machine with two models on disk (or one), recording what is asked.
struct Fake {
    both: AtomicBool,
    /// The server lists a second id the quick helper's pattern matches, before the first.
    twin: AtomicBool,
    loaded: Mutex<BTreeSet<(String, String)>>,
    runs: Mutex<Vec<Vec<String>>>,
    free: Mutex<u64>,
    /// While true a load waits (a page drawn while the model wakes).
    held: (Mutex<bool>, Condvar),
}

impl Machine for Fake {
    fn list(&self, _: Duration) -> Option<Value> {
        let held = self.loaded.lock().unwrap();
        let inst = |key: &str| -> Vec<Value> {
            held.iter()
                .filter(|(k, _)| k == key)
                .map(|(_, i)| json!({"id": i, "config": {"context_length": 65536}}))
                .collect()
        };
        let mut all =
            vec![json!({"key": QWEN4, "size_bytes": 21u64 << 30, "loaded_instances": inst(QWEN4)})];
        if self.both.load(Ordering::SeqCst) && self.twin.load(Ordering::SeqCst) {
            all.push(json!({"key": QUICK_TWIN, "size_bytes": 14u64 << 30,
                            "loaded_instances": inst(QUICK_TWIN)}));
        }
        if self.both.load(Ordering::SeqCst) {
            all.push(
                json!({"key": QUICK, "size_bytes": 14u64 << 30, "loaded_instances": inst(QUICK)}),
            );
        }
        Some(json!({"models": all}))
    }

    fn tool_present(&self) -> bool {
        true
    }

    fn run_tool(&self, args: &[String], _: Duration) -> Ran {
        self.runs.lock().unwrap().push(args.to_vec());
        match args[0].as_str() {
            "load" => {
                let (flag, cv) = &self.held;
                let _open = cv.wait_while(flag.lock().unwrap(), |held| *held).unwrap();
                let at = args.iter().position(|a| a == "--identifier").unwrap();
                self.loaded
                    .lock()
                    .unwrap()
                    .insert((args[1].clone(), args[at + 1].clone()));
            }
            "unload" => self.loaded.lock().unwrap().retain(|(_, i)| *i != args[1]),
            _ => {}
        }
        Ran::Exited(0)
    }

    fn free_vram_mib(&self) -> Option<u64> {
        Some(*self.free.lock().unwrap())
    }

    fn reserved_file(&self) -> bool {
        false
    }

    fn gaming(&self) -> bool {
        false
    }

    fn lock(&self, _: &str, _: Duration, _: &mut dyn FnMut()) -> Option<Held> {
        Some(Held::new(()))
    }
}

struct Rig {
    app: Service,
    warm: Warm,
    fake: Arc<Fake>,
    s: Session<std::io::Empty, Vec<u8>>,
    seen: usize,
    woken: mpsc::Receiver<()>,
    dir: std::path::PathBuf,
    den: std::path::PathBuf,
}

fn scratch(name: &str) -> std::path::PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-roles-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn fake_key() -> String {
    format!("sk-ant-api03-FAKE-CANARY-{}", "zQ9_x7-Lm2".repeat(4))
}

impl Rig {
    /// `both`: the server lists the second model too. `key`: a key is saved. `switch_s`: the data
    /// says what a switch takes.
    fn new(name: &str, both: bool, key: bool, switch_s: bool) -> Rig {
        Rig::build(name, both, key, switch_s, QWEN4)
    }

    /// [`Rig::new`] with the engine's own model name (what a conversation shows when the page
    /// lists fewer than two models).
    fn build(name: &str, both: bool, key: bool, switch_s: bool, engine_name: &str) -> Rig {
        let dir = scratch(name);
        let den = dir.join("fox den");
        std::fs::create_dir_all(&den).unwrap();
        let fake = Arc::new(Fake {
            both: AtomicBool::new(both),
            twin: AtomicBool::new(false),
            loaded: Mutex::default(),
            runs: Mutex::default(),
            free: Mutex::new(40_000),
            held: Default::default(),
        });
        let (tx, woken) = mpsc::channel();
        let tx = Mutex::new(tx);
        let spec = LocalSpec::from_parts(RUNTIME_TOML, &models(switch_s)).unwrap();
        let route = Arc::new(Mutex::new(LocalRoute::new(spec)));
        let warm = Warm::shared(
            route,
            fake.clone(),
            Arc::new(move || {
                let _ = tx.lock().unwrap().send(());
            }),
            Arc::new(Instant::now),
        );
        let app = Service::new(Store::open(&dir).0, Engine::claude_local(engine_name), "i1")
            .with_local(warm.clone(), Alarm::default());
        // No engine runs here (the app's loop isn't): closing the idle ones is nothing to do.
        warm.set_closer(Arc::new(|_| true));
        let mut r = Rig {
            app,
            warm,
            fake,
            s: Session::new(std::io::empty(), Vec::new()),
            seen: 0,
            woken,
            dir,
            den,
        };
        if key {
            r.app.key_start();
            r.settle(Some(fake_key()));
        }
        r
    }

    /// Sends what the app queued; answers a key read with `key`; returns the last reply to id 7.
    fn settle(&mut self, key: Option<String>) -> Value {
        let mut last = Value::Null;
        loop {
            self.app.flush(&mut self.s).unwrap();
            let bytes = self.s.writer_mut().clone();
            let fresh = String::from_utf8(bytes[self.seen..].to_vec()).unwrap();
            self.seen = bytes.len();
            let mut answered = false;
            for line in fresh.lines() {
                let m: Value = serde_json::from_str(line).unwrap();
                if m["method"] == "secrets.get" {
                    let reply = json!({"jsonrpc": "2.0", "id": m["id"],
                                       "result": {"value": key}});
                    self.app.hub_line(&mut self.s, &reply.to_string()).unwrap();
                    answered = true;
                } else if m["id"] == 7 && m.get("method").is_none() {
                    last = m;
                }
            }
            if !answered {
                return last;
            }
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let msg = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params});
        self.app.hub_line(&mut self.s, &msg.to_string()).unwrap();
        self.settle(None)
    }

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

    /// Wakes the route once so the list is read (what a page in sight does).
    fn read_the_list(&mut self) {
        self.warm.begin_for(None);
        self.until("ready", |w| matches!(w.warmth(), Warmth::Ready { .. }));
    }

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

    fn new_draft(&mut self) -> String {
        let out = self.call("ui.child.open", json!({"panel": PANEL, "new": true}));
        assert!(out.get("error").is_none(), "{out:?}");
        let id = out["result"]["child"].as_str().unwrap().to_string();
        let den = self.den.display().to_string();
        let out = self.event(&id, "wb-pick", "picked", json!(den));
        assert!(out.get("error").is_none(), "{out:?}");
        id
    }

    fn draft(&mut self, id: &str) -> Value {
        let out = self.call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")}));
        out["result"]["tree"].clone()
    }

    fn pick(&mut self, id: &str, said: &str) -> Value {
        self.event(id, keyroute::CHOICE, "change", json!(said))
    }

    fn hold_loads(&self, on: bool) {
        let (flag, cv) = &self.fake.held;
        *flag.lock().unwrap() = on;
        cv.notify_all();
    }

    fn settings(&self) -> String {
        std::fs::read_to_string(self.dir.join("workbench.toml")).unwrap_or_default()
    }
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

const DEEP: &str = "This PC, deep thinker (qwen/qwen4-35b-a3b)";
const QUICK_OPT: &str = "This PC, quick helper (acme/quick-mini)";
const ANTHROPIC: &str = "Anthropic, with your API key";
const NOTE20: &str = "Claude on this PC runs one of these at a time. Switching usually takes 20 to 30\u{a0}seconds, up to about 2\u{a0}minutes.";
const NOTE: &str = "Claude on this PC runs one of these at a time.";

fn options(tree: &Value) -> Value {
    find(tree, "wb-route").unwrap()["props"]["options"].clone()
}

#[test]
fn with_one_local_model_listed_nothing_changes() {
    // No key: today's label, no note. A key: today's choice.
    let mut r = Rig::new("one", false, false, true);
    r.read_the_list();
    let t = r.app.draft_tree(None);
    let line = find(&t, "wb-route").unwrap();
    assert_eq!(line["type"], "label");
    assert_eq!(
        line["props"]["text"],
        "Runs on this PC with qwen/qwen4-35b-a3b."
    );
    assert!(find(&t, keyroute::SWITCH_NOTE).is_none());
    let mut r = Rig::new("one-key", false, true, true);
    r.read_the_list();
    let t = r.app.draft_tree(None);
    assert_eq!(
        options(&t),
        json!(["This PC (qwen/qwen4-35b-a3b)", ANTHROPIC])
    );
    assert!(find(&t, keyroute::SWITCH_NOTE).is_none());
}

#[test]
fn two_local_models_make_the_choice_with_the_note_under_it() {
    // Before any list was read nothing is known to be there: today's page.
    let mut r = Rig::new("two", true, false, true);
    assert_eq!(
        find(&r.app.draft_tree(None), "wb-route").unwrap()["type"],
        "label"
    );
    r.read_the_list();
    let t = r.app.draft_tree(None);
    let choice = find(&t, "wb-route").unwrap();
    assert_eq!(choice["type"], "choice");
    assert_eq!(choice["props"]["label"], "Runs on");
    assert_eq!(choice["props"]["options"], json!([DEEP, QUICK_OPT]));
    assert_eq!(
        choice["props"]["value"], DEEP,
        "the first time: the deep thinker"
    );
    let note = find(&t, keyroute::SWITCH_NOTE).unwrap();
    assert_eq!(note["type"], "label");
    assert_eq!(note["props"]["text"], NOTE20);
    assert_eq!(note["props"]["tone"], "off");
    // With a key the third option is Anthropic; the note goes while it is picked.
    let mut r = Rig::new("two-key", true, true, true);
    r.read_the_list();
    let id = r.new_draft();
    let t = r.draft(&id);
    assert_eq!(options(&t), json!([DEEP, QUICK_OPT, ANTHROPIC]));
    assert!(find(&t, keyroute::SWITCH_NOTE).is_some());
    let out = r.pick(&id, ANTHROPIC);
    assert!(out.get("error").is_none(), "{out:?}");
    assert!(find(&r.draft(&id), keyroute::SWITCH_NOTE).is_none());
}

fn offered(min: Option<u64>, typical: Option<u64>, max: Option<u64>) -> Offered {
    Offered {
        id: "r".into(),
        words: None,
        model: "m".into(),
        switch_s: typical,
        switch_min_s: min,
        switch_max_s: max,
    }
}

fn said(o: &[Offered]) -> String {
    keyroute::switch_note(switch_time(o))
}

const HEAD: &str = "Claude on this PC runs one of these at a time.";

#[test]
fn the_swap_time_is_a_range_when_a_slowest_time_is_known() {
    // One model: usually 15 to 25 seconds, up to about 2 minutes (110 s).
    let one = [offered(Some(15), Some(25), Some(110))];
    assert_eq!(
        said(&one),
        format!(
            "{HEAD} Switching usually takes 15 to 25\u{a0}seconds, up to about 2\u{a0}minutes."
        )
    );
    // Two models, both with a slowest time: the largest typical and the largest slowest, a limit.
    let all = [
        offered(Some(15), Some(25), Some(110)),
        offered(Some(25), Some(30), Some(95)),
    ];
    assert_eq!(
        said(&all),
        format!(
            "{HEAD} Switching usually takes 25 to 30\u{a0}seconds, up to about 2\u{a0}minutes."
        )
    );
    // Only some have one: the largest known is not a limit, so it is not promised as one.
    let some = [
        offered(Some(15), Some(25), Some(110)),
        offered(Some(25), Some(30), None),
    ];
    let text = said(&some);
    assert_eq!(
        text,
        format!(
            "{HEAD} Switching usually takes 25 to 30\u{a0}seconds, sometimes 2\u{a0}minutes or more."
        )
    );
    assert!(!text.contains("up to"), "{text}");
    // The slowest rounds up: 130 s is 3 minutes, never "about 2".
    assert_eq!(keyroute::long_time(130), "3\u{a0}minutes");
    assert_eq!(keyroute::long_time(90), "2\u{a0}minutes");
    // Under 90 seconds the slowest stays in seconds, to the next 5.
    assert_eq!(
        said(&[offered(Some(15), Some(25), Some(62))]),
        format!(
            "{HEAD} Switching usually takes 15 to 25\u{a0}seconds, up to about 65\u{a0}seconds."
        )
    );
    assert_eq!(keyroute::long_time(70), "70\u{a0}seconds");
    // No low end: the typical one alone.
    assert_eq!(
        said(&[offered(None, Some(25), Some(110))]),
        format!(
            "{HEAD} Switching usually takes about 25\u{a0}seconds, up to about 2\u{a0}minutes."
        )
    );
}

#[test]
fn an_unknown_slowest_time_is_never_said_as_0_or_a_range() {
    let none = [
        offered(Some(25), Some(30), None),
        offered(None, Some(20), None),
    ];
    let t = switch_time(&none).unwrap();
    assert_eq!(t.max_s, None);
    let text = said(&none);
    assert_eq!(
        text,
        format!("{HEAD} Switching takes about 30\u{a0}seconds.")
    );
    assert!(!text.contains("up to") && !text.contains(" 0 "), "{text}");
    // A 0 in the data's place is no reading either.
    let zero = [offered(Some(0), Some(30), Some(0))];
    assert_eq!(
        said(&zero),
        format!("{HEAD} Switching takes about 30\u{a0}seconds.")
    );
    // No typical time on any model: no number at all.
    assert_eq!(said(&[offered(None, None, Some(110))]), HEAD);
}

#[test]
fn the_data_refuses_times_that_do_not_fit() {
    let bad = |extra: &str| {
        LocalSpec::from_parts(
            RUNTIME_TOML,
            &format!(
                "[[model]]
match = \"*a*\"
name = \"a\"
everyday_context = 32768
{extra}
"
            ),
        )
    };
    assert!(bad("switch_s = 20
switch_max_s = 110")
    .is_ok());
    assert!(
        bad("switch_s = 20
switch_max_s = 10")
        .is_err(),
        "below typical"
    );
    assert!(bad("switch_s = 20
switch_max_s = 601")
    .is_err());
    assert!(
        bad("switch_max_s = 110").is_err(),
        "a max with no typical time"
    );
    assert!(
        bad("switch_s = 20
switch_min_s = 30")
        .is_err(),
        "above typical"
    );
}

#[test]
fn the_note_leaves_the_number_out_when_the_data_has_none() {
    let mut r = Rig::new("nonumber", true, false, false);
    r.read_the_list();
    let t = r.app.draft_tree(None);
    assert_eq!(
        find(&t, keyroute::SWITCH_NOTE).unwrap()["props"]["text"],
        NOTE
    );
}

#[test]
fn a_pick_saves_only_its_keys_and_is_the_next_default() {
    let mut r = Rig::new("pick", true, false, true);
    r.read_the_list();
    let id = r.new_draft();
    let before = r.settings();
    let out = r.pick(&id, QUICK_OPT);
    assert!(out.get("error").is_none(), "{out:?}");
    let text = r.settings();
    assert!(text.contains("new_local_role = \"catcher\""), "{text}");
    assert!(text.contains("new_route = \"local\""), "{text}");
    assert!(!before.contains("catcher"));
    assert_eq!(
        find(&r.draft(&id), "wb-route").unwrap()["props"]["value"],
        QUICK_OPT
    );
    // The next new conversation starts on the last pick, and so does the page with none.
    let next = r.new_draft();
    assert_eq!(
        find(&r.draft(&next), "wb-route").unwrap()["props"]["value"],
        QUICK_OPT
    );
    assert_eq!(
        find(&r.app.draft_tree(None), "wb-route").unwrap()["props"]["value"],
        QUICK_OPT
    );
    // A press the page doesn't show is refused and the page is drawn again.
    let out = r.pick(&id, "This PC, somebody else (x)");
    assert!(out.get("error").is_some(), "{out:?}");
    assert_eq!(r.settings(), text, "nothing was saved");
}

#[test]
fn an_option_that_leaves_the_list_falls_back_to_the_first_role() {
    let mut r = Rig::new("leaves", true, false, true);
    r.read_the_list();
    let id = r.new_draft();
    r.pick(&id, QUICK_OPT);
    r.warm.gaming_answered(false);
    // The model leaves the server's list; the page is read again.
    r.fake.both.store(false, Ordering::SeqCst);
    r.warm.begin_for(Some("reasoner"));
    r.until("settled", |w| w.warmth() != Warmth::Starting);
    let t = r.draft(&id);
    let line = find(&t, "wb-route").unwrap();
    assert_eq!(line["type"], "label", "one local model: today's page");
    assert!(find(&t, keyroute::SWITCH_NOTE).is_none());
    // A press of the option that left is stale.
    let out = r.pick(&id, QUICK_OPT);
    assert!(out.get("error").is_some(), "{out:?}");
}

#[test]
fn a_conversation_keeps_the_role_it_began_with_and_the_first_role_writes_nothing() {
    let mut r = Rig::new("entry", true, false, true);
    r.read_the_list();
    let quick = r.new_draft();
    r.pick(&quick, QUICK_OPT);
    r.event(&quick, "wb-composer", "submit", json!("Quick one."));
    let deep = r.new_draft();
    r.pick(&deep, DEEP);
    r.event(&deep, "wb-composer", "submit", json!("Slow one."));
    let index = std::fs::read_to_string(r.dir.join("conversations.json")).unwrap();
    let v: Value = serde_json::from_str(&index).unwrap();
    let rows = v["conversations"]
        .as_array()
        .or_else(|| v.as_array())
        .expect("rows");
    let of = |t: &str| rows.iter().find(|e| e["title"] == t).unwrap().clone();
    assert_eq!(of("Quick one.")["role"], "catcher");
    assert_eq!(of("Quick one.")["model"]["name"], QUICK);
    assert!(
        of("Slow one.").get("role").is_none(),
        "the first role writes nothing"
    );
    assert_eq!(of("Slow one.")["model"]["name"], QWEN4);
}

#[test]
fn an_odd_role_in_an_old_index_reads_as_the_first_role() {
    use hideout_workbench::store::Entry;
    let e: Entry = serde_json::from_value(json!({
        "id": "a", "title": "t", "title_from": "message", "folder": "f", "route": "local",
        "engine": "claude-agent", "engine_version": "1", "model": {"pin": null, "name": "m"},
        "session": null, "user_mode": null, "created": 1, "last_active": 1,
        "role": {"nested": 1}
    }))
    .unwrap();
    assert_eq!(e.role, None);
    let e: Entry = serde_json::from_value(json!({
        "id": "a", "title": "t", "title_from": "message", "folder": "f", "route": "local",
        "engine": "claude-agent", "engine_version": "1", "model": {"pin": null, "name": "m"},
        "session": null, "user_mode": null, "created": 1, "last_active": 1,
        "role": "catcher"
    }))
    .unwrap();
    assert_eq!(e.role.as_deref(), Some("catcher"));
}

#[test]
fn a_page_for_the_other_model_says_why_while_a_reply_holds_it() {
    let mut r = Rig::new("busy", true, false, true);
    r.read_the_list();
    // A reply is running on the deep thinker.
    r.warm.turn_began_for(Some("reasoner"));
    r.fake.runs.lock().unwrap().clear();
    *r.fake.free.lock().unwrap() = 3_800;
    assert!(r.warm.begin_for(Some("catcher")));
    r.until("refused", |w| {
        w.words_for(Some("catcher"))
            .is_some_and(|(t, _)| t.contains("is answering"))
    });
    let (text, _) = r.warm.words_for(Some("catcher")).unwrap();
    assert_eq!(
        text,
        "Claude is answering in another conversation with the deep thinker. Send your message \
         here when that reply is done, and the quick helper wakes."
    );
    assert!(
        r.fake.runs.lock().unwrap().is_empty(),
        "nothing was unloaded or loaded"
    );
    // The deep thinker's own page says nothing of it, and stays ready.
    assert!(matches!(r.warm.warmth(), Warmth::Ready { .. }));
    assert_ne!(r.warm.words_for(Some("reasoner")).unwrap().0, text);
    // The reply ends: the note goes, and the quick helper wakes on the next ask.
    r.warm.turn_ended_for(Some("reasoner"));
    assert!(!r
        .warm
        .words_for(Some("catcher"))
        .unwrap()
        .0
        .contains("is answering"));
    assert!(r.warm.begin_for(Some("catcher")));
    r.until(
        "swapped",
        |w| matches!(w.warmth(), Warmth::Ready { model } if model == QUICK),
    );
    let runs = r.fake.runs.lock().unwrap().clone();
    assert_eq!(
        runs.iter().filter(|a| a[0] == "unload").count(),
        1,
        "{runs:?}"
    );
    assert_eq!(
        runs.iter().filter(|a| a[0] == "load").count(),
        1,
        "{runs:?}"
    );
}

#[test]
fn a_send_for_the_other_model_while_it_works_fails_with_retry_words() {
    let mut r = Rig::new("send", true, false, true);
    r.read_the_list();
    r.warm.turn_began_for(Some("reasoner"));
    r.fake.runs.lock().unwrap().clear();
    *r.fake.free.lock().unwrap() = 3_800;
    let stop = AtomicBool::new(false);
    let got = r.warm.for_turn_for(
        Duration::from_secs(5),
        Some("c-quick"),
        Default::default(),
        &stop,
        &mut |_| {},
        Some("catcher"),
    );
    match got {
        Err(NotPrepared::Refused(Failure::OtherModelBusy { busy, wanted })) => {
            assert_eq!(
                (busy.as_str(), wanted.as_str()),
                ("deep thinker", "quick helper")
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(r.fake.runs.lock().unwrap().is_empty());
}

#[test]
fn a_send_gets_a_model_that_serves_its_role_and_swaps_when_idle() {
    let mut r = Rig::new("handout", true, false, true);
    r.read_the_list();
    // No room beside the loaded one: each switch is a swap.
    *r.fake.free.lock().unwrap() = 3_800;
    let stop = AtomicBool::new(false);
    let got = r
        .warm
        .for_turn_for(
            Duration::from_secs(5),
            Some("c-quick"),
            Default::default(),
            &stop,
            &mut |_| {},
            Some("catcher"),
        )
        .unwrap();
    assert_eq!(got.model, QUICK, "never the deep thinker's model");
    r.warm.turn_ended_for(Some("catcher"));
    // The first role is asked for by none and by name alike.
    let got = r
        .warm
        .for_turn_for(
            Duration::from_secs(5),
            Some("c-deep"),
            Default::default(),
            &stop,
            &mut |_| {},
            None,
        )
        .unwrap();
    assert_eq!(got.model, QWEN4);
    let loads = |r: &Rig| {
        r.fake
            .runs
            .lock()
            .unwrap()
            .iter()
            .filter(|a| a[0] == "load")
            .count()
    };
    assert_eq!(loads(&r), 3, "Qwen, the quick helper, Qwen");
}

#[test]
fn deleting_a_conversation_mid_turn_releases_the_role_it_was_counted_under() {
    let mut r = Rig::new("delete", true, false, true);
    r.read_the_list();
    let quick = r.new_draft();
    r.pick(&quick, QUICK_OPT);
    r.event(&quick, "wb-composer", "submit", json!("Quick one."));
    // The one conversation of the quick helper is working.
    r.app.count_local_turn(&quick);
    assert!(r.warm.busy_other("reasoner"), "the quick helper is working");
    // It is deleted mid-turn (the entry is gone before the turn is released).
    let out = r.call(
        "ui.child.action",
        json!({"panel": format!("{PANEL}.{quick}")}),
    );
    assert!(out.get("error").is_none(), "{out:?}");
    assert!(
        !r.warm.busy_other("reasoner"),
        "the count went with it: no deep-thinker swap is refused for a reply that is gone"
    );
}

#[test]
fn the_new_words_say_none_of_the_internal_words() {
    // The words of the shipped data too (what a page says is built from them).
    let shipped = LocalSpec::shipped();
    let words: Vec<String> = shipped
        .role
        .iter()
        .filter_map(|r| r.words.clone())
        .collect();
    assert!(words.len() >= 2, "the shipped roles carry words: {words:?}");
    let mut all = vec![
        keyroute::role_option(Some("deep thinker"), QWEN4),
        keyroute::switch_note(Some(SwitchTime {
            low_s: Some(15),
            typical_s: 25,
            max_s: Some(110),
            max_known_for_all: true,
        })),
        keyroute::switch_note(Some(SwitchTime {
            low_s: None,
            typical_s: 20,
            max_s: None,
            max_known_for_all: false,
        })),
        keyroute::switch_note(None),
        hideout_workbench::route_local::warm::words::busy("deep thinker", "quick helper"),
        hideout_workbench::page::failure_words_for(
            &Failure::OtherModelBusy {
                busy: "deep thinker".into(),
                wanted: "quick helper".into(),
            },
            "Claude",
            false,
        ),
    ];
    all.extend(words);
    for text in all {
        let low = text.to_lowercase();
        for banned in [
            "lm studio",
            "vram",
            "token",
            "role",
            "swap",
            "runtime",
            "module",
            "plugin",
            "grant",
            "provider",
            "runner",
            "vendor",
            "sdk",
            "acp",
            "hash",
            "thicket",
            "arbiter",
            "ledger",
        ] {
            assert!(!low.contains(banned), "{banned} in {text}");
        }
    }
    assert_eq!(
        keyroute::role_option(None, QWEN4),
        "This PC (qwen/qwen4-35b-a3b)",
        "a role with no words is the plain option"
    );
}

// ---- The pages, kept for the hub's render tests.

const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-roles.json";
const FOLDER: &str = r"C:\dev\fox-den";

fn contract_panel(tree: &Value) -> hideout_contract::panel::Panel {
    serde_json::from_value(
        json!({"id": "workbench", "slot": "page", "title": "Workbench", "icon": "chat",
               "tree": tree}),
    )
    .unwrap()
}

fn conversation(model: &str) -> hideout_workbench::conversation::Conversation {
    let mut c =
        hideout_workbench::conversation::Conversation::new(FOLDER.into(), "Claude", "default");
    c.model_name = Some(model.into());
    c
}

#[test]
fn the_pages_pass_the_contract_and_are_kept_for_the_hubs_render_tests() {
    use hideout_acp::model::{TurnEnd, Usage};
    use hideout_workbench::conversation::Phase;
    use hideout_workbench::service::conversation_tree;
    use hideout_workbench::transcript::{self, end_line, opened_line, prompt_line};
    let mut kept = serde_json::Map::new();
    let mut dens: Vec<String> = Vec::new();

    // No key, two models listed, the deep thinker awake.
    let mut r = Rig::new("v-two", true, false, true);
    dens.push(r.den.display().to_string());
    r.read_the_list();
    kept.insert("new_two_local".into(), r.app.draft_tree(None));

    // A key, the quick helper picked and awake.
    let mut r = Rig::new("v-two-key", true, true, true);
    dens.push(r.den.display().to_string());
    r.read_the_list();
    let id = r.new_draft();
    r.pick(&id, QUICK_OPT);
    r.until(
        "the quick helper",
        |w| matches!(w.warmth(), Warmth::Ready { model } if model == QUICK),
    );
    kept.insert("new_two_local_key".into(), r.draft(&id));

    // The quick helper just picked while the deep thinker is awake: the swap is a wake.
    let mut r = Rig::new("v-wake", true, false, true);
    dens.push(r.den.display().to_string());
    r.read_the_list();
    *r.fake.free.lock().unwrap() = 3_800;
    r.hold_loads(true);
    let id = r.new_draft();
    r.pick(&id, QUICK_OPT);
    r.until("the wake to begin", |w| w.warmth() == Warmth::Starting);
    kept.insert("new_quick_waking".into(), r.draft(&id));
    r.hold_loads(false);
    r.until("the quick helper", |w| {
        matches!(w.warmth(), Warmth::Ready { .. })
    });

    // Anthropic picked: no note, no line about this PC.
    let mut r = Rig::new("v-key", true, true, true);
    dens.push(r.den.display().to_string());
    r.read_the_list();
    let id = r.new_draft();
    r.pick(&id, ANTHROPIC);
    kept.insert("new_anthropic".into(), r.draft(&id));

    // A reply is running on the deep thinker; this page asks for the quick helper.
    let mut r = Rig::new("v-busy", true, false, true);
    dens.push(r.den.display().to_string());
    r.read_the_list();
    r.warm.turn_began_for(Some("reasoner"));
    *r.fake.free.lock().unwrap() = 3_800;
    let id = r.new_draft();
    r.pick(&id, QUICK_OPT);
    r.until("the refusal", |w| {
        w.words_for(Some("catcher"))
            .is_some_and(|(t, _)| t.contains("is answering"))
    });
    kept.insert("new_busy".into(), r.draft(&id));
    r.warm.turn_ended_for(Some("reasoner"));

    // The quick helper isn't listed: today's page.
    let mut r = Rig::new("v-missing", false, false, true);
    dens.push(r.den.display().to_string());
    r.read_the_list();
    kept.insert("new_quick_missing".into(), r.app.draft_tree(None));

    // A turn that failed because the other model was answering: Retry.
    let mut c = conversation(QUICK);
    c.send("Add a second line to hello.txt.");
    c.refused(Failure::OtherModelBusy {
        busy: "deep thinker".into(),
        wanted: "quick helper".into(),
    });
    kept.insert("conv_busy".into(), conversation_tree(&c));

    // A conversation on the quick helper: header, no Memory choice.
    let mut c = conversation(QUICK);
    c.phase = Phase::Ready;
    kept.insert("conv_quick_header".into(), conversation_tree(&c));

    // A reply, the context line at the quick helper's size.
    let mut c = conversation(QUICK);
    transcript::fold(
        &mut c,
        &[
            prompt_line("Add a second line to hello.txt."),
            opened_line("s1", "new", Some("default")),
            json!({"dir": "in", "kind": "update", "session": "s1", "update":
                {"sessionUpdate": "agent_message_chunk",
                 "content": {"type": "text", "text": "Done: hello.txt has a second line."}}}),
            end_line(&TurnEnd::Stopped("end_turn".into())),
        ],
    );
    c.phase = Phase::Ready;
    c.engine_live = true;
    c.thread.usage = Some(Usage {
        used: Some(9_800),
        size: Some(65_536),
        cost: None,
    });
    kept.insert("conv_quick_reply".into(), conversation_tree(&c));

    for (name, tree) in &kept {
        hideout_contract::panel::validate(&contract_panel(tree), &hideout_contract::panel::LIMITS)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
    }
    let v = json!({"reply": {"panel": "none", "text": ""}, "pages": kept});
    // The scratch folders are this run's: the pages keep one fixed folder.
    let escaped = |t: &str| {
        let q = serde_json::to_string(t).unwrap();
        q[1..q.len() - 1].to_string()
    };
    let mut raw = serde_json::to_string(&v).unwrap();
    for den in &dens {
        raw = raw.replace(&escaped(den), &escaped(FOLDER));
    }
    let v: Value = serde_json::from_str(&raw).unwrap();
    let text = serde_json::to_string_pretty(&v).unwrap() + "\n";
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(VECTORS);
    if std::env::var_os("HIDEOUT_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        on_disk.replace("\r\n", "\n") == text,
        "{} is not what the pages are now; run with HIDEOUT_BLESS=1 and review the diff",
        path.display()
    );
}

#[test]
fn the_header_names_the_engines_model_when_only_one_is_listed() {
    // One model listed: a new conversation is named as the page named it (the engine's name),
    // not by the id the server lists it under.
    let mut r = Rig::build("header", false, false, true, "Qwen four, the engine's name");
    r.read_the_list();
    let id = r.new_draft();
    r.event(&id, "wb-composer", "submit", json!("Hello."));
    let index = std::fs::read_to_string(r.dir.join("conversations.json")).unwrap();
    let v: Value = serde_json::from_str(&index).unwrap();
    let rows = v["conversations"]
        .as_array()
        .or_else(|| v.as_array())
        .unwrap();
    let row = rows.iter().find(|e| e["title"] == "Hello.").unwrap();
    assert_eq!(row["model"]["name"], "Qwen four, the engine's name");
}

#[test]
fn the_option_and_the_loaded_model_name_the_same_id() {
    // Two listed ids match the quick helper's pattern, the longer first in the server's list:
    // the choice names one, and the start loads that one.
    let mut r = Rig::new("twin", true, false, true);
    r.fake.twin.store(true, Ordering::SeqCst);
    r.read_the_list();
    let t = r.app.draft_tree(None);
    assert_eq!(options(&t), json!([DEEP, QUICK_OPT]));
    *r.fake.free.lock().unwrap() = 3_800;
    let stop = AtomicBool::new(false);
    let got = r
        .warm
        .for_turn_for(
            Duration::from_secs(5),
            Some("c-quick"),
            Default::default(),
            &stop,
            &mut |_| {},
            Some("catcher"),
        )
        .unwrap();
    assert_eq!(got.model, QUICK);
}

#[test]
fn the_last_role_is_read_once_and_again_after_a_save() {
    let mut r = Rig::new("cache", true, false, true);
    r.read_the_list();
    let first = r.new_draft();
    r.pick(&first, QUICK_OPT);
    let value = |r: &mut Rig| {
        let id = r.new_draft();
        find(&r.draft(&id), "wb-route").unwrap()["props"]["value"].clone()
    };
    assert_eq!(value(&mut r), QUICK_OPT);
    // The file changes behind the app's back: the pick it already read stands.
    let file = r.dir.join("workbench.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("catcher", "reasoner")).unwrap();
    assert_eq!(value(&mut r), QUICK_OPT, "read once");
    // A save of the settings reads it fresh.
    let id = r.new_draft();
    r.pick(&id, DEEP);
    assert_eq!(value(&mut r), DEEP);
}

#[test]
fn the_shipped_data_says_the_measured_range_for_both_models() {
    let spec = LocalSpec::shipped();
    let both: Vec<Offered> = spec
        .model
        .iter()
        .filter(|m| m.switch_s.is_some())
        .map(|m| offered(m.switch_min_s, m.switch_s, m.switch_max_s))
        .collect();
    assert_eq!(both.len(), 2, "Qwen 4 and Inkling carry a switch time");
    assert_eq!(
        said(&both),
        format!(
            "{HEAD} Switching usually takes 25 to 30\u{a0}seconds, up to about 2\u{a0}minutes."
        )
    );
}

#[test]
fn the_shipped_note_follows_the_models_the_server_lists() {
    use hideout_workbench::route_local::roles::Roles;
    use std::sync::{Arc, Mutex};
    let say = |ids: &[&str]| {
        let list = ids.iter().map(|i| (i.to_string(), None)).collect();
        let roles = Roles::new(
            Arc::new(LocalSpec::shipped()),
            Arc::new(Mutex::new(Some(list))),
        );
        said(&roles.offered())
    };
    // Qwen 4 and Inkling: both have every time, so the limit is promised.
    let pair = format!(
        "{HEAD} Switching usually takes 25 to 30\u{a0}seconds, up to about 2\u{a0}minutes."
    );
    assert_eq!(say(&["qwen/qwen4-35b-a3b", "inkling-2-mini"]), pair);
    // Gemma listed beside them is never the quick helper while Inkling is there (one model per
    // role, the first in the data), so the note does not change.
    assert_eq!(
        say(&["qwen/qwen4-35b-a3b", "inkling-2-mini", "gemma-4-12b-it-qat"]),
        pair
    );
    // Gemma alone as the quick helper has no switch time: no number is said.
    assert_eq!(say(&["qwen/qwen4-35b-a3b", "gemma-4-12b-it-qat"]), HEAD);
}
