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
use std::sync::Arc;
use std::time::Duration;

use hideout_acp::model::Failure;
use hideout_workbench::route_local::{
    Held, LocalRoute, LocalSpec, Machine, Memory, NotPrepared, Prepared, Ran, Reload, Swap,
    RUNTIME_TOML,
};
use serde_json::{json, Value};

const QWEN4: &str = "qwen/qwen4-35b-a3b";
const QWEN38: &str = "qwen/qwen3.8-27b";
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
roles = ["reasoner"]
match = "*qwen3.8-27b*"
name = "qwen/qwen3.8-27b"
everyday_context = 32768
vram_mib = 5000

[[model]]
roles = ["catcher"]
match = "*quick-mini*"
name = "acme/quick-mini"
everyday_context = 65536
vram_mib = 20000
switch_s = 20
"#;

type Hook = Box<dyn Fn(&Fake)>;

struct Fake {
    models: RefCell<Vec<Value>>,
    free: Cell<Option<u64>>,
    log: RefCell<Vec<String>>,
    gaming: Cell<bool>,
    reserved_file: Cell<bool>,
    unload_ok: Cell<bool>,
    load_ok: Cell<bool>,
    /// Run when the event (a log word) happens, before its effect.
    hooks: RefCell<Vec<(String, Hook)>>,
}

impl Fake {
    fn new() -> Fake {
        Fake {
            models: RefCell::new(vec![
                json!({"key": QWEN4, "size_bytes": 21 * GIB, "loaded_instances": []}),
                json!({"key": QUICK, "size_bytes": 14 * GIB, "loaded_instances": []}),
                json!({"key": QWEN38, "size_bytes": 16 * GIB, "loaded_instances": []}),
            ]),
            free: Cell::new(Some(40_000)),
            log: RefCell::new(vec![]),
            gaming: Cell::new(false),
            reserved_file: Cell::new(false),
            unload_ok: Cell::new(true),
            load_ok: Cell::new(true),
            hooks: RefCell::new(vec![]),
        }
    }

    fn hook(&self, event: &str, f: impl Fn(&Fake) + 'static) {
        self.hooks.borrow_mut().push((event.into(), Box::new(f)));
    }

    fn note(&self, what: &str) {
        self.log.borrow_mut().push(what.to_string());
        for (e, f) in self.hooks.borrow().iter() {
            if what == e || what.starts_with(&format!("{e}:")) {
                f(self);
            }
        }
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
                if !self.load_ok.get() {
                    return Ran::Exited(1);
                }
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
                if !self.unload_ok.get() {
                    return Ran::Exited(1);
                }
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
        self.reserved_file.get()
    }

