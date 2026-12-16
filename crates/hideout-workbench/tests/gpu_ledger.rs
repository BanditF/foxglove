//! G3a: the resident file and the ledger reader (plan g3-arbiter-plan.md, sections 1.1 and 7).
//! Window-free and mock-only: a recorded machine standing in for the model server, its tool and
//! the process table, a hand-set clock, scratch folders next to the test binary (never %TEMP%,
//! never the real `C:\AI\config`). No GPU, no LM Studio, no `lms`, no window.
//!
//! What must hold:
//! - The Workbench's own file is written at a load, rewritten when a hold begins and ends
//!   (the busy flag), taken over entries are written, and the file is removed with its last
//!   entry. It writes no other file in the folder.
//! - A file round-trips through the reader; the reader keeps to its caps (size, entries, files).
//! - A bad file of another app, or one whose name isn't its owner, is skipped and never touched;
//!   a stale one is ignored and never deleted by the reader; a process that can't be told is kept
//!   and its entries are foreign.
//! - The folder is named in data and nowhere else in the crate's source.
//! - Nothing reads the files for a decision: with a crowd of other apps' files in the folder every
//!   start behaves as before.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hideout_workbench::route_local::gpu::ledger::{
    self, owner_id, scan, App, Entry, Own, Resident,
};
use hideout_workbench::route_local::gpu::{Arbiter, Caps};
use hideout_workbench::route_local::warm::Warm;
use hideout_workbench::route_local::{Held, LocalRoute, LocalSpec, Machine, Proc, Ran};
use serde_json::{json, Value};

const QWEN4: &str = "qwen/qwen4-35b-a3b";
const INKLING: &str = "inkling-2-mini";
const ME_STARTED: u64 = 1_000;
const BOOT: u64 = 1_700_000_000;
const OLD_PID: u32 = 4242;

#[derive(Default)]
struct Fake {
    /// The server's list can't be read while this is set.
    down: std::sync::atomic::AtomicBool,
    loaded: Mutex<Vec<(String, String)>>,
    procs: Mutex<BTreeMap<u32, Proc>>,
}

impl Fake {
    fn new() -> Arc<Fake> {
        Arc::new(Fake::default())
    }

    fn proc(&self, pid: u32, p: Proc) {
        self.procs.lock().unwrap().insert(pid, p);
    }
}

