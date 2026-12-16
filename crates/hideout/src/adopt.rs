// SPDX-License-Identifier: MIT
//! `hideout.exe --adopt <folder>` (#1117): registers an `adopted` module, an install the hub did
//! not make (Arete's `arete hub` today), and exits. It opens no window and starts nothing.
//!
//! `<folder>` holds the module's `module.toml` with `kind = "adopted"`, an absolute `run[0]` that
//! is this PC's real program, and `hub` it needs. Nothing here knows any module: which program
//! and which id is data in that file. The registry copies the manifest into the hub's own
//! record and reads nothing at the external path beyond its existence ([`register_adopted`]). A
//! running hub notices the new inventory (`inventory_watch`) and shows the module's tile and
//! page; registering again updates the version and keeps the grants. When the app is not the
//! one listed under its id, the secrets saved earlier under that id are set aside first; if that
//! fails, nothing is registered. Any failure after such a try says they may have been set aside.
//!
//! [`register_adopted`]: hideout_registry::Registry::register_adopted

use std::cell::Cell;
use std::path::Path;

use hideout_contract::module::{Context, Module};
use hideout_registry::{secrets_addition, Failure, Registry, SetAside};

/// [`run`]'s whole answer when secrets saved earlier under the app's id couldn't be set aside.
pub const NOT_SET_ASIDE: &str = "Hideout couldn't set aside secrets saved earlier under this \
    app's name, so nothing was added or updated. Run this again, then enter the app's secrets \
    again. If you keep the earlier one, enter any it says aren't saved. If this keeps \
    happening, restart the PC, then run it again.";

/// [`run`]'s whole answer when those secrets may have been set aside but the registration then
/// failed: the list of apps couldn't be saved, or a later step did not finish.
pub const ASIDE_NOT_SAVED: &str = "Hideout couldn't save its list of apps, so nothing was added \
    or updated, but secrets saved earlier under this app's name may have been set aside. Run \
    this again, then enter the app's secrets again. If you keep the earlier one, enter any it \
    says aren't saved. If this keeps happening, restart the PC, then run it again.";

/// [`command`]'s second line, for an app that was listed and won't be handed what was saved.
pub const SECRETS_NOT_USED: &str = "If you saved secrets for this app, Hideout won't use them \
    now. Enter them again, also if you go back to the earlier one.";

/// The file `--adopt` leaves in the hub folder once it tried to set earlier secrets aside
/// (#1553). It is empty: it names no app. A running hub's folder watch sees it, takes it away
/// and has every app's settings form ask again which secrets are saved.
pub const RECHECK_MARKER: &str = "secrets-recheck";

/// What `--adopt` prints when it registers: [`run`]'s line, then [`SECRETS_NOT_USED`] when the
/// app was listed already and now has another addition (`hideout_registry::secrets_addition`).
/// A try at setting secrets aside, however it ended, leaves [`RECHECK_MARKER`].
pub fn command(
    home: &Path,
    folder: &Path,
    now: &str,
    set_aside: SetAside,
) -> Result<Vec<String>, String> {
    // The app the folder names and its addition, while it is listed.
    let before = named_in(folder).and_then(|id| {
        let addition = secrets_addition(home, &id).ok()?;
        Some((id, addition))
    });
    let tried = Cell::new(false);
    let noted = |id: &str, keep: &str| {
        tried.set(true);
        set_aside(id, keep)
    };
    let ran = run(home, folder, now, &noted);
    // Last, so that the hub asks once the values have moved.
    if tried.get() {
        if let Err(e) = mark_recheck(home) {
            log::warn!("adopt: a running hub was not told to ask about secrets again: {e}");
        }
    }
    let mut lines = vec![ran?];
    let changed =
        before.is_some_and(|(id, was)| secrets_addition(home, &id).is_ok_and(|is| is != was));
    if changed {
        lines.push(SECRETS_NOT_USED.to_string());
    }
    Ok(lines)
}

/// Writes [`RECHECK_MARKER`] into the hub folder `home` by a temp file and a rename, with the
/// folder's private rights.
fn mark_recheck(home: &Path) -> std::io::Result<()> {
    hideout_acl::create_private_dir_all(home)?;
    hideout_acl::write_replace(&home.join(RECHECK_MARKER), b"")
}

/// The id the app file in `folder` names, if it can be read.
fn named_in(folder: &Path) -> Option<String> {
    let text = std::fs::read_to_string(folder.join("module.toml")).ok()?;
    Module::parse(&text, &Context::default()).ok().map(|m| m.id)
}

