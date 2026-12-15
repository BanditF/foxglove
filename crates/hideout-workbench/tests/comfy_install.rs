//! G4a: the start check of the pinned picture and video maker (`route_comfy::install`). Window-free
//! and fake-only: an in-memory file system for most checks, and scratch folders under the build
//! target (never %TEMP%, never `C:\AI`) for the real one. Nothing is started, run or downloaded.
//!
//! What must hold:
//! - No record, or a record for another pin, a different format or with an odd entry, is never `Ok`.
//! - Fast: a missing file, a changed size or time, a changed interpreter, and a start file whose bytes
//!   changed while its size and time did not, are each a repair; a file ComfyUI writes while it runs
//!   (`__pycache__`, `user`, `output`, `.venv` apart from the interpreter) is never judged.
//! - Full: one byte changed deep in the tree, with the size and time kept, is a repair.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use hideout_workbench::route_comfy::install::{
    self, hex, is_runtime_path, Fs, RealFs, Stat, Verdict, MAX_RECORD_BYTES,
};
use hideout_workbench::route_comfy::pin::Pin;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

fn sha(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// An in-memory disk.
#[derive(Default, Clone)]
struct FakeFs {
    files: BTreeMap<PathBuf, (Vec<u8>, u64)>,
    /// Folders that are links or junctions.
    links: Vec<PathBuf>,
}

impl Fs for FakeFs {
    fn read_text(&self, path: &Path, cap: u64) -> io::Result<String> {
        let (b, _) = self
            .files
            .get(path)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        if b.len() as u64 > cap {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "too big"));
        }
        String::from_utf8(b.clone()).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))
    }
    fn stat(&self, path: &Path) -> Option<Stat> {
        self.files.get(path).map(|(b, t)| Stat {
            size: b.len() as u64,
            mtime_ms: *t,
        })
    }
    fn plain_parents(&self, _base: &Path, path: &Path) -> bool {
        !self.links.iter().any(|l| path.starts_with(l))
    }
    fn sha256(&self, path: &Path) -> io::Result<String> {
        self.files
            .get(path)
            .map(|(b, _)| sha(b))
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
}

const PY: &str = r"C:\fake\python312\python.exe";

fn pin() -> Pin {
    Pin::shipped()
        .unwrap()
        .with_root(PathBuf::from(r"C:\fake\comfy"))
}

fn at(pin: &Pin, rel: &str) -> PathBuf {
    rel.split('/').fold(pin.dir(), |p, part| p.join(part))
}

/// The payload of a fake install: (relative path, bytes, mtime).
fn payload() -> Vec<(&'static str, &'static [u8], u64)> {
    vec![
        ("app/.venv/Scripts/python.exe", b"launcher-bytes", 1_000),
        ("app/.venv/pyvenv.cfg", b"home = C:/fake/python312", 1_500),
        ("app/main.py", b"print('main')", 2_000),
        ("app/server.py", b"server = 1", 3_000),
        ("app/execution.py", b"execution = 1", 4_000),
        ("app/nodes.py", b"nodes = 1", 5_000),
        ("app/folder_paths.py", b"paths = 1", 6_000),
        ("app/comfy/model_base.py", b"class Model: pass", 7_000),
        ("app/comfy/deep/leaf.py", b"leaf = 'abcdefgh'", 8_000),
        ("app/extra_model_paths.yaml", b"arete: {}", 9_000),
    ]
}

/// A disk holding the payload and the record the install script would have written.
fn world() -> (Pin, FakeFs) {
    let pin = pin();
    let mut fs = FakeFs::default();
    let mut files = serde_json::Map::new();
    for (rel, bytes, t) in payload() {
        fs.files.insert(at(&pin, rel), (bytes.to_vec(), t));
        files.insert(
            rel.to_string(),
            json!({"size": bytes.len(), "mtime": t, "sha256": sha(bytes)}),
        );
    }
    fs.files
        .insert(PathBuf::from(PY), (b"base interpreter".to_vec(), 1));
    let record = json!({
        "version": 1, "commit": pin.commit, "folder": pin.folder,
        "installed": "2026-12-14T12:00:00", "uv": "0.12.15",
        "python": {"path": PY, "size": 16, "version": "3.12.10"},
        "files": files,
    });
    put_record(&pin, &mut fs, &record);
    (pin, fs)
}

fn put_record(pin: &Pin, fs: &mut FakeFs, record: &Value) {
    fs.files.insert(
        pin.dir().join(install::RECORD),
        (serde_json::to_vec(record).unwrap(), 1),
    );
}

fn edit_record(pin: &Pin, fs: &mut FakeFs, f: impl FnOnce(&mut Value)) {
    let mut v: Value = serde_json::from_str(
        &fs.read_text(&pin.dir().join(install::RECORD), 1 << 24)
            .unwrap(),
    )
    .unwrap();
    f(&mut v);
    put_record(pin, fs, &v);
}

fn repaired(v: &Verdict) -> bool {
    matches!(v, Verdict::NeedsRepair { .. })
}

