// SPDX-License-Identifier: MIT
//! "Remove from Hideout" through the real driver (product slice 6): a module that runs is
//! stopped first and then removed from the registry (its folder under `modules\` goes, nothing
//! else); one that doesn't run is removed at once. Windowless: a copy of `ping.exe` installed as
//! a developer-mode module; every process the test starts is ended by its handle.
#![cfg(windows)]
// It turns on lab mode, developer mode or unsigned sideload from the environment, which only a
// build with `lab-switches` reads: the installed build (no feature) has no such test.
#![cfg(feature = "lab-switches")]

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hideout_registry::inventory::Inventory;
use hideout_registry::{secrets_addition, Registry};
use hideout_router::secrets::{MemorySecrets, SecretStore};
use hideout_router::server::Hub;
use hideout_router::{Router, Settings};
use hideout_supervisor::data_choice::{DataChoice, DataRule};
use hideout_supervisor::driver::{set_launch_hook, NotFinished, Supervisor};
use hideout_supervisor::win::Process;

const NOW: &str = "2026-11-19T00:00:00Z";

fn home_with(id: &str, enabled: bool) -> PathBuf {
    home_with_policy(id, enabled, None)
}

/// [`home_with`] whose manifest says `[lifecycle] data = "<policy>"` when one is given.
fn home_with_policy(id: &str, enabled: bool, policy: Option<&str>) -> PathBuf {
    std::env::set_var("HIDEOUT_DEV_UNSIGNED", "1");
    let base = crate::scratch::temp_dir().join(format!("hideout-rm-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let folder = base.join("src");
    std::fs::create_dir_all(&folder).unwrap();
    let windir = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    std::fs::copy(
        Path::new(&windir).join("System32").join("PING.EXE"),
        folder.join("ping.exe"),
    )
    .unwrap();
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{id}\"\nname = \"Gone\"\nversion = \"0.1.0\"\nkind = \"service\"\n\
             family = \"third-party\"\nhub = \"1.0\"\nvisibility = \"private\"\n\
             run = [\"ping.exe\", \"-n\", \"60\", \"127.0.0.1\"]\n{}",
            policy.map_or(String::new(), |p| format!("[lifecycle]\ndata = \"{p}\"\n"))
        ),
    )
    .unwrap();
    let home = base.join("home");
    let mut reg = Registry::open(&home, true).unwrap();
    reg.install(&folder, NOW, &|_, _| Ok(())).unwrap();
    reg.set_enabled(id, enabled).unwrap();
    home
}

/// The default folder's credential name for an app added before additions were recorded.
fn target(id: &str, name: &str) -> String {
    hideout_router::secrets::target("Hideout", id, None, name)
}

/// Secrets in memory the test can look at after the router took the store. Never the user's
/// own credential store. While the second field is set, deleting them fails.
#[derive(Clone, Default)]
struct Saved(Arc<Mutex<MemorySecrets>>, Arc<AtomicBool>);

impl SecretStore for Saved {
    fn get(&self, target: &str) -> Option<String> {
        self.0.lock().unwrap().get(target)
    }
    fn set(&mut self, target: &str, value: Option<&str>) -> Result<(), String> {
        self.0.lock().unwrap().set(target, value)
    }
    fn remove_all(&mut self, root: &str, module: &str) -> Result<(), String> {
        if self.1.load(Ordering::SeqCst) {
            return Err("the store refused".into());
        }
        self.0.lock().unwrap().remove_all(root, module)
    }
    fn set_aside(&mut self, root: &str, module: &str, keep: &str) -> Result<(), String> {
        self.0.lock().unwrap().set_aside(root, module, keep)
    }
}

impl Saved {
    fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.0.lock().unwrap().0.keys().cloned().collect();
        v.sort();
        v
    }
}

fn hub_with(saved: &Saved) -> Hub {
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.set_secret_store(Box::new(saved.clone()));
    let (events, _rx) = mpsc::channel();
    Hub::new(router, events)
}

fn hub() -> Hub {
    hub_with(&Saved::default())
}

fn installed(home: &Path, id: &str) -> bool {
    Registry::open(home, true)
        .unwrap()
        .inventory
        .modules
        .contains_key(id)
}

