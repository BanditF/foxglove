// SPDX-License-Identifier: MIT
//! Every save of the list is a read, change and write under `inventory.lock` (#1553): a writer
//! opened earlier changes only what it meant to. Window-free; the "install" is a fake exe.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use hideout_contract::ErrorId;
use hideout_registry::inventory::Inventory;
use hideout_registry::{Failure, Registry};

const NOW: &str = "2026-11-30T12:00:00Z";
const ID: &str = "vulpes";
/// An app added from a sideload folder: such an id has two labels.
const SERVICE_ID: &str = "example.service";

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("hideout-list-save-tests")
        .join(format!("{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// (hub home, manifest folder) of an adopted app that asks for two permissions.
fn app(name: &str) -> (PathBuf, PathBuf) {
    let install = temp(&format!("{name}-install"));
    std::fs::write(install.join("hub.exe"), b"not a real exe").unwrap();
    let exe = install
        .join("hub.exe")
        .display()
        .to_string()
        .replace('\\', "/");
    let folder = temp(&format!("{name}-manifest"));
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Example AI\"\nversion = \"0.4.0\"\nkind = \"adopted\"\n\
             family = \"arete\"\nhub = \"1.0\"\nrun = ['{exe}']\napi = {{ arete = \"1.0\" }}\n\
             permissions = [\"hub.notify\", \"ui.window\"]\n"
        ),
    )
    .unwrap();
    (temp(&format!("{name}-home")), folder)
}

fn register(reg: &mut Registry, folder: &Path) -> Result<(), Failure> {
    reg.register_adopted(folder, NOW, &|_, _| Ok(())).map(drop)
}

fn allow_both(reg: &mut Registry) {
    let list = reg.permission_list(ID).unwrap();
    let all: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
    reg.approve_listed(ID, list.code(), &all, &[], NOW, "dialog", false)
        .unwrap();
}

fn on_disk(home: &Path) -> Inventory {
    Inventory::load(&home.join("inventory.json")).unwrap()
}