#[test]
fn a_matching_copy_is_ok_fast_and_full() {
    let (pin, fs) = world();
    assert_eq!(install::check(&fs, &pin, false), Verdict::Ok);
    assert_eq!(install::check(&fs, &pin, true), Verdict::Ok);
    assert_eq!(file_count(&pin, &fs), 10);
}

fn file_count(pin: &Pin, fs: &FakeFs) -> usize {
    install::Install::read(fs, pin).unwrap().file_count()
}

#[test]
fn no_record_is_not_installed() {
    let pin = pin();
    let fs = FakeFs::default();
    assert_eq!(install::check(&fs, &pin, false), Verdict::NotInstalled);
    assert_eq!(install::check(&fs, &pin, true), Verdict::NotInstalled);
}

#[test]
fn a_record_that_cannot_be_used_is_a_repair_never_ok() {
    // another pin, another format version, an unknown field, an escaping path, a bad hash, not JSON, too big
    type Edit = Box<dyn Fn(&mut Value)>;
    let cases: Vec<(&str, Edit)> = vec![
        ("commit", Box::new(|v| v["commit"] = json!("0".repeat(40)))),
        ("folder", Box::new(|v| v["folder"] = json!("000000000000"))),
        ("version", Box::new(|v| v["version"] = json!(2))),
        ("field", Box::new(|v| v["extra"] = json!(1))),
        (
            "escape",
            Box::new(|v| {
                v["files"]["../outside.py"] =
                    json!({"size": 1, "mtime": 1, "sha256": "0".repeat(64)})
            }),
        ),
        (
            "drive",
            Box::new(|v| {
                v["files"]["C:/x.py"] = json!({"size": 1, "mtime": 1, "sha256": "0".repeat(64)})
            }),
        ),
        (
            "hash",
            Box::new(|v| v["files"]["app/main.py"]["sha256"] = json!("ABC")),
        ),
        ("no python", Box::new(|v| v["python"]["path"] = json!(""))),
    ];
    for (name, edit) in cases {
        let (pin, mut fs) = world();
        edit_record(&pin, &mut fs, |v| edit(v));
        let v = install::check(&fs, &pin, false);
        assert!(repaired(&v), "{name}: {v:?}");
    }
    let (pin, mut fs) = world();
    fs.files
        .insert(pin.dir().join(install::RECORD), (b"not json".to_vec(), 1));
    assert!(repaired(&install::check(&fs, &pin, false)));
    fs.files.insert(
        pin.dir().join(install::RECORD),
        (vec![b' '; MAX_RECORD_BYTES as usize + 1], 1),
    );
    assert!(repaired(&install::check(&fs, &pin, false)));
}

#[test]
fn a_missing_or_resized_or_retimed_file_is_a_repair() {
    let (pin, mut fs) = world();
    let leaf = at(&pin, "app/comfy/deep/leaf.py");
    let saved = fs.files[&leaf].clone();
    fs.files.remove(&leaf);
    assert!(repaired(&install::check(&fs, &pin, false)));
    fs.files
        .insert(leaf.clone(), (b"longer than before!".to_vec(), saved.1));
    assert!(repaired(&install::check(&fs, &pin, false)));
    fs.files
        .insert(leaf.clone(), (saved.0.clone(), saved.1 + 1));
    assert!(repaired(&install::check(&fs, &pin, false)));
    fs.files.insert(leaf, saved);
    assert_eq!(install::check(&fs, &pin, false), Verdict::Ok);
}

#[test]
fn a_start_file_changed_with_the_same_size_and_time_is_caught_by_its_hash() {
    // main.py: same length, same time, other bytes. Only the start-file hash can see it.
    let (pin, mut fs) = world();
    let main = at(&pin, "app/main.py");
    let (bytes, t) = fs.files[&main].clone();
    let mut other = bytes.clone();
    other[0] ^= 1;
    fs.files.insert(main, (other, t));
    let v = install::check(&fs, &pin, false);
    assert!(repaired(&v), "{v:?}");
    // the same for the interpreter's launcher, which is under a runtime folder yet judged as a start file
    let (pin, mut fs) = world();
    let py = at(&pin, "app/.venv/Scripts/python.exe");
    let (bytes, t) = fs.files[&py].clone();
    let mut other = bytes.clone();
    other[1] ^= 1;
    fs.files.insert(py, (other, t));
    assert!(repaired(&install::check(&fs, &pin, false)));
}

#[test]
fn a_start_file_the_record_leaves_out_is_a_repair() {
    let (pin, mut fs) = world();
    edit_record(&pin, &mut fs, |v| {
        v["files"].as_object_mut().unwrap().remove("app/server.py");
    });
    assert!(repaired(&install::check(&fs, &pin, false)));
}

#[test]
fn a_changed_byte_deep_in_the_tree_is_caught_by_the_full_check_only() {
    let (pin, mut fs) = world();
    let leaf = at(&pin, "app/comfy/deep/leaf.py");
    let (bytes, t) = fs.files[&leaf].clone();
    let mut other = bytes;
    other[10] ^= 1;
    fs.files.insert(leaf, (other, t));
    assert_eq!(
        install::check(&fs, &pin, false),
        Verdict::Ok,
        "the fast check stamps, it does not hash"
    );
    let v = install::check(&fs, &pin, true);
    assert!(repaired(&v), "{v:?}");
}