impl Machine for Fake {
    fn list(&self, _: Duration) -> Option<Value> {
        if self.down.load(std::sync::atomic::Ordering::SeqCst) {
            return None;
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
        ]}))
    }

    fn tool_present(&self) -> bool {
        true
    }

    fn run_tool(&self, args: &[String], _: Duration) -> Ran {
        match args[0].as_str() {
            "load" => {
                let at = args.iter().position(|a| a == "--identifier").unwrap();
                self.loaded
                    .lock()
                    .unwrap()
                    .push((args[1].clone(), args[at + 1].clone()));
            }
            "unload" => self.loaded.lock().unwrap().retain(|(_, i)| *i != args[1]),
            _ => {}
        }
        Ran::Exited(0)
    }

    fn free_vram_mib(&self) -> Option<u64> {
        Some(40_000)
    }

    fn reserved_file(&self) -> bool {
        false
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

    fn boot_secs(&self) -> Option<u64> {
        Some(BOOT)
    }

    fn lock(&self, _: &str, _: Duration, _: &mut dyn FnMut()) -> Option<Held> {
        Some(Held::new(()))
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("g3a-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn caps() -> Caps {
    Arbiter::shipped().caps()
}

fn clock(t: u64) -> ledger::Clock {
    Arc::new(move || t)
}

/// This process's own file writer, as the app builds it.
fn own(dir: &Path) -> Own {
    Own::new(
        dir,
        caps(),
        App::Workbench,
        (std::process::id(), Some(ME_STARTED)),
        Some(BOOT),
    )
    .with_clock(clock(1_800_000_000))
}

fn entry(instance: &str, class: &str, mib: Option<u64>, measured: bool) -> Entry {
    Entry {
        runtime: "lm-studio".into(),
        instance: instance.into(),
        model: "m/x".into(),
        class: class.into(),
        context: 65_536,
        fit: "all-gpu".into(),
        mib,
        mib_measured: measured,
        ram_mib: None,
        busy: false,
        since: 1_800_000_000,
        last_use: 1_800_000_000,
    }
}

/// A file of another app, written by hand as that app would.
fn other_json(owner: &str, pid: u32, started: Option<u64>, boot: Option<u64>) -> Value {
    json!({
        "version": 1, "owner": owner, "app": "thicket", "pid": pid, "pid_started": started,
        "boot": boot, "answers": true,
        "entries": [{
            "runtime": "lm-studio", "instance": "chat:qwen", "model": "qwen/x", "class": "other",
            "context": 32768, "fit": "all-gpu", "mib": 20000, "mib_measured": true,
            "ram_mib": null, "busy": false, "since": 1, "last_use": 2
        }]
    })
}

fn put_other(dir: &Path, owner: &str, v: &Value) -> PathBuf {
    let p = dir.join(format!("{owner}.json"));
    std::fs::write(&p, serde_json::to_vec_pretty(v).unwrap()).unwrap();
    p
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn read_own(o: &Own) -> Value {
    serde_json::from_slice(&std::fs::read(o.path()).unwrap()).unwrap()
}

fn stop() -> AtomicBool {
    AtomicBool::new(false)
}

fn spec_route(dir: &Path, o: &Own) -> LocalRoute {
    LocalRoute::new(LocalSpec::shipped())
        .with_record(dir.join("local-loads.json"))
        .with_gpu(o.clone())
}

// ---- the Workbench's own file ------------------------------------------------------------

#[test]
fn the_own_file_is_written_at_a_load_and_removed_with_the_last_entry() {
    let rec = scratch("rec");
    let dir = scratch("own");
    let f = Fake::new();
    let o = own(&dir);
    let mut r = spec_route(&rec, &o);
    assert!(names(&dir).is_empty(), "nothing before the first load");

    let p = r.prepare(&*f, false, &stop(), &mut |_| {}).expect("loads");
    let owner = owner_id(App::Workbench, std::process::id(), Some(ME_STARTED));
    assert_eq!(names(&dir), [format!("{owner}.json")], "only its own file");
    let v = read_own(&o);
    assert_eq!(v["version"], 1);
    assert_eq!(v["owner"], owner.as_str());
    assert_eq!(v["app"], "workbench");
    assert_eq!(v["pid"], std::process::id());
    assert_eq!(v["pid_started"], ME_STARTED);
    assert_eq!(v["boot"], BOOT);
    assert_eq!(v["answers"], false, "no watcher yet");
    let e = &v["entries"][0];
    assert_eq!(e["instance"], p.api_id.as_str());
    assert_eq!(e["model"], QWEN4);
    assert_eq!(e["runtime"], "lm-studio");
    assert_eq!(e["class"], "reasoner", "the model's first role");
    assert_eq!(e["context"], 262_144);
    assert_eq!(e["mib"], 28_200);
    assert_eq!(
        e["mib_measured"], false,
        "the data's number for Qwen 4 is not marked as a reading: an estimate"
    );
    assert_eq!(e["busy"], false);
    // No temporary file is left behind.
    assert_eq!(names(&dir).len(), 1);

    assert!(r.release(&*f));
    assert!(names(&dir).is_empty(), "removed with the last entry");
    // Releasing again, with no file, is not an error.
    assert!(!r.release(&*f));
}

#[test]
fn a_measured_size_is_said_measured_and_a_missing_one_is_never_zero() {
    let rec = scratch("rec2");
    let dir = scratch("sizes");
    let r = spec_route(&rec, &own(&dir));
    // Inkling has a reading at 65536 and at its everyday size, none at 40000.
    let e = r.resident_entry("hideout-workbench-1-1", INKLING, 65_536, 5);
    assert_eq!((e.mib, e.mib_measured), (Some(21_311), true));
    assert_eq!(e.class, "catcher");
    let e = r.resident_entry("hideout-workbench-1-1", INKLING, 262_144, 5);
    assert_eq!((e.mib, e.mib_measured), (Some(28_033), true));
    let e = r.resident_entry("hideout-workbench-1-1", INKLING, 40_000, 5);
    assert!(
        !e.mib_measured,
        "a size with no reading is an estimate at best"
    );
    // A model with no size at all: unknown, not 0, and the class is other.
    let e = r.resident_entry("hideout-workbench-1-2", "someone/else", 4096, 5);
    assert_eq!((e.mib, e.mib_measured), (None, false));
    assert_eq!(e.class, "other");
    let e = r.resident_entry("hideout-workbench-1-3", "qwen/qwen3.8-27b", 32_768, 5);
    assert_eq!(e.mib, None, "no reading and no peak: nothing is known");
}

#[test]
fn the_busy_flag_follows_the_holds_by_role_and_only_when_it_changes() {
    let rec = scratch("rec3");
    let dir = scratch("busy");
    let f = Fake::new();
    let o = own(&dir);
    let mut r = spec_route(&rec, &o);
    r.prepare(&*f, false, &stop(), &mut |_| {}).unwrap();
    let route = Arc::new(Mutex::new(r));
    let warm = Warm::shared(
        route,
        f.clone(),
        Arc::new(|| {}),
        Arc::new(std::time::Instant::now),
    );
    let busy = || read_own(&o)["entries"][0]["busy"].as_bool().unwrap();
    assert!(!busy());

    // A reply of the other role holds the other role's model, not ours.
    warm.turn_began_for(Some("catcher"));
    assert!(
        !busy(),
        "the quick helper's reply does not hold the deep thinker"
    );
    warm.turn_ended_for(Some("catcher"));

    // A reply of this entry's role holds it; its end lets it go.
    warm.turn_began_for(Some("reasoner"));
    assert!(busy());
    warm.turn_ended_for(Some("reasoner"));
    assert!(!busy());
    assert_eq!(read_own(&o)["entries"][0]["last_use"], 1_800_000_000u64);

    // A start in progress for the role (told by the service) holds it too.
    warm.set_holds_by(1, 0, BTreeMap::from([("reasoner".to_string(), 1)]));
    assert!(busy());
    // The same hold told again writes nothing: with the file taken away it stays away.
    std::fs::remove_file(o.path()).unwrap();
    warm.set_holds_by(1, 0, BTreeMap::from([("reasoner".to_string(), 1)]));
    assert!(!o.path().exists(), "no change edge, no write");
    // A change writes it again.
    warm.set_holds_by(0, 0, BTreeMap::new());
    assert!(o.path().exists() && !busy());
}

#[test]
fn a_takeover_writes_the_adopted_entries_and_leaves_a_live_owners_alone() {
    let rec = scratch("rec4");
    let dir = scratch("adopt");
    let f = Fake::new();
    let ident = format!("hideout-workbench-{OLD_PID}-1");
    let live = format!("hideout-workbench-{}-1", OLD_PID + 1);
    for (id, pid) in [(&ident, OLD_PID), (&live, OLD_PID + 1)] {
        f.loaded.lock().unwrap().push((QWEN4.into(), id.clone()));
        let _ = pid;
    }
    std::fs::write(
        rec.join("local-loads.json"),
        serde_json::to_string(&json!({"version": 1, "loads": [
            {"identifier": ident, "model": QWEN4, "context": 131_072, "loaded_at": 1_700_000_000u64,
             "pid": OLD_PID, "pid_started": 7},
            {"identifier": live, "model": QWEN4, "context": 131_072, "loaded_at": 1_700_000_000u64,
             "pid": OLD_PID + 1, "pid_started": 8},
        ]}))
        .unwrap(),
    )
    .unwrap();
    f.proc(OLD_PID + 1, Proc::Running { started: 8 });
    let o = own(&dir);
    let mut r = spec_route(&rec, &o);
    assert_eq!(r.adopt(&*f).taken, 1);
    let v = read_own(&o);
    let es = v["entries"].as_array().unwrap();
    assert_eq!(es.len(), 1, "only what was taken over");
    assert_eq!(es[0]["instance"], ident.as_str());
    assert_eq!(es[0]["context"], 131_072);
    assert_eq!(es[0]["since"], 1_700_000_000u64, "it was loaded then");
}

#[test]
fn a_route_without_the_file_writer_behaves_as_before() {
    let rec = scratch("rec5");
    let f = Fake::new();
    let mut r = LocalRoute::new(LocalSpec::shipped()).with_record(rec.join("local-loads.json"));
    assert!(r.gpu_own().is_none());
    r.prepare(&*f, false, &stop(), &mut |_| {}).unwrap();
    assert!(r.release(&*f));
}

#[test]
fn other_apps_files_do_not_change_a_start() {
    let rec = scratch("rec6");
    let dir = scratch("crowd");
    let f = Fake::new();
    // Files that would block a start if anything read them: a big idle model, a busy one, junk.
    for i in 0..20 {
        let owner = format!("th-{}-{i}", 100 + i);
        f.proc(100 + i, Proc::Running { started: i as u64 });
        let mut v = other_json(&owner, 100 + i, Some(i as u64), Some(BOOT));
        v["entries"][0]["mib"] = json!(39_000);
        v["entries"][0]["busy"] = json!(true);
        put_other(&dir, &owner, &v);
    }
    std::fs::write(dir.join("junk.json"), b"{").unwrap();
    let before = names(&dir);
    let o = own(&dir);
    let mut r = spec_route(&rec, &o);
    let p = r
        .prepare(&*f, false, &stop(), &mut |_| {})
        .expect("loads as before");
    assert_eq!(p.model, QWEN4);
    assert_eq!(
        f.loaded.lock().unwrap().len(),
        1,
        "one load, nothing unloaded"
    );
    assert!(r.release(&*f));
    assert_eq!(names(&dir), before, "every file but its own is as it was");
}

// ---- the reader ------------------------------------------------------------------------

#[test]
fn a_file_round_trips_through_the_reader() {
    let dir = scratch("trip");
    let f = Fake::new();
    let o = own(&dir);
    let mut busy = entry("hideout-workbench-1-2", "catcher", Some(21_311), true);
    busy.busy = true;
    busy.ram_mib = Some(4096);
    o.put(entry(
        "hideout-workbench-1-1",
        "reasoner",
        Some(28_200),
        false,
    ));
    o.put(busy.clone());
    o.put(entry("hideout-workbench-1-3", "other", None, false));
    o.set_busy(&BTreeSet::from(["catcher".to_string()]), 1);
    let s = scan(&dir, caps(), &*f, Some(BOOT));
    assert_eq!((s.skipped, s.stale.len(), s.over_cap), (0, 0, false));
    assert_eq!(s.residents.len(), 1);
    let r = &s.residents[0];
    assert_eq!(r.owner, o.owner());
    assert_eq!(
        (r.app, r.pid, r.answers, r.foreign),
        (App::Workbench, std::process::id(), false, false)
    );
    assert_eq!(r.entries, o.entries());
    assert!(r.entries.contains(&busy));
    assert_eq!(r.entries[2].mib, None, "unknown stays unknown, never 0");
}

#[test]
fn the_reader_keeps_to_its_caps() {
    let dir = scratch("caps");
    let f = Fake::new();
    f.proc(7, Proc::Running { started: 1 });
    // Too big: a valid file padded past the size cap.
    let mut big = other_json("th-7-1", 7, Some(1), Some(BOOT));
    big["pad"] = json!("x".repeat(20_000));
    put_other(&dir, "th-7-1", &big);
    assert!(std::fs::metadata(dir.join("th-7-1.json")).unwrap().len() > 16_384);
    // Too many entries.
    let mut many = other_json("th-7-2", 7, Some(1), Some(BOOT));
    let e = many["entries"][0].clone();
    many["entries"] = json!((0..17)
        .map(|i| {
            let mut e = e.clone();
            e["instance"] = json!(format!("i{i}"));
            e
        })
        .collect::<Vec<_>>());
    put_other(&dir, "th-7-2", &many);
    // Exactly the cap is fine.
    let mut ok = many.clone();
    ok["owner"] = json!("th-7-3");
    ok["entries"].as_array_mut().unwrap().pop();
    put_other(&dir, "th-7-3", &ok);
    let s = scan(&dir, caps(), &*f, Some(BOOT));
    assert_eq!(s.skipped, 2, "the big file and the long one");
    assert_eq!(s.residents.len(), 1);
    assert_eq!(s.residents[0].owner, "th-7-3");
    assert_eq!(s.residents[0].entries.len(), 16);

    // Too many files: only the cap's worth are read, the rest are said to be over.
    let dir = scratch("caps-files");
    for i in 0..70 {
        let owner = format!("th-7-{i:03}");
        put_other(&dir, &owner, &other_json(&owner, 7, Some(1), Some(BOOT)));
    }
    let s = scan(&dir, caps(), &*f, Some(BOOT));
    assert_eq!(s.residents.len(), 64);
    assert!(s.over_cap);
    // Other kinds of file and folders are not counted.
    std::fs::create_dir(dir.join("requests")).unwrap();
    std::fs::write(dir.join("th-7-1.json.123-4.tmp"), b"x").unwrap();
    std::fs::write(dir.join("notes.txt"), b"x").unwrap();
    assert_eq!(scan(&dir, caps(), &*f, Some(BOOT)).residents.len(), 64);
}

#[test]
fn a_bad_file_is_skipped_and_never_touched() {
    let dir = scratch("bad");
    let f = Fake::new();
    f.proc(7, Proc::Running { started: 1 });
    let good = other_json("th-7-1", 7, Some(1), Some(BOOT));
    put_other(&dir, "th-7-1", &good);
    let mut bads: Vec<(String, Vec<u8>)> = vec![
        ("not-json".into(), b"{ nope".to_vec()),
        ("array".into(), b"[]".to_vec()),
        ("empty".into(), Vec::new()),
    ];
    let mut v = good.clone();
    v["version"] = json!(2);
    v["owner"] = json!("th-7-v2");
    bads.push(("th-7-v2".into(), serde_json::to_vec(&v).unwrap()));
    let mut v = good.clone();
    v["owner"] = json!("th-7-extra");
    v["surprise"] = json!(1);
    bads.push(("th-7-extra".into(), serde_json::to_vec(&v).unwrap()));
    let mut v = good.clone();
    v["owner"] = json!("th-7-zero");
    v["pid"] = json!(0);
    bads.push(("th-7-zero".into(), serde_json::to_vec(&v).unwrap()));
    for (field, value) in [
        ("instance", json!("two words")),
        ("instance", json!("-flag")),
        ("model", json!("")),
        ("class", json!("Bad Class")),
        ("context", json!(0)),
        ("mib", json!("lots")),
    ] {
        let mut v = good.clone();
        let owner = format!("th-7-{}-{}", field, bads.len());
        v["owner"] = json!(owner);
        v["entries"][0][field] = value;
        bads.push((owner, serde_json::to_vec(&v).unwrap()));
    }
    // "measured" with no number is no measurement.
    let mut v = good.clone();
    v["owner"] = json!("th-7-nomib");
    v["entries"][0]["mib"] = Value::Null;
    bads.push(("th-7-nomib".into(), serde_json::to_vec(&v).unwrap()));
    // The same instance twice.
    let mut v = good.clone();
    v["owner"] = json!("th-7-dup");
    let e = v["entries"][0].clone();
    v["entries"].as_array_mut().unwrap().push(e);
    bads.push(("th-7-dup".into(), serde_json::to_vec(&v).unwrap()));
    for (name, bytes) in &bads {
        std::fs::write(dir.join(format!("{name}.json")), bytes).unwrap();
    }
    let snapshot = |dir: &Path| -> Vec<(String, Vec<u8>)> {
        names(dir)
            .into_iter()
            .map(|n| (n.clone(), std::fs::read(dir.join(&n)).unwrap()))
            .collect()
    };
    let before = snapshot(&dir);
    let s = scan(&dir, caps(), &*f, Some(BOOT));
    assert_eq!(s.residents.len(), 1, "only the good file");
    assert_eq!(s.skipped, bads.len());
    assert_eq!(
        snapshot(&dir),
        before,
        "nothing set aside, renamed, rewritten or deleted"
    );
}

#[test]
fn a_name_that_is_not_the_owner_is_skipped() {
    let dir = scratch("mismatch");
    let f = Fake::new();
    f.proc(7, Proc::Running { started: 1 });
    // Another app's file named as someone else.
    put_other(
        &dir,
        "th-7-1",
        &other_json("wb-1-1", 7, Some(1), Some(BOOT)),
    );
    // A file name that can't be an owner at all is not even looked at.
    std::fs::write(dir.join("Not An Owner.json"), b"{}").unwrap();
    let s = scan(&dir, caps(), &*f, Some(BOOT));
    assert_eq!((s.residents.len(), s.skipped), (0, 1));
    assert!(dir.join("th-7-1.json").exists() && dir.join("Not An Owner.json").exists());
}

#[test]
fn stale_files_are_ignored_by_gone_by_start_time_and_by_boot_and_never_deleted() {
    let dir = scratch("stale");
    let f = Fake::new();
    f.proc(1, Proc::Running { started: 10 });
    f.proc(2, Proc::Running { started: 20 });
    f.proc(3, Proc::Running { started: 30 });
    f.proc(4, Proc::Running { started: 40 });
    // 9 is not in the table: gone.
    put_other(
        &dir,
        "th-9-1",
        &other_json("th-9-1", 9, Some(1), Some(BOOT)),
    );
    // Same pid, another start: the id was reused.
    put_other(
        &dir,
        "th-1-1",
        &other_json("th-1-1", 1, Some(11), Some(BOOT)),
    );
    // Alive, but written in another boot.
    put_other(
        &dir,
        "th-2-1",
        &other_json("th-2-1", 2, Some(20), Some(BOOT - 3600)),
    );
    // Alive, this boot (a few seconds of difference between two clock reads is the same boot).
    put_other(
        &dir,
        "th-3-1",
        &other_json("th-3-1", 3, Some(30), Some(BOOT + 3)),
    );
    // Alive, and says no start time: kept (it can't be shown stale), but foreign.
    put_other(&dir, "th-4-1", &other_json("th-4-1", 4, None, None));
    let before = names(&dir);
    let s = scan(&dir, caps(), &*f, Some(BOOT));
    let kept: BTreeSet<&str> = s.residents.iter().map(|r| r.owner.as_str()).collect();
    assert_eq!(kept, BTreeSet::from(["th-3-1", "th-4-1"]));
    let mut stale = s.stale.clone();
    stale.sort();
    assert_eq!(stale, ["th-1-1", "th-2-1", "th-9-1"]);
    for r in &s.residents {
        assert_eq!(
            r.foreign,
            r.owner == "th-4-1",
            "{}: no start time is no identity",
            r.owner
        );
    }
    assert_eq!(names(&dir), before, "the reader deletes nothing");
    // With no boot to compare, the other boot is not told apart.
    let s = scan(&dir, caps(), &*f, None);
    assert!(s.residents.iter().any(|r| r.owner == "th-2-1"));
}

#[test]
fn a_process_that_cannot_be_told_is_kept_and_its_entries_are_foreign() {
    let dir = scratch("unknown");
    let f = Fake::new();
    f.proc(5, Proc::Unknown);
    put_other(
        &dir,
        "th-5-1",
        &other_json("th-5-1", 5, Some(1), Some(BOOT)),
    );
    let s = scan(&dir, caps(), &*f, Some(BOOT));
    assert!(s.stale.is_empty(), "unknown is never taken for gone");
    let r: &Resident = &s.residents[0];
    assert!(r.foreign);
    assert_eq!(r.entries.len(), 1);
}

#[test]
fn a_missing_folder_reads_as_empty() {
    let f = Fake::new();
    let dir = scratch("none").join("not-there");
    assert_eq!(scan(&dir, caps(), &*f, None), Default::default());
}

#[test]
fn the_writer_only_ever_touches_its_own_file() {
    let dir = scratch("own-only");
    let f = Fake::new();
    f.proc(7, Proc::Running { started: 1 });
    let other = put_other(
        &dir,
        "th-7-1",
        &other_json("th-7-1", 7, Some(1), Some(BOOT)),
    );
    let bytes = std::fs::read(&other).unwrap();
    let o = own(&dir);
    o.put(entry("a", "reasoner", Some(1), true));
    o.set_busy(&BTreeSet::from(["reasoner".to_string()]), 1);
    assert!(o.remove("a"));
    assert!(!o.remove("a"), "already gone");
    assert_eq!(std::fs::read(&other).unwrap(), bytes);
    assert_eq!(names(&dir), ["th-7-1.json"]);
    // An entry that is not valid is not written.
    o.put(entry("two words", "reasoner", Some(1), true));
    assert_eq!(names(&dir), ["th-7-1.json"]);
    // Past the entries cap the oldest goes.
    for i in 0..20 {
        o.put(entry(&format!("i{i}"), "other", Some(1), true));
    }
    let es = o.entries();
    assert_eq!(es.len(), 16);
    assert_eq!(es[0].instance, "i4");
    assert!(
        std::fs::metadata(o.path()).unwrap().len() < 16_384,
        "inside the reader's cap"
    );
}

#[test]
fn the_writer_writes_only_when_a_flag_changes() {
    let dir = scratch("edge");
    let o = own(&dir);
    o.put(entry("a", "reasoner", Some(1), true));
    let on = BTreeSet::from(["reasoner".to_string()]);
    o.set_busy(&on, 1);
    std::fs::remove_file(o.path()).unwrap();
    o.set_busy(&on, 2);
    assert!(!o.path().exists(), "the same flags again: nothing written");
    o.set_busy(&BTreeSet::from(["catcher".to_string()]), 3);
    assert!(o.path().exists(), "a change is written");
    assert!(!o.entries()[0].busy);
}

#[test]
fn an_older_busy_order_that_arrives_late_is_ignored() {
    let dir = scratch("seq");
    let o = own(&dir);
    o.put(entry("a", "reasoner", Some(1), true));
    let on = BTreeSet::from(["reasoner".to_string()]);
    o.set_busy(&BTreeSet::new(), 2);
    o.set_busy(&on, 1);
    assert!(!o.entries()[0].busy, "order 1 came after order 2");
    o.set_busy(&on, 3);
    assert!(o.entries()[0].busy);
    // "" means every entry (the data names no roles).
    o.set_busy(&BTreeSet::new(), 4);
    o.set_busy(&BTreeSet::from([String::new()]), 5);
    assert!(o.entries()[0].busy);
}

// ---- the folder is named in data -----------------------------------------------------------

fn file_name(p: &Path) -> String {
    p.file_name().unwrap().to_string_lossy().into_owned()
}

#[test]
fn the_lock_and_reservation_come_from_the_data_for_the_route_and_the_machine() {
    use hideout_workbench::route_local::{real::RealMachine, MODELS_TOML, RUNTIME_TOML};
    let a = Arbiter::shipped();
    let spec = LocalSpec::shipped();
    assert_eq!(spec.gpu_lock, a.gpu_lock());
    assert_eq!(spec.reservation, a.reservation());
    assert_eq!(RealMachine::new(&spec).gpu_lock(), a.gpu_lock());
    // The runtime file no longer names them: the data does.
    assert!(!RUNTIME_TOML
        .lines()
        .any(|l| l.starts_with("gpu_lock") || l.starts_with("reservation")));
    // A route file with a line that hides where it is, or sits under AppData, is refused.
    for bad in [
        r"gpu_lock = 'rel.lock'",
        r"gpu_lock = 'C:\AI\..\x.lock'",
        r"reservation = 'C:\Users\me\AppData\Local\x'",
        r"reservation = '\\host\share\x'",
        r"gpu_lock = 'C:\Users\x\APPDAT~1\x.lock'",
    ] {
        let r = LocalSpec::from_parts(&format!("{bad}\n{RUNTIME_TOML}"), MODELS_TOML);
        assert!(r.is_err(), "{bad}");
    }
    // A copy of an older file that names its own lock keeps it.
    let own = LocalSpec::from_parts(
        &format!("gpu_lock = 'C:\\mine\\x.lock'\n{RUNTIME_TOML}"),
        MODELS_TOML,
    )
    .unwrap();
    assert_eq!(own.gpu_lock, Path::new(r"C:\mine\x.lock"));
    assert_eq!(own.reservation, a.reservation());
}

#[test]
fn the_resident_folder_is_named_in_data_and_nowhere_else_in_the_source() {
    let a = Arbiter::shipped();
    let dir = a.gpu_dir().to_string_lossy().into_owned();
    assert!(dir.ends_with("gpu"), "{dir}");
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut hits = Vec::new();
    let mut stack = vec![src.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).unwrap();
                let forms = [
                    dir.clone(),
                    dir.replace('\\', "\\\\"),
                    dir.replace('\\', "/"),
                    r"config\gpu".to_string(),
                    r"config\\gpu".to_string(),
                    "config/gpu".to_string(),
                    r#".join("residents")"#.to_string(),
                    r#"join("gpu")"#.to_string(),
                    // The lock and the reservation (#1874): their paths and their file names.
                    a.gpu_lock().to_string_lossy().into_owned(),
                    a.gpu_lock().to_string_lossy().replace('\\', "\\\\"),
                    a.reservation().to_string_lossy().into_owned(),
                    a.reservation().to_string_lossy().replace('\\', "\\\\"),
                    file_name(a.gpu_lock()),
                    file_name(a.reservation()),
                ];
                // This file's own words are in tests/, not src/.
                if forms.iter().any(|f| text.contains(f.as_str())) {
                    hits.push(p.strip_prefix(&src).unwrap().display().to_string());
                }
            }
        }
    }
    assert!(hits.is_empty(), "the folder is built by hand in: {hits:?}");
    // And the data really is the one place: the shipped file says it.
    let toml = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("runtimes/arbiter.toml"),
    )
    .unwrap();
    assert!(toml.contains(&dir));
}

