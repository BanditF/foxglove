//! G4f: the in-app install of the pinned picture and video maker (`route_comfy::setup`). Window-free
//! and fake-only: a scripted network (every address is the pin's own and is answered by the test, no
//! test reaches a network), a fake uv that makes files and counts its calls (no process starts), a
//! fake inspection of the install folder's path, and scratch folders under the build target (never
//! %TEMP%, never `C:\AI`).
//!
//! What must hold, and the mutation each test catches:
//! - **The step lists are one list** (`the_step_list_is_the_scripts`, `the_uv_words_are_the_scripts`,
//!   `the_model_order_is_the_pins_and_the_scripts`). Mutation: a step added or renamed on one side;
//!   `--require-hashes` or `--only-binary` dropped from uv's line.
//! - **The folder is judged, never changed** (`a_folder_with_a_junction_or_a_foreign_owner_is_refused`,
//!   `a_folder_another_account_can_rename_is_refused`, `an_unreadable_path_is_a_refusal`,
//!   `the_pins_folders_are_the_two_allowed`). Mutation: `problems` ignoring the owner or the hazard
//!   mask; an unread path passing.
//! - **Unpack guards** (`entry_names_...`, `an_archive_that_climbs_out_is_rejected_and_nothing_stays`,
//!   `a_link_entry_is_rejected`, `the_limits_are_judged_before_a_byte_is_written`, `a_name_taken_is_never_replaced`).
//!   Mutation: no `..` check; a link entry written as a file; no cap; "create new" replaced by create.
//! - **No yes, no byte; no yes, no network for uv** (`no_press_no_download`, `the_online_step_needs_its_own_yes`).
//! - **The whole install** (`a_fresh_install_runs_every_step_and_the_check_passes`, resume, repair,
//!   gaming, mismatch, uv failures).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hideout_workbench::download::disk::{Disk, Part, RealDisk};
use hideout_workbench::download::net::{Ask, Head, NetError, Transport};
use hideout_workbench::download::{Button, Card, Control, State};
use hideout_workbench::gaming::Cause;
use hideout_workbench::route_comfy::install::{self, hex, RealFs, Verdict};
use hideout_workbench::route_comfy::pin::{Download, Pin};
use hideout_workbench::route_comfy::setup::fetch::{CardFetch, Fetch, Fetched, Press};
use hideout_workbench::route_comfy::setup::python::{self, Hive, Registry};
use hideout_workbench::route_comfy::setup::root::{
    self, chain_paths, judge, plain_dir, problems, Chain, Fact, Other, Refusal, Roots, HAZARD_MASK,
};
use hideout_workbench::route_comfy::setup::unpack::{self, Entry};
use hideout_workbench::route_comfy::setup::uv::{self, Call, Ran, RunError, Runner};
use hideout_workbench::route_comfy::setup::{
    plan, Asked, Event, Failure, Program, Setup, State as SetupState, Step, What, WHEELS_YES_ID,
};
use hideout_workbench::route_comfy::{LOCK_TXT, PIN_TOML};
use sha2::{Digest, Sha256};

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

const SCRIPT: &str = include_str!("../../../tools/comfyui-install.ps1");
const GIB: u64 = 1 << 30;

fn sha(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

// ---------------------------------------------------------------------------------------------
// One list: the script's and this crate's.

/// The quoted words of the script's one-line list `$name = @('a', 'b', ...)`.
fn script_list(name: &str) -> Vec<String> {
    let start = format!("${name} = @(");
    let line = SCRIPT
        .lines()
        .find(|l| l.trim_start().starts_with(&start))
        .unwrap_or_else(|| panic!("the script has no {name} line"));
    line.split('\'')
        .skip(1)
        .step_by(2)
        .map(String::from)
        .collect()
}

#[test]
fn the_step_list_is_the_scripts() {
    let ours: Vec<&str> = Step::ALL.iter().map(|s| s.id()).collect();
    let theirs = script_list("InstallSteps");
    assert_eq!(
        ours, theirs,
        "the app's steps and the script's steps must be one list"
    );
}

#[test]
fn the_uv_words_are_the_scripts() {
    let pin = Pin::shipped().unwrap();
    let py = Path::new(r"C:\x\app\.venv\Scripts\python.exe");
    let lock = Path::new(r"C:\x\lock.txt");
    let online = uv::args_pip(&pin, py, lock, true).unwrap();
    let offline = uv::args_pip(&pin, py, lock, false).unwrap();
    // The one difference is `--offline`, which is first after the interpreter.
    assert!(!online.contains(&"--offline".to_string()));
    assert_eq!(offline[4], "--offline");
    let mut without = offline.clone();
    without.remove(4);
    assert_eq!(without, online);
    // Every pinned word is one the script gives uv, in the same order.
    let fixed = uv::PIP_FIXED.map(|w| format!("'{w}'")).join(", ");
    assert!(
        SCRIPT.contains(&format!("{fixed}, '-r', $LockFile")),
        "{fixed}"
    );
    let after = format!(
        "'--extra-index-url', $p.torch_index, '--index-strategy', '{}'",
        uv::PIP_AFTER_LOCK[2]
    );
    assert!(SCRIPT.contains(&after));
    assert!(SCRIPT.contains("$uvArgs = @('pip', 'install', '--python', $py)"));
    assert!(SCRIPT.contains("$uvArgs += '--offline'"));
    // Every `pip install` carries the hash requirement and wheels only.
    for a in [&online, &offline] {
        let i = a
            .iter()
            .position(|w| w == "--require-hashes")
            .expect("--require-hashes");
        assert_eq!(a[i + 1], "--only-binary");
        assert_eq!(a[i + 2], ":all:");
    }
    // Python is not searched for by uv (`uv python find` runs every candidate): there is no such call.
    assert!(!uv::PIP_FIXED.contains(&"find"));
    let v = uv::args_venv(Path::new(r"C:\py\python.exe"), Path::new(r"C:\x\.venv")).unwrap();
    assert_eq!(&v[..1], ["venv"]);
    assert_eq!(&v[3..5], ["--no-python-downloads", "--quiet"]);
    assert!(SCRIPT.contains("'--no-python-downloads', '--quiet', (Join-Path $app '.venv')"));
    // The child's variables: the same two the script sets.
    let env = uv::child_env(
        &|n| (n == "PATH").then(|| OsString::from("p")),
        Path::new(r"C:/x/_uv-cache"),
        Path::new(r"C:/x/_uv-python"),
    );
    assert!(env.iter().any(|(k, v)| k == "UV_NO_CONFIG" && v == "1"));
    assert!(env
        .iter()
        .any(|(k, v)| k == "UV_PYTHON_DOWNLOADS" && v == "never"));
    assert!(SCRIPT.contains("$env:UV_NO_CONFIG = '1'; $env:UV_PYTHON_DOWNLOADS = 'never'"));
}

#[test]
fn the_child_gets_no_secret_and_no_setting_of_the_apps() {
    let all: Vec<(String, OsString)> = [
        "PATH",
        "SYSTEMROOT",
        "LOCALAPPDATA",
        "ANTHROPIC_API_KEY",
        "HF_TOKEN",
        "GITHUB_TOKEN",
        "UV_INDEX_URL",
        "UV_EXTRA_INDEX_URL",
        "PIP_INDEX_URL",
        "HTTPS_PROXY",
        "FOXGLOVE_CONFIG_DIR",
        "VIRTUAL_ENV",
    ]
    .iter()
    .map(|n| ((*n).to_string(), OsString::from("v")))
    .collect();
    let env = uv::child_env(
        &|n| {
            all.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(n))
                .map(|(_, v)| v.clone())
        },
        Path::new(r"C:/x/_uv-cache"),
        Path::new(r"C:/x/_uv-python"),
    );
    let names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
    for banned in [
        "ANTHROPIC_API_KEY",
        "HF_TOKEN",
        "GITHUB_TOKEN",
        "UV_INDEX_URL",
        "UV_EXTRA_INDEX_URL",
        "PIP_INDEX_URL",
        "HTTPS_PROXY",
        "FOXGLOVE_CONFIG_DIR",
        "VIRTUAL_ENV",
    ] {
        assert!(!names.contains(&banned), "{banned} reached the child");
    }
    assert!(names.contains(&"PATH") && names.contains(&"SYSTEMROOT"));
    assert!(names.contains(&"UV_NO_CONFIG"));
}

#[test]
fn the_model_order_is_the_pins_and_the_scripts() {
    // The script numbers the questions by the pin's order (Q-D3 is the first file).
    assert!(SCRIPT.contains("$n = 3"));
    assert!(SCRIPT.contains("foreach ($d in $cfg.Downloads)"));
    let pin = Pin::shipped().unwrap();
    let ids: Vec<&str> = pin.downloads.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids[0], "minimax-h3-video-model");
    // The app takes the pin's order whatever order it is asked in: `the_models_come_after_the_maker_...`.
}

#[test]
fn the_plan_of_each_state() {
    assert_eq!(plan(SetupState::Fresh), Step::ALL.to_vec());
    assert_eq!(plan(SetupState::Installed), vec![Step::Root, Step::Check]);
    let resumed = plan(SetupState::Unpacked);
    assert_eq!(resumed[0], Step::Root);
    assert_eq!(resumed[1], Step::Python);
    assert!(!resumed.contains(&Step::Archive) && !resumed.contains(&Step::Unpack));
    assert_eq!(*resumed.last().unwrap(), Step::Check);
}

// ---------------------------------------------------------------------------------------------
// The folder is judged, never changed.

fn fact(path: &str) -> Fact {
    Fact {
        path: path.into(),
        exists: true,
        reparse: false,
        owner: "me".into(),
        owner_trusted: true,
        others: Vec::new(),
        locked: false,
    }
}

fn safe_chain(root: &Path) -> Vec<Fact> {
    let paths = chain_paths(root);
    let n = paths.len();
    paths
        .iter()
        .enumerate()
        .map(|(i, p)| Fact {
            locked: i + 1 == n,
            ..fact(&p.display().to_string())
        })
        .collect()
}

#[test]
fn a_safe_path_passes_and_a_chain_starts_at_the_drive() {
    let paths = chain_paths(Path::new(r"C:\AI\runtimes\hideout\comfyui"));
    let shown: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
    assert_eq!(
        shown,
        [
            r"C:\",
            r"C:\AI",
            r"C:\AI\runtimes",
            r"C:\AI\runtimes\hideout",
            r"C:\AI\runtimes\hideout\comfyui"
        ]
    );
    let facts = safe_chain(Path::new(r"C:\AI\runtimes\hideout\comfyui"));
    assert_eq!(judge(Some(&facts)), Ok(()));
}

#[test]
fn a_folder_with_a_junction_or_a_foreign_owner_is_refused() {
    let mut facts = safe_chain(Path::new(r"C:\AI\x\y"));
    facts[1].reparse = true;
    let r = judge(Some(&facts)).unwrap_err();
    assert!(
        matches!(&r, Refusal::Hard(v) if v.len() == 1 && v[0].contains("junction")),
        "{r:?}"
    );
    let mut facts = safe_chain(Path::new(r"C:\AI\x\y"));
    facts[2].owner = "S-1-5-21-9".into();
    facts[2].owner_trusted = false;
    let r = judge(Some(&facts)).unwrap_err();
    assert!(
        matches!(&r, Refusal::Hard(v) if v[0].contains("owned by S-1-5-21-9")),
        "{r:?}"
    );
    // The install folder itself too.
    let mut facts = safe_chain(Path::new(r"C:\AI\x\y"));
    facts[3].reparse = true;
    assert!(matches!(judge(Some(&facts)), Err(Refusal::Hard(_))));
}

#[test]
fn a_folder_another_account_can_rename_is_refused() {
    for (right, mask) in [
        ("delete", 0x10000),
        ("delete child", 0x40),
        ("change permissions", 0x40000),
        ("take ownership", 0x80000),
        ("everything", 0x1000_0000),
    ] {
        let mut facts = safe_chain(Path::new(r"C:\AI\runtimes\hideout\comfyui"));
        facts[2].others.push(Other {
            name: "BUILTIN\\Users".into(),
            mask,
        });
        let r = judge(Some(&facts)).unwrap_err();
        assert!(
            matches!(&r, Refusal::Above(v) if v.len() == 1 && v[0].contains("rename")),
            "{right}: {r:?}"
        );
        assert_ne!(mask & HAZARD_MASK, 0);
    }
    // Plain write or read on an ancestor is not a hazard by itself (Windows renames through Delete).
    let mut facts = safe_chain(Path::new(r"C:\AI\runtimes\hideout\comfyui"));
    facts[1].others.push(Other {
        name: "BUILTIN\\Users".into(),
        mask: 0x1200A9,
    });
    assert_eq!(judge(Some(&facts)), Ok(()));
    // The folder's own rights are the lock's matter, not a hazard.
    let n = facts.len();
    facts[n - 1].others.push(Other {
        name: "BUILTIN\\Users".into(),
        mask: 0x1F01FF,
    });
    assert_eq!(problems(&facts).above, Vec::<String>::new());
}

