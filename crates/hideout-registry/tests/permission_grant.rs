// SPDX-License-Identifier: MIT
//! The permission grant bound to the list that was shown (#1178): TOCTOU, narrowing, void on a
//! program change, and the `foxglove` lines.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::path::{Path, PathBuf};

use hideout_registry::permission::{describe, held_on_change, Group, ItemState};
use hideout_registry::{Failure, Registry};

const NOW: &str = "2026-11-13T12:00:00Z";
const ID: &str = "vulpes";

fn temp(name: &str) -> PathBuf {
    let dir = crate::scratch::temp_dir()
        .join("hideout-permission-tests")
        .join(format!("{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn manifest_for(id: &str, exe: &Path, perms: &[&str]) -> String {
    let exe = exe.display().to_string().replace('\\', "/");
    let perms: Vec<String> = perms.iter().map(|p| format!("\"{p}\"")).collect();
    format!(
        "id = \"{id}\"\nname = \"Example\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
         family = \"arete\"\nhub = \"1.0\"\nrun = [\"{exe}\"]\napi = {{ arete = \"1.0\" }}\n\
         permissions = [{}]\n",
        perms.join(", ")
    )
}

fn manifest(exe: &Path, perms: &[&str]) -> String {
    manifest_for(ID, exe, perms)
}

struct Fx {
    home: PathBuf,
    exe: PathBuf,
    folder: PathBuf,
    reg: Registry,
}

fn fx(name: &str, perms: &[&str]) -> Fx {
    let install = temp(&format!("{name}-install"));
    let exe = install.join("hub.exe");
    std::fs::write(&exe, b"program v1").unwrap();
    let folder = temp(&format!("{name}-manifest"));
    std::fs::write(folder.join("module.toml"), manifest(&exe, perms)).unwrap();
    let home = temp(&format!("{name}-home"));
    let mut reg = Registry::open(&home, true).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    Fx {
        home,
        exe,
        folder,
        reg,
    }
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn id_of<T: std::fmt::Debug>(r: Result<T, Failure>) -> String {
    match r {
        Ok(v) => format!("ok {v:?}"),
        Err(f) => f.id().map_or_else(|| f.to_string(), String::from),
    }
}

#[test]
fn allow_grants_only_the_listed_chosen_items_and_binds_the_program() {
    let mut f = fx("allow", &["hub.notify", "ui.window", "provide:a.read"]);
    let list = f.reg.permission_list(ID).unwrap();
    assert_eq!(list.items.len(), 3);
    assert_eq!(list.code().len(), 16);
    // Nothing is granted by asking.
    assert!(f.reg.inventory.modules[ID].granted.is_empty());
    let out = f
        .reg
        .approve_listed(
            ID,
            list.code(),
            &strs(&["hub.notify", "provide:a.read"]),
            &strs(&["ui.window"]),
            NOW,
            "dialog",
            false,
        )
        .unwrap();
    assert_eq!(out.granted, ["hub.notify", "provide:a.read"]);
    let m = &f.reg.inventory.modules[ID];
    assert_eq!(m.granted, ["hub.notify", "provide:a.read"]);
    assert!(m.pending_permissions.is_empty());
    assert_eq!(m.declined_permissions, ["ui.window"]);
    let b = m.bound.as_ref().unwrap();
    assert_eq!(b.by, "dialog");
    assert_eq!(b.list_hash, list.list_hash);
    assert_eq!(b.exe_sha256.len(), 64);
    // It survives a reopen.
    let again = Registry::open(&f.home, true).unwrap();
    assert_eq!(again.inventory.modules[ID], f.reg.inventory.modules[ID]);
}

#[test]
fn a_list_that_changed_after_it_was_shown_is_refused_and_writes_nothing() {
    let mut f = fx("toctou", &["hub.notify"]);
    let shown = f.reg.permission_list(ID).unwrap();
    // Another process re-adopts with a bigger manifest after the dialog opened.
    std::fs::write(
        f.folder.join("module.toml"),
        manifest(&f.exe, &["hub.notify", "ui.window"]),
    )
    .unwrap();
    let mut other = Registry::open(&f.home, true).unwrap();
    other
        .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
        .unwrap();
    let before = std::fs::read(f.home.join("inventory.json")).unwrap();
    let r = f.reg.approve_listed(
        ID,
        shown.code(),
        &strs(&["hub.notify"]),
        &[],
        NOW,
        "dialog",
        false,
    );
    assert_eq!(id_of(r), "permission.list_changed");
    assert_eq!(
        std::fs::read(f.home.join("inventory.json")).unwrap(),
        before
    );
    assert!(f.reg.inventory.modules[ID].granted.is_empty());
    // Also the program: swapped after the dialog opened.
    let shown = f.reg.permission_list(ID).unwrap();
    std::fs::write(&f.exe, b"program swapped").unwrap();
    let r = f.reg.approve_listed(
        ID,
        shown.code(),
        &strs(&["hub.notify"]),
        &[],
        NOW,
        "cli",
        false,
    );
    assert_eq!(id_of(r), "permission.list_changed");
    // A made-up code, a short one and an empty one are refused too.
    let now = f.reg.permission_list(ID).unwrap();
    for bad in ["", "abc", "0000000000000000"] {
        let r = f
            .reg
            .approve_listed(ID, bad, &strs(&["hub.notify"]), &[], NOW, "cli", false);
        assert_eq!(id_of(r), "permission.list_changed", "{bad:?}");
    }
    // The full 64 digits, in upper case, are accepted.
    let ok = f.reg.approve_listed(
        ID,
        &now.list_hash.to_uppercase(),
        &strs(&["hub.notify"]),
        &[],
        NOW,
        "cli",
        false,
    );
    assert!(ok.is_ok(), "{ok:?}");
}

#[test]
fn chosen_items_must_be_in_the_shown_list_and_disjoint_from_declined() {
    let mut f = fx("subset", &["hub.notify"]);
    let list = f.reg.permission_list(ID).unwrap();
    let r = f.reg.approve_listed(
        ID,
        list.code(),
        &strs(&["hub.notify", "ui.window"]),
        &[],
        NOW,
        "cli",
        false,
    );
    assert!(matches!(r, Err(Failure::Io(_))), "{r:?}");
    let r = f.reg.approve_listed(
        ID,
        list.code(),
        &strs(&["hub.notify"]),
        &strs(&["hub.notify"]),
        NOW,
        "cli",
        false,
    );
    assert!(matches!(r, Err(Failure::Io(_))), "{r:?}");
    assert!(f.reg.inventory.modules[ID].granted.is_empty());
}

#[test]
fn items_in_neither_set_stay_pending_and_never_items_are_refused() {
    let mut f = fx("partial", &["hub.notify", "ui.window", "modules.manage"]);
    let list = f.reg.permission_list(ID).unwrap();
    let never = list
        .items
        .iter()
        .find(|i| i.raw == "modules.manage")
        .unwrap();
    assert_eq!(never.state, ItemState::Never);
    assert_eq!(never.group, Group::CantBeAllowed);
    assert_eq!(
        never.reason,
        Some("Hideout never allows this for this app, so there is nothing to choose.")
    );
    let out = f
        .reg
        .approve_listed(
            ID,
            list.code(),
            &strs(&["modules.manage", "hub.notify"]),
            &[],
            NOW,
            "cli",
            false,
        )
        .unwrap();
    assert_eq!(out.granted, ["hub.notify"]);
    assert_eq!(out.refused.len(), 1);
    assert_eq!(out.refused[0].1.id(), "permission.never");
    let m = &f.reg.inventory.modules[ID];
    assert_eq!(m.pending_permissions, ["ui.window"]);
    assert_eq!(m.declined_permissions, ["modules.manage"]);
}

/// #1586: no caller's Allow records a secret reference allowed. It is declined, not refused; one
/// saved as allowed before stays.
#[test]
fn a_secret_reference_is_never_recorded_allowed() {
    const REF: &str = "secrets.ref:vault";
    for by in ["cli", "dialog"] {
        let name = format!("secret-ref-{by}");
        let mut f = fx(&name, &["hub.notify", REF, "ui.window"]);
        let code = f.reg.permission_list(ID).unwrap().code().to_string();
        let chosen = strs(&[REF, "hub.notify"]);
        let out = f
            .reg
            .approve_listed(ID, &code, &chosen, &[], NOW, by, false)
            .unwrap();
        assert_eq!(out.granted, ["hub.notify"], "{by}");
        assert_eq!(out.declined, [REF], "{by}");
        assert!(out.refused.is_empty(), "{by}: {:?}", out.refused);
        let m = &f.reg.inventory.modules[ID];
        assert_eq!(m.granted, ["hub.notify"], "{by}");
        assert_eq!(m.declined_permissions, [REF], "{by}");
        assert_eq!(m.pending_permissions, ["ui.window"], "{by}");

        // Saved as allowed by an earlier build.
        let m = f.reg.inventory.modules.get_mut(ID).unwrap();
        m.declined_permissions.clear();
        m.granted = strs(&["hub.notify", REF]);
        f.reg
            .inventory
            .save(&f.home.join("inventory.json"))
            .unwrap();
        let code = f.reg.permission_list(ID).unwrap().code().to_string();
        f.reg
            .approve_listed(ID, &code, &strs(&["ui.window"]), &[], NOW, by, false)
            .unwrap();
        let m = &f.reg.inventory.modules[ID];
        assert_eq!(m.granted, ["hub.notify", REF, "ui.window"], "{by}");
        let left = f.reg.revoke_items(ID, None).unwrap();
        assert_eq!(left, [REF, "ui.window"], "{by}");
    }
}

#[test]
fn after_a_grant_the_registry_only_narrows() {
    let mut f = fx("narrow", &["hub.notify", "ui.window"]);
    let list = f.reg.permission_list(ID).unwrap();
    f.reg
        .approve_listed(
            ID,
            list.code(),
            &strs(&["hub.notify", "ui.window"]),
            &[],
            NOW,
            "dialog",
            false,
        )
        .unwrap();
    let left = f.reg.revoke_items(ID, Some(&strs(&["ui.window"]))).unwrap();
    assert_eq!(left, ["hub.notify"]);
    // An item that is not allowed can't be "turned off", and revoke never grants.
    assert!(f.reg.revoke_items(ID, Some(&strs(&["ui.window"]))).is_err());
    assert!(f.reg.revoke_items(ID, Some(&strs(&["x.y"]))).is_err());
    assert_eq!(f.reg.inventory.modules[ID].granted, ["hub.notify"]);
    // The off item is in the list again; only an Allow with the list's code grants it.
    let list = f.reg.permission_list(ID).unwrap();
    assert_eq!(list.items.len(), 1);
    assert_eq!(f.reg.revoke_items(ID, None).unwrap(), Vec::<String>::new());
    assert!(f.reg.inventory.modules[ID].granted.is_empty());
}

#[test]
fn a_manifest_that_asks_for_less_drops_what_it_no_longer_asks() {
    let mut f = fx("drop", &["hub.notify", "ui.window"]);
    let list = f.reg.permission_list(ID).unwrap();
    f.reg
        .approve_listed(
            ID,
            list.code(),
            &strs(&["hub.notify", "ui.window"]),
            &[],
            NOW,
            "dialog",
            false,
        )
        .unwrap();
    std::fs::write(
        f.folder.join("module.toml"),
        manifest(&f.exe, &["hub.notify"]),
    )
    .unwrap();
    f.reg
        .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
        .unwrap();
    assert_eq!(f.reg.inventory.modules[ID].granted, ["hub.notify"]);
}

#[test]
fn a_new_program_file_voids_the_grant_and_the_old_file_does_not_revive_it() {
    let mut f = fx("void", &["hub.notify", "ui.window"]);
    let list = f.reg.permission_list(ID).unwrap();
    f.reg
        .approve_listed(
            ID,
            list.code(),
            &strs(&["hub.notify", "ui.window"]),
            &[],
            NOW,
            "dialog",
            false,
        )
        .unwrap();
    f.reg.stop_keeping(ID).unwrap();
    f.reg.set_enabled(ID, true).unwrap();
    assert!(f.reg.pre_launch(ID).is_ok());
    assert!(f.reg.void_if_changed(ID, NOW).unwrap().is_none());

    std::fs::write(&f.exe, b"program v2").unwrap();
    let err = f.reg.pre_launch(ID).unwrap_err();
    assert_eq!(err.id(), Some("trust.mismatch"));
    let why = f.reg.void_if_changed(ID, NOW).unwrap();
    assert!(why.is_some());
    let m = &f.reg.inventory.modules[ID];
    assert!(m.granted.is_empty());
    assert_eq!(m.pending_permissions, ["hub.notify", "ui.window"]);
    assert_eq!(m.last_choice, ["hub.notify", "ui.window"]);
    assert!(m.bound.as_ref().unwrap().void);

    // Putting the old file back does not revive it.
    std::fs::write(&f.exe, b"program v1").unwrap();
    assert!(f.reg.pre_launch(ID).is_err());
    assert!(f.reg.inventory.modules[ID].granted.is_empty());

    // One new Allow (Review, then Allow) binds the program that is there now.
    let list = f.reg.permission_list(ID).unwrap();
    f.reg
        .approve_listed(
            ID,
            list.code(),
            &strs(&["hub.notify", "ui.window"]),
            &[],
            NOW,
            "dialog",
            false,
        )
        .unwrap();
    assert!(f.reg.pre_launch(ID).is_ok());
}

#[test]
fn a_provide_that_overlaps_another_adopted_grant_is_listed_as_overlap() {
    let mut f = fx("overlap", &["provide:gpu.*"]);
    // A second adopted module that already holds the area.
    let install = temp("overlap-other-install");
    let exe = install.join("o.exe");
    std::fs::write(&exe, b"o").unwrap();
    let folder = temp("overlap-other-manifest");
    std::fs::write(
        folder.join("module.toml"),
        manifest_for("other", &exe, &["provide:gpu.*"]),
    )
    .unwrap();
    f.reg
        .register_adopted(&folder, NOW, &|_, _| Ok(()))
        .unwrap();
    let l = f.reg.permission_list("other").unwrap();
    f.reg
        .approve_listed(
            "other",
            l.code(),
            &strs(&["provide:gpu.*"]),
            &[],
            NOW,
            "dialog",
            false,
        )
        .unwrap();
    let mine = f.reg.permission_list(ID).unwrap();
    assert_eq!(mine.items[0].state, ItemState::Overlap);
    assert_eq!(mine.items[0].group, Group::CantBeAllowed);
    assert_eq!(
        mine.items[0].reason,
        Some(
            "Another app already answers these. To have this app answer them, first turn them \
             off for the other app on the Apps page."
        )
    );
}

#[test]
fn every_foxglove_permission_has_a_line_and_a_group() {
    let text = include_str!("../../../app/src/foxglove/hub_link/module.toml");
    let doc: toml::Value =
        toml::from_str(&text.replace("@VERSION@", "0.1.0").replace("@EXE@", "x")).unwrap();
    let perms: Vec<&str> = doc["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(perms.len(), 25);
    let (mut share, mut changes, mut answers, mut red) = (0, 0, 0, 0);
    for p in perms {
        let (g, line, sensitive) = describe(p);
        // What Foxglove does itself (S4): the HID classes and `net` are drawn red; `files` is not.
        assert_eq!(sensitive, p == "net" || p.starts_with("device.hid:"), "{p}");
        assert!(
            !line.is_empty() && !line.starts_with("Unknown") && line != p,
            "{p}: {line}"
        );
        match g {
            Group::ShareStatus => share += 1,
            Group::MakeChanges => changes += 1,
            Group::AnswerQuestions => answers += 1,
            Group::Sensitive => red += 1,
            other => panic!("{p}: {other:?}"),
        }
    }
    assert_eq!((share, answers, changes, red), (3, 10, 8, 4));
}

fn allow_all(f: &mut Fx) {
    let list = f.reg.permission_list(ID).unwrap();
    let all: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
    f.reg
        .approve_listed(ID, list.code(), &all, &[], NOW, "dialog", false)
        .unwrap();
    // The app key from a dialog Allow has its own tests (allow_identity.rs).
    f.reg.stop_keeping(ID).unwrap();
    f.reg.set_enabled(ID, true).unwrap();
}

#[test]
fn an_attested_update_keeps_the_grants_and_is_recorded() {
    let mut f = fx("attest", &["hub.notify", "ui.window"]);
    allow_all(&mut f);
    let old = f.reg.inventory.modules[ID]
        .bound
        .clone()
        .unwrap()
        .exe_sha256;
    // The updater put the next version in the same install folder and vouches for it.
    std::fs::write(&f.exe, b"program v2").unwrap();
    f.reg.attest_update(ID, "1.1.0", "updater", NOW).unwrap();
    assert!(f.reg.pre_launch(ID).is_ok());
    assert!(f.reg.void_if_changed(ID, NOW).unwrap().is_none());
    let m = &f.reg.inventory.modules[ID];
    assert_eq!(m.granted, ["hub.notify", "ui.window"]);
    let b = m.bound.as_ref().unwrap();
    assert_eq!(b.attested.len(), 1);
    assert_eq!(b.attested[0].from_sha256, old);
    assert_eq!(b.attested[0].to_sha256, b.exe_sha256);
    assert_eq!(
        (b.attested[0].version.as_str(), b.attested[0].by.as_str()),
        ("1.1.0", "updater")
    );
    // The history survives a reopen, and a second update adds a second entry.
    std::fs::write(&f.exe, b"program v3").unwrap();
    let mut again = Registry::open(&f.home, true).unwrap();
    again.attest_update(ID, "1.2.0", "updater", NOW).unwrap();
    assert_eq!(
        again.inventory.modules[ID]
            .bound
            .as_ref()
            .unwrap()
            .attested
            .len(),
        2
    );
    assert!(again.pre_launch(ID).is_ok());
}

/// The update puts a new program and a new manifest (`perms`) in place and is attested.
fn update_with(f: &mut Fx, perms: &[&str]) {
    std::fs::write(&f.exe, b"program v2").unwrap();
    std::fs::write(f.folder.join("module.toml"), manifest(&f.exe, perms)).unwrap();
    f.reg
        .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
        .unwrap();
    f.reg.attest_update(ID, "1.1.0", "updater", NOW).unwrap();
}

#[test]
fn an_attested_update_that_asks_for_more_keeps_the_old_grants_and_only_the_new_wait() {
    let mut f = fx("grow", &["hub.notify", "ui.window"]);
    allow_all(&mut f);
    update_with(
        &mut f,
        &[
            "hub.notify",
            "ui.window",
            "provide:a.read",
            "lighting.lease",
        ],
    );
    let m = &f.reg.inventory.modules[ID];
    assert_eq!(
        m.granted,
        ["hub.notify", "ui.window"],
        "nothing old is lost"
    );
    assert_eq!(
        m.pending_permissions,
        ["lighting.lease", "provide:a.read"],
        "only the new asks wait, and are not granted"
    );
    assert!(
        f.reg.pre_launch(ID).is_ok(),
        "the kept grant still launches"
    );
    assert!(f.reg.void_if_changed(ID, NOW).unwrap().is_none());
}

#[test]
fn an_attested_update_that_asks_for_less_drops_only_what_is_no_longer_asked() {
    let mut f = fx("shrink", &["hub.notify", "ui.window"]);
    allow_all(&mut f);
    update_with(&mut f, &["hub.notify"]);
    let m = &f.reg.inventory.modules[ID];
    assert_eq!(
        m.granted,
        ["hub.notify"],
        "the item still asked keeps its OK"
    );
    assert!(m.pending_permissions.is_empty(), "nothing is asked again");
    assert!(m.declined_permissions.is_empty());
    assert!(f.reg.pre_launch(ID).is_ok());
    assert!(f.reg.void_if_changed(ID, NOW).unwrap().is_none());
}

/// The same program registered again with a manifest that asks for `perms`.
fn register_with(f: &mut Fx, perms: &[&str]) {
    std::fs::write(f.folder.join("module.toml"), manifest(&f.exe, perms)).unwrap();
    f.reg
        .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
        .unwrap();
}

/// An app that never asks may offer a declared channel, write and start on facts and take the
/// lighting lease (§6.4, v1.26), so a "no" to any of these is kept when an update stops asking:
/// turned down at the question, or turned off later. Another turned-down item is dropped with
/// the ask (#1178).
#[test]
fn a_no_that_not_asking_would_undo_outlasts_an_update_that_stops_asking() {
    // In the record's order.
    const KEPT: [&str; 5] = [
        "apps.watch:example.exe",
        "channel.offer:previews",
        "facts.read:keyboard.layer",
        "facts.write:weather.*",
        "lighting.lease",
    ];
    let asks: Vec<&str> = KEPT.iter().copied().chain(["hub.notify"]).collect();
    for turned_off_later in [false, true] {
        let name = format!("kept-no-{turned_off_later}");
        let mut f = fx(&name, &asks);
        if turned_off_later {
            allow_all(&mut f);
            f.reg.revoke_items(ID, None).unwrap();
        } else {
            let list = f.reg.permission_list(ID).unwrap();
            let all: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
            f.reg
                .deny_listed(ID, list.code(), &all, NOW, "dialog")
                .unwrap();
        }
        register_with(&mut f, &[]);
        let m = &f.reg.inventory.modules[ID];
        assert_eq!(m.declined_permissions, KEPT, "{name}");
        assert!(m.granted.is_empty(), "{name}");
        assert!(m.pending_permissions.is_empty(), "{name}");
        // The list says the app no longer asks for them (#1570).
        let list = f.reg.permission_list(ID).unwrap();
        assert_eq!(list.items.len(), KEPT.len(), "{name}");
        assert!(list.items.iter().all(|i| i.kept), "{name}");
        // It survives a reopen, and asking again is not a new question.
        let again = Registry::open(&f.home, true).unwrap();
        assert_eq!(again.inventory.modules[ID], f.reg.inventory.modules[ID]);
        register_with(&mut f, &KEPT);
        let m = &f.reg.inventory.modules[ID];
        assert_eq!(m.declined_permissions, KEPT, "{name}");
        assert!(m.pending_permissions.is_empty(), "{name}");
        let list = f.reg.permission_list(ID).unwrap();
        assert_eq!(list.items.len(), KEPT.len(), "{name}");
        assert!(list.items.iter().all(|i| !i.kept), "{name}");
    }
}

#[test]
fn a_bigger_manifest_without_an_attestation_keeps_nothing() {
    let mut f = fx("grow-unattested", &["hub.notify"]);
    allow_all(&mut f);
    std::fs::write(&f.exe, b"program v2").unwrap();
    std::fs::write(
        f.folder.join("module.toml"),
        manifest(&f.exe, &["hub.notify", "ui.window"]),
    )
    .unwrap();
    f.reg
        .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
        .unwrap();
    assert_eq!(
        f.reg.pre_launch(ID).unwrap_err().id(),
        Some("trust.mismatch")
    );
    assert!(f.reg.void_if_changed(ID, NOW).unwrap().is_some());
    let m = &f.reg.inventory.modules[ID];
    assert!(m.granted.is_empty(), "no attestation, no kept grant");
    assert_eq!(m.pending_permissions, ["hub.notify", "ui.window"]);
}

#[test]
fn an_unattested_swap_voids_even_after_an_earlier_attested_update() {
    let mut f = fx("unattested", &["hub.notify"]);
    allow_all(&mut f);
    std::fs::write(&f.exe, b"program v2").unwrap();
    f.reg.attest_update(ID, "1.1.0", "updater", NOW).unwrap();
    std::fs::write(&f.exe, b"somebody else's program").unwrap();
    assert_eq!(
        f.reg.pre_launch(ID).unwrap_err().id(),
        Some("trust.mismatch")
    );
    assert!(f.reg.void_if_changed(ID, NOW).unwrap().is_some());
    assert!(f.reg.inventory.modules[ID].granted.is_empty());
    // A void grant is not revived by attesting afterwards: it needs one new Allow.
    assert!(f.reg.attest_update(ID, "1.2.0", "updater", NOW).is_err());
    assert!(f.reg.inventory.modules[ID].granted.is_empty());
}

#[test]
fn a_program_in_another_folder_voids_and_cannot_be_attested() {
    let mut f = fx("folder", &["hub.notify"]);
    allow_all(&mut f);
    let other = temp("folder-other");
    let exe2 = other.join("hub.exe");
    std::fs::write(&exe2, b"program v1").unwrap();
    // The manifest now runs the same bytes from another folder.
    std::fs::write(
        f.folder.join("module.toml"),
        manifest(&exe2, &["hub.notify"]),
    )
    .unwrap();
    let mut other_reg = Registry::open(&f.home, true).unwrap();
    other_reg
        .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
        .unwrap();
    let mut reg = Registry::open(&f.home, true).unwrap();
    assert!(reg.attest_update(ID, "1.1.0", "updater", NOW).is_err());
    assert_eq!(reg.pre_launch(ID).unwrap_err().id(), Some("trust.mismatch"));
    assert!(reg.void_if_changed(ID, NOW).unwrap().is_some());
}

#[test]
fn a_module_has_no_way_to_grant_or_attest() {
    // The grant and attest methods are hub-side Rust calls. No router, contract or module SDK
    // source names them, so no module request can reach them (#1178).
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut hits = Vec::new();
    for krate in ["hideout-router", "hideout-contract", "plugin-sdk"] {
        scan(&root.join(krate).join("src"), &mut hits);
    }
    assert!(hits.is_empty(), "{hits:?}");
}

fn scan(dir: &Path, hits: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            scan(&p, hits);
        } else if p.extension().is_some_and(|x| x == "rs") {
            let t = std::fs::read_to_string(&p).unwrap_or_default();
            for name in [
                "approve_listed",
                "attest_update",
                "revoke_items",
                "deny_listed",
                // The follow-folder grant: set only by the dialog's Allow, kept hub-side.
                "keep_followed",
                "FollowFolder",
            ] {
                if t.contains(name) {
                    hits.push(format!("{}: {name}", p.display()));
                }
            }
        }
    }
}

#[test]
fn an_exe_path_written_with_forward_slashes_and_other_case_is_the_same_file() {
    let mut f = fx("slashes", &["hub.notify"]);
    allow_all(&mut f);
    // The manifest spells run[0] in upper case with forward slashes; it is the same file.
    let spelled = f.exe.display().to_string().to_uppercase();
    let text = manifest(&f.exe, &["hub.notify"]).replace(
        &f.exe.display().to_string().replace('\\', "/"),
        &spelled.replace('\\', "/"),
    );
    std::fs::write(f.folder.join("module.toml"), text).unwrap();
    let mut other = Registry::open(&f.home, true).unwrap();
    other
        .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
        .unwrap();
    let reg = Registry::open(&f.home, true).unwrap();
    assert!(reg.binding_void(ID).is_none());
    assert!(reg.pre_launch(ID).is_ok());
}

#[test]
fn permission_view_reports_pending_granted_declined_void_and_last_choice() {
    let mut f = fx("view", &["hub.notify", "ui.window", "provide:a.read"]);
    // Before any answer: all pending, nothing bound, nothing void.
    let v = f.reg.permission_view(ID).unwrap();
    assert!(v.adopted);
    assert_eq!(v.listing.items.len(), 3);
    assert_eq!(v.pending.len(), 3);
    assert!(v.granted.is_empty() && v.declined.is_empty() && v.last_choice.is_empty());
    assert!(v.bound.is_none() && v.void.is_none());

    // After Allow: granted lines carry text, the rest is declined; the binding is set.
    let code = v.listing.code().to_string();
    f.reg
        .approve_listed(
            ID,
            &code,
            &strs(&["hub.notify", "provide:a.read"]),
            &strs(&["ui.window"]),
            NOW,
            "dialog",
            false,
        )
        .unwrap();
    let v = f.reg.permission_view(ID).unwrap();
    let raws: Vec<&str> = v.granted.iter().map(|i| i.raw.as_str()).collect();
    assert_eq!(raws.len(), 2);
    assert!(raws.contains(&"hub.notify") && raws.contains(&"provide:a.read"));
    assert!(v.granted.iter().all(|i| !i.line.is_empty()));
    assert_eq!(v.declined, ["ui.window"]);
    assert!(v.pending.is_empty());
    assert_eq!(v.bound.as_ref().unwrap().by, "dialog");
    assert!(v.void.is_none());
    f.reg.stop_keeping(ID).unwrap();

    // A new program file voids it: granted empties, last_choice remembers the choice.
    std::fs::write(&f.exe, b"program v2").unwrap();
    let v = f.reg.permission_view(ID).unwrap();
    assert!(
        v.void.is_some(),
        "void is visible even before it is recorded"
    );
    f.reg.void_if_changed(ID, NOW).unwrap();
    let v = f.reg.permission_view(ID).unwrap();
    assert!(v.void.is_some());
    assert!(v.granted.is_empty());
    assert!(v.pending.contains(&"hub.notify".to_string()));
    assert!(v.last_choice.contains(&"hub.notify".to_string()));
    assert!(!v.last_choice.contains(&"ui.window".to_string()));
    assert!(v.bound.as_ref().unwrap().void);
}

#[test]
fn changed_program_arguments_void_the_grant() {
    let install = temp("args-install");
    let exe = install.join("hub.exe");
    std::fs::write(&exe, b"program v1").unwrap();
    let folder = temp("args-manifest");
    let spelled = exe
        .display()
        .to_string()
        .replace(std::path::MAIN_SEPARATOR, "/");
    let with = |args: &str| {
        manifest(&exe, &["hub.notify"]).replace(
            &format!("run = [\"{spelled}\"]"),
            &format!("run = [\"{spelled}\"{args}]"),
        )
    };
    std::fs::write(folder.join("module.toml"), with(", \"--quiet\"")).unwrap();
    let home = temp("args-home");
    let mut reg = Registry::open(&home, true).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    let list = reg.permission_list(ID).unwrap();
    assert_eq!(list.run_args, ["--quiet"]);
    reg.approve_listed(
        ID,
        list.code(),
        &strs(&["hub.notify"]),
        &[],
        NOW,
        "dialog",
        false,
    )
    .unwrap();
    assert_eq!(
        reg.inventory.modules[ID].bound.as_ref().unwrap().run_args,
        ["--quiet"]
    );
    assert!(reg.binding_void(ID).is_none());

    // Same program, other arguments: the grant is void.
    std::fs::write(folder.join("module.toml"), with(", \"--evil\"")).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    assert!(reg.binding_void(ID).is_some());
    assert!(reg.void_if_changed(ID, NOW).unwrap().is_some());
    assert!(reg.inventory.modules[ID].granted.is_empty());
}

#[test]
fn a_gpu_provide_is_listed_as_sensitive_with_the_manager_line() {
    for p in ["provide:gpu.*", "provide:gpu.request"] {
        let (g, line, sensitive) = describe(p);
        assert_eq!(g, Group::Sensitive, "{p}");
        assert!(sensitive, "{p}");
        assert_eq!(line, "Act as the GPU manager for all apps", "{p}");
    }
    // Other provides stay as they were.
    assert!(!describe("provide:health.read").2);
}

#[test]
fn a_fact_permission_is_listed_in_plain_words_not_as_a_raw_key() {
    // The sensors module's two asks and Foxglove's two.
    let cases = [
        (
            "facts.read:keyboard.game_mode",
            "See whether game mode is on",
        ),
        (
            "facts.write:sensor.*",
            "Share all of your PC's readings (processor, memory and graphics card: load, temperature, speed, power and fan)",
        ),
        (
            "facts.write:keyboard.*",
            "Share all of your keyboard's status (layer, battery, lights and more)",
        ),
        (
            "facts.read:module.*",
            "See every app Hideout runs and whether it is running",
        ),
    ];
    for (raw, want) in cases {
        let (g, line, sensitive) = describe(raw);
        assert_eq!((g, sensitive), (Group::ShareStatus, false), "{raw}");
        assert_eq!(line, want, "{raw}");
        let key = raw.split_once(':').unwrap().1;
        assert!(!line.contains(key), "{raw}: {line}");
    }
    // A wildcard reads wider than the exact key under it, and the key never changes the group.
    let narrow = describe("facts.read:keyboard.game_mode").1;
    let wide = describe("facts.read:keyboard.*").1;
    assert_ne!(narrow, wide);
    assert!(wide.contains("all of"));
    // Unknown keys still name the key, in a sentence, and stay non-sensitive status items.
    let (g, line, sensitive) = describe("facts.write:weather.temp");
    assert_eq!((g, sensitive), (Group::ShareStatus, false));
    assert_eq!(line, "Share the status called \u{201c}weather.temp\u{201d}");
    let (_, line, _) = describe("facts.read:weather.*");
    assert_eq!(
        line,
        "See every status whose name starts with \u{201c}weather.\u{201d}"
    );
    assert_eq!(
        describe("facts.read:*").1,
        "See every status any app shares"
    );
    // A pattern that does not parse is never allowable; it is the unknown line.
    assert_eq!(describe("facts.read:a b").1, "Unknown: facts.read:a b");
}

#[test]
fn a_network_permission_says_what_it_allows_and_stays_sensitive() {
    // A host as long as a name can be is shown whole: a cut line could say less than allowed.
    let long = format!("{}.example.com", ["a"; 120].join("."));
    let long_raw = format!("net.connect:{long}:443");
    let long_line = format!("Connect to {long} on port 443");
    let cases = [
        (
            "net.connect:127.0.0.1:4000",
            "Connect to 127.0.0.1 on port 4000",
        ),
        (
            "net.connect:example.com:443",
            "Connect to example.com on port 443",
        ),
        (
            "net.connect:example.com:*",
            "Connect to example.com on any port",
        ),
        (
            "net.connect:*.example.com:443",
            "Connect to *.example.com on port 443",
        ),
        (
            "net.connect:*.example.com:*",
            "Connect to *.example.com on any port",
        ),
        (
            "net.listen:udp:127.0.0.1:4001",
            "Receive network messages from this PC on port 4001",
        ),
        (
            "net.listen:tcp:127.0.0.1:4002",
            "Accept connections from this PC on port 4002",
        ),
        (long_raw.as_str(), long_line.as_str()),
    ];
    for (raw, want) in cases {
        assert_eq!(
            describe(raw),
            (Group::Sensitive, want.to_string(), true),
            "{raw}"
        );
        assert!(held_on_change(raw), "{raw}");
    }
    // What does not parse is not put into words: it stays "Unknown", and sensitive.
    for raw in [
        "net.connect",
        "net.connect:",
        "net.connect:example.com",
        "net.connect:*:443",
        "net.connect:*.0.0.1:443",
        "net.connect:example.com:65536",
        "net.connect:example.com:443 and no other",
        "net.connect:two words:443",
        "net.listen:udp:0.0.0.0:4001",
        "net.listen:tcp:127.0.0.1:0",
        "net.listen:tcp:127.0.0.1:*",
        "net.listen:sctp:127.0.0.1:4001",
        "net.open",
    ] {
        assert_eq!(
            describe(raw),
            (Group::Sensitive, format!("Unknown: {raw}"), true),
            "{raw:?}"
        );
    }
    // The app's own text is cleaned: no hidden character, one line.
    for (raw, want) in [
        (
            "net.connect:exa\u{202e}mple.com:443",
            "Unknown: net.connect:example.com:443",
        ),
        (
            "net.connect:example.com\n:443",
            "Unknown: net.connect:example.com :443",
        ),
    ] {
        assert_eq!(
            describe(raw),
            (Group::Sensitive, want.to_string(), true),
            "{raw:?}"
        );
    }
}

#[test]
fn the_bare_network_permission_says_any_network() {
    assert_eq!(
        describe("net"),
        (Group::Sensitive, "Use any network".to_string(), true)
    );
}

#[test]
fn a_host_name_too_long_is_unknown_and_its_line_is_cut() {
    // 253 characters is the longest host a permission names; 254 is refused.
    let host = |last: usize| {
        format!(
            "{}.{}",
            ["a".repeat(63).as_str(); 3].join("."),
            "b".repeat(last)
        )
    };
    let longest = host(61);
    assert_eq!(longest.len(), 253);
    assert_eq!(
        describe(&format!("net.connect:{longest}:443")).1,
        format!("Connect to {longest} on port 443")
    );
    let raw = format!("net.connect:{}:443", host(62));
    let (group, line, sensitive) = describe(&raw);
    assert_eq!((group, sensitive), (Group::Sensitive, true));
    assert_eq!(line.chars().count(), 80);
    let kept: String = format!("Unknown: {raw}").chars().take(79).collect();
    assert_eq!(line, format!("{kept}\u{2026}"));
}

/// A stored string that does not parse is the unknown line whatever it starts with: cleaned,
/// and cut at 80.
#[test]
fn an_unreadable_facts_or_provide_row_is_unknown_cleaned_and_cut() {
    for start in ["facts.read:", "provide:"] {
        let raw = format!("{start}a\nb\u{202e}{}", "c".repeat(100));
        let (group, line, sensitive) = describe(&raw);
        assert_eq!((group, sensitive), (Group::Sensitive, true), "{raw:?}");
        assert!(line.starts_with(&format!("Unknown: {start}a")), "{line:?}");
        assert!(!line.contains(['\n', '\u{202e}']), "{line:?}");
        assert_eq!(line.chars().count(), 80, "{line:?}");
        assert!(line.ends_with('\u{2026}'), "{line:?}");
    }
}

#[test]
fn a_live_stream_permission_is_said_in_words() {
    assert_eq!(
        describe("channel.offer:x"),
        (
            Group::MakeChanges,
            "Offer a live stream called \u{201c}x\u{201d}: send to and receive from those allowed \
             to open it"
                .to_string(),
            false
        )
    );
    assert_eq!(
        describe("channel.open:ghost/x"),
        (
            Group::MakeChanges,
            "Open the live stream \u{201c}x\u{201d} from another app: receive from it and send \
             to it"
                .to_string(),
            false
        )
    );
}

/// The registry names the app a stream comes from when it is installed, in the list and on the
/// allowed rows.
#[test]
fn the_list_and_the_allowed_rows_name_an_installed_streams_app() {
    let mine = format!("channel.open:{ID}/x");
    let mut f = fx("stream-lines", &[&mine, "channel.open:ghost/x"]);
    let want = [
        "Open the live stream \u{201c}x\u{201d} from Example: receive from it and send to it",
        "Open the live stream \u{201c}x\u{201d} from another app: receive from it and send to it",
    ];
    let list = f.reg.permission_list(ID).unwrap();
    let mut lines: Vec<&str> = list.items.iter().map(|i| i.line.as_str()).collect();
    lines.sort_unstable();
    assert_eq!(lines, want);
    allow_all(&mut f);
    let view = f.reg.permission_view(ID).unwrap();
    let mut lines: Vec<&str> = view
        .granted
        .iter()
        .chain(view.listing.items.iter())
        .map(|i| i.line.as_str())
        .collect();
    lines.sort_unstable();
    assert_eq!(lines, want);
}

#[test]
fn the_list_and_the_allowed_rows_carry_the_network_lines() {
    let mut f = fx(
        "net-lines",
        &[
            "net.connect:example.com:443",
            "net.listen:udp:127.0.0.1:4001",
        ],
    );
    let want = [
        "Connect to example.com on port 443",
        "Receive network messages from this PC on port 4001",
    ];
    let list = f.reg.permission_list(ID).unwrap();
    assert!(list
        .items
        .iter()
        .all(|i| i.state == ItemState::Asked && i.sensitive));
    let lines: Vec<&str> = list.items.iter().map(|i| i.line.as_str()).collect();
    assert_eq!(lines, want);
    allow_all(&mut f);
    let view = f.reg.permission_view(ID).unwrap();
    let lines: Vec<&str> = view.granted.iter().map(|i| i.line.as_str()).collect();
    assert_eq!(lines, want);
}
