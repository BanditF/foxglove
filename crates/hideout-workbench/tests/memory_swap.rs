//! W3-3 at the route: the swap of our own smaller load for the size a conversation asks for
//! (closes 1793), against a recorded machine: no server, no tool, no GPU, no lock file and no
//! clock are touched.
//!
//! What must hold:
//! - Only our own load, only when it is the model's one instance, is ever unloaded: another
//!   program's load and a model with a second instance are left as they are, with nothing run.
//! - One free-memory read; the larger size must fit in what is free plus what our load gives
//!   back; an unknown reading means no swap, never "fits".
//! - A hold (a reply, a tool, a card, another start) keeps the load and says Busy; the other idle
//!   engines are closed first and a failure to close them means no swap.
//! - Gaming mode and the reservation are read live before the lock, after it and between the
//!   unload and the load, each with nothing loaded after it; Stop likewise.
//! - One unload and one load; a failed Long load is never asked for again (Retry falls to
//!   Everyday), and a failed unload leaves the load as it was.
//! - An Everyday conversation on a Long load keeps its Everyday window; a message in a start
//!   that was short may upgrade it, once, never for another program's load.

use std::cell::{Cell, RefCell};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use hideout_acp::model::Failure;
use hideout_workbench::route_local::ladder::Cause;
use hideout_workbench::route_local::{
    Held, LocalRoute, LocalSpec, Machine, Memory, NotPrepared, Prepared, Ran, Step, Swap, Upgrade,
};
use serde_json::{json, Value};

const QWEN4: &str = "qwen/qwen4-35b-a3b";
const GIB: u64 = 1024 * 1024 * 1024;
const LONG: u64 = 1_048_576;
const EVERYDAY: u64 = 262_144;

type Hook = Box<dyn Fn(&Fake)>;

/// A machine that records what the route asks of it, in order.
struct Fake {
    models: RefCell<Vec<Value>>,
    free: Cell<Option<u64>>,
    gaming: Cell<bool>,
    reserved_file: Cell<bool>,
    /// What a load and an unload end as.
    load: Cell<Ran>,
    unload: Cell<Ran>,
    /// The order of what was asked: `list`, `free`, `lock`, `unload`, `load:<context>`.
    log: RefCell<Vec<String>>,
    /// Run when the event (a log word) happens, before its effect.
    hooks: RefCell<Vec<(String, Hook)>>,
}

impl Fake {
    fn new() -> Fake {
        Fake {
            models: RefCell::new(vec![json!({"key": QWEN4, "size_bytes": 21 * GIB,
                                             "loaded_instances": []})]),
            free: Cell::new(Some(30_000)),
            gaming: Cell::new(false),
            reserved_file: Cell::new(false),
            load: Cell::new(Ran::Exited(0)),
            unload: Cell::new(Ran::Exited(0)),
            log: RefCell::new(vec![]),
            hooks: RefCell::new(vec![]),
        }
    }

    fn hook(&self, event: &str, f: impl Fn(&Fake) + 'static) {
        self.hooks.borrow_mut().push((event.into(), Box::new(f)));
    }

    fn note(&self, event: &str) {
        self.log.borrow_mut().push(event.to_string());
        for (e, f) in self.hooks.borrow().iter() {
            if e == event {
                f(self);
            }
        }
    }

    fn count(&self, word: &str) -> usize {
        self.log
            .borrow()
            .iter()
            .filter(|l| l.as_str() == word || l.starts_with(&format!("{word}:")))
            .count()
    }

    fn log(&self) -> Vec<String> {
        self.log.borrow().clone()
    }

    fn clear_log(&self) {
        self.log.borrow_mut().clear();
    }

