// SPDX-License-Identifier: MIT
//! The **Access** page: the apps' permissions grouped by the thing they touch
//! (`hideout_shell::access_view`). A second view of the Apps page's Permissions sections, with
//! no permission logic of its own: it reads the same `Registry::permission_view`, builds the
//! same sections (`permission_actions::section_for`), turns an item off with the same call
//! (`revoke_items_in`, router first), and never grants. **Change…** leaves a request for the Apps
//! page (`review_ask`), which opens that app's hub-drawn dialog; Allow there is the user's click.
//!
//! The two pages tell each other of a change through two flags here (no timer): the Apps page
//! re-reads after a turn-off made here, and this page re-reads after anything changed there.
#![cfg_attr(not(windows), allow(dead_code))]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use hideout_registry::Registry;
use hideout_router::server::Hub;
use hideout_shell::access_view::{self, AccessAsk, ThingGroup};
use hideout_shell::permission_dialog::Section;
use hideout_supervisor::contain::Open;
use hideout_supervisor::driver::TurnedOff;
use hideout_supervisor::instances::{left_unread, running_as};

/// Counts the Apps page's re-reads of the permissions (a grant, a turn-off, a module's start).
static PERMS_READ: AtomicU64 = AtomicU64::new(0);
/// This page turned something off since the Apps page last looked.
static TURNED_OFF: AtomicBool = AtomicBool::new(false);

/// The Apps page read the permissions again.
pub fn perms_read() {
    PERMS_READ.fetch_add(1, Ordering::Relaxed);
}

/// Whether this page turned something off since the last call. One use.
pub fn take_turned_off() -> bool {
    TURNED_OFF.swap(false, Ordering::Relaxed)
}

pub const NOT_SAVED: &str = hideout_supervisor::words::NOT_SAVED;

/// What a turn-off meant for the app that runs, as far as the page says it.
#[derive(Clone, Copy)]
enum After {
    Nothing,
    /// A restart was started to apply it.
    Restarts,
    /// Nothing could tell whether the app runs.
    Unreached,
    /// Turning it off doesn't limit it (#1529), or that couldn't be checked (#1534): why.
    Still(Open),
    /// Saved secrets turned off while the app runs: it keeps what it read (#1534).
    KeepsRead,
}

/// What the turn-off's reply says it meant. What stays not limited comes first: nothing about
/// a restart changes that.
fn after_of(off: &TurnedOff, raw: &str) -> After {
    if let Some((_, why)) = off.not_limited.iter().find(|(r, _)| r == raw) {
        After::Still(*why)
    } else if off.applies.restarts() {
        After::Restarts
    } else if off.applies.unreached() {
        After::Unreached
    } else if off.keeps_read {
        After::KeepsRead
    } else {
        After::Nothing
    }
}

/// What a turn-off says: the note when it wasn't saved, else "Turned off", with what it meant
/// for the running app `name` (a manifest name: already made safe to draw where it is read).
fn turned_off_said(note: Option<&str>, name: Option<&str>, after: After) -> String {
    use hideout_supervisor::words;
    match (note, name, after) {
        (Some(n), ..) => n.to_string(),
        (None, Some(name), After::Restarts) => words::turned_off_restarts(name),
        (None, Some(name), After::Unreached) => words::turned_off_unreached(name),
        (None, Some(name), After::Still(why)) => match why {
            Open::Own => words::turned_off_still_can(name),
            Open::Devices => words::turned_off_still_devices(name),
            Open::Unchecked => words::turned_off_unchecked(name),
            Open::Earlier => words::turned_off_earlier(name),
        },
        (None, name, After::KeepsRead) => words::turned_off_keeps_read(name),
        _ => "Turned off".to_string(),
    }
}

