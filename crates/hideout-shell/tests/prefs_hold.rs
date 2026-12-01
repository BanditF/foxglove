// SPDX-License-Identifier: MIT
//! The shell's preferences save is one of the writers of `hideout.toml` (#1553): it holds the
//! file's lock while it merges, so an app turned off at the same time is saved after it or
//! answered busy, never written over. Window-free; the "app" is a fake exe.

#![cfg(windows)]

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use hideout_acl::{hold_hub_file, HUB_FILE_WAIT};
use hideout_registry::{Failure, Registry};
use hideout_shell::prefs::{Prefs, ThemeChoice};

#[path = "../../../tests/support/scratch.rs"]
mod scratch;
use scratch::Scratch;

const NOW: &str = "2026-11-30T12:00:00Z";
const ID: &str = "foxglove";

fn temp(name: &str) -> Scratch {
    Scratch::new("hideout-prefs-hold-tests", name)
}

struct Fx {
    home: PathBuf,
    reg: Registry,
    /// The three folders. Last, so the registry goes first.
    _folders: [Scratch; 3],
}

/// An adopted app, turned on.
fn fx(name: &str) -> Fx {
    let out = temp(&format!("{name}-out"));
    let exe = out.join("foxglove.exe");
    std::fs::write(&exe, b"build 1").unwrap();
    let folder = temp(&format!("{name}-manifest"));
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Foxglove\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
             family = \"foxglove\"\nhub = \"1.0\"\nrun = ['{}']\napi = {{ foxglove = \"1.0\" }}\n\
             permissions = [\"hub.notify\", \"ui.window\"]\n",
            exe.display().to_string().replace('\\', "/")
        ),
    )
    .unwrap();
    let home = temp(&format!("{name}-home"));
    let mut reg = Registry::open(&home, true).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    reg.set_enabled(ID, true).unwrap();
    Fx {
        home: home.to_path_buf(),
        reg,
        _folders: [out, folder, home],
    }
}

fn file(home: &Path) -> PathBuf {
    home.join("hideout.toml")
}

/// What the file says about the app, read afresh.
fn saved_on(home: &Path) -> Option<bool> {
    Registry::open(home, true).unwrap().hub.enabled_set(ID)
}

/// The preferences as read now, with a change to each of the shell's own tables.
fn changed(home: &Path) -> Prefs {
    let (mut p, err) = Prefs::load(&file(home));
    assert_eq!(err, None);
    p.theme = ThemeChoice::Dark;
    p.tray.order = vec!["foxglove/tile".into()];
    p.keys.insert("foxglove/toggle".into(), "Ctrl+Alt+M".into());
    let windows = Prefs::parse("[windows.\"foxglove/page\"]\npopped_out = true\n")
        .unwrap()
        .rest
        .remove("windows")
        .unwrap();
    p.rest.insert("windows".into(), windows);
    p
}

fn assert_shell_tables(home: &Path) {
    let (p, err) = Prefs::load(&file(home));
    assert_eq!(err, None);
    assert_eq!(p.theme, ThemeChoice::Dark);
    assert_eq!(p.tray.order, ["foxglove/tile"]);
    assert_eq!(
        p.keys.get("foxglove/toggle").map(String::as_str),
        Some("Ctrl+Alt+M")
    );
    assert!(p.rest.contains_key("windows"));
}

fn busy<T: std::fmt::Debug>(r: Result<T, Failure>) -> bool {
    matches!(r, Err(Failure::Io(e))
        if e.kind() == io::ErrorKind::WouldBlock && e.to_string().contains("hideout.toml.lock"))
}

