//! G2a at the route: two local models, one at a time, against a recorded machine (no server, no
//! tool, no GPU, no lock file, no clock). The second model is a placeholder: the shipped data
//! lists one model per role until the second one is measured.
//!
//! What must hold:
//! - A start for a role walks only the models that serve it; none asked is the first role.
//! - A model that fits beside ours is loaded beside it; one that fits only once ours is given back
//!   swaps (one lock, our unload, the load); an unknown reading never fits.
//! - Only our own load is ever unloaded; another program's load of the other model is left as
//!   it is and the fit check decides.
//! - A conversation holding the other model keeps it: the start fails with `OtherModelBusy` and
//!   nothing is locked, closed, unloaded or loaded.
//! - A reload of a model that is gone while the other one is loaded never loads beside it: it
//!   swaps, or is refused while the other is working.

use std::cell::{Cell, RefCell};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use hideout_acp::model::Failure;
use hideout_workbench::route_local::{
    Held, LocalRoute, LocalSpec, Machine, Memory, NotPrepared, Prepared, Ran, Reload, Swap,
    RUNTIME_TOML,
};
use serde_json::{json, Value};

const QWEN4: &str = "qwen/qwen4-35b-a3b";
const QUICK: &str = "acme/quick-mini";
const GIB: u64 = 1024 * 1024 * 1024;

const MODELS: &str = r#"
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
switch_s = 20

[[model]]
roles = ["catcher"]
match = "*quick-mini*"
name = "acme/quick-mini"
everyday_context = 65536
vram_mib = 20000
switch_s = 20
"#;

struct Fake {
    models: RefCell<Vec<Value>>,
    free: Cell<Option<u64>>,
    log: RefCell<Vec<String>>,
}

impl Fake {
    fn new() -> Fake {
        Fake {
            models: RefCell::new(vec![
                json!({"key": QWEN4, "size_bytes": 21 * GIB, "loaded_instances": []}),
                json!({"key": QUICK, "size_bytes": 14 * GIB, "loaded_instances": []}),
            ]),
            free: Cell::new(Some(40_000)),
            log: RefCell::new(vec![]),
        }
    }

    fn note(&self, what: &str) {
        self.log.borrow_mut().push(what.to_string());
    }

    fn log(&self) -> Vec<String> {
        self.log.borrow().clone()
    }

    fn clear_log(&self) {
        self.log.borrow_mut().clear();
    }

    fn count(&self, word: &str) -> usize {
        self.log
            .borrow()
            .iter()
            .filter(|l| l.as_str() == word || l.starts_with(&format!("{word}:")))
            .count()
    }