    fn gaming(&self) -> bool {
        self.gaming.get()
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

fn start_stop(
    r: &mut LocalRoute,
    m: &Fake,
    role: Option<&str>,
    stop: &AtomicBool,
) -> Result<Prepared, NotPrepared> {
    let b = || false;
    let sw = Swap {
        busy: &b,
        close_idle: &yes,
    };
    r.prepare_role(
        m,
        false,
        stop,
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
fn an_unknown_reading_swaps_never_loads_beside_and_never_says_missing() {
    let (mut r, m, _) = qwen_ours();
    m.free.set(None);
    let p = start(&mut r, &m, Some("catcher"), false, &yes).expect("the swap goes ahead");
    assert_eq!(p.model, QUICK);
    let log = m.log();
    let at = |w: &str| log.iter().position(|l| l.starts_with(w)).unwrap();
    assert!(
        at("unload") < at("load"),
        "ours is given back first: {log:?}"
    );
    assert_eq!(m.count("unload"), 1);
    assert_eq!(m.count("load"), 1);
    assert!(m.instances(QWEN4).is_empty());
    // With a model of ours loaded of the same role, an unknown reading loads nothing beside it.
    let mut r = route();
    let m = Fake::new();
    m.free.set(Some(8_000));
    let p = start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
    assert_eq!(
        p.model, QWEN38,
        "Qwen 4 doesn't fit, the fallback is loaded"
    );
    m.clear_log();
    m.free.set(None);
    let p = start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
    assert_eq!(p.model, QWEN38, "used as it is");
    assert_eq!(
        m.count("unload") + m.count("load") + m.count("lock"),
        0,
        "{:?}",
        m.log()
    );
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

/// Qwen 3.8 of ours loaded (the fallback, Qwen 4 didn't fit), with a reply of the same role
/// counted: nothing about the deep thinker's own models may unload it.
fn qwen38_ours() -> (LocalRoute, Fake, Prepared) {
    let mut r = route();
    let m = Fake::new();
    m.free.set(Some(40_000));
    let first = start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
    assert_eq!(first.model, QWEN4);
    // Qwen 4 went (spun down), then the fallback was loaded while the GPU was busy.
    let id = m.instances(QWEN4)[0].clone();
    m.run_tool(&["unload".into(), id], Duration::from_secs(1));
    m.free.set(Some(8_000));
    let p = start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
    assert_eq!(p.model, QWEN38);
    m.clear_log();
    m.free.set(Some(20_000));
    (r, m, first)
}

#[test]
fn a_model_of_the_same_role_is_never_swapped_out_by_a_start_or_a_reload() {
    let (mut r, m, qwen4) = qwen38_ours();
    // A start for the same role uses what is loaded; the reply on it is not touched.
    let busy_other_role_only = false;
    let p = start(&mut r, &m, Some("reasoner"), busy_other_role_only, &yes).unwrap();
    assert_eq!(p.model, QWEN38);
    assert_eq!(
        m.count("unload") + m.count("load") + m.count("lock"),
        0,
        "{:?}",
        m.log()
    );
    // A reload of Qwen 4's engine: it doesn't fit beside, and it is not this one's to swap.
    let b = || false;
    let sw = Swap {
        busy: &b,
        close_idle: &yes,
    };
    let stop = no_stop();
    let got = r.reload_across(&m, false, &stop, &qwen4, &mut |_| {}, Some(&sw));
    assert!(matches!(got, Reload::Restart), "{got:?}");
    assert_eq!(
        m.count("unload") + m.count("load") + m.count("lock"),
        0,
        "{:?}",
        m.log()
    );
    assert_eq!(m.instances(QWEN38).len(), 1);
}

#[test]
fn without_a_way_to_tell_what_holds_the_other_model_nothing_is_swapped() {
    let (mut r, m, _) = qwen_ours();
    let got = r.prepare_role(
        &m,
        false,
        &no_stop(),
        &mut |_| {},
        Memory::Everyday,
        None,
        Some("catcher"),
        None,
    );
    assert!(got.is_err(), "{got:?}");
    assert_eq!(
        m.count("unload") + m.count("load") + m.count("lock"),
        0,
        "{:?}",
        m.log()
    );
}

#[test]
fn gaming_and_the_reservation_stop_a_swap_at_each_check_point() {
    // (event the condition begins at, what is left after)
    for (when, unloads, loads) in [
        ("list", 0, 0),   // before anything
        ("lock", 0, 0),   // after the lock was had
        ("unload", 1, 0), // between the unload and the load
    ] {
        for gaming in [true, false] {
            let (mut r, m, _) = qwen_ours();
            let on = move |m: &Fake| {
                if gaming {
                    m.gaming.set(true);
                } else {
                    m.reserved_file.set(true);
                }
            };
            m.hook(when, on);
            let got = start(&mut r, &m, Some("catcher"), false, &yes);
            let want = if gaming {
                Failure::Gaming
            } else {
                Failure::GpuReserved {
                    during_reply: false,
                }
            };
            match got {
                Err(NotPrepared::Refused(f)) => assert_eq!(f, want, "{when} {gaming}"),
                other => panic!("{when} {gaming}: {other:?}"),
            }
            assert_eq!(m.count("unload"), unloads, "{when} {gaming}: {:?}", m.log());
            assert_eq!(m.count("load"), loads, "{when} {gaming}: {:?}", m.log());
        }
    }
}

#[test]
fn stop_ends_a_swap_before_the_unload_but_never_between_the_unload_and_the_load() {
    let (mut r, m, _) = qwen_ours();
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    m.hook("lock", move |_| {
        s.store(true, std::sync::atomic::Ordering::SeqCst)
    });
    let got = start_stop(&mut r, &m, Some("catcher"), &stop);
    assert!(matches!(got, Err(NotPrepared::Stopped)), "{got:?}");
    assert_eq!(m.count("unload") + m.count("load"), 0, "{:?}", m.log());
    // Stop pressed as the unload runs: the load still follows, the card is never left empty.
    let (mut r, m, _) = qwen_ours();
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    m.hook("unload", move |_| {
        s.store(true, std::sync::atomic::Ordering::SeqCst)
    });
    let got = start_stop(&mut r, &m, Some("catcher"), &stop);
    assert_eq!(got.unwrap().model, QUICK);
    assert_eq!((m.count("unload"), m.count("load")), (1, 1));
}

#[test]
fn a_failed_unload_means_no_load_and_a_failed_load_is_tried_once() {
    let (mut r, m, _) = qwen_ours();
    m.unload_ok.set(false);
    let got = start(&mut r, &m, Some("catcher"), false, &yes);
    assert!(
        matches!(got, Err(NotPrepared::Refused(Failure::LoadFailed { .. }))),
        "{got:?}"
    );
    assert_eq!((m.count("unload"), m.count("load")), (1, 0));
    assert_eq!(m.instances(QWEN4).len(), 1, "Qwen stays as it was");
    assert_eq!(r.ours().count(), 1, "and stays in the record");
    // The unload works but the load fails: one load asked for, an error, nothing kept.
    let (mut r, m, _) = qwen_ours();
    m.load_ok.set(false);
    let got = start(&mut r, &m, Some("catcher"), false, &yes);
    assert!(got.is_err(), "{got:?}");
    assert_eq!((m.count("unload"), m.count("load")), (1, 1));
    assert!(m.instances(QUICK).is_empty());
}

#[test]
fn swapping_back_and_the_idle_end_unload_only_our_instance_of_whichever_is_loaded() {
    let (mut r, m, _) = qwen_ours();
    let quick = start(&mut r, &m, Some("catcher"), false, &yes).unwrap();
    assert_eq!(quick.model, QUICK);
    m.free.set(Some(3_800));
    let back = start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
    assert_eq!(back.model, QWEN4);
    assert!(m.instances(QUICK).is_empty());
    assert_eq!(m.instances(QWEN4), std::slice::from_ref(&back.api_id));
    assert_eq!(r.ours().count(), 1);
    // Another program's instance of the other model is not ours: the idle end leaves it.
    m.other_loads(QUICK, "someone-else", 65_536);
    assert!(r.release(&m));
    assert!(m.instances(QWEN4).is_empty());
    assert_eq!(m.instances(QUICK), ["someone-else"]);
    assert_eq!(r.ours().count(), 0);
}

// ---- G2b: the shipped quick helper (Inkling 2 Mini, measured) ----

const INKLING: &str = "inkling-2-mini@q4_k_xl";

/// The shipped data against a machine that lists the real Qwen 4 and Inkling files.
fn shipped() -> (LocalRoute, Fake) {
    let m = Fake::new();
    *m.models.borrow_mut() = vec![
        json!({"key": QWEN4, "size_bytes": 32_036_540_704u64, "loaded_instances": []}),
        json!({"key": INKLING, "size_bytes": 18_902_809_248u64, "loaded_instances": []}),
    ];
    (LocalRoute::new(LocalSpec::shipped()), m)
}

#[test]
fn qwen_swaps_to_inkling_at_its_swap_in_size_under_one_lock() {
    let (mut r, m) = shipped();
    let q = start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
    assert_eq!(q.model, QWEN4);
    m.clear_log();
    m.free.set(Some(3_800));
    let p = start(&mut r, &m, Some("catcher"), false, &yes).expect("swaps");
    assert_eq!(p.model, INKLING);
    let log = m.log();
    let at = |w: &str| log.iter().position(|l| l.starts_with(w)).unwrap();
    assert_eq!(m.count("lock"), 1, "{log:?}");
    assert!(at("unload") < at("load"), "{log:?}");
    assert_eq!(m.count("load"), 1);
    assert_eq!(m.count(&format!("load:{INKLING}:262144")), 1, "{log:?}");
    assert!(m.instances(QWEN4).is_empty());
}

#[test]
fn inkling_with_an_unknown_reading_swaps_and_is_never_loaded_beside() {
    let (mut r, m) = shipped();
    start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
    m.clear_log();
    m.free.set(None);
    let p = start(&mut r, &m, Some("catcher"), false, &yes).expect("swaps");
    assert_eq!(p.model, INKLING);
    assert_eq!(
        (m.count("unload"), m.count("load")),
        (1, 1),
        "{:?}",
        m.log()
    );
}

#[test]
fn the_top_size_is_never_loaded_beside_another_model_even_if_it_looks_free() {
    let (mut r, m) = shipped();
    start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
    m.clear_log();
    // A reading big enough for every size beside Qwen: the swap-in size is still not used.
    m.free.set(Some(90_000));
    let p = start(&mut r, &m, Some("catcher"), false, &yes).unwrap();
    assert_eq!(p.model, INKLING);
    assert_eq!(m.count("unload"), 0);
    assert_eq!(
        m.count(&format!("load:{INKLING}:131072")),
        1,
        "{:?}",
        m.log()
    );
    assert_eq!(m.count(&format!("load:{INKLING}:262144")), 0);
}

#[test]
fn inkling_with_too_little_free_and_nothing_to_swap_does_not_fit() {
    let (mut r, m) = shipped();
    m.free.set(Some(10_000));
    let got = start(&mut r, &m, Some("catcher"), false, &yes);
    assert!(
        matches!(got, Err(NotPrepared::Refused(Failure::NoFit { .. }))),
        "{:?}",
        got.err()
    );
    assert_eq!(m.count("load"), 0);
}

/// The shipped gemma entry against Qwen 4 loaded; `free` is what the card reports beside Qwen.
fn gemma_after_qwen(free: u64) -> (String, usize, usize) {
    const GEMMA: &str = "gemma-4-12b-it-qat";
    let m = Fake::new();
    *m.models.borrow_mut() = vec![
        json!({"key": QWEN4, "size_bytes": 32_036_540_704u64, "loaded_instances": []}),
        json!({"key": GEMMA, "size_bytes": 7_150_994_912u64, "loaded_instances": []}),
    ];
    let mut r = LocalRoute::new(LocalSpec::shipped());
    start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
    m.clear_log();
    m.free.set(Some(free));
    let p = start(&mut r, &m, Some("catcher"), false, &yes).expect("starts");
    assert_eq!(p.model, GEMMA);
    (
        p.model,
        m.count("unload"),
        m.count(&format!("load:{GEMMA}:32768")),
    )
}

#[test]
fn gemma_loads_beside_qwen_when_the_free_reading_holds_its_measured_need() {
    // Its own measured need is 9577 MiB: with that much free it loads beside, nothing unloaded.
    assert_eq!(gemma_after_qwen(9_577).1, 0);
    assert_eq!(gemma_after_qwen(9_577).2, 1);
}

/// The shipped data with Qwen 4 at the size the pair with gemma was measured at (32768): the
/// shipped Qwen entry starts at 262144, a size no pair was measured at. `models` is the quick
/// helper's listing.
fn qwen_at_pair_size(models: Vec<Value>) -> (LocalRoute, Fake) {
    let mut spec = LocalSpec::shipped();
    let q = spec.model.iter_mut().find(|m| m.name == QWEN4).unwrap();
    q.everyday_context = 32_768;
    q.vram_mib = Some(21_761);
    q.vram_mib_at.clear();
    q.mib_measured = true;
    let m = Fake::new();
    *m.models.borrow_mut() = models;
    let mut r = LocalRoute::new(spec);
    let p = start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
    assert_eq!(p.model, QWEN4);
    m.clear_log();
    (r, m)
}

fn gemma_models() -> Vec<Value> {
    vec![
        json!({"key": QWEN4, "size_bytes": 32_036_540_704u64, "loaded_instances": []}),
        json!({"key": "gemma-4-12b-it-qat", "size_bytes": 7_150_994_912u64, "loaded_instances": []}),
    ]
}

/// What a start for the quick helper does with `free` showing beside Qwen: (unloads, loads beside).
fn gemma_beside_qwen(free: Option<u64>) -> (usize, usize) {
    let (mut r, m) = qwen_at_pair_size(gemma_models());
    m.free.set(free);
    let p = start(&mut r, &m, Some("catcher"), false, &yes).expect("starts");
    assert_eq!(p.model, "gemma-4-12b-it-qat");
    (m.count("unload"), m.count("load:gemma-4-12b-it-qat:32768"))
}

#[test]
fn a_pair_measured_together_loads_beside_on_the_pair_total_not_the_alone_reading() {
    // The pair measured 29684 MiB together with Qwen alone at 21761, so it needs 7923 MiB free
    // beside Qwen, not the 9577 gemma needs alone: 9247 free loads beside, nothing unloaded.
    assert_eq!(gemma_beside_qwen(Some(9_247)), (0, 1));
    assert_eq!(gemma_beside_qwen(Some(7_923)), (0, 1));
    // One MiB short of the measured pair: Qwen is swapped out.
    assert_eq!(gemma_beside_qwen(Some(7_922)), (1, 1));
}

#[test]
fn a_pair_with_no_free_reading_never_fits_beside() {
    // Unknown is never 0 and never "fits": the pair is not loaded beside, Qwen is given back.
    assert_eq!(gemma_beside_qwen(None), (1, 1));
}

#[test]
fn a_pair_row_not_marked_measured_never_fits() {
    let spec = LocalSpec::shipped();
    let gemma = spec.model.iter().find(|m| m.name == GEMMA).unwrap();
    let mut p = gemma.pair[0].clone();
    assert!(
        !p.spills,
        "a row that doesn't spill, so only the reading is tested"
    );
    assert!(p.admits(Some(99_999)));
    p.mib_measured = false;
    assert!(!p.admits(Some(99_999)));
}

#[test]
fn a_pair_measured_to_spill_is_never_loaded_beside_however_much_is_free() {
    // Inkling beside Qwen 4 at 65536 fit the card (29638 MiB) and spilled; the row says so.
    let spec = LocalSpec::shipped();
    let ink = spec
        .model
        .iter()
        .find(|m| m.name == "inkling-2-mini")
        .unwrap();
    let qwen = spec.model.iter().find(|m| m.name == QWEN4).unwrap();
    let p = spec
        .pair_between(ink, 65_536, qwen, 65_536)
        .expect("measured");
    assert!(p.spills && p.mib_measured);
    assert!(!p.admits(Some(99_999)));
    // The same row read from Qwen's side: it is written once, on Inkling's entry.
    assert!(spec
        .pair_between(qwen, 65_536, ink, 65_536)
        .is_some_and(|p| p.spills));
}

#[test]
fn a_spilling_pair_is_swapped_never_loaded_beside_in_a_start() {
    // Qwen 4 at 32768; Inkling's 32768 beside it (20193 alone) would fit 21000 free by the alone
    // rule, but that pair was measured to spill: Qwen is given back and Inkling loaded after it.
    let mut spec = LocalSpec::shipped();
    let q = spec.model.iter_mut().find(|m| m.name == QWEN4).unwrap();
    q.everyday_context = 32_768;
    q.vram_mib = Some(22_462);
    q.vram_mib_at.clear();
    q.mib_measured = true;
    let m = Fake::new();
    *m.models.borrow_mut() = vec![
        json!({"key": QWEN4, "size_bytes": 32_036_540_704u64, "loaded_instances": []}),
        json!({"key": INKLING, "size_bytes": 20 * GIB, "loaded_instances": []}),
    ];
    let mut r = LocalRoute::new(spec);
    start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
    m.clear_log();
    m.free.set(Some(21_000));
    start(&mut r, &m, Some("catcher"), false, &yes).unwrap();
    assert_eq!(
        m.count(&format!("load:{INKLING}:32768")),
        0,
        "{:?}",
        m.log()
    );
    assert_eq!(m.count("unload"), 1, "Qwen was given back: {:?}", m.log());
    assert_eq!(m.count(&format!("load:{INKLING}")), 1, "{:?}", m.log());
}

const GEMMA: &str = "gemma-4-12b-it-qat";

/// The shipped data with Qwen 4 and gemma each at the sizes given, their readings set to match,
/// and (`odd`) one more row for gemma at 32768 with Qwen at 65536 (31000 MiB together, Qwen alone
/// 22309): a row whose two sizes differ, so a swapped pair of sizes is told from the right one.
fn pair_world(q_ctx: u64, g_ctx: u64, odd: bool, gemma_measured: bool) -> (LocalRoute, Fake) {
    let mut spec = LocalSpec::shipped();
    for m in spec.model.iter_mut() {
        let (ctx, at) = match m.name.as_str() {
            QWEN4 => (q_ctx, [(32_768u64, 21_761u64), (65_536, 22_309)]),
            GEMMA => (g_ctx, [(32_768, 9_577), (65_536, 10_121)]),
            _ => continue,
        };
        m.everyday_context = ctx;
        m.vram_mib = at.iter().find(|(c, _)| *c == ctx).map(|(_, v)| *v);
        m.vram_mib_at = at.iter().map(|(c, v)| (c.to_string(), *v)).collect();
        m.mib_measured = m.name != GEMMA || gemma_measured;
        if odd && m.name == GEMMA {
            let mut p = m.pair[0].clone();
            (p.context, p.with_context, p.mib, p.with_mib) = (32_768, 65_536, 31_000, 22_309);
            m.pair.push(p);
        }
    }
    let m = Fake::new();
    *m.models.borrow_mut() = gemma_models();
    (LocalRoute::new(spec), m)
}

#[test]
fn the_pair_row_is_used_only_at_exactly_its_two_sizes_in_both_orders() {
    // Qwen at 65536 resident, gemma at 32768: the odd row (gemma 32768, Qwen 65536) needs 8691.
    for (free, unloads) in [(8_691, 0), (8_690, 1)] {
        let (mut r, m) = pair_world(65_536, 32_768, true, true);
        start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
        m.clear_log();
        m.free.set(Some(free));
        start(&mut r, &m, Some("catcher"), false, &yes).unwrap();
        assert_eq!(m.count("unload"), unloads, "free {free}: {:?}", m.log());
    }
    // The shipped 32768/32768 row is not the answer for Qwen at 65536: 7923 free swaps.
    let (mut r, m) = pair_world(65_536, 32_768, false, true);
    start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
    m.clear_log();
    m.free.set(Some(7_923));
    start(&mut r, &m, Some("catcher"), false, &yes).unwrap();
    assert_eq!(m.count("unload"), 1, "{:?}", m.log());
    // Qwen at 32768, gemma tried at 65536 first: that order (gemma 65536, Qwen 32768) was never
    // measured, so the odd row (gemma 32768, Qwen 65536) must not answer for it, whatever the
    // free reading: gemma comes beside at 32768 by the shipped row instead.
    let (mut r, m) = pair_world(32_768, 65_536, true, true);
    start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
    m.clear_log();
    m.free.set(Some(8_691));
    start(&mut r, &m, Some("catcher"), false, &yes).unwrap();
    assert_eq!(m.count(&format!("load:{GEMMA}:65536")), 0, "{:?}", m.log());
    assert_eq!(m.count(&format!("load:{GEMMA}:32768")), 1, "{:?}", m.log());
    assert_eq!(m.count("unload"), 0);
    // 65536 beside 65536 (29814 together, Qwen alone 22309): 7505 loads, 7504 swaps.
    for (free, unloads) in [(7_505, 0), (7_504, 1)] {
        let (mut r, m) = pair_world(65_536, 65_536, false, true);
        start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
        m.clear_log();
        m.free.set(Some(free));
        start(&mut r, &m, Some("catcher"), false, &yes).unwrap();
        assert_eq!(m.count("unload"), unloads, "free {free}: {:?}", m.log());
    }
}

/// Gemma first (at 32768), then a start for Qwen 4 at 65536 beside it: the row is gemma's, read
/// from Qwen's side. 31000 together, gemma alone 9577: 21423 free.
fn qwen_beside_gemma(free: u64, gemma_measured: bool) -> (usize, usize) {
    let (mut r, m) = pair_world(65_536, 32_768, true, gemma_measured);
    start(&mut r, &m, Some("catcher"), false, &yes).unwrap();
    m.clear_log();
    m.free.set(Some(free));
    let p = start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
    assert_eq!(p.model, QWEN4);
    // (gemma unloads, Qwen loaded at 65536 beside it): a smaller size may still fit by its own row.
    (m.count("unload"), m.count(&format!("load:{QWEN4}:65536")))
}

#[test]
fn a_row_on_the_resident_models_entry_decides_from_the_other_side_too() {
    // The odd row needs 21423 free beside gemma at 32768 for Qwen at 65536.
    assert_eq!(qwen_beside_gemma(21_423, true), (0, 1));
    // One short: not at 65536 (the shipped 32768 row may still fit a smaller Qwen beside).
    assert_eq!(qwen_beside_gemma(21_422, true).1, 0);
    // The resident's own alone reading is not a measurement: the row never admits, so the
    // alone rule (22309) refuses 21423 and gemma is given back.
    assert_eq!(qwen_beside_gemma(21_423, false), (1, 1));
}
/// Qwen at 32768 and gemma started beside it, then gemma goes (spun down) and its engine reloads
/// with `free` showing: (Qwen unloads, gemma loaded again).
fn gemma_reload(free: Option<u64>) -> (usize, usize) {
    let (mut r, m) = qwen_at_pair_size(gemma_models());
    let g = start(&mut r, &m, Some("catcher"), false, &yes).unwrap();
    assert_eq!(g.model, GEMMA);
    let id = m.instances(GEMMA)[0].clone();
    m.run_tool(&["unload".into(), id], Duration::from_secs(1));
    m.clear_log();
    m.free.set(free);
    let b = || false;
    let sw = Swap {
        busy: &b,
        close_idle: &yes,
    };
    let got = r.reload_across(&m, false, &no_stop(), &g, &mut |_| {}, Some(&sw));
    assert!(matches!(got, Reload::Reloaded), "{got:?}");
    (m.count("unload"), m.count(&format!("load:{GEMMA}")))
}

#[test]
fn a_reload_beside_qwen_uses_the_measured_pair_too() {
    assert_eq!(gemma_reload(Some(7_923)), (0, 1));
    assert_eq!(gemma_reload(Some(7_922)), (1, 1));
    // No reading: Qwen is given back, never a load beside.
    assert_eq!(gemma_reload(None), (1, 1));
}

/// (#1845) Qwen 4 at `q_ctx` and gemma at 32768 from the shipped data, with the readings set (Qwen
/// alone `q_mib` at `q_ctx`, `q_measured` or not) and one pair row for gemma at 32768 beside Qwen
/// at `q_ctx` (`pair_mib` together, `pair_measured`).
fn big_pair_world(
    q_ctx: u64,
    q_mib: u64,
    q_measured: bool,
    pair_mib: u64,
    pair_measured: bool,
) -> (LocalRoute, Fake) {
    let mut spec = LocalSpec::shipped();
    for m in spec.model.iter_mut() {
        match m.name.as_str() {
            QWEN4 => {
                m.everyday_context = q_ctx;
                m.vram_mib = Some(q_mib);
                m.vram_mib_at = [(q_ctx.to_string(), q_mib)].into_iter().collect();
                m.mib_measured = q_measured;
                m.pair.clear();
            }
            GEMMA => {
                m.pair.clear();
                let mut p = LocalSpec::shipped()
                    .model
                    .iter()
                    .find(|x| x.name == GEMMA)
                    .unwrap()
                    .pair[0]
                    .clone();
                (p.context, p.with_context, p.mib, p.with_mib) = (32_768, q_ctx, pair_mib, q_mib);
                p.mib_measured = pair_measured;
                m.pair.push(p);
            }
            _ => {}
        }
    }
    let m = Fake::new();
    *m.models.borrow_mut() = gemma_models();
    (LocalRoute::new(spec), m)
}

/// Unloads when a start for gemma has `free` showing beside Qwen (resident at `q_ctx`).
fn big_pair_unloads(world: (LocalRoute, Fake), free: Option<u64>) -> usize {
    let (mut r, m) = world;
    start(&mut r, &m, Some("reasoner"), false, &yes).unwrap();
    m.clear_log();
    m.free.set(free);
    start(&mut r, &m, Some("catcher"), false, &yes).unwrap();
    m.count("unload")
}

#[test]
fn a_pair_measured_at_the_long_size_is_decided_from_its_own_numbers() {
    // Qwen alone 28200 at 262144, gemma beside it 37000 together: needs 8800 free.
    for (free, unloads) in [(8_800, 0), (8_799, 1), (9_577, 0)] {
        let w = big_pair_world(262_144, 28_200, true, 37_000, true);
        assert_eq!(big_pair_unloads(w, Some(free)), unloads, "free {free}");
    }
    // A pair needing less than gemma alone: 9247 loads beside although 9577 is not free.
    let w = big_pair_world(262_144, 28_200, true, 37_000, true);
    assert_eq!(big_pair_unloads(w, Some(9_247)), 0);
}
