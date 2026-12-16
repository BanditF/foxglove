// SPDX-License-Identifier: MIT
//! An app's addition ([`hideout_registry::inventory::Installed::addition`]): made when the app
//! is added, kept while it stays added, never seen again after a Remove. The names of its saved
//! secrets are made from it, and before another app takes the id the registry asks the caller
//! to set the earlier values aside. Window-free, in folders under the build target; no
//! credential store is touched.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use hideout_registry::{secrets_addition, Failure, NoAddition, Registry};

#[path = "../../../tests/support/scratch.rs"]
mod scratch;
use scratch::Scratch;

const NOW: &str = "2026-11-19T12:00:00Z";
const ID: &str = "example.add.one";

/// One test's folder, removed with all in it when the test ends: bind it first.
fn root(test: &str) -> Scratch {
    Scratch::new("hideout-addition-tests", test)
}

/// An empty folder `name` in the test's folder.
fn temp(root: &Path, name: &str) -> PathBuf {
    let dir = root.join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A folder an app is installed (`service`) or adopted from; the "program" is not one.
fn source(root: &Path, name: &str, kind: &str, version: &str) -> PathBuf {
    let dir = temp(root, name);
    let program = dir.join("a.exe");
    std::fs::write(&program, b"not a program").unwrap();
    let run = if kind == "adopted" {
        program.display().to_string().replace('\\', "/")
    } else {
        "a.exe".into()
    };
    std::fs::write(
        dir.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Example\"\nversion = \"{version}\"\nkind = \"{kind}\"\n\
             family = \"third-party\"\nhub = \"1.0\"\nvisibility = \"private\"\nrun = ['{run}']\n"
        ),
    )
    .unwrap();
    dir
}

fn add(reg: &mut Registry, folder: &Path, kind: &str) -> Option<String> {
    let added = if kind == "adopted" {
        reg.register_adopted(folder, NOW, &|_, _| Ok(()))
    } else {
        reg.install(folder, NOW, &|_, _| Ok(()))
    };
    added.unwrap().addition
}

/// What the saved list and the app's own copies held at one call to set values aside.
#[derive(Debug, PartialEq)]
struct Call {
    keep: String,
    record: serde_json::Value,
    copies: Vec<(String, Vec<u8>)>,
}

/// The app's record in the saved list, without its addition.
fn record(home: &Path) -> serde_json::Value {
    let Ok(text) = std::fs::read(home.join("inventory.json")) else {
        return serde_json::Value::Null;
    };
    let mut saved: serde_json::Value = serde_json::from_slice(&text).unwrap();
    let mut record = saved["modules"][ID].take();
    if let Some(r) = record.as_object_mut() {
        r.remove("addition");
    }
    record
}

/// The hub's copy of the app's file, for each version it holds.
fn copies(home: &Path) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    if let Ok(entries) = std::fs::read_dir(home.join("modules").join(ID)) {
        for e in entries.flatten() {
            let version = e.file_name().to_string_lossy().into_owned();
            if version.ends_with(".partial") {
                continue;
            }
            if let Ok(text) = std::fs::read(e.path().join("module.toml")) {
                found.push((version, text));
            }
        }
    }
    found.sort();
    found
}

/// Whether no half-made install is left.
fn no_partial(home: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(home.join("modules").join(ID)) else {
        return true;
    };
    !entries
        .flatten()
        .any(|e| e.file_name().to_string_lossy().ends_with(".partial"))
}

/// Adds from `folder`, failing the call numbered `fail` (from 1; 0 for none) to set values
/// aside: the result, and what each call saw.
fn add_noting(
    home: &Path,
    reg: &mut Registry,
    folder: &Path,
    kind: &str,
    fail: usize,
) -> (Result<Option<String>, Failure>, Vec<Call>) {
    let calls = RefCell::new(Vec::new());
    let set_aside = |id: &str, keep: &str| {
        assert_eq!(id, ID);
        let mut calls = calls.borrow_mut();
        calls.push(Call {
            keep: keep.into(),
            record: record(home),
            copies: copies(home),
        });
        if calls.len() == fail {
            Err("the store refused".to_string())
        } else {
            Ok(())
        }
    };
    let added = if kind == "adopted" {
        reg.register_adopted(folder, NOW, &set_aside)
    } else {
        reg.install(folder, NOW, &set_aside)
    };
    (added.map(|m| m.addition), calls.into_inner())
}

