// SPDX-License-Identifier: MIT
//! Delete an app's data on request (#1981, slice 1 of #1972): each version's `data` and
//! `data.from-*` plus `app-data\<id>`, never `settings*`, never through a link, refused while the
//! app runs, and never `app-data` itself or another app's folders. Window-free; mock-only.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};

use hideout_registry::{Launch, Registry};

const NOW: &str = "2026-12-16T12:00:00Z";
const ID: &str = "example.del.one";
const OTHER: &str = "example.del.two";

fn temp(name: &str) -> PathBuf {
    let dir = crate::scratch::temp_dir()
        .join("hideout-delete-data-tests")
        .join(format!("{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn put(dir: &Path, rel: &str, body: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

/// A junction (no admin needed), made with the shell.
fn junction(link: &Path, target: &Path) {
    let out = std::process::Command::new("cmd")
        .creation_flags(0x0800_0000)
        .args(["/c", "mklink", "/J"])
        .arg(link.to_string_lossy().replace('/', "\\"))
        .arg(target.to_string_lossy().replace('/', "\\"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

fn install(reg: &mut Registry, src: &Path, id: &str) {
    std::env::set_var("HIDEOUT_DEV_UNSIGNED", "1");
    let dir = src.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.exe"), format!("{id}: not a program")).unwrap();
    std::fs::write(
        dir.join("module.toml"),
        format!(
            "id = \"{id}\"\nname = \"{id}\"\nversion = \"0.1.0\"\nkind = \"service\"\n\
             family = \"third-party\"\nhub = \"1.0\"\nvisibility = \"private\"\n\
             run = [\"a.exe\"]\n"
        ),
    )
    .unwrap();
    reg.install(&dir, NOW, &|_, _| Ok(())).unwrap();
}

struct Fx {
    home: PathBuf,
    reg: Registry,
}

/// Two installed apps, each with data, settings and an `app-data` folder.
fn fixture(name: &str) -> Fx {
    let home = temp(&format!("{name}-home"));
    let src = temp(&format!("{name}-src"));
    let mut reg = Registry::open(&home, true).unwrap();
    for id in [ID, OTHER] {
        install(&mut reg, &src, id);
        let base = home.join("modules").join(id);
        put(&base.join("0.1.0"), "data/d.txt", "d");
        put(&base.join("0.1.0"), "Data.From-old/o.txt", "o");
        put(&base.join("0.1.0"), "settings/s.json", "s");
        put(&base.join("0.0.9"), "DATA/d9.txt", "d9");
        put(&base.join("0.0.9"), "settings.bad-3/s.json", "b");
        reg.ensure_app_data_dir(id).unwrap();
        put(&home.join("app-data").join(id), "x/y.bin", "y");
    }
    Fx { home, reg }
}

#[test]
fn deletes_only_this_apps_data_and_keeps_settings_and_the_rest() {
    let f = fixture("basic");
    let (h, other) = (&f.home, OTHER);
    assert!(f.reg.delete_app_data(ID).unwrap());
    let base = h.join("modules").join(ID);
    assert!(!base.join("0.1.0/data").exists() && !base.join("0.1.0/Data.From-old").exists());
    assert!(!base.join("0.0.9/DATA").exists());
    assert!(base.join("0.1.0/settings/s.json").is_file());
    assert!(base.join("0.0.9/settings.bad-3/s.json").is_file());
    assert!(base.join("0.1.0/a.exe").is_file() && base.join("0.1.0/module.toml").is_file());
    assert!(!h.join("app-data").join(ID).exists());
    // app-data itself and the other app's folders are untouched.
    assert!(h.join("app-data").is_dir());
    assert!(h.join("app-data").join(other).join("x/y.bin").is_file());
    let o = h.join("modules").join(other);
    assert!(o.join("0.1.0/data/d.txt").is_file() && o.join("0.0.9/DATA/d9.txt").is_file());
    assert!(o.join("0.1.0/Data.From-old/o.txt").is_file());
    // Still registered: only data went.
    assert!(f.reg.inventory.modules.contains_key(ID));
}

#[test]
fn a_version_folder_left_empty_goes_and_a_missing_folder_is_ok() {
    let f = fixture("empty");
    let base = f.home.join("modules").join(ID);
    // 0.0.9 holds data and settings.bad: stays. A version holding only data goes.
    put(&base.join("0.0.5"), "data/z.txt", "z");
    assert!(f.reg.delete_app_data(ID).unwrap());
    assert!(!base.join("0.0.5").exists() && base.join("0.0.9").is_dir());
    // Again: nothing left, nothing fails.
    assert!(!f.reg.delete_app_data(ID).unwrap());
    // An app that was never installed: nothing, no error.
    assert!(!f.reg.delete_app_data("example.del.never").unwrap());
    assert!(f.home.join("app-data").is_dir());
}

#[test]
fn keep_is_the_default_remove_leaves_both() {
    let mut f = fixture("keep");
    f.reg.remove(ID).unwrap();
    let base = f.home.join("modules").join(ID);
    assert!(base.join("0.1.0/data/d.txt").is_file());
    assert!(f.home.join("app-data").join(ID).join("x/y.bin").is_file());
    // Delete after Remove still reaches the kept folders of the removed app.
    assert!(f.reg.delete_app_data(ID).unwrap());
    assert!(!base.join("0.1.0/data").exists());
    assert!(base.join("0.1.0/settings/s.json").is_file());
    assert!(!f.home.join("app-data").join(ID).exists());
}

#[test]
fn a_running_app_is_refused_with_what_to_do_and_nothing_is_deleted() {
    let mut f = fixture("running");
    f.reg.mark_running(&Launch {
        id: ID.into(),
        version: "0.1.0".into(),
        dir: f.home.join("modules").join(ID).join("0.1.0"),
        run: None,
        granted: vec![],
        activation: vec!["enable".into()],
        stdio: false,
    });
    assert!(matches!(
        f.reg.delete_app_data(ID),
        Err(hideout_registry::Failure::Running(_))
    ));
    let base = f.home.join("modules").join(ID);
    assert!(base.join("0.1.0/data/d.txt").is_file());
    assert!(f.home.join("app-data").join(ID).join("x/y.bin").is_file());
    f.reg.mark_stopped(ID);
    assert!(f.reg.delete_app_data(ID).unwrap());
}

/// A junction named `data`, one inside a data folder, and a junction as `app-data\<id>`: only the
/// links go, every target stays.
#[test]
fn no_link_is_followed() {
    let f = fixture("links");
    let decoy = temp("links-decoy");
    put(&decoy, "precious.txt", "keep");
    let base = f.home.join("modules").join(ID);
    std::fs::remove_dir_all(base.join("0.1.0/data")).unwrap();
    junction(&base.join("0.1.0/data"), &decoy);
    junction(&base.join("0.0.9/DATA/inner"), &decoy);
    let decoy2 = temp("links-decoy2");
    put(&decoy2, "precious2.txt", "keep");
    std::fs::remove_dir_all(f.home.join("app-data").join(ID)).unwrap();
    junction(&f.home.join("app-data").join(ID), &decoy2);
    assert!(f.reg.delete_app_data(ID).unwrap());
    assert!(
        decoy.join("precious.txt").is_file(),
        "deleted through a link"
    );
    assert!(
        decoy2.join("precious2.txt").is_file(),
        "deleted through a link"
    );
    assert!(!base.join("0.1.0/data").exists() && !base.join("0.0.9/DATA").exists());
    assert!(!f.home.join("app-data").join(ID).exists());
}

/// A version folder that is a junction is not entered, and `modules\<id>` as a junction is
/// refused: the target keeps its `data`.
#[test]
fn a_linked_version_folder_or_id_folder_is_never_entered() {
    let f = fixture("vlinks");
    let decoy = temp("vlinks-decoy");
    put(&decoy, "data/precious.txt", "keep");
    let base = f.home.join("modules").join(ID);
    junction(&base.join("0.5.0"), &decoy);
    assert!(f.reg.delete_app_data(ID).unwrap());
    assert!(decoy.join("data/precious.txt").is_file());
    std::fs::remove_dir(base.join("0.5.0")).unwrap();

    // `modules\<id>` itself a junction to a folder holding a version with data.
    let f = fixture("vlinks2");
    let decoy = temp("vlinks2-decoy");
    put(&decoy, "0.1.0/data/precious.txt", "keep");
    let base = f.home.join("modules").join(ID);
    std::fs::remove_dir_all(&base).unwrap();
    junction(&base, &decoy);
    assert!(f.reg.delete_app_data(ID).is_err());
    assert!(decoy.join("0.1.0/data/precious.txt").is_file());
}

/// `app-data` itself a junction: refused, and the folders it points at stay.
#[test]
fn app_data_as_a_junction_is_refused() {
    let f = fixture("adlink");
    let decoy = temp("adlink-decoy");
    put(&decoy, &format!("{ID}/precious.txt"), "keep");
    std::fs::remove_dir_all(f.home.join("app-data")).unwrap();
    junction(&f.home.join("app-data"), &decoy);
    assert!(f.reg.delete_app_data(ID).is_err());
    assert!(decoy.join(ID).join("precious.txt").is_file());
    // The refusal came before anything was deleted: the modules data is all still there.
    let base = f.home.join("modules").join(ID);
    assert!(base.join("0.1.0/data/d.txt").is_file());
    assert!(base.join("0.1.0/Data.From-old/o.txt").is_file());
    assert!(base.join("0.0.9/DATA/d9.txt").is_file());
}

#[test]
fn an_id_that_cannot_name_a_folder_is_refused() {
    let f = fixture("badid");
    for bad in [
        "",
        "..",
        "a/b",
        "a\\b",
        "con",
        "../app-data",
        "foo.",
        "con.x",
        "foo~1",
        "C:",
        "a b",
        "Example.Del.One",
    ] {
        assert!(f.reg.delete_app_data(bad).is_err(), "{bad:?}");
    }
    assert!(f.home.join("app-data").join(ID).join("x/y.bin").is_file());
}

/// Both guards on `modules\<id>` (the link check and the canonical-parent backstop) catch the
/// same case, so one test covers the pair: mutating out either alone passes, both together fail.
/// `modules` itself as a junction is its own guard.
#[test]
fn a_junction_as_modules_is_refused_with_what_to_do() {
    let f = fixture("modlink");
    let real = f.home.join("modules");
    let moved = temp("modlink-moved");
    std::fs::remove_dir(&moved).unwrap();
    std::fs::rename(&real, &moved).unwrap();
    junction(&real, &moved);
    let err = f.reg.delete_app_data(ID).unwrap_err().to_string();
    assert!(
        err.contains("is a link") && err.contains("try again"),
        "{err}"
    );
    assert!(moved.join(ID).join("0.1.0/data/d.txt").is_file());
    assert!(f.home.join("app-data").join(ID).join("x/y.bin").is_file());
}

/// Names that only look like data stay; a bare file named `data` and a bare `data.from-` go.
#[test]
fn only_exact_data_names_go() {
    let f = fixture("names");
    let v = f.home.join("modules").join(ID).join("0.1.0");
    for keep in ["database", "data2", "data.bak", "mydata", "Data.txt"] {
        put(&v, &format!("{keep}/k.txt"), "k");
    }
    put(
        &f.home.join("modules").join(ID).join("0.0.7"),
        "data",
        "a file",
    );
    put(&v, "data.from-/e.txt", "e");
    assert!(f.reg.delete_app_data(ID).unwrap());
    for keep in ["database", "data2", "data.bak", "mydata", "Data.txt"] {
        assert!(v.join(keep).join("k.txt").is_file(), "{keep} was deleted");
    }
    assert!(!v.join("data.from-").exists() && !v.join("data").exists());
    assert!(!f.home.join("modules").join(ID).join("0.0.7/data").exists());
}

#[test]
fn read_only_files_are_deleted() {
    let f = fixture("readonly");
    let base = f.home.join("modules").join(ID);
    put(&base.join("0.0.9"), "Data.from-x", "bare read-only file");
    let ro = |p: PathBuf| {
        let mut perm = std::fs::metadata(&p).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&p, perm).unwrap();
    };
    ro(base.join("0.1.0/data/d.txt"));
    ro(base.join("0.0.9/Data.from-x"));
    ro(f.home.join("app-data").join(ID).join("x/y.bin"));
    assert!(f.reg.delete_app_data(ID).unwrap());
    assert!(!base.join("0.1.0/data").exists() && !base.join("0.0.9/Data.from-x").exists());
    assert!(!f.home.join("app-data").join(ID).exists());
}

/// A file held open (no sharing): the error names the path and what to do, every other item is
/// still deleted, and a second call after it is closed finishes.
#[test]
fn a_file_held_open_leaves_a_clear_error_and_the_rest_is_deleted() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let f = fixture("locked");
    let base = f.home.join("modules").join(ID);
    let held = base.join("0.1.0/data/d.txt");
    let guard = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&held)
        .unwrap();
    let err = f.reg.delete_app_data(ID).unwrap_err().to_string();
    assert!(err.contains("0.1.0") && err.contains("data"), "{err}");
    assert!(
        err.contains("Close the program that has it open, then try again"),
        "{err}"
    );
    assert!(err.contains("item(s) left"), "{err}");
    // The others went anyway; the held one and its folders stay; settings stay.
    assert!(!base.join("0.0.9/DATA").exists());
    assert!(!base.join("0.1.0/Data.From-old").exists());
    assert!(!f.home.join("app-data").join(ID).exists());
    assert!(held.is_file());
    assert!(base.join("0.1.0/settings/s.json").is_file());
    drop(guard);
    assert!(f.reg.delete_app_data(ID).unwrap());
    assert!(!base.join("0.1.0/data").exists());
}

/// An adopted app: Remove forgot it and kept the version folder with its data; delete goes
/// through that folder and removes the version folder it emptied.
#[test]
fn an_adopted_apps_version_folder_data_goes() {
    let install = temp("adopt-install");
    std::fs::write(install.join("hub.exe"), b"program").unwrap();
    let folder = temp("adopt-manifest");
    let exe = install
        .join("hub.exe")
        .display()
        .to_string()
        .replace('\\', "/");
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Example\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
             family = \"foxglove\"\nhub = \"1.0\"\nrun = ['{exe}']\napi = {{ foxglove = \"1.0\" }}\n\
             permissions = [\"hub.notify\"]\n"
        ),
    )
    .unwrap();
    let home = temp("adopt-home");
    let mut reg = Registry::open(&home, true).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    let v = home.join("modules").join(ID).join("1.0.0");
    put(&v, "data/d.txt", "d");
    put(&v, "settings/s.json", "s");
    reg.ensure_app_data_dir(ID).unwrap();
    assert!(reg.delete_app_data(ID).unwrap());
    assert!(!v.join("data").exists() && v.join("settings/s.json").is_file());
    assert!(v.join("module.toml").is_file());
    assert!(install.join("hub.exe").is_file());
    // Removed, then only data left: the folder it emptied goes with it.
    reg.remove(ID).unwrap();
    put(&v, "data/d.txt", "d");
    std::fs::remove_dir_all(v.join("settings")).unwrap();
    assert!(reg.delete_app_data(ID).unwrap());
    assert!(!v.exists());
}

/// A version folder that was already empty is not this call's to remove.
#[test]
fn a_pre_existing_empty_version_folder_stays() {
    let f = fixture("emptyver");
    let empty = f.home.join("modules").join(ID).join("0.0.1");
    std::fs::create_dir_all(&empty).unwrap();
    assert!(f.reg.delete_app_data(ID).unwrap());
    assert!(empty.is_dir());
}

#[test]
fn a_lab_id_is_refused_and_nothing_is_deleted() {
    let mut f = fixture("lab");
    f.reg.inventory.modules.get_mut(ID).unwrap().source = hideout_registry::inventory::LAB.into();
    let err = f.reg.delete_app_data(ID).unwrap_err().to_string();
    assert!(err.contains("lab"), "{err}");
    assert!(f
        .home
        .join("modules")
        .join(ID)
        .join("0.1.0/data/d.txt")
        .is_file());
}

/// What the Apps page needs to tell a link in the way from a file in use (#1983): nothing is in
/// the way on a plain tree; `modules\<id>` as a junction is named by its own path; a junction as
/// `app-data` or as `modules` is only "shared", never named; another app is not affected by it.
#[test]
fn the_link_that_refuses_a_delete_is_named_only_when_it_is_the_apps_own() {
    use hideout_registry::app_data::DataLink;
    let f = fixture("linkname");
    assert_eq!(f.reg.data_link_in_way(ID), None);
    assert_eq!(f.reg.data_link_in_way("not an id"), None);
    let decoy = temp("linkname-decoy");
    std::fs::remove_dir_all(f.home.join("app-data")).unwrap();
    junction(&f.home.join("app-data"), &decoy);
    assert_eq!(f.reg.data_link_in_way(ID), Some(DataLink::Shared));
    assert!(f.reg.delete_app_data(ID).is_err());

    let f = fixture("linkname2");
    let decoy = temp("linkname2-decoy");
    let base = f.home.join("modules").join(ID);
    std::fs::remove_dir_all(&base).unwrap();
    junction(&base, &decoy);
    assert_eq!(f.reg.data_link_in_way(ID), Some(DataLink::Own(base)));
    assert_eq!(f.reg.data_link_in_way(OTHER), None);

    // `modules` itself a link: shared. Not reported for an app whose own folder isn't there.
    let f = fixture("linkname3");
    let moved = f.home.join("modules-real");
    std::fs::rename(f.home.join("modules"), &moved).unwrap();
    junction(&f.home.join("modules"), &moved);
    assert_eq!(f.reg.data_link_in_way(ID), Some(DataLink::Shared));
    std::fs::remove_dir_all(moved.join(ID)).unwrap();
    assert_eq!(
        f.reg.data_link_in_way(ID),
        None,
        "the delete never looked at it"
    );
}