fn busy<T: std::fmt::Debug>(r: Result<T, Failure>) -> bool {
    matches!(r, Err(Failure::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock)
}

#[test]
fn a_turned_off_permission_stays_off_when_an_earlier_registry_registers_again() {
    let (home, folder) = app("revoke");
    let mut a = Registry::open(&home, false).unwrap();
    register(&mut a, &folder).unwrap();
    allow_both(&mut a);
    // Opened while both permissions are allowed.
    let mut b = Registry::open(&home, false).unwrap();
    assert_eq!(b.inventory.modules[ID].granted.len(), 2);
    a.revoke_items(ID, Some(&["hub.notify".to_string()]))
        .unwrap();

    register(&mut b, &folder).unwrap();

    let m = &on_disk(&home).modules[ID];
    assert_eq!(m.granted, ["ui.window"]);
    assert_eq!(m.declined_permissions, ["hub.notify"]);
    assert_eq!(&b.inventory.modules[ID], m);
}

/// Runs `change` on another registry between `reg`'s checks and its next save. Answers what
/// the file held once `change` was done.
fn meanwhile(
    reg: &mut Registry,
    home: &Path,
    change: impl FnOnce(&mut Registry) + Send + 'static,
) -> Arc<Mutex<Option<Inventory>>> {
    let saved = Arc::new(Mutex::new(None));
    let (home, out) = (home.to_path_buf(), saved.clone());
    reg.at_next_save(move || {
        change(&mut Registry::open(&home, false).unwrap());
        *out.lock().unwrap() = Some(on_disk(&home));
    });
    saved
}

#[test]
fn an_answer_to_a_list_that_changes_before_it_is_saved_is_refused() {
    type Change = fn(&mut Registry);
    let turned_off: Change = |r| drop(r.revoke_items(ID, None).unwrap());
    let removed: Change = |r| r.remove(ID).unwrap();
    for (name, change) in [("stale-off", turned_off), ("stale-gone", removed)] {
        let (home, folder) = app(name);
        let mut a = Registry::open(&home, false).unwrap();
        register(&mut a, &folder).unwrap();
        allow_both(&mut a);
        let mut b = Registry::open(&home, false).unwrap();
        let shown = b.permission_list(ID).unwrap();
        let all: Vec<String> = shown.items.iter().map(|i| i.raw.clone()).collect();
        let saved = meanwhile(&mut b, &home, change);

        let answered = b.approve_listed(ID, shown.code(), &all, &[], NOW, "dialog", false);

        let saved = saved.lock().unwrap().take().expect("the save was reached");
        match answered {
            Err(Failure::Check(e)) => assert_eq!(e.id, ErrorId::PermissionListChanged),
            Err(Failure::NotInstalled(_)) => assert!(saved.modules.is_empty()),
            other => panic!("{name}: {other:?}"),
        }
        assert_eq!(on_disk(&home), saved, "{name}");
    }
}

/// An adopted app allowed and then updated in place: its binding names the earlier file.
fn updated(name: &str) -> (PathBuf, Registry) {
    let (home, folder) = app(name);
    let mut reg = Registry::open(&home, false).unwrap();
    register(&mut reg, &folder).unwrap();
    allow_both(&mut reg);
    let program = on_disk(&home).modules[ID].bound.clone().unwrap().exe_path;
    std::fs::write(program, b"the next build").unwrap();
    (home, reg)
}

fn attest(reg: &mut Registry) -> Result<(), Failure> {
    reg.attest_update(ID, "0.5.0", "updater", NOW)
}

#[test]
fn an_attestation_of_a_build_recorded_meanwhile_is_answered_ok() {
    let (home, mut reg) = updated("attest-same");
    let saved = meanwhile(&mut reg, &home, |r| attest(r).unwrap());

    attest(&mut reg).unwrap();

    let saved = saved.lock().unwrap().take().expect("the save was reached");
    assert_eq!(on_disk(&home), saved);
    assert_eq!(reg.inventory.modules[ID], saved.modules[ID]);
    assert_eq!(saved.modules[ID].bound.as_ref().unwrap().attested.len(), 1);
}

#[test]
fn an_attestation_is_refused_when_the_binding_changed_to_anything_else_meanwhile() {
    type Change = fn(&mut hideout_registry::inventory::Installed);
    let void: Change = |m| m.bound.as_mut().unwrap().void = true;
    let another_build: Change = |m| m.bound.as_mut().unwrap().exe_sha256 = "0".repeat(64);
    let another_file: Change = |m| m.bound.as_mut().unwrap().exe_path.push('x');
    let unbound: Change = |m| m.bound = None;
    // The very build, on a binding that is void.
    let void_same: Change = |m| {
        let b = m.bound.as_mut().unwrap();
        b.exe_sha256 = foxglove_plugin_trust::sha256_hex(b"the next build");
        b.void = true;
    };
    for (name, change) in [
        ("attest-void", void),
        ("attest-build", another_build),
        ("attest-file", another_file),
        ("attest-unbound", unbound),
        ("attest-void-same", void_same),
    ] {
        let (home, mut reg) = updated(name);
        let list = home.join("inventory.json");
        let saved = meanwhile(&mut reg, &home, move |_| {
            Inventory::update(&list, |inv| change(inv.modules.get_mut(ID).unwrap())).unwrap();
        });

        assert!(attest(&mut reg).is_err(), "{name}");

        let saved = saved.lock().unwrap().take().expect("the save was reached");
        assert_eq!(on_disk(&home), saved, "{name}");
    }
}

/// A folder `kind` of app is added from, with its own program, asking for two permissions.
fn source(name: &str, kind: &str) -> PathBuf {
    if kind == "adopted" {
        return app(name).1;
    }
    let folder = temp(&format!("{name}-src"));
    std::fs::write(folder.join("a.exe"), b"not a real exe").unwrap();
    let manifest = format!(
        r#"id = "{SERVICE_ID}"
name = "Example"
version = "0.4.0"
kind = "service"
family = "third-party"
hub = "1.0"
visibility = "private"
run = ['a.exe']
permissions = ["hub.notify", "ui.window"]
"#
    );
    std::fs::write(folder.join("module.toml"), manifest).unwrap();
    folder
}

fn add(
    reg: &mut Registry,
    kind: &str,
    folder: &Path,
    set_aside: &dyn Fn(&str, &str) -> Result<(), String>,
) -> Result<(), Failure> {
    if kind == "adopted" {
        reg.register_adopted(folder, NOW, set_aside).map(drop)
    } else {
        reg.install(folder, NOW, set_aside).map(drop)
    }
}

/// Adds another program under the id of an added app of `kind`, running `change` on the saved
/// list at call `at` (from 0) of the two that set the earlier secrets aside: the first comes
/// before the new addition is saved, the second before the app is. Answers what the add said,
/// the home, and the list as `change` left it.
fn add_over(
    name: &str,
    kind: &str,
    at: u32,
    change: impl Fn(&mut Inventory, &str),
) -> (Result<(), Failure>, PathBuf, Inventory) {
    let id = id_of(kind);
    let home = temp(&format!("{name}-over-home"));
    let first = source(&format!("{name}-first"), kind);
    let second = source(&format!("{name}-second"), kind);
    let mut reg = Registry::open(&home, true).unwrap();
    add(&mut reg, kind, &first, &|_, _| Ok(())).unwrap();
    let list = home.join("inventory.json");
    let calls = Cell::new(0);
    let saved = Mutex::new(None);

    let answered = add(&mut reg, kind, &second, &|_, _| {
        if calls.replace(calls.get() + 1) == at {
            let changed = Inventory::update(&list, |inv| change(inv, id)).unwrap();
            *saved.lock().unwrap() = Some(changed);
        }
        Ok(())
    });

    let saved = saved.lock().unwrap().take().expect("the call was reached");
    (answered, home, saved)
}

/// Another writer's changes that make the record another one: removed, or added again.
type Replacement = fn(&mut Inventory, &str);

fn replacements() -> [(&'static str, Replacement); 2] {
    [
        ("gone", |inv, id| drop(inv.modules.remove(id))),
        ("again", |inv, id| {
            inv.modules.get_mut(id).unwrap().addition = Some("another".into())
        }),
    ]
}

fn id_of(kind: &str) -> &'static str {
    if kind == "adopted" {
        ID
    } else {
        SERVICE_ID
    }
}

#[test]
fn a_record_replaced_before_the_new_addition_is_saved_stops_the_add() {
    for kind in ["adopted", "service"] {
        for (how, change) in replacements() {
            let name = format!("early-{kind}-{how}");
            let (answered, home, saved) = add_over(&name, kind, 0, change);
            assert!(
                matches!(answered, Err(Failure::SecretsAsideNotSaved(_))),
                "{name}: {answered:?}"
            );
            assert_eq!(on_disk(&home), saved, "{name}");
        }
    }
}

#[test]
fn a_record_replaced_before_the_app_is_saved_stops_the_add() {
    for kind in ["adopted", "service"] {
        for (how, change) in replacements() {
            let name = format!("late-{kind}-{how}");
            let (answered, home, saved) = add_over(&name, kind, 1, change);
            assert!(busy(answered), "{name}");
            assert_eq!(on_disk(&home), saved, "{name}");
        }
    }
}

#[test]
fn what_changes_on_the_record_during_an_add_is_carried_from_it_at_the_save() {
    for kind in ["adopted", "service"] {
        for at in [0, 1] {
            let name = format!("carried-{kind}-{at}");
            let (answered, home, _) = add_over(&name, kind, at, |inv, id| {
                let m = inv.modules.get_mut(id).unwrap();
                m.pending_permissions.retain(|p| p != "hub.notify");
                m.declined_permissions = vec!["hub.notify".into()];
            });
            answered.unwrap();
            let m = &on_disk(&home).modules[id_of(kind)];
            assert_eq!(m.declined_permissions, ["hub.notify"], "{name}");
            assert!(!m.granted.contains(&"hub.notify".into()), "{name}");
        }
    }
}

#[test]
fn an_app_one_registry_removed_is_not_written_back_by_another() {
    let (home, folder) = app("gone");
    let mut a = Registry::open(&home, false).unwrap();
    register(&mut a, &folder).unwrap();
    allow_both(&mut a);
    let mut b = Registry::open(&home, false).unwrap();
    a.remove(ID).unwrap();

    assert!(b.revoke_items(ID, None).is_err());
    assert!(b.stop_keeping(ID).is_err());
    assert!(on_disk(&home).modules.is_empty());
}

#[test]
fn while_the_list_is_held_a_writer_is_told_it_is_busy_and_writes_nothing() {
    let (home, folder) = app("busy");
    let mut reg = Registry::open(&home, false).unwrap();
    register(&mut reg, &folder).unwrap();
    allow_both(&mut reg);
    let before = on_disk(&home);

    let held = Inventory::hold(&home.join("inventory.json")).unwrap();
    assert!(busy(register(&mut reg, &folder)));
    assert!(busy(reg.revoke_items(ID, None)));
    assert!(busy(reg.remove(ID)));
    assert_eq!(on_disk(&home), before);
    drop(held);

    reg.revoke_items(ID, Some(&["hub.notify".to_string()]))
        .unwrap();
    assert_eq!(on_disk(&home).modules[ID].granted, ["ui.window"]);
}

#[test]
fn a_removal_is_asked_about_the_record_on_disk() {
    let (home, folder) = app("meant");
    let mut a = Registry::open(&home, false).unwrap();
    register(&mut a, &folder).unwrap();
    let mut b = Registry::open(&home, false).unwrap();
    allow_both(&mut a);

    assert!(!b
        .remove_if(ID, |m| {
            assert_eq!(m.granted.len(), 2);
            false
        })
        .unwrap());
    assert!(on_disk(&home).modules.contains_key(ID));
    assert!(b.module_dir(ID, "0.4.0").join("module.toml").is_file());
    assert!(b.remove_if(ID, |_| true).unwrap());
    assert!(on_disk(&home).modules.is_empty());
}