/// An add that sets the earlier values aside: two calls, each keeping only the new addition,
/// and at neither does the list or the app's copy name the new app yet.
fn sets_aside(
    home: &Path,
    reg: &mut Registry,
    folder: &Path,
    kind: &str,
    case: &str,
) -> Option<String> {
    let before = (record(home), copies(home));
    let (added, calls) = add_noting(home, reg, folder, kind, 0);
    let added = added.unwrap();
    assert_eq!(calls.len(), 2, "{kind}: {case}");
    for c in calls {
        assert_eq!(Some(&c.keep), added.as_ref(), "{kind}: {case}");
        assert_eq!((c.record, c.copies), before, "{kind}: {case}");
    }
    added
}

/// An add of the same app: no call.
fn keeps(home: &Path, reg: &mut Registry, folder: &Path, kind: &str, case: &str) -> Option<String> {
    let (added, calls) = add_noting(home, reg, folder, kind, 0);
    assert_eq!(calls, [], "{kind}: {case}");
    added.unwrap()
}

/// Takes the addition out of the saved record, as an earlier Hideout wrote it.
fn forget_addition(home: &Path) {
    let file = home.join("inventory.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let record = saved["modules"][ID].as_object_mut().unwrap();
    assert!(record.remove("addition").is_some());
    std::fs::write(&file, saved.to_string()).unwrap();
}

/// Writes an adopted app's file into `folder`: `program` started with `args`. The program is
/// made when it isn't there.
fn adopted_file(folder: &Path, program: &Path, args: &[&str], version: &str) {
    std::fs::create_dir_all(folder).unwrap();
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    if !program.exists() {
        std::fs::write(program, b"not a program").unwrap();
    }
    let mut run = format!("'{}'", program.display().to_string().replace('\\', "/"));
    for a in args {
        run.push_str(&format!(", '{a}'"));
    }
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Example\"\nversion = \"{version}\"\nkind = \"adopted\"\n\
             family = \"third-party\"\nhub = \"1.0\"\nvisibility = \"private\"\nrun = [{run}]\n\
             permissions = [\"hub.notify\"]\n"
        ),
    )
    .unwrap();
}

/// A new addition: one none of `before` is.
fn assert_new(addition: &Option<String>, before: &[&Option<String>], case: &str) {
    assert!(
        addition.is_some() && !before.contains(&addition),
        "{case}: {addition:?} {before:?}"
    );
}

/// Both routes that add an app, through a first add, an update, a repair (the same version
/// again), turning it off and on, a reopen, a Remove and an add after it.
/// Sets or clears the read-only attribute of `path`: a save can't replace a read-only list.
fn read_only(path: &std::path::Path, on: bool) {
    let mut perm = std::fs::metadata(path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(on);
    std::fs::set_permissions(path, perm).unwrap();
}

#[test]
fn an_addition_stays_over_updates_and_is_new_after_a_remove() {
    let base = root("updates");
    for kind in ["service", "adopted"] {
        let home = temp(&base, &format!("{kind}-home"));
        // One source folder: the same app each time.
        let app = |version| source(&base, &format!("{kind}-app"), kind, version);
        let mut reg = Registry::open(&home, true).unwrap();

        let first = add(&mut reg, &app("0.1.0"), kind);
        assert!(first.is_some(), "{kind}");
        assert_eq!(secrets_addition(&home, ID).unwrap(), first, "{kind}");

        assert_eq!(add(&mut reg, &app("0.2.0"), kind), first, "{kind}: update");
        assert_eq!(add(&mut reg, &app("0.2.0"), kind), first, "{kind}: repair");
        reg.set_enabled(ID, false).unwrap();
        reg.set_enabled(ID, true).unwrap();
        let mut reg = Registry::open(&home, true).unwrap();
        assert_eq!(secrets_addition(&home, ID).unwrap(), first, "{kind}");
        assert_eq!(add(&mut reg, &app("0.1.0"), kind), first, "{kind}: go back");

        reg.remove(ID).unwrap();
        assert_eq!(
            secrets_addition(&home, ID),
            Err(NoAddition::NotListed),
            "{kind}: removed"
        );
        let second = add(&mut reg, &app("0.1.0"), kind);
        assert_new(&second, &[&first], kind);
        assert_eq!(secrets_addition(&home, ID).unwrap(), second, "{kind}");
    }
}

/// An app added before additions were recorded keeps none, so its names stay the old ones.
#[test]
fn an_app_added_before_keeps_no_addition_over_an_update() {
    let base = root("added-before");
    for kind in ["service", "adopted"] {
        let home = temp(&base, &format!("{kind}-old-home"));
        let app = |version| source(&base, &format!("{kind}-old-app"), kind, version);
        add(
            &mut Registry::open(&home, true).unwrap(),
            &app("0.1.0"),
            kind,
        );
        forget_addition(&home);
        let file = home.join("inventory.json");

        let mut reg = Registry::open(&home, true).unwrap();
        assert_eq!(add(&mut reg, &app("0.2.0"), kind), None, "{kind}");
        assert_eq!(secrets_addition(&home, ID).unwrap(), None, "{kind}");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("\"addition\""), "{text}");
    }
}

