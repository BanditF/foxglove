//! The local route (plan A3 S2) against a recorded machine: no server, no tool, no GPU, no lock
//! file and no clock are touched; every wait is what the route asked for, never slept.
//!
//! What must hold:
//! - Nothing starts while the GPU is set aside for a game (the fact or the file): no read, no run.
//! - The shared server is never started or stopped from here (Hub, option c; #1762): when
//!   nothing answers, Send is refused with what to do in it. The tool never runs for a read.
//! - The first model on this PC that fits is loaded under the GPU lock with the TTL, the full
//!   context and its GPU share; one already loaded is used as it is; the fallback says why.
//! - An unknown free-memory reading counts as fitting and is never said as a number.
//! - A held lock refuses after the wait the data gives (120 s), said once as waiting.
//! - Only a model loaded here is unloaded, and only while the server answers.
//! - The engine's variables carry the model and its context, the route's address is the only
//!   base address, and a parent's key never passes.

use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use hideout_acp::model::Failure;
use hideout_acp::{ChildEnv, Lifecycle};
use hideout_workbench::page::failure_words;
use hideout_workbench::route_local::{
    during_reservation, step_words, Held, LocalRoute, LocalSpec, Machine, NotPrepared, Ran,
    Readiness, Step,
};
use serde_json::{json, Value};

const QWEN4: &str = "qwen/qwen4-35b-a3b";
const QWEN38: &str = "qwen/qwen3.8-27b";
const GIB: u64 = 1024 * 1024 * 1024;

/// A machine that records what the route asks of it.
struct Fake {
    up: Cell<bool>,
    models: RefCell<Vec<Value>>,
    tool: bool,
    free: Option<u64>,
    reserved_file: Cell<bool>,
    lock_held: bool,
    /// Thicket sets the GPU aside while this waits for the lock.
    reserves_while_waiting: bool,
    load: Ran,
    /// The context the server really loads with, when it says one.
    loaded_with: Option<u64>,
    /// An instance of someone else's, with this context, listed before ours after a load.
    other_first: Option<u64>,
    runs: RefCell<Vec<(Vec<String>, Duration)>>,
    lists: Cell<usize>,
    locks: RefCell<Vec<(String, Duration)>>,
    free_reads: Cell<usize>,
}

impl Fake {
    fn new() -> Fake {
        Fake {
            up: Cell::new(true),
            models: RefCell::new(vec![model(QWEN4, 21, false), model(QWEN38, 17, false)]),
            tool: true,
            free: Some(30_000),
            reserved_file: Cell::new(false),
            lock_held: false,
            reserves_while_waiting: false,
            load: Ran::Exited(0),
            loaded_with: Some(262_144),
            other_first: None,
            runs: RefCell::new(vec![]),
            lists: Cell::new(0),
            locks: RefCell::new(vec![]),
            free_reads: Cell::new(0),
        }
    }

    fn runs(&self) -> Vec<Vec<String>> {
        self.runs.borrow().iter().map(|r| r.0.clone()).collect()
    }

    fn set_loaded(&self, id: &str, ctx: Option<u64>) {
        self.set_loaded_as(id, id, ctx)
    }

    /// `id` loaded as the instance `instance` (an identifier given at load).
    fn set_loaded_as(&self, id: &str, instance: &str, ctx: Option<u64>) {
        for m in self.models.borrow_mut().iter_mut() {
            if m["key"] == id {
                let inst = match ctx {
                    Some(c) => json!({"id": instance, "config": {"context_length": c}}),
                    None => json!({"id": instance}),
                };
                m["loaded_instances"] = json!([inst]);
            }
        }
    }

    fn is_loaded(&self, id: &str) -> bool {
        self.models.borrow().iter().any(|m| {
            m["key"] == id
                && m["loaded_instances"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty())
        })
    }
}

fn model(id: &str, gib: u64, loaded: bool) -> Value {
    let inst = if loaded {
        json!([{"id": id, "config": {"context_length": 8192}}])
    } else {
        json!([])
    };
    json!({"key": id, "size_bytes": gib * GIB, "loaded_instances": inst})
}