    fn instances(&self) -> Vec<String> {
        self.models.borrow()[0]["loaded_instances"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].as_str().unwrap().to_string())
            .collect()
    }

    /// Someone else's load of the model.
    fn other_loads(&self, id: &str, ctx: u64) {
        self.models.borrow_mut()[0]["loaded_instances"]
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
                self.note(&format!("load:{}", args[c + 1]));
                if self.load.get() == Ran::Exited(0) {
                    self.models.borrow_mut()[0]["loaded_instances"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"id": args[at + 1],
                                     "config": {"context_length": args[c + 1].parse::<u64>().unwrap()}}));
                }
                self.load.get()
            }
            "unload" => {
                self.note("unload");
                if self.unload.get() == Ran::Exited(0) {
                    self.models.borrow_mut()[0]["loaded_instances"]
                        .as_array_mut()
                        .unwrap()
                        .retain(|i| i["id"] != args[1].as_str());
                }
                self.unload.get()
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

fn scratch(name: &str) -> std::path::PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-swap-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A route with a recorded pass for Long on this model, 21 GiB file.
fn route(name: &str) -> LocalRoute {
    let dir = scratch(name);
    std::fs::write(
        dir.join("local-models.toml"),
        format!(
            "version = 1\n\n[[model]]\nid = \"{QWEN4}\"\nlong_context = {LONG}\n\n[model.recall]\nlong_context = {LONG}\nfile_bytes = {}\nresult = \"pass\"\nat = 1765400000\n",
            21 * GIB
        ),
    )
    .unwrap();
    LocalRoute::new(LocalSpec::shipped()).with_models(dir.join("local-models.toml"))
}

fn no_stop() -> AtomicBool {
    AtomicBool::new(false)
}

fn start(r: &mut LocalRoute, m: &Fake, memory: Memory) -> Prepared {
    r.prepare_with(m, false, &no_stop(), &mut |_| {}, memory)
        .map_err(|e| format!("{e:?}"))
        .unwrap()
}

/// A start that may swap; `busy` and `close` are what the caller says.
fn swap(
    r: &mut LocalRoute,
    m: &Fake,
    memory: Memory,
    busy: bool,
    close: &dyn Fn() -> bool,
) -> Result<Prepared, NotPrepared> {
    let b = move || busy;
    let sw = Swap {
        busy: &b,
        close_idle: close,
    };
    r.prepare_full(m, false, &no_stop(), &mut |_| {}, memory, Some(&sw))
}

fn yes() -> bool {
    true
}

/// Our own load at the everyday size, with room for Long to fit once it is given back (the
/// need at 1M is 45,216 MiB, our 262K gives back 28,200: 17,016 must be free).
fn ours_at_everyday(name: &str) -> (LocalRoute, Fake, Prepared) {
    let mut r = route(name);
    let m = Fake::new();
    let p = start(&mut r, &m, Memory::Everyday);
    assert_eq!((p.load, p.long), (EVERYDAY, Some(LONG)), "{p:?}");
    m.clear_log();
    m.free.set(Some(20_000));
    (r, m, p)
}

#[test]
fn a_larger_ask_swaps_our_smaller_load_once_counting_what_it_gives_back() {
    let (mut r, m, first) = ours_at_everyday("fits");
    let p = swap(&mut r, &m, Memory::Long, false, &yes).unwrap();
    assert_eq!(
        m.log(),
        ["list", "free", "lock", "unload", "load:1048576", "list"],
        "one read of the free memory, one unload, one load"
    );
    assert_eq!((p.load, p.context), (LONG, LONG));
    assert!(p.short.is_none() && p.own);
    assert_ne!(p.api_id, first.api_id, "a new identifier");
    assert_eq!(
        m.instances(),
        std::slice::from_ref(&p.api_id),
        "the old load is gone"
    );
    assert_eq!(r.ours().count(), 1, "only the new one is remembered");
}

#[test]
fn a_size_that_does_not_fit_keeps_the_load_and_says_memory() {
    let (mut r, m, _) = ours_at_everyday("nofit");
    m.free.set(Some(10_000));
    let p = swap(&mut r, &m, Memory::Long, false, &yes).unwrap();
    assert_eq!(m.log(), ["list", "free"], "nothing run, nothing locked");
    assert_eq!((p.load, p.context), (EVERYDAY, EVERYDAY));
    let s = p.short.expect("the line");
    assert_eq!((s.asked, s.got, s.cause), (LONG, EVERYDAY, Cause::Memory));
}

#[test]
fn an_unknown_reading_is_never_fits() {
    let (mut r, m, _) = ours_at_everyday("unknown");
    m.free.set(None);
    let p = swap(&mut r, &m, Memory::Long, false, &yes).unwrap();
    assert_eq!(m.count("free"), 1);
    assert_eq!(m.count("unload") + m.count("load"), 0, "{:?}", m.log());
    assert_eq!(p.load, EVERYDAY);
}

#[test]
fn a_start_that_may_not_swap_uses_the_load_as_it_is() {
    let (mut r, m, _) = ours_at_everyday("noswap");
    let p = r
        .prepare_with(&m, false, &no_stop(), &mut |_| {}, Memory::Long)
        .unwrap();
    assert_eq!(m.log(), ["list"], "not even a free read");
    assert_eq!(p.short.unwrap().cause, Cause::Memory);
}

#[test]
fn another_programs_load_and_a_second_instance_are_never_touched() {
    // Another program loaded it: used as it is, said as theirs.
    let mut r = route("other");
    let m = Fake::new();
    m.other_loads("someone-else", EVERYDAY);
    m.free.set(Some(60_000));
    let p = swap(&mut r, &m, Memory::Long, false, &yes).unwrap();
    assert_eq!(m.log(), ["list"], "{:?}", m.log());
    assert_eq!(p.short.unwrap().cause, Cause::Loaded);
    assert!(!p.own);
    // Ours and theirs together: the model is not ours to swap.
    let (mut r, m, _) = ours_at_everyday("two");
    m.other_loads("someone-else", EVERYDAY);
    swap(&mut r, &m, Memory::Long, false, &yes).unwrap();
    assert_eq!(m.count("unload") + m.count("load") + m.count("lock"), 0);
    assert_eq!(m.instances().len(), 2);
}

#[test]
fn something_holding_the_model_keeps_it_and_says_busy_and_the_idle_engines_stay() {
    let (mut r, m, _) = ours_at_everyday("busy");
    let closed = Cell::new(0);
    let close = || {
        closed.set(closed.get() + 1);
        true
    };
    let p = swap(&mut r, &m, Memory::Long, true, &close).unwrap();
    assert_eq!(
        closed.get(),
        0,
        "nothing is closed for a swap that won't happen"
    );
    assert_eq!(m.count("unload") + m.count("load") + m.count("lock"), 0);
    let s = p.short.unwrap();
    assert_eq!((s.cause, s.asked, s.got), (Cause::Busy, LONG, EVERYDAY));
    // The same state with nothing holding it swaps.
    swap(&mut r, &m, Memory::Long, false, &close).unwrap();
    assert_eq!(closed.get(), 1);
}

#[test]
fn a_hold_that_begins_while_the_lock_is_waited_for_unloads_nothing() {
    let (mut r, m, _) = ours_at_everyday("busy-late");
    let reads = Cell::new(0);
    let b = || {
        reads.set(reads.get() + 1);
        // The first look says free; once the lock is taken a reply has begun.
        reads.get() > 1
    };
    let sw = Swap {
        busy: &b,
        close_idle: &yes,
    };
    let p = r
        .prepare_full(&m, false, &no_stop(), &mut |_| {}, Memory::Long, Some(&sw))
        .unwrap();
    assert_eq!(m.count("lock"), 1);
    assert_eq!(m.count("unload") + m.count("load"), 0, "{:?}", m.log());
    assert_eq!(p.short.unwrap().cause, Cause::Busy);
}

#[test]
fn other_idle_engines_are_closed_only_once_the_lock_is_had_and_a_failure_to_close_means_no_swap() {
    let (mut r, m, _) = ours_at_everyday("close-order");
    let close = || {
        m.note("close");
        true
    };
    swap(&mut r, &m, Memory::Long, false, &close).unwrap();
    let all = m.log();
    let at = |w: &str| all.iter().position(|l| l == w).unwrap();
    assert_eq!(m.count("close"), 1);
    assert!(
        at("free") < at("lock") && at("lock") < at("close") && at("close") < at("unload"),
        "no other conversation's engine is closed before the lock: {all:?}"
    );

    // A close that can't be done: nothing is unloaded and the lock is let go.
    let (mut r, m, _) = ours_at_everyday("close-fails");
    let p = swap(&mut r, &m, Memory::Long, false, &|| false).unwrap();
    assert_eq!(m.count("unload") + m.count("load"), 0);
    assert_eq!(p.load, EVERYDAY);

    // No swap, no close: a swap that doesn't fit (or is busy) closes nobody's engine.
    let (mut r, m, _) = ours_at_everyday("close-never");
    m.free.set(Some(10_000));
    swap(&mut r, &m, Memory::Long, false, &|| {
        m.note("close");
        true
    })
    .unwrap();
    assert_eq!(m.count("close") + m.count("lock"), 0);
}

#[test]
fn gaming_mode_at_every_step_loads_nothing() {
    // Before the lock (right after the free read), after it, and between the unload and the load.
    for when in ["free", "lock", "unload"] {
        let (mut r, m, _) = ours_at_everyday(&format!("gaming-{when}"));
        m.hook(when, |f| f.gaming.set(true));
        let out = swap(&mut r, &m, Memory::Long, false, &yes);
        assert_eq!(
            out.unwrap_err(),
            NotPrepared::Refused(Failure::Gaming),
            "at {when}"
        );
        assert_eq!(
            m.count("load"),
            0,
            "a load ran after gaming at {when}: {:?}",
            m.log()
        );
        // The unload is the only thing that may have run, and only at the last step.
        assert_eq!(m.count("unload"), usize::from(when == "unload"), "{when}");
    }
}

#[test]
fn the_reservation_at_every_step_loads_nothing() {
    for when in ["free", "lock", "unload"] {
        let (mut r, m, _) = ours_at_everyday(&format!("reserved-{when}"));
        m.hook(when, |f| f.reserved_file.set(true));
        let out = swap(&mut r, &m, Memory::Long, false, &yes);
        assert_eq!(
            out.unwrap_err(),
            NotPrepared::Refused(Failure::GpuReserved {
                during_reply: false
            }),
            "at {when}"
        );
        assert_eq!(m.count("load"), 0, "at {when}: {:?}", m.log());
        assert_eq!(m.count("unload"), usize::from(when == "unload"), "{when}");
    }
}

/// A swap with `stop` pressed when the fake hears `when` (during the swap, not before it).
fn stopped_at(when: &str) -> (LocalRoute, Fake, Prepared, Result<Prepared, NotPrepared>) {
    let (mut r, m, first) = ours_at_everyday(&format!("stop-{when}"));
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let pressed = stop.clone();
    m.hook(when, move |_| {
        pressed.store(true, std::sync::atomic::Ordering::SeqCst)
    });
    let b = || false;
    let sw = Swap {
        busy: &b,
        close_idle: &yes,
    };
    let out = r.prepare_full(&m, false, &stop, &mut |_| {}, Memory::Long, Some(&sw));
    (r, m, first, out)
}

#[test]
fn stop_before_the_unload_unloads_and_loads_nothing_and_the_next_start_finds_the_load() {
    for when in ["free", "lock"] {
        let (mut r, m, first, out) = stopped_at(when);
        assert_eq!(out.unwrap_err(), NotPrepared::Stopped, "{when}");
        assert_eq!(
            m.count("unload") + m.count("load"),
            0,
            "{when}: {:?}",
            m.log()
        );
        assert_eq!(
            m.instances(),
            std::slice::from_ref(&first.api_id),
            "{when}: still loaded"
        );
        // The next Send (the warm-up is Cold after a Stop) takes the load as it is.
        m.clear_log();
        let p = start(&mut r, &m, Memory::Everyday);
        assert!(p.own && p.load == EVERYDAY, "{when}");
        assert_eq!(m.instances(), std::slice::from_ref(&first.api_id), "{when}");
        assert_eq!(m.count("load") + m.count("unload"), 0, "{when}");
    }
}

#[test]
fn stop_after_the_unload_still_loads_so_the_model_is_never_left_unloaded() {
    let (_, m, first, out) = stopped_at("unload");
    let p = out.expect("the swap finishes");
    assert_eq!((p.load, m.count("unload"), m.count("load")), (LONG, 1, 1));
    assert_ne!(p.api_id, first.api_id);
    assert_eq!(m.instances(), std::slice::from_ref(&p.api_id));
}

#[test]
fn an_unload_that_fails_leaves_the_load_as_it_was_and_loads_nothing() {
    let (mut r, m, first) = ours_at_everyday("unload-fails");
    m.unload.set(Ran::Exited(1));
    let p = swap(&mut r, &m, Memory::Long, false, &yes).unwrap();
    assert_eq!(m.count("unload"), 1);
    assert_eq!(m.count("load"), 0);
    assert_eq!(m.instances(), [first.api_id]);
    assert_eq!(p.load, EVERYDAY);
}

#[test]
fn a_failed_long_load_is_asked_once_and_retry_falls_to_everyday_with_the_memory_line() {
    let (mut r, m, _) = ours_at_everyday("long-fails");
    m.load.set(Ran::Exited(1));
    let out = swap(&mut r, &m, Memory::Long, false, &yes);
    assert!(
        matches!(out, Err(NotPrepared::Refused(Failure::LoadFailed { .. }))),
        "{out:?}"
    );
    assert_eq!(
        m.count("load:1048576"),
        1,
        "one load, never retried smaller"
    );
    // Retry: the load works now, but Long counts as not fitting until the app restarts.
    m.load.set(Ran::Exited(0));
    m.free.set(Some(60_000));
    let p = swap(&mut r, &m, Memory::Long, false, &yes).unwrap();
    assert_eq!(
        m.count("load:1048576"),
        1,
        "Long is not asked again: {:?}",
        m.log()
    );
    assert_eq!(p.load, EVERYDAY);
    let s = p.short.expect("the Memory line");
    // The words say the truth (a failed load, restart), never "free memory": a fourth cause.
    assert_eq!((s.cause, s.asked), (Cause::LongFailed, LONG));
    // And a further message doesn't loop at 1M either, nor read the free memory for it.
    let reads = m.count("free");
    let again = swap(&mut r, &m, Memory::Long, false, &yes).unwrap();
    assert_eq!(m.count("load:1048576"), 1);
    assert_eq!(
        m.count("free"),
        reads,
        "no read for a size that won't be tried"
    );
    assert_eq!(again.short.unwrap().cause, Cause::LongFailed);
    // A fresh start (nothing loaded) goes to Everyday and says the same.
    let mut fresh = route("long-fails-fresh");
    let m3 = Fake::new();
    m3.free.set(Some(60_000));
    m3.load.set(Ran::Exited(1));
    assert!(fresh
        .prepare_with(&m3, false, &no_stop(), &mut |_| {}, Memory::Long)
        .is_err());
    m3.load.set(Ran::Exited(0));
    let p = start(&mut fresh, &m3, Memory::Long);
    assert_eq!(
        (p.load, p.short.map(|s| s.cause)),
        (EVERYDAY, Some(Cause::LongFailed))
    );
    assert_eq!(m3.count("load:1048576"), 1);
    // A new app (a new route) asks again.
    let mut again = route("long-fails-restart");
    let m2 = Fake::new();
    m2.free.set(Some(60_000));
    assert_eq!(start(&mut again, &m2, Memory::Long).load, LONG);
}

#[test]
fn an_everyday_conversation_on_a_long_load_keeps_its_everyday_window() {
    let mut r = route("everyday-on-long");
    let m = Fake::new();
    m.free.set(Some(60_000));
    let long = start(&mut r, &m, Memory::Long);
    assert_eq!((long.load, long.context), (LONG, LONG));
    m.clear_log();
    let p = start(&mut r, &m, Memory::Everyday);
    assert_eq!(m.log(), ["list"], "no second copy");
    assert_eq!((p.load, p.context), (LONG, EVERYDAY));
    assert!(p.short.is_none(), "it got what it asked");
    let env = p.env(&LocalSpec::shipped());
    let window = env
        .iter()
        .find(|(k, _)| k == "CLAUDE_CODE_MAX_CONTEXT_TOKENS")
        .map(|(_, v)| v.as_str());
    assert_eq!(window, Some("262144"));
    // The same conversation seen from the Long one's side is the whole load.
    assert_eq!(long.for_memory(Memory::Long).context, LONG);
    assert_eq!(long.for_memory(Memory::Everyday).context, EVERYDAY);
}

#[test]
fn a_message_in_a_short_start_upgrades_once_and_only_our_own_load() {
    let (mut r, m, p) = ours_at_everyday("upgrade");
    let b = || false;
    let sw = Swap {
        busy: &b,
        close_idle: &yes,
    };
    let steps = RefCell::new(Vec::<Step>::new());
    let up = r.upgrade(&m, false, &no_stop(), &p, Memory::Long, &sw, &mut |s| {
        steps.borrow_mut().push(s)
    });
    let Upgrade::Done(np) = up else {
        panic!("{up:?}")
    };
    assert_eq!(np.load, LONG);
    assert_eq!(m.count("free"), 1, "one read");
    assert_eq!((m.count("unload"), m.count("load")), (1, 1));
    assert!(steps
        .borrow()
        .iter()
        .any(|s| matches!(s, Step::Loading { .. })));
    // Nothing more to give: the same ask again is nothing.
    m.clear_log();
    assert_eq!(
        r.upgrade(&m, false, &no_stop(), &np, Memory::Long, &sw, &mut |_| {}),
        Upgrade::No
    );
    assert_eq!(
        m.log(),
        Vec::<String>::new(),
        "no read for a start that wasn't short"
    );
}

#[test]
fn an_upgrade_that_does_not_fit_or_is_not_ours_or_is_in_a_game_changes_nothing() {
    let (mut r, m, p) = ours_at_everyday("upgrade-no");
    let b = || false;
    let sw = Swap {
        busy: &b,
        close_idle: &yes,
    };
    m.free.set(Some(10_000));
    assert_eq!(
        r.upgrade(&m, false, &no_stop(), &p, Memory::Long, &sw, &mut |_| {}),
        Upgrade::No
    );
    assert_eq!(m.count("free"), 1);
    assert_eq!(m.count("unload") + m.count("load"), 0);

    // Another program's load: no list, no read, nothing.
    let mut theirs = p.clone();
    theirs.own = false;
    m.clear_log();
    assert_eq!(
        r.upgrade(
            &m,
            false,
            &no_stop(),
            &theirs,
            Memory::Long,
            &sw,
            &mut |_| {}
        ),
        Upgrade::No
    );
    assert_eq!(m.log(), Vec::<String>::new());

    // Gaming mode began: refused with its words, nothing run.
    m.free.set(Some(20_000));
    m.gaming.set(true);
    assert_eq!(
        r.upgrade(&m, false, &no_stop(), &p, Memory::Long, &sw, &mut |_| {}),
        Upgrade::Refused(NotPrepared::Refused(Failure::Gaming))
    );
    assert_eq!(m.count("unload") + m.count("load"), 0);
}

#[test]
fn nothing_is_offered_without_a_pass_so_an_ask_for_long_swaps_for_nothing() {
    // No model file: Long is the everyday size, and a start of ours at it never swaps.
    let mut r = LocalRoute::new(LocalSpec::shipped());
    let m = Fake::new();
    let first = start(&mut r, &m, Memory::Everyday);
    assert_eq!(first.long, None);
    m.clear_log();
    m.free.set(Some(60_000));
    let p = swap(&mut r, &m, Memory::Long, false, &yes).unwrap();
    assert_eq!(m.log(), ["list"]);
    assert_eq!(p.load, EVERYDAY);
}

fn models_path(name: &str) -> std::path::PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.parent()
        .unwrap()
        .join(format!(
            "hideout-workbench-swap-{name}-{}",
            std::process::id()
        ))
        .join("local-models.toml")
}

