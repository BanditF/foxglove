// SPDX-License-Identifier: MIT
//! **Add to ribbon** and **Start with Hideout** as saved in hideout.toml (§7.3, v1.37): anything
//! unclear reads as empty, removing an app takes its choices with it, only the shell's click
//! handlers may write them, and only an added app can carry an entry Hideout keeps running.
//! Window-free.

use std::path::{Path, PathBuf};

use hideout_registry::{DevFlags, Registry};

#[path = "../../../tests/support/scratch.rs"]
mod scratch;
use scratch::Scratch;

const NOW: &str = "2026-11-19T12:00:00Z";
const ID: &str = "foxglove";

fn temp(name: &str) -> Scratch {
    Scratch::new("hideout-appswitch-tests", name)
}

struct Added {
    home: Scratch,
    _folder: Scratch,
    _install: Scratch,
    reg: Registry,
}

/// An added app with one entry Hideout can keep running (`web`) and one it only starts
/// (`window`). The "program" is a plain file in a scratch folder.
fn added(name: &str) -> Added {
    let install = temp(&format!("{name}-install"));
    std::fs::write(install.join("hub.exe"), b"program").unwrap();
    let exe = install
        .join("hub.exe")
        .display()
        .to_string()
        .replace('\\', "/");
    let folder = temp(&format!("{name}-manifest"));
    let text = format!(
        "id = \"{ID}\"\nname = \"Example\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
         family = \"foxglove\"\nhub = \"1.14\"\nrun = ['{exe}']\napi = {{ foxglove = \"1.0\" }}\n\
         permissions = [\"hub.notify\"]\n\n[[launch]]\nid = \"web\"\nrun = ['{exe}', 'serve']\n\
         hosted = true\naddress = \"http://localhost:43000/\"\n\n[[launch]]\nid = \"window\"\n\
         run = ['{exe}']\n"
    );
    std::fs::write(folder.join("module.toml"), text).unwrap();
    let home = temp(&format!("{name}-home"));
    let mut reg = Registry::open(&home, true).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    Added {
        home,
        _folder: folder,
        _install: install,
        reg,
    }
}

fn toml_of(home: &Path) -> String {
    std::fs::read_to_string(home.join("hideout.toml")).unwrap_or_default()
}

fn reopened(home: &Path) -> Registry {
    Registry::open_with(home, DevFlags::OFF).unwrap()
}

#[test]
fn a_ribbon_list_that_is_anything_but_app_ids_is_empty() {
    for (i, text) in [
        "",
        "[ribbon]\n",
        "[ribbon]\nadded = \"foxglove\"\n",
        "[ribbon]\nadded = true\n",
        "[ribbon]\nadded = [1]\n",
        "[ribbon]\nadded = [\"foxglove\", 2]\n",
        "[ribbon]\nadded = [\"foxglove\", \"..\\\\x\"]\n",
        "[ribbon]\nadded = [\"Not An Id\"]\n",
        "ribbon = 5\n",
        "ribbon = [\"foxglove\"]\n",
        "added = [\"foxglove\"]\n",
        "[ribbon]\nadded = [\"foxglove\"]\nthis is not toml",
    ]
    .into_iter()
    .enumerate()
    {
        let home = temp(&format!("ribbon-{i}"));
        std::fs::write(home.join("hideout.toml"), text).unwrap();
        // A file that stops the registry opening puts nothing on either.
        let reg = Registry::open_with(&home, DevFlags::OFF).ok();
        assert!(reg.is_none_or(|r| r.ribbon_added().is_empty()), "{text:?}");
    }
    let home = temp("ribbon-good");
    std::fs::write(
        home.join("hideout.toml"),
        "[ribbon]\nadded = [\"vulpes.b\", \"foxglove\", \"vulpes.b\"]\n",
    )
    .unwrap();
    assert_eq!(reopened(&home).ribbon_added(), ["vulpes.b", "foxglove"]);
}

#[test]
fn a_start_list_that_is_anything_but_entry_ids_is_empty() {
    for (i, text) in [
        "",
        "[modules.foxglove]\n",
        "[modules.foxglove]\nstart_with_hideout = \"web\"\n",
        "[modules.foxglove]\nstart_with_hideout = true\n",
        "[modules.foxglove]\nstart_with_hideout = [\"web\", 1]\n",
        "[modules.foxglove]\nstart_with_hideout = [\"web\", \"../x\"]\n",
        "[modules.other]\nstart_with_hideout = [\"web\"]\n",
        "[modules]\nfoxglove = 5\n",
        "modules = 5\n",
        "start_with_hideout = [\"web\"]\n",
        "[modules.foxglove]\nstart_with_hideout = [\"web\"]\nthis is not toml",
    ]
    .into_iter()
    .enumerate()
    {
        let home = temp(&format!("start-{i}"));
        std::fs::write(home.join("hideout.toml"), text).unwrap();
        let reg = Registry::open_with(&home, DevFlags::OFF).ok();
        assert!(
            reg.is_none_or(|r| r.starts_with_hideout(ID).is_empty()),
            "{text:?}"
        );
    }
}