#[test]
fn an_open_install_folder_is_not_acceptable_and_says_what_to_do() {
    let mut facts = safe_chain(Path::new(r"C:\AI\runtimes\hideout\comfyui"));
    let n = facts.len();
    facts[n - 1].locked = false;
    assert_eq!(judge(Some(&facts)), Err(Refusal::NotLocked));
    // A folder that isn't there yet is not locked either.
    facts[n - 1].exists = false;
    assert_eq!(judge(Some(&facts)), Err(Refusal::NotLocked));
    for r in [
        Refusal::NotLocked,
        Refusal::Unreadable,
        Refusal::Hard(vec![]),
        Refusal::Above(vec![]),
        Refusal::NotAllowed("x"),
    ] {
        let s = r.next_step();
        assert!(s.contains("Set up") || s.contains("press"), "{s}");
        assert!(s.is_ascii() && !s.contains('\n'));
    }
}

#[test]
fn an_unreadable_path_is_a_refusal() {
    assert_eq!(judge(None), Err(Refusal::Unreadable));
    assert_eq!(judge(Some(&[])), Err(Refusal::Unreadable));
}

#[test]
fn the_pins_folders_are_the_two_allowed() {
    let pin = Pin::shipped().unwrap();
    let r = Roots::confined(&pin).unwrap();
    assert_eq!(r.root(), pin.root);
    // Moved somewhere else (by hand, by a bad update): refused before anything is read or written.
    let mut other = pin.clone();
    other.root = PathBuf::from(r"C:\Users\x\ai-runtimes\comfyui");
    assert!(matches!(
        Roots::confined(&other),
        Err(Refusal::NotAllowed(_))
    ));
    let mut other = pin.clone();
    other.image_models = PathBuf::from(r"D:\models");
    assert!(matches!(
        Roots::confined(&other),
        Err(Refusal::NotAllowed(_))
    ));
    // Case is not a way round it, and neither is a trailing slash.
    let mut same = pin.clone();
    same.root = PathBuf::from(r"c:\ai\runtimes\hideout\comfyui\");
    assert!(Roots::confined(&same).is_ok());
}

#[test]
fn plain_folders_only() {
    for ok in [r"C:\AI\x", r"D:\a b\c"] {
        assert!(
            plain_dir(Path::new(ok), "the install folder").is_ok(),
            "{ok}"
        );
    }
    for bad in [
        r"relative\path",
        r"C:/AI/x",
        r"C:\AI\..\x",
        r"C:\Users\x\AppData\Local\y",
        r"C:\Users\x\AppData",
        r"C:\AI\%TEMP%\x",
        r"C:\\AI\x",
        "C:\\AI\\x\u{7}",
        r"\\server\share\x",
    ] {
        assert!(
            plain_dir(Path::new(bad), "the install folder").is_err(),
            "{bad}"
        );
    }
}

#[test]
fn test_folders_work_only_in_test_mode() {
    use std::ffi::OsStr;
    // Default deny, as the script: missing or empty is off. (The variable itself is never changed
    // here: tests run side by side and `World::new` sets it for them all.)
    assert!(!root::test_mode(None));
    assert!(!root::test_mode(Some(OsStr::new(""))));
    for on in ["1", "true", " 1", "0"] {
        assert!(root::test_mode(Some(OsStr::new(on))), "{on}");
    }
    let w = World::new("test_mode");
    assert!(Roots::scratch(&w.pin).is_ok());
    // A folder that is not plain is refused even in test mode.
    let mut odd = w.pin.clone();
    odd.root = PathBuf::from(r"C:\Users\x\AppData\Local\y");
    assert!(Roots::scratch(&odd).is_err());
}

#[test]
fn the_real_inspection_reads_a_real_path_and_changes_nothing() {
    let dir = scratch::temp_dir().join("inspect").join("leaf");
    std::fs::create_dir_all(&dir).unwrap();
    let facts = root::RealChain.facts(&dir);
    #[cfg(windows)]
    {
        let facts = facts.expect("a folder this user made can be read");
        let last = facts.last().unwrap();
        assert!(last.exists && !last.reparse);
        assert_eq!(last.path, dir.display().to_string());
        // The user made it: the owner is trusted and a path under the build target is not a link.
        assert!(last.owner_trusted, "{last:?}");
        assert!(facts.iter().all(|f| f.exists));
        // The folder is a plain one under the target: inheritance is on, so it is not "locked".
        assert!(!last.locked);
    }
    #[cfg(not(windows))]
    assert!(facts.is_none());
    // A folder that does not exist is a fact with exists = false, not an error.
    #[cfg(windows)]
    {
        let gone = dir.join("not").join("there");
        let facts = root::RealChain.facts(&gone).unwrap();
        assert!(!facts.last().unwrap().exists);
    }
}

// ---------------------------------------------------------------------------------------------
// The unpack.

#[test]
fn entry_names_are_judged_by_one_pure_function() {
    use Entry::*;
    assert_eq!(unpack::entry("ComfyUI-abc/", true), Top);
    assert_eq!(unpack::entry("README", false), Top);
    assert_eq!(
        unpack::entry("top/main.py", false),
        File(vec!["main.py".into()])
    );
    assert_eq!(unpack::entry("top/comfy/", true), Dir(vec!["comfy".into()]));
    assert_eq!(
        unpack::entry("top\\comfy\\x.py", false),
        File(vec!["comfy".into(), "x.py".into()])
    );
    for bad in [
        "../x",
        "top/../../x",
        "top/a/../b",
        "/etc/x",
        "\\x",
        "C:/x",
        "c:\\x",
        "top/./x",
        "a\0b/c",
    ] {
        assert!(matches!(unpack::entry(bad, false), Reject(_)), "{bad:?}");
    }
    // What Windows can't hold is left out, and counted by the caller.
    for odd in [
        "top/a:b",
        "top/nul",
        "top/NUL.txt",
        "top/com1",
        "top/lpt9.py",
        "top/x.",
        "top/x ",
        "top/a*b",
        "top/a|b",
        "top/a?b",
        "top/a<b",
        "top/q\"r",
        "top/a\u{1}b",
    ] {
        assert_eq!(unpack::entry(odd, false), Skip, "{odd:?}");
    }
}

fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    use zip::write::SimpleFileOptions;
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (i, (name, data)) in entries.iter().enumerate() {
        // Both kinds: stored and deflated.
        let method = if i % 2 == 0 {
            zip::CompressionMethod::Stored
        } else {
            zip::CompressionMethod::Deflated
        };
        let o = SimpleFileOptions::default().compression_method(method);
        if name.ends_with('/') {
            z.add_directory(*name, o).unwrap();
        } else {
            z.start_file(*name, o).unwrap();
            z.write_all(data).unwrap();
        }
    }
    z.finish().unwrap().into_inner()
}

fn extract_to(
    name: &str,
    zip: Vec<u8>,
    limits: unpack::Limits,
) -> (Result<unpack::Report, unpack::Error>, PathBuf) {
    let dest = scratch::temp_dir().join(name).join("app.new");
    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
    (
        unpack::extract(Cursor::new(zip), &dest, &limits, &|| false),
        dest,
    )
}

#[test]
fn a_plain_archive_is_unpacked_without_its_top_folder() {
    let z = build_zip(&[
        ("ComfyUI-abc/", b""),
        ("ComfyUI-abc/main.py", b"print(1)"),
        ("ComfyUI-abc/comfy/", b""),
        ("ComfyUI-abc/comfy/deep/leaf.py", b"leaf = 1"),
        ("ComfyUI-abc/README", b"x"),
        ("ComfyUI-abc/nul", b"skipped"),
        ("pax_global_header", b"top-level file"),
    ]);
    let (r, dest) = extract_to("plain", z, unpack::Limits::default());
    let r = r.unwrap();
    assert_eq!((r.files, r.skipped), (3, 1));
    assert_eq!(std::fs::read(dest.join("main.py")).unwrap(), b"print(1)");
    assert_eq!(
        std::fs::read(dest.join("comfy").join("deep").join("leaf.py")).unwrap(),
        b"leaf = 1"
    );
    assert!(!dest.join("nul").exists());
    assert!(!dest.join("pax_global_header").exists());
}

#[test]
fn an_archive_that_climbs_out_is_rejected_and_nothing_stays() {
    for name in [
        "top/../../escape.txt",
        "../escape.txt",
        "top/a/../../../escape.txt",
        "/abs.txt",
        "C:/drive.txt",
        "top\\..\\..\\x.txt",
    ] {
        let z = build_zip(&[("top/ok.py", b"ok"), (name, b"evil")]);
        let (r, dest) = extract_to("climb", z, unpack::Limits::default());
        assert!(
            matches!(r, Err(unpack::Error::Rejected(_))),
            "{name}: {r:?}"
        );
        // The whole index is judged before the first byte: not even the good entry was written.
        assert!(!dest.exists(), "{name}: the destination was made");
        let outside = dest.parent().unwrap().join("escape.txt");
        assert!(
            !outside.exists()
                && !dest
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .join("escape.txt")
                    .exists()
        );
    }
}

#[test]
fn a_link_entry_is_rejected() {
    use zip::write::SimpleFileOptions;
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    z.start_file("top/ok.py", SimpleFileOptions::default())
        .unwrap();
    z.write_all(b"ok").unwrap();
    z.add_symlink("top/link", "..\\..\\target", SimpleFileOptions::default())
        .unwrap();
    let bytes = z.finish().unwrap().into_inner();
    let (r, dest) = extract_to("link", bytes, unpack::Limits::default());
    assert_eq!(r, Err(unpack::Error::Rejected("a link")));
    assert!(!dest.exists());
}

#[test]
fn the_limits_are_judged_before_a_byte_is_written() {
    let big = vec![7u8; 4096];
    let z = build_zip(&[("t/a", &big), ("t/b", &big), ("t/c", &big)]);
    let l = |entries, total, file| unpack::Limits {
        entries,
        total,
        file,
    };
    let (r, dest) = extract_to("lim_entries", z.clone(), l(2, 1 << 20, 1 << 20));
    assert_eq!(r, Err(unpack::Error::TooBig));
    assert!(!dest.exists());
    let (r, dest) = extract_to("lim_total", z.clone(), l(10, 8191, 1 << 20));
    assert_eq!(r, Err(unpack::Error::TooBig));
    assert!(!dest.exists());
    let (r, dest) = extract_to("lim_file", z.clone(), l(10, 1 << 20, 4095));
    assert_eq!(r, Err(unpack::Error::TooBig));
    assert!(!dest.exists());
    let (r, _) = extract_to("lim_ok", z, l(10, 3 * 4096, 4096));
    assert!(r.is_ok());
    // A body that is not a zip is corrupt, not a panic.
    let (r, _) = extract_to(
        "corrupt",
        b"not a zip at all".to_vec(),
        unpack::Limits::default(),
    );
    assert_eq!(r, Err(unpack::Error::Corrupt));
}

#[test]
fn a_name_taken_is_never_replaced() {
    // The same name twice (and a name that is a folder and a file) is a refusal, never a replace.
    // Windows folds case: `DUP.py` is the same name as `dup.py`.
    let z = build_zip(&[("t/dup.py", b"first"), ("t/DUP.py", b"second")]);
    let (r, dest) = extract_to("dup", z, unpack::Limits::default());
    assert_eq!(r, Err(unpack::Error::Exists));
    assert_eq!(std::fs::read(dest.join("dup.py")).unwrap(), b"first");
    let z = build_zip(&[("t/x", b"file"), ("t/x/y", b"under a file")]);
    let (r, _) = extract_to("filefolder", z, unpack::Limits::default());
    assert!(r.is_err());
    // A destination that exists is refused, so nothing is merged into it.
    let dest = scratch::temp_dir().join("taken").join("app.new");
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(dest.join("keep.txt"), b"mine").unwrap();
    let z = build_zip(&[("t/keep.txt", b"theirs")]);
    let r = unpack::extract(Cursor::new(z), &dest, &unpack::Limits::default(), &|| false);
    assert_eq!(r, Err(unpack::Error::Exists));
    assert_eq!(std::fs::read(dest.join("keep.txt")).unwrap(), b"mine");
}