impl Machine for Fake {
    fn list(&self, _limit: Duration) -> Option<Value> {
        self.lists.set(self.lists.get() + 1);
        self.up
            .get()
            .then(|| json!({"models": self.models.borrow().clone()}))
    }

    fn tool_present(&self) -> bool {
        self.tool
    }

    fn run_tool(&self, args: &[String], limit: Duration) -> Ran {
        self.runs.borrow_mut().push((args.to_vec(), limit));
        match args.first().map(String::as_str) {
            Some("load") => {
                if self.load == Ran::Exited(0) {
                    let at = args.iter().position(|a| a == "--identifier").unwrap();
                    self.set_loaded_as(&args[1], &args[at + 1], self.loaded_with);
                    if let Some(c) = self.other_first {
                        for m in self.models.borrow_mut().iter_mut() {
                            if m["key"] == args[1].as_str() {
                                let a = m["loaded_instances"].as_array_mut().unwrap();
                                a.insert(
                                    0,
                                    json!({"id": "someone-else", "config": {"context_length": c}}),
                                );
                            }
                        }
                    }
                }
                self.load
            }
            Some("unload") => {
                for m in self.models.borrow_mut().iter_mut() {
                    if let Some(a) = m["loaded_instances"].as_array_mut() {
                        a.retain(|i| i["id"] != args[1].as_str());
                    }
                }
                Ran::Exited(0)
            }
            _ => Ran::Exited(0),
        }
    }

    fn free_vram_mib(&self) -> Option<u64> {
        self.free_reads.set(self.free_reads.get() + 1);
        self.free
    }

    fn reserved_file(&self) -> bool {
        self.reserved_file.get()
    }

    fn lock(&self, purpose: &str, wait: Duration, waiting: &mut dyn FnMut()) -> Option<Held> {
        self.locks.borrow_mut().push((purpose.to_string(), wait));
        if self.reserves_while_waiting {
            waiting();
            self.reserved_file.set(true);
            return Some(Held::new(()));
        }
        if self.lock_held {
            waiting();
            return None;
        }
        Some(Held::new(()))
    }
}

fn route() -> LocalRoute {
    LocalRoute::new(LocalSpec::shipped())
}

fn prepare(
    r: &mut LocalRoute,
    m: &Fake,
) -> (
    Result<hideout_workbench::route_local::Prepared, Failure>,
    Vec<Step>,
) {
    let mut steps = vec![];
    let out = r
        .prepare(m, false, &AtomicBool::new(false), &mut |s| steps.push(s))
        .map_err(|e| match e {
            NotPrepared::Refused(f) => f,
            NotPrepared::Stopped => panic!("stopped"),
        });
    (out, steps)
}

fn words(f: &Failure) -> String {
    failure_words(f, "Claude")
}

#[test]
fn a_reservation_refuses_before_anything_starts() {
    for (fact, file) in [(true, false), (false, true)] {
        let m = Fake::new();
        m.up.set(false);
        m.reserved_file.set(file);
        let mut r = route();
        let out = r.prepare(&m, fact, &AtomicBool::new(false), &mut |_| {
            panic!("no step")
        });
        assert_eq!(
            out.unwrap_err(),
            NotPrepared::Refused(Failure::GpuReserved {
                during_reply: false
            })
        );
        assert_eq!(m.lists.get(), 0, "not even a read");
        assert!(m.runs().is_empty());
        assert!(m.locks.borrow().is_empty());
    }
    let w = words(&Failure::GpuReserved {
        during_reply: false,
    });
    assert_eq!(
        w,
        "The GPU is set aside for a game, so Claude can't run on this PC now. Press Release GPU \
         reservation in the tray menu, then press Retry."
    );
}