#[test]
fn both_choices_are_saved_and_taken_back() {
    let mut a = added("saved");
    assert!(a.reg.ribbon_added().is_empty() && a.reg.starts_with_hideout(ID).is_empty());
    a.reg.set_ribbon_added(ID, true).unwrap();
    a.reg.set_ribbon_added(ID, true).unwrap();
    a.reg.set_start_with_hideout(ID, "web", true).unwrap();
    for reg in [&a.reg, &reopened(&a.home)] {
        assert_eq!(reg.ribbon_added(), [ID]);
        assert_eq!(reg.starts_with_hideout(ID), ["web"]);
    }
    // Neither choice allows anything.
    assert!(a.reg.permission_view(ID).unwrap().granted.is_empty());
    a.reg.set_ribbon_added(ID, false).unwrap();
    a.reg.set_start_with_hideout(ID, "web", false).unwrap();
    assert!(a.reg.ribbon_added().is_empty() && a.reg.starts_with_hideout(ID).is_empty());
    let text = toml_of(&a.home);
    assert!(
        !text.contains("added") && !text.contains("start_with_hideout"),
        "{text}"
    );
}

#[test]
fn only_an_entry_hideout_can_keep_running_can_be_set_to_start() {
    let mut a = added("refused");
    let before = toml_of(&a.home);
    for (id, entry) in [(ID, "window"), (ID, "nothing"), ("vulpes.gone", "web")] {
        assert!(
            a.reg.set_start_with_hideout(id, entry, true).is_err(),
            "{id} {entry}"
        );
    }
    assert!(a.reg.set_ribbon_added("vulpes.gone", true).is_err());
    assert_eq!(toml_of(&a.home), before);
    // Taking back always works, also for what is not there, and makes no table.
    a.reg
        .set_start_with_hideout("vulpes.gone", "web", false)
        .unwrap();
    a.reg.set_ribbon_added("vulpes.gone", false).unwrap();
    let text = toml_of(&a.home);
    assert!(
        !text.contains("vulpes.gone") && !text.contains("ribbon"),
        "{text}"
    );
}

#[test]
fn lines_that_are_not_tables_are_left_as_they_are() {
    let mut a = added("odd");
    for (text, ribbon, start) in [
        ("ribbon = 5\n", true, false),
        ("modules = 5\n", false, true),
        ("[modules]\nfoxglove = 5\n", false, true),
    ] {
        std::fs::write(a.home.join("hideout.toml"), text).unwrap();
        if ribbon {
            assert!(a.reg.set_ribbon_added(ID, true).is_err(), "{text}");
            assert!(a.reg.ribbon_added().is_empty());
        }
        if start {
            assert!(
                a.reg.set_start_with_hideout(ID, "web", true).is_err(),
                "{text}"
            );
            assert!(a.reg.starts_with_hideout(ID).is_empty());
        }
        assert_eq!(toml_of(&a.home), text);
    }
    // A list that read as empty is replaced by what the user chose; the rest stays.
    std::fs::write(
        a.home.join("hideout.toml"),
        "[ribbon]\nadded = [1]\nother = true\n",
    )
    .unwrap();
    a.reg.set_ribbon_added(ID, true).unwrap();
    assert_eq!(reopened(&a.home).ribbon_added(), [ID]);
    assert!(toml_of(&a.home).contains("other = true"));
}

#[test]
fn removing_an_app_takes_its_choices_with_it() {
    let mut a = added("removed");
    std::fs::write(
        a.home.join("hideout.toml"),
        "[ribbon]\nadded = [\"vulpes.other\"]\n\n[modules.\"vulpes.other\"]\n\
         start_with_hideout = [\"web\"]\n",
    )
    .unwrap();
    a.reg = Registry::open(&a.home, true).unwrap();
    a.reg.set_ribbon_added(ID, true).unwrap();
    a.reg.set_start_with_hideout(ID, "web", true).unwrap();
    a.reg.remove(ID).unwrap();
    for reg in [&a.reg, &reopened(&a.home)] {
        assert_eq!(reg.ribbon_added(), ["vulpes.other"]);
        assert!(reg.starts_with_hideout(ID).is_empty());
        assert_eq!(reg.starts_with_hideout("vulpes.other"), ["web"]);
    }
}