#[test]
fn a_stop_between_entries_ends_the_unpack() {
    let z = build_zip(&[("t/a", b"1"), ("t/b", b"2"), ("t/c", b"3")]);
    let dest = scratch::temp_dir().join("stop").join("app.new");
    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
    let calls = AtomicUsize::new(0);
    let r = unpack::extract(Cursor::new(z), &dest, &unpack::Limits::default(), &|| {
        calls.fetch_add(1, Ordering::SeqCst) >= 1
    });
    assert_eq!(r, Err(unpack::Error::Stopped));
}

#[cfg(windows)]
#[test]
fn a_junction_in_the_way_is_never_entered() {
    // A folder an entry would go through that is a junction is refused: nothing is written through it.
    let base = scratch::temp_dir().join("junction");
    let outside = base.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let dest = base.join("app.new");
    std::fs::create_dir_all(&dest).unwrap();
    let link = dest.join("comfy");
    junction(&link, &outside);
    assert_eq!(
        hideout_workbench::route_comfy::setup::files::assert_no_links(&dest, &[]),
        Err(hideout_workbench::route_comfy::setup::files::Odd::Link)
    );
    assert!(hideout_workbench::route_comfy::setup::files::remove_tree(&dest).is_err());
    assert!(outside.exists(), "a delete never goes through a junction");
    let _ = std::fs::remove_dir(&link);
}

