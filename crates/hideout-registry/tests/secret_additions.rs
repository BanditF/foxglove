// SPDX-License-Identifier: MIT
//! An app's addition ([`hideout_registry::inventory::Installed::addition`]): made when the app
//! is added, kept while it stays added, never seen again after a Remove. The names of its saved
//! secrets are made from it. Window-free, in temp folders; no credential store is touched.

use std::path::{Path, PathBuf};

use hideout_registry::{secrets_addition, NoAddition, Registry};

const NOW: &str = "2026-11-19T12:00:00Z";
const ID: &str = "example.add.one";

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("hideout-addition-tests")
        .join(format!("{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A folder an app is installed (`service`) or adopted from; the "program" is not one.
fn source(name: &str, kind: &str, version: &str) -> PathBuf {
    let dir = temp(name);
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
        reg.register_adopted(folder, NOW)
    } else {
        reg.install(folder, NOW)
    };
    added.unwrap().addition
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
#[test]
fn an_addition_stays_over_updates_and_is_new_after_a_remove() {
    for kind in ["service", "adopted"] {
        let home = temp(&format!("{kind}-home"));
        // One source folder: the same app each time.
        let app = |version| source(&format!("{kind}-app"), kind, version);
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
    for kind in ["service", "adopted"] {
        let home = temp(&format!("{kind}-old-home"));
        let app = |version| source(&format!("{kind}-old-app"), kind, version);
        add(
            &mut Registry::open(&home, true).unwrap(),
            &app("0.1.0"),
            kind,
        );
        // The record as an earlier Hideout wrote it.
        let file = home.join("inventory.json");
        let mut saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let record = saved["modules"][ID].as_object_mut().unwrap();
        assert!(record.remove("addition").is_some());
        std::fs::write(&file, saved.to_string()).unwrap();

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
    let home = temp("origin-home");
    let one = source("origin-one", "service", "0.1.0");
    let other = source("origin-other", "service", "0.1.0");
    let adopted = source("origin-adopted", "adopted", "0.1.0");
    let mut reg = Registry::open(&home, true).unwrap();
    let first = add(&mut reg, &one, "service");
    let moved = add(&mut reg, &other, "service");
    assert_new(&moved, &[&first], "another folder");
    assert_eq!(add(&mut reg, &other, "service"), moved, "repair");
    let back = add(&mut reg, &one, "service");
    assert_new(&back, &[&first, &moved], "the first folder again");
    // Registering as adopted over an installed app is refused: its addition stays.
    assert!(reg.register_adopted(&adopted, NOW).is_err());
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
    let home = temp("program-home");
    let folder = temp("program-file");
    let apps = temp("program-apps");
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
    let home = temp("unsaved-home");
    let folder = temp("unsaved-file");
    let apps = temp("unsaved-apps");
    let one = apps.join("one").join("a.exe");
    let other = apps.join("other").join("a.exe");
    let register = |program: &Path, version: &str| {
        adopted_file(&folder, program, &[], version);
        let mut reg = Registry::open(&home, true).unwrap();
        reg.register_adopted(&folder, NOW).map(|m| m.addition)
    };
    let saved = || secrets_addition(&home, ID).unwrap();

    // The list can't be saved (it is written through this name): nothing changes.
    let first = register(&one, "0.1.0").unwrap();
    let blocked = home.join("inventory.json.tmp");
    std::fs::create_dir(&blocked).unwrap();
    assert!(register(&other, "0.1.0").is_err());
    assert_eq!(saved(), first);
    std::fs::remove_dir(&blocked).unwrap();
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
        // Not %TEMP%: a dev folder must not be writable by other accounts.
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join("hideout-addition-tests")
            .join(format!("{}-dev-{inside}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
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

        let next = if inside { &out } else { &base };
        adopted_file(&folder, &next.join("next").join("a.exe"), &[], "0.1.0");
        let second = add(&mut reg, &folder, "adopted");
        if inside {
            assert_eq!(second, first);
        } else {
            assert_new(&second, &[&first], "outside the dev folder");
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[test]
fn a_list_that_cannot_be_read_answers_for_no_app() {
    let home = temp("broken-home");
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
    let home = temp("lab-home");
    std::fs::create_dir_all(home.join(hideout_registry::lab::LAB_MODULES_DIR).join(ID)).unwrap();
    assert!(secrets_addition(&home, ID).is_err(), "not a lab hub");
    // This test alone reads or sets these in this program.
    std::env::set_var("HIDEOUT_LAB", "1");
    std::env::set_var("HIDEOUT_CONFIG_DIR", &home);
    assert_eq!(secrets_addition(&home, ID), Ok(None));
    assert!(secrets_addition(&home, "example.add.absent").is_err());
}