/// What must hold (F14): a saved Start with Hideout is for the program and arguments the user
/// saw. Registering the same app again keeps it; an entry whose `run` changed loses it, and so
/// does every entry of an app added afresh (another program under the id).
#[test]
fn a_registration_drops_a_start_wish_that_went_stale() {
    let mut a = added("stale");
    let folder = a._folder.to_path_buf();
    a.reg.set_start_with_hideout(ID, "web", true).unwrap();
    // The same again: kept.
    a.reg
        .register_adopted(&folder, NOW, &|_, _| Ok(()))
        .unwrap();
    assert_eq!(reopened(&a.home).starts_with_hideout(ID), ["web"]);
    // Other arguments for `web`: dropped.
    let text = std::fs::read_to_string(folder.join("module.toml")).unwrap();
    let changed = text.replace("'serve']", "'serve', '--open']");
    assert_ne!(changed, text);
    std::fs::write(folder.join("module.toml"), &changed).unwrap();
    a.reg
        .register_adopted(&folder, NOW, &|_, _| Ok(()))
        .unwrap();
    assert!(reopened(&a.home).starts_with_hideout(ID).is_empty());
    // Set again, then another program under the id: dropped.
    let mut reg = reopened(&a.home);
    reg.set_start_with_hideout(ID, "web", true).unwrap();
    let other = temp("stale-other");
    std::fs::write(other.join("hub.exe"), b"another program").unwrap();
    let old_exe = a
        ._install
        .join("hub.exe")
        .display()
        .to_string()
        .replace('\\', "/");
    let new_exe = other
        .join("hub.exe")
        .display()
        .to_string()
        .replace('\\', "/");
    std::fs::write(
        folder.join("module.toml"),
        changed.replace(&old_exe, &new_exe),
    )
    .unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    assert!(reopened(&a.home).starts_with_hideout(ID).is_empty());
}

/// A `service` app that arrives as a folder (sideload here, and so also a catalog copy) may not
/// declare an entry at all; only an app file being added may (§3).
#[test]
fn an_installed_service_app_may_not_declare_an_entry() {
    let folder = temp("service-folder");
    std::fs::write(folder.join("svc.exe"), b"x").unwrap();
    std::fs::write(
        folder.join("module.toml"),
        "id = \"vulpes.gadget\"\nname = \"Gadget\"\nversion = \"0.1.0\"\nkind = \"service\"\n\
         family = \"vulpes\"\nhub = \"1.14\"\nrun = [\"svc.exe\"]\npermissions = []\n\n\
         [[launch]]\nid = \"web\"\nrun = [\"svc.exe\"]\nhosted = true\n",
    )
    .unwrap();
    let home = temp("service-home");
    let mut reg = Registry::open(&home, true).unwrap();
    let e = reg.install(&folder, NOW, &|_, _| Ok(())).unwrap_err();
    assert_eq!(e.id(), Some("manifest.launch"), "{e}");
    assert!(reg.manifest("vulpes.gadget").is_none());
}

/// Every line of shipped Rust that names a writer of either choice: the registry's own two
/// layers and the shell's click handler. Nothing else may: no router method, app request, pipe
/// or lab verb, command line, adoption, update or installer step.
#[test]
fn only_the_listed_lines_write_the_two_choices() {
    /// The lines outside comments and outside a file's own test modules (rustfmt closes one
    /// with a brace at the start of a line).
    fn shipped(text: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let (mut test_only, mut inside) = (false, false);
        for l in text.lines() {
            if inside {
                inside = l != "}";
                continue;
            }
            if test_only && is_module(l) && l.ends_with('{') {
                (test_only, inside) = (false, true);
                continue;
            }
            test_only = l.starts_with("#[cfg(test)]") || l.starts_with("#[cfg(all(test");
            if !l.trim_start().starts_with("//") {
                out.push(l);
            }
        }
        out
    }
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                if e.file_name() != "target" && e.file_name() != "tests" {
                    walk(&p, out);
                }
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    fn is_module(l: &str) -> bool {
        l.starts_with("mod ") || l.starts_with("pub(crate) mod ")
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for top in ["crates", "app"] {
        walk(&root.join(top), &mut files);
    }
    assert!(files.len() > 100, "the sources were not found");
    for writer in ["set_ribbon_added", "set_start_with_hideout"] {
        let mut found: Vec<(String, usize)> = files
            .iter()
            .filter_map(|f| {
                let text = std::fs::read_to_string(f).ok()?;
                let n = shipped(&text)
                    .iter()
                    .map(|l| l.matches(writer).count())
                    .sum::<usize>();
                let name = f.strip_prefix(&root).ok()?.display().to_string();
                (n > 0).then(|| (name.replace('\\', "/"), n))
            })
            .collect();
        found.sort();
        let want = [
            // The definition and the call into the file layer, twice (disk and memory).
            ("crates/hideout-registry/src/app_switches.rs", 3),
            // The definition of the file layer.
            ("crates/hideout-registry/src/hub_config.rs", 1),
            // The shell's click handler (slice 8 F15): `Save::run`, for a click on the host
            // strip (Add to ribbon, Start with Hideout) or an Apps row's menu.
            ("crates/hideout/src/host_ui.rs", 1),
        ];
        let want: Vec<(String, usize)> = want.iter().map(|(f, n)| (f.to_string(), *n)).collect();
        assert_eq!(found, want, "{writer}");
    }
}