/// Makes `link` a junction to the folder `target`, with the system's own calls (a reparse point
/// set on a new folder): no process starts and no right beyond the user's own is needed.
#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    std::fs::create_dir(link).unwrap();
    let real = std::fs::canonicalize(target).unwrap();
    let shown = real.display().to_string();
    let target = PathBuf::from(shown.strip_prefix(r"\\?\").unwrap_or(&shown));
    let sub: Vec<u16> = format!(r"\??\{}", target.display())
        .encode_utf16()
        .collect();
    let print: Vec<u16> = target.as_os_str().encode_wide().collect();
    let mut names = sub.clone();
    names.push(0);
    names.extend(&print);
    names.push(0);
    let mut buf = Vec::new();
    buf.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    buf.extend(((8 + names.len() * 2) as u16).to_le_bytes());
    buf.extend(0u16.to_le_bytes());
    buf.extend(0u16.to_le_bytes());
    buf.extend(((sub.len() * 2) as u16).to_le_bytes());
    buf.extend((((sub.len() + 1) * 2) as u16).to_le_bytes());
    buf.extend(((print.len() * 2) as u16).to_le_bytes());
    for u in names {
        buf.extend(u.to_le_bytes());
    }
    let wide: Vec<u16> = link.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a handle opened here and closed below; the buffers outlive the calls.
    unsafe {
        let h = CreateFileW(
            wide.as_ptr(),
            GENERIC_WRITE,
            0,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        );
        assert!(h != INVALID_HANDLE_VALUE, "{}", io::Error::last_os_error());
        let mut got = 0u32;
        let ok = DeviceIoControl(
            h,
            FSCTL_SET_REPARSE_POINT,
            buf.as_ptr().cast(),
            buf.len() as u32,
            std::ptr::null_mut(),
            0,
            &mut got,
            std::ptr::null_mut(),
        );
        let err = io::Error::last_os_error();
        CloseHandle(h);
        assert!(ok != 0, "junction: {err}");
    }
}

#[cfg(windows)]
#[test]
fn a_junction_that_appears_during_the_unpack_is_never_written_through() {
    // A folder the unpack made is swapped for a junction between two entries (the stop check runs
    // before each entry): the next entry must be refused and nothing may land outside.
    let base = scratch::temp_dir().join("junction_mid");
    let _ = std::fs::remove_dir_all(&base);
    let outside = base.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let dest = base.join("app.new");
    let z = build_zip(&[
        ("T/", b""),
        ("T/d/", b""),
        ("T/d/f1.py", b"one"),
        ("T/d/f2.py", b"two"),
    ]);
    let swapped = AtomicBool::new(false);
    let d = dest.join("d");
    let stop = || {
        if !swapped.load(Ordering::SeqCst) && d.is_dir() {
            std::fs::remove_dir(&d).unwrap();
            junction(&d, &outside);
            swapped.store(true, Ordering::SeqCst);
        }
        false
    };
    let r = unpack::extract(Cursor::new(z), &dest, &unpack::Limits::default(), &stop);
    assert!(swapped.load(Ordering::SeqCst), "the swap ran");
    assert!(r.is_err(), "{r:?}");
    assert_eq!(
        std::fs::read_dir(&outside).unwrap().count(),
        0,
        "nothing was written through the junction"
    );
    let _ = std::fs::remove_dir(&d);
}

// ---------------------------------------------------------------------------------------------
// uv's words.

#[test]
fn uv_output_is_read_by_small_pure_functions() {
    assert_eq!(
        uv::parse_version("uv 0.12.15 (abc123 2026-12-01)\n"),
        Some((0, 12, 15))
    );
    assert_eq!(uv::parse_version("uv 0.13.0-beta1"), Some((0, 13, 0)));
    assert_eq!(uv::parse_version("garbage"), None);
    assert_eq!(uv::parse_version(""), None);
    assert!(uv::at_least((0, 12, 15), "0.12"));
    assert!(uv::at_least((1, 0, 0), "0.12"));
    assert!(!uv::at_least((0, 11, 99), "0.12"));
    assert!(!uv::at_least((0, 12, 0), "x"));
    assert_eq!(uv::last_lines("a\n\n b \nc\nd", 2), "c | d");
    assert!(uv::last_lines(&"x".repeat(5000), 3).len() <= 600);
    assert_eq!(
        uv::tail_of(Cursor::new(vec![b'a'; uv::OUT_CAP * 3])).len(),
        uv::OUT_CAP
    );
    let mut tail = vec![b'x'; uv::OUT_CAP * 2];
    tail.extend_from_slice(b"THE END");
    assert!(uv::tail_of(Cursor::new(tail)).ends_with("THE END"));
}

#[test]
fn the_interpreter_uv_names_is_checked_before_it_is_used() {
    let dir = scratch::temp_dir().join("pyfind");
    std::fs::create_dir_all(&dir).unwrap();
    let py = dir.join("python.exe");
    std::fs::write(&py, b"x").unwrap();
    let ok = format!("{}\nsecond line", py.display());
    assert_eq!(uv::python_path(&ok), Some(py.clone()));
    for bad in [
        String::new(),
        "python.exe".to_string(),
        format!("{}\\..\\python.exe", dir.display()),
        dir.join("notpython.exe").display().to_string(),
        dir.join("missing").join("python.exe").display().to_string(),
        format!("{}\u{7}", py.display()),
        format!("{}", dir.display()),
    ] {
        assert_eq!(uv::python_path(&bad), None, "{bad:?}");
    }
}

#[test]
fn uv_is_found_where_the_script_looks() {
    let dir = scratch::temp_dir().join("findpath");
    let bin = dir.join(".local").join("bin");
    let other = dir.join("other");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let is_file = |p: &Path| p.is_file();
    let var_for = |profile: Option<&Path>, path: Option<OsString>| {
        let profile = profile.map(|p| p.as_os_str().to_owned());
        move |n: &str| match n {
            "USERPROFILE" => profile.clone(),
            "PATH" => path.clone(),
            _ => None,
        }
    };
    // Nothing anywhere.
    assert_eq!(
        uv::find(
            &var_for(Some(&dir), Some(other.as_os_str().to_owned())),
            &is_file
        ),
        None
    );
    // On PATH.
    std::fs::write(other.join("uv.exe"), b"x").unwrap();
    assert_eq!(
        uv::find(
            &var_for(Some(&dir), Some(other.as_os_str().to_owned())),
            &is_file
        ),
        Some(other.join("uv.exe"))
    );
    // In the profile's own folder first.
    std::fs::write(bin.join("uv.exe"), b"x").unwrap();
    assert_eq!(
        uv::find(
            &var_for(Some(&dir), Some(other.as_os_str().to_owned())),
            &is_file
        ),
        Some(bin.join("uv.exe"))
    );
    // A relative entry on PATH is never run.
    assert_eq!(
        uv::find(&var_for(None, Some(OsString::from("."))), &|_| true),
        None
    );
}

// ---------------------------------------------------------------------------------------------
// The world of a whole install: fakes for the network, uv, the folder's path and the disk.

type Handler = Box<dyn Fn(&str, &Ask) -> Result<(Head, Vec<u8>), NetError> + Send + Sync>;

struct Net {
    handler: Handler,
    calls: Mutex<Vec<String>>,
}

impl Transport for Net {
    fn open(&self, url: &str, ask: &Ask) -> Result<(Head, Box<dyn Read + Send>), NetError> {
        self.calls.lock().unwrap().push(url.to_string());
        let (h, body) = (self.handler)(url, ask)?;
        Ok((h, Box::new(Cursor::new(body))))
    }
}

/// A disk with a settable free space; the partial files are the real ones.
struct Roomy {
    free: Mutex<Option<u64>>,
}

impl Disk for Roomy {
    fn free(&self, _dir: &Path) -> Option<u64> {
        *self.free.lock().unwrap()
    }
    fn open_part(&self, path: &Path) -> io::Result<Box<dyn Part>> {
        RealDisk.open_part(path)
    }
}

/// What the fake uv does when it is asked.
#[derive(Default)]
struct UvScript {
    version: Option<String>,
    venv_fails: bool,
    /// The offline `pip install` lacks parts.
    offline_fails: bool,
    /// The online `pip install` fails.
    online_fails: bool,
    timeout_on: Option<&'static str>,
}

struct FakeUv {
    base_python: PathBuf,
    script: Mutex<UvScript>,
    calls: Mutex<Vec<Vec<String>>>,
    caches: Mutex<Vec<PathBuf>>,
}

impl Runner for FakeUv {
    fn run(&self, _uv: &Path, call: &Call, _limit: Duration) -> Result<Ran, RunError> {
        self.calls.lock().unwrap().push(call.args.clone());
        self.caches.lock().unwrap().push(call.cache.clone());
        let s = self.script.lock().unwrap();
        let a = &call.args;
        let ran = |code: i32, out: &str, err: &str| {
            Ok(Ran {
                code: Some(code),
                out: out.into(),
                err: err.into(),
            })
        };
        let kind = match a.first().map(String::as_str) {
            Some("--version") => "version",
            Some("python") => "find",
            Some("venv") => "venv",
            Some("pip") => "pip",
            _ => "other",
        };
        if s.timeout_on == Some(kind) {
            return Ok(Ran {
                code: None,
                ..Ran::default()
            });
        }
        match kind {
            "version" => ran(
                0,
                s.version
                    .as_deref()
                    .unwrap_or("uv 0.12.15 (abc 2026-12-01)"),
                "",
            ),
            "find" => ran(0, &format!("{}\n", self.base_python.display()), ""),
            "venv" if s.venv_fails => ran(1, "", "venv exploded at C:\\secret\\path"),
            "venv" => {
                let venv = PathBuf::from(a.last().unwrap());
                std::fs::create_dir_all(venv.join("Scripts")).unwrap();
                std::fs::write(venv.join("Scripts").join("python.exe"), b"launcher-bytes").unwrap();
                let home = self.base_python.parent().unwrap().display();
                std::fs::write(
                    venv.join("pyvenv.cfg"),
                    format!("home = {home}\nversion = 3.12.10\n"),
                )
                .unwrap();
                ran(0, "", "")
            }
            "pip" if a.contains(&"--offline".to_string()) && s.offline_fails => ran(
                1,
                "",
                "error: Because torch was not found in the cache and network is disabled",
            ),
            "pip" if !a.contains(&"--offline".to_string()) && s.online_fails => {
                ran(1, "", "error: a part failed its check")
            }
            "pip" => ran(0, "", ""),
            _ => ran(2, "", "unexpected"),
        }
    }
}

/// The root's facts, the facts of a program's path (a path ending `.exe` or `.dll`: safe unless its
/// text holds one of the `bad` words, then another account can write the file and its folder), and
/// what is inside the root (nothing unless `inside` is set).
struct FakeChain(
    Mutex<Option<Vec<Fact>>>,
    Mutex<Vec<String>>,
    Mutex<Option<Vec<Fact>>>,
    /// What is inside the interpreter's folder (a path with `python312` in it).
    Mutex<Option<Vec<Fact>>>,
);

impl Chain for FakeChain {
    fn facts(&self, path: &Path) -> Option<Vec<Fact>> {
        let text = path.display().to_string();
        if text.ends_with(".exe") || text.ends_with(".dll") {
            let mut f = safe_chain(path);
            if self
                .1
                .lock()
                .unwrap()
                .iter()
                .any(|w| text.contains(w.as_str()))
            {
                let n = f.len();
                for fact in &mut f[n - 2..] {
                    fact.others.push(Other {
                        name: r"BUILTIN\Users".into(),
                        mask: 0x2,
                    });
                }
            }
            return Some(f);
        }
        self.0.lock().unwrap().clone()
    }

    fn subtree(&self, path: &Path) -> Option<Vec<Fact>> {
        // Unset: nothing is inside.
        let which = if path.display().to_string().contains("python312") {
            &self.3
        } else {
            &self.2
        };
        Some(which.lock().unwrap().clone().unwrap_or_default())
    }
}

/// Presses what the card asks for: Download, Carry on, Check again; or nothing.
struct Presser {
    decline: bool,
    presses: usize,
    seen: Vec<String>,
    /// The keys of the cards whose Download was pressed.
    downloaded: Vec<String>,
}

impl Press for Presser {
    fn press(&mut self, card: &Card) -> Option<String> {
        self.presses += 1;
        self.seen.push(format!("{:?}", card.state()));
        if self.decline || self.presses > 6 {
            return None;
        }
        match card.state() {
            State::Asking => {
                self.downloaded.push(card.key().to_string());
                Some(card.control_id(Button::Download))
            }
            State::Paused { .. } => Some(card.control_id(Button::CarryOn)),
            _ => None,
        }
    }
}

/// The registry: PEP 514 entries for `3.12`, machine-wide and for this user.
struct FakeRegistry {
    machine: Mutex<Option<String>>,
    user: Mutex<Option<String>>,
}

impl Registry for FakeRegistry {
    fn string(&self, hive: Hive, subkey: &str, value: Option<&str>) -> Option<String> {
        assert_eq!(subkey, r"Software\Python\PythonCore\3.12\InstallPath");
        if value != Some("ExecutablePath") {
            return None;
        }
        match hive {
            Hive::Machine => self.machine.lock().unwrap().clone(),
            Hive::User => self.user.lock().unwrap().clone(),
            Hive::MachineWow => None,
        }
    }
}

struct World {
    pin: Pin,
    data: PathBuf,
    root_dir: PathBuf,
    uv_home: PathBuf,
    net: Net,
    disk: Roomy,
    uv: FakeUv,
    chain: FakeChain,
    registry: FakeRegistry,
    gaming: AtomicBool,
    /// The keys of the cards whose Download was pressed, over every run.
    pressed: Mutex<Vec<String>>,
    /// Gaming turns on after this many reads (None: never by count).
    gaming_after: Mutex<Option<usize>>,
    reads: AtomicUsize,
    decline: AtomicBool,
    serve_bad_archive: Arc<AtomicBool>,
    /// The lock file on disk is changed at the first look after it is written (once).
    tamper_lock: AtomicBool,
    /// uv.exe turns writable by others at the first look after the lock is written (once).
    uv_turns_bad: AtomicBool,
}

const COMMIT_TOP: &str = "ComfyUI-ca3c529cfa8ae81da014258fe34287a02d5279c1";

fn fixture_zip(extra: &[(&str, &[u8])]) -> Vec<u8> {
    let mut entries: Vec<(String, Vec<u8>)> = vec![(format!("{COMMIT_TOP}/"), vec![])];
    for (rel, body) in [
        ("main.py", "print('main')"),
        ("server.py", "server = 1"),
        ("execution.py", "execution = 1"),
        ("nodes.py", "nodes = 1"),
        ("folder_paths.py", "paths = 1"),
        ("comfy/model_base.py", "class Model: pass"),
        ("comfy/deep/leaf.py", "leaf = 'abcdefgh'"),
    ] {
        entries.push((format!("{COMMIT_TOP}/{rel}"), body.as_bytes().to_vec()));
    }
    for (n, b) in extra {
        entries.push(((*n).to_string(), b.to_vec()));
    }
    let refs: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    build_zip(&refs)
}

impl World {
    fn new(name: &str) -> World {
        World::with_zip(name, fixture_zip(&[]))
    }

    fn with_zip(name: &str, zip: Vec<u8>) -> World {
        std::env::set_var("FOXGLOVE_TEST_MODE", "1");
        let base = scratch::temp_dir().join(name);
        std::fs::create_dir_all(&base).unwrap();
        let data = base.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let uv_home = base.join("home");
        std::fs::create_dir_all(uv_home.join(".local").join("bin")).unwrap();
        std::fs::write(
            uv_home.join(".local").join("bin").join("uv.exe"),
            b"fake uv",
        )
        .unwrap();
        let py = base.join("python312");
        std::fs::create_dir_all(&py).unwrap();
        std::fs::write(py.join("python.exe"), b"base interpreter").unwrap();
        std::fs::write(py.join("python312.dll"), b"interpreter library").unwrap();

        let mut pin = Pin::shipped().unwrap();
        pin.root = base.join("runtimes");
        pin.image_models = base.join("models");
        pin.archive_sha256 = sha(&zip);
        pin.archive_bytes = 0;
        let model_a = payload(3000, 1);
        let model_b = payload(1500, 2);
        let mut dl_a: Download = pin.downloads[0].clone();
        dl_a.id = "model-a".into();
        dl_a.file = "model_a.safetensors".into();
        dl_a.path = "split/model_a.safetensors".into();
        dl_a.folder = "diffusion_models".into();
        dl_a.bytes = model_a.len() as u64;
        dl_a.sha256 = sha(&model_a);
        let mut dl_b = dl_a.clone();
        dl_b.id = "model-b".into();
        dl_b.file = "model_b.safetensors".into();
        dl_b.path = "split/model_b.safetensors".into();
        dl_b.folder = "vae".into();
        dl_b.bytes = model_b.len() as u64;
        dl_b.sha256 = sha(&model_b);
        let mut models = BTreeMap::new();
        models.insert(dl_a.url(), model_a);
        models.insert(dl_b.url(), model_b);
        pin.downloads = vec![dl_a, dl_b];
        pin.video_models.truncate(1);
        pin.video_models[0].files = vec!["model-a".into(), "model-b".into()];

        let archive_url = pin.archive.clone();
        let bad = Arc::new(AtomicBool::new(false));
        let served = zip.clone();
        let m = models.clone();
        let bad2 = bad.clone();
        let handler: Handler = Box::new(move |url, ask| {
            let body = if url == archive_url {
                let mut z = served.clone();
                if bad2.load(Ordering::SeqCst) {
                    z[10] ^= 0xff;
                }
                z
            } else {
                m.get(url).cloned().ok_or(NetError::Failed)?
            };
            let from = ask.range_from.unwrap_or(0) as usize;
            let n = body.len();
            let mut h = Head {
                status: if from > 0 { 206 } else { 200 },
                content_length: Some((n - from) as u64),
                etag: Some("\"v1\"".into()),
                ..Head::default()
            };
            if from > 0 {
                h.content_range = Some(format!("bytes {from}-{}/{n}", n - 1));
            }
            Ok((h, body[from..].to_vec()))
        });
        let roots_root = pin.root.clone();
        World {
            data,
            root_dir: roots_root.clone(),
            uv_home,
            net: Net {
                handler,
                calls: Mutex::new(Vec::new()),
            },
            disk: Roomy {
                free: Mutex::new(Some(1000 * GIB)),
            },
            uv: FakeUv {
                base_python: py.join("python.exe"),
                script: Mutex::new(UvScript::default()),
                calls: Mutex::new(Vec::new()),
                caches: Mutex::new(Vec::new()),
            },
            chain: FakeChain(
                Mutex::new(Some(safe_chain(&roots_root))),
                Mutex::new(Vec::new()),
                Mutex::new(None),
                Mutex::new(None),
            ),
            registry: FakeRegistry {
                machine: Mutex::new(None),
                user: Mutex::new(Some(py.join("python.exe").display().to_string())),
            },
            gaming: AtomicBool::new(false),
            pressed: Mutex::new(Vec::new()),
            gaming_after: Mutex::new(None),
            reads: AtomicUsize::new(0),
            decline: AtomicBool::new(false),
            serve_bad_archive: bad,
            tamper_lock: AtomicBool::new(false),
            uv_turns_bad: AtomicBool::new(false),
            pin,
        }
    }

    fn net_calls(&self) -> Vec<String> {
        self.net.calls.lock().unwrap().clone()
    }

    fn uv_calls(&self) -> Vec<Vec<String>> {
        self.uv.calls.lock().unwrap().clone()
    }

    fn uv_script(&self) -> std::sync::MutexGuard<'_, UvScript> {
        self.uv.script.lock().unwrap()
    }

    fn run(
        &self,
        asked: Asked,
    ) -> (
        Result<hideout_workbench::route_comfy::setup::Done, Failure>,
        Vec<Event>,
    ) {
        let roots = Roots::scratch(&self.pin).expect("a scratch folder in test mode");
        let control = Control::new();
        let mut press = Presser {
            decline: self.decline.load(Ordering::SeqCst),
            presses: 0,
            seen: Vec::new(),
            downloaded: Vec::new(),
        };
        let log = |_: &str| {};
        let now = || 1_800_000_000_000u64;
        let mut fetch = CardFetch {
            net: &self.net,
            disk: &self.disk,
            control: &control,
            press: &mut press,
            log: &log,
            now_ms: &now,
            limits: Default::default(),
        };
        let home = self.uv_home.as_os_str().to_owned();
        let env = move |n: &str| (n == "USERPROFILE").then(|| home.clone());
        let lock_file = roots.root().join("_lock").join(&self.pin.lock);
        let gaming = || {
            if self.tamper_lock.load(Ordering::SeqCst) && lock_file.is_file() {
                // Between the step that wrote the lock and the one that hands it to uv.
                self.tamper_lock.store(false, Ordering::SeqCst);
                let mut t = std::fs::read(&lock_file).unwrap();
                t.extend_from_slice(
                    b"
evil==9.9.9 --hash=sha256:00
",
                );
                std::fs::write(&lock_file, t).unwrap();
            }
            if self.uv_turns_bad.load(Ordering::SeqCst) && lock_file.is_file() {
                self.uv_turns_bad.store(false, Ordering::SeqCst);
                self.chain.1.lock().unwrap().push("uv.exe".into());
            }
            if self.gaming.load(Ordering::SeqCst) {
                return Some(Cause::Toggle);
            }
            let n = self.reads.fetch_add(1, Ordering::SeqCst);
            match *self.gaming_after.lock().unwrap() {
                Some(after) if n >= after => Some(Cause::Games(vec!["Fake Game".into()])),
                _ => None,
            }
        };
        let mut setup = Setup {
            pin: &self.pin,
            roots: &roots,
            lock_text: LOCK_TXT,
            data_dir: &self.data,
            chain: &self.chain,
            fetch: &mut fetch,
            uv: &self.uv,
            fs: &RealFs,
            disk: &self.disk,
            env: &env,
            registry: &self.registry,
            gaming: &gaming,
            limits: Default::default(),
            now: &|| "2026-12-17T10:00:00".to_string(),
            log: &log,
        };
        let mut events = Vec::new();
        let r = setup.run(asked, &mut |e| events.push(e));
        self.pressed.lock().unwrap().extend(press.downloaded);
        (r, events)
    }

    fn app(&self) -> PathBuf {
        self.pin.dir().join("app")
    }
}

fn payload(n: usize, seed: u8) -> Vec<u8> {
    (0..n)
        .map(|i| {
            (i as u8)
                .wrapping_mul(31)
                .wrapping_add(seed)
                .wrapping_add((i >> 8) as u8)
        })
        .collect()
}