#[test]
fn a_running_module_is_stopped_first_and_then_removed() {
    let id = format!("example.lab.rm-run-{}", std::process::id());
    let home = home_with(&id, true);
    let sup = Supervisor::start(&home, hub());
    let pid = sup.pid(&id).expect("the module was not started");
    let proc = Process::open(pid).unwrap();
    assert!(installed(&home, &id));
    let (tx, done) = mpsc::channel();
    sup.set_remove_done(std::sync::Arc::new(move |id: &str, r| {
        let _ = tx.send((id.to_string(), r));
    }));

    sup.remove(&id, None).unwrap();
    // Stopped (the handle's wait is the event), then removed when its instance ends.
    let _ = proc.wait();
    assert!(!proc.running(), "the module was not stopped");
    // The driver says when it is gone (an event, no polling).
    let (who, result) = done.recv_timeout(Duration::from_secs(30)).expect("no end");
    assert_eq!((who.as_str(), result), (id.as_str(), Ok(())));
    assert!(!installed(&home, &id), "still in the inventory");
    assert!(!home.join("modules").join(&id).exists());
    assert!(!sup.knows(&id));
    // It never comes back: nothing restarts it.
    assert_eq!(sup.pid(&id), None);
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// What must hold: a removed app's stored secrets never reach a later app with the same id.
/// Remove deletes every secret stored for it, also under a name it no longer declares, and
/// leaves another app's alone.
#[test]
fn removing_a_module_deletes_the_secrets_stored_for_it_and_no_others() {
    let id = format!("example.lab.rm-secrets-{}", std::process::id());
    let other = format!("{id}x");
    let home = home_with(&id, false);
    let mut saved = Saved::default();
    for t in [
        target(&id, "token"),
        target(&id, "a name from an older version"),
        target(&other, "token"),
    ] {
        saved.set(&t, Some("v")).unwrap();
    }
    let sup = Supervisor::start(&home, hub_with(&saved));
    sup.remove(&id, None).unwrap();
    assert!(!installed(&home, &id));
    assert_eq!(saved.names(), [target(&other, "token")]);
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// A secret saved for `id` and then set aside, as when another app takes the id: the retired
/// name it is under now.
fn set_aside_one(saved: &mut Saved, root: &str, id: &str, name: &str) -> String {
    let current = hideout_router::secrets::target(root, id, None, name);
    saved.set(&current, Some("earlier")).unwrap();
    saved.set_aside(root, id, "keep").unwrap();
    let retired = format!("{root}-retired/{id}/");
    let names = saved.names();
    assert!(!names.contains(&current), "{names:?}");
    names
        .into_iter()
        .find(|n| n.starts_with(&retired) && n.ends_with(&format!("/{name}")))
        .expect("a retired entry")
}

/// What must hold: Remove deletes the secrets set aside for the app too, and leaves another
/// app's set-aside ones.
#[test]
fn removing_a_module_deletes_the_secrets_set_aside_for_it() {
    let id = format!("example.lab.rm-retired-{}", std::process::id());
    let other = format!("{id}x");
    let home = home_with(&id, false);
    let mut saved = Saved::default();
    set_aside_one(&mut saved, "Hideout", &id, "token");
    let theirs = set_aside_one(&mut saved, "Hideout", &other, "token");
    saved.set(&target(&id, "token"), Some("v")).unwrap();
    let sup = Supervisor::start(&home, hub_with(&saved));
    sup.remove(&id, None).unwrap();
    assert_eq!(saved.names(), [theirs]);
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// What must hold: finishing a removal deletes the set-aside secrets too, and while they can't be
/// deleted it says the secrets are kept.
#[test]
fn finishing_a_removal_deletes_the_secrets_set_aside() {
    let id = format!("example.lab.rm-retired-finish-{}", std::process::id());
    let (home, mut saved, _) = half_removed(&id);
    let retired = set_aside_one(&mut saved, "Hideout", &id, "older");
    let sup = Supervisor::start(&home, hub_with(&saved));
    saved.1.store(true, Ordering::SeqCst);
    assert_eq!(
        sup.finish_removal(&id, false, None),
        Err(NotFinished::SecretsKept("the store refused".into()))
    );
    assert!(saved.names().contains(&retired));
    saved.1.store(false, Ordering::SeqCst);
    assert_eq!(sup.finish_removal(&id, false, None), Ok(()));
    assert!(saved.names().is_empty(), "{:?}", saved.names());
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// What must hold: Remove in a hub on another folder deletes that hub's own secrets for the
/// app and no others: the installed hub's secrets for the same app stay.
#[test]
fn removing_in_a_hub_on_another_folder_deletes_only_that_hubs_secrets() {
    use hideout_router::secrets::target as named;
    let id = format!("example.lab.rm-suffix-{}", std::process::id());
    let other = format!("{id}x");
    let home = home_with(&id, false);
    let suffix = ".0123456789abcdef";
    let root = format!("Hideout{suffix}");
    let mut saved = Saved::default();
    let mut kept = vec![
        target(&id, "token"),
        named("Hideout", &id, Some("a1"), "token"),
        named(&root, &other, None, "token"),
    ];
    let ours = [
        named(&root, &id, None, "token"),
        named(&root, &id, Some("a1"), "token"),
    ];
    for t in kept.iter().chain(&ours) {
        saved.set(t, Some("v")).unwrap();
    }
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.keep_secrets(
        Box::new(saved.clone()),
        &home,
        suffix,
        Box::new(|_| Ok(None)),
    );
    let (events, _rx) = mpsc::channel();
    let sup = Supervisor::start(&home, Hub::new(router, events));
    sup.remove(&id, None).unwrap();
    assert!(!installed(&home, &id));
    kept.sort();
    assert_eq!(saved.names(), kept);
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// What must hold: once the app's record is gone its stored secrets are deleted, also when the
/// rest of Remove failed (here a file of its copy is in use).
#[test]
fn a_remove_that_fails_after_the_record_went_still_deletes_the_secrets() {
    use std::os::windows::fs::OpenOptionsExt;
    let id = format!("example.lab.rm-late-{}", std::process::id());
    let home = home_with(&id, false);
    let mut saved = Saved::default();
    saved.set(&target(&id, "token"), Some("v")).unwrap();
    let copy = home
        .join("modules")
        .join(&id)
        .join("0.1.0")
        .join("ping.exe");
    // Held with no sharing, so the copy can't be deleted while this is open.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&copy)
        .expect("the installed copy");
    let sup = Supervisor::start(&home, hub_with(&saved));
    assert!(sup.remove(&id, None).is_err(), "the copy was in use");
    assert!(!installed(&home, &id));
    assert!(saved.names().is_empty());
    drop(held);
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

#[test]
fn a_module_that_is_off_is_removed_at_once_and_a_second_remove_finds_nothing() {
    let id = format!("example.lab.rm-off-{}", std::process::id());
    let home = home_with(&id, false);
    let sup = Supervisor::start(&home, hub());
    assert_eq!(sup.pid(&id), None);
    sup.remove(&id, None).unwrap();
    assert!(!installed(&home, &id));
    assert!(!home.join("modules").join(&id).exists());
    assert!(sup.remove(&id, None).is_err());
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// What must hold: finishing a removal deletes the secrets the failed Remove left, also while
/// the rest still fails, and then the leftover copy.
#[test]
fn finishing_a_removal_forgets_the_secrets_and_the_leftover_copy() {
    use std::os::windows::fs::OpenOptionsExt;
    let id = format!("example.lab.rm-finish-{}", std::process::id());
    let home = home_with(&id, false);
    let mut saved = Saved::default();
    saved.set(&target(&id, "token"), Some("v")).unwrap();
    let copy = home
        .join("modules")
        .join(&id)
        .join("0.1.0")
        .join("ping.exe");
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&copy)
        .expect("the installed copy");
    // The record goes without anything deleting the secrets.
    assert!(Registry::open(&home, true).unwrap().remove(&id).is_err());
    drop(held);
    let settings = home.join("hideout.toml");
    let good = std::fs::read(&settings).unwrap();
    let sup = Supervisor::start(&home, hub_with(&saved));
    std::fs::write(&settings, "not = [settings").unwrap();
    assert!(matches!(
        sup.finish_removal(&id, false, None),
        Err(NotFinished::Other(_))
    ));
    assert!(saved.names().is_empty());
    assert!(copy.is_file());
    std::fs::write(&settings, good).unwrap();
    sup.finish_removal(&id, false, None).unwrap();
    assert!(!home.join("modules").join(&id).exists());
    sup.finish_removal(&id, false, None).unwrap();
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// What must hold: finishing a removal is refused for an app that runs or is still listed, and
/// its secrets stay.
#[test]
fn finishing_a_removal_is_refused_for_a_running_or_listed_app() {
    for (name, on) in [("on", true), ("off", false)] {
        let id = format!("example.lab.rm-nofinish-{name}-{}", std::process::id());
        let home = home_with(&id, on);
        let mut saved = Saved::default();
        saved.set(&target(&id, "token"), Some("v")).unwrap();
        let sup = Supervisor::start(&home, hub_with(&saved));
        assert_eq!(sup.pid(&id).is_some(), on);
        assert!(sup.finish_removal(&id, false, None).is_err());
        assert!(installed(&home, &id));
        assert_eq!(saved.names(), [target(&id, "token")]);
        assert!(home
            .join("modules")
            .join(&id)
            .join("0.1.0")
            .join("ping.exe")
            .is_file());
        drop(sup);
        let _ = std::fs::remove_dir_all(home.parent().unwrap());
    }
}

/// A removed app whose Remove failed and deleted no secret: its hub folder, its saved secret and
/// the copy that is left.
fn half_removed(id: &str) -> (PathBuf, Saved, PathBuf) {
    use std::os::windows::fs::OpenOptionsExt;
    let home = home_with(id, false);
    let mut saved = Saved::default();
    saved.set(&target(id, "token"), Some("v")).unwrap();
    let copy = home.join("modules").join(id).join("0.1.0").join("ping.exe");
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&copy)
        .expect("the installed copy");
    assert!(Registry::open(&home, true).unwrap().remove(id).is_err());
    drop(held);
    (home, saved, copy)
}

/// What must hold: finishing a removal doesn't report success while secrets may remain. A delete
/// that fails is told as such and the rest is still cleaned up; a later try deletes them.
#[test]
fn finishing_a_removal_says_when_the_secrets_were_not_deleted() {
    let id = format!("example.lab.rm-kept-{}", std::process::id());
    let (home, saved, copy) = half_removed(&id);
    let sup = Supervisor::start(&home, hub_with(&saved));
    saved.1.store(true, Ordering::SeqCst);
    for _ in 0..2 {
        assert_eq!(
            sup.finish_removal(&id, false, None),
            Err(NotFinished::SecretsKept("the store refused".into()))
        );
        assert_eq!(saved.names(), [target(&id, "token")]);
        assert!(!copy.exists(), "the rest is cleaned up");
    }
    saved.1.store(false, Ordering::SeqCst);
    assert_eq!(sup.finish_removal(&id, false, None), Ok(()));
    assert!(saved.names().is_empty());
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// What must hold: while the list of apps can't be read, finishing a removal deletes nothing and
/// says why.
#[test]
fn finishing_a_removal_with_an_unread_list_deletes_nothing() {
    let id = format!("example.lab.rm-unread-{}", std::process::id());
    let (home, saved, copy) = half_removed(&id);
    let sup = Supervisor::start(&home, hub_with(&saved));
    let list = home.join("inventory.json");
    let good = std::fs::read(&list).unwrap();
    for broken in ["not json", r#"{"format": "later", "modules": {}}"#] {
        std::fs::write(&list, broken).unwrap();
        assert_eq!(
            sup.finish_removal(&id, false, None),
            Err(NotFinished::ListNotRead),
            "{broken}"
        );
        assert_eq!(saved.names(), [target(&id, "token")], "{broken}");
        assert!(copy.is_file(), "{broken}");
    }
    std::fs::write(&list, good).unwrap();
    assert_eq!(sup.finish_removal(&id, false, None), Ok(()));
    assert!(saved.names().is_empty());
    assert!(!copy.exists());
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// One test at a time sets the process-wide hook.
static HOOKS: Mutex<()> = Mutex::new(());

/// Runs `f` the first time a Remove reaches `stage`, and clears the hook when dropped.
struct AtStage(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

impl AtStage {
    fn run(stage: String, f: impl FnOnce() + Send + 'static) -> AtStage {
        let alone = HOOKS.lock().unwrap_or_else(|e| e.into_inner());
        let once = Mutex::new(Some(f));
        set_launch_hook(Some(Box::new(move |at| {
            if at == stage {
                if let Some(f) = once.lock().unwrap().take() {
                    f();
                }
            }
        })));
        AtStage(alone)
    }
}

impl Drop for AtStage {
    fn drop(&mut self) {
        set_launch_hook(None);
    }
}

/// The name `id`'s secret `token` is saved under for the addition listed now.
fn listed_target(home: &Path, id: &str) -> String {
    let addition = secrets_addition(home, id).unwrap();
    assert!(addition.is_some());
    hideout_router::secrets::target("Hideout", id, addition.as_deref(), "token")
}

/// Adds the app of `home`'s source folder again, as another writer does, and saves a secret for
/// it. Answers that secret's name.
fn add_again(home: &Path, id: &str, saved: &Saved) -> String {
    let mut saved = saved.clone();
    let store = saved.clone();
    Registry::open(home, true)
        .unwrap()
        .install(&home.parent().unwrap().join("src"), NOW, &|module, keep| {
            store.clone().set_aside("Hideout", module, keep)
        })
        .unwrap();
    let new = listed_target(home, id);
    saved.set(&new, Some("new")).unwrap();
    new
}

/// What must hold: an app added again between a Remove taking its record out and the Remove
/// looking for it keeps its record and its secrets, the removed app's secrets are under no name
/// an app is handed, and the Remove says what happened. Also for an app stopped first.
#[test]
fn an_app_added_again_during_a_remove_keeps_its_secrets() {
    for (name, on) in [("on", true), ("off", false)] {
        let id = format!("example.lab.rm-again-{name}-{}", std::process::id());
        let home = home_with(&id, on);
        let mut saved = Saved::default();
        let old = listed_target(&home, &id);
        saved.set(&old, Some("earlier")).unwrap();
        let sup = Supervisor::start(&home, hub_with(&saved));
        let (tx, done) = mpsc::channel();
        sup.set_remove_done(Arc::new(move |_: &str, r| {
            let _ = tx.send(r);
        }));
        let new = Arc::new(Mutex::new(String::new()));
        let hook = {
            let (home, id, saved, new) = (home.clone(), id.clone(), saved.clone(), new.clone());
            AtStage::run(format!("removed {id}"), move || {
                *new.lock().unwrap() = add_again(&home, &id, &saved);
            })
        };
        let answered = sup.remove(&id, None);
        let result = if on {
            assert_eq!(answered, Ok(()));
            done.recv_timeout(Duration::from_secs(30)).expect("no end")
        } else {
            answered
        };
        drop(hook);
        assert!(result.is_err(), "{name}");
        assert!(sup.take_added_again(&id), "{name}");
        assert!(!sup.take_added_again(&id), "said once");
        assert!(installed(&home, &id), "{name}");
        let new = new.lock().unwrap().clone();
        assert_ne!(new, old);
        assert_eq!(saved.get(&new).as_deref(), Some("new"), "{name}");
        assert_eq!(saved.get(&old), None, "{name}");
        drop(sup);
        let _ = std::fs::remove_dir_all(home.parent().unwrap());
    }
}

/// What must hold: a Remove takes out only the addition listed when it was asked.
#[test]
fn an_app_added_again_before_its_record_went_is_not_removed() {
    let id = format!("example.lab.rm-other-{}", std::process::id());
    let home = home_with(&id, false);
    let saved = Saved::default();
    let sup = Supervisor::start(&home, hub_with(&saved));
    let new = Arc::new(Mutex::new(String::new()));
    let hook = {
        let (home, id, saved, new) = (home.clone(), id.clone(), saved.clone(), new.clone());
        AtStage::run(format!("removing {id}"), move || {
            Registry::open(&home, true).unwrap().remove(&id).unwrap();
            *new.lock().unwrap() = add_again(&home, &id, &saved);
        })
    };
    assert!(sup.remove(&id, None).is_err());
    drop(hook);
    assert!(sup.take_added_again(&id));
    assert!(installed(&home, &id));
    assert_eq!(saved.names(), [new.lock().unwrap().clone()]);
    assert!(home
        .join("modules")
        .join(&id)
        .join("0.1.0")
        .join("ping.exe")
        .is_file());
    // Asked again, now about this addition, it goes.
    sup.remove(&id, None).unwrap();
    assert!(!installed(&home, &id));
    assert!(saved.names().is_empty());
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// What must hold: while another writer holds the list, nothing says the app is gone for good:
/// its secrets are not deleted, the Remove and Finish removing answer an error that says the
/// list was busy, and Finish removing deletes them once the list is free. Also for an app
/// stopped first.
#[test]
fn a_held_list_keeps_the_secrets_until_removal_is_finished() {
    for (name, on) in [("on", true), ("off", false)] {
        let id = format!("example.lab.rm-held-{name}-{}", std::process::id());
        let home = home_with(&id, on);
        let mut saved = Saved::default();
        let old = listed_target(&home, &id);
        saved.set(&old, Some("earlier")).unwrap();
        let sup = Supervisor::start(&home, hub_with(&saved));
        let (tx, done) = mpsc::channel();
        sup.set_remove_done(Arc::new(move |_: &str, r| {
            let _ = tx.send(r);
        }));
        let held = Arc::new(Mutex::new(None));
        let hook = {
            let (list, held) = (home.join("inventory.json"), held.clone());
            AtStage::run(format!("removed {id}"), move || {
                *held.lock().unwrap() = Some(Inventory::hold(&list).unwrap());
            })
        };
        let answered = sup.remove(&id, None);
        let result = if on {
            assert_eq!(answered, Ok(()));
            done.recv_timeout(Duration::from_secs(30)).expect("no end")
        } else {
            answered
        };
        drop(hook);
        assert!(result.is_err(), "{name}");
        assert!(!sup.take_added_again(&id), "{name}");
        assert!(sup.take_list_busy(&id), "{name}");
        assert!(!sup.take_list_busy(&id), "said once");
        assert_eq!(saved.names(), std::slice::from_ref(&old), "{name}");
        assert_eq!(
            sup.finish_removal(&id, false, None),
            Err(NotFinished::ListBusy),
            "{name}"
        );
        assert_eq!(saved.names(), [old], "{name}");
        *held.lock().unwrap() = None;
        assert_eq!(sup.finish_removal(&id, false, None), Ok(()), "{name}");
        assert!(saved.names().is_empty(), "{name}");
        drop(sup);
        let _ = std::fs::remove_dir_all(home.parent().unwrap());
    }
}

// ---- #1982: Remove takes the user's choice for the app's data -------------------------------

/// What Hideout keeps for `id`: its `data\` and `settings\` in the version folder, and its
/// `app-data\<id>` root. Returns the three files.
fn put_data(home: &Path, id: &str) -> [PathBuf; 3] {
    let version = home.join("modules").join(id).join("0.1.0");
    let files = [
        version.join("data").join("note.txt"),
        version.join("settings").join("s.txt"),
        home.join("app-data").join(id).join("f.txt"),
    ];
    for f in &files {
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, "mine").unwrap();
    }
    files
}

fn same_app_data_after(answer: Option<DataChoice>, policy: Option<&str>, name: &str) -> [bool; 3] {
    let id = format!("example.lab.rm-{name}-{}", std::process::id());
    let home = home_with_policy(&id, false, policy);
    let files = put_data(&home, &id);
    let sup = Supervisor::start(&home, hub());
    sup.remove(&id, answer).unwrap();
    assert!(!installed(&home, &id));
    assert!(!sup.take_data_kept(&id));
    let left = files.clone().map(|f| f.exists());
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
    left
}

/// What must hold: no answer keeps the data, and so does an answer of Keep.
#[test]
fn remove_with_no_answer_or_keep_leaves_the_data() {
    for (name, answer) in [("none", None), ("keep", Some(DataChoice::Keep))] {
        assert_eq!(same_app_data_after(answer, None, name), [true; 3], "{name}");
    }
}

/// What must hold: Delete (policy ask, remove, or none given = ask) deletes `data\` and the
/// `app-data\<id>` root, and never `settings\`.
#[test]
fn remove_with_delete_deletes_the_data_and_only_the_data() {
    for (name, policy) in [
        ("ask", None),
        ("pask", Some("ask")),
        ("prem", Some("remove")),
    ] {
        assert_eq!(
            same_app_data_after(Some(DataChoice::Delete), policy, name),
            [false, true, false],
            "{name}"
        );
    }
}

/// What must hold: policy `keep` is strict: a Delete the user asked for deletes nothing.
#[test]
fn a_keep_policy_refuses_the_users_delete() {
    assert_eq!(
        same_app_data_after(Some(DataChoice::Delete), Some("keep"), "pkeep"),
        [true; 3]
    );
}

/// What must hold: a Remove that fails before the record goes deletes no data.
#[test]
fn a_remove_that_finds_no_record_deletes_no_data() {
    let id = format!("example.lab.rm-norecord-{}", std::process::id());
    let home = home_with(&id, false);
    let sup = Supervisor::start(&home, hub());
    sup.remove(&id, None).unwrap();
    // Its data, put back, belongs to nothing that is listed: the second Remove is refused.
    let files = put_data(&home, &id);
    assert!(sup.remove(&id, Some(DataChoice::Delete)).is_err());
    assert!(files.iter().all(|f| f.exists()));
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// What must hold: the data is deleted only after the app is stopped and its record is gone,
/// not when the Remove is asked. Looked at from inside the Remove: when it reaches the record
/// ("removing") the data is still there and the app has stopped; when it reaches the delete
/// ("deleting data") the data is still there, the app is stopped and the record is gone.
#[test]
fn the_data_of_a_running_app_goes_only_after_it_stopped_and_was_removed() {
    let id = format!("example.rm.order-{}", std::process::id());
    let home = home_with(&id, true);
    let files = put_data(&home, &id);
    let sup = Supervisor::start(&home, hub());
    let pid = sup.pid(&id).expect("the module was not started");
    let proc = Arc::new(Process::open(pid).unwrap());
    let seen = Arc::new(Mutex::new(Vec::<(String, bool, bool, bool)>::new()));
    let alone = HOOKS.lock().unwrap_or_else(|e| e.into_inner());
    {
        let (seen, proc, home, id, files) = (
            seen.clone(),
            proc.clone(),
            home.clone(),
            id.clone(),
            files.clone(),
        );
        set_launch_hook(Some(Box::new(move |at| {
            if at == format!("removing {id}") || at == format!("deleting data {id}") {
                seen.lock().unwrap().push((
                    at.to_string(),
                    files[0].exists() && files[2].exists(),
                    proc.running(),
                    installed(&home, &id),
                ));
            }
        })));
    }
    let (tx, done) = mpsc::channel();
    sup.set_remove_done(Arc::new(move |id: &str, r| {
        let _ = tx.send((id.to_string(), r));
    }));
    sup.remove(&id, Some(DataChoice::Delete)).unwrap();
    // Asked: whatever the app is doing, nothing is deleted yet.
    assert!(
        (files[0].exists() && files[2].exists()) || (!proc.running() && !installed(&home, &id)),
        "deleted at the ask"
    );
    let _ = proc.wait();
    let (_, result) = done.recv_timeout(Duration::from_secs(30)).expect("no end");
    set_launch_hook(None);
    drop(alone);
    assert_eq!(result, Ok(()));
    let seen = seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        [
            (format!("removing {id}"), true, false, true),
            (format!("deleting data {id}"), true, false, false),
        ]
    );
    assert!(!files[0].exists() && !files[2].exists() && files[1].exists());
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// What must hold: a file held open makes the delete fail after a successful Remove: the app is
/// removed, its data is kept and said so once, and Finish removing carrying the choice retries
/// only the delete.
#[test]
fn a_delete_that_fails_keeps_the_data_and_finish_removing_retries_it() {
    use std::os::windows::fs::OpenOptionsExt;
    let id = format!("example.lab.rm-datakept-{}", std::process::id());
    let home = home_with(&id, false);
    let files = put_data(&home, &id);
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&files[2])
        .unwrap();
    let sup = Supervisor::start(&home, hub());
    assert!(sup.remove(&id, Some(DataChoice::Delete)).is_err());
    assert!(!installed(&home, &id), "the app is removed");
    assert!(sup.take_data_kept(&id));
    assert!(!sup.take_data_kept(&id), "says so once");
    assert!(files[2].exists());
    // Still held: the retry says so too, and changes nothing else.
    assert!(matches!(
        sup.finish_removal(&id, false, Some(DataChoice::Delete)),
        Err(NotFinished::DataKept(_))
    ));
    drop(held);
    assert_eq!(
        sup.finish_removal(&id, false, Some(DataChoice::Delete)),
        Ok(())
    );
    assert!(!files[0].exists() && !files[2].exists() && files[1].exists());
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// What must hold: Finish removing deletes nothing the Remove was not told to, and a keep
/// policy holds there too.
#[test]
fn finish_removing_keeps_the_data_without_a_delete_or_under_a_keep_policy() {
    use std::os::windows::fs::OpenOptionsExt;
    for (name, policy, answer) in [
        ("fkeep", None, Some(DataChoice::Keep)),
        ("fnone", None, None),
        ("fpolicy", Some("keep"), Some(DataChoice::Delete)),
    ] {
        let id = format!("example.lab.rm-{name}-{}", std::process::id());
        let home = home_with_policy(&id, false, policy);
        let files = put_data(&home, &id);
        let copy = home
            .join("modules")
            .join(&id)
            .join("0.1.0")
            .join("ping.exe");
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&copy)
            .unwrap();
        let sup = Supervisor::start(&home, hub());
        // The record goes, the copy can't: the Remove fails after it.
        assert!(sup.remove(&id, answer).is_err());
        assert!(!sup.take_data_kept(&id));
        drop(held);
        assert_eq!(sup.finish_removal(&id, false, answer), Ok(()), "{name}");
        assert!(files.iter().all(|f| f.exists()), "{name}");
        drop(sup);
        let _ = std::fs::remove_dir_all(home.parent().unwrap());
    }
}

/// What must hold: a Remove that failed after the record went deletes the data only at Finish
/// removing, once the rest is done.
#[test]
fn a_failed_remove_deletes_the_data_at_finish_removing() {
    use std::os::windows::fs::OpenOptionsExt;
    let id = format!("example.lab.rm-late-data-{}", std::process::id());
    let home = home_with(&id, false);
    let files = put_data(&home, &id);
    let copy = home
        .join("modules")
        .join(&id)
        .join("0.1.0")
        .join("ping.exe");
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&copy)
        .unwrap();
    let sup = Supervisor::start(&home, hub());
    assert!(sup.remove(&id, Some(DataChoice::Delete)).is_err());
    assert!(files.iter().all(|f| f.exists()), "nothing deleted yet");
    drop(held);
    assert_eq!(
        sup.finish_removal(&id, false, Some(DataChoice::Delete)),
        Ok(())
    );
    assert!(!files[0].exists() && !files[2].exists() && files[1].exists());
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// What must hold: an app installed again between its Remove and the delete keeps its data (the
/// delete re-checks the saved list under its hold), and says so.
#[test]
fn an_app_installed_again_before_the_delete_keeps_its_data() {
    let id = format!("example.rm.again-{}", std::process::id());
    let home = home_with(&id, false);
    let files = put_data(&home, &id);
    let saved = Saved::default();
    let sup = Supervisor::start(&home, hub_with(&saved));
    let _hook = {
        let (home, id, saved) = (home.clone(), id.clone(), saved.clone());
        AtStage::run(format!("deleting data {id}"), move || {
            add_again(&home, &id, &saved);
        })
    };
    let r = sup.remove(&id, Some(DataChoice::Delete));
    assert!(r.is_err(), "{r:?}");
    assert!(sup.take_data_kept(&id));
    assert!(installed(&home, &id));
    assert!(files.iter().all(|f| f.exists()));
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// What must hold: Finish removing after the app was installed again deletes nothing and does
/// not finish.
#[test]
fn finish_removing_after_a_reinstall_deletes_nothing() {
    use std::os::windows::fs::OpenOptionsExt;
    let id = format!("example.rm.finish-again-{}", std::process::id());
    let home = home_with(&id, false);
    let files = put_data(&home, &id);
    let copy = home
        .join("modules")
        .join(&id)
        .join("0.1.0")
        .join("ping.exe");
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&copy)
        .unwrap();
    let saved = Saved::default();
    let sup = Supervisor::start(&home, hub_with(&saved));
    assert!(sup.remove(&id, Some(DataChoice::Delete)).is_err());
    drop(held);
    add_again(&home, &id, &saved);
    assert!(matches!(
        sup.finish_removal(&id, false, Some(DataChoice::Delete)),
        Err(NotFinished::Other(_))
    ));
    assert!(installed(&home, &id));
    assert!(files.iter().all(|f| f.exists()));
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// What must hold: an app whose manifest can't be read is asked to Delete and keeps its data,
/// and says so (a Delete that is not carried out is never a silent Ok), end to end. A Keep
/// answer or no answer finishes as before.
#[test]
fn an_unreadable_manifest_keeps_the_data_on_delete() {
    let id = format!("example.rm.nomanifest-{}", std::process::id());
    let home = home_with(&id, false);
    let files = put_data(&home, &id);
    std::fs::write(
        home.join("modules")
            .join(&id)
            .join("0.1.0")
            .join("module.toml"),
        "not = [a manifest",
    )
    .unwrap();
    let sup = Supervisor::start(&home, hub());
    assert_eq!(sup.data_rule(&id), DataRule::CantRead);
    let said = sup.remove(&id, Some(DataChoice::Delete)).unwrap_err();
    assert!(said.contains("couldn't check"), "{said}");
    assert!(!installed(&home, &id), "the app is removed all the same");
    assert!(files.iter().all(|f| f.exists()));
    assert!(sup.take_data_kept(&id));
    assert!(sup.take_data_not_checked(&id));
    assert!(!sup.take_data_not_checked(&id), "says so once");
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// What the Apps page may offer: `keep` is no choice, `ask` and `remove` are a choice, and an
/// unreadable manifest or an id that is not installed is "can't read" (the data stays).
#[test]
fn the_data_rule_is_keeps_asks_or_cant_read() {
    for (name, policy, want) in [
        ("rk", Some("keep"), DataRule::Keeps),
        ("ra", Some("ask"), DataRule::Asks),
        ("rr", Some("remove"), DataRule::Asks),
        ("rd", None, DataRule::Asks),
    ] {
        let id = format!("example.rm.rule-{name}-{}", std::process::id());
        let home = home_with_policy(&id, false, policy);
        let sup = Supervisor::start(&home, hub());
        assert_eq!(sup.data_rule(&id), want, "{name}");
        assert_eq!(sup.data_rule("example.rm.nobody"), DataRule::CantRead);
        drop(sup);
        let _ = std::fs::remove_dir_all(home.parent().unwrap());
    }
}

/// What must hold: a Delete asked for where the rule can't be read is also reported by a
/// Finish removing that has no readable policy (a failed Remove with an unreadable manifest).
#[test]
fn finish_removing_with_an_unreadable_rule_keeps_the_data_and_says_so() {
    use std::os::windows::fs::OpenOptionsExt;
    let id = format!("example.rm.finish-unread-{}", std::process::id());
    let home = home_with(&id, false);
    let files = put_data(&home, &id);
    let version = home.join("modules").join(&id).join("0.1.0");
    std::fs::write(version.join("module.toml"), "not = [a manifest").unwrap();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(version.join("ping.exe"))
        .unwrap();
    let sup = Supervisor::start(&home, hub());
    assert!(sup.remove(&id, Some(DataChoice::Delete)).is_err());
    drop(held);
    assert_eq!(
        sup.finish_removal(&id, false, Some(DataChoice::Delete)),
        Err(NotFinished::DataKept(
            hideout_supervisor::driver::DATA_NOT_CHECKED.into()
        ))
    );
    assert!(files.iter().all(|f| f.exists()));
    drop(sup);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// A Remove that failed after the record went (its copy is held), with data put by `put_data`.
fn failed_remove(id: &str, answer: Option<DataChoice>) -> (PathBuf, [PathBuf; 3], Supervisor) {
    use std::os::windows::fs::OpenOptionsExt;
    let home = home_with(id, false);
    let files = put_data(&home, id);
    let copy = home.join("modules").join(id).join("0.1.0").join("ping.exe");
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&copy)
        .unwrap();
    let sup = Supervisor::start(&home, hub());
    assert!(sup.remove(id, answer).is_err());
    drop(held);
    (home, files, sup)
}

/// What must hold: a hub restarted between the Remove and Finish removing has no policy: it
/// deletes nothing and says why, instead of finishing.
#[test]
fn after_a_restart_finish_removing_keeps_the_data_and_says_so() {
    let id = format!("example.rm.restart-{}", std::process::id());
    let (home, files, sup) = failed_remove(&id, Some(DataChoice::Delete));
    drop(sup);
    let fresh = Supervisor::start(&home, hub());
    assert_eq!(
        fresh.finish_removal(&id, false, Some(DataChoice::Delete)),
        Err(NotFinished::DataKept(
            hideout_supervisor::driver::DATA_NOT_CHECKED.into()
        ))
    );
    assert!(files.iter().all(|f| f.exists()));
    // Asked to keep, it finishes as before.
    assert_eq!(
        fresh.finish_removal(&id, false, Some(DataChoice::Keep)),
        Ok(())
    );
    assert!(files.iter().all(|f| f.exists()));
    drop(fresh);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

/// What must hold: a second Remove of the same id (refused, no record) does not wipe what the
/// first read, and the latest answer decides: Delete after a Keep deletes, Keep after a Delete
/// keeps.
#[test]
fn a_second_remove_does_not_change_what_finish_removing_may_delete() {
    for (name, second, finish, deleted) in [
        ("kd", Some(DataChoice::Keep), Some(DataChoice::Delete), true),
        (
            "dk",
            Some(DataChoice::Delete),
            Some(DataChoice::Keep),
            false,
        ),
        ("dn", None, None, false),
    ] {
        let id = format!("example.rm.second-{name}-{}", std::process::id());
        let (home, files, sup) = failed_remove(&id, Some(DataChoice::Keep));
        assert!(sup.remove(&id, second).is_err(), "no record: refused");
        let done = sup.finish_removal(&id, false, finish);
        assert_eq!(done, Ok(()), "{name}");
        assert_eq!(files[0].exists(), !deleted, "{name}");
        assert_eq!(files[2].exists(), !deleted, "{name}");
        drop(sup);
        let _ = std::fs::remove_dir_all(home.parent().unwrap());
    }
}