#[test]
fn the_server_is_never_started_or_stopped_from_here() {
    // Up: only the load runs.
    let m = Fake::new();
    let mut r = route();
    prepare(&mut r, &m).0.unwrap();
    assert_eq!(m.runs().len(), 1, "only the load: {:?}", m.runs());
    assert_eq!(m.runs()[0][0], "load");

    // Down, with its tool here: refused with what to do, and nothing is run or locked.
    let m = Fake::new();
    m.up.set(false);
    let mut r = route();
    let (out, steps) = prepare(&mut r, &m);
    let f = out.unwrap_err();
    assert_eq!(
        f,
        Failure::ServerDown {
            server: "LM Studio".into()
        }
    );
    assert_eq!(
        words(&f),
        "LM Studio's server isn't running. Start it in LM Studio, or set it to start at login, then press Retry."
    );
    assert!(steps.is_empty());
    assert!(m.runs().is_empty() && m.locks.borrow().is_empty());
    assert_eq!(m.lists.get(), 1, "one read");

    // Nothing anywhere stops the server, across release and gaming.
    let m = Fake::new();
    let mut r = route();
    prepare(&mut r, &m).0.unwrap();
    assert!(r.on_reserved(&m, false));
    for run in m.runs() {
        assert!(
            !run.iter()
                .any(|w| ["stop", "down", "daemon", "server"].contains(&w.as_str())),
            "touched the shared server: {run:?}"
        );
    }
}

#[test]
fn no_tool_and_no_server_says_to_install_it() {
    let m = Fake {
        tool: false,
        ..Fake::new()
    };
    m.up.set(false);
    let mut r = route();
    let f = prepare(&mut r, &m).0.unwrap_err();
    assert_eq!(
        words(&f),
        "Claude runs on this PC through LM Studio, and it isn't installed. Install it, then \
         press Retry."
    );
    assert!(m.runs().is_empty());
}

#[test]
fn the_tool_never_runs_for_a_read() {
    // Test with the server up, then down; prepare with the model already loaded.
    let m = Fake::new();
    let r = route();
    assert_eq!(r.test(&m, true), Readiness::Ready);
    m.up.set(false);
    assert_eq!(
        r.test(&m, true),
        Readiness::ServerStopped {
            server: "LM Studio".into()
        }
    );
    let m2 = Fake::new();
    m2.set_loaded(QWEN4, Some(131_072));
    let mut r = route();
    let p = prepare(&mut r, &m2).0.unwrap();
    assert_eq!(p.context, 131_072, "a loaded model is used as it is");
    assert!(m.runs().is_empty() && m2.runs().is_empty());
    assert!(m2.locks.borrow().is_empty(), "no lock without a load");
    assert_eq!(r.ours().count(), 0, "not ours: never unloaded here");
    assert!(!r.release(&m2));
    assert!(m2.runs().is_empty());
}

#[test]
fn the_load_carries_the_ttl_the_whole_context_and_the_gpu_share() {
    let m = Fake::new();
    let mut r = route();
    let (out, steps) = prepare(&mut r, &m);
    let p = out.unwrap();
    let runs = m.runs.borrow().clone();
    assert_eq!(
        runs[0].0,
        [
            "load",
            QWEN4,
            "--identifier",
            p.api_id.as_str(),
            "--ttl",
            "600",
            "--context-length",
            "262144",
            "--gpu",
            "1.0"
        ]
    );
    assert_eq!(runs[0].1, Duration::from_secs(240));
    assert_eq!(m.locks.borrow()[0].1, Duration::from_secs(120));
    assert_eq!(
        steps,
        [Step::Loading {
            model: QWEN4.into()
        }]
    );
    assert_eq!(
        step_words(&steps[0]),
        "Loading qwen/qwen4-35b-a3b. The first load can take a few minutes."
    );
    assert_eq!(
        (p.model.as_str(), p.context, p.note.clone()),
        (QWEN4, 262_144, None)
    );
    assert!(p
        .api_id
        .starts_with(&format!("hideout-workbench-{}-", std::process::id())));
    let env = p.env(&r.spec);
    assert!(
        env.iter()
            .any(|(k, v)| k == "ANTHROPIC_MODEL" && *v == p.api_id),
        "the engine asks for our own load"
    );
    assert_eq!(p.address, "http://127.0.0.1:1234");
    assert_eq!(r.ours().collect::<Vec<_>>(), [p.api_id.as_str()]);

    // The server's own reading wins; without one, the context asked for.
    let m = Fake {
        loaded_with: Some(65_536),
        ..Fake::new()
    };
    assert_eq!(prepare(&mut route(), &m).0.unwrap().context, 65_536);
    let m = Fake {
        loaded_with: None,
        ..Fake::new()
    };
    assert_eq!(prepare(&mut route(), &m).0.unwrap().context, 262_144);

    // The fallback has no share in the data: "max".
    let m = Fake::new();
    m.models.borrow_mut().remove(0);
    prepare(&mut route(), &m).0.unwrap();
    assert_eq!(m.runs()[0][9], "max");
    assert_eq!(m.runs()[0][7], "32768");
}