fn steps_run(events: &[Event]) -> Vec<Step> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Step { step, .. } => Some(*step),
            _ => None,
        })
        .collect()
}

#[test]
fn a_fresh_install_runs_every_step_and_the_check_passes() {
    let w = World::new("fresh");
    let (r, events) = w.run(Asked::default());
    let done = r.expect("the install finished");
    assert!(done.set_up && done.models.is_empty());
    // Every step, in order, counted of the steps it needed.
    assert_eq!(steps_run(&events), Step::ALL.to_vec());
    assert!(matches!(
        events[0],
        Event::Step {
            n: 1,
            of: 12,
            step: Step::Root
        }
    ));
    assert!(matches!(
        events.last(),
        Some(Event::Step {
            n: 12,
            of: 12,
            step: Step::Check
        })
    ));
    // The pinned copy checks out, fast and in full, through the start check the app uses.
    assert_eq!(install::check(&RealFs, &w.pin, false), Verdict::Ok);
    assert_eq!(install::check(&RealFs, &w.pin, true), Verdict::Ok);
    assert!(w.app().join("main.py").is_file());
    assert!(w.app().join("comfy").join("deep").join("leaf.py").is_file());
    assert!(w
        .app()
        .join(".venv")
        .join("Scripts")
        .join("python.exe")
        .is_file());
    // The files beside the app and the work folders.
    let yaml = std::fs::read_to_string(w.pin.dir().join("extra_model_paths.yaml")).unwrap();
    assert!(yaml.contains("base_path:") && yaml.contains("    diffusion_models: diffusion_models"));
    assert!(yaml.contains(&w.pin.image_models.to_string_lossy().replace('\\', "/")));
    for n in ["input", "output", "temp", "user", "custom_nodes"] {
        assert!(w.root_dir.join("work").join(n).is_dir(), "{n}");
    }
    // Nothing is left over: no new app folder, no lock copy, no archive.
    assert!(!w.pin.dir().join("app.new").exists());
    assert!(!w.root_dir.join("_lock").exists());
    let zip = w
        .data
        .join("downloads")
        .join("comfyui")
        .join(&w.pin.archive_file);
    assert!(!zip.exists() && !PathBuf::from(format!("{}.part", zip.display())).exists());
    // One download, the archive, from the pin's own address; nothing else was asked of the network.
    assert_eq!(w.net_calls(), vec![w.pin.archive.clone()]);
    // uv was asked: version, venv, pip (offline); never to find a Python. In argv form, with the pinned words.
    let calls = w.uv_calls();
    assert_eq!(
        calls.iter().map(|c| c[0].as_str()).collect::<Vec<_>>(),
        ["--version", "venv", "pip"]
    );
    let pip = &calls[2];
    assert!(
        pip.contains(&"--offline".to_string()) && pip.contains(&"--require-hashes".to_string())
    );
    assert_eq!(
        pip[pip.iter().position(|a| a == "-r").unwrap() + 1],
        w.root_dir
            .join("_lock")
            .join("comfyui-lock.txt")
            .display()
            .to_string()
    );
    // The record names the tool's version and the interpreter.
    let rec: serde_json::Value =
        serde_json::from_slice(&std::fs::read(w.pin.dir().join("install.json")).unwrap()).unwrap();
    assert_eq!(rec["uv"], "0.12.15");
    assert_eq!(rec["python"]["version"], "3.12.10");
    assert_eq!(rec["commit"], w.pin.commit.as_str());
    assert!(rec["files"]["app/main.py"]["sha256"].is_string());
    assert!(rec["files"].get("app/.venv/Scripts/python.exe").is_some());
}

#[test]
fn the_models_come_after_the_maker_through_the_core_in_the_pins_order() {
    let w = World::new("models");
    // Asked in the other order: the pin's order is used.
    let (r, events) = w.run(Asked {
        models: vec!["model-b".into(), "model-a".into()],
        wheels: None,
    });
    let done = r.unwrap();
    let ids: Vec<&str> = done.models.iter().map(|(i, _)| i.as_str()).collect();
    assert_eq!(ids, ["model-a", "model-b"]);
    let models = &w.pin.image_models;
    assert_eq!(
        std::fs::read(models.join("diffusion_models").join("model_a.safetensors"))
            .unwrap()
            .len(),
        3000
    );
    assert_eq!(
        std::fs::read(models.join("vae").join("model_b.safetensors"))
            .unwrap()
            .len(),
        1500
    );
    assert_eq!(
        done.models[0].1,
        models.join("diffusion_models").join("model_a.safetensors")
    );
    assert!(events.contains(&Event::Model {
        n: 1,
        of: 2,
        id: "model-a".into()
    }));
    assert!(events.contains(&Event::Model {
        n: 2,
        of: 2,
        id: "model-b".into()
    }));
    // One card and one yes for the model, not one for each of its files (M1).
    assert_eq!(
        w.pressed.lock().unwrap().as_slice(),
        [
            "comfyui-archive".to_string(),
            format!("model-{}", w.pin.video_models[0].id)
        ]
    );
    // Never a partial file left under its name, and the downloads folder holds no model.
    assert!(!models
        .join("diffusion_models")
        .join("model_a.safetensors.part")
        .exists());
    assert!(!w.data.join("downloads").join("diffusion_models").exists());
    // A second run finds them on the PC and asks the network for nothing.
    let before = w.net_calls().len();
    let (r, _) = w.run(Asked {
        models: vec!["model-a".into(), "model-b".into()],
        wheels: None,
    });
    assert!(!r.unwrap().set_up);
    assert_eq!(w.net_calls().len(), before);
}

#[test]
fn an_unknown_or_foreign_model_id_is_refused_before_anything_is_fetched() {
    let w = World::new("model_odd");
    let (r, _) = w.run(Asked {
        models: vec!["not-in-the-pin".into()],
        wheels: None,
    });
    assert!(matches!(r, Err(Failure::Pin(_))), "{r:?}");
    // The maker was set up first (the ids are judged after), but no model file was asked for.
    assert_eq!(w.net_calls(), vec![w.pin.archive.clone()]);
    let mut w2 = World::new("model_gated");
    w2.pin.downloads[0].gated = true;
    let (r, _) = w2.run(Asked {
        models: vec!["model-a".into()],
        wheels: None,
    });
    assert!(matches!(r, Err(Failure::Pin(_))), "{r:?}");
    assert!(!w2
        .pin
        .image_models
        .join("diffusion_models")
        .join("model_a.safetensors")
        .exists());
}

#[test]
fn no_press_no_download() {
    let w = World::new("nopress");
    w.decline.store(true, Ordering::SeqCst);
    let (r, events) = w.run(Asked::default());
    assert_eq!(
        r,
        Err(Failure::Fetch {
            what: What::Archive,
            why: Fetched::Declined
        })
    );
    assert!(w.net_calls().is_empty(), "no yes, no request");
    assert!(w.uv_calls().is_empty());
    assert_eq!(steps_run(&events), [Step::Root, Step::Archive]);
    assert!(!w.pin.dir().exists());
}

#[test]
fn a_file_that_is_not_the_pinned_one_is_deleted_and_never_unpacked() {
    let w = World::new("mismatch");
    w.serve_bad_archive.store(true, Ordering::SeqCst);
    let (r, _) = w.run(Asked::default());
    assert!(
        matches!(
            &r,
            Err(Failure::Fetch {
                what: What::Archive,
                why: Fetched::Failed(_)
            })
        ),
        "{r:?}"
    );
    assert!(!w.pin.dir().join("app.new").exists() && !w.app().exists());
    assert!(w.uv_calls().is_empty());
    let zip = w
        .data
        .join("downloads")
        .join("comfyui")
        .join(&w.pin.archive_file);
    assert!(!zip.exists(), "a mismatch is deleted");
}

#[test]
fn an_archive_that_changed_after_the_core_checked_it_is_not_unpacked() {
    // The core's check passes; then (before the unpack opens it) the file is replaced by another of
    // the same name. The step reads it again through the pin's hash: a mismatch deletes it.
    let w = World::new("swapped");
    let dest = w.data.join("downloads").join("comfyui");
    let zip = dest.join(&w.pin.archive_file);
    // Put a different file at the final name in advance: the core calls it a different file, never
    // replaces it, and the install stops there.
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(&zip, b"someone else's file").unwrap();
    let (r, _) = w.run(Asked::default());
    assert!(
        matches!(
            &r,
            Err(Failure::Fetch {
                why: Fetched::Failed(_),
                ..
            })
        ),
        "{r:?}"
    );
    assert_eq!(std::fs::read(&zip).unwrap(), b"someone else's file");
    assert!(!w.app().exists());
}

#[test]
fn an_archive_that_climbs_out_is_refused_by_the_install_and_leaves_nothing() {
    let w = World::with_zip("slip", fixture_zip(&[("x/../../evil.txt", b"evil")]));
    let (r, _) = w.run(Asked::default());
    assert!(
        matches!(r, Err(Failure::Unpack(unpack::Error::Rejected(_)))),
        "{r:?}"
    );
    assert!(!w.pin.dir().join("app.new").exists() && !w.app().exists());
    assert!(
        !w.root_dir.join("evil.txt").exists()
            && !w.root_dir.parent().unwrap().join("evil.txt").exists()
    );
    assert!(w.uv_calls().is_empty());
}

#[test]
fn the_path_is_judged_before_anything_is_made_or_asked() {
    let w = World::new("badchain");
    let mut facts = safe_chain(&w.root_dir);
    facts[1].reparse = true;
    *w.chain.0.lock().unwrap() = Some(facts);
    let (r, events) = w.run(Asked::default());
    assert!(
        matches!(&r, Err(Failure::Folder(Refusal::Hard(_)))),
        "{r:?}"
    );
    assert!(
        events.is_empty(),
        "judged before the first step: {events:?}"
    );
    assert!(w.net_calls().is_empty() && w.uv_calls().is_empty());
    assert!(!w.root_dir.exists(), "nothing was made");
    // An unreadable path and an open install folder are refusals too.
    *w.chain.0.lock().unwrap() = None;
    assert!(matches!(
        w.run(Asked::default()).0,
        Err(Failure::Folder(Refusal::Unreadable))
    ));
    let mut facts = safe_chain(&w.root_dir);
    facts.last_mut().unwrap().locked = false;
    *w.chain.0.lock().unwrap() = Some(facts);
    assert!(matches!(
        w.run(Asked::default()).0,
        Err(Failure::Folder(Refusal::NotLocked))
    ));
    assert!(w.net_calls().is_empty() && !w.root_dir.exists());
}

#[test]
fn gaming_holds_the_whole_install() {
    let w = World::new("gaming_start");
    w.gaming.store(true, Ordering::SeqCst);
    let (r, events) = w.run(Asked::default());
    assert_eq!(r, Err(Failure::Gaming(Cause::Toggle)));
    assert!(
        events.is_empty()
            && w.net_calls().is_empty()
            && w.uv_calls().is_empty()
            && !w.root_dir.exists()
    );
    // A game that starts between steps stops it before the next one.
    let w = World::new("gaming_between");
    *w.gaming_after.lock().unwrap() = Some(3);
    let (r, events) = w.run(Asked::default());
    assert!(matches!(r, Err(Failure::Gaming(Cause::Games(_)))), "{r:?}");
    assert!(steps_run(&events).len() < Step::ALL.len());
    assert!(w.uv_calls().is_empty());
}

#[test]
fn a_game_that_starts_during_the_unpack_stops_it_and_removes_what_it_wrote() {
    // Reads: start, then before each step (root, archive, verify, unpack = 5 reads incl. the first),
    // then once per entry. The 7th read (inside the unpack) is the game.
    let w = World::new("gaming_unpack");
    *w.gaming_after.lock().unwrap() = Some(6);
    let (r, _) = w.run(Asked::default());
    assert!(matches!(r, Err(Failure::Gaming(_))), "{r:?}");
    assert!(!w.pin.dir().join("app.new").exists() && !w.app().exists());
}

