//! SD2: the ownership record `local-loads.json` and the take-over at start. Window-free and
//! mock-only: a recorded machine standing in for the model server, its `lms` tool and the process
//! table, a hand-set clock, scratch folders next to the test binary (never %TEMP%). No GPU, no
//! LM Studio, no `lms`, no window, no process is looked at for real.
//!
//! What must hold:
//! - The record is written when a load is made, updated when one is gone and removed when nothing
//!   is left; an unload that fails leaves its entry; a quit's release does the same.
//! - A damaged, too big or odd file is set aside as `.bad` (never deleted) and nothing is adopted;
//!   an entry with a name that isn't ours is left out, and nothing named in the file is used
//!   before it is checked against `hideout-workbench-{pid}-{n}`.
//! - At start, a leftover load that is still listed under its exact identifier and whose old
//!   process is gone (or whose id is another process now: a different start time) is adopted and
//!   spins down on the ordinary idle timer; one whose process is alive is never touched; one that
//!   is no longer listed is dropped; a model loaded under any other name is never touched; a list
//!   that can't be read adopts nothing and keeps the record.
//! - Gaming mode or the reservation at any step: nothing loads, and an adopted model goes by the
//!   reservation's own path when no turn runs.
//! - (SD7) A quit, the idle spindown and the take-over unload only our own loads, by identifier,
//!   before any server stop is asked for; another app's model is never unloaded and the server is
//!   then never asked to stop; the Workbench runs no server or daemon command and never
//!   `unload --all`; a quit whose unload hangs, fails or gets no lock is bounded and keeps the
//!   record.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use hideout_workbench::route_local::record::{self, Entry};
use hideout_workbench::route_local::warm::{Ask, Server, Warm, Warmth};
use hideout_workbench::route_local::{Held, LocalRoute, LocalSpec, Machine, Proc, Ran};
use serde_json::{json, Value};

const QWEN4: &str = "qwen/qwen4-35b-a3b";
const OTHER: &str = "qwen/qwen3.8-27b";
const WAIT: Duration = Duration::from_secs(10);
/// This process's start time as the fake process table says it.
const ME_STARTED: u64 = 1_000;
/// A dead Workbench's process id and its start time.
const OLD_PID: u32 = 4242;
const OLD_STARTED: u64 = 777;

/// The server, its tool and the process table.
#[derive(Default)]
struct Fake {
    up: AtomicBool,
    /// (model, instance id), in the order loaded.
    loaded: Mutex<Vec<(String, String)>>,
    runs: Mutex<Vec<Vec<String>>>,
    gaming: AtomicBool,
    reserved_file: AtomicBool,
    /// Unloads fail while this is set.
    unload_fails: AtomicBool,
    /// (SD7) Unloads are still running at their limit while this is set.
    unload_hangs: AtomicBool,
    /// (SD7) The GPU lock is not had while this is set.
    no_lock: AtomicBool,
    /// (SD7) The limits the route asked for: ("tool <verb>" or "lock", limit).
    limits: Mutex<Vec<(String, Duration)>>,
    /// (SD7) What happened, in order: "unload <id>" when one ran, "list" for each list read.
    events: Mutex<Vec<String>>,
    /// Process id -> state; an id that isn't here is gone.
    procs: Mutex<BTreeMap<u32, Proc>>,
    /// Run during a list read.
    on_list: Mutex<Option<Box<dyn FnMut() + Send>>>,
    lists: Mutex<usize>,
    /// What the server answers instead of its list (a 200 of the wrong shape).
    body: Mutex<Option<Value>>,
    /// Told after every run of the tool, so a test waits for an event, not for time.
    ran: (Mutex<()>, Condvar),
}

impl Fake {
    fn new() -> Arc<Fake> {
        let f = Arc::new(Fake::default());
        f.up.store(true, Ordering::SeqCst);
        f
    }

    fn load_as(&self, model: &str, instance: &str) {
        self.loaded
            .lock()
            .unwrap()
            .push((model.to_string(), instance.to_string()));
    }

    fn is_loaded(&self, instance: &str) -> bool {
        self.loaded
            .lock()
            .unwrap()
            .iter()
            .any(|(_, i)| i == instance)
    }

    fn runs(&self) -> Vec<Vec<String>> {
        self.runs.lock().unwrap().clone()
    }

    fn count(&self, verb: &str) -> usize {
        self.runs().iter().filter(|r| r[0] == verb).count()
    }

    /// Waits (told by every run of the tool, never slept) until `done` holds.
    fn until(&self, what: &str, done: impl Fn() -> bool) {
        let (m, cv) = &self.ran;
        let end = Instant::now() + WAIT;
        let mut g = m.lock().unwrap();
        while !done() {
            let left = end.saturating_duration_since(Instant::now());
            let (next, t) = cv.wait_timeout(g, left).unwrap();
            g = next;
            assert!(!t.timed_out() || done(), "{what}");
        }
    }

    fn proc(&self, pid: u32, p: Proc) {
        self.procs.lock().unwrap().insert(pid, p);
    }
}

impl Machine for Fake {
    fn list(&self, _limit: Duration) -> Option<Value> {
        *self.lists.lock().unwrap() += 1;
        self.events.lock().unwrap().push("list".into());
        if let Some(f) = self.on_list.lock().unwrap().as_mut() {
            f();
        }
        if !self.up.load(Ordering::SeqCst) {
            return None;
        }
        if let Some(b) = self.body.lock().unwrap().clone() {
            return Some(b);
        }
        let loaded = self.loaded.lock().unwrap();
        let of = |model: &str| -> Vec<Value> {
            loaded
                .iter()
                .filter(|(m, _)| m == model)
                .map(|(_, i)| json!({"id": i, "config": {"context_length": 262_144}}))
                .collect()
        };
        Some(json!({"models": [
            {"key": QWEN4, "size_bytes": 21u64 << 30, "loaded_instances": of(QWEN4)},
            {"key": OTHER, "size_bytes": 17u64 << 30, "loaded_instances": of(OTHER)},
        ]}))
    }