// ---- review fixes (PR 1932) ---------------------------------------------------------------

const TWO_ROLES: &str = r#"
[[role]]
id = "reasoner"
words = "deep thinker"

[[role]]
id = "catcher"
words = "quick helper"

[[model]]
roles = ["reasoner", "catcher"]
match = "*qwen4-35b-a3b*"
name = "qwen/qwen4-35b-a3b"
everyday_context = 262144
vram_mib = 28200
"#;

fn warm_of(route: LocalRoute, f: &Arc<Fake>) -> Warm {
    Warm::shared(
        Arc::new(Mutex::new(route)),
        f.clone(),
        Arc::new(|| {}),
        Arc::new(std::time::Instant::now),
    )
}

#[test]
fn a_hold_through_any_role_of_a_model_makes_it_busy() {
    use hideout_workbench::route_local::RUNTIME_TOML;
    let rec = scratch("rec7");
    let dir = scratch("roles");
    let f = Fake::new();
    let o = own(&dir);
    let spec = LocalSpec::from_parts(RUNTIME_TOML, TWO_ROLES).unwrap();
    let mut r = LocalRoute::new(spec)
        .with_record(rec.join("local-loads.json"))
        .with_gpu(o.clone());
    r.prepare(&*f, false, &stop(), &mut |_| {}).unwrap();
    assert_eq!(read_own(&o)["entries"][0]["class"], "reasoner");
    let warm = warm_of(r, &f);
    let busy = || read_own(&o)["entries"][0]["busy"].as_bool().unwrap();
    // The model's class is the first role; a reply through its second still holds it.
    warm.turn_began_for(Some("catcher"));
    assert!(busy(), "the second role's reply holds the model");
    warm.turn_ended_for(Some("catcher"));
    assert!(!busy());
    warm.set_holds_by(1, 0, BTreeMap::from([("catcher".to_string(), 1)]));
    assert!(busy());
}