#[test]
fn the_fallback_is_used_when_the_first_is_missing_or_does_not_fit() {
    // Missing.
    let m = Fake::new();
    m.models.borrow_mut().remove(0);
    let p = prepare(&mut route(), &m).0.unwrap();
    assert_eq!(p.model, QWEN38);
    assert_eq!(
        p.note.as_deref(),
        Some(
            "qwen/qwen3.8-27b is used instead of qwen/qwen4-35b-a3b: qwen/qwen4-35b-a3b isn't \
             on this PC."
        )
    );
    // Doesn't fit: 28,200 MiB measured, 20,000 free; the fallback's size + reserve fits.
    let m = Fake {
        free: Some(20_000),
        ..Fake::new()
    };
    let p = prepare(&mut route(), &m).0.unwrap();
    assert_eq!(p.model, QWEN38);
    assert_eq!(
        p.note.as_deref(),
        Some("qwen/qwen3.8-27b is used instead of qwen/qwen4-35b-a3b: not enough graphics memory.")
    );
    assert_eq!(m.free_reads.get(), 1, "one reading per Send");
    // Neither fits: the first's need and the free memory, in GB.
    let m = Fake {
        free: Some(10_000),
        ..Fake::new()
    };
    let f = prepare(&mut route(), &m).0.unwrap_err();
    assert_eq!(
        f,
        Failure::NoFit {
            model: QWEN4.into(),
            need_mib: 28_200,
            free_mib: 10_000
        }
    );
    assert_eq!(
        words(&f),
        "qwen/qwen4-35b-a3b needs about 27.6 GB of graphics memory and 9.7 GB is free. Close \
         what uses the GPU, then press Retry."
    );
    assert!(m.runs().is_empty() && m.locks.borrow().is_empty());
    // Neither on this PC.
    let m = Fake::new();
    m.models.borrow_mut().clear();
    let f = prepare(&mut route(), &m).0.unwrap_err();
    assert_eq!(
        words(&f),
        "qwen/qwen4-35b-a3b isn't on this PC. Download it in LM Studio, then press Retry."
    );
    // A loaded fallback is used even when the first would not fit.
    let m = Fake {
        free: Some(1_000),
        ..Fake::new()
    };
    m.set_loaded(QWEN38, Some(32_768));
    let p = prepare(&mut route(), &m).0.unwrap();
    assert_eq!(p.model, QWEN38);
    assert!(m.runs().is_empty());
}

#[test]
fn an_unknown_free_reading_counts_as_fitting_and_is_never_a_number() {
    let m = Fake {
        free: None,
        ..Fake::new()
    };
    let p = prepare(&mut route(), &m).0.unwrap();
    assert_eq!((p.model.as_str(), p.note.clone()), (QWEN4, None));
    // No NoFit can be made without a reading, so no "0 GB" anywhere.
    let m = Fake {
        free: None,
        ..Fake::new()
    };
    m.models.borrow_mut()[0]["size_bytes"] = json!(500 * GIB);
    assert!(prepare(&mut route(), &m).0.is_ok());
}