    fn tool_present(&self) -> bool {
        true
    }

    fn run_tool(&self, args: &[String], limit: Duration) -> Ran {
        self.runs.lock().unwrap().push(args.to_vec());
        self.limits
            .lock()
            .unwrap()
            .push((format!("tool {}", args[0]), limit));
        match args[0].as_str() {
            "load" => {
                let at = args.iter().position(|a| a == "--identifier").unwrap();
                self.load_as(&args[1], &args[at + 1]);
            }
            "unload" => {
                self.events
                    .lock()
                    .unwrap()
                    .push(format!("unload {}", args[1]));
                if self.unload_hangs.load(Ordering::SeqCst) {
                    return Ran::TimedOut;
                }
                if self.unload_fails.load(Ordering::SeqCst) {
                    return Ran::Exited(1);
                }
                self.loaded.lock().unwrap().retain(|(_, i)| *i != args[1]);
            }
            _ => {}
        }
        drop(self.ran.0.lock().unwrap());
        self.ran.1.notify_all();
        Ran::Exited(0)
    }

    fn free_vram_mib(&self) -> Option<u64> {
        Some(30_000)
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

    fn process(&self, pid: u32) -> Proc {
        if pid == std::process::id() {
            return Proc::Running {
                started: ME_STARTED,
            };
        }
        self.procs
            .lock()
            .unwrap()
            .get(&pid)
            .copied()
            .unwrap_or(Proc::Gone)
    }

    fn lock(&self, _purpose: &str, wait: Duration, _waiting: &mut dyn FnMut()) -> Option<Held> {
        self.limits.lock().unwrap().push(("lock".into(), wait));
        if self.no_lock.load(Ordering::SeqCst) {
            return None;
        }
        Some(Held::new(()))
    }
}

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-ownership-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn file(dir: &Path) -> PathBuf {
    dir.join(record::FILE)
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// The identifier a Workbench of process `pid` gave its `n`th load.
fn ident(pid: u32, n: u64) -> String {
    format!("hideout-workbench-{pid}-{n}")
}

/// One entry of a record as a dead Workbench left it.
fn old(n: u64) -> Value {
    entry_json(&ident(OLD_PID, n), QWEN4, OLD_PID, Some(OLD_STARTED))
}

fn entry_json(identifier: &str, model: &str, pid: u32, started: Option<u64>) -> Value {
    json!({"identifier": identifier, "model": model, "context": 262_144,
           "loaded_at": 1_700_000_000u64, "pid": pid, "pid_started": started})
}

fn write_record(dir: &Path, loads: Vec<Value>) {
    std::fs::write(
        file(dir),
        serde_json::to_string(&json!({"version": 1, "loads": loads})).unwrap(),
    )
    .unwrap();
}

fn read_record(dir: &Path) -> Vec<Entry> {
    let v: Value = serde_json::from_slice(&std::fs::read(file(dir)).unwrap()).unwrap();
    assert_eq!(v["version"], 1);
    serde_json::from_value(v["loads"].clone()).unwrap()
}

fn route(dir: &Path) -> LocalRoute {
    LocalRoute::new(LocalSpec::shipped()).with_record(file(dir))
}

fn stop() -> AtomicBool {
    AtomicBool::new(false)
}

fn load_one(r: &mut LocalRoute, f: &Fake) -> String {
    let p = r.prepare(f, false, &stop(), &mut |_| {}).expect("loads");
    p.api_id
}

// ---- the record -------------------------------------------------------------------------

/// (#1883) The workspace id is additive: a load without one is the default workspace and is
/// written as before; one with an id keeps it; an odd value never drops the load.
#[test]
fn a_loads_workspace_id_is_optional_kept_and_read_leniently() {
    let dir = scratch("ws");
    let mut new = old(2);
    new["ws"] = json!("art_2-b");
    let mut odd = old(3);
    odd["ws"] = json!(7);
    write_record(&dir, vec![old(1), new, odd]);
    let spec = LocalSpec::shipped();
    let mut r = record::Record::new(file(&dir));
    assert!(matches!(r.open(&spec), record::Read::Entries(e, 0) if e.len() == 3));
    r.save();
    let v: Value = serde_json::from_slice(&std::fs::read(file(&dir)).unwrap()).unwrap();
    assert!(v["loads"][0].get("ws").is_none());
    assert_eq!(v["loads"][1]["ws"], "art_2-b");
    assert!(
        v["loads"][2].get("ws").is_none(),
        "an odd value is the default"
    );
    let mut r = record::Record::new(file(&dir));
    r.open(&spec);
    let again = serde_json::to_value(&r.entries[1]).unwrap();
    assert_eq!(again["ws"], "art_2-b");
}

#[test]
fn the_record_is_written_on_a_load_updated_on_an_unload_and_removed_when_empty() {
    let dir = scratch("write");
    let f = Fake::new();
    let mut r = route(&dir);
    assert!(!file(&dir).exists(), "nothing before the first load");

    let first = load_one(&mut r, &f);
    let got = read_record(&dir);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].identifier, first);
    assert_eq!(got[0].model, QWEN4);
    assert_eq!(got[0].context, 262_144);
    assert_eq!(got[0].pid, std::process::id());
    assert_eq!(got[0].pid_started, Some(ME_STARTED));
    assert!(got[0].loaded_at > 1_600_000_000, "a time in seconds");
    // Nothing but the record: no temporary file is left behind.
    assert_eq!(names(&dir), [record::FILE]);