#[test]
fn a_load_made_under_a_hold_is_written_busy_and_goes_idle_with_the_hold() {
    let rec = scratch("rec8");
    let dir = scratch("underhold");
    let f = Fake::new();
    let o = own(&dir);
    let r = spec_route(&rec, &o);
    let warm = warm_of(r, &f);
    // A reply is held on the deep thinker before its model is in the file (a start under way).
    warm.turn_began_for(Some("reasoner"));
    assert!(!o.path().exists(), "nothing loaded yet");
    // The load happens now, on the route the warm-up shares.
    let mut r2 = spec_route(&rec, &o);
    r2.prepare(&*f, false, &stop(), &mut |_| {}).unwrap();
    assert_eq!(
        read_own(&o)["entries"][0]["busy"],
        true,
        "written busy, not idle until the next edge"
    );
    warm.turn_ended_for(Some("reasoner"));
    assert_eq!(read_own(&o)["entries"][0]["busy"], false);
}

#[test]
fn an_unload_with_an_unreadable_list_also_leaves_the_file() {
    let rec = scratch("rec9");
    let dir = scratch("unreadable");
    let f = Fake::new();
    let o = own(&dir);
    let mut r = spec_route(&rec, &o);
    r.prepare(&*f, false, &stop(), &mut |_| {}).unwrap();
    assert!(o.path().exists());
    f.down.store(true, std::sync::atomic::Ordering::SeqCst);
    r.release(&*f);
    assert!(
        !o.path().exists(),
        "a model this route no longer tracks is not listed"
    );
}