fn upgrade_of(r: &mut LocalRoute, m: &Fake, p: &Prepared) -> Upgrade {
    let b = || false;
    let sw = Swap {
        busy: &b,
        close_idle: &yes,
    };
    r.upgrade(m, false, &no_stop(), p, Memory::Long, &sw, &mut |_| {})
}

#[test]
fn an_upgrade_reads_the_pass_against_the_fresh_list_and_asks_the_size_the_pass_names_now() {
    // The model file on this PC was replaced since the start's list: the pass is for another
    // file, so Long is not asked for at this message.
    let (mut r, m, p) = ours_at_everyday("fresh-file");
    m.models.borrow_mut()[0]["size_bytes"] = json!(20 * GIB);
    assert_eq!(upgrade_of(&mut r, &m, &p), Upgrade::No);
    assert_eq!(m.count("free") + m.count("unload") + m.count("load"), 0);

    // The pass now names another Long size: that size is what is loaded, not the start's.
    let (mut r, m, p) = ours_at_everyday("fresh-size");
    std::fs::write(
        models_path("fresh-size"),
        format!(
            "version = 1\n\n[[model]]\nid = \"{QWEN4}\"\nlong_context = 524288\n\n[model.recall]\nlong_context = 524288\nfile_bytes = {}\nresult = \"pass\"\nat = 1765400000\n",
            21 * GIB
        ),
    )
    .unwrap();
    let Upgrade::Done(np) = upgrade_of(&mut r, &m, &p) else {
        panic!("{:?}", m.log())
    };
    assert_eq!(np.load, 524_288, "{:?}", m.log());
    assert_eq!(m.count("load:524288"), 1);
}

