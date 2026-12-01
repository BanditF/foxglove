// SPDX-License-Identifier: MIT
//! Every change to `hideout.toml` is made under `hideout.toml.lock` (#1553): writers at the same
//! time keep each other's changes, and a change that couldn't be saved is answered as an error
//! and shows nowhere as made. Window-free; the "app" is a fake exe.

#![cfg(windows)]

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use hideout_acl::{hold_hub_file, HUB_FILE_WAIT};
use hideout_registry::dev_folder::DevFolderRefusal;
use hideout_registry::keyboard::KeyboardState;
use hideout_registry::{Failure, Registry};

#[path = "../../../tests/support/scratch.rs"]
mod scratch;
use scratch::Scratch;

const NOW: &str = "2026-11-30T12:00:00Z";
/// The one app that has a keyboard grant.
const ID: &str = "foxglove";

fn temp(name: &str) -> Scratch {
    Scratch::new("hideout-hubfile-registry-tests", name)
}

struct Fx {
    home: PathBuf,
    /// The folder the app's file is in, listed as a dev folder.
    out: String,
    reg: Registry,
    /// The three folders. Last, so the registry goes first.
    _folders: [Scratch; 3],
}

/// An adopted app in a dev folder, allowed and turned on.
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
    let listed = reg.add_dev_folder(&out.display().to_string()).unwrap();
    let list = reg.permission_list(ID).unwrap();
    let all: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
    reg.approve_listed(ID, list.code(), &all, &[], NOW, "dialog", false)
        .unwrap();
    reg.set_enabled(ID, true).unwrap();
    Fx {
        home: home.to_path_buf(),
        out: listed,
        reg,
        _folders: [out, folder, home],
    }
}

fn file(home: &Path) -> PathBuf {
    home.join("hideout.toml")
}

fn text(home: &Path) -> String {
    std::fs::read_to_string(file(home)).unwrap()
}

fn fresh(home: &Path) -> Registry {
    Registry::open(home, true).unwrap()
}

/// Runs `f` while another holder has the settings file.
fn while_held<T>(home: &Path, f: impl FnOnce() -> T) -> T {
    hold_hub_file(&file(home), HUB_FILE_WAIT, |_| {
        Ok::<_, io::Error>((None, f()))
    })
    .unwrap()
}

fn busy<T: std::fmt::Debug>(r: Result<T, Failure>) -> bool {
    matches!(r, Err(Failure::Io(e))
        if e.kind() == io::ErrorKind::WouldBlock && e.to_string().contains("hideout.toml.lock"))
}

#[test]
fn a_turn_off_refused_while_another_writes_still_says_on_and_keeps_the_other_change() {
    let mut f = fx("refused-off");
    let path = file(&f.home);
    std::thread::scope(|s| {
        // Made here, so a failed assertion lets the other writer end.
        let (held, is_held) = mpsc::channel();
        let (let_go, may_let_go) = mpsc::channel::<()>();
        let path = &path;
        s.spawn(move || {
            hold_hub_file(path, HUB_FILE_WAIT, |now| {
                held.send(()).unwrap();
                let _ = may_let_go.recv();
                let next = format!("{}\n[other]\nkept = true\n", now.unwrap());
                Ok::<_, io::Error>((Some(next), ()))
            })
            .unwrap();
        });
        is_held.recv().unwrap();

        assert!(busy(f.reg.set_enabled(ID, false)));
        assert!(f.reg.hub.enabled(ID), "memory doesn't say off");
        assert!(fresh(&f.home).hub.enabled(ID), "nor does the file");
        assert!(busy(f.reg.set_safe_mode(true)));
        assert!(!f.reg.hub.safe_mode());
        let_go.send(()).unwrap();
    });
    assert!(f.reg.hub.enabled(ID));
    assert!(fresh(&f.home).hub.enabled(ID));

    f.reg.set_enabled(ID, false).unwrap();
    assert!(!f.reg.hub.enabled(ID));
    assert!(!fresh(&f.home).hub.enabled(ID));
    let after = text(&f.home);
    assert!(after.contains("kept = true"), "{after}");
}

#[test]
fn two_writers_at_the_same_time_each_keep_their_own_change() {
    let f = fx("two-writers");
    let mut a = fresh(&f.home);
    let mut b = fresh(&f.home);
    let home = &f.home;
    std::thread::scope(|s| {
        s.spawn(move || {
            for n in 0..20 {
                let on = n % 2 == 1;
                a.set_enabled(ID, on).unwrap();
                // Only this writer changes it, so no other save put an older value back.
                assert_eq!(fresh(home).hub.enabled(ID), on, "save {n}");
            }
        });
        s.spawn(move || {
            for n in 0..20 {
                let on = n % 2 == 0;
                b.set_restart_after_rebuild(on).unwrap();
                assert_eq!(b.restart_after_rebuild(), on, "save {n}");
            }
        });
    });
    let after = fresh(home);
    assert!(after.hub.enabled(ID));
    assert!(!after.restart_after_rebuild());
    assert_eq!(after.dev_folders(), std::slice::from_ref(&f.out));
}