/// Adding over an app that is still added, from another folder or over an adopted one, is a new
/// addition; adding the same again keeps it.
#[test]
fn an_app_from_another_source_starts_a_new_addition() {
    let base = root("origin");
    let home = temp(&base, "origin-home");
    let one = source(&base, "origin-one", "service", "0.1.0");
    let other = source(&base, "origin-other", "service", "0.1.0");
    let adopted = source(&base, "origin-adopted", "adopted", "0.1.0");
    let mut reg = Registry::open(&home, true).unwrap();
    let first = add(&mut reg, &one, "service");
    let moved = add(&mut reg, &other, "service");
    assert_new(&moved, &[&first], "another folder");
    assert_eq!(add(&mut reg, &other, "service"), moved, "repair");
    let back = add(&mut reg, &one, "service");
    assert_new(&back, &[&first, &moved], "the first folder again");
    // Registering as adopted over an installed app is refused: its addition stays.
    assert!(reg.register_adopted(&adopted, NOW, &|_, _| Ok(())).is_err());
    assert_eq!(secrets_addition(&home, ID).unwrap(), back);
    // Installing over an adopted app is another source.
    reg.remove(ID).unwrap();
    let taken = add(&mut reg, &adopted, "adopted");
    let over = add(&mut reg, &one, "service");
    assert_new(
        &over,
        &[&first, &moved, &back, &taken],
        "over an adopted app",
    );
    assert_eq!(secrets_addition(&home, ID).unwrap(), over);
}

/// Registering over an adopted app that is still added keeps its addition for the same program
/// with the same arguments only.
#[test]
fn an_adopted_app_keeps_its_addition_for_the_same_program_only() {
    let base = root("program");
    let home = temp(&base, "program-home");
    let folder = temp(&base, "program-file");
    let apps = temp(&base, "program-apps");
    let one = apps.join("one").join("a.exe");
    let other = apps.join("other").join("a.exe");
    let mut reg = Registry::open(&home, true).unwrap();
    let register = |reg: &mut Registry, program: &Path, args: &[&str], version: &str| {
        adopted_file(&folder, program, args, version);
        add(reg, &folder, "adopted")
    };
    let first = register(&mut reg, &one, &["--serve"], "0.1.0");
    // An update: new bytes at the same path, a new version.
    std::fs::write(&one, b"a newer build").unwrap();
    assert_eq!(register(&mut reg, &one, &["--serve"], "0.2.0"), first);

    let args = register(&mut reg, &one, &["--other"], "0.2.0");
    assert_new(&args, &[&first], "other arguments");
    assert_eq!(register(&mut reg, &one, &["--other"], "0.2.0"), args);
    let moved = register(&mut reg, &other, &["--other"], "0.2.0");
    assert_new(&moved, &[&first, &args], "another program");
    let back = register(&mut reg, &one, &["--serve"], "0.1.0");
    assert_new(&back, &[&first, &args, &moved], "the first program again");
    assert_eq!(secrets_addition(&home, ID).unwrap(), back);

    // With the earlier file gone and nothing allowed, what it ran is not known.
    std::fs::remove_file(reg.module_dir(ID, "0.1.0").join("module.toml")).unwrap();
    let unknown = register(&mut reg, &one, &["--serve"], "0.1.0");
    assert_new(&unknown, &[&back], "unknown");
}