#[test]
fn the_online_step_needs_its_own_yes() {
    let w = World::new("wheels");
    w.uv_script().offline_fails = true;
    let (r, events) = w.run(Asked::default());
    let Err(Failure::NeedsWheels(ask)) = r else {
        panic!("{r:?}")
    };
    assert!(ask.parts > 50);
    assert_eq!(ask.hosts, w.pin.wheel_hosts);
    // It stopped at the environment: the app is unpacked, nothing online was run.
    assert_eq!(*steps_run(&events).last().unwrap(), Step::Requirements);
    assert!(w.app().join("main.py").is_file() && !w.pin.dir().join("install.json").exists());
    assert!(w
        .uv_calls()
        .iter()
        .all(|c| c[0] != "pip" || c.contains(&"--offline".to_string())));
    // Only the question's own control is a yes.
    assert!(ask.on_control("wb-setup-wheels-no").is_none());
    assert!(ask.on_control("wb-dl-x-download").is_none());
    let yes = ask.on_control(WHEELS_YES_ID).unwrap();
    // The next run resumes from the environment (no archive, no network for the archive) and goes online.
    let before = w.net_calls().len();
    let (r, events) = w.run(Asked {
        models: vec![],
        wheels: Some(yes),
    });
    assert!(r.is_ok(), "{r:?}");
    // An app with no record is not adopted and is unpacked again, but the archive the first run
    // kept is already on this PC: nothing is fetched, and its card is never asked twice (M2).
    assert_eq!(
        w.net_calls().len(),
        before,
        "the archive is not fetched again"
    );
    assert_eq!(
        w.pressed.lock().unwrap().as_slice(),
        ["comfyui-archive"],
        "the archive's yes is given once through the whole setup"
    );
    assert_eq!(steps_run(&events)[0], Step::Root);
    let calls = w.uv_calls();
    let online = calls
        .iter()
        .filter(|c| c[0] == "pip" && !c.contains(&"--offline".to_string()))
        .count();
    assert_eq!(online, 1);
    // Both pip lines carry the hash requirement.
    assert!(calls
        .iter()
        .filter(|c| c[0] == "pip")
        .all(|c| c.contains(&"--require-hashes".to_string())));
    assert_eq!(install::check(&RealFs, &w.pin, true), Verdict::Ok);
}

#[test]
fn a_yes_for_another_lock_is_not_a_yes() {
    let w = World::new("wheels_other");
    w.uv_script().offline_fails = true;
    let Err(Failure::NeedsWheels(ask)) = w.run(Asked::default()).0 else {
        panic!()
    };
    let yes = ask.on_control(WHEELS_YES_ID).unwrap();
    // The same yes against a pin whose extra index moved is refused and nothing runs online.
    let mut moved = World::new("wheels_other2");
    moved.uv_script().offline_fails = true;
    moved.pin.torch_index = format!("{}x", moved.pin.torch_index);
    let (r, _) = moved.run(Asked {
        models: vec![],
        wheels: Some(yes),
    });
    assert!(matches!(r, Err(Failure::Pin(_))), "{r:?}");
    assert!(moved
        .uv_calls()
        .iter()
        .all(|c| c[0] != "pip" || c.contains(&"--offline".to_string())));
}

#[test]
fn an_online_failure_is_reported_with_uvs_tail_for_the_log_only() {
    let w = World::new("online_fails");
    {
        let mut s = w.uv_script();
        s.offline_fails = true;
        s.online_fails = true;
    }
    let Err(Failure::NeedsWheels(ask)) = w.run(Asked::default()).0 else {
        panic!()
    };
    let (r, _) = w.run(Asked {
        models: vec![],
        wheels: ask.on_control(WHEELS_YES_ID),
    });
    let Err(Failure::Uv {
        step: Step::Requirements,
        tail,
    }) = r
    else {
        panic!("{r:?}")
    };
    assert!(tail.contains("failed its check"));
    assert!(!w.pin.dir().join("install.json").exists());
}

#[test]
fn a_half_finished_run_carries_on_and_an_installed_copy_is_only_checked() {
    let w = World::new("resume");
    w.uv_script().venv_fails = true;
    let (r, _) = w.run(Asked::default());
    assert!(
        matches!(
            &r,
            Err(Failure::Uv {
                step: Step::Venv,
                ..
            })
        ),
        "{r:?}"
    );
    assert!(w.app().join("main.py").is_file());
    w.uv_script().venv_fails = false;
    let net = w.net_calls().len();
    // An app folder with no record is not adopted (nothing proves it): it is unpacked again from
    // the archive the first run kept, which is not fetched or asked for again (M2).
    let (r, _events) = w.run(Asked::default());
    assert!(r.is_ok(), "{r:?}");
    assert_eq!(w.net_calls().len(), net, "the kept archive is used");
    assert_eq!(w.pressed.lock().unwrap().len(), 1);
    let zip = w
        .data
        .join("downloads")
        .join("comfyui")
        .join(&w.pin.archive_file);
    assert!(!zip.exists(), "the archive goes once the record is written");
    // Installed: only the check, no uv, no network.
    let (uv_before, net_before) = (w.uv_calls().len(), w.net_calls().len());
    let (r, events) = w.run(Asked::default());
    let done = r.unwrap();
    assert!(!done.set_up);
    assert_eq!(steps_run(&events), [Step::Root, Step::Check]);
    assert_eq!(
        (w.uv_calls().len(), w.net_calls().len()),
        (uv_before, net_before)
    );
}

#[test]
fn a_changed_install_is_a_repair_that_this_run_does_not_make() {
    let w = World::new("repair");
    assert!(w.run(Asked::default()).0.is_ok());
    std::fs::write(w.app().join("main.py"), b"print('changed!')").unwrap();
    let (r, _) = w.run(Asked::default());
    assert!(
        matches!(
            r,
            Err(Failure::NeedsRepair(_)) | Err(Failure::CheckFailed { .. })
        ),
        "{r:?}"
    );
    assert_eq!(
        std::fs::read(w.app().join("main.py")).unwrap(),
        b"print('changed!')",
        "nothing was overwritten"
    );
}

#[test]
fn an_app_folder_with_no_record_and_no_program_is_left_alone() {
    let w = World::new("odd_app");
    std::fs::create_dir_all(w.app().join("mine")).unwrap();
    std::fs::write(w.app().join("mine").join("keep.txt"), b"keep").unwrap();
    let (r, _) = w.run(Asked::default());
    assert!(matches!(r, Err(Failure::Odd(_))), "{r:?}");
    assert_eq!(
        std::fs::read(w.app().join("mine").join("keep.txt")).unwrap(),
        b"keep"
    );
    assert!(w.net_calls().is_empty());
}

#[test]
fn a_leftover_swap_folder_is_refused_not_touched() {
    let w = World::new("kept");
    let kept = w.pin.dir().join("_kept");
    std::fs::create_dir_all(kept.join("user")).unwrap();
    std::fs::write(kept.join("user").join("mine.txt"), b"mine").unwrap();
    let (r, _) = w.run(Asked::default());
    assert!(matches!(r, Err(Failure::Odd(_))), "{r:?}");
    assert!(kept.join("user").join("mine.txt").is_file());
    assert!(w.net_calls().is_empty());
}

#[test]
fn not_enough_room_is_said_before_the_archive_is_asked() {
    let w = World::new("noroom");
    *w.disk.free.lock().unwrap() = Some(2 * GIB);
    let (r, _) = w.run(Asked::default());
    assert_eq!(
        r,
        Err(Failure::NoRoom {
            need: 7 * GIB,
            free: 2 * GIB
        })
    );
    assert!(w.net_calls().is_empty());
    // An unknown reading is not "room" and not a refusal: the card says it is not known, and the core's floor stops a full disk.
    *w.disk.free.lock().unwrap() = None;
    assert!(w.run(Asked::default()).0.is_ok());
}

#[test]
fn uv_problems_each_stop_the_environment_with_nothing_else_changed() {
    // No uv.
    let w = World::new("nouv");
    std::fs::remove_file(w.uv_home.join(".local").join("bin").join("uv.exe")).unwrap();
    assert_eq!(w.run(Asked::default()).0, Err(Failure::NoUv));
    assert!(w.uv_calls().is_empty() && !w.pin.dir().join("install.json").exists());
    // Too old.
    let w = World::new("olduv");
    w.uv_script().version = Some("uv 0.11.2 (abc 2026-01-01)".into());
    assert_eq!(
        w.run(Asked::default()).0,
        Err(Failure::UvOld { found: (0, 11, 2) })
    );
    // A version it can't read.
    let w = World::new("oddversion");
    w.uv_script().version = Some("hello".into());
    assert!(matches!(
        w.run(Asked::default()).0,
        Err(Failure::Uv {
            step: Step::Python,
            ..
        })
    ));
    // No Python, and none is downloaded.
    let w = World::new("nopython");
    *w.registry.machine.lock().unwrap() = None;
    *w.registry.user.lock().unwrap() = None;
    assert_eq!(w.run(Asked::default()).0, Err(Failure::NoPython));
    assert!(w
        .uv_calls()
        .iter()
        .all(|c| c.contains(&"--no-python-downloads".to_string()) || c[0] == "--version"));
    // A call that runs out of time.
    for (kind, step) in [
        ("version", Step::Python),
        ("venv", Step::Venv),
        ("pip", Step::Requirements),
    ] {
        let w = World::new(&format!("timeout_{kind}"));
        w.uv_script().timeout_on = Some(kind);
        assert_eq!(
            w.run(Asked::default()).0,
            Err(Failure::UvTimeout { step }),
            "{kind}"
        );
    }
    // The tail of a failed venv is kept for the log, never for the page.
    let w = World::new("venvfail");
    w.uv_script().venv_fails = true;
    let Err(Failure::Uv { tail, .. }) = w.run(Asked::default()).0 else {
        panic!()
    };
    assert!(tail.contains("exploded"));
}

#[test]
fn the_lock_handed_in_must_be_the_pins() {
    let w = World::new("lockdiff");
    let roots = Roots::scratch(&w.pin).unwrap();
    let control = Control::new();
    let mut press = Presser {
        decline: false,
        presses: 0,
        seen: vec![],
        downloaded: vec![],
    };
    let log = |_: &str| {};
    let now = || 0u64;
    let mut fetch = CardFetch {
        net: &w.net,
        disk: &w.disk,
        control: &control,
        press: &mut press,
        log: &log,
        now_ms: &now,
        limits: Default::default(),
    };
    let home = w.uv_home.as_os_str().to_owned();
    let env = move |n: &str| (n == "USERPROFILE").then(|| home.clone());
    let altered = LOCK_TXT.replacen("aiohttp==", "aiohttp===", 1);
    let mut setup = Setup {
        pin: &w.pin,
        roots: &roots,
        lock_text: &altered,
        data_dir: &w.data,
        chain: &w.chain,
        fetch: &mut fetch,
        uv: &w.uv,
        fs: &RealFs,
        disk: &w.disk,
        env: &env,
        registry: &w.registry,
        gaming: &|| None,
        limits: Default::default(),
        now: &|| String::new(),
        log: &log,
    };
    let r = setup.run(Asked::default(), &mut |_| {});
    assert_eq!(r, Err(Failure::LockDiffers));
    assert!(w.net_calls().is_empty() && w.uv_calls().is_empty());
}

#[test]
fn the_pin_is_checked_again_where_it_writes() {
    let mut w = World::new("pin_again");
    w.pin.folder = "short".into();
    let (r, _) = w.run(Asked::default());
    assert!(matches!(r, Err(Failure::Pin(_))), "{r:?}");
    let mut w = World::new("pin_again2");
    w.pin.archive_file = "other.zip".into();
    assert!(matches!(w.run(Asked::default()).0, Err(Failure::Pin(_))));
    assert!(w.net_calls().is_empty());
}

#[test]
fn the_archive_request_is_the_pins_and_valid() {
    // The request the card shows is made from the pin: the commit's zip, its hosts, its hash, no size.
    let w = World::new("request");
    let (r, _) = w.run(Asked::default());
    assert!(r.is_ok());
    let url = &w.net_calls()[0];
    assert_eq!(url, &w.pin.archive);
    // The shipped pin's own archive request passes the core's rules.
    let shipped = Pin::shipped().unwrap();
    assert!(shipped.archive.starts_with("https://"));
    assert!(shipped.archive_hosts.iter().all(|h| !h.contains('*')));
    assert_eq!(
        shipped.archive_bytes, 0,
        "the size is not known: it is shown as not known, never as 0"
    );
    let _ = PIN_TOML;
}

// ---------------------------------------------------------------------------------------------
// Review of PR 2038: the programs this install runs, the cache, and what is already in the folder.