#[test]
fn leftover_stale_files_do_not_use_up_the_cap_and_the_listing_is_bounded() {
    let dir = scratch("leftovers");
    let f = Fake::new();
    f.proc(7, Proc::Running { started: 1 });
    // 100 leftovers of dead runs (pid 9 is gone), named so they sort before the live ones.
    for i in 0..100 {
        let owner = format!("a-9-{i:03}");
        put_other(&dir, &owner, &other_json(&owner, 9, Some(1), Some(BOOT)));
    }
    for i in 0..64 {
        let owner = format!("th-7-{i:03}");
        put_other(&dir, &owner, &other_json(&owner, 7, Some(1), Some(BOOT)));
    }
    let s = scan(&dir, caps(), &*f, Some(BOOT));
    assert_eq!(
        s.residents.len(),
        64,
        "every live file, behind 100 stale ones"
    );
    assert_eq!(s.stale.len(), 100);
    assert!(!s.over_cap);
    // A flood of names is bounded: at most four times the cap are looked at.
    let dir = scratch("flood");
    for i in 0..400 {
        let owner = format!("a-9-{i:03}");
        std::fs::write(dir.join(format!("{owner}.json")), b"{}").unwrap();
    }
    let s = scan(&dir, caps(), &*f, Some(BOOT));
    assert!(s.over_cap);
    assert_eq!(s.skipped, 256, "only 4 x 64 names were opened");
}