/// What must hold: a registration that fails part way, tried again, never lets another program
/// keep the earlier app's addition.
#[test]
fn a_failed_registration_never_hands_the_addition_to_another_program() {
    let base = root("unsaved");
    let home = temp(&base, "unsaved-home");
    let folder = temp(&base, "unsaved-file");
    let apps = temp(&base, "unsaved-apps");
    let one = apps.join("one").join("a.exe");
    let other = apps.join("other").join("a.exe");
    let register = |program: &Path, version: &str| {
        adopted_file(&folder, program, &[], version);
        let mut reg = Registry::open(&home, true).unwrap();
        reg.register_adopted(&folder, NOW, &|_, _| Ok(()))
            .map(|m| m.addition)
    };
    let saved = || secrets_addition(&home, ID).unwrap();

    // The list can't be saved (it is written through this name): nothing changes.
    let first = register(&one, "0.1.0").unwrap();
    let blocked = home.join("inventory.json");
    read_only(&blocked, true);
    assert!(register(&other, "0.1.0").is_err());
    assert_eq!(saved(), first);
    read_only(&blocked, false);
    let second = register(&other, "0.1.0").unwrap();
    assert_new(&second, &[&first], "after a failed save");

    // The record's copy of the file can't be written: the list already holds a new addition.
    let blocked = home.join("modules").join(ID).join("0.2.0");
    std::fs::write(&blocked, b"in the way").unwrap();
    assert!(register(&one, "0.2.0").is_err());
    assert_new(&saved(), &[&first, &second], "after a failed copy");
}

/// A rebuild at another path inside the dev folder the app is enrolled in is the same app; a
/// program outside it is not.
#[test]
fn a_dev_folder_rebuild_keeps_the_addition_and_a_program_outside_does_not() {
    for inside in [true, false] {
        let base = Scratch::new("hideout-addition-tests", &format!("dev-{inside}"));
        let (home, folder, out) = (base.join("home"), base.join("file"), base.join("out"));
        std::fs::create_dir_all(&home).unwrap();
        adopted_file(&folder, &out.join("a.exe"), &[], "0.1.0");
        let mut reg = Registry::open(&home, true).unwrap();
        let first = add(&mut reg, &folder, "adopted");
        reg.add_dev_folder(&out.display().to_string()).unwrap();
        let list = reg.permission_list(ID).unwrap();
        let all: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
        reg.approve_listed(ID, list.code(), &all, &[], NOW, "dialog", false)
            .unwrap();
        assert!(reg.dev_folder_of(ID).is_some());

        let next: &Path = if inside { &out } else { &base };
        adopted_file(&folder, &next.join("next").join("a.exe"), &[], "0.1.0");
        if inside {
            let second = keeps(&home, &mut reg, &folder, "adopted", "a dev rebuild");
            assert_eq!(second, first);
        } else {
            let case = "outside the dev folder";
            let second = sets_aside(&home, &mut reg, &folder, "adopted", case);
            assert_new(&second, &[&first], case);
        }
    }
}