#[test]
fn a_file_that_cant_be_read_or_parsed_is_refused_and_not_written_over() {
    for (name, bad) in [
        ("unparsed", &b"not = [settings"[..]),
        ("unread", &[0xff, 0xfe, 0x00][..]),
    ] {
        let mut f = fx(name);
        std::fs::write(file(&f.home), bad).unwrap();
        assert!(f.reg.set_enabled(ID, false).is_err());
        assert!(f.reg.hub.enabled(ID));
        assert!(f.reg.set_restart_after_rebuild(false).is_err());
        assert!(f.reg.remove_dev_folder(&f.out).is_err());
        assert_eq!(f.reg.hub.dev_folders(), [f.out.clone()]);
        assert!(f.reg.add_dev_folder(&f.out).is_err());
        assert!(f.reg.hub.clone().save(&file(&f.home)).is_err());
        assert_eq!(std::fs::read(file(&f.home)).unwrap(), bad, "{name}");
    }
}

#[test]
fn a_refused_folder_removal_leaves_the_folder_listed_and_its_apps_enrolled() {
    let mut f = fx("refused-removal");
    let enrolled = f.reg.dev_folder_of(ID);
    assert!(enrolled.is_some());
    let (reg, out) = (&mut f.reg, f.out.clone());
    assert!(while_held(&f.home, || busy(reg.remove_dev_folder(&out))));
    assert_eq!(f.reg.dev_folders(), [f.out.clone()]);
    assert_eq!(f.reg.hub.dev_folders(), [f.out.clone()]);
    assert_eq!(f.reg.dev_folder_of(ID), enrolled);
    assert_eq!(fresh(&f.home).dev_folder_of(ID), enrolled);

    assert!(f.reg.remove_dev_folder(&f.out).unwrap());
    assert!(f.reg.dev_folders().is_empty());
    assert!(f.reg.hub.dev_folders().is_empty());
    assert!(f.reg.dev_folder_of(ID).is_none());
}

#[test]
fn a_folder_removed_while_another_is_added_stays_removed() {
    let mut f = fx("add-remove");
    let other = temp("add-remove-other");
    let other = other.display().to_string();
    let (home, first) = (f.home.clone(), f.out.clone());
    // Lands after the add has checked the folder and before it saves.
    f.reg.at_next_save(move || {
        let mut b = Registry::open(&home, true).unwrap();
        assert!(b.remove_dev_folder(&first).unwrap());
    });
    let added = f.reg.add_dev_folder(&other).unwrap();
    assert_eq!(f.reg.dev_folders(), std::slice::from_ref(&added));
    assert_eq!(f.reg.hub.dev_folders(), [added]);
}

#[test]
fn a_folder_added_while_the_file_is_held_is_answered_busy_and_not_listed() {
    let mut f = fx("refused-add");
    let other = temp("refused-add-other");
    let path = other.display().to_string();
    let reg = &mut f.reg;
    match while_held(&f.home, || reg.try_add_dev_folder(&path)) {
        Err(DevFolderRefusal::Failed(e)) => assert!(busy::<()>(Err(e))),
        _ => panic!("not answered busy"),
    }
    assert_eq!(f.reg.dev_folders(), [f.out.clone()]);
    assert_eq!(f.reg.hub.dev_folders(), [f.out.clone()]);
}

#[test]
fn an_allow_stands_when_the_earlier_not_now_cant_be_cleared() {
    let mut f = fx("allow");
    f.reg.decline_keyboard(ID).unwrap();
    let exe = f.reg.keyboard_exe(ID).unwrap();
    let hash = "a".repeat(64);
    let reg = &mut f.reg;
    let allowed = while_held(&f.home, || reg.allow_keyboard(ID, &exe, &hash, NOW));
    assert!(allowed.is_ok(), "{allowed:?}");
    assert!(matches!(
        f.reg.keyboard_state(ID),
        KeyboardState::Granted { .. }
    ));
    // The marker was not saved as cleared, and is not held as cleared.
    assert!(f.reg.hub.keyboard_declined(ID));
    assert!(fresh(&f.home).hub.keyboard_declined(ID));
}

#[test]
fn a_not_now_that_cant_be_saved_is_answered_and_not_held() {
    let mut f = fx("decline");
    let reg = &mut f.reg;
    assert!(while_held(&f.home, || busy(reg.decline_keyboard(ID))));
    assert!(!f.reg.hub.keyboard_declined(ID));
    assert!(!fresh(&f.home).hub.keyboard_declined(ID));
}