    /// The instances of model `key`.
    fn instances(&self, key: &str) -> Vec<String> {
        self.models
            .borrow()
            .iter()
            .find(|m| m["key"] == key)
            .map(|m| {
                m["loaded_instances"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|i| i["id"].as_str().unwrap().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn other_loads(&self, key: &str, id: &str, ctx: u64) {
        let mut all = self.models.borrow_mut();
        let m = all.iter_mut().find(|m| m["key"] == key).unwrap();
        m["loaded_instances"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": id, "config": {"context_length": ctx}}));
    }
}

impl Machine for Fake {
    fn list(&self, _: Duration) -> Option<Value> {
        self.note("list");
        Some(json!({"models": self.models.borrow().clone()}))
    }

    fn tool_present(&self) -> bool {
        true
    }

    fn run_tool(&self, args: &[String], _: Duration) -> Ran {
        match args[0].as_str() {
            "load" => {
                let at = args.iter().position(|a| a == "--identifier").unwrap();
                let c = args.iter().position(|a| a == "--context-length").unwrap();
                self.note(&format!("load:{}:{}", args[1], args[c + 1]));
                let ctx: u64 = args[c + 1].parse().unwrap();
                let mut all = self.models.borrow_mut();
                let m = all
                    .iter_mut()
                    .find(|m| m["key"] == args[1].as_str())
                    .unwrap();
                m["loaded_instances"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"id": args[at + 1], "config": {"context_length": ctx}}));
                Ran::Exited(0)
            }
            "unload" => {
                self.note(&format!("unload:{}", args[1]));
                for m in self.models.borrow_mut().iter_mut() {
                    m["loaded_instances"]
                        .as_array_mut()
                        .unwrap()
                        .retain(|i| i["id"] != args[1].as_str());
                }
                Ran::Exited(0)
            }
            _ => Ran::Exited(0),
        }
    }

    fn free_vram_mib(&self) -> Option<u64> {
        self.note("free");
        self.free.get()
    }

    fn reserved_file(&self) -> bool {
        false
    }

    fn gaming(&self) -> bool {
        false
    }

    fn lock(&self, _: &str, _: Duration, _: &mut dyn FnMut()) -> Option<Held> {
        self.note("lock");
        Some(Held::new(()))
    }
}

fn route() -> LocalRoute {
    LocalRoute::new(LocalSpec::from_parts(RUNTIME_TOML, MODELS).unwrap())
}

fn no_stop() -> AtomicBool {
    AtomicBool::new(false)
}

fn start(
    r: &mut LocalRoute,
    m: &Fake,
    role: Option<&str>,
    busy: bool,
    close: &dyn Fn() -> bool,
) -> Result<Prepared, NotPrepared> {
    let b = move || busy;
    let sw = Swap {
        busy: &b,
        close_idle: close,
    };
    r.prepare_role(
        m,
        false,
        &no_stop(),
        &mut |_| {},
        Memory::Everyday,
        Some(&sw),
        role,
        Some(&sw),
    )
}

fn yes() -> bool {
    true
}

/// Qwen loaded by the route, with only 3,800 MiB left: the quick model can't sit beside it.
fn qwen_ours() -> (LocalRoute, Fake, Prepared) {
    let mut r = route();
    let m = Fake::new();
    let p = start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
    assert_eq!(p.model, QWEN4);
    m.clear_log();
    m.free.set(Some(3_800));
    (r, m, p)
}

fn busy_words(r: &Result<Prepared, NotPrepared>) -> Option<(String, String)> {
    match r {
        Err(NotPrepared::Refused(Failure::OtherModelBusy { busy, wanted })) => {
            Some((busy.clone(), wanted.clone()))
        }
        _ => None,
    }
}

#[test]
fn a_role_walks_only_its_models_and_none_asked_is_the_first_role() {
    for (role, want) in [
        (Some("catcher"), QUICK),
        (Some("reasoner"), QWEN4),
        (None, QWEN4),
        // An unknown role is the first role, never an error.
        (Some("who-knows"), QWEN4),
    ] {
        let mut r = route();
        let m = Fake::new();
        let p = start(&mut r, &m, role, false, &yes).unwrap();
        assert_eq!(p.model, want, "{role:?}");
    }
}

#[test]
fn a_model_that_fits_beside_ours_is_loaded_beside_it_with_no_unload() {
    let (mut r, m, _) = qwen_ours();
    m.free.set(Some(40_000));
    let p = start(&mut r, &m, Some("catcher"), false, &yes).unwrap();
    assert_eq!(p.model, QUICK);
    assert_eq!(m.count("unload"), 0, "{:?}", m.log());
    assert_eq!(m.instances(QWEN4).len(), 1);
}

#[test]
fn a_model_that_fits_only_once_ours_is_given_back_swaps_under_one_lock() {
    let (mut r, m, first) = qwen_ours();
    let closed = Cell::new(0);
    let close = || {
        closed.set(closed.get() + 1);
        true
    };
    let p = start(&mut r, &m, Some("catcher"), false, &close).unwrap();
    assert_eq!(p.model, QUICK);
    assert_eq!(closed.get(), 1, "the idle engines are closed first");
    let log = m.log();
    let at = |w: &str| log.iter().position(|l| l.starts_with(w)).unwrap();
    assert_eq!(m.count("lock"), 1, "one lock: {log:?}");
    assert!(
        at("lock") < at("unload") && at("unload") < at("load"),
        "{log:?}"
    );
    assert_eq!(log.iter().filter(|l| l.starts_with("unload")).count(), 1);
    assert!(m.instances(QWEN4).is_empty(), "ours is gone");
    assert_eq!(m.instances(QUICK), std::slice::from_ref(&p.api_id));
    assert_ne!(p.api_id, first.api_id);
    assert_eq!(r.ours().count(), 1, "only the new one is remembered");
}

#[test]
fn an_unknown_reading_is_never_fits_and_nothing_is_unloaded() {
    let (mut r, m, _) = qwen_ours();
    m.free.set(None);
    let got = start(&mut r, &m, Some("catcher"), false, &yes);
    assert!(
        got.is_err() || got.as_ref().unwrap().model != QUICK,
        "{got:?}"
    );
    assert_eq!(
        m.count("unload") + m.count("load") + m.count("lock"),
        0,
        "{:?}",
        m.log()
    );
    assert_eq!(m.instances(QWEN4).len(), 1);
}

#[test]
fn a_conversation_holding_the_other_model_refuses_with_nothing_taken() {
    let (mut r, m, _) = qwen_ours();
    let closed = Cell::new(0);
    let close = || {
        closed.set(closed.get() + 1);
        true
    };
    let got = start(&mut r, &m, Some("catcher"), true, &close);
    assert_eq!(
        busy_words(&got),
        Some(("deep thinker".into(), "quick helper".into())),
        "{got:?}"
    );
    assert_eq!(closed.get(), 0, "no idle engine is closed for it");
    assert_eq!(
        m.count("unload") + m.count("load") + m.count("lock"),
        0,
        "{:?}",
        m.log()
    );
    assert_eq!(m.instances(QWEN4).len(), 1, "the reply's model stays");
    // The same state with nothing holding it swaps.
    let p = start(&mut r, &m, Some("catcher"), false, &close).unwrap();
    assert_eq!(p.model, QUICK);
}

#[test]
fn another_programs_load_of_the_other_model_is_never_unloaded() {
    let mut r = route();
    let m = Fake::new();
    m.other_loads(QWEN4, "someone-else", 262_144);
    m.free.set(Some(3_800));
    let got = start(&mut r, &m, Some("catcher"), false, &yes);
    assert!(got.is_err(), "no room, and it is not ours to free: {got:?}");
    assert_eq!(
        m.count("unload") + m.count("load") + m.count("lock"),
        0,
        "{:?}",
        m.log()
    );
    assert_eq!(m.instances(QWEN4), ["someone-else"]);
}

#[test]
fn a_reload_of_a_gone_model_swaps_the_other_one_or_is_refused_while_it_works() {
    // Qwen was ours and is gone; the quick model took its place.
    let (mut r, m, qwen) = qwen_ours();
    let quick = start(&mut r, &m, Some("catcher"), false, &yes).unwrap();
    assert_eq!(quick.model, QUICK);
    m.free.set(Some(3_800));
    m.clear_log();
    let busy = || true;
    let idle = || false;
    let sw_busy = Swap {
        busy: &busy,
        close_idle: &yes,
    };
    let sw_idle = Swap {
        busy: &idle,
        close_idle: &yes,
    };
    let stop = no_stop();
    // Working: refused, nothing taken.
    let got = r.reload_across(&m, false, &stop, &qwen, &mut |_| {}, Some(&sw_busy));
    match got {
        Reload::Refused(NotPrepared::Refused(Failure::OtherModelBusy { .. })) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(
        m.count("unload") + m.count("load") + m.count("lock"),
        0,
        "{:?}",
        m.log()
    );
    // A reload that may not swap restarts the ordinary way.
    let got = r.reload_across(&m, false, &stop, &qwen, &mut |_| {}, None);
    assert!(matches!(got, Reload::Restart), "{got:?}");
    assert_eq!(m.count("load"), 0);
    // Idle: the quick model is given back and Qwen loaded again.
    let got = r.reload_across(&m, false, &stop, &qwen, &mut |_| {}, Some(&sw_idle));
    assert!(matches!(got, Reload::Reloaded), "{got:?}");
    assert!(m.instances(QUICK).is_empty());
    assert_eq!(m.instances(QWEN4).len(), 1);
}
