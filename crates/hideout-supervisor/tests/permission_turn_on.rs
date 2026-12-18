// SPDX-License-Identifier: MIT
//! `turn_on` and the permission grant (#1178), with a real windowless process (a copy of
//! `ping.exe` registered as an adopted module): refused while permissions wait, proceeds after a
//! valid grant for the list that was shown, refused again once the program file changes.
#![cfg(windows)]

mod common;
#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;

use hideout_registry::Registry;
use hideout_router::server::{user, Hub};
use hideout_router::{Out, Router, Settings};
use hideout_supervisor::instances::{Instances, Listed, Member, Record};
use hideout_supervisor::policy::Ev;
use hideout_supervisor::win::{Caps, Job, Process};
use scratch::Scratch;

const NOW: &str = "2026-11-13T00:00:00Z";

/// (base, home, exe, id) of an adopted `ping.exe`. Everything is in `base`: bind it first, so it
/// goes after the supervisor and the processes that use it.
fn adopted_home(name: &str) -> (Scratch, PathBuf, PathBuf, String) {
    // One id per test: the job name is per user, module and instance.
    let id = format!("example.lab.perm{name}-{}", std::process::id());
    std::env::set_var("HIDEOUT_DEV_UNSIGNED", "1");
    let base = Scratch::new("hideout-permission", name);
    let install = base.join("install");
    let folder = base.join("manifest");
    std::fs::create_dir_all(&install).unwrap();
    std::fs::create_dir_all(&folder).unwrap();
    let windir = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let exe = install.join("ping.exe");
    std::fs::copy(Path::new(&windir).join("System32").join("PING.EXE"), &exe).unwrap();
    let run = exe.display().to_string().replace('\\', "/");
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{id}\"\nname = \"Perm\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
             family = \"arete\"\nhub = \"1.0\"\nrun = [\"{run}\", \"-n\", \"60\", \"127.0.0.1\"]\n\
             api = {{ arete = \"1.0\" }}\npermissions = [\"hub.notify\", \"ui.window\"]\n"
        ),
    )
    .unwrap();
    let home = base.join("home");
    let mut reg = Registry::open(&home, true).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    (base, home, exe, id)
}

fn hub() -> Hub {
    hub_and_events().0
}

fn hub_and_events() -> (Hub, mpsc::Receiver<Out>) {
    let router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    let (events, rx) = mpsc::channel();
    (Hub::new(router, events), rx)
}

/// A test folder that is removed only once the supervisor working in it is gone: bind it before
/// the supervisor. A thread that waits on a planned exit's helper keeps the supervisor, and
/// writes the records once more when the wait ends, which would put the home folder back
/// (#1540). The supervisor holds the hub, so the hub's events end when it goes.
struct Folder {
    events: mpsc::Receiver<Out>,
    // Dropped after `Folder::drop` has waited.
    base: Scratch,
}

impl Drop for Folder {
    fn drop(&mut self) {
        let wait = std::time::Duration::from_secs(20);
        loop {
            match self.events.recv_timeout(wait) {
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let base = self.base.display();
                    eprintln!("the supervisor is still there; it may write to {base} again");
                    return;
                }
            }
        }
    }
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn turn_on_waits_for_the_users_ok_and_proceeds_after_a_valid_grant() {
    let (_base, home, _exe, id) = adopted_home("ok");
    let id = id.as_str();
    let hub = hub();
    let sup = common::start(&home, hub.clone());

    // Asked, not granted: refused, nothing saved as on, nothing started.
    let e = sup.turn_on(id).unwrap_err();
    assert!(e.contains("needs your OK"), "{e}");
    assert!(!Registry::open_from_env(&home).unwrap().hub.enabled(id));
    assert!(sup.pid(id).is_none());

    // A grant for a list that is not the one shown changes nothing.
    let list = Registry::open_from_env(&home)
        .unwrap()
        .permission_list(id)
        .unwrap();
    let wrong = "0".repeat(16);
    let e = sup
        .grant_listed(id, &wrong, &strs(&["hub.notify"]), &[], "dialog")
        .unwrap_err();
    assert_eq!(e, "permission.list_changed");
    assert!(sup.turn_on(id).is_err());

    // The user's Allow for the shown list: turn_on now proceeds and starts the program.
    let out = sup
        .grant_listed(
            id,
            list.code(),
            &strs(&["hub.notify", "ui.window"]),
            &[],
            "dialog",
        )
        .unwrap();
    assert_eq!(out.granted.len(), 2);
    sup.turn_on(id).expect("turn_on after a valid grant");
    assert!(Registry::open_from_env(&home).unwrap().hub.enabled(id));
    let state = hub.read(|r| r.fact(&format!("module.{id}.state")).cloned());
    let pid = sup
        .pid(id)
        .unwrap_or_else(|| panic!("the module was not started after the grant: {state:?}"));
    assert!(sup.in_module_job(pid), "the module is not in its job");

    drop(sup);
}