pub struct AccessPage {
    home: PathBuf,
    hub: Hub,
    /// Every app with permissions, by id (a change of their facts is the event that re-reads).
    ids: Vec<String>,
    groups: Vec<ThingGroup>,
    /// The containment setting as last read with the permissions; `None` when it couldn't be.
    contains: Option<bool>,
    /// Apps left running before a Hideout restart couldn't be looked for (#1534).
    unread: bool,
    seen: Vec<Option<serde_json::Value>>,
    stamp: u64,
    note: Option<String>,
    said: Vec<String>,
}

/// The sections of every app that has permissions, as the Apps page builds them, and the
/// containment setting they were built with (`None` when nothing could be read).
fn sections(home: &std::path::Path) -> (Vec<Section>, Option<bool>) {
    let Ok(reg) = Registry::open_from_env(home) else {
        return (Vec::new(), None);
    };
    let contains = reg.hub.appcontainer();
    let sections = reg
        .inventory
        .modules
        .keys()
        .filter_map(|id| {
            let view = reg.permission_view(id).ok()?;
            let mut s = crate::permission_actions::section_for(id, &view, contains)?;
            // How the app runs now counts over how it would start next (#1529).
            s.held = s.held.as_run(running_as(home, id));
            Some(s)
        })
        .collect();
    (sections, Some(contains))
}

impl AccessPage {
    pub fn new(home: PathBuf, hub: Hub) -> Self {
        let mut p = Self {
            home,
            hub,
            ids: Vec::new(),
            groups: Vec::new(),
            contains: None,
            unread: false,
            seen: Vec::new(),
            stamp: PERMS_READ.load(Ordering::Relaxed),
            note: None,
            said: Vec::new(),
        };
        p.refresh();
        p
    }

    /// Reads the permissions again (after an action and on a change; never per frame).
    fn refresh(&mut self) {
        let (s, contains) = sections(&self.home);
        self.ids = s.iter().map(|s| s.id.clone()).collect();
        self.groups = access_view::group(&s);
        self.contains = contains;
        self.unread = left_unread(&self.home);
    }

    /// Re-reads when the Apps page did, or when an app's state changed (its start can void a
    /// grant) or what is known of an earlier copy did (#1534).
    fn sync(&mut self) {
        let stamp = PERMS_READ.load(Ordering::Relaxed);
        let states: Vec<Option<serde_json::Value>> = self.hub.read(|r| {
            self.ids
                .iter()
                .flat_map(|id| crate::permission_actions::read_again_on(id))
                .map(|key| r.fact(&key).cloned())
                .collect()
        });
        if stamp != self.stamp || states != self.seen {
            self.stamp = stamp;
            self.seen = states;
            self.refresh();
        }
    }

    /// Turn off one allowed item: the router first, then the file. Never asks, never grants.
    fn turn_off(&mut self, app: &str, raw: &str) {
        let r = hideout_supervisor::driver::revoke_items_in(
            &self.home,
            &self.hub,
            app,
            Some(std::slice::from_ref(&raw.to_string())),
        );
        self.note = None;
        // Already off: nothing moved, and the re-read row shows how it is (#1586).
        if matches!(&r, Err(e) if !e.not_allowed.is_empty()) {
            self.refresh();
            TURNED_OFF.store(true, Ordering::Relaxed);
            return;
        }
        // The app restarts when the turn-off changes how it is contained (#1451): said with
        // the turn-off. How the restart ended is the Apps page's row to say.
        let after = match &r {
            Ok(off) => after_of(off, raw),
            Err(_) => After::Nothing,
        };
        let name = self
            .groups
            .iter()
            .flat_map(|g| &g.rows)
            .find(|row| row.app == app)
            .map(|row| row.name.clone())
            // A line never shows the id (#1561).
            .filter(|n| hideout_supervisor::words::app_name(app, n).is_some());
        if let Err(e) = r {
            log::warn!("permissions: {app}: turn off not saved ({e})");
            // Stopped so it doesn't keep running as it was allowed before: said with it.
            let note = if e.stopped {
                hideout_supervisor::words::NOT_SAVED_STOPPED.to_string()
            } else if e.keeps_read {
                hideout_supervisor::words::not_saved_keeps_read(name.as_deref())
            } else {
                NOT_SAVED.to_string()
            };
            self.note = Some(note);
        }
        self.refresh();
        TURNED_OFF.store(true, Ordering::Relaxed);
        self.said.push(turned_off_said(
            self.note.as_deref(),
            name.as_deref(),
            after,
        ));
    }
}