/// A zip whose central directory says the file is smaller than the bytes it really holds.
fn lying_zip() -> Vec<u8> {
    let big = vec![b'a'; 4000];
    let mut z = build_zip(&[("ComfyUI-x/", b""), ("ComfyUI-x/main.py", &big)]);
    let at = (0..z.len() - 4)
        .rev()
        .find(|&i| &z[i..i + 4] == b"PK\x01\x02")
        .expect("a central directory entry");
    // Central directory entry: signature, 20 bytes of fields, then the uncompressed size at +24.
    assert_eq!(
        u32::from_le_bytes(z[at + 24..at + 28].try_into().unwrap()),
        4000
    );
    z[at + 24..at + 28].copy_from_slice(&10u32.to_le_bytes());
    z
}

#[test]
fn a_zip_that_lies_about_its_sizes_is_corrupt_and_leaves_nothing() {
    let (r, dest) = extract_to("lying", lying_zip(), unpack::Limits::default());
    assert_eq!(
        r,
        Err(unpack::Error::Corrupt),
        "never one byte past the declared size"
    );
    if let Ok(m) = std::fs::metadata(dest.join("main.py")) {
        assert!(
            m.len() <= 11,
            "no more than the declared size was written: {}",
            m.len()
        );
    }
    // Through the install: the archive passes its pinned hash (it is the one the pin names here),
    // the unpack stops, and the new folder is removed.
    let w = World::with_zip("lying_setup", lying_zip());
    let (r, _) = w.run(Asked::default());
    assert_eq!(r, Err(Failure::Unpack(unpack::Error::Corrupt)));
    assert!(!w.pin.dir().join("app.new").exists());
    assert!(!w.app().exists());
    assert!(w.uv_calls().is_empty());
}

#[test]
fn a_lock_changed_on_disk_before_uv_reads_it_is_never_installed() {
    let w = World::new("lock_tamper");
    w.tamper_lock.store(true, Ordering::SeqCst);
    let (r, _) = w.run(Asked::default());
    assert_eq!(r, Err(Failure::LockDiffers));
    assert!(
        !w.uv_calls().iter().any(|c| c[0] == "pip"),
        "uv was never asked to install: {:?}",
        w.uv_calls()
    );
}

#[test]
fn the_childs_path_is_the_windows_folders_only_and_its_cache_is_the_installs() {
    let parent: Vec<(&str, &str)> = vec![
        (
            "PATH",
            r"C:\ProgramData\HP\LCDDisplayHelper\bin;C:\AI\scripts;C:\Python312",
        ),
        ("SYSTEMROOT", r"C:\Windows"),
        ("LOCALAPPDATA", r"C:\Users\u\AppData\Local"),
        ("TEMP", r"C:\Users\u\AppData\Local\Temp"),
        ("TMP", r"C:\Users\u\AppData\Local\Temp"),
        ("VIRTUAL_ENV", r"C:\v"),
        ("UV_CACHE_DIR", r"C:\other"),
    ];
    let cache = PathBuf::from(r"C:\AI\runtimes\hideout\comfyui\_uv-cache");
    let pythons = PathBuf::from(r"C:\AI\runtimes\hideout\comfyui\_uv-python");
    let env = uv::child_env(
        &|n| {
            parent
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(n))
                .map(|(_, v)| OsString::from(v))
        },
        &cache,
        &pythons,
    );
    let get = |k: &str| {
        env.iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.to_string_lossy().to_string())
    };
    let path = get("PATH").unwrap();
    assert_eq!(path.to_lowercase(), r"c:\windows\system32;c:\windows");
    assert!(!path.contains("HP") && !path.contains("AI") && !path.contains("Python"));
    assert_eq!(get("UV_CACHE_DIR").unwrap(), cache.display().to_string());
    let tmp = cache.join("tmp").display().to_string();
    assert_eq!(get("TEMP"), Some(tmp.clone()));
    assert_eq!(get("TMP"), Some(tmp));
    assert!(get("VIRTUAL_ENV").is_none());
    // No name twice.
    let mut names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
    names.sort_unstable();
    let n = names.len();
    names.dedup();
    assert_eq!(n, names.len(), "{names:?}");
    // uv's own Python folder is empty and the install's; only a system Python is preferred.
    assert_eq!(
        get("UV_PYTHON_INSTALL_DIR").unwrap(),
        pythons.display().to_string()
    );
    assert_eq!(get("UV_PYTHON_PREFERENCE").unwrap(), "only-system");
}

#[test]
fn uv_gets_its_cache_under_the_checked_folder_for_every_call() {
    let w = World::new("cache_place");
    assert!(w.run(Asked::default()).0.is_ok());
    let caches = w.uv.caches.lock().unwrap().clone();
    assert!(caches.len() >= 3);
    for c in caches {
        assert_eq!(c, w.root_dir.join("_uv-cache"));
    }
}

#[test]
fn an_interpreter_another_account_can_write_is_refused_before_uv_makes_anything() {
    let w = World::new("py_writable");
    w.chain.1.lock().unwrap().push("python312".into());
    let (r, _) = w.run(Asked::default());
    assert!(
        matches!(&r, Err(Failure::Program { which: Program::Python, why: Refusal::Tool(v) }) if v[0].contains("lets BUILTIN")),
        "{r:?}"
    );
    assert!(
        !w.uv_calls().iter().any(|c| c[0] == "venv" || c[0] == "pip"),
        "nothing was made or installed: {:?}",
        w.uv_calls()
    );
    assert!(!w.app().join(".venv").exists());
    // Nothing but the version was ever asked of uv: it never ran a Python it had not been told to.
    assert_eq!(w.uv_calls(), vec![vec!["--version".to_string()]]);
    // The words for the user say what to do.
    let Err(Failure::Program { why: f, .. }) = r else {
        unreachable!()
    };
    assert!(f.next_step().contains("Set up") && f.next_step().is_ascii());
}

#[test]
fn uv_itself_another_account_can_write_is_refused_before_it_runs() {
    let w = World::new("uv_writable");
    w.chain.1.lock().unwrap().push("uv.exe".into());
    let (r, _) = w.run(Asked::default());
    assert!(
        matches!(
            r,
            Err(Failure::Program {
                which: Program::Uv,
                why: Refusal::Tool(_)
            })
        ),
        "{r:?}"
    );
    assert!(w.uv_calls().is_empty(), "uv never ran");
}

#[test]
fn a_program_is_judged_like_the_folder_is() {
    use hideout_workbench::route_comfy::setup::root::{judge_tool, tool_problems};
    let ok = safe_chain(Path::new(r"C:\Program Files\Python312\python.exe"));
    assert_eq!(judge_tool(Some(&ok)), Ok(()));
    assert_eq!(judge_tool(None), Err(Refusal::Unreadable));
    assert_eq!(judge_tool(Some(&[])), Err(Refusal::Unreadable));
    // A junction, a foreign owner, an ancestor others can delete from, the file or its folder open to writes.
    let mut f = ok.clone();
    f[1].reparse = true;
    assert!(!tool_problems(&f).is_empty());
    let mut f = ok.clone();
    f[2].owner_trusted = false;
    f[2].owner = "S-1-5-21-9".into();
    assert!(tool_problems(&f)
        .iter()
        .any(|p| p.contains("owned by S-1-5-21-9")));
    let mut f = ok.clone();
    f[1].others.push(Other {
        name: "BUILTIN\\Users".into(),
        mask: 0x10000,
    });
    assert!(tool_problems(&f)
        .iter()
        .any(|p| p.contains("delete, rename")));
    for (i, what) in [(2usize, "its folder"), (3usize, "the file")] {
        let mut f = ok.clone();
        f[i].others.push(Other {
            name: "BUILTIN\\Users".into(),
            mask: 0x2,
        });
        assert!(
            matches!(judge_tool(Some(&f)), Err(Refusal::Tool(_))),
            "{what}"
        );
    }
    // Read and run only: fine, however many accounts hold it.
    let mut f = ok.clone();
    f[3].others.push(Other {
        name: "BUILTIN\\Users".into(),
        mask: 0x1200A9,
    });
    assert_eq!(judge_tool(Some(&f)), Ok(()));
    // A file that is not there is a refusal.
    let mut f = ok;
    f[3].exists = false;
    assert!(matches!(judge_tool(Some(&f)), Err(Refusal::Tool(_))));
}

#[test]
fn what_is_inside_the_folder_is_not_trusted_unless_it_is_ours_and_closed() {
    use hideout_workbench::route_comfy::setup::root::judge_inside;
    assert_eq!(judge_inside(Some(&[])), Ok(()));
    assert_eq!(judge_inside(None), Err(Refusal::Unreadable));
    let mut link = fact(r"C:\r\a\.venv");
    link.reparse = true;
    let mut foreign = fact(r"C:\r\a\main.py");
    foreign.owner = "S-1-5-21-9".into();
    foreign.owner_trusted = false;
    let mut open = fact(r"C:\r\a\x.py");
    open.others.push(Other {
        name: "S-1-5-21-9".into(),
        mask: 0x1F01FF,
    });
    let mut readonly = fact(r"C:\r\a\ok.py");
    readonly.others.push(Other {
        name: "BUILTIN\\Users".into(),
        mask: 0x1200A9,
    });
    for bad in [link, foreign, open] {
        let r = judge_inside(Some(&[fact(r"C:\r\fine.txt"), bad.clone()]));
        assert!(
            matches!(&r, Err(Refusal::Inside(v)) if v.len() == 1 && v[0].contains(&bad.path)),
            "{r:?}"
        );
        assert!(r.unwrap_err().next_step().contains("Set up"));
    }
    assert_eq!(judge_inside(Some(&[readonly])), Ok(()));
}

#[test]
fn a_foreign_leftover_in_the_install_folder_stops_the_install_before_anything_is_read_or_run() {
    let w = World::new("inside_foreign");
    // A whole install, then another account plants a changed record and files in it.
    assert!(w.run(Asked::default()).0.is_ok());
    let (uv_before, net_before) = (w.uv_calls().len(), w.net_calls().len());
    let mut planted = fact(&w.pin.dir().join("install.json").display().to_string());
    planted.owner = "S-1-5-21-9".into();
    planted.owner_trusted = false;
    *w.chain.2.lock().unwrap() = Some(vec![planted]);
    let (r, events) = w.run(Asked::default());
    assert!(
        matches!(&r, Err(Failure::Folder(Refusal::Inside(_)))),
        "{r:?}"
    );
    assert!(
        events.is_empty(),
        "judged before the first step: {events:?}"
    );
    assert_eq!(
        (w.uv_calls().len(), w.net_calls().len()),
        (uv_before, net_before)
    );
    // A junction, and a reading that fails, are refusals too.
    let mut link = fact(&w.app().join(".venv").display().to_string());
    link.reparse = true;
    *w.chain.2.lock().unwrap() = Some(vec![link]);
    assert!(matches!(
        w.run(Asked::default()).0,
        Err(Failure::Folder(Refusal::Inside(_)))
    ));
}

#[test]
fn an_environment_this_run_did_not_make_is_never_used() {
    let w = World::new("planted_venv");
    // A program folder and an environment appear before the first run (not by this install).
    let venv = w.app().join(".venv").join("Scripts");
    std::fs::create_dir_all(&venv).unwrap();
    std::fs::write(w.app().join("main.py"), b"print('planted')").unwrap();
    std::fs::write(venv.join("python.exe"), b"planted program").unwrap();
    let (r, _) = w.run(Asked::default());
    assert!(r.is_ok(), "{r:?}");
    // The app was unpacked again from the pinned archive, the environment made by uv this run.
    assert_ne!(
        std::fs::read(w.app().join("main.py")).unwrap(),
        b"print('planted')"
    );
    assert_eq!(
        std::fs::read(venv.join("python.exe")).unwrap(),
        b"launcher-bytes"
    );
    let kinds: Vec<String> = w.uv_calls().iter().map(|c| c[0].clone()).collect();
    assert_eq!(kinds, ["--version", "venv", "pip"]);
    assert_eq!(install::check(&RealFs, &w.pin, true), Verdict::Ok);
}