    // The server let it go (its own TTL); the next Send loads again: two entries.
    f.loaded.lock().unwrap().clear();
    let second = load_one(&mut r, &f);
    assert_ne!(first, second);
    let ids: Vec<String> = read_record(&dir)
        .into_iter()
        .map(|e| e.identifier)
        .collect();
    assert_eq!(ids, [first.clone(), second.clone()]);
    assert!(
        names(&dir).contains(&format!("{}.bak", record::FILE)),
        "the old file is kept as .bak"
    );

    // An unload that fails leaves its entry (and the model).
    f.unload_fails.store(true, Ordering::SeqCst);
    assert!(r.release(&*f));
    assert!(f.is_loaded(&second));
    let ids: Vec<String> = read_record(&dir)
        .into_iter()
        .map(|e| e.identifier)
        .collect();
    assert_eq!(
        ids,
        std::slice::from_ref(&second),
        "the one the server doesn't list is forgotten; the one that stays loaded stays recorded"
    );

    // The next release works: the entry goes, and the file with it.
    f.unload_fails.store(false, Ordering::SeqCst);
    assert!(r.release(&*f));
    assert!(!f.is_loaded(&second));
    assert!(!file(&dir).exists(), "removed when empty");
    assert!(
        names(&dir).is_empty(),
        "the .bak goes with it: {:?}",
        names(&dir)
    );
}

#[test]
fn a_quit_that_cannot_unload_keeps_its_entries_for_the_next_start() {
    let dir = scratch("quit");
    let f = Fake::new();
    let mut r = route(&dir);
    let id = load_one(&mut r, &f);
    f.unload_fails.store(true, Ordering::SeqCst);
    r.release(&*f); // what the service's shutdown calls
    assert!(f.is_loaded(&id));
    assert_eq!(read_record(&dir).len(), 1, "still recorded");
    // This process's own entry is no leftover to adopt.
    assert_eq!(route(&dir).adopt(&*f).taken, 0);
    // A quit that works clears it.
    f.unload_fails.store(false, Ordering::SeqCst);
    r.release(&*f);
    assert!(!f.is_loaded(&id));
    assert!(!file(&dir).exists());

    // The server not answering at quit: the model's fate isn't known, so it stays recorded for
    // the next start to look at (a missing reading is never "not loaded").
    let dir = scratch("quit-down");
    let mut r = route(&dir);
    load_one(&mut r, &f);
    f.up.store(false, Ordering::SeqCst);
    r.release(&*f);
    assert_eq!(read_record(&dir).len(), 1);
}

#[test]
fn a_route_with_no_data_folder_keeps_no_record() {
    let f = Fake::new();
    let mut r = LocalRoute::new(LocalSpec::shipped());
    load_one(&mut r, &f);
    assert!(r.recorded().is_empty());
    assert_eq!(r.adopt(&*f).taken, 0);
}

// ---- damaged, big, odd and foreign ------------------------------------------------------

#[test]
fn a_damaged_file_is_set_aside_and_nothing_is_adopted() {
    let dir = scratch("damaged");
    let f = Fake::new();
    f.load_as(QWEN4, &ident(OLD_PID, 1));
    std::fs::write(file(&dir), b"{ this is not json").unwrap();
    let mut r = route(&dir);
    assert_eq!(r.adopt(&*f).taken, 0);
    assert!(f.runs().is_empty(), "nothing unloaded: {:?}", f.runs());
    assert!(f.is_loaded(&ident(OLD_PID, 1)));
    assert!(!file(&dir).exists());
    assert_eq!(names(&dir), [format!("{}.bad", record::FILE)]);
    assert_eq!(
        std::fs::read(dir.join(format!("{}.bad", record::FILE))).unwrap(),
        b"{ this is not json",
        "the bytes are kept"
    );
    // A second damaged file never replaces the first .bad.
    std::fs::write(file(&dir), b"[1,2,3]").unwrap();
    let _ = route(&dir);
    assert_eq!(names(&dir).len(), 2, "{:?}", names(&dir));
    // The app goes on: the next load writes a good record.
    f.loaded.lock().unwrap().clear();
    let mut r = route(&dir);
    load_one(&mut r, &f);
    assert_eq!(read_record(&dir).len(), 1);
}

#[test]
fn an_oversized_file_is_set_aside_and_never_read_whole() {
    let dir = scratch("big");
    let f = Fake::new();
    f.load_as(QWEN4, &ident(OLD_PID, 1));
    let pad = "x".repeat(70 * 1024);
    std::fs::write(
        file(&dir),
        serde_json::to_string(&json!({"version": 1, "loads": [old(1)], "pad": pad})).unwrap(),
    )
    .unwrap();
    let mut r = route(&dir);
    assert_eq!(r.adopt(&*f).taken, 0);
    assert!(f.runs().is_empty());
    assert_eq!(names(&dir), [format!("{}.bad", record::FILE)]);
}