/// Registers the adopted module in `folder` into the hub folder `home`. The answer is the line
/// to print: the module's id and version, or why it was refused. `set_aside` is how the secrets
/// saved earlier under the id are set aside ([`SetAside`]); when it fails the answer is
/// [`NOT_SET_ASIDE`], and [`ASIDE_NOT_SAVED`] when anything else fails once it was tried.
pub fn run(home: &Path, folder: &Path, now: &str, set_aside: SetAside) -> Result<String, String> {
    let text = std::fs::read_to_string(folder.join("module.toml"))
        .map_err(|e| format!("{}: {e}", folder.join("module.toml").display()))?;
    let module =
        Module::parse(&text, &Context::default()).map_err(|e| format!("module.toml: {e}"))?;
    let id = module.id;
    // The program must be on one of this PC's fixed drives: the text and drive type first (no
    // file is touched for a share or a mapped drive), then the resolved path. (Where on those
    // drives is the app's own business: a manifest may sit apart from its program.)
    if let Some(run0) = module.run.as_ref().and_then(|r| r.first()) {
        let run0 = Path::new(run0);
        let local = |p: &str| hideout_registry::permission::on_local_fixed_drive(p);
        let resolved = hideout_registry::keyboard::canonical_path(run0);
        if !local(&run0.to_string_lossy()) || resolved.as_deref().is_ok_and(|c| !local(c)) {
            return Err(format!(
                "run {} is not on a local drive of this PC",
                run0.display()
            ));
        }
    }
    let mut reg = Registry::open_from_env(home).map_err(|e| format!("registry not read: {e}"))?;
    // Whether setting earlier secrets aside was tried: a later failure must not read as if
    // nothing had moved.
    let tried = Cell::new(false);
    let noted = |id: &str, keep: &str| {
        tried.set(true);
        set_aside(id, keep)
    };
    let m = reg
        .register_adopted(folder, now, &noted)
        .map_err(|e| match e {
            Failure::SecretsNotSetAside(_) => NOT_SET_ASIDE.to_string(),
            Failure::SecretsAsideNotSaved(_) => ASIDE_NOT_SAVED.to_string(),
            e if tried.get() => {
                log::warn!("adopt: {id}: not registered after setting secrets aside: {e}");
                ASIDE_NOT_SAVED.to_string()
            }
            e => format!("not registered: {e}"),
        })?;
    Ok(format!(
        "registered {id} {} (installed separately)",
        m.version
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-11-12T08:00:00Z";

    /// Sets or clears the read-only attribute of `path`: a save can't replace a read-only list.
    fn read_only(path: &std::path::Path, on: bool) {
        let mut perm = std::fs::metadata(path).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(on);
        std::fs::set_permissions(path, perm).unwrap();
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let d =
            crate::scratch::temp_dir().join(format!("hideout-adopt-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn folder(name: &str, kind: &str, exe: &Path) -> std::path::PathBuf {
        let dir = temp(name);
        let exe = exe.display().to_string().replace('\\', "/");
        let text = format!(
            "id = \"vulpes\"\nname = \"AI\"\nversion = \"0.1.0\"\nkind = \"{kind}\"\n\
             family = \"vulpes\"\nhub = \"1.1\"\nrun = ['{exe}', 'hub']\n\
             api = {{ vulpes = \"1.0\" }}\n[activation]\non = [\"open\", \"call\"]\n"
        );
        std::fs::write(dir.join("module.toml"), text).unwrap();
        dir
    }

    /// The verb registers any adopted module from its folder: the path is the file's, nothing
    /// is Arete-specific. Registering again is an update; a missing program, another kind or
    /// no manifest is refused with a sentence and records nothing.
    #[test]
    fn registers_an_adopted_module_by_its_folder_and_refuses_the_rest() {
        let home = temp("home");
        let install = temp("install");
        let exe = install.join("tool.exe");
        std::fs::write(&exe, b"x").unwrap();
        let ok = folder("ok", "adopted", &exe);
        let aside: SetAside = &|_, _| Ok(());
        assert_eq!(
            run(&home, &ok, NOW, aside).unwrap(),
            "registered vulpes 0.1.0 (installed separately)"
        );
        let reg = Registry::open_from_env(&home).unwrap();
        assert!(reg.inventory.modules.contains_key("vulpes"));
        drop(reg);
        // Again: an update, not an error.
        assert!(run(&home, &ok, NOW, aside).is_ok());
        // The program isn't there.
        let gone = folder("gone", "adopted", &install.join("missing.exe"));
        let e = run(&temp("home2"), &gone, NOW, aside).unwrap_err();
        assert!(e.starts_with("not registered: "), "{e}");
        // Not an adopted manifest.
        let svc = folder("svc", "service", &exe);
        assert!(run(&temp("home3"), &svc, NOW, aside).is_err());
        // A program on a share (or any drive that is not a local fixed one) is refused before
        // it is looked at, and nothing is recorded.
        let share = folder("share", "adopted", Path::new(r"\\srv\x\tool.exe"));
        let h = temp("home5");
        let e = run(&h, &share, NOW, aside).unwrap_err();
        assert!(e.contains("not on a local drive"), "{e}");
        let reg = Registry::open_from_env(&h).unwrap();
        assert!(reg.inventory.modules.is_empty());
        // No manifest in the folder.
        let e = run(&temp("home4"), &temp("empty"), NOW, aside).unwrap_err();
        assert!(e.contains("module.toml"), "{e}");
    }

    /// When the earlier secrets can't be set aside the answer is exactly the sentence that says
    /// so and what to run again, and the list names no new app.
    #[test]
    fn a_failed_set_aside_is_refused_in_its_own_words() {
        let home = temp("aside-home");
        let install = temp("aside-install");
        let exe = install.join("tool.exe");
        std::fs::write(&exe, b"x").unwrap();
        let ok = folder("aside-ok", "adopted", &exe);
        let fails: SetAside = &|_, _| Err("the store can't be listed".to_string());
        assert_eq!(run(&home, &ok, NOW, fails), Err(NOT_SET_ASIDE.to_string()));
        assert_eq!(
            command(&home, &ok, NOW, fails),
            Err(NOT_SET_ASIDE.to_string())
        );
        let reg = Registry::open_from_env(&home).unwrap();
        assert!(reg.inventory.modules.is_empty());
        assert_eq!(
            NOT_SET_ASIDE,
            "Hideout couldn't set aside secrets saved earlier under this app's name, so \
             nothing was added or updated. Run this again, then enter the app's secrets again. \
             If you keep the earlier one, enter any it says aren't saved. If this keeps \
             happening, restart the PC, then run it again."
        );
    }

    /// When the list can't be saved once the earlier secrets are set aside, the answer says
    /// they may have been, to enter them again and to run it again; the record stays.
    #[test]
    fn a_list_not_saved_after_setting_aside_is_refused_in_its_own_words() {
        let home = temp("unsaved-home");
        let install = temp("unsaved-install");
        let (one, two) = (install.join("one.exe"), install.join("two.exe"));
        std::fs::write(&one, b"1").unwrap();
        std::fs::write(&two, b"2").unwrap();
        let aside: SetAside = &|_, _| Ok(());
        run(&home, &folder("unsaved-one", "adopted", &one), NOW, aside).unwrap();
        let list = std::fs::read(home.join("inventory.json")).unwrap();
        // A list that is read only, so that the save fails.
        let in_the_way = home.join("inventory.json");
        let moves = |_: &str, _: &str| -> Result<(), String> {
            read_only(&in_the_way, true);
            Ok(())
        };
        let other = folder("unsaved-two", "adopted", &two);
        assert_eq!(
            command(&home, &other, NOW, &moves),
            Err(ASIDE_NOT_SAVED.to_string())
        );
        assert_eq!(std::fs::read(home.join("inventory.json")).unwrap(), list);
        read_only(&in_the_way, false);
        assert_eq!(
            ASIDE_NOT_SAVED,
            "Hideout couldn't save its list of apps, so nothing was added or updated, but \
             secrets saved earlier under this app's name may have been set aside. Run this \
             again, then enter the app's secrets again. If you keep the earlier one, enter any \
             it says aren't saved. If this keeps happening, restart the PC, then run it again."
        );
    }

    /// Anything that fails once the earlier secrets were tried to be set aside says they may
    /// have been, not only a list that can't be saved right then (#1553).
    #[test]
    fn a_failure_after_setting_aside_says_they_may_have_moved() {
        let home = temp("late-home");
        let install = temp("late-install");
        let (one, two) = (install.join("one.exe"), install.join("two.exe"));
        std::fs::write(&one, b"1").unwrap();
        std::fs::write(&two, b"2").unwrap();
        let calls = Cell::new(0);
        let counts = |_: &str, _: &str| -> Result<(), String> {
            calls.set(calls.get() + 1);
            Ok(())
        };
        run(&home, &folder("late-one", "adopted", &one), NOW, &counts).unwrap();
        // The same id from another program, as a new version.
        let other = folder("late-two", "adopted", &two);
        let file = other.join("module.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace("0.1.0", "0.2.0")).unwrap();
        let reg = Registry::open_from_env(&home).unwrap();
        let id = reg.inventory.modules.keys().next().unwrap().clone();
        // A file where the new version's folder goes, so that making the folder fails.
        let in_the_way = reg.module_dir(&id, "0.2.0");
        drop(reg);
        std::fs::write(&in_the_way, b"x").unwrap();
        calls.set(0);
        assert_eq!(
            run(&home, &other, NOW, &counts),
            Err(ASIDE_NOT_SAVED.to_string())
        );
        // Both passes ran: before the list was saved with the new addition, and after.
        assert_eq!(calls.get(), 2);
        let reg = Registry::open_from_env(&home).unwrap();
        assert_eq!(reg.inventory.modules[&id].version, "0.1.0");
        drop(reg);
        // The same when the list can't be saved at the very end: the folder where the save
        // writes its new file appears only after the second pass began.
        std::fs::remove_file(&in_the_way).unwrap();
        let tmp = home.join("inventory.json");
        calls.set(0);
        let blocks = |_: &str, _: &str| -> Result<(), String> {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                read_only(&tmp, true);
            }
            Ok(())
        };
        assert_eq!(
            run(&home, &other, NOW, &blocks),
            Err(ASIDE_NOT_SAVED.to_string())
        );
        assert_eq!(calls.get(), 2);
        read_only(&tmp, false);
        let reg = Registry::open_from_env(&home).unwrap();
        assert_eq!(reg.inventory.modules[&id].version, "0.1.0");
    }

    /// A refusal before any set-aside keeps its own words and never tries one.
    #[test]
    fn a_refusal_before_the_set_aside_keeps_its_own_words() {
        let home = temp("early-home");
        let missing = temp("early-install").join("missing.exe");
        let gone = folder("early-gone", "adopted", &missing);
        let calls = Cell::new(0);
        let counts = |_: &str, _: &str| -> Result<(), String> {
            calls.set(calls.get() + 1);
            Ok(())
        };
        let e = run(&home, &gone, NOW, &counts).unwrap_err();
        assert!(e.starts_with("not registered: "), "{e}");
        assert_eq!(calls.get(), 0);
    }

    /// `--adopt` leaves the empty marker for a running hub whenever it tried to set secrets
    /// aside, whether or not that worked, and none for a refusal before the try (#1553).
    #[test]
    fn a_try_at_setting_aside_leaves_the_marker_for_the_hub() {
        let install = temp("mark-install");
        let exe = install.join("tool.exe");
        std::fs::write(&exe, b"x").unwrap();
        let ok = folder("mark-ok", "adopted", &exe);
        let fails: SetAside = &|_, _| Err("the store can't be listed".to_string());
        let works: SetAside = &|_, _| Ok(());
        for (name, aside) in [("mark-fails", fails), ("mark-works", works)] {
            let home = temp(name);
            let _ = command(&home, &ok, NOW, aside);
            let marker = std::fs::read(home.join(RECHECK_MARKER)).expect(name);
            assert!(marker.is_empty(), "{name}");
            assert!(!home.join(format!("{RECHECK_MARKER}.tmp")).exists());
        }
        // Refused before any try: no marker.
        let home = temp("mark-early");
        let gone = folder("mark-gone", "adopted", &install.join("missing.exe"));
        assert!(command(&home, &gone, NOW, works).is_err());
        assert!(!home.join(RECHECK_MARKER).exists());
    }

    /// `--adopt` says saved secrets won't be used only for an app that was listed and now has
    /// another addition: not for a first add, not for the same app again.
    #[test]
    fn the_second_line_is_for_a_listed_app_that_changed() {
        let home = temp("line-home");
        let install = temp("line-install");
        let (one, two) = (install.join("one.exe"), install.join("two.exe"));
        std::fs::write(&one, b"1").unwrap();
        std::fs::write(&two, b"2").unwrap();
        let aside: SetAside = &|_, _| Ok(());
        let first = folder("line-one", "adopted", &one);
        let line = "registered vulpes 0.1.0 (installed separately)";
        assert_eq!(command(&home, &first, NOW, aside).unwrap(), [line]);
        assert_eq!(command(&home, &first, NOW, aside).unwrap(), [line]);
        let other = folder("line-two", "adopted", &two);
        assert_eq!(
            command(&home, &other, NOW, aside).unwrap(),
            [line, SECRETS_NOT_USED]
        );
        assert_eq!(
            SECRETS_NOT_USED,
            "If you saved secrets for this app, Hideout won't use them now. Enter them again, \
             also if you go back to the earlier one."
        );
    }
}
