// SPDX-License-Identifier: MIT
//! The user's click on the tray's **Gaming mode** (contract v1.41): the router takes the word at
//! once, so no model load starts while the file is written, and `hideout.toml`'s `[gaming] on`
//! keeps it for the next start. This is the one writer of that key. Nothing else turns the
//! toggle on or off: no app, call, pipe, lab verb or detection.

use std::path::Path;
use std::sync::Mutex;

use hideout_router::server::Hub;

/// What the user is told when the click couldn't be saved. The toggle still holds until Hideout
/// quits, so the words say what to do.
pub const NOT_SAVED: &str = "Hideout couldn't save Gaming mode, so it goes back to how it was when Hideout restarts. To try again, click Gaming mode in the tray menu twice.";

/// Saves one at a time, each writing what the router holds when its turn comes, so a quick second
/// click always leaves the file as the last click did.
static SAVING: Mutex<()> = Mutex::new(());

/// Applies the click now and saves it off the UI thread. `told` hears the words of a save that
/// failed (the hub shows a notification).
pub fn click(
    home: &Path,
    hub: &Hub,
    on: bool,
    told: impl Fn(&str) + Send + 'static,
) -> std::thread::JoinHandle<()> {
    hub.act(|r| r.set_gaming_toggle(on));
    let (home, hub) = (home.to_path_buf(), hub.clone());
    std::thread::spawn(move || {
        if let Err(e) = save(&home, &hub) {
            log::warn!("gaming mode: not saved to hideout.toml: {e}");
            told(NOT_SAVED);
        }
    })
}

/// The user's **I'm not gaming** (contract v1.50): every game that runs now is set aside until
/// its own process exits. Memory only: nothing is saved, and the toggle is left as it is (while
/// it is on, it still holds). The tray calls this in-process, like [`click`]; no pipe verb
/// carries it, so no other program can unpause work.
// The tray item that calls it is the next slice (gaming v2 PR B); until then only tests do.
#[cfg_attr(not(test), allow(dead_code))]
pub fn not_gaming(hub: &Hub) {
    hub.act(|r| r.set_gaming_not_gaming());
}

/// Writes `[gaming] on` as the router holds it now.
pub fn save(home: &Path, hub: &Hub) -> Result<(), String> {
    let _one = SAVING.lock().unwrap_or_else(|e| e.into_inner());
    let on = hub.read(|r| r.gaming_toggle());
    let mut reg = hideout_registry::Registry::open_from_env(home).map_err(|e| format!("{e:?}"))?;
    reg.set_gaming_on(on).map_err(|e| format!("{e:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hideout_router::{Router, Settings};
    use std::sync::mpsc;

    fn hub() -> Hub {
        let router = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
        let (events, _rx) = mpsc::channel();
        Hub::new(router, events)
    }

    fn home(name: &str) -> std::path::PathBuf {
        let d = crate::scratch::temp_dir().join(format!("hideout-gaming-{name}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn toml_on(home: &Path) -> bool {
        hideout_registry::Registry::open_from_env(home)
            .unwrap()
            .hub
            .gaming_on()
    }

    /// A click reaches the router at once and `hideout.toml` after; the next hub start reads it.
    #[test]
    fn a_click_is_applied_at_once_and_saved_and_survives_a_restart() {
        let home = home("click");
        let hub = hub();
        let told = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let t = told.clone();
        click(&home, &hub, true, move |w| t.lock().unwrap().push(w.into()))
            .join()
            .unwrap();
        assert!(hub.read(|r| r.gaming().on && r.gaming_toggle()));
        assert!(toml_on(&home), "not in hideout.toml");
        // A new hub on the same folder starts with it on, as router_start does.
        assert!(hideout_registry::Registry::open_from_env(&home)
            .unwrap()
            .hub
            .gaming_on());
        click(&home, &hub, false, |_| {}).join().unwrap();
        assert!(!hub.read(|r| r.gaming().on));
        assert!(!toml_on(&home));
        assert!(told.lock().unwrap().is_empty());
    }

    /// A save that fails still changes the router and tells the user what to do.
    #[test]
    fn a_failed_save_says_what_to_do_and_keeps_the_toggle_for_this_run() {
        let home = home("fail");
        // A file where the hub folder should be: the registry can't open there.
        let blocked = home.join("file");
        std::fs::write(&blocked, "x").unwrap();
        let hub = hub();
        let told = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let t = told.clone();
        click(&blocked, &hub, true, move |w| {
            t.lock().unwrap().push(w.into())
        })
        .join()
        .unwrap();
        assert!(hub.read(|r| r.gaming().on));
        assert_eq!(*told.lock().unwrap(), [NOT_SAVED]);
    }
}