#[test]
fn an_odd_file_is_set_aside() {
    for (name, text) in [
        ("newer", r#"{"version": 2, "loads": []}"#),
        ("noversion", r#"{"loads": []}"#),
        ("loads-not-a-list", r#"{"version": 1, "loads": {"a": 1}}"#),
        ("empty", ""),
    ] {
        let dir = scratch(name);
        std::fs::write(file(&dir), text).unwrap();
        let r = route(&dir);
        assert!(r.recorded().is_empty(), "{name}");
        assert_eq!(names(&dir), [format!("{}.bad", record::FILE)], "{name}");
    }
}

#[test]
fn a_record_with_foreign_names_is_never_used_and_never_touched() {
    let dir = scratch("foreign");
    let f = Fake::new();
    let me = std::process::id();
    let bad = [
        // Not our pattern at all, and our pattern with other digits or text.
        entry_json("my-own-model", QWEN4, OLD_PID, Some(OLD_STARTED)),
        entry_json("hideout-workbench-abc-1", QWEN4, OLD_PID, Some(OLD_STARTED)),
        entry_json(
            "hideout-workbench-4242-x",
            QWEN4,
            OLD_PID,
            Some(OLD_STARTED),
        ),
        entry_json("hideout-workbench-4242-", QWEN4, OLD_PID, Some(OLD_STARTED)),
        entry_json(
            "hideout-workbench-4242-1 --all",
            QWEN4,
            OLD_PID,
            Some(OLD_STARTED),
        ),
        entry_json(
            "-hideout-workbench-4242-1",
            QWEN4,
            OLD_PID,
            Some(OLD_STARTED),
        ),
        // The name's pid isn't the entry's pid.
        entry_json(&ident(1111, 1), QWEN4, OLD_PID, Some(OLD_STARTED)),
        // A model that isn't one plain line.
        entry_json(
            &ident(OLD_PID, 2),
            "qwen/x --all",
            OLD_PID,
            Some(OLD_STARTED),
        ),
        entry_json(&ident(OLD_PID, 3), "", OLD_PID, Some(OLD_STARTED)),
        // Numbers that aren't numbers.
        json!({"identifier": ident(OLD_PID, 4), "model": QWEN4, "context": "big",
               "loaded_at": 1, "pid": OLD_PID}),
        json!({"identifier": ident(OLD_PID, 5), "model": QWEN4, "context": 0,
               "loaded_at": 1, "pid": OLD_PID}),
        json!("a string"),
    ];
    for e in &bad {
        if let Some(i) = e["identifier"].as_str() {
            f.load_as(QWEN4, i);
        }
    }
    let mut loads = bad.to_vec();
    loads.push(old(9));
    write_record(&dir, loads);
    f.load_as(QWEN4, &ident(OLD_PID, 9));
    let mut r = route(&dir);
    let ids: Vec<String> = r.recorded().into_iter().map(|e| e.identifier).collect();
    assert_eq!(ids, [ident(OLD_PID, 9)], "only the good entry is kept");
    assert_eq!(r.adopt(&*f).taken, 1);
    assert_eq!(
        read_record(&dir).iter().map(|e| e.pid).collect::<Vec<_>>(),
        [me],
        "the file was rewritten without the bad entries"
    );
    assert!(
        f.runs().is_empty(),
        "nothing was run on a name from the file"
    );
    r.release(&*f);
    let runs = f.runs();
    assert_eq!(
        runs,
        [vec!["unload".to_string(), ident(OLD_PID, 9)]],
        "only the adopted, checked identifier is ever unloaded"
    );
    for e in &bad {
        if let Some(i) = e["identifier"].as_str() {
            assert!(f.is_loaded(i), "{i} is another's: still loaded");
        }
    }
}

// ---- adopting ---------------------------------------------------------------------------

#[test]
fn a_gone_owner_is_adopted_a_live_one_is_not_and_a_reused_id_is() {
    for (name, state, adopted) in [
        ("gone", Proc::Gone, true),
        (
            "reused",
            Proc::Running {
                started: OLD_STARTED + 1,
            },
            true,
        ),
        (
            "alive",
            Proc::Running {
                started: OLD_STARTED,
            },
            false,
        ),
        ("unknown", Proc::Unknown, false),
    ] {
        let dir = scratch(&format!("owner-{name}"));
        let f = Fake::new();
        f.proc(OLD_PID, state);
        f.load_as(QWEN4, &ident(OLD_PID, 1));
        write_record(&dir, vec![old(1)]);
        let mut r = route(&dir);
        assert_eq!(r.adopt(&*f).taken, usize::from(adopted), "{name}");
        let rec = read_record(&dir);
        assert_eq!(rec.len(), 1, "{name}: the entry stays");
        if adopted {
            assert_eq!(rec[0].pid, std::process::id(), "{name}: it is ours now");
            assert_eq!(rec[0].pid_started, Some(ME_STARTED), "{name}");
            assert_eq!(r.ours().collect::<Vec<_>>(), [ident(OLD_PID, 1)], "{name}");
            assert!(r.release(&*f), "{name}");
            assert!(!f.is_loaded(&ident(OLD_PID, 1)), "{name}");
            assert!(!file(&dir).exists(), "{name}: removed when empty");
        } else {
            assert_eq!(rec[0].pid, OLD_PID, "{name}: left as it was");
            assert_eq!(r.ours().count(), 0, "{name}");
            assert!(!r.release(&*f), "{name}: another's load is never unloaded");
            assert!(f.runs().is_empty(), "{name}");
        }
    }
}

#[test]
fn a_record_that_names_no_start_time_is_never_taken_from_a_live_process() {
    let dir = scratch("nostart");
    let f = Fake::new();
    f.proc(OLD_PID, Proc::Running { started: 5 });
    f.load_as(QWEN4, &ident(OLD_PID, 1));
    write_record(
        &dir,
        vec![entry_json(&ident(OLD_PID, 1), QWEN4, OLD_PID, None)],
    );
    let mut r = route(&dir);
    assert_eq!(r.adopt(&*f).taken, 0);
}

#[test]
fn an_entry_no_longer_loaded_is_dropped_and_a_foreign_load_is_never_touched() {
    let dir = scratch("dropped");
    let f = Fake::new();
    // Entry 1: gone from the server. Entry 2: the same model is loaded by another app under
    // another identifier. Entry 3: our identifier, but on another model. Entry 4: good.
    f.load_as(QWEN4, "someone-else");
    f.load_as(OTHER, &ident(OLD_PID, 3));
    f.load_as(QWEN4, &ident(OLD_PID, 4));
    // A load that looks like ours but isn't in the record.
    f.load_as(QWEN4, &ident(OLD_PID, 99));
    write_record(&dir, vec![old(1), old(2), old(3), old(4)]);
    let mut r = route(&dir);
    assert_eq!(r.adopt(&*f).taken, 1);
    let ids: Vec<String> = read_record(&dir)
        .into_iter()
        .map(|e| e.identifier)
        .collect();
    assert_eq!(ids, [ident(OLD_PID, 4)]);
    r.release(&*f);
    assert_eq!(f.runs(), [vec!["unload".to_string(), ident(OLD_PID, 4)]]);
    for kept in ["someone-else", &ident(OLD_PID, 3), &ident(OLD_PID, 99)] {
        assert!(f.is_loaded(kept), "{kept} is not ours");
    }
}

#[test]
fn an_unreadable_list_adopts_nothing_and_keeps_the_record_for_the_next_start() {
    let dir = scratch("unreadable");
    let f = Fake::new();
    f.load_as(QWEN4, &ident(OLD_PID, 1));
    write_record(&dir, vec![old(1), old(2)]);
    let before = std::fs::read(file(&dir)).unwrap();
    f.up.store(false, Ordering::SeqCst);
    let mut r = route(&dir);
    let got = r.adopt(&*f);
    assert_eq!((got.taken, got.server_up), (0, false));
    assert_eq!(
        std::fs::read(file(&dir)).unwrap(),
        before,
        "not one byte changed"
    );
    assert_eq!(r.ours().count(), 0);
    // The next start finds the server up: the loaded one is taken, the other dropped.
    f.up.store(true, Ordering::SeqCst);
    let mut next = route(&dir);
    assert_eq!(next.adopt(&*f).taken, 1);
    assert_eq!(read_record(&dir).len(), 1);
}

#[test]
fn an_adopted_load_spins_down_on_the_idle_timer_and_the_server_is_the_hubs_to_stop() {
    let dir = scratch("timer");
    let f = Fake::new();
    f.load_as(QWEN4, &ident(OLD_PID, 1));
    write_record(&dir, vec![old(1)]);
    let rig = rig(&dir, f.clone());
    assert_eq!(
        rig.warm.deadline(),
        None,
        "nothing counts before the take-over"
    );
    assert_eq!(rig.warm.adopt(), 1);
    // The record had an entry and the server answers: the hub is asked once, and runs nothing.
    assert_eq!(rig.warm.take_asks(), [Ask::Start]);
    rig.warm.on_server(Server::Running, true);
    assert!(rig.warm.ours());
    assert_eq!(rig.warm.warmth(), Warmth::Cold, "no line, no page change");
    let at = rig.warm.deadline().expect("the timer counts for it");
    assert_eq!(at, rig.start + Duration::from_secs(120));
    rig.advance(119);
    assert!(!rig.warm.tick());
    assert!(f.runs().is_empty());
    rig.advance(1);
    assert!(rig.warm.tick());
    f.until("unloaded", || !f.is_loaded(&ident(OLD_PID, 1)));
    assert_eq!(f.runs(), [vec!["unload".to_string(), ident(OLD_PID, 1)]]);
    assert_eq!(rig.asks_until(&[Ask::Stop]), [Ask::Stop]);
    assert!(!file(&dir).exists(), "the record is empty");
    assert_eq!(f.count("load"), 0, "nothing was ever loaded");
}

#[test]
fn a_list_that_answers_with_no_entry_loaded_asks_nothing_and_arms_nothing() {
    let dir = scratch("nothing");
    let f = Fake::new();
    write_record(&dir, vec![old(1)]);
    let rig = rig(&dir, f.clone());
    assert_eq!(rig.warm.adopt(), 0);
    // The server answers, so the hub may say whether the server is its own.
    assert_eq!(rig.warm.take_asks(), [Ask::Start]);
    assert_eq!(rig.warm.deadline(), None);
    assert!(!file(&dir).exists());
    // No record at all: no ask.
    let dir = scratch("norecord");
    let rig = self::rig(&dir, f.clone());
    assert_eq!(rig.warm.adopt(), 0);
    assert!(rig.warm.take_asks().is_empty());
}

#[test]
fn a_restart_during_a_turn_of_another_conversation_waits_for_the_turn() {
    let dir = scratch("turn");
    let f = Fake::new();
    f.load_as(QWEN4, &ident(OLD_PID, 1));
    write_record(&dir, vec![old(1)]);
    let rig = rig(&dir, f.clone());
    // A reply is running on the model (loaded by the dead Workbench) when the take-over runs.
    rig.warm.turn_began();
    assert_eq!(rig.warm.adopt(), 1);
    assert_eq!(rig.warm.deadline(), None, "a turn holds the timer");
    rig.advance(5_000);
    assert!(!rig.warm.tick());
    assert!(f.runs().is_empty(), "never unloaded under a reply");
    // With gaming on too, the take-over doesn't cut the reply either.
    rig.warm.on_gaming(true);
    assert!(f.is_loaded(&ident(OLD_PID, 1)));
    rig.warm.on_gaming(false);
    // The reply ends: one idle time from now, then it goes.
    rig.warm.turn_ended();
    assert!(rig.warm.deadline().is_some());
    rig.advance(119);
    assert!(!rig.warm.tick());
    rig.advance(1);
    assert!(rig.warm.tick());
    f.until("unloaded", || !f.is_loaded(&ident(OLD_PID, 1)));
}

// ---- review round (S1, S2, nits) ------------------------------------------------------

#[cfg(windows)]
#[test]
fn a_record_that_cannot_be_read_at_start_is_never_overwritten_by_a_later_load() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = scratch("locked");
    let f = Fake::new();
    write_record(&dir, vec![old(1)]);
    let before = std::fs::read(file(&dir)).unwrap();
    // Another program holds the file exclusively at the moment of start.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(file(&dir))
        .unwrap();
    let mut r = route(&dir);
    assert!(r.recorded().is_empty());
    let mine = load_one(&mut r, &f);
    f.load_as(QWEN4, &ident(OLD_PID, 1));
    drop(held);
    assert_eq!(
        std::fs::read(file(&dir)).unwrap(),
        before,
        "the load did not overwrite what couldn't be read"
    );
    assert_eq!(names(&dir), [record::FILE], "no .bak, no temporary file");
    // At adopt time it is read again: the leftover is taken, this process's load kept.
    assert_eq!(r.adopt(&*f).taken, 1);
    let mut ids: Vec<String> = read_record(&dir)
        .into_iter()
        .map(|e| e.identifier)
        .collect();
    ids.sort();
    let mut want = vec![mine, ident(OLD_PID, 1)];
    want.sort();
    assert_eq!(ids, want);
}

#[test]
fn a_list_of_the_wrong_shape_is_no_reading_and_drops_nothing() {
    let wrong = [
        json!({}),
        json!({"error": "model loader is starting"}),
        json!({"models": "x"}),
        json!({"models": {"a": 1}}),
        json!({"models": (0..600).map(|i| json!({"key": format!("m{i}")})).collect::<Vec<_>>()}),
    ];
    for (i, body) in wrong.into_iter().enumerate() {
        let dir = scratch(&format!("shape-{i}"));
        let f = Fake::new();
        f.load_as(QWEN4, &ident(OLD_PID, 1));
        write_record(&dir, vec![old(1)]);
        let before = std::fs::read(file(&dir)).unwrap();
        *f.body.lock().unwrap() = Some(body);
        let mut r = route(&dir);
        let got = r.adopt(&*f);
        assert_eq!((got.taken, got.server_up), (0, false), "{i}");
        assert_eq!(
            std::fs::read(file(&dir)).unwrap(),
            before,
            "{i}: bytes unchanged"
        );
        // A release on such an answer forgets nothing in the record either.
        let mut mine = route(&dir);
        *f.body.lock().unwrap() = None;
        assert_eq!(mine.adopt(&*f).taken, 1, "{i}: the next start adopts it");
        *f.body.lock().unwrap() = Some(json!({}));
        mine.release(&*f);
        assert_eq!(read_record(&dir).len(), 1, "{i}: still recorded");
    }
}

#[test]
fn entries_that_fail_the_checks_are_kept_as_a_bad_copy_before_the_file_is_rewritten() {
    let dir = scratch("badcopy");
    write_record(&dir, vec![entry_json("not-ours", QWEN4, OLD_PID, None)]);
    let original = std::fs::read(file(&dir)).unwrap();
    let r = route(&dir);
    assert!(r.recorded().is_empty());
    assert!(!file(&dir).exists(), "nothing left to record");
    assert_eq!(
        std::fs::read(dir.join(format!("{}.bad", record::FILE))).unwrap(),
        original
    );
}

#[cfg(windows)]
#[test]
fn a_temporary_file_a_dead_process_left_is_cleared_at_start() {
    let dir = scratch("stale");
    // A process id nothing has, and this process's own.
    let dead = dir.join(format!("{}.4000000000-1.tmp", record::FILE));
    let mine = dir.join(format!("{}.{}-1.tmp", record::FILE, std::process::id()));
    std::fs::write(&dead, b"x").unwrap();
    std::fs::write(&mine, b"x").unwrap();
    let _ = route(&dir);
    assert!(!dead.exists());
    assert!(mine.exists(), "a live process's file is never removed");
}

#[test]
fn the_hub_is_asked_about_the_server_only_after_the_first_gaming_answer() {
    for gaming in [false, true] {
        let dir = scratch(&format!("ask-{gaming}"));
        let f = Fake::new();
        f.load_as(QWEN4, &ident(OLD_PID, 1));
        write_record(&dir, vec![old(1)]);
        let rig = rig(&dir, f.clone());
        rig.warm.gaming_wait();
        assert_eq!(rig.warm.adopt(), 1);
        assert!(rig.warm.take_asks().is_empty(), "not before the answer");
        rig.warm.gaming_answered(gaming);
        let asks = rig.warm.take_asks();
        assert_eq!(asks, if gaming { vec![] } else { vec![Ask::Start] });
        if gaming {
            f.until("unloaded", || !f.is_loaded(&ident(OLD_PID, 1)));
        }
    }
}

#[test]
fn an_adopted_flag_does_not_outlive_another_release_path() {
    let dir = scratch("stale-flag");
    let f = Fake::new();
    f.load_as(QWEN4, &ident(OLD_PID, 1));
    write_record(&dir, vec![old(1)]);
    let rig = rig(&dir, f.clone());
    rig.warm.adopt();
    assert!(rig.warm.deadline().is_some());
    // The engines' side released the route (the last engine closed).
    rig.route.lock().unwrap().release(&*f);
    rig.warm.released();
    assert_eq!(
        rig.warm.deadline(),
        None,
        "no timer for a model that is gone"
    );
}

// ---- gaming -----------------------------------------------------------------------------

#[test]
fn gaming_on_before_the_take_over_unloads_the_leftover_and_loads_nothing() {
    for via in ["fact", "machine", "reservation"] {
        let dir = scratch(&format!("gaming-before-{via}"));
        let f = Fake::new();
        f.load_as(QWEN4, &ident(OLD_PID, 1));
        write_record(&dir, vec![old(1)]);
        let rig = rig(&dir, f.clone());
        match via {
            "fact" => rig.warm.on_gaming(true),
            "machine" => f.gaming.store(true, Ordering::SeqCst),
            _ => f.reserved_file.store(true, Ordering::SeqCst),
        }
        assert_eq!(rig.warm.adopt(), 1, "{via}");
        assert!(!f.is_loaded(&ident(OLD_PID, 1)), "{via}: let go at once");
        assert_eq!(f.count("load"), 0, "{via}");
        assert!(!file(&dir).exists(), "{via}");
        assert_eq!(rig.warm.deadline(), None, "{via}: nothing is left to time");
        assert!(
            rig.warm.take_asks().is_empty(),
            "{via}: no ask for the server while gaming"
        );
        // A page coming into sight loads nothing either.
        rig.warm.begin();
        assert_eq!(f.count("load"), 0, "{via}");
    }
}

#[test]
fn gaming_turning_on_during_the_take_over_unloads_what_it_took() {
    let dir = scratch("gaming-during");
    let f = Fake::new();
    f.load_as(QWEN4, &ident(OLD_PID, 1));
    write_record(&dir, vec![old(1)]);
    let rig = rig(&dir, f.clone());
    // The flag turns on while the list is being read (the machine's flag, read live after).
    let g = f.clone();
    *f.on_list.lock().unwrap() = Some(Box::new(move || g.gaming.store(true, Ordering::SeqCst)));
    assert_eq!(rig.warm.adopt(), 1);
    *f.on_list.lock().unwrap() = None;
    assert!(!f.is_loaded(&ident(OLD_PID, 1)));
    assert_eq!(f.count("load"), 0);
    assert!(!file(&dir).exists());
}

#[test]
fn gaming_turning_on_after_the_take_over_follows_the_reservation_path() {
    let dir = scratch("gaming-after");
    let f = Fake::new();
    f.load_as(QWEN4, &ident(OLD_PID, 1));
    write_record(&dir, vec![old(1)]);
    let rig = rig(&dir, f.clone());
    assert_eq!(rig.warm.adopt(), 1);
    assert!(f.is_loaded(&ident(OLD_PID, 1)));
    // The hub's fact says gaming: with no reply running, it is unloaded now.
    rig.warm.on_gaming(true);
    f.until("unloaded", || !f.is_loaded(&ident(OLD_PID, 1)));
    assert_eq!(f.count("load"), 0);
    assert_eq!(rig.warm.warmth(), Warmth::Gaming);
    rig.settled();
    assert!(!file(&dir).exists());
    // Off again: the page, in sight, warms up as after any release (this is a load, after gaming).
    rig.warm.on_gaming(false);
    assert_eq!(f.count("load"), 0, "nothing in sight, nothing loads");
}

#[test]
fn gaming_turning_on_when_the_timer_fires_still_unloads_once() {
    let dir = scratch("gaming-timer");
    let f = Fake::new();
    f.load_as(QWEN4, &ident(OLD_PID, 1));
    write_record(&dir, vec![old(1)]);
    let rig = rig(&dir, f.clone());
    rig.warm.adopt();
    rig.advance(120);
    assert!(rig.warm.tick());
    rig.warm.on_gaming(true);
    f.until("unloaded", || !f.is_loaded(&ident(OLD_PID, 1)));
    // However many paths ran, the instance is unloaded once and nothing loads.
    assert_eq!(f.count("unload"), 1, "{:?}", f.runs());
    assert_eq!(f.count("load"), 0);
}

// ---- the rig ----------------------------------------------------------------------------

struct Rig {
    warm: Warm,
    route: Arc<Mutex<LocalRoute>>,
    woken: Receiver<()>,
    now: Arc<Mutex<Instant>>,
    start: Instant,
}

fn rig(dir: &Path, fake: Arc<Fake>) -> Rig {
    let (tx, woken) = mpsc::channel();
    let tx = Mutex::new(tx);
    let start = Instant::now();
    let now = Arc::new(Mutex::new(start));
    let clock = now.clone();
    let route = Arc::new(Mutex::new(route(dir)));
    let warm = Warm::shared(
        route.clone(),
        fake,
        Arc::new(move || {
            let _ = tx.lock().unwrap().send(());
        }),
        Arc::new(move || *clock.lock().unwrap()),
    );
    Rig {
        warm,
        route,
        woken,
        now,
        start,
    }
}

impl Rig {
    fn advance(&self, secs: u64) {
        *self.now.lock().unwrap() += Duration::from_secs(secs);
    }

    /// Returns once no unload thread holds the route any more (they run under its lock).
    fn settled(&self) {
        drop(self.route.lock().unwrap());
    }

    /// Waits (woken, never slept) until `done` holds.
    fn until(&self, what: &str, done: impl Fn(&Warm) -> bool) {
        let end = Instant::now() + WAIT;
        while !done(&self.warm) {
            let left = end.saturating_duration_since(Instant::now());
            assert!(self.woken.recv_timeout(left).is_ok(), "{what}");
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
}

// ---- SD7: quit and stop paths unload ours first, and only ours ---------------------------

/// What the route ever ran: only loads and unloads, never a server or daemon command, never
/// `--all`.
fn only_loads_and_unloads(f: &Fake) {
    for r in f.runs() {
        assert!(
            r[0] == "load" || r[0] == "unload",
            "the Workbench runs no server or daemon command: {r:?}"
        );
        assert!(
            !r.iter().any(|a| a == "--all" || a == "-a"),
            "never unload --all: {r:?}"
        );
    }
}

#[test]
fn a_quit_unloads_our_model_by_its_identifier_and_never_a_foreign_one() {
    let dir = scratch("sd7-quit");
    let f = Fake::new();
    let mut r = route(&dir);
    let mine = load_one(&mut r, &f);
    // Another app's model, and a model of ours' name under another app's identifier.
    f.load_as(OTHER, "their-instance");
    f.load_as(QWEN4, "their-copy");
    assert!(r.release(&*f), "what the service's shutdown calls");
    assert!(!f.is_loaded(&mine));
    assert!(f.is_loaded("their-instance") && f.is_loaded("their-copy"));
    let unloads: Vec<_> = f.runs().into_iter().filter(|r| r[0] == "unload").collect();
    assert_eq!(unloads, [vec!["unload".to_string(), mine]]);
    only_loads_and_unloads(&f);
    assert!(!file(&dir).exists(), "ours is forgotten");
}

#[test]
fn a_quit_with_nothing_of_ours_loaded_just_stops() {
    let dir = scratch("sd7-nothing");
    let f = Fake::new();
    let mut r = route(&dir);
    let mine = load_one(&mut r, &f);
    // The server's own TTL let it go, and another app has a model loaded.
    f.loaded.lock().unwrap().retain(|(_, i)| *i != mine);
    f.load_as(OTHER, "their-instance");
    assert!(!r.release(&*f), "nothing unloaded");
    assert_eq!(f.count("unload"), 0);
    assert!(f.is_loaded("their-instance"));
    only_loads_and_unloads(&f);
    assert!(
        !file(&dir).exists(),
        "what the server doesn't list is forgotten"
    );
    // Nothing was ever loaded: not even a read.
    let f = Fake::new();
    let before = *f.lists.lock().unwrap();
    assert!(!route(&scratch("sd7-never")).release(&*f));
    assert_eq!(*f.lists.lock().unwrap(), before);
}

#[test]
fn a_quit_whose_unload_hangs_fails_or_gets_no_lock_is_bounded_and_keeps_the_record() {
    let spec = LocalSpec::shipped();
    let dir = scratch("sd7-bounded");
    let f = Fake::new();
    let mut r = route(&dir);
    let mine = load_one(&mut r, &f);
    // A tool still running at its limit: asked for no longer than unload_s, and the quit goes on.
    f.unload_hangs.store(true, Ordering::SeqCst);
    r.release(&*f);
    let limits = f.limits.lock().unwrap().clone();
    assert!(
        limits.contains(&("tool unload".into(), Duration::from_secs(spec.unload_s))),
        "{limits:?}"
    );
    assert!(
        limits.contains(&("lock".into(), Duration::from_secs(spec.unload_lock_wait_s))),
        "the lock wait is the short one: {limits:?}"
    );
    assert!(f.is_loaded(&mine));
    assert_eq!(
        read_record(&dir).len(),
        1,
        "still recorded for the next start"
    );
    // No lock: nothing is unloaded and nothing waits longer.
    f.unload_hangs.store(false, Ordering::SeqCst);
    f.no_lock.store(true, Ordering::SeqCst);
    let before = f.count("unload");
    assert!(!r.release(&*f));
    assert_eq!(f.count("unload"), before, "no unload without the lock");
    assert!(f.is_loaded(&mine));
    assert_eq!(read_record(&dir).len(), 1);
    only_loads_and_unloads(&f);
    // And the next start takes it over, once this process is gone.
    f.no_lock.store(false, Ordering::SeqCst);
    assert!(r.release(&*f), "the next quit that can unloads it");
    assert!(!f.is_loaded(&mine));
}

#[test]
fn the_take_over_unloads_a_stale_load_first_and_the_server_is_asked_to_stop_only_after() {
    let dir = scratch("sd7-takeover");
    let f = Fake::new();
    f.load_as(QWEN4, &ident(OLD_PID, 1));
    write_record(&dir, vec![old(1)]);
    let rig = rig(&dir, f.clone());
    assert_eq!(rig.warm.adopt(), 1);
    assert_eq!(rig.warm.take_asks(), [Ask::Start]);
    rig.warm.on_server(Server::Running, true);
    f.events.lock().unwrap().clear();
    rig.advance(120);
    assert!(rig.warm.tick());
    // The stop is asked for only after the unload ran and a read showed nothing loaded.
    assert_eq!(rig.asks_until(&[Ask::Stop]), [Ask::Stop]);
    assert!(!f.is_loaded(&ident(OLD_PID, 1)));
    let events = f.events.lock().unwrap().clone();
    let unload_at = events
        .iter()
        .position(|e| *e == format!("unload {}", ident(OLD_PID, 1)))
        .unwrap_or_else(|| panic!("no unload: {events:?}"));
    assert_eq!(
        events.iter().filter(|e| e.starts_with("unload")).count(),
        1,
        "{events:?}"
    );
    assert_eq!(
        events.last().map(String::as_str),
        Some("list"),
        "the read that lets the stop go ahead comes after the unload: {events:?}"
    );
    assert!(unload_at < events.len() - 1, "{events:?}");
    only_loads_and_unloads(&f);
}

#[test]
fn the_idle_spindown_never_asks_for_a_stop_while_a_foreign_model_is_loaded() {
    let dir = scratch("sd7-foreign");
    let f = Fake::new();
    f.load_as(QWEN4, &ident(OLD_PID, 1));
    f.load_as(OTHER, "their-instance");
    write_record(&dir, vec![old(1)]);
    let rig = rig(&dir, f.clone());
    assert_eq!(rig.warm.adopt(), 1);
    assert_eq!(rig.warm.take_asks(), [Ask::Start]);
    rig.warm.on_server(Server::Running, true);
    rig.advance(120);
    assert!(rig.warm.tick());
    f.until("unloaded", || !f.is_loaded(&ident(OLD_PID, 1)));
    // The spindown has run to its end when the timer counts again for the next look.
    rig.until("looked at again later", |w| w.deadline().is_some());
    assert!(
        rig.warm.take_asks().is_empty(),
        "another app's model is on the server: no stop, so no daemon down"
    );
    assert!(f.is_loaded("their-instance"));
    assert_eq!(f.count("unload"), 1);
    only_loads_and_unloads(&f);
}