#[test]
fn a_turn_off_that_outwaits_a_preferences_save_is_answered_busy_and_still_says_on() {
    let mut f = fx("refused-off");
    let prefs = changed(&f.home);
    let (saving, home) = (&prefs, &f.home);
    let reg = &mut f.reg;
    std::thread::scope(|s| {
        // Made here, so a failed assertion lets the save end.
        let (read, has_read) = mpsc::channel();
        let (go_on, may_go_on) = mpsc::channel::<()>();
        let save = s.spawn(move || {
            saving.save_after_read(&file(home), || {
                read.send(()).unwrap();
                let _ = may_go_on.recv();
            })
        });
        has_read.recv().unwrap();

        assert!(busy(reg.set_enabled(ID, false)));
        assert!(reg.hub.enabled(ID), "memory doesn't say off");
        assert_eq!(saved_on(home), Some(true), "nor does the file");
        go_on.send(()).unwrap();
        save.join().unwrap().unwrap();
    });
    assert!(f.reg.hub.enabled(ID));
    assert_eq!(saved_on(&f.home), Some(true));
    assert_shell_tables(&f.home);
}

#[test]
fn a_turn_off_waits_for_a_preferences_save_and_both_changes_are_kept() {
    let mut f = fx("waits");
    let prefs = changed(&f.home);
    let (saving, home) = (&prefs, &f.home);
    let reg = &mut f.reg;
    std::thread::scope(|s| {
        let (read, has_read) = mpsc::channel();
        let (go_on, may_go_on) = mpsc::channel::<()>();
        s.spawn(move || {
            saving
                .save_after_read(&file(home), || {
                    read.send(()).unwrap();
                    let _ = may_go_on.recv();
                })
                .unwrap();
        });
        has_read.recv().unwrap();

        let (answer, answered) = mpsc::channel();
        s.spawn(move || {
            let off = reg.set_enabled(ID, false).map_err(|e| format!("{e:?}"));
            let _ = answer.send(off);
        });
        // Long enough to see a turn-off that doesn't wait, and well inside its wait.
        let early = answered.recv_timeout(Duration::from_millis(300));
        assert!(early.is_err(), "answered during the save: {early:?}");
        go_on.send(()).unwrap();
        assert_eq!(answered.recv().unwrap(), Ok(()));
    });
    assert!(!f.reg.hub.enabled(ID));
    assert_eq!(saved_on(&f.home), Some(false));
    assert_shell_tables(&f.home);

    // The preferences still hold the app as on, from when they were read: saving them again
    // doesn't bring that back.
    assert_eq!(prefs.rest["modules"][ID]["enabled"].as_bool(), Some(true));
    prefs.save(&file(&f.home)).unwrap();
    assert_eq!(saved_on(&f.home), Some(false));
}

#[test]
fn a_save_refused_as_busy_writes_nothing_and_its_tables_go_with_the_next_one() {
    let f = fx("busy-save");
    let prefs = changed(&f.home);
    let path = file(&f.home);
    let before = std::fs::read(&path).unwrap();
    let refused = hold_hub_file(&path, HUB_FILE_WAIT, |_| {
        Ok::<_, io::Error>((None, prefs.save(&path)))
    })
    .unwrap();
    assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert_eq!(std::fs::read(&path).unwrap(), before);

    prefs.save(&path).unwrap();
    assert_shell_tables(&f.home);
    assert_eq!(saved_on(&f.home), Some(true));
}

#[test]
fn a_file_that_cant_be_read_or_parsed_is_refused_and_not_written_over() {
    for (name, bad) in [
        ("unparsed", &b"theme = ["[..]),
        ("unread", &[0xff, 0xfe, 0x00][..]),
        // Settings text, but one of the shell's own values isn't one it knows.
        (
            "unknown-value",
            &b"theme = \"purple\"\n[modules.foxglove]\nenabled = false\n"[..],
        ),
    ] {
        let f = fx(name);
        let prefs = changed(&f.home);
        let path = file(&f.home);
        std::fs::write(&path, bad).unwrap();
        let e = prefs.save(&path).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{name}: {e}");
        assert_eq!(std::fs::read(&path).unwrap(), bad, "{name}");

        // Once the file reads again, the next save writes the tables the refused one had.
        std::fs::write(&path, "[modules.foxglove]\nenabled = false\n").unwrap();
        prefs.save(&path).unwrap();
        assert_shell_tables(&f.home);
        assert_eq!(saved_on(&f.home), Some(false), "{name}");
    }
}