#[test]
fn a_held_lock_refuses_after_the_wait_and_says_it_waits() {
    let m = Fake {
        lock_held: true,
        ..Fake::new()
    };
    let mut r = route();
    let t = Instant::now();
    let (out, steps) = prepare(&mut r, &m);
    assert!(t.elapsed() < Duration::from_secs(5), "no sleeping");
    let f = out.unwrap_err();
    assert_eq!(f, Failure::GpuBusy);
    assert_eq!(
        words(&f),
        "Another AI job is still using the GPU. Press Retry in a minute."
    );
    assert_eq!(
        m.locks.borrow().as_slice(),
        [(
            "Workbench: load a model".to_string(),
            Duration::from_secs(120)
        )]
    );
    assert_eq!(steps, [Step::WaitingGpu]);
    assert_eq!(
        step_words(&Step::WaitingGpu),
        "Waiting for the GPU: another AI job is using it."
    );
    assert!(m.runs().is_empty(), "no load without the lock");
}

#[test]
fn a_failed_or_slow_load_says_what_to_do() {
    let m = Fake {
        load: Ran::Exited(1),
        ..Fake::new()
    };
    let mut r = route();
    let f = prepare(&mut r, &m).0.unwrap_err();
    assert_eq!(
        words(&f),
        "LM Studio couldn't load qwen/qwen4-35b-a3b. Press Retry. If it fails again, restart LM \
         Studio."
    );
    assert_eq!(r.ours().count(), 0);
    let m = Fake {
        load: Ran::TimedOut,
        ..Fake::new()
    };
    let mut r = route();
    let f = prepare(&mut r, &m).0.unwrap_err();
    assert_eq!(
        words(&f),
        "qwen/qwen4-35b-a3b didn't load within 4 minutes. Press Retry. If it fails again, \
         restart LM Studio."
    );
    assert_eq!(r.ours().count(), 1, "it may still load: ours to unload");
    // A reservation that began after the first check stops the load.
    let m = Fake::new();
    struct Reserving<'a>(&'a Fake);
    impl Machine for Reserving<'_> {
        fn list(&self, l: Duration) -> Option<Value> {
            self.0.reserved_file.set(true);
            self.0.list(l)
        }
        fn tool_present(&self) -> bool {
            true
        }
        fn run_tool(&self, a: &[String], l: Duration) -> Ran {
            self.0.run_tool(a, l)
        }
        fn free_vram_mib(&self) -> Option<u64> {
            self.0.free_vram_mib()
        }
        fn reserved_file(&self) -> bool {
            self.0.reserved_file()
        }
        fn lock(&self, p: &str, w: Duration, f: &mut dyn FnMut()) -> Option<Held> {
            self.0.lock(p, w, f)
        }
    }
    let f = route()
        .prepare(&Reserving(&m), false, &AtomicBool::new(false), &mut |_| {})
        .unwrap_err();
    assert_eq!(
        f,
        NotPrepared::Refused(Failure::GpuReserved {
            during_reply: false
        })
    );
    assert!(m.runs().is_empty(), "no load after it began");
}

#[test]
fn only_our_own_model_is_unloaded_and_only_while_the_server_answers() {
    let m = Fake::new();
    let mut r = route();
    let p = prepare(&mut r, &m).0.unwrap();
    // A reply runs: the reservation doesn't cut it.
    assert!(!r.on_reserved(&m, true));
    assert!(m.is_loaded(QWEN4));
    // Idle: our own load unloaded by its identifier, under the lock, with the short wait.
    assert!(r.on_reserved(&m, false));
    assert!(!m.is_loaded(QWEN4));
    assert_eq!(m.runs().last().unwrap(), &["unload", p.api_id.as_str()]);
    assert_eq!(m.locks.borrow().last().unwrap().1, Duration::from_secs(10));
    assert_eq!(r.ours().count(), 0);
    assert!(!r.release(&m), "once");

    // The server went away: the tool isn't run (it would start the server's service).
    let m = Fake::new();
    let mut r = route();
    prepare(&mut r, &m).0.unwrap();
    m.up.set(false);
    let before = m.runs().len();
    assert!(!r.release(&m));
    assert_eq!(m.runs().len(), before);

    // The server's TTL ended ours and another job loaded the same model: theirs stays.
    let m = Fake::new();
    let mut r = route();
    let p = prepare(&mut r, &m).0.unwrap();
    m.run_tool(&["unload".into(), p.api_id.clone()], Duration::ZERO);
    m.set_loaded(QWEN4, None);
    let before = m.runs().len();
    assert!(!r.release(&m));
    assert_eq!(m.runs().len(), before);
    assert!(m.is_loaded(QWEN4), "another job's load of the same model");

    // The lock isn't had within 10 s: nothing is unloaded (the TTL ends it), no hang.
    let m = Fake::new();
    let mut r = route();
    let p = prepare(&mut r, &m).0.unwrap();
    let m2 = Fake {
        lock_held: true,
        ..Fake::new()
    };
    m2.set_loaded_as(QWEN4, &p.api_id, None);
    assert!(!r.release(&m2));
    assert!(m2.runs().is_empty());
    assert_eq!(m2.locks.borrow()[0].1, Duration::from_secs(10));
}