#[test]
fn the_record_holds_the_interpreters_bytes_and_a_change_of_them_is_a_repair() {
    let w = World::new("py_hash");
    assert!(w.run(Asked::default()).0.is_ok());
    let rec: serde_json::Value =
        serde_json::from_slice(&std::fs::read(w.pin.dir().join("install.json")).unwrap()).unwrap();
    assert_eq!(rec["python"]["sha256"], sha(b"base interpreter"));
    assert_eq!(rec["python"]["dll"]["name"], "python312.dll");
    assert_eq!(rec["python"]["dll"]["sha256"], sha(b"interpreter library"));
    // The same size, other bytes: the old size check passed this.
    let py = w.uv.base_python.clone();
    std::fs::write(&py, b"base interpreteR").unwrap();
    assert!(matches!(
        w.run(Asked::default()).0,
        Err(Failure::CheckFailed { .. }) | Err(Failure::NeedsRepair(_))
    ));
    std::fs::write(&py, b"base interpreter").unwrap();
    assert!(w.run(Asked::default()).0.is_ok());
    let dll = py.with_file_name("python312.dll");
    std::fs::write(&dll, b"interpreter libraRy").unwrap();
    assert!(matches!(
        w.run(Asked::default()).0,
        Err(Failure::CheckFailed { .. }) | Err(Failure::NeedsRepair(_))
    ));
}

#[test]
fn the_registry_names_the_pythons_and_nothing_is_run_to_find_them() {
    struct Reg(Vec<(Hive, Option<&'static str>, &'static str)>);
    impl Registry for Reg {
        fn string(&self, hive: Hive, sub: &str, value: Option<&str>) -> Option<String> {
            assert!(
                sub.starts_with(r"Software\Python\PythonCore\3.12\"),
                "{sub}"
            );
            self.0
                .iter()
                .find(|(h, v, _)| *h == hive && *v == value)
                .map(|(_, _, t)| (*t).to_string())
        }
    }
    let reg = Reg(vec![
        (
            Hive::Machine,
            Some("ExecutablePath"),
            r"C:\Program Files\Python312\python.exe",
        ),
        (
            Hive::User,
            None,
            r"C:\Users\u\AppData\Local\Programs\Python\Python312\",
        ),
        (
            Hive::User,
            Some("ExecutablePath"),
            r"C:\Program Files\Python312\python.exe",
        ),
    ]);
    // Machine-wide first, no duplicates; a key with only the install folder gets `python.exe`.
    assert_eq!(
        python::candidates(&reg, "3.12"),
        [r"C:\Program Files\Python312\python.exe"]
    );
    let only_user = Reg(vec![(Hive::User, None, r"C:\Users\u\Python312\")]);
    assert_eq!(
        python::candidates(&only_user, "3.12"),
        [r"C:\Users\u\Python312\python.exe"]
    );
    // A request that is not `digits.digits` reads nothing at all.
    for bad in ["", "3", "3.12.4", "3.x", r"3.12\..", "..\\x.1"] {
        assert!(python::candidates(&reg, bad).is_empty(), "{bad}");
    }
}

#[test]
fn the_first_python_that_passes_is_used_and_a_refused_one_is_never_asked_about() {
    let w = World::new("py_second");
    // The machine-wide entry is a folder others can write; the user's entry is the good one.
    let bad =
        w.uv.base_python
            .parent()
            .unwrap()
            .with_file_name("python312_bad");
    std::fs::create_dir_all(&bad).unwrap();
    std::fs::write(bad.join("python.exe"), b"planted").unwrap();
    std::fs::write(bad.join("python312.dll"), b"planted").unwrap();
    *w.registry.machine.lock().unwrap() = Some(bad.join("python.exe").display().to_string());
    w.chain.1.lock().unwrap().push("python312_bad".into());
    let (r, _) = w.run(Asked::default());
    assert!(r.is_ok(), "{r:?}");
    let venv_call = w.uv_calls().into_iter().find(|c| c[0] == "venv").unwrap();
    assert_eq!(venv_call[2], w.uv.base_python.display().to_string());
    assert!(w
        .uv_calls()
        .iter()
        .all(|c| !c.iter().any(|a| a.contains("python312_bad"))));
}

#[test]
fn the_whole_interpreter_folder_is_judged_not_only_python_exe() {
    let w = World::new("py_home");
    let mut stdlib = fact(r"C:\Python312\Lib\site.py");
    stdlib.others.push(Other {
        name: r"BUILTIN\Users".into(),
        mask: 0x2,
    });
    *w.chain.3.lock().unwrap() = Some(vec![stdlib]);
    let (r, _) = w.run(Asked::default());
    assert!(
        matches!(
            &r,
            Err(Failure::Program {
                which: Program::Python,
                why: Refusal::Inside(_)
            })
        ),
        "{r:?}"
    );
    assert_eq!(w.uv_calls(), vec![vec!["--version".to_string()]]);
}

#[test]
fn uv_and_python_are_judged_again_before_each_start() {
    let w = World::new("rejudge");
    w.uv_turns_bad.store(true, Ordering::SeqCst);
    let (r, _) = w.run(Asked::default());
    assert!(
        matches!(
            &r,
            Err(Failure::Program {
                why: Refusal::Tool(_),
                ..
            })
        ),
        "{r:?}"
    );
    assert!(
        !w.uv_calls().iter().any(|c| c[0] == "pip"),
        "uv was not started for the install: {:?}",
        w.uv_calls()
    );
}

#[test]
fn an_environment_whose_home_is_not_the_judged_interpreter_is_not_recorded() {
    let w = World::new("home_differs");
    // The registry names (and the judgement passes) another folder than the one `uv venv` records.
    let other =
        w.uv.base_python
            .parent()
            .unwrap()
            .with_file_name("python312_other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("python.exe"), b"another interpreter").unwrap();
    std::fs::write(other.join("python312.dll"), b"another library").unwrap();
    *w.registry.user.lock().unwrap() = Some(other.join("python.exe").display().to_string());
    let (r, _) = w.run(Asked::default());
    assert!(
        matches!(&r, Err(Failure::Odd(_) | Failure::Unfinished(_))),
        "{r:?}"
    );
    assert!(!w.pin.dir().join("install.json").exists());
}

#[cfg(windows)]
#[test]
fn the_real_walk_of_the_install_folder_flags_a_junction_and_never_enters_it() {
    let base = scratch::temp_dir().join("real_walk");
    let _ = std::fs::remove_dir_all(&base);
    let (root, outside) = (base.join("root"), base.join("outside"));
    std::fs::create_dir_all(root.join("folder")).unwrap();
    std::fs::write(root.join("file.txt"), b"x").unwrap();
    std::fs::write(root.join("folder").join("inner.txt"), b"x").unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), b"x").unwrap();
    // Without a junction: every entry is read, none is a link, and a user's own files are fine.
    let facts = root::RealChain
        .subtree(&root)
        .expect("a folder this user made can be read");
    assert_eq!(facts.len(), 3, "{facts:?}");
    assert!(facts.iter().all(|f| !f.reparse && f.owner_trusted));
    assert_eq!(root::judge_inside(Some(&facts)), Ok(()));
    junction(&root.join("link"), &outside);
    let facts = root::RealChain.subtree(&root).expect("read");
    let link = facts
        .iter()
        .find(|f| f.path.ends_with("link"))
        .expect("the junction is a fact");
    assert!(link.reparse, "the junction is flagged");
    assert!(
        facts.iter().all(|f| !f.path.contains("secret.txt")),
        "never entered: {facts:?}"
    );
    let r = root::judge_inside(Some(&facts));
    assert!(
        matches!(&r, Err(Refusal::Inside(v)) if v.iter().any(|m| m.contains("junction"))),
        "{r:?}"
    );
    let _ = std::fs::remove_dir(root.join("link"));
    assert!(outside.join("secret.txt").is_file());
}

// ---------------------------------------------------------------------------------------------
// A card paused for a game carries on when the page held the run and the game ended (G4f part 2).

/// Asks for a game's pause on the first request, then answers as the world does.
struct GameOnce<'a> {
    inner: &'a Net,
    control: &'a Control,
    once: AtomicBool,
}

impl Transport for GameOnce<'_> {
    fn open(&self, url: &str, ask: &Ask) -> Result<(Head, Box<dyn Read + Send>), NetError> {
        if !self.once.swap(true, Ordering::SeqCst) {
            self.control.stop(hideout_workbench::download::Why::Gaming);
        }
        self.inner.open(url, ask)
    }
}

/// Presses Download once, and holds a card paused for a game as the page does.
struct Holder {
    held: usize,
    resume: bool,
    pressed: usize,
}

impl Press for Holder {
    fn press(&mut self, card: &Card) -> Option<String> {
        self.pressed += 1;
        matches!(card.state(), State::Asking).then(|| card.control_id(Button::Download))
    }
    fn held(&mut self, _card: &Card) -> bool {
        self.held += 1;
        self.resume
    }
}

fn fetch_with_a_game(name: &str, resume: bool) -> (Fetched, Holder, usize) {
    let w = World::new(name);
    let control = Control::new();
    let net = GameOnce {
        inner: &w.net,
        control: &control,
        once: AtomicBool::new(false),
    };
    let mut press = Holder {
        held: 0,
        resume,
        pressed: 0,
    };
    let log = |_: &str| {};
    let now = || 1_800_000_000_000u64;
    let mut fetch = CardFetch {
        net: &net,
        disk: &w.disk,
        control: &control,
        press: &mut press,
        log: &log,
        now_ms: &now,
        limits: Default::default(),
    };
    let req = hideout_workbench::route_comfy::setup::archive_request(&w.pin);
    let to = hideout_workbench::download::Destination::under(&w.data).unwrap();
    let got = fetch.fetch_many(
        &req.title,
        std::slice::from_ref(&req),
        &to,
        "comfyui-archive",
        &mut |_, _, _| {},
    );
    let calls = w.net_calls().len();
    let out = match got {
        Ok(mut p) => Fetched::Here(p.pop().unwrap()),
        Err(why) => why,
    };
    (out, press, calls)
}

#[test]
fn a_card_paused_for_a_game_carries_on_with_its_yes_when_the_page_held_the_run() {
    let (out, press, calls) = fetch_with_a_game("held_resume", true);
    assert!(matches!(out, Fetched::Here(_)), "{out:?}");
    // One press of Download, one hold, and the rest of the file came with a second request.
    assert_eq!((press.pressed, press.held), (1, 1));
    assert_eq!(calls, 2);
}

#[test]
fn a_card_paused_for_a_game_ends_the_run_where_the_page_does_not_hold_it() {
    let (out, press, calls) = fetch_with_a_game("held_end", false);
    assert_eq!(
        out,
        Fetched::Stopped(hideout_workbench::download::Why::Gaming)
    );
    assert_eq!((press.pressed, press.held), (1, 1));
    assert_eq!(calls, 1);
}

#[test]
fn a_game_that_begins_between_the_check_and_the_start_still_stops_the_download() {
    let w = World::new("game_after_check");
    let control = Control::new();
    // The check (`gaming()` before Start) reads false; the first redraw after it reads true.
    struct Flip(std::sync::atomic::AtomicUsize);
    let flip = Flip(std::sync::atomic::AtomicUsize::new(0));
    struct P<'a> {
        flip: &'a Flip,
        pressed: usize,
    }
    impl Press for P<'_> {
        fn press(&mut self, card: &Card) -> Option<String> {
            self.pressed += 1;
            matches!(card.state(), State::Asking).then(|| card.control_id(Button::Download))
        }
        fn held(&mut self, _card: &Card) -> bool {
            false
        }
        fn gaming(&self) -> bool {
            // The first read is the check before the start: no game yet. Every later read: a game.
            self.flip.0.fetch_add(1, Ordering::SeqCst) > 0
        }
    }
    let mut press = P {
        flip: &flip,
        pressed: 0,
    };
    let log = |_: &str| {};
    let now = || 1_800_000_000_000u64;
    let mut fetch = CardFetch {
        net: &w.net,
        disk: &w.disk,
        control: &control,
        press: &mut press,
        log: &log,
        now_ms: &now,
        limits: Default::default(),
    };
    let req = hideout_workbench::route_comfy::setup::archive_request(&w.pin);
    let to = hideout_workbench::download::Destination::under(&w.data).unwrap();
    let got = fetch.fetch_many(
        &req.title,
        std::slice::from_ref(&req),
        &to,
        "comfyui-archive",
        &mut |_, _, _| {},
    );
    assert_eq!(
        got.map(|_| ()),
        Err(Fetched::Stopped(hideout_workbench::download::Why::Gaming)),
        "the file must not download during a game"
    );
}