/// What must hold: earlier values are set aside before every add except one of the same app.
#[test]
fn earlier_values_are_set_aside_unless_the_same_app_is_added_again() {
    let base = root("aside");
    // An installed app: its source folder says which it is.
    let home = temp(&base, "aside-service-home");
    let one = |version| source(&base, "aside-service-one", "service", version);
    let mut reg = Registry::open(&home, true).unwrap();
    let s = "service";
    sets_aside(&home, &mut reg, &one("0.1.0"), s, "first add");
    keeps(&home, &mut reg, &one("0.2.0"), s, "update");
    keeps(&home, &mut reg, &one("0.2.0"), s, "repair");
    let other = source(&base, "aside-service-other", s, "0.2.0");
    sets_aside(&home, &mut reg, &other, s, "another folder");
    reg.remove(ID).unwrap();
    sets_aside(&home, &mut reg, &other, s, "after a Remove");
    forget_addition(&home);
    let mut reg = Registry::open(&home, true).unwrap();
    assert_eq!(keeps(&home, &mut reg, &other, s, "no addition"), None);
    reg.remove(ID).unwrap();
    let adopted = source(&base, "aside-service-adopted", "adopted", "0.1.0");
    sets_aside(&home, &mut reg, &adopted, "adopted", "adopted");
    sets_aside(&home, &mut reg, &one("0.1.0"), s, "over an adopted app");

    // An adopted app: its program and arguments say which it is.
    let home = temp(&base, "aside-adopted-home");
    let folder = temp(&base, "aside-adopted-file");
    let apps = temp(&base, "aside-adopted-apps");
    let one = apps.join("one").join("a.exe");
    let other = apps.join("other").join("a.exe");
    let mut reg = Registry::open(&home, true).unwrap();
    let file = |program: &Path, args: &[&str], version: &str| {
        adopted_file(&folder, program, args, version);
        folder.as_path()
    };
    let a = "adopted";
    sets_aside(&home, &mut reg, file(&one, &[], "0.1.0"), a, "first add");
    std::fs::write(&one, b"a newer build").unwrap();
    keeps(&home, &mut reg, file(&one, &[], "0.2.0"), a, "new bytes");
    let args = file(&one, &["--other"], "0.2.0");
    sets_aside(&home, &mut reg, args, a, "other arguments");
    let moved = file(&other, &["--other"], "0.2.0");
    sets_aside(&home, &mut reg, moved, a, "another program");
    reg.remove(ID).unwrap();
    let again = file(&other, &["--other"], "0.2.0");
    sets_aside(&home, &mut reg, again, a, "after a Remove");
    forget_addition(&home);
    let mut reg = Registry::open(&home, true).unwrap();
    let same = file(&other, &["--other"], "0.2.0");
    assert_eq!(keeps(&home, &mut reg, same, a, "no addition"), None);
    std::fs::remove_file(reg.module_dir(ID, "0.2.0").join("module.toml")).unwrap();
    let unknown = file(&other, &["--other"], "0.2.0");
    sets_aside(&home, &mut reg, unknown, a, "nothing to compare");
}

/// What must hold: when the first call fails, nothing the hub saved has changed and the app is
/// not added.
#[test]
fn a_failed_first_call_leaves_the_list_and_the_apps_copy_as_they_were() {
    let base = root("first-call");
    for kind in ["service", "adopted"] {
        let home = temp(&base, &format!("{kind}-first-home"));
        let one = source(&base, &format!("{kind}-first-one"), kind, "0.1.0");
        let other = source(&base, &format!("{kind}-first-other"), kind, "0.1.0");
        let mut reg = Registry::open(&home, true).unwrap();
        for (folder, case) in [(&one, "first add"), (&other, "another app")] {
            let list = std::fs::read(home.join("inventory.json")).ok();
            let before = copies(&home);
            let (added, calls) = add_noting(&home, &mut reg, folder, kind, 1);
            assert!(
                matches!(added, Err(Failure::SecretsNotSetAside(ref id)) if id == ID),
                "{kind}: {case}: {added:?}"
            );
            assert_eq!(calls.len(), 1, "{kind}: {case}");
            assert_eq!(std::fs::read(home.join("inventory.json")).ok(), list);
            assert_eq!(copies(&home), before, "{kind}: {case}");
            assert!(no_partial(&home), "{kind}: {case}");
            sets_aside(&home, &mut reg, folder, kind, case);
        }
    }
}