#[test]
fn a_reservation_made_while_waiting_for_the_lock_stops_the_load() {
    let m = Fake {
        reserves_while_waiting: true,
        ..Fake::new()
    };
    let mut r = route();
    let (out, steps) = prepare(&mut r, &m);
    assert_eq!(
        out.unwrap_err(),
        Failure::GpuReserved {
            during_reply: false
        }
    );
    assert_eq!(steps, [Step::WaitingGpu]);
    assert!(
        m.runs().is_empty(),
        "no load onto a GPU set aside for a game"
    );
    assert_eq!(r.ours().count(), 0);
}

#[test]
fn stop_before_the_load_loads_nothing() {
    let m = Fake::new();
    let mut r = route();
    let stop = AtomicBool::new(false);
    stop.store(true, Ordering::SeqCst);
    let out = r.prepare(&m, false, &stop, &mut |_| {});
    assert_eq!(out.unwrap_err(), NotPrepared::Stopped);
    assert!(m.runs().is_empty() && m.locks.borrow().is_empty());
    // Pressed while waiting for the lock: released, nothing loaded.
    let stop = AtomicBool::new(false);
    let m = Fake::new();
    struct StopOnLock<'a>(&'a Fake, &'a AtomicBool);
    impl Machine for StopOnLock<'_> {
        fn list(&self, l: Duration) -> Option<Value> {
            self.0.list(l)
        }
        fn tool_present(&self) -> bool {
            true
        }
        fn run_tool(&self, a: &[String], l: Duration) -> Ran {
            self.0.run_tool(a, l)
        }
        fn free_vram_mib(&self) -> Option<u64> {
            self.0.free_vram_mib()
        }
        fn reserved_file(&self) -> bool {
            self.0.reserved_file()
        }
        fn lock(&self, p: &str, w: Duration, f: &mut dyn FnMut()) -> Option<Held> {
            self.1.store(true, Ordering::SeqCst);
            self.0.lock(p, w, f)
        }
    }
    let out = route().prepare(&StopOnLock(&m, &stop), false, &stop, &mut |_| {});
    assert_eq!(out.unwrap_err(), NotPrepared::Stopped);
    assert!(m.runs().is_empty());
}

#[test]
fn a_missing_tool_with_the_server_up_says_to_reinstall() {
    let m = Fake {
        tool: false,
        ..Fake::new()
    };
    let mut r = route();
    let f = prepare(&mut r, &m).0.unwrap_err();
    assert_eq!(
        words(&f),
        "LM Studio's command-line tool isn't on this PC. Reinstall LM Studio, then press Retry."
    );
    assert_eq!(
        r.test(&m, true),
        Readiness::ToolMissing {
            server: "LM Studio".into()
        }
    );
    // A model already loaded needs no tool.
    m.set_loaded(QWEN4, None);
    assert_eq!(r.test(&m, true), Readiness::Ready);
    assert!(prepare(&mut r, &m).0.is_ok());
}