#[test]
fn the_base_interpreter_changed_or_gone_is_a_repair() {
    let (pin, mut fs) = world();
    let py = PathBuf::from(PY);
    fs.files.insert(py.clone(), (b"a newer python".to_vec(), 2));
    assert!(repaired(&install::check(&fs, &pin, false)));
    fs.files.remove(&py);
    assert!(repaired(&install::check(&fs, &pin, false)));
}

#[test]
fn what_the_maker_writes_while_it_runs_is_never_judged() {
    let (pin, mut fs) = world();
    // a record that lists files in runtime folders (a stale or hostile one) and a disk where they changed or are gone
    edit_record(&pin, &mut fs, |v| {
        for rel in [
            "app/comfy/__pycache__/model_base.cpython-312.pyc",
            "app/user/default/comfy.settings.json",
            "app/output/hw/x.mp4",
            "app/.venv/Lib/site-packages/x.py",
        ] {
            v["files"][rel] = json!({"size": 5, "mtime": 5, "sha256": "1".repeat(64)});
        }
    });
    fs.files.insert(
        at(&pin, "app/comfy/__pycache__/model_base.cpython-312.pyc"),
        (b"changed".to_vec(), 99),
    );
    assert_eq!(install::check(&fs, &pin, false), Verdict::Ok);
    assert_eq!(install::check(&fs, &pin, true), Verdict::Ok);
    let dirs = pin.runtime_dirs.clone();
    assert!(is_runtime_path("app/comfy/__pycache__/a.pyc", &dirs));
    assert!(is_runtime_path("app/User/x", &dirs));
    assert!(!is_runtime_path("app/comfy/users_guide.py", &dirs));
    assert!(!is_runtime_path("app/main.py", &dirs));
}

/// The real file system on a scratch folder: a copy that the record describes, then a change that
/// keeps size and time.
#[test]
fn the_real_file_system_checks_a_scratch_copy_and_sees_a_same_size_change() {
    let base = scratch::temp_dir();
    let root = base.join("root");
    let pin = Pin::shipped().unwrap().with_root(root.clone());
    let dir = pin.dir();
    let mut files = serde_json::Map::new();
    for (rel, bytes, _) in payload() {
        let p = rel.split('/').fold(dir.clone(), |p, part| p.join(part));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, bytes).unwrap();
        let st = RealFs.stat(&p).unwrap();
        files.insert(
            rel.to_string(),
            json!({"size": st.size, "mtime": st.mtime_ms, "sha256": sha(bytes)}),
        );
    }
    let py = base.join("python.exe");
    std::fs::write(&py, b"base interpreter").unwrap();
    let record = json!({
        "version": 1, "commit": pin.commit, "folder": pin.folder,
        "installed": "2026-12-14T12:00:00", "uv": "0.12.15",
        "python": {"path": py.to_string_lossy(), "size": 16, "version": "3.12.10"},
        "files": files,
    });
    std::fs::write(
        dir.join(install::RECORD),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    assert_eq!(install::check(&RealFs, &pin, true), Verdict::Ok);

    let main = dir.join("app").join("main.py");
    let before = std::fs::metadata(&main).unwrap().modified().unwrap();
    let mut b = std::fs::read(&main).unwrap();
    b[0] ^= 1;
    std::fs::write(&main, &b).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&main)
        .unwrap()
        .set_modified(before)
        .unwrap();
    let v = install::check(&RealFs, &pin, false);
    assert!(repaired(&v), "{v:?}");

    std::fs::remove_file(&main).unwrap();
    assert!(repaired(&install::check(&RealFs, &pin, false)));
    // nothing was written outside the scratch folder, and the check wrote nothing in it
    assert!(!dir.join("app").join("main.py").exists());
}

#[test]
fn a_link_as_a_folder_above_a_recorded_file_is_a_repair() {
    let (pin, mut fs) = world();
    assert_eq!(install::check(&fs, &pin, false), Verdict::Ok);
    // `app/comfy` becomes a junction: its files still stat fine through it
    fs.links.push(at(&pin, "app/comfy"));
    let v = install::check(&fs, &pin, false);
    assert!(repaired(&v), "{v:?}");
    // a link that holds no recorded file changes nothing
    let (pin, mut fs) = world();
    fs.links.push(at(&pin, "app/elsewhere"));
    assert_eq!(install::check(&fs, &pin, false), Verdict::Ok);
}

#[test]
fn the_environments_config_is_a_start_file_and_a_change_to_it_is_a_repair() {
    let (pin, mut fs) = world();
    assert!(pin.start_files.iter().any(|f| f == "app/.venv/pyvenv.cfg"));
    let cfg = at(&pin, "app/.venv/pyvenv.cfg");
    let (bytes, t) = fs.files[&cfg].clone();
    let mut other = bytes;
    other[7] ^= 1; // same size, same time
    fs.files.insert(cfg, (other, t));
    assert!(repaired(&install::check(&fs, &pin, false)));
}