#[test]
fn numbers_in_a_file_are_bounded() {
    let dir = scratch("numbers");
    let f = Fake::new();
    f.proc(7, Proc::Running { started: 1 });
    let good = other_json("th-7-1", 7, Some(1), Some(BOOT));
    put_other(&dir, "th-7-1", &good);
    let cases = [
        ("mib", json!(0)),
        ("mib", json!(1_048_577u64)),
        ("mib", json!(u64::MAX)),
        ("ram_mib", json!(u64::MAX)),
        ("context", json!(u64::MAX)),
    ];
    for (i, (field, v)) in cases.iter().enumerate() {
        let owner = format!("th-7-n{i}");
        let mut x = good.clone();
        x["owner"] = json!(owner);
        x["entries"][0][field] = v.clone();
        put_other(&dir, &owner, &x);
    }
    // An estimate of 0 is still a number the file may say; only a "measured" 0 is no reading.
    let mut x = good.clone();
    x["owner"] = json!("th-7-est");
    x["entries"][0]["mib"] = json!(0);
    x["entries"][0]["mib_measured"] = json!(false);
    put_other(&dir, "th-7-est", &x);
    let s = scan(&dir, caps(), &*f, Some(BOOT));
    let kept: BTreeSet<&str> = s.residents.iter().map(|r| r.owner.as_str()).collect();
    assert_eq!(kept, BTreeSet::from(["th-7-1", "th-7-est"]));
    assert_eq!(s.skipped, cases.len(), "{s:?}");
}