#[test]
fn a_game_closes_idle_engines_and_leaves_a_working_one() {
    let t = Instant::now();
    let mut life = Lifecycle::default();
    life.started("busy", t);
    life.started("idle", t);
    life.set("idle", hideout_acp::Activity::Idle, t);
    assert_eq!(life.set_gaming(true, t), ["idle"]);
    // ...and with a local reply still running, our model stays until it ends.
    let m = Fake::new();
    let mut r = route();
    prepare(&mut r, &m).0.unwrap();
    assert!(!r.on_reserved(
        &m,
        life.activity("busy") == Some(hideout_acp::Activity::Working)
    ));
    assert!(m.is_loaded(QWEN4));
}

#[test]
fn a_reply_cut_by_the_reservation_says_so() {
    for f in [
        Failure::EngineStopped,
        Failure::Offline,
        Failure::Other("socket hang up".into()),
    ] {
        let f = during_reservation(f, true, false);
        assert_eq!(f, Failure::GpuReserved { during_reply: true });
        assert_eq!(
            words(&f),
            "The GPU was set aside for a game, so this reply stopped. Nothing was lost. Press \
             Retry after the game."
        );
    }
    assert_eq!(
        during_reservation(Failure::EngineStopped, false, false),
        Failure::EngineStopped
    );
    assert_eq!(
        during_reservation(Failure::GpuBusy, true, false),
        Failure::GpuBusy
    );
}

#[test]
fn test_says_what_is_missing() {
    let r = route();
    let m = Fake::new();
    assert_eq!(r.test(&m, false), Readiness::NotInstalled);
    m.models.borrow_mut().clear();
    assert_eq!(
        r.test(&m, true),
        Readiness::NeedsModel {
            model: QWEN4.into(),
            server: "LM Studio".into()
        }
    );
    let m = Fake {
        tool: false,
        ..Fake::new()
    };
    m.up.set(false);
    assert_eq!(
        r.test(&m, true),
        Readiness::NeedsServer {
            server: "LM Studio".into()
        }
    );
    assert!(m.runs().is_empty() && m.locks.borrow().is_empty());
}

/// The engine's variables: what a parent has never passes; the route adds exactly its own.
#[test]
fn the_route_env_has_the_model_and_context_and_never_a_key_or_second_address() {
    let m = Fake::new();
    let mut r = route();
    let p = prepare(&mut r, &m).0.unwrap();
    let spec = hideout_acp::claude_agent();
    let parent = |n: &str| -> Option<OsString> {
        match n {
            "PATH" => Some(r"C:\Windows".into()),
            "USERPROFILE" => Some(r"C:\Users\me".into()),
            "APPDATA" => Some(r"C:\Users\me\AppData\Roaming".into()),
            "ANTHROPIC_API_KEY" => Some("sk-ant-canary-parent".into()),
            "ANTHROPIC_BASE_URL" => Some("https://parent.invalid".into()),
            "ANTHROPIC_AUTH_TOKEN" => Some("canary-token".into()),
            _ => None,
        }
    };
    let mut env = ChildEnv::build(
        &spec,
        Some(r"C:\Users\me\AppData\Local\Hideout\workbench\engine\claude-agent".into()),
        p.auth(),
        parent,
    )
    .unwrap();
    p.apply(&r.spec, &mut env).unwrap();
    let get = |n: &str| env.get(n).map(|v| v.to_string_lossy().into_owned());
    for n in [
        "ANTHROPIC_MODEL",
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
        "CLAUDE_CODE_SUBAGENT_MODEL",
    ] {
        assert_eq!(
            get(n).as_deref(),
            Some(p.api_id.as_str()),
            "{n}: our own load"
        );
    }
    assert_eq!(
        get("CLAUDE_CODE_MAX_CONTEXT_TOKENS").as_deref(),
        Some("262144")
    );
    assert_eq!(get("CLAUDE_CODE_DISABLE_THINKING").as_deref(), Some("1"));
    assert_eq!(get("API_TIMEOUT_MS").as_deref(), Some("1800000"));
    assert_eq!(
        get("ANTHROPIC_BASE_URL").as_deref(),
        Some("http://127.0.0.1:1234"),
        "the route's address, not the parent's"
    );
    assert!(get("ANTHROPIC_AUTH_TOKEN").is_none());
    let debug = format!("{env:?}");
    assert!(!debug.contains("canary") && !debug.contains("parent.invalid"));
    let base_urls = env
        .names()
        .into_iter()
        .filter(|n| n.contains("BASE_URL"))
        .count();
    assert_eq!(base_urls, 1, "one base address");
}