/// What must hold: when the second call fails, the app is not added, the earlier app's copy
/// stays, its record already holds the new addition, and the next try calls again.
#[test]
fn a_failed_second_call_adds_nothing_and_the_next_try_calls_again() {
    let base = root("second-call");
    for kind in ["service", "adopted"] {
        let home = temp(&base, &format!("{kind}-second-home"));
        let one = source(&base, &format!("{kind}-second-one"), kind, "0.1.0");
        let other = source(&base, &format!("{kind}-second-other"), kind, "0.1.0");
        let mut reg = Registry::open(&home, true).unwrap();
        for (folder, case) in [(&one, "first add"), (&other, "another app")] {
            let listed = secrets_addition(&home, ID) != Err(NoAddition::NotListed);
            let before = (record(&home), copies(&home));
            let (added, calls) = add_noting(&home, &mut reg, folder, kind, 2);
            assert!(
                matches!(added, Err(Failure::SecretsNotSetAside(ref id)) if id == ID),
                "{kind}: {case}: {added:?}"
            );
            assert_eq!(calls.len(), 2, "{kind}: {case}");
            assert_eq!((record(&home), copies(&home)), before, "{kind}: {case}");
            let want = if listed {
                Ok(Some(calls[1].keep.clone()))
            } else {
                Err(NoAddition::NotListed)
            };
            assert_eq!(secrets_addition(&home, ID), want, "{kind}: {case}");
            assert!(no_partial(&home), "{kind}: {case}");
            let next = sets_aside(&home, &mut reg, folder, kind, case);
            assert_ne!(next.as_ref(), Some(&calls[1].keep), "{kind}: {case}");
        }
    }
}

/// What must hold: when the list can't be saved between the two calls, the app is not added,
/// the saved list and the earlier app's copy stay, the failure says the values were set aside,
/// and the next try calls again.
#[test]
fn a_list_not_saved_between_the_calls_adds_nothing_and_says_so() {
    let base = root("between");
    for kind in ["service", "adopted"] {
        let home = temp(&base, &format!("{kind}-between-home"));
        let one = source(&base, &format!("{kind}-between-one"), kind, "0.1.0");
        let other = source(&base, &format!("{kind}-between-other"), kind, "0.1.0");
        let mut reg = Registry::open(&home, true).unwrap();
        add(&mut reg, &one, kind);
        let list = std::fs::read(home.join("inventory.json")).unwrap();
        let before = copies(&home);
        // A list that is read only, so that the save fails.
        let in_the_way = home.join("inventory.json");
        let calls = std::cell::Cell::new(0);
        let aside = |_: &str, _: &str| {
            calls.set(calls.get() + 1);
            read_only(&in_the_way, true);
            Ok(())
        };
        let added = if kind == "adopted" {
            reg.register_adopted(&other, NOW, &aside)
        } else {
            reg.install(&other, NOW, &aside)
        };
        assert!(
            matches!(added, Err(Failure::SecretsAsideNotSaved(ref id)) if id == ID),
            "{kind}: {added:?}"
        );
        assert_eq!(calls.get(), 1, "{kind}");
        assert_eq!(std::fs::read(home.join("inventory.json")).unwrap(), list);
        assert_eq!(copies(&home), before, "{kind}");
        assert!(no_partial(&home), "{kind}");
        read_only(&in_the_way, false);
        let mut reg = Registry::open(&home, true).unwrap();
        sets_aside(&home, &mut reg, &other, kind, "after the failed save");
    }
}

#[test]
fn a_list_that_cannot_be_read_answers_for_no_app() {
    let base = root("broken");
    let home = temp(&base, "broken-home");
    std::fs::write(home.join("inventory.json"), b"{ not json").unwrap();
    assert!(matches!(
        secrets_addition(&home, ID),
        Err(NoAddition::ListNotRead(_))
    ));
}

/// A lab module is in memory only: in a lab hub its folder is what adds it.
#[cfg(feature = "lab-switches")]
#[test]
fn a_lab_module_has_no_addition_in_its_lab_hub() {
    let base = root("lab");
    let home = temp(&base, "lab-home");
    std::fs::create_dir_all(home.join(hideout_registry::lab::LAB_MODULES_DIR).join(ID)).unwrap();
    assert!(secrets_addition(&home, ID).is_err(), "not a lab hub");
    // This test alone reads or sets these in this program.
    std::env::set_var("HIDEOUT_LAB", "1");
    std::env::set_var("HIDEOUT_CONFIG_DIR", &home);
    assert_eq!(secrets_addition(&home, ID), Ok(None));
    assert!(secrets_addition(&home, "example.add.absent").is_err());
}