#[test]
fn declining_everything_still_lets_the_module_start_and_a_swapped_program_asks_again() {
    let (_base, home, exe, id) = adopted_home("swap");
    let id = id.as_str();
    let sup = common::start(&home, hub());
    let list = Registry::open_from_env(&home)
        .unwrap()
        .permission_list(id)
        .unwrap();
    sup.grant_listed(
        id,
        list.code(),
        &[],
        &strs(&["hub.notify", "ui.window"]),
        "dialog",
    )
    .unwrap();
    sup.turn_on(id).expect("declined items never block a start");
    // Ended by handle and waited for, so the program file is free to be replaced below.
    let running = sup.pid(id).map(|pid| Process::open(pid).unwrap());
    sup.turn_off(id).unwrap();
    if let Some(p) = running {
        p.kill(1);
        let _ = p.wait();
    }

    // The program file is replaced: the grant is void and turn_on asks again.
    let mut bytes = std::fs::read(&exe).unwrap();
    bytes.extend_from_slice(b"changed");
    // The killed process may still hold its image for a moment on a busy PC (#1207): the write
    // must land, or the test would check an unchanged program.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::fs::write(&exe, &bytes).is_err() {
        assert!(
            std::time::Instant::now() < deadline,
            "the program file stayed locked"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let e = sup.turn_on(id).unwrap_err();
    assert!(e.contains("needs your OK"), "{e}");
    drop(sup);
}

/// UX cut 2: a rebuilt app is refused at launch because the OK is missing, which reads "Waits
/// for your OK" (not the crash wording); the user's Allow then starts it with no Start again.
/// While the OK is missing nothing runs, and a refusal for another reason is not relabelled.
#[test]
fn an_allow_starts_a_module_that_waited_for_the_ok_and_the_row_never_blames_a_crash() {
    let (_base, home, exe, id) = adopted_home("waits");
    let id = id.as_str();
    let hub = hub();
    let sup = common::start(&home, hub.clone());
    let code = || {
        Registry::open_from_env(&home)
            .unwrap()
            .permission_list(id)
            .unwrap()
            .code()
            .to_string()
    };
    let all = strs(&["hub.notify", "ui.window"]);
    sup.grant_listed(id, &code(), &all, &[], "dialog").unwrap();
    // This test is about an app whose Allow is tied to one build; the app key from a dialog
    // Allow (which survives a rebuild) has its own tests in the registry crate.
    Registry::open_from_env(&home)
        .unwrap()
        .stop_keeping(id)
        .unwrap();
    sup.turn_on(id).unwrap();
    let running = sup.pid(id).map(|pid| Process::open(pid).unwrap());
    sup.turn_off(id).unwrap();
    if let Some(p) = running {
        p.kill(1);
        let _ = p.wait();
    }
    let mut bytes = std::fs::read(&exe).unwrap();
    bytes.extend_from_slice(b"rebuilt");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::fs::write(&exe, &bytes).is_err() {
        assert!(
            std::time::Instant::now() < deadline,
            "the file stayed locked"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // The hub tries to start it (it is on): refused, not started, worded as waiting.
    {
        let mut reg = Registry::open_from_env(&home).unwrap();
        reg.set_enabled(id, true).unwrap();
    }
    sup.feed(hideout_supervisor::policy::Ev::Enable { id: id.into() });
    assert!(sup.pid(id).is_none(), "started without the OK");
    let fact = |k: &str| hub.read(|r| r.fact(&format!("module.{id}.{k}")).cloned());
    assert_eq!(fact("state"), Some(serde_json::json!("install-failed")));
    assert_eq!(fact("failed"), Some(serde_json::json!("ok")));
    assert_eq!(
        fact("reason"),
        Some(serde_json::json!(hideout_supervisor::words::WAITS_FOR_OK))
    );
    // Start again with the OK still missing: still refused, still not started.
    sup.start_again(id);
    assert!(sup.pid(id).is_none());
    assert_eq!(fact("failed"), Some(serde_json::json!("ok")));
    // The user's Allow for the new file, then Turn on: it runs, no Start again. An Allow on a
    // list shown before the old grants went back to waiting is refused once (the list changed,
    // so the dialog reopens with everything it binds); the Allow on the new list goes through.
    let list = Registry::open_from_env(&home)
        .unwrap()
        .permission_list(id)
        .unwrap();
    let shown: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
    assert_eq!(
        sup.grant_listed(id, list.code(), &shown, &[], "dialog")
            .unwrap_err(),
        "permission.list_changed"
    );
    let list = Registry::open_from_env(&home)
        .unwrap()
        .permission_list(id)
        .unwrap();
    let shown: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
    assert_eq!(shown, all);
    sup.grant_listed(id, list.code(), &shown, &[], "dialog")
        .unwrap();
    sup.turn_on(id).unwrap();
    let state = fact("state");
    let pid = sup
        .pid(id)
        .unwrap_or_else(|| panic!("not started after the Allow: {state:?}"));
    assert!(sup.in_module_job(pid));
    assert_ne!(fact("failed"), Some(serde_json::json!("ok")));
    drop(sup);
}

/// The Workbench after an update (2026-12-18): an app that starts when its page opens
/// (`activation.on = ["open"]`), whose program changed. The open is refused for the missing OK;
/// the dialog first shown with the old grants still recorded is refused once (list changed) and
/// shows them again; the user allows everything but one optional item (a network host). The Turn
/// on that follows the Allow must start it, with the declined item still declined and nothing
/// granted that the dialog did not show. Before the fix it stayed "Waits for your OK".
#[test]
fn after_the_update_reviews_allow_an_app_that_starts_on_open_starts_with_one_item_declined() {
    let (base, home, exe, id) = adopted_home("onopen");
    let id = id.as_str();
    // Starts on open, and asks for one network host the user will decline.
    let manifest = home
        .join("modules")
        .join(id)
        .join("1.0.0")
        .join("module.toml");
    let folder = base.join("manifest");
    let text = std::fs::read_to_string(folder.join("module.toml")).unwrap();
    let text = text.replace(
        "permissions = [\"hub.notify\", \"ui.window\"]",
        "permissions = [\"hub.notify\", \"ui.window\", \"net.connect:example.com:443\"]\n\
         [activation]\non = [\"open\"]",
    );
    std::fs::write(folder.join("module.toml"), text).unwrap();
    Registry::open(&home, true)
        .unwrap()
        .register_adopted(&folder, NOW, &|_, _| Ok(()))
        .unwrap();
    assert!(std::fs::read_to_string(&manifest)
        .unwrap()
        .contains("[activation]"));
    let hub = hub();
    let sup = common::start(&home, hub.clone());
    let list = || {
        Registry::open_from_env(&home)
            .unwrap()
            .permission_list(id)
            .unwrap()
    };
    let all = strs(&["hub.notify", "net.connect:example.com:443", "ui.window"]);
    let mut shown: Vec<String> = list().items.iter().map(|i| i.raw.clone()).collect();
    shown.sort();
    assert_eq!(shown, all, "the first ask lists all three");
    sup.grant_listed(id, list().code(), &all, &[], "dialog")
        .unwrap();
    Registry::open_from_env(&home)
        .unwrap()
        .stop_keeping(id)
        .unwrap();
    // Turned on: it waits to be needed. The page opens: it runs.
    sup.turn_on(id).unwrap();
    assert!(
        sup.pid(id).is_none(),
        "an app that starts on open started at Turn on"
    );
    sup.feed(Ev::Activate { id: id.into() });
    let running = sup
        .pid(id)
        .map(|pid| Process::open(pid).unwrap())
        .expect("the open did not start it");
    // Hideout is closed, the app file is updated.
    sup.turn_off(id).unwrap();
    running.kill(1);
    let _ = running.wait();
    let mut bytes = std::fs::read(&exe).unwrap();
    bytes.extend_from_slice(b"updated");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::fs::write(&exe, &bytes).is_err() {
        assert!(
            std::time::Instant::now() < deadline,
            "the file stayed locked"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Registry::open_from_env(&home)
        .unwrap()
        .set_enabled(id, true)
        .unwrap();
    sup.feed(Ev::Enable { id: id.into() });
    // The page opens: refused for the missing OK, worded as waiting.
    sup.feed(Ev::Activate { id: id.into() });
    assert!(sup.pid(id).is_none(), "started without the OK");
    let fact = |k: &str| hub.read(|r| r.fact(&format!("module.{id}.{k}")).cloned());
    assert_eq!(fact("failed"), Some(serde_json::json!("ok")));
    // A dialog built before the old grants went back to waiting is refused once.
    let stale = list();
    assert_eq!(
        sup.grant_listed(id, stale.code(), &[], &[], "dialog")
            .unwrap_err(),
        "permission.list_changed"
    );
    // The dialog shown again: everything, and the user leaves the network host unchecked.
    let again = list();
    let mut shown: Vec<String> = again.items.iter().map(|i| i.raw.clone()).collect();
    shown.sort();
    assert_eq!(shown, all);
    let chosen = strs(&["hub.notify", "ui.window"]);
    let declined = strs(&["net.connect:example.com:443"]);
    let out = sup
        .grant_listed(id, again.code(), &chosen, &declined, "dialog")
        .unwrap();
    assert_eq!(out.granted, chosen);
    assert_eq!(out.declined, declined);
    // The router holds what the Allow granted, never the declined item.
    let held = hub.read(|r| r.module_grants(id));
    assert_eq!(held, chosen, "the router's grants after the Allow");
    let reg = Registry::open_from_env(&home).unwrap();
    let m = &reg.inventory.modules[id];
    assert_eq!(m.granted, chosen);
    assert_eq!(m.declined_permissions, declined);
    assert!(m.pending_permissions.is_empty());
    // Fail closed: something running as the user writes an item the dialog never showed into
    // inventory.json. The start that follows must not give it.
    hideout_registry::inventory::Inventory::update(&home.join("inventory.json"), |inv| {
        inv.modules
            .get_mut(id)
            .unwrap()
            .granted
            .push("facts.read:hub.gaming.games".to_string());
    })
    .unwrap();
    // The Turn on that follows the Allow (the Apps page's Turn on... and the header's Review...):
    // it starts now, with no second open and no Start again.
    sup.turn_on(id).unwrap();
    let state = fact("state");
    let pid = sup
        .pid(id)
        .unwrap_or_else(|| panic!("not started after the Allow: {state:?}"));
    assert!(sup.in_module_job(pid));
    assert_ne!(fact("failed"), Some(serde_json::json!("ok")));
    let held = hub.read(|r| r.module_grants(id));
    assert_eq!(held, chosen, "widened by the file: {held:?}");
    drop(sup);
}

/// The same app when the OK was given with nothing that turns it on (Change... on the Apps
/// page): the next open of its page starts it. Before the fix only Start again did.
#[test]
fn an_open_after_the_allow_starts_an_app_whose_start_waited_for_the_ok() {
    let (base, home, exe, id) = adopted_home("reopen");
    let id = id.as_str();
    let folder = base.join("manifest");
    let text = std::fs::read_to_string(folder.join("module.toml")).unwrap();
    std::fs::write(
        folder.join("module.toml"),
        format!("{text}\n[activation]\non = [\"open\"]\n"),
    )
    .unwrap();
    Registry::open(&home, true)
        .unwrap()
        .register_adopted(&folder, NOW, &|_, _| Ok(()))
        .unwrap();
    let hub = hub();
    let sup = common::start(&home, hub.clone());
    let code = || {
        Registry::open_from_env(&home)
            .unwrap()
            .permission_list(id)
            .unwrap()
            .code()
            .to_string()
    };
    let all = strs(&["hub.notify", "ui.window"]);
    sup.grant_listed(id, &code(), &all, &[], "dialog").unwrap();
    Registry::open_from_env(&home)
        .unwrap()
        .stop_keeping(id)
        .unwrap();
    sup.turn_on(id).unwrap();
    let mut bytes = std::fs::read(&exe).unwrap();
    bytes.extend_from_slice(b"updated");
    std::fs::write(&exe, &bytes).unwrap();
    sup.feed(Ev::Activate { id: id.into() });
    assert!(sup.pid(id).is_none(), "started without the OK");
    // Change...: the list is shown again and allowed; nothing turns it on.
    let _ = sup.grant_listed(id, &code(), &[], &[], "dialog");
    sup.grant_listed(id, &code(), &all, &[], "dialog").unwrap();
    assert!(sup.pid(id).is_none(), "the Allow alone started it");
    // The page opens again: it starts.
    sup.feed(Ev::Activate { id: id.into() });
    let state = hub.read(|r| r.fact(&format!("module.{id}.state")).cloned());
    assert!(
        sup.pid(id).is_some(),
        "the open after the Allow did not start it: {state:?}"
    );
    drop(sup);
}

/// Review 2060 M2: the app file changes again after the Allow and before the start the Allow
/// leads to. The Turn on and the next open use the file as it is now, checked against what was
/// allowed: nothing starts, it reads "Waits for your OK" again, and the router keeps exactly what
/// the Allow granted.
#[test]
fn an_app_file_changed_after_the_allow_is_not_started_by_the_turn_on_or_an_open() {
    let (base, home, exe, id) = adopted_home("swapafter");
    let id = id.as_str();
    let folder = base.join("manifest");
    let text = std::fs::read_to_string(folder.join("module.toml")).unwrap();
    std::fs::write(
        folder.join("module.toml"),
        format!("{text}\n[activation]\non = [\"open\"]\n"),
    )
    .unwrap();
    Registry::open(&home, true)
        .unwrap()
        .register_adopted(&folder, NOW, &|_, _| Ok(()))
        .unwrap();
    let hub = hub();
    let sup = common::start(&home, hub.clone());
    let code = || {
        Registry::open_from_env(&home)
            .unwrap()
            .permission_list(id)
            .unwrap()
            .code()
            .to_string()
    };
    let all = strs(&["hub.notify", "ui.window"]);
    sup.grant_listed(id, &code(), &all, &[], "dialog").unwrap();
    Registry::open_from_env(&home)
        .unwrap()
        .stop_keeping(id)
        .unwrap();
    sup.turn_on(id).unwrap();
    let write = |tail: &[u8]| {
        let mut bytes = std::fs::read(&exe).unwrap();
        bytes.extend_from_slice(tail);
        std::fs::write(&exe, &bytes).unwrap();
    };
    // Changed: the open is refused, the user allows the new file.
    write(b"updated");
    sup.feed(Ev::Activate { id: id.into() });
    assert!(sup.pid(id).is_none());
    let _ = sup.grant_listed(id, &code(), &[], &[], "dialog");
    sup.grant_listed(id, &code(), &all, &[], "dialog").unwrap();
    let held = hub.read(|r| r.module_grants(id));
    assert_eq!(held, all);
    // The OK tied to this build only (as the Workbench's is: no "Keep my OK for new builds").
    // A kept OK takes a new build at the same place by design; that rule has its own tests.
    Registry::open_from_env(&home)
        .unwrap()
        .stop_keeping(id)
        .unwrap();
    // Changed again before the start.
    write(b"again");
    let fact = |k: &str| hub.read(|r| r.fact(&format!("module.{id}.{k}")).cloned());
    let _ = sup.turn_on(id);
    assert!(sup.pid(id).is_none(), "started a file nobody allowed");
    sup.feed(Ev::Activate { id: id.into() });
    assert!(
        sup.pid(id).is_none(),
        "an open started a file nobody allowed"
    );
    assert_eq!(fact("failed"), Some(serde_json::json!("ok")));
    assert_eq!(
        fact("reason"),
        Some(serde_json::json!(hideout_supervisor::words::WAITS_FOR_OK))
    );
    let after = hub.read(|r| r.module_grants(id));
    assert!(
        after.iter().all(|g| all.contains(g)),
        "the router was widened: {after:?}"
    );
    drop(sup);
}

#[test]
fn an_allow_widens_the_router_only_by_what_it_granted() {
    let (_base, home, _exe, id) = adopted_home("widen");
    let id = id.as_str();
    let hub = hub();
    let sup = common::start(&home, hub.clone());
    let code = || {
        Registry::open_from_env(&home)
            .unwrap()
            .permission_list(id)
            .unwrap()
            .code()
            .to_string()
    };
    sup.grant_listed(id, &code(), &strs(&["hub.notify"]), &[], "dialog")
        .unwrap();
    assert_eq!(hub.read(|r| r.module_grants(id)), ["hub.notify"]);

    // Something running as the user writes an extra grant into inventory.json.
    hideout_registry::inventory::Inventory::update(&home.join("inventory.json"), |inv| {
        inv.modules
            .get_mut(id)
            .unwrap()
            .granted
            .push("net".to_string());
    })
    .unwrap();

    // The user allows another item: the router gets it, not the injected one.
    sup.grant_listed(id, &code(), &strs(&["ui.window"]), &[], "dialog")
        .unwrap();
    let held = hub.read(|r| r.module_grants(id));
    assert!(held.contains(&"hub.notify".to_string()), "{held:?}");
    assert!(held.contains(&"ui.window".to_string()), "{held:?}");
    assert!(!held.contains(&"net".to_string()), "widened: {held:?}");
    drop(sup);
}

/// A module whose program starts a leftover process (a copy of ping, no window), writes the
/// leftover's pid to the returned file and exits at once with `code`. Turned on and running
/// when this returns.
fn leftover_module(name: &str, code: i32) -> (Folder, PathBuf, String, PathBuf, common::Reaped) {
    leftover_module_after(name, code, 0)
}

/// [`leftover_module`] whose program exits `linger_ms` after it wrote the leftover's pid.
fn leftover_module_after(
    name: &str,
    code: i32,
    linger_ms: u32,
) -> (Folder, PathBuf, String, PathBuf, common::Reaped) {
    let (base, home, exe, id) = adopted_home(name);
    let folder = base.join("manifest");
    let pid_file = base.join("leftover.pid");
    let text = std::fs::read_to_string(folder.join("module.toml")).unwrap();
    let old = text.lines().find(|l| l.starts_with("run")).unwrap();
    // The program is powershell, which starts the leftover in a console of its own and exits at
    // once. `cmd /c start /b` shared cmd's console, which Windows tears down when cmd exits, so
    // the helper sometimes died before the supervisor looked (#1187).
    let ps = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let ps = format!("{ps}/System32/WindowsPowerShell/v1.0/powershell.exe").replace('\\', "/");
    let helper = exe.display().to_string();
    let script = format!(
        "$p = Start-Process -WindowStyle Hidden -PassThru -FilePath '{helper}' -ArgumentList '-n','120','127.0.0.1'; \
         Set-Content -Path '{}' -Value $p.Id; Start-Sleep -Milliseconds {linger_ms}; exit {code}",
        pid_file.display()
    );
    let run = format!(
        "run = [\"{ps}\", \"-NoProfile\", \"-NonInteractive\", \"-Command\", \"{}\"]",
        script.replace('\\', "\\\\")
    );
    std::fs::write(folder.join("module.toml"), text.replace(old, &run)).unwrap();
    Registry::open(&home, true)
        .unwrap()
        .register_adopted(&folder, NOW, &|_, _| Ok(()))
        .unwrap();
    let (hub, events) = hub_and_events();
    let folder = Folder { events, base };
    let sup = common::start(&home, hub);
    let list = Registry::open_from_env(&home)
        .unwrap()
        .permission_list(&id)
        .unwrap();
    sup.grant_listed(
        &id,
        list.code(),
        &strs(&["hub.notify", "ui.window"]),
        &[],
        "dialog",
    )
    .unwrap();
    sup.turn_on(&id).unwrap();
    (folder, home, id, pid_file, sup)
}

/// The leftover's pid, once the module's program has written it.
fn leftover_pid(pid_file: &Path) -> u32 {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let pid = std::fs::read_to_string(pid_file)
            .ok()
            .and_then(|t| t.trim().trim_start_matches('\u{feff}').parse().ok());
        if let Some(pid) = pid {
            return pid;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the module's program never wrote its leftover's pid"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Whether process `pid` has ended, within `secs`.
fn ends_within(pid: u32, secs: u64) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        if Process::open(pid).map_or(true, |p| !p.running()) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Emptied jobs of ended instances are dropped at the next caller check.
fn no_job_is_kept(sup: &common::Reaped) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        let _ = sup.in_module_job(std::process::id());
        if sup.retired_jobs() == 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(sup.retired_jobs(), 0, "an empty retired job was kept");
}

/// #1450: when a module's own process has ended, what it started ends with it. The leftover
/// would run for two minutes by itself.
#[test]
fn what_an_ended_instance_left_running_is_ended_with_it() {
    let (_base, _home, id, pid_file, sup) = leftover_module("leftover", 0);
    let pid = leftover_pid(&pid_file);
    assert!(
        ends_within(pid, 20),
        "a process the module started outlived the module's instance"
    );
    assert!(
        sup.pid(&id).is_none(),
        "the module's instance is still live"
    );
    no_job_is_kept(&sup);
    drop(sup);
}

/// #1178, #1450: a planned exit may leave a helper running while its restart waits for it. For
/// as long as it lives the helper is still recognised as the module's (the caller check), and
/// turning the module off ends it.
#[test]
fn a_planned_exits_helper_stays_the_modules_and_a_stop_ends_it() {
    let (_base, home, id, pid_file, sup) = leftover_module("held", 75);
    let pid = leftover_pid(&pid_file);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while sup.retired_jobs() == 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        sup.retired_jobs() >= 1,
        "the ended instance's job, with its helper still in it, was dropped"
    );
    let helper = Process::open(pid).expect("the helper is not running during the hold");
    assert!(helper.running(), "the helper ended during the hold");
    assert!(
        sup.process_in_module_job(&helper),
        "the helper is no longer recognised as the module's"
    );
    // The listed job is written down for the next hub (#1516).
    let written = || {
        let jobs = Instances::load(&home).jobs;
        jobs.iter()
            .any(|l| l.id == id && l.members.iter().any(|m| m.pid == pid))
    };
    while !written() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(written(), "the helper's job was not written down");
    sup.turn_off(&id).unwrap();
    assert!(
        ends_within(pid, 20),
        "turning the module off left its helper running"
    );
    assert!(sup.pid(&id).is_none(), "the module was started again");
    no_job_is_kept(&sup);
    drop(sup);
}

/// The instance number the supervisor recorded for `id`'s running instance.
fn recorded_instance(home: &Path, id: &str) -> u64 {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        if let Some(rec) = Instances::load(home).modules.get(id) {
            return rec.instance;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no instance was recorded"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// #1450: a module has one live instance. When a second start overlaps a first that still
/// runs, the first is ended with the start of the second and never left running untracked.
#[test]
fn an_overlapping_start_ends_the_earlier_instance() {
    let (_base, home, _exe, id) = adopted_home("overlap");
    let sup = common::start(&home, hub());
    let list = Registry::open_from_env(&home)
        .unwrap()
        .permission_list(&id)
        .unwrap();
    sup.grant_listed(
        &id,
        list.code(),
        &strs(&["hub.notify", "ui.window"]),
        &[],
        "dialog",
    )
    .unwrap();
    sup.turn_on(&id).unwrap();
    let first = sup.pid(&id).expect("the module did not start");
    let instance = recorded_instance(&home, &id);
    // The policy is told the instance ended while its process still runs, then asked to start
    // the module: the second start finds the first still listed.
    sup.feed(Ev::Exited {
        id: id.clone(),
        instance,
        code: 0,
    });
    sup.start_again(&id);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while sup.pid(&id) == Some(first) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let second = sup.pid(&id).expect("the second start did not happen");
    assert_ne!(second, first, "the second start did not happen");
    assert!(
        ends_within(first, 20),
        "the earlier instance ran on beside the later one"
    );
    let later = Process::open(second).expect("the later instance is gone");
    assert!(later.running(), "the later instance was ended too");
    // The earlier one's end is not taken for the later one's.
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(sup.pid(&id), Some(second));
    assert!(later.running());
    no_job_is_kept(&sup);
    drop(sup);
}

/// #1450: Remove ends what an ended instance left running (here a planned exit's helper, kept
/// while its restart is held).
#[test]
fn remove_ends_what_an_ended_instance_left_running() {
    let (_base, _home, id, pid_file, sup) = leftover_module("removed", 75);
    let pid = leftover_pid(&pid_file);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while sup.retired_jobs() == 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(sup.retired_jobs() >= 1, "the helper's job was dropped");
    assert!(Process::open(pid).is_ok_and(|p| p.running()));
    let _ = sup.remove(&id, None);
    assert!(
        ends_within(pid, 20),
        "Remove left the module's helper running"
    );
    assert!(sup.pid(&id).is_none(), "the module was started again");
    no_job_is_kept(&sup);
    drop(sup);
}

/// #1450: a planned exit keeps what it left running only while its restart is held for it. With
/// no restart held (here the policy had already counted the instance as ended), the leftover
/// is ended with the instance, long before the hold's cap.
#[test]
fn a_planned_exit_with_no_restart_held_keeps_nothing_running() {
    let (_base, home, id, pid_file, sup) = leftover_module_after("nohold", 75, 3000);
    let pid = leftover_pid(&pid_file);
    let instance = recorded_instance(&home, &id);
    sup.feed(Ev::Exited {
        id: id.clone(),
        instance,
        code: 0,
    });
    assert!(
        ends_within(pid, 25),
        "a planned exit with no restart held left its helper running"
    );
    assert!(sup.pid(&id).is_none(), "the module was started again");
    no_job_is_kept(&sup);
    drop(sup);
}

/// Ends the processes it holds when dropped, by handle.
struct Ended(Vec<Process>);

impl Drop for Ended {
    fn drop(&mut self) {
        for p in &self.0 {
            p.kill(1);
            let _ = p.wait();
        }
    }
}

/// An app that started a leftover and runs on, across a hub restart: the first hub has died
/// and a second one has taken the app back. Answers the app's pid and the leftover's.
fn taken_back(name: &str) -> (Folder, String, u32, u32, common::Reaped) {
    let (base, home, id, pid_file, first) = leftover_module_after(name, 0, 90_000);
    let leftover = leftover_pid(&pid_file);
    let app = first.pid(&id).expect("the app is not running");
    first.hub_dies();
    let sup = common::start(&home, hub());
    assert_eq!(sup.pid(&id), Some(app), "the app was not taken back");
    let p = Process::open(leftover).expect("the leftover is gone");
    assert!(p.running());
    assert!(
        sup.process_in_module_job(&p),
        "what the app started before the restart is not recognised as the app's"
    );
    (base, id, app, leftover, sup)
}

/// #1516: after a hub restart, turning the app off ends what it started before the restart.
#[test]
fn a_turn_off_after_a_hub_restart_ends_what_the_app_started_before_it() {
    let (_base, id, app, leftover, sup) = taken_back("restartoff");
    sup.turn_off(&id).unwrap();
    assert!(ends_within(app, 20), "the app runs on");
    assert!(ends_within(leftover, 20), "what it started runs on");
    no_job_is_kept(&sup);
    drop(sup);
}

/// #1516: so does Remove.
#[test]
fn a_remove_after_a_hub_restart_ends_what_the_app_started_before_it() {
    let (_base, id, app, leftover, sup) = taken_back("restartremove");
    let _ = sup.remove(&id, None);
    assert!(ends_within(app, 20), "the app runs on");
    assert!(ends_within(leftover, 20), "what it started runs on");
    no_job_is_kept(&sup);
    drop(sup);
}

/// #1516: an app found switched off at the start is ended with what it started.
#[test]
fn an_app_switched_off_while_hideout_was_away_ends_with_what_it_started() {
    let (_base, home, id, pid_file, first) = leftover_module_after("restartaway", 0, 90_000);
    let leftover = leftover_pid(&pid_file);
    let app = first.pid(&id).expect("the app is not running");
    first.hub_dies();
    Registry::open(&home, true)
        .unwrap()
        .set_enabled(&id, false)
        .unwrap();
    let sup = common::start(&home, hub());
    assert!(ends_within(app, 20), "the app runs on");
    assert!(ends_within(leftover, 20), "what it started runs on");
    assert!(sup.pid(&id).is_none());
    drop(sup);
}

/// A windowless `ping.exe` in a job of its own that only it holds once this returns, as an
/// ended instance of an earlier hub leaves one. Answers the job's name and the process.
// The caller ends it by handle ([`Ended`]); Windows keeps no zombie.
#[allow(clippy::zombie_processes)]
fn in_a_left_job(exe: &Path, id: &str) -> (String, Process) {
    // Named as [`hub`]'s supervisor names the app's jobs.
    let name = Job::name_for(&user(), id, std::process::id() as u64);
    let job = Job::create(&name, Caps::default()).unwrap();
    let child = job.spawn(long_ping(exe)).unwrap();
    (name, Process::open(child.id()).unwrap())
}

/// `exe` as a ping that runs for a minute, with no window.
fn long_ping(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.args(["-n", "60", "127.0.0.1"])
        .stdout(Stdio::null())
        .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

/// `run\instances.json` listing that job for `id`, its member's start time off by `off`.
fn list_left(home: &Path, id: &str, job: &str, p: &Process, off: u64) {
    Instances {
        jobs: vec![Listed {
            id: id.into(),
            job: job.into(),
            members: vec![Member {
                pid: p.pid(),
                started: p.started().unwrap() + off,
            }],
        }],
        ..Instances::default()
    }
    .save(home)
    .unwrap();
}

/// #1516: a job still listed for an app is listed again by every later hub, and a Remove then
/// ends it.
#[test]
fn a_listed_job_stays_listed_across_hub_restarts_and_is_ended_with_the_app() {
    let (_base, home, exe, id) = adopted_home("listed");
    // On, with no OK yet: nothing of it starts.
    Registry::open(&home, true)
        .unwrap()
        .set_enabled(&id, true)
        .unwrap();
    let (job, p) = in_a_left_job(&exe, &id);
    let pid = p.pid();
    list_left(&home, &id, &job, &p, 0);
    let held = Ended(vec![p]);
    for _ in 0..2 {
        let sup = common::start(&home, hub());
        assert_eq!(sup.retired_jobs(), 1, "the listed job was lost");
        assert!(sup.process_in_module_job(&held.0[0]));
        assert_eq!(Instances::load(&home).jobs[0].members[0].pid, pid);
        sup.hub_dies();
    }
    let sup = common::start(&home, hub());
    assert!(held.0[0].running(), "ended with the app still on");
    let _ = sup.remove(&id, None);
    assert!(ends_within(pid, 20), "Remove left what was listed running");
    no_job_is_kept(&sup);
    drop(sup);
    drop(held);
}

/// Whether `pid` is written down for a listed job within `secs`.
fn written_down(home: &Path, pid: u32, secs: u64) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        let jobs = Instances::load(home).jobs;
        if jobs.iter().any(|l| l.members.iter().any(|m| m.pid == pid)) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// #1588: what is written for a listed job follows what runs in it, so a later hub still finds
/// it, and a Remove ends it, when the processes first written down have ended.
#[test]
// Both processes are ended by handle ([`Ended`]).
#[allow(clippy::zombie_processes)]
fn a_listed_job_is_found_again_after_its_first_processes_have_ended() {
    let (_base, home, exe, id) = adopted_home("listedlater");
    // On, with no OK yet: nothing of it starts.
    Registry::open(&home, true)
        .unwrap()
        .set_enabled(&id, true)
        .unwrap();
    let name = Job::name_for(&user(), &id, std::process::id() as u64);
    let job = Job::create(&name, Caps::default()).unwrap();
    let first = job.spawn(long_ping(&exe)).unwrap();
    let first = Process::open(first.id()).unwrap();
    list_left(&home, &id, &name, &first, 0);
    let sup = common::start(&home, hub());
    // Joins after the job was listed, holding nothing on it.
    let child = long_ping(&exe).spawn().unwrap();
    let later = Process::open(child.id()).unwrap();
    job.assign(&later).unwrap();
    let mut held = Ended(vec![first, later]);
    drop(job);
    let later = held.0[1].pid();
    assert!(written_down(&home, later, 20), "it was not written down");
    held.0[0].kill(1);
    assert!(ends_within(held.0[0].pid(), 20));
    sup.hub_dies();
    let sup = common::start(&home, hub());
    assert_eq!(sup.retired_jobs(), 1, "the listed job was lost");
    // The next hub is told of what joins the job too.
    let child = long_ping(&exe).spawn().unwrap();
    held.0.push(Process::open(child.id()).unwrap());
    Job::open(&name).unwrap().assign(&held.0[2]).unwrap();
    let newest = held.0[2].pid();
    assert!(
        written_down(&home, newest, 20),
        "the next hub wasn't told of it"
    );
    let _ = sup.remove(&id, None);
    assert!(
        ends_within(later, 20) && ends_within(newest, 20),
        "Remove left what was listed running"
    );
    no_job_is_kept(&sup);
    drop(sup);
    drop(held);
}

/// #1516: what is listed for an app that is off is ended at the start.
#[test]
fn a_listed_job_of_an_app_that_is_off_is_ended_at_the_start() {
    let (_base, home, exe, id) = adopted_home("listedoff");
    let (job, p) = in_a_left_job(&exe, &id);
    list_left(&home, &id, &job, &p, 0);
    let held = Ended(vec![p]);
    let sup = common::start(&home, hub());
    assert!(ends_within(held.0[0].pid(), 20));
    no_job_is_kept(&sup);
    drop(sup);
    drop(held);
}

/// #1588: an app that is on, whose manifest `spoil` makes unusable, keeps what it left when a
/// hub starts, and turning it off still ends it.
fn left_outlasts_a_manifest(name: &str, spoil: impl Fn(&str) -> String) {
    let (_base, home, exe, id) = adopted_home(name);
    Registry::open(&home, true)
        .unwrap()
        .set_enabled(&id, true)
        .unwrap();
    let dir = home.join("modules").join(&id).join("1.0.0");
    let manifest = dir.join("module.toml");
    let was = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, spoil(&was)).unwrap();
    assert!(Registry::open(&home, true).unwrap().manifest(&id).is_none());
    let (job, p) = in_a_left_job(&exe, &id);
    list_left(&home, &id, &job, &p, 0);
    let held = Ended(vec![p]);
    let sup = common::start(&home, hub());
    assert_eq!(sup.retired_jobs(), 1, "the listed job was lost");
    assert!(
        !ends_within(held.0[0].pid(), 2),
        "ended for its manifest alone"
    );
    sup.turn_off(&id).unwrap();
    assert!(
        ends_within(held.0[0].pid(), 20),
        "turning it off left it running"
    );
    no_job_is_kept(&sup);
    drop(sup);
    drop(held);
}

#[test]
fn what_an_app_left_outlasts_a_manifest_that_cant_be_read() {
    left_outlasts_a_manifest("listedunread", |_| "not a manifest".into());
}

#[test]
fn what_an_app_left_outlasts_a_manifest_that_needs_a_newer_hub() {
    left_outlasts_a_manifest("listednewer", |m| {
        m.replace("hub = \"1.0\"", "hub = \"99.0\"")
    });
}

/// #1516: a listed job none of whose recorded processes is the one running is not taken for
/// the app's: nothing in it is ended.
#[test]
fn a_listed_job_that_cant_be_identified_is_left_alone() {
    let (_base, home, exe, id) = adopted_home("listedother");
    let (job, p) = in_a_left_job(&exe, &id);
    list_left(&home, &id, &job, &p, 1);
    let held = Ended(vec![p]);
    let sup = common::start(&home, hub());
    assert_eq!(sup.retired_jobs(), 0);
    assert!(Instances::load(&home).jobs.is_empty());
    sup.turn_off(&id).unwrap();
    assert!(held.0[0].running(), "an unidentified process was ended");
    drop(sup);
    drop(held);
}

/// #1516: a record's job is the app's only when the recorded process runs in it. Ending that
/// process ends nothing in a job it is not in.
#[test]
// Both processes are ended by handle ([`Ended`]).
#[allow(clippy::zombie_processes)]
fn a_recorded_job_without_the_recorded_process_is_not_ended() {
    let (_base, home, exe, id) = adopted_home("otherjob");
    let (job, other) = in_a_left_job(&exe, &id);
    let child = long_ping(&exe).spawn().unwrap();
    let app = Process::open(child.id()).unwrap();
    let record = Record {
        instance: 1,
        pid: app.pid(),
        started: Some(app.started().unwrap()),
        token: "t".into(),
        exe: exe.clone(),
        sha256: hideout_supervisor::sha256_file(&exe).unwrap(),
        job,
        image: None,
        earlier: None,
        version: None,
    };
    let mut records = Instances::default();
    records.modules.insert(id.clone(), record);
    records.save(&home).unwrap();
    let held = Ended(vec![other, app]);
    // The app is off, so the recorded process is ended.
    let sup = common::start(&home, hub());
    assert!(ends_within(held.0[1].pid(), 20), "the app runs on");
    assert!(
        held.0[0].running(),
        "a process that isn't the app's was ended"
    );
    drop(sup);
    drop(held);
}

/// #1516: a hub that takes an app back with its job hands the job again to what runs in it, so
/// the next hub opens it though whatever held it before has gone.
#[test]
// Both processes are ended by handle ([`Ended`]).
#[allow(clippy::zombie_processes)]
fn a_job_taken_back_is_handed_again_to_what_runs_in_it() {
    let (_base, home, exe, id) = adopted_home("handedagain");
    Registry::open(&home, true)
        .unwrap()
        .set_enabled(&id, true)
        .unwrap();
    let name = Job::name_for(&user(), &id, 1);
    let job = Job::create(&name, Caps::default()).unwrap();
    // One process holds the job; the app runs in it and holds nothing.
    let holder = job.spawn(long_ping(&exe)).unwrap();
    let holder = Process::open(holder.id()).unwrap();
    let child = long_ping(&exe).spawn().unwrap();
    let app = Process::open(child.id()).unwrap();
    job.assign(&app).unwrap();
    let record = Record {
        instance: 1,
        pid: app.pid(),
        started: Some(app.started().unwrap()),
        token: "t".into(),
        exe: exe.clone(),
        sha256: hideout_supervisor::sha256_file(&exe).unwrap(),
        job: name.clone(),
        image: None,
        earlier: None,
        version: None,
    };
    let mut records = Instances::default();
    records.modules.insert(id.clone(), record);
    records.save(&home).unwrap();
    let held = Ended(vec![holder, app]);
    let sup = common::start(&home, hub());
    assert_eq!(sup.pid(&id), Some(held.0[1].pid()), "not taken back");
    drop(job);
    held.0[0].kill(1);
    assert!(ends_within(held.0[0].pid(), 20));
    sup.hub_dies();
    let again = Job::open(&name).expect("the job lost its name with the hub");
    assert!(again.holds(&held.0[1]).unwrap());
    drop(again);
    drop(held);
}

/// #1588: hubs that come after the one that gave a process a handle on its job give it no
/// other.
#[test]
// The process is ended by handle ([`Ended`]).
#[allow(clippy::zombie_processes)]
fn a_restarted_hub_gives_a_process_no_second_handle() {
    let (_base, home, exe, id) = adopted_home("onehandle");
    Registry::open(&home, true)
        .unwrap()
        .set_enabled(&id, true)
        .unwrap();
    let name = Job::name_for(&user(), &id, 1);
    let job = Job::create(&name, Caps::default()).unwrap();
    let child = job.spawn(long_ping(&exe)).unwrap();
    let app = Process::open(child.id()).unwrap();
    let record = Record {
        instance: 1,
        pid: app.pid(),
        started: Some(app.started().unwrap()),
        token: "t".into(),
        exe: exe.clone(),
        sha256: hideout_supervisor::sha256_file(&exe).unwrap(),
        job: name.clone(),
        image: None,
        earlier: None,
        version: None,
    };
    let mut records = Instances::default();
    records.modules.insert(id.clone(), record);
    records.save(&home).unwrap();
    let held = Ended(vec![app]);
    let sup = common::start(&home, hub());
    assert_eq!(sup.pid(&id), Some(held.0[0].pid()), "not taken back");
    drop(job);
    let first = Instances::load(&home).handed.remove(&name).unwrap();
    // The app, and whatever Windows started in the job for it.
    assert!(first.iter().any(|h| h.pid == held.0[0].pid()), "{first:?}");
    sup.hub_dies();
    for _ in 0..2 {
        let sup = common::start(&home, hub());
        assert_eq!(sup.pid(&id), Some(held.0[0].pid()), "not taken back");
        let now = &Instances::load(&home).handed[&name];
        assert!(first.iter().all(|h| now.contains(h)), "{first:?} {now:?}");
        sup.hub_dies();
    }
    drop(held);
}

/// #1516: a job is opened for an app only under a name the hub gives that app's jobs. Another
/// app's name, recorded or listed for it, is not used: only the recorded process is ended.
#[test]
// Both processes are ended by handle ([`Ended`]).
#[allow(clippy::zombie_processes)]
fn a_job_of_another_apps_name_is_not_used() {
    let (_base, home, exe, id) = adopted_home("othername");
    let name = Job::name_for(&user(), &format!("{id}-other"), 1);
    let job = Job::create(&name, Caps::default()).unwrap();
    let first = job.spawn(long_ping(&exe)).unwrap();
    let second = job.spawn(long_ping(&exe)).unwrap();
    let app = Process::open(first.id()).unwrap();
    let other = Process::open(second.id()).unwrap();
    let record = Record {
        instance: 1,
        pid: app.pid(),
        started: Some(app.started().unwrap()),
        token: "t".into(),
        exe: exe.clone(),
        sha256: hideout_supervisor::sha256_file(&exe).unwrap(),
        job: name.clone(),
        image: None,
        earlier: None,
        version: None,
    };
    let listed = Listed {
        id: id.clone(),
        job: name,
        members: vec![Member {
            pid: other.pid(),
            started: other.started().unwrap(),
        }],
    };
    let mut records = Instances {
        jobs: vec![listed],
        ..Instances::default()
    };
    records.modules.insert(id.clone(), record);
    records.save(&home).unwrap();
    let held = Ended(vec![other, app]);
    // The app is off, so the recorded process is ended.
    let sup = common::start(&home, hub());
    assert!(ends_within(held.0[1].pid(), 20), "the app runs on");
    assert_eq!(sup.retired_jobs(), 0, "another app's job was listed");
    assert!(Instances::load(&home).jobs.is_empty());
    assert!(held.0[0].running(), "ended through another app's job");
    drop(sup);
    drop(held);
    drop(job);
}

/// A module that is not adopted (a sideload or catalog one whose files changed) is never worded
/// as waiting for the OK: the wording is for adopted apps only (the driver also checks the
/// source). This guards the outcome; the void flag is only set on the adopted path.
#[test]
fn a_changed_module_that_is_not_adopted_is_never_worded_as_waiting_for_the_ok() {
    let (_base, home, exe, id) = adopted_home("notadopted");
    let id = id.as_str();
    let hub = hub();
    let sup = common::start(&home, hub.clone());
    let list = Registry::open_from_env(&home)
        .unwrap()
        .permission_list(id)
        .unwrap();
    let shown: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
    sup.grant_listed(id, list.code(), &shown, &[], "dialog")
        .unwrap();
    let mut bytes = std::fs::read(&exe).unwrap();
    bytes.extend_from_slice(b"tampered");
    std::fs::write(&exe, &bytes).unwrap();
    let inv = home.join("inventory.json");
    let text = std::fs::read_to_string(&inv).unwrap();
    let re: Vec<&str> = text.split("\"source\"").collect();
    assert_eq!(re.len(), 2, "one module");
    let tail = re[1].replacen("\"adopted\"", "\"sideload\"", 1);
    assert_ne!(tail, re[1]);
    std::fs::write(&inv, format!("{}\"source\"{tail}", re[0])).unwrap();
    {
        let mut reg = Registry::open_from_env(&home).unwrap();
        reg.set_enabled(id, true).unwrap();
    }
    sup.feed(hideout_supervisor::policy::Ev::Enable { id: id.into() });
    assert!(sup.pid(id).is_none(), "started a changed module");
    let fact = |k: &str| hub.read(|r| r.fact(&format!("module.{id}.{k}")).cloned());
    assert_ne!(fact("failed"), Some(serde_json::json!("ok")));
    assert_ne!(
        fact("reason"),
        Some(serde_json::json!(hideout_supervisor::words::WAITS_FOR_OK))
    );
    drop(sup);
}

/// An app file that is there but can't be read (another program holds it) is refused with its
/// own line, nothing starts, and the user's Allow is kept: once the file can be read, Turn on
/// starts it with no new OK.
#[test]
fn an_app_file_that_cant_be_read_is_refused_and_the_ok_is_kept() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let (_base, home, exe, id) = adopted_home("unreadable");
    let id = id.as_str();
    let hub = hub();
    let sup = common::start(&home, hub.clone());
    let list = Registry::open_from_env(&home)
        .unwrap()
        .permission_list(id)
        .unwrap();
    let all = strs(&["hub.notify", "ui.window"]);
    sup.grant_listed(id, list.code(), &all, &[], "dialog")
        .unwrap();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&exe)
        .unwrap();
    let words = hideout_supervisor::words::CANT_READ_APP_FILE;

    // The user's Turn on: refused with its own mark (the page words it), not saved as on,
    // nothing started.
    let refused = sup.turn_on(id).unwrap_err();
    assert!(refused.starts_with("app-file-unreadable"), "{refused}");
    assert!(!Registry::open_from_env(&home).unwrap().hub.enabled(id));
    assert!(sup.pid(id).is_none());

    // The hub's own start (the app is on): refused, worded as a failed start with that line,
    // never as waiting for the OK.
    Registry::open_from_env(&home)
        .unwrap()
        .set_enabled(id, true)
        .unwrap();
    sup.feed(hideout_supervisor::policy::Ev::Enable { id: id.into() });
    assert!(
        sup.pid(id).is_none(),
        "started from a file it could not read"
    );
    let fact = |k: &str| hub.read(|r| r.fact(&format!("module.{id}.{k}")).cloned());
    assert_eq!(fact("failed"), Some(serde_json::json!("launch")));
    assert_eq!(fact("reason"), Some(serde_json::json!(words)));

    // Nothing was withdrawn.
    let reg = Registry::open_from_env(&home).unwrap();
    let m = &reg.inventory.modules[id];
    assert_eq!(m.granted, all);
    assert!(m.pending_permissions.is_empty());
    assert!(m.bound.as_ref().is_some_and(|b| !b.void));

    drop(held);
    sup.turn_on(id).expect("turn_on once the file can be read");
    assert!(sup.pid(id).is_some());

    drop(sup);
}