#[test]
fn every_local_refusal_says_what_to_do_next() {
    let fs = [
        Failure::GpuReserved {
            during_reply: false,
        },
        Failure::GpuReserved { during_reply: true },
        Failure::ServerMissing {
            server: "LM Studio".into(),
        },
        Failure::ServerDown {
            server: "LM Studio".into(),
        },
        Failure::ModelMissing {
            model: QWEN4.into(),
            server: "LM Studio".into(),
        },
        Failure::NoFit {
            model: QWEN4.into(),
            need_mib: 28_200,
            free_mib: 1,
        },
        Failure::LoadFailed {
            model: QWEN4.into(),
            server: "LM Studio".into(),
        },
        Failure::LoadTimedOut {
            model: QWEN4.into(),
            server: "LM Studio".into(),
            limit_s: 240,
        },
        Failure::GpuBusy,
        Failure::ToolMissing {
            server: "LM Studio".into(),
        },
    ];
    for f in fs {
        let w = words(&f).to_lowercase();
        assert!(w.contains("press"), "{w}");
        for banned in [
            "module", "plugin", "provider", "runner", "vendor", "adapter", "acp", "session",
            "thicket",
        ] {
            assert!(!w.contains(banned), "{banned} in {w}");
        }
    }
}

/// The window is the context of the instance the engine will use (plan C1 review, should 1/2).
#[test]
fn the_loaded_context_is_read_from_the_right_instance_and_never_guessed() {
    // Our own load, someone else's instance of the model listed first: ours is read.
    let m = Fake {
        loaded_with: Some(131_072),
        other_first: Some(32_768),
        ..Fake::new()
    };
    let p = prepare(&mut route(), &m).0.unwrap();
    assert_eq!((p.context, p.context_known), (131_072, true));
    assert!(p.api_id.starts_with("hideout-"), "{}", p.api_id);

    // A model someone else loaded, twice: the smallest, because the server may use either.
    let m = Fake::new();
    m.models.borrow_mut()[0]["loaded_instances"] = json!([
        {"id": "a", "config": {"context_length": 262_144}},
        {"id": "b", "config": {"context_length": 65_536}}
    ]);
    let p = prepare(&mut route(), &m).0.unwrap();
    assert_eq!((p.context, p.context_known), (65_536, true));

    // Someone else's load with no readable value (nothing, a string, a float, 0, or one of two
    // instances without one): never the asked size, never 0. The list is read once more, the
    // window variable is left out and the route's other variables stay.
    let unreadable = [
        json!([{"id": "a"}]),
        json!([{"id": "a", "config": {"context_length": "262144"}}]),
        json!([{"id": "a", "config": {"context_length": 1.5}}]),
        json!([{"id": "a", "config": {"context_length": 0}}]),
        json!([{"id": "a", "config": {"context_length": 8192}}, {"id": "b"}]),
    ];
    for inst in unreadable {
        let m = Fake::new();
        m.models.borrow_mut()[0]["loaded_instances"] = inst.clone();
        let r = route();
        let lists_before = m.lists.get();
        let p = {
            let mut r = r;
            prepare(&mut r, &m).0.unwrap()
        };
        assert!(!p.context_known, "{inst}");
        assert!(m.lists.get() > lists_before + 1, "read once more: {inst}");
        let names: Vec<String> = p
            .env(&LocalSpec::shipped())
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        assert!(
            !names.contains(&"CLAUDE_CODE_MAX_CONTEXT_TOKENS".to_string()),
            "{inst}"
        );
        assert!(names.contains(&"ANTHROPIC_MODEL".to_string()), "{inst}");
    }

    // The server says nothing after our own load either: the size the load was sent, as before.
    let m = Fake {
        loaded_with: None,
        ..Fake::new()
    };
    let p = prepare(&mut route(), &m).0.unwrap();
    assert_eq!((p.context, p.context_known), (262_144, true));
}