#[test]
fn an_upgrade_with_two_instances_loaded_touches_nothing() {
    let (mut r, m, p) = ours_at_everyday("upgrade-two");
    m.other_loads("someone-else", EVERYDAY);
    m.clear_log();
    assert_eq!(upgrade_of(&mut r, &m, &p), Upgrade::No);
    assert_eq!(
        m.count("free") + m.count("lock") + m.count("unload") + m.count("load"),
        0
    );
    assert_eq!(m.instances().len(), 2);
}

#[test]
fn an_upgrade_after_a_failed_long_load_is_not_made() {
    let (mut r, m, p) = ours_at_everyday("upgrade-failed");
    m.load.set(Ran::Exited(1));
    let first = upgrade_of(&mut r, &m, &p);
    assert!(matches!(first, Upgrade::Refused(_)), "{first:?}");
    // The failed load left nothing loaded; a fresh Everyday start finds Long counted as failed.
    m.load.set(Ran::Exited(0));
    m.free.set(Some(60_000));
    let p2 = start(&mut r, &m, Memory::Long);
    assert_eq!(p2.short.unwrap().cause, Cause::LongFailed);
    m.clear_log();
    assert_eq!(upgrade_of(&mut r, &m, &p2), Upgrade::No);
    assert_eq!(m.count("load") + m.count("unload") + m.count("free"), 0);
}
