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
//! - (SD1) The idle time is data (10 to 3600 seconds, 600 when missing or damaged), a load's
//!   `--ttl` is the longer of `ttl_s` and the idle time plus a minute, a Send on a running engine
//!   whose model is gone loads it again under the same name and context (or says to start as
//!   usual), gaming and the reservation win at every step, and another app's model and an
//!   unload that didn't happen are never forgotten or touched.

use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use hideout_acp::model::Failure;
use hideout_acp::{ChildEnv, Lifecycle};
use hideout_workbench::page::failure_words;
use hideout_workbench::route_local::ladder::{short_words, Cause, Short};
use hideout_workbench::route_local::{
    during_reservation, step_words, Held, LocalRoute, LocalSpec, Machine, NotPrepared, Prepared,
    Ran, Readiness, Reload, Step, LOCAL_TOML,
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
    /// What an unload ends as (a failed one leaves the instance loaded).
    unload: Ran,
    /// The context the server really loads with, when it says one.
    loaded_with: Option<u64>,
    /// An instance of someone else's, with this context, listed before ours after a load.
    other_first: Option<u64>,
    /// The server loads with the context it was asked for (`--context-length`), as LM Studio
    /// does when it has the room; wins over `loaded_with`.
    echo_context: bool,
    /// Gaming mode (the hub's fact), and when it begins: after the first list read, or while
    /// the lock is waited for.
    gaming: Cell<bool>,
    gaming_after_list: bool,
    gaming_in_lock: bool,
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
            unload: Ran::Exited(0),
            loaded_with: Some(262_144),
            other_first: None,
            echo_context: false,
            gaming: Cell::new(false),
            gaming_after_list: false,
            gaming_in_lock: false,
            runs: RefCell::new(vec![]),
            lists: Cell::new(0),
            locks: RefCell::new(vec![]),
            free_reads: Cell::new(0),
        }
    }

    fn runs(&self) -> Vec<Vec<String>> {
        self.runs.borrow().iter().map(|r| r.0.clone()).collect()
    }

    fn count(&self, verb: &str) -> usize {
        self.runs().iter().filter(|r| r[0] == verb).count()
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
        let body = self
            .up
            .get()
            .then(|| json!({"models": self.models.borrow().clone()}));
        if self.gaming_after_list {
            self.gaming.set(true);
        }
        body
    }

    fn gaming(&self) -> bool {
        self.gaming.get()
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
                    let asked = args
                        .iter()
                        .position(|a| a == "--context-length")
                        .and_then(|i| args[i + 1].parse().ok());
                    let got = if self.echo_context {
                        asked
                    } else {
                        self.loaded_with
                    };
                    self.set_loaded_as(&args[1], &args[at + 1], got);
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
                if self.unload == Ran::Exited(0) {
                    for m in self.models.borrow_mut().iter_mut() {
                        if let Some(a) = m["loaded_instances"].as_array_mut() {
                            a.retain(|i| i["id"] != args[1].as_str());
                        }
                    }
                }
                self.unload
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
        if self.gaming_in_lock {
            waiting();
            self.gaming.set(true);
            return Some(Held::new(()));
        }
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
            "660",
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

// ---------------------------------------------------------------------------------------------
// The context ladder (plan W3-1): 262K, 131K, 65K, 32K, then the fallback model, and the one line
// said when Claude starts with less memory than the everyday size.
//
// What must hold:
// - The largest step that fits the free graphics memory is asked: the model's everyday size, then
//   each step below it, then the next model at its own size; nothing fits is NoFit as before.
// - A measured step beats the straight-line estimate; unknown free memory asks the everyday size.
// - The window variable is the read-back, at every step.
// - A load that fails is never retried at a smaller step: it keeps its own words.
// - The line is set when Claude starts smaller than the everyday size, ours or another app's,
//   and never otherwise; a model list with no value says nothing and guesses nothing.
// - Gaming mode and the reservation win at every step: no load is issued.

/// qwen4 is 21 GiB here: the shipped data needs 28,200 MiB at 262,144 and, by the straight line,
/// 25,364 at 131,072, 23,946 at 65,536 and 23,237 at 32,768.
const STEPS: [(u64, u64); 4] = [
    (30_000, 262_144),
    (26_000, 131_072),
    (25_000, 65_536),
    (23_500, 32_768),
];

fn window(p: &hideout_workbench::route_local::Prepared) -> Option<String> {
    p.env(&LocalSpec::shipped())
        .into_iter()
        .find(|(k, _)| k == "CLAUDE_CODE_MAX_CONTEXT_TOKENS")
        .map(|(_, v)| v)
}

#[test]
fn the_largest_step_that_fits_is_asked_and_the_window_is_what_the_server_reports() {
    for (free, step) in STEPS {
        let m = Fake {
            free: Some(free),
            echo_context: true,
            ..Fake::new()
        };
        let mut r = route();
        let p = prepare(&mut r, &m).0.unwrap();
        let runs = m.runs();
        assert_eq!(runs.len(), 1, "one load at {step}: {runs:?}");
        let at = runs[0]
            .iter()
            .position(|a| a == "--context-length")
            .unwrap();
        assert_eq!(runs[0][at + 1], step.to_string(), "free {free}");
        assert_eq!(
            (p.model.as_str(), p.context, p.context_known),
            (QWEN4, step, true)
        );
        assert_eq!(
            window(&p),
            Some(step.to_string()),
            "C1's variable is the read-back"
        );
        assert_eq!(p.note, None, "the same model: no model-level line");
        assert_eq!(m.free_reads.get(), 1, "one reading per Send");
        assert_eq!(
            p.short,
            (step < 262_144).then_some(Short {
                asked: 262_144,
                got: step,
                cause: Cause::Memory
            }),
            "free {free}"
        );
    }
}

#[test]
fn when_no_step_fits_the_fallback_model_is_tried_at_its_own_size_and_then_nothing() {
    // Between the fallback's need (18,432) and qwen4's floor (23,237).
    let m = Fake {
        free: Some(23_000),
        echo_context: true,
        ..Fake::new()
    };
    let p = prepare(&mut route(), &m).0.unwrap();
    assert_eq!((p.model.as_str(), p.context), (QWEN38, 32_768));
    assert!(p
        .note
        .as_deref()
        .unwrap()
        .contains("not enough graphics memory"));
    assert_eq!(
        p.short, None,
        "the model-level line says it; its own size isn't short"
    );
    // Nothing: the first model's numbers, as before, and nothing runs.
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
    assert!(m.runs().is_empty() && m.locks.borrow().is_empty());
}

#[test]
fn an_unknown_free_reading_asks_the_everyday_size_and_says_nothing_short() {
    let m = Fake {
        free: None,
        echo_context: true,
        ..Fake::new()
    };
    let p = prepare(&mut route(), &m).0.unwrap();
    assert_eq!((p.context, p.short), (262_144, None));
}

#[test]
fn a_measured_step_beats_the_estimate() {
    // The estimate puts 131,072 at 25,364 MiB; the measure says 24,000.
    let mut spec = LocalSpec::shipped();
    spec.model[0].vram_mib_at.insert("131072".into(), 24_000);
    let m = Fake {
        free: Some(24_500),
        echo_context: true,
        ..Fake::new()
    };
    let p = LocalRoute::new(spec)
        .prepare(&m, false, &AtomicBool::new(false), &mut |_| {})
        .unwrap();
    assert_eq!(p.context, 131_072);
    let m = Fake {
        free: Some(24_500),
        echo_context: true,
        ..Fake::new()
    };
    assert_eq!(
        prepare(&mut route(), &m).0.unwrap().context,
        65_536,
        "estimate only"
    );
}

#[test]
fn the_old_context_name_still_reads_and_a_bad_ladder_is_refused() {
    let old = LOCAL_TOML.replace("everyday_context", "context_length");
    let s = LocalSpec::parse(&old).unwrap();
    assert_eq!(s.model[0].everyday_context, 262_144);
    let no_ladder = LOCAL_TOML.replace("ladder = [262144, 131072, 65536, 32768]", "");
    assert_eq!(
        LocalSpec::parse(&no_ladder).unwrap().ladder,
        [262_144, 131_072, 65_536, 32_768],
        "a copy without one has the shipped steps"
    );
    for bad in ["[]", "[32768, 65536]", "[65536, 65536]", "[65536, 0]"] {
        let t = LOCAL_TOML.replace("[262144, 131072, 65536, 32768]", bad);
        assert!(LocalSpec::parse(&t).is_err(), "{bad}");
    }
}

#[test]
fn a_read_back_below_the_ask_says_the_line_and_a_list_with_no_value_says_nothing() {
    // The server gave less than was asked: the window is what it gave, and the line is said.
    let m = Fake {
        loaded_with: Some(65_536),
        ..Fake::new()
    };
    let p = prepare(&mut route(), &m).0.unwrap();
    assert_eq!(window(&p), Some("65536".into()));
    assert_eq!(
        p.short,
        Some(Short {
            asked: 262_144,
            got: 65_536,
            cause: Cause::Memory
        })
    );
    // The server says nothing about our load: the size asked is what stands; no line.
    let m = Fake {
        loaded_with: None,
        ..Fake::new()
    };
    let p = prepare(&mut route(), &m).0.unwrap();
    assert_eq!((p.context, p.short), (262_144, None));
    // The same at a lower step: the line is for the step.
    let m = Fake {
        free: Some(25_000),
        loaded_with: None,
        ..Fake::new()
    };
    let p = prepare(&mut route(), &m).0.unwrap();
    assert_eq!(p.context, 65_536);
    assert_eq!(p.short.map(|s| s.got), Some(65_536));
}

#[test]
fn another_apps_smaller_load_is_used_as_it_is_and_says_the_line() {
    // The local queue's 32K: used, no run, no lock, no second copy of the model.
    let m = Fake::new();
    m.set_loaded(QWEN4, Some(32_768));
    let p = prepare(&mut route(), &m).0.unwrap();
    assert_eq!(
        (p.model.as_str(), p.context, p.api_id.as_str()),
        (QWEN4, 32_768, QWEN4)
    );
    assert_eq!(
        p.short,
        Some(Short {
            asked: 262_144,
            got: 32_768,
            cause: Cause::Loaded
        })
    );
    assert!(m.runs().is_empty() && m.locks.borrow().is_empty());
    assert_eq!(window(&p), Some("32768".into()));
    // At the everyday size, or above it, nothing is said.
    for c in [262_144, 524_288] {
        let m = Fake::new();
        m.set_loaded(QWEN4, Some(c));
        assert_eq!(prepare(&mut route(), &m).0.unwrap().short, None, "{c}");
    }
    // No readable value, even on a second look: no line, no window, no guess.
    let m = Fake::new();
    m.models.borrow_mut()[0]["loaded_instances"] = json!([{"id": "a"}]);
    let p = prepare(&mut route(), &m).0.unwrap();
    assert_eq!((p.context_known, p.short), (false, None));
    assert_eq!(window(&p), None);
    // The fallback model loaded elsewhere at its own size: the model-level line, not this one.
    let m = Fake {
        free: Some(1_000),
        ..Fake::new()
    };
    m.set_loaded(QWEN38, Some(32_768));
    let p = prepare(&mut route(), &m).0.unwrap();
    assert_eq!((p.model.as_str(), p.short), (QWEN38, None));
}

#[test]
fn a_load_thought_to_fit_that_fails_keeps_its_words_and_is_not_tried_smaller() {
    for (free, step) in STEPS {
        for (load, words_start) in [
            (
                Ran::Exited(1),
                "LM Studio couldn't load qwen/qwen4-35b-a3b. Press Retry.",
            ),
            (
                Ran::NotStarted,
                "LM Studio couldn't load qwen/qwen4-35b-a3b. Press Retry.",
            ),
            (Ran::TimedOut, "qwen/qwen4-35b-a3b didn't load within"),
        ] {
            let m = Fake {
                free: Some(free),
                load,
                echo_context: true,
                ..Fake::new()
            };
            let mut r = route();
            let f = prepare(&mut r, &m).0.unwrap_err();
            assert!(words(&f).starts_with(words_start), "{step}: {}", words(&f));
            assert_eq!(m.count("load"), 1, "{step}: no retry at a smaller step");
            let at = m.runs()[0]
                .iter()
                .position(|a| a == "--context-length")
                .unwrap();
            assert_eq!(m.runs()[0][at + 1], step.to_string());
        }
    }
}

#[test]
fn gaming_mode_and_the_reservation_win_at_every_step_so_no_load_is_issued() {
    for (free, step) in STEPS {
        // Gaming from the start, after the list read, and while the lock is waited for.
        for (name, start, after_list, in_lock) in [
            ("at the start", true, false, false),
            ("after the list", false, true, false),
            ("in the lock wait", false, false, true),
        ] {
            let m = Fake {
                free: Some(free),
                gaming_after_list: after_list,
                gaming_in_lock: in_lock,
                ..Fake::new()
            };
            m.gaming.set(start);
            let (out, _) = prepare(&mut route(), &m);
            assert_eq!(out.unwrap_err(), Failure::Gaming, "{step} {name}");
            assert_eq!(m.count("load"), 0, "{step} {name}: {:?}", m.runs());
        }
        // The reservation: the fact, the file, and the file appearing in the lock wait.
        let m = Fake {
            free: Some(free),
            ..Fake::new()
        };
        let out = route().prepare(&m, true, &AtomicBool::new(false), &mut |_| {});
        assert!(matches!(
            out,
            Err(NotPrepared::Refused(Failure::GpuReserved { .. }))
        ));
        m.reserved_file.set(true);
        assert!(prepare(&mut route(), &m).0.is_err());
        let m = Fake {
            free: Some(free),
            reserves_while_waiting: true,
            ..Fake::new()
        };
        assert!(prepare(&mut route(), &m).0.is_err(), "{step}");
        assert_eq!(m.count("load"), 0, "{step}: {:?}", m.runs());
        // Gaming's words win over the reservation's, and the ladder is no way round it.
        let m = Fake {
            free: Some(free),
            ..Fake::new()
        };
        m.gaming.set(true);
        let out = route().prepare(&m, true, &AtomicBool::new(false), &mut |_| {});
        assert_eq!(out.unwrap_err(), NotPrepared::Refused(Failure::Gaming));
    }
}

#[test]
fn the_shorter_memory_line_is_plain_says_the_next_step_and_never_names_the_machinery() {
    for cause in [Cause::Memory, Cause::Loaded] {
        let w = short_words(
            &Short {
                asked: 262_144,
                got: 32_768,
                cause,
            },
            600,
        );
        assert!(w.contains("32K") && w.contains("262K"), "{w}");
        assert!(w.contains("start a new conversation"), "{w}");
        let l = w.to_lowercase();
        for banned in [
            "thicket",
            "lm studio",
            "sdk",
            "acp",
            "mcp",
            "vram",
            "token",
            "error",
            "failed",
            "module",
            "session",
        ] {
            assert!(!l.contains(banned), "{banned} in {w}");
        }
    }
}

#[test]
fn a_load_of_ours_is_never_called_another_programs() {
    // Our load went down to 65K. A second conversation (or a Retry after a timed-out load that
    // finished) finds our instance listed: it is used as it is, and the line says Memory, never
    // Loaded, whatever listed it.
    let m = Fake {
        free: Some(25_000),
        echo_context: true,
        ..Fake::new()
    };
    let mut r = route();
    let first = prepare(&mut r, &m).0.unwrap();
    assert_eq!(first.context, 65_536);
    let second = prepare(&mut r, &m).0.unwrap();
    assert_eq!(m.count("load"), 1, "no second copy");
    assert_eq!(
        second.short,
        Some(Short {
            asked: 262_144,
            got: 65_536,
            cause: Cause::Memory
        })
    );
    // A timed-out load that finished on the server: Retry finds our instance.
    let m = Fake {
        free: Some(25_000),
        load: Ran::TimedOut,
        echo_context: true,
        ..Fake::new()
    };
    let mut r = route();
    assert!(prepare(&mut r, &m).0.is_err());
    // The server finished the load meanwhile, under our identifier.
    let identifier = r.ours().next().unwrap().to_string();
    m.set_loaded_as(QWEN4, &identifier, Some(65_536));
    let retry = prepare(&mut r, &m).0.unwrap();
    assert_eq!(retry.short.map(|s| s.cause), Some(Cause::Memory));
    // Someone else's instance alongside ours still counts ours; another program's alone is Loaded.
    let m = Fake::new();
    m.set_loaded_as(QWEN4, "someone-else", Some(32_768));
    let p = prepare(&mut route(), &m).0.unwrap();
    assert_eq!(p.short.map(|s| s.cause), Some(Cause::Loaded));
}

#[test]
fn a_measured_step_key_must_be_a_plain_number() {
    let with = |key: &str| {
        LocalSpec::parse(&LOCAL_TOML.replace(
            "vram_mib = 28200",
            &format!(
                "vram_mib = 28200
vram_mib_at = {{ {key} = 25000 }}"
            ),
        ))
    };
    assert!(with("131072").is_ok());
    for bad in ["0131072", "\"+131072\"", "\"13e3\"", "0", "\"\""] {
        assert!(with(bad).is_err(), "{bad}");
    }
}

// ---------------------------------------------------------------------------------------------
// SD1: the idle time as data, the load's TTL, the reload for a running engine, and what is
// never unloaded.

fn with_idle(value: &str) -> Result<LocalSpec, hideout_acp::EngineProblem> {
    LocalSpec::parse(&LOCAL_TOML.replace("idle_s = 600", &format!("idle_s = {value}")))
}

#[test]
fn the_idle_time_is_data_ten_to_thirty_six_hundred_and_a_damaged_one_is_the_default() {
    // Shipped: nothing said means 10 minutes; the Hub's answer until On-call measures.
    let s = LocalSpec::shipped();
    assert_eq!((s.idle_s, s.ttl_s), (600, 600));
    for (text, want) in [("10", 10), ("30", 30), ("600", 600), ("3600", 3600)] {
        assert_eq!(with_idle(text).unwrap().idle_s, want, "{text}");
    }
    // Damaged or out of range: the default, never an error that would stop the app.
    for text in [
        "0",
        "9",
        "3601",
        "-30",
        "30.5",
        "\"30\"",
        "true",
        "[30]",
        "{ a = 1 }",
        "99999999999",
    ] {
        let s = with_idle(text).unwrap_or_else(|e| panic!("{text} stopped the route: {e:?}"));
        assert_eq!(s.idle_s, 600, "{text} is the default");
    }
}

#[test]
fn a_load_is_told_the_longer_of_ttl_s_and_the_idle_time_plus_a_minute() {
    for (idle, want) in [
        (10, "600"),
        (30, "600"),
        (540, "600"),
        (600, "660"),
        (3600, "3660"),
    ] {
        let spec = with_idle(&idle.to_string()).unwrap();
        assert_eq!(spec.load_ttl_s().to_string(), want, "idle {idle}");
        let m = Fake::new();
        let mut r = LocalRoute::new(spec);
        prepare(&mut r, &m).0.unwrap();
        let load = &m.runs()[0];
        let at = load.iter().position(|a| a == "--ttl").unwrap();
        assert_eq!(load[at + 1], want, "the load for idle {idle}: {load:?}");
    }
}

/// A route that loaded the model (the whole context), and what it got ready.
fn loaded_route(m: &Fake) -> (LocalRoute, Prepared) {
    let mut r = route();
    let p = prepare(&mut r, m).0.unwrap();
    (r, p)
}

/// The server let our load go (its own TTL, or another tool's `unload --all`).
fn let_go(m: &Fake) {
    for model in m.models.borrow_mut().iter_mut() {
        model["loaded_instances"] = json!([]);
    }
}

fn reload(r: &mut LocalRoute, m: &Fake, p: &Prepared) -> Reload {
    r.reload(m, false, &AtomicBool::new(false), p, &mut |_| {})
}

fn loads(m: &Fake) -> Vec<Vec<String>> {
    m.runs().into_iter().filter(|r| r[0] == "load").collect()
}

#[test]
fn a_model_that_is_still_loaded_is_found_with_one_list_read_and_nothing_runs() {
    let m = Fake::new();
    let (mut r, p) = loaded_route(&m);
    let (lists, runs, locks) = (m.lists.get(), m.runs().len(), m.locks.borrow().len());
    assert_eq!(reload(&mut r, &m, &p), Reload::Present);
    assert_eq!(m.lists.get(), lists + 1, "one read of the list");
    assert_eq!((m.runs().len(), m.locks.borrow().len()), (runs, locks));
    // Even while gaming: nothing is loaded for a model that is there.
    m.gaming.set(true);
    assert_eq!(reload(&mut r, &m, &p), Reload::Present);
    assert_eq!(m.runs().len(), runs);
}

#[test]
fn a_model_that_was_let_go_is_loaded_again_under_the_same_name_and_context() {
    for (free, context) in [(30_000, 262_144), (26_000, 131_072)] {
        let m = Fake {
            echo_context: true,
            free: Some(free),
            ..Fake::new()
        };
        let (mut r, p) = loaded_route(&m);
        assert_eq!(p.context, context, "the step the free memory allowed");
        let_go(&m);
        let mut steps = vec![];
        let got = r.reload(&m, false, &AtomicBool::new(false), &p, &mut |s| {
            steps.push(s)
        });
        assert_eq!(got, Reload::Reloaded);
        let all = loads(&m);
        assert_eq!(all.len(), 2, "{all:?}");
        let (first, again) = (&all[0], &all[1]);
        assert_eq!(
            first, again,
            "the same model, identifier, TTL, context and share"
        );
        assert!(again.contains(&p.api_id) && again.contains(&context.to_string()));
        assert!(m.is_loaded(QWEN4));
        assert_eq!(r.ours().collect::<Vec<_>>(), [p.api_id.as_str()]);
        assert_eq!(
            steps,
            [Step::Loading {
                model: QWEN4.into()
            }]
        );
        // The load took the GPU lock, as every load does.
        assert_eq!(
            m.locks
                .borrow()
                .iter()
                .filter(|l| l.0.contains("load a model"))
                .count(),
            2
        );
    }
}

#[test]
fn what_a_reload_cannot_do_says_to_start_as_usual_and_loads_nothing() {
    // (what, how the world differs, expected loads after the first)
    type Change = Box<dyn Fn(&mut Fake)>;
    let cases: Vec<(&str, Change)> = vec![
        ("the server doesn't answer", Box::new(|m| m.up.set(false))),
        (
            "not enough free graphics memory for the same context",
            Box::new(|m| m.free = Some(10_000)),
        ),
        ("its tool isn't here", Box::new(|m| m.tool = false)),
    ];
    for (what, change) in cases {
        let m = Fake::new();
        let (mut r, p) = loaded_route(&m);
        let_go(&m);
        let mut m = m;
        change(&mut m);
        assert_eq!(reload(&mut r, &m, &p), Reload::Restart, "{what}");
        assert_eq!(loads(&m).len(), 1, "{what}: no second load");
    }
    // The model is loaded some other way (another conversation's newer load of ours, or
    // another app's): no second copy beside it.
    let m = Fake::new();
    let (mut r, p) = loaded_route(&m);
    let_go(&m);
    m.set_loaded_as(QWEN4, "someone-else", Some(8192));
    assert_eq!(reload(&mut r, &m, &p), Reload::Restart);
    assert_eq!(loads(&m).len(), 1);
    // The engine's model was another app's load, now gone: it is never loaded under its name.
    let m = Fake::new();
    m.set_loaded(QWEN4, Some(131_072));
    let mut r = route();
    let p = prepare(&mut r, &m).0.unwrap();
    assert_eq!(p.api_id, QWEN4, "used as it is");
    let_go(&m);
    assert_eq!(reload(&mut r, &m, &p), Reload::Restart);
    assert!(m.runs().is_empty(), "nothing ran for another app's model");
    // An unknown free reading is not a shortage (S2's rule): it loads.
    let m = Fake {
        echo_context: true,
        ..Fake::new()
    };
    let (mut r, p) = loaded_route(&m);
    let_go(&m);
    let m = Fake {
        free: None,
        models: m.models.clone(),
        echo_context: true,
        ..Fake::new()
    };
    assert_eq!(reload(&mut r, &m, &p), Reload::Reloaded);
}

#[test]
fn a_reload_the_server_gave_less_context_is_unloaded_and_starts_as_usual() {
    let m = Fake {
        echo_context: true,
        ..Fake::new()
    };
    let (mut r, p) = loaded_route(&m);
    let_go(&m);
    // The server now loads it with less than the engine was told it has.
    let m = Fake {
        echo_context: false,
        loaded_with: Some(65_536),
        models: m.models.clone(),
        ..Fake::new()
    };
    assert_eq!(reload(&mut r, &m, &p), Reload::Restart);
    assert_eq!(loads(&m).len(), 1);
    assert_eq!(
        m.count("unload"),
        1,
        "the smaller load was ours and is gone"
    );
    assert!(!m.is_loaded(QWEN4));
    assert_eq!(r.ours().count(), 0);
}

#[test]
fn gaming_and_the_reservation_win_at_every_step_of_a_reload() {
    let gaming = NotPrepared::Refused(Failure::Gaming);
    let reserved = NotPrepared::Refused(Failure::GpuReserved {
        during_reply: false,
    });
    type World = Box<dyn Fn(&Fake) -> Fake>;
    let setups: Vec<(&str, NotPrepared, World)> = vec![
        (
            "gaming before the list",
            gaming.clone(),
            Box::new(|m| {
                m.gaming.set(true);
                clone_fake(m)
            }),
        ),
        (
            "gaming after the list",
            gaming.clone(),
            Box::new(|m| Fake {
                gaming_after_list: true,
                ..clone_fake(m)
            }),
        ),
        (
            "gaming in the lock wait",
            gaming.clone(),
            Box::new(|m| Fake {
                gaming_in_lock: true,
                ..clone_fake(m)
            }),
        ),
        (
            "the reservation file",
            reserved.clone(),
            Box::new(|m| {
                m.reserved_file.set(true);
                clone_fake(m)
            }),
        ),
        (
            "the reservation in the lock wait",
            reserved.clone(),
            Box::new(|m| Fake {
                reserves_while_waiting: true,
                ..clone_fake(m)
            }),
        ),
    ];
    for (what, refusal, change) in setups {
        let m = Fake {
            echo_context: true,
            ..Fake::new()
        };
        let (mut r, p) = loaded_route(&m);
        let_go(&m);
        let m2 = change(&m);
        assert_eq!(reload(&mut r, &m2, &p), Reload::Refused(refusal), "{what}");
        assert_eq!(m2.count("load"), 0, "{what}: no load ran");
        assert!(!m2.is_loaded(QWEN4), "{what}");
    }
    // And the reservation's fact, as the hub told it.
    let m = Fake::new();
    let (mut r, p) = loaded_route(&m);
    let_go(&m);
    assert_eq!(
        r.reload(&m, true, &AtomicBool::new(false), &p, &mut |_| {}),
        Reload::Refused(reserved)
    );
    assert_eq!(loads(&m).len(), 1);
}

/// The same world in a new machine (the models, the settings that matter).
fn clone_fake(m: &Fake) -> Fake {
    Fake {
        models: m.models.clone(),
        echo_context: true,
        free: m.free,
        gaming: Cell::new(m.gaming.get()),
        reserved_file: Cell::new(m.reserved_file.get()),
        ..Fake::new()
    }
}

#[test]
fn a_pressed_stop_a_busy_lock_and_a_failed_load_load_nothing_more() {
    let m = Fake::new();
    let (mut r, p) = loaded_route(&m);
    let_go(&m);
    let stop = AtomicBool::new(true);
    assert_eq!(
        r.reload(&m, false, &stop, &p, &mut |_| {}),
        Reload::Refused(NotPrepared::Stopped)
    );
    assert_eq!(loads(&m).len(), 1);
    // The lock is held by another AI job past the wait: refused, said as waiting once.
    let busy = Fake {
        lock_held: true,
        models: m.models.clone(),
        ..Fake::new()
    };
    let mut waited = 0;
    let got = r.reload(&busy, false, &AtomicBool::new(false), &p, &mut |s| {
        waited += usize::from(s == Step::WaitingGpu)
    });
    assert_eq!(got, Reload::Refused(Failure::GpuBusy.into()));
    assert_eq!((waited, busy.count("load")), (1, 0));
    // A load that fails says so (with Retry) and is not tried smaller.
    let failing = Fake {
        load: Ran::Exited(1),
        models: m.models.clone(),
        ..Fake::new()
    };
    assert!(matches!(
        reload(&mut r, &failing, &p),
        Reload::Refused(NotPrepared::Refused(Failure::LoadFailed { .. }))
    ));
    assert_eq!(failing.count("load"), 1);
    // One that ran past its limit may still finish: it is ours to unload.
    let slow = Fake {
        load: Ran::TimedOut,
        models: m.models.clone(),
        ..Fake::new()
    };
    assert!(matches!(
        reload(&mut r, &slow, &p),
        Reload::Refused(NotPrepared::Refused(Failure::LoadTimedOut { .. }))
    ));
    assert_eq!(r.ours().collect::<Vec<_>>(), [p.api_id.as_str()]);
}

#[test]
fn only_this_apps_names_are_loaded_again_and_only_ours_are_ever_unloaded() {
    let r = route();
    let pid = std::process::id();
    for good in [
        format!("hideout-workbench-{pid}-1"),
        format!("hideout-workbench-{pid}-42"),
    ] {
        assert!(r.is_own_identifier(&good), "{good}");
    }
    for bad in [
        QWEN4.to_string(),
        "someone-else".to_string(),
        format!("hideout-workbench-{}-1", pid + 1),
        format!("hideout-workbench-{pid}-"),
        format!("hideout-workbench-{pid}-1x"),
        format!("xhideout-workbench-{pid}-1"),
        String::new(),
    ] {
        assert!(!r.is_own_identifier(&bad), "{bad:?}");
    }
    // Another app's instance of the same model, loaded beside ours, is never unloaded.
    let m = Fake::new();
    let (mut r, p) = loaded_route(&m);
    for model in m.models.borrow_mut().iter_mut() {
        if model["key"] == QWEN4 {
            model["loaded_instances"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id": "someone-else", "config": {"context_length": 8192}}));
        }
    }
    assert!(r.release(&m));
    let unloads: Vec<_> = m.runs().into_iter().filter(|r| r[0] == "unload").collect();
    assert_eq!(unloads, [vec!["unload".to_string(), p.api_id.clone()]]);
    assert!(
        m.is_loaded(QWEN4),
        "the other app's instance is still loaded"
    );
    // And with nothing of ours, nothing runs at all.
    assert!(!r.release(&m));
    assert_eq!(m.count("unload"), 1);
}

#[test]
fn an_unload_that_didnt_happen_is_remembered_and_never_left_half_done() {
    // No lock within the wait, or an unload that fails: the load stays in the record, so the
    // next release (or the idle one) tries again.
    let m = Fake::new();
    let (mut r, p) = loaded_route(&m);
    let held = Fake {
        lock_held: true,
        models: m.models.clone(),
        ..Fake::new()
    };
    assert!(!r.release(&held));
    assert_eq!(held.count("unload"), 0);
    assert_eq!(r.ours().collect::<Vec<_>>(), [p.api_id.as_str()]);
    let failing = Fake {
        unload: Ran::Exited(1),
        models: m.models.clone(),
        ..Fake::new()
    };
    r.release(&failing);
    assert_eq!(failing.count("unload"), 1);
    assert_eq!(r.ours().collect::<Vec<_>>(), [p.api_id.as_str()]);
    assert!(m.is_loaded(QWEN4));
    // The server answers and lists it gone: nothing to remember.
    let_go(&m);
    assert!(!r.release(&m));
    assert_eq!(r.ours().count(), 0);
    // The server doesn't answer: it is gone with it.
    let (mut r, _) = loaded_route(&m);
    m.up.set(false);
    assert!(!r.release(&m));
    assert_eq!(r.ours().count(), 0);
}