#[cfg(windows)]
impl hideout_shell::Page for AccessPage {
    fn id(&self) -> &str {
        access_view::ID
    }

    fn title(&self) -> &str {
        access_view::TITLE
    }

    fn icon(&self) -> &str {
        access_view::ICON
    }

    /// At the launcher's foot, above Settings.
    fn at_bottom(&self) -> bool {
        true
    }

    fn take_said(&mut self) -> Vec<String> {
        std::mem::take(&mut self.said)
    }

    fn ui(&mut self, ui: &mut hideout_shell::egui::Ui, t: &hideout_shell::theme::Tokens) {
        self.sync();
        let ask = hideout_shell::egui::ScrollArea::vertical()
            .id_salt("hub.access.scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let note = self.note.as_deref();
                access_view::access_ui(ui, t, &self.groups, self.contains, note, self.unread)
            })
            .inner;
        match ask {
            Some(AccessAsk::TurnOff { app, raw }) => self.turn_off(&app, &raw),
            Some(AccessAsk::Change { app }) => {
                // The dialog is the Apps page's: leave the request and show that page.
                crate::review_ask::push(&app, crate::review_ask::Pressed::Review);
                hideout_shell::open_module(crate::modules_page::ID);
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1451: a turn-off that restarts the app says so, by the app's name.
    #[test]
    fn a_turn_off_says_when_the_app_restarts_to_apply() {
        assert_eq!(turned_off_said(None, None, After::Restarts), "Turned off");
        assert_eq!(
            turned_off_said(None, Some("Art"), After::Nothing),
            "Turned off"
        );
        assert_eq!(
            turned_off_said(None, Some("Art"), After::Restarts),
            "Turned off. Art restarts to apply."
        );
        assert_eq!(
            turned_off_said(None, Some("Art"), After::Unreached),
            "Turned off. If Art is running, choose Turn off in its row's menu on the Apps page, then Turn on, to apply."
        );
        assert_eq!(
            turned_off_said(Some(NOT_SAVED), Some("Art"), After::Restarts),
            NOT_SAVED
        );
    }

    /// #1529: a turn-off that doesn't limit what it names says so, by why, ahead of what a
    /// restart would say; a failed save still says it wasn't saved.
    #[test]
    fn a_turn_off_says_what_the_app_can_still_do() {
        let open = off(
            &[("net", Open::Own), ("device.hid:keyboard", Open::Devices)],
            true,
        );
        let said = |raw| turned_off_said(None, Some("Art"), after_of(&open, raw));
        assert_eq!(said("net"), "Turned off. Art can still do this on its own.");
        assert_eq!(
            said("device.hid:keyboard"),
            "Turned off. Art can still do this while any device permission is allowed: Windows \
             treats them as one."
        );
        let still = after_of(&open, "net");
        assert_eq!(
            turned_off_said(Some(NOT_SAVED), Some("Art"), still),
            NOT_SAVED
        );
        // Another item's reason says nothing about this one.
        assert_eq!(said("files"), "Turned off. Art restarts to apply.");
        let through = after_of(&off(&[], false), "lighting.write");
        assert_eq!(turned_off_said(None, Some("Art"), through), "Turned off");
    }

    fn off(open: &[(&str, Open)], restarts: bool) -> TurnedOff {
        use hideout_supervisor::driver::Applies;
        TurnedOff {
            left: Vec::new(),
            not_limited: open.iter().map(|(r, w)| (r.to_string(), *w)).collect(),
            applies: if restarts {
                Applies::Restarting(std::sync::mpsc::channel().1)
            } else {
                Applies::Unchanged
            },
            keeps_read: false,
        }
    }

    /// #1534: saved secrets turned off while the app runs say what it keeps; when it doesn't
    /// run, the usual words.
    #[test]
    fn a_turn_off_of_saved_secrets_says_what_the_running_app_keeps() {
        let mut o = off(&[], false);
        let said = |o: &TurnedOff| turned_off_said(None, Some("Art"), after_of(o, "secrets"));
        assert_eq!(said(&o), "Turned off");
        o.keeps_read = true;
        assert_eq!(
            said(&o),
            "Turned off. Art keeps anything it already read until it stops."
        );
        assert_eq!(
            turned_off_said(Some(NOT_SAVED), Some("Art"), after_of(&o, "secrets")),
            NOT_SAVED
        );
    }

    /// #1534: when Hideout couldn't check how the app runs, the turn-off claims no limit.
    #[test]
    fn a_turn_off_of_an_unchecked_app_claims_no_limit() {
        let said = |why| {
            let o = off(&[("net", why)], true);
            turned_off_said(None, Some("Art"), after_of(&o, "net"))
        };
        assert_eq!(
            said(Open::Unchecked),
            "Turned off. Couldn't check if Art can still do this on its own. Restart your PC so \
             Hideout can check again."
        );
        assert_eq!(
            said(Open::Earlier),
            "Turned off. An earlier copy of Art may still do this. Restart your PC to end it."
        );
    }

    /// A folder of its own with one app in a hub folder, asking for `net` and waiting; returns
    /// (the folder, the hub folder).
    fn one_app(name: &str) -> (PathBuf, PathBuf) {
        app_asking(name, "net")
    }

    /// [`one_app`], asking for `item`.
    fn app_asking(name: &str, item: &str) -> (PathBuf, PathBuf) {
        std::env::set_var("HIDEOUT_DEV_UNSIGNED", "1");
        let base = crate::scratch::temp_dir()
            .join(format!("hideout-access-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let folder = base.join("manifest");
        std::fs::create_dir_all(&folder).unwrap();
        // The app's program file: plain text, never run.
        std::fs::write(base.join("app.exe"), "placeholder, not a program").unwrap();
        let exe = base
            .join("app.exe")
            .display()
            .to_string()
            .replace('\\', "/");
        std::fs::write(
            folder.join("module.toml"),
            format!(
                "id = \"example.lab.access\"\nname = \"Art\"\nversion = \"1.0.0\"\n\
                 kind = \"adopted\"\nfamily = \"arete\"\nhub = \"1.0\"\nrun = [\"{exe}\"]\n\
                 api = {{ arete = \"1.0\" }}\npermissions = [\"{item}\"]\n"
            ),
        )
        .unwrap();
        let home = base.join("home");
        let mut reg = Registry::open(&home, true).unwrap();
        reg.register_adopted(&folder, "2026-11-13T00:00:00Z", &|_, _| Ok(()))
            .unwrap();
        (base, home)
    }

    fn a_hub() -> Hub {
        let router = hideout_router::Router::new(Default::default(), Box::new(|_, a| a.to_vec()));
        let (events, _rx) = std::sync::mpsc::channel();
        Hub::new(router, events)
    }

    /// #1534: apps left running couldn't be looked for since the PC started: the page says so,
    /// and a row of an app that would read as limited says it couldn't be checked.
    #[cfg(windows)]
    #[test]
    fn the_page_says_when_apps_left_running_couldnt_be_looked_for() {
        use hideout_supervisor::instances::Instances;
        let (base, home) = one_app("unread");
        // The containment setting on: an app that doesn't run reads as limited.
        let config = home.join("hideout.toml");
        let mut text = std::fs::read_to_string(&config).unwrap_or_default();
        text.push_str("\n[supervisor]\nappcontainer = true\n");
        std::fs::write(&config, text).unwrap();
        let hub = a_hub();
        let seen = || {
            let p = AccessPage::new(home.clone(), hub.clone());
            assert_eq!(p.contains, Some(true));
            let unchecked: usize = p.groups.iter().map(ThingGroup::unchecked).sum();
            (p.unread, unchecked)
        };
        assert_eq!(seen(), (false, 0));
        let unread = Instances {
            unread: Some(u64::MAX),
            ..Instances::default()
        };
        unread.save(&home).unwrap();
        assert_eq!(seen(), (true, 1));
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// #1529: a registry that can't be read picks no card.
    #[test]
    fn an_unread_registry_claims_nothing() {
        let home =
            crate::scratch::temp_dir().join(format!("hideout-access-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("inventory.json"), "not json").unwrap();
        let (list, contains) = sections(&home);
        assert!(list.is_empty());
        assert_eq!(contains, None);
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// #1529: nor does a settings file that can't be read.
    #[test]
    fn an_unreadable_settings_file_claims_nothing() {
        let home =
            crate::scratch::temp_dir().join(format!("hideout-access-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("hideout.toml"), "not toml [").unwrap();
        let (list, contains) = sections(&home);
        assert!(list.is_empty());
        assert_eq!(contains, None);
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// One test: the flags are process-wide.
    #[test]
    fn a_turn_off_is_told_once() {
        take_turned_off();
        assert!(!take_turned_off());
        TURNED_OFF.store(true, Ordering::Relaxed);
        assert!(take_turned_off());
        assert!(!take_turned_off());
        let n = PERMS_READ.load(Ordering::Relaxed);
        perms_read();
        assert!(PERMS_READ.load(Ordering::Relaxed) > n);

        // #1586: a Turn off that finds the item already off says nothing of its own; the rows
        // are read again.
        let (base, home) = one_app("already-off");
        let mut p = AccessPage::new(home, a_hub());
        p.turn_off("example.lab.access", "net");
        assert_eq!((p.note.take(), p.said.len()), (None, 0));
        assert!(take_turned_off());
        std::fs::remove_dir_all(&base).unwrap();

        // #1534: saved secrets turned off for a running app, and the turn-off can't be saved:
        // the note says what the app keeps.
        let id = "example.lab.access";
        let (base, home) = app_asking("keeps-read", "secrets");
        let config = home.join("hideout.toml");
        let mut text = std::fs::read_to_string(&config).unwrap_or_default();
        text.push_str("\n[supervisor]\nappcontainer = true\n");
        std::fs::write(&config, text).unwrap();
        let mut reg = Registry::open(&home, true).unwrap();
        let list = reg.permission_list(id).unwrap();
        let all: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
        let now = "2026-11-13T00:00:00Z";
        reg.approve_listed(id, list.code(), &all, &[], now, "dialog", false)
            .unwrap();
        reg.set_enabled(id, true).unwrap();
        let mut router =
            hideout_router::Router::new(Default::default(), Box::new(|_, a| a.to_vec()));
        router.load_registry(&reg);
        drop(reg);
        let (events, _rx) = std::sync::mpsc::channel();
        let hub = Hub::new(router, events);
        hub.act(|r| r.publish(&format!("module.{id}.state"), "running".into()));
        let mut p = AccessPage::new(home.clone(), hub);
        // Another writer holds the record.
        std::fs::write(home.join("inventory.lock"), "").unwrap();
        p.turn_off(id, "secrets");
        let said = hideout_supervisor::words::not_saved_keeps_read(Some("Art"));
        assert_eq!(p.note.as_ref(), Some(&said));
        assert_eq!(p.said, vec![said]);
        take_turned_off();
        std::fs::remove_dir_all(&base).unwrap();
    }
}
