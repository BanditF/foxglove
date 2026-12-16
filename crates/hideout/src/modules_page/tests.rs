use super::*;
use hideout_shell::modules_list::Installed;
use hideout_supervisor::data_choice::{DataChoice, DataRule};
use serde_json::json;

#[test]
fn the_hub_starts_with_only_the_modules_page() {
    let pages = pages(
        Vec::new(),
        None,
        None,
        false,
        None,
        None,
        None,
        None,
        None,
        None,
    );
    assert_eq!(pages.len(), 1);
    assert_eq!((pages[0].id(), pages[0].title()), (ID, TITLE));
    assert_eq!(
        hideout_shell::window_title(pages[0].title()),
        "Hideout \u{b7} Apps"
    );
}

#[test]
fn the_page_lists_every_installed_module_from_its_facts() {
    let facts: Facts = Box::new(|k| match k {
        "module.m.a.state" => Some(json!("crash-stopped")),
        "module.m.b.state" => Some(json!("restarting")),
        "module.m.b.restart" => Some(json!({"delay_s": 4, "crash": 2, "of": 5})),
        _ => None,
    });
    let inst = |id: &str, name: &str| Installed {
        adopted: false,
        dev: false,
        dev_folder: None,
        id: id.into(),
        name: name.into(),
        version: "1.0.0".into(),
        enabled: true,
    };
    let mut page = ModulesPage {
        installed: vec![inst("m.a", "Art"), inst("m.b", "Beat"), inst("m.c", "Chat")],
        facts: Some(facts),
        actions: None,
        safe_by_closes: false,
        finder: None,
        fresh: None,
        grant: None,
        perm: None,
        discover: None,
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
    };
    let (rows, counting) = page.rows();
    let words: Vec<_> = rows.iter().map(|r| r.state.as_str()).collect();
    assert_eq!(
        words,
        [
            "Stopped after 5 crashes",
            "Restarting in 4 s, try 3 of 5",
            "On"
        ]
    );
    assert!(counting);
}

/// #1054.1: a list from the inventory watch replaces the page's at its next frame (a
/// removed row goes, an installed one comes); the same list again asks for nothing.
#[test]
fn the_page_takes_the_watchs_fresh_list() {
    let inst = |id: &str, name: &str| Installed {
        adopted: false,
        dev: false,
        dev_folder: None,
        id: id.into(),
        name: name.into(),
        version: "1.0.0".into(),
        enabled: true,
    };
    let fresh = Fresh::default();
    let mut page = ModulesPage {
        installed: vec![inst("m.a", "Art"), inst("m.b", "Beat")],
        facts: None,
        actions: None,
        safe_by_closes: false,
        finder: None,
        fresh: Some(fresh.clone()),
        discover: None,
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
        grant: None,
        perm: None,
    };
    let ids = |page: &mut ModulesPage| -> Vec<String> {
        page.rows().0.into_iter().map(|r| r.id).collect()
    };
    assert_eq!(ids(&mut page), ["m.a", "m.b"]);
    assert!(fresh.put(vec![inst("m.b", "Beat"), inst("m.c", "Chat")]));
    assert_eq!(ids(&mut page), ["m.b", "m.c"]);
    // Taken once: a Turn off on the page sticks until the watch reads something new.
    page.set_enabled("m.c", false);
    assert!(!page
        .rows()
        .0
        .iter()
        .any(|r| r.id == "m.c" && r.state == "On"));
    assert!(!fresh.put(vec![inst("m.b", "Beat"), inst("m.c", "Chat")]));
    assert!(!page
        .rows()
        .0
        .iter()
        .any(|r| r.id == "m.c" && r.state == "On"));
}

#[test]
fn installed_reads_an_empty_folder_as_nothing() {
    let dir = crate::scratch::temp_dir().join(format!("hideout-modpage-{}", std::process::id()));
    assert!(installed(&dir).is_empty());
}

/// What the page asked of the supervisor, in order.
#[derive(Clone, Default)]
struct Log(std::rc::Rc<std::cell::RefCell<Vec<String>>>);

impl Actions for Log {
    fn start_normally(&self) {
        self.0.borrow_mut().push("start-normally".into());
    }
    fn start_again(&self, id: &str) {
        self.0.borrow_mut().push(format!("start-again {id}"));
    }
    fn start_with_defaults(&self, id: &str) {
        self.0.borrow_mut().push(format!("defaults {id}"));
    }
    fn go_back(&self, id: &str) {
        self.0.borrow_mut().push(format!("go-back {id}"));
    }
    fn restart(&self, id: &str) {
        self.0.borrow_mut().push(format!("restart {id}"));
    }
    fn turn_off(&self, id: &str) -> Result<(), String> {
        self.0.borrow_mut().push(format!("turn-off {id}"));
        // "m.stuck" is a module whose off can't be saved; "m.broken", off nor on.
        if id == "m.stuck" || id == "m.broken" {
            return Err("inventory not written".into());
        }
        Ok(())
    }
    fn turn_on(&self, id: &str) -> Result<(), String> {
        self.0.borrow_mut().push(format!("turn-on {id}"));
        // "m.nosave" is a module whose row can't be saved as on.
        if id == "m.nosave" || id == "m.broken" {
            return Err("inventory not written".into());
        }
        Ok(())
    }
    fn take_on_busy(&self, id: &str) -> bool {
        id == "m.nosave"
    }
    // "m.pending" is a module whose Turn off still waits; "m.a" is at its second choice.
    fn off_pending(&self, id: &str) -> bool {
        id == "m.pending"
    }
    fn latest_choice(&self, id: &str) -> u64 {
        if id == "m.a" {
            2
        } else {
            0
        }
    }
    fn begin_hand_over(&self, id: &str) -> Result<(), String> {
        self.0.borrow_mut().push(format!("begin {id}"));
        if id == "m.pending" {
            return Err(hideout_supervisor::driver::OFF_PENDING.into());
        }
        if id == "m.nosave" || id == "m.broken" {
            return Err("inventory not written".into());
        }
        Ok(())
    }
    fn end_hand_over(&self, id: &str, went: bool) -> bool {
        self.0.borrow_mut().push(format!("end {id} {went}"));
        true
    }
    fn check_for_updates(&self, id: &str) {
        self.0.borrow_mut().push(format!("check {id}"));
    }
    fn force_update(&self, id: &str) {
        self.0.borrow_mut().push(format!("force {id}"));
    }
    fn remove(&self, id: &str, _: DataChoice) -> Result<(), String> {
        self.0.borrow_mut().push(format!("remove {id}"));
        // "m.bad" is a module the supervisor can't remove.
        if id == "m.bad" {
            return Err("still running".into());
        }
        Ok(())
    }
    fn update_hideout_url(&self, id: &str) -> Option<String> {
        match id {
            "m.tag" => Some(TAG.into()),
            "m.off" => Some("https://example.invalid/hideout-v0.4.0".into()),
            _ => None,
        }
    }
}

fn one_row(log: Log, id: &str, enabled: bool) -> ModulesPage {
    ModulesPage {
        installed: vec![Installed {
            adopted: true,
            id: id.into(),
            name: "Art".into(),
            version: "1.0.0".into(),
            enabled,
            dev: false,
            dev_folder: None,
        }],
        facts: None,
        actions: Some(Box::new(log)),
        safe_by_closes: false,
        restarts: Default::default(),
        done: Default::default(),
        grant: None,
        perm: None,
        finder: None,
        fresh: None,
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
        discover: None,
    }
}

/// #1553: a Turn off that still waits wins over a dialog's follow-on start.
#[test]
fn nothing_follows_while_a_turn_off_waits() {
    use crate::permission_actions::{Done, Then};
    let log = Log::default();
    let mut page = one_row(log.clone(), "m.pending", false);
    for handover in [false, true] {
        page.after_allow(Done {
            id: "m.pending".into(),
            code: String::new(),
            chosen: Vec::new(),
            declined: Vec::new(),
            then: Then::TurnOn,
            handover,
        });
    }
    page.turn_on_now("m.pending");
    assert!(log.0.borrow().is_empty());
    // The Off arrived between the check and the hand-over: handled, no plain start.
    assert!(page.begin_hand_over("m.pending", None));
    assert_eq!(*log.0.borrow(), vec!["begin m.pending".to_string()]);
    assert!(!page.installed[0].enabled);
}

/// #1553: an overtaken answer says nothing, a newer list of apps wins over an older
/// answer, and a lost save leaves a line under the row.
#[test]
fn a_waiting_answer_applies_only_while_it_is_current() {
    use hideout_shell::modules_list::Does;
    let answer = |does, nth, turned, listed| super::Answer {
        id: "m.a".into(),
        does,
        nth,
        turned,
        listed,
    };
    let mut page = one_row(Log::default(), "m.a", true);
    page.late_answer(answer(Does::TurnOff, 1, Turned::Saved, false));
    assert!(page.installed[0].enabled, "overtaken");
    page.late_answer(answer(Does::TurnOff, 2, Turned::Saved, true));
    assert!(page.installed[0].enabled, "the newer list wins");
    page.late_answer(answer(Does::TurnOff, 2, Turned::Saved, false));
    assert!(!page.installed[0].enabled);
    page.late_answer(answer(Does::TurnOn, 2, Turned::Lost, false));
    assert!(!page.installed[0].enabled);
    assert_eq!(
        page.ask.turn_on_line("m.a"),
        Some(hideout_shell::dev_settings::UNFINISHED)
    );
}

/// #1553: quitting waits for a choice until it is answered.
#[test]
fn a_waiting_choice_counts_as_an_unfinished_save() {
    // A count of its own: other tests share the process's.
    let saves = std::sync::Arc::<hideout_shell::settings_writer::Unfinished>::default();
    let answered = counted_in(&saves, |_, _| {});
    let dropped = counted_in(&saves, |_, _| {});
    assert_eq!(saves.count(), 2);
    answered(1, Turned::Saved);
    assert_eq!(saves.count(), 1);
    drop(dropped);
    assert_eq!(saves.count(), 0);
}

/// Slice 2: what follows an Allow. Turn on goes to the supervisor and the row reads on;
/// Change only records; a supervisor that refuses leaves the row off.
#[test]
fn after_allow_turns_on_only_when_the_allow_says_so() {
    use crate::permission_actions::{Done, Then};
    let done = |then| Done {
        id: "m.a".into(),
        code: String::new(),
        chosen: Vec::new(),
        declined: Vec::new(),
        then,
        handover: false,
    };
    let inst = Installed {
        adopted: true,
        id: "m.a".into(),
        name: "Art".into(),
        version: "1.0.0".into(),
        enabled: false,
        dev: false,
        dev_folder: None,
    };
    let log = Log::default();
    let mut page = ModulesPage {
        installed: vec![inst],
        facts: None,
        actions: Some(Box::new(log.clone())),
        safe_by_closes: false,
        restarts: Default::default(),
        done: Default::default(),
        grant: None,
        perm: None,
        finder: None,
        fresh: None,
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
        discover: None,
    };
    page.after_allow(done(Then::Nothing));
    assert!(log.0.borrow().is_empty());
    assert!(!page.installed[0].enabled);
    page.after_allow(done(Then::TurnOn));
    assert_eq!(*log.0.borrow(), ["turn-on m.a"]);
    assert!(page.installed[0].enabled);
}

/// A promised hand-over saves the row as on before anything else, so a hub that exits while
/// the copy leaves still starts the app at its next start.
#[test]
fn a_hand_over_saves_the_row_as_on_first() {
    use crate::permission_actions::{Done, Then};
    let inst = Installed {
        adopted: true,
        id: "m.a".into(),
        name: "Art".into(),
        version: "1.0.0".into(),
        enabled: false,
        dev: false,
        dev_folder: None,
    };
    let log = Log::default();
    let mut page = ModulesPage {
        installed: vec![inst],
        facts: None,
        actions: Some(Box::new(log.clone())),
        safe_by_closes: false,
        restarts: Default::default(),
        done: Default::default(),
        grant: None,
        perm: None,
        finder: None,
        fresh: None,
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
        discover: None,
    };
    page.after_allow(Done {
        id: "m.a".into(),
        code: String::new(),
        chosen: Vec::new(),
        declined: Vec::new(),
        then: Then::TurnOn,
        handover: true,
    });
    assert_eq!(
        *log.0.borrow(),
        ["begin m.a", "end m.a true", "turn-on m.a"]
    );
}

/// A hand-over whose row can't be saved as on holds nothing: the hold is never ended (there
/// is none, and ending it as "went" would save the row as on), and the plain start that
/// follows fails, so the row stays off.
#[test]
fn a_hand_over_that_cannot_be_saved_holds_nothing_and_leaves_the_row_off() {
    use crate::permission_actions::{Done, Then};
    let inst = Installed {
        adopted: true,
        id: "m.broken".into(),
        name: "Art".into(),
        version: "1.0.0".into(),
        enabled: false,
        dev: false,
        dev_folder: None,
    };
    let log = Log::default();
    let mut page = ModulesPage {
        installed: vec![inst],
        facts: None,
        actions: Some(Box::new(log.clone())),
        safe_by_closes: false,
        restarts: Default::default(),
        done: Default::default(),
        grant: None,
        perm: None,
        finder: None,
        fresh: None,
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
        discover: None,
    };
    page.after_allow(Done {
        id: "m.broken".into(),
        code: String::new(),
        chosen: Vec::new(),
        declined: Vec::new(),
        then: Then::TurnOn,
        handover: true,
    });
    // No "end": a hold that was never taken is not released.
    assert_eq!(*log.0.borrow(), ["begin m.broken", "turn-on m.broken"]);
    assert!(!page.installed[0].enabled);
    // Nothing is left for `settle_hand_over` to finish later.
    page.settle_hand_over(false);
    assert_eq!(log.0.borrow().len(), 2);
    assert!(!page.installed[0].enabled);
}

/// #1553: a hand-over refused for a held settings file ends there. The row says Hideout was
/// busy, and no start follows beside the copy that was never asked to quit. The line goes
/// once the app is on, here by a list another writer saved.
#[test]
fn a_busy_hand_over_says_so_and_starts_nothing() {
    use crate::permission_actions::{Done, Then};
    use hideout_supervisor::words::TURN_ON_BUSY;
    let inst = |enabled| Installed {
        adopted: true,
        id: "m.nosave".into(),
        name: "Art".into(),
        version: "1.0.0".into(),
        enabled,
        dev: false,
        dev_folder: None,
    };
    let log = Log::default();
    let mut page = ModulesPage {
        installed: vec![inst(false)],
        facts: None,
        actions: Some(Box::new(log.clone())),
        safe_by_closes: false,
        restarts: Default::default(),
        done: Default::default(),
        grant: None,
        perm: None,
        finder: None,
        fresh: None,
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
        discover: None,
    };
    page.after_allow(Done {
        id: "m.nosave".into(),
        code: String::new(),
        chosen: Vec::new(),
        declined: Vec::new(),
        then: Then::TurnOn,
        handover: true,
    });
    page.settle_hand_over(false);
    assert_eq!(*log.0.borrow(), ["begin m.nosave"]);
    assert!(!page.installed[0].enabled);
    assert_eq!(page.done.module(), None);
    let (rows, _) = page.rows();
    assert_eq!(rows[0].turn_on_note.as_deref(), Some(TURN_ON_BUSY));
    page.installed = vec![inst(true)];
    let (rows, _) = page.rows();
    assert_eq!(rows[0].turn_on_note, None);
    assert_eq!(page.ask.turn_on_line("m.nosave"), None);
}

const TAG: &str = "https://github.com/BanditF/foxglove/releases/tag/hideout-v0.4.0";

/// Needs a newer Hideout rows (#991): Update Hideout opens the release the catalog names
/// when it is a hideout-v* page on the allow-list, else no page at all (gap 6); no
/// supervisor, no page. (The click itself opens a browser, so the page it would open is
/// checked instead.)
#[test]
fn update_hideout_on_a_row_opens_the_release_it_needs() {
    use hideout_shell::modules_list::Does;
    let facts: Facts = Box::new(|k| match k {
        "module.m.tag.state" | "module.m.off.state" | "module.m.none.state" => {
            Some(json!("needs-hub"))
        }
        _ => None,
    });
    let inst = |id: &str| Installed {
        adopted: false,
        dev: false,
        dev_folder: None,
        id: id.into(),
        name: id.into(),
        version: "1.0.0".into(),
        enabled: true,
    };
    let log = Log::default();
    let mut page = ModulesPage {
        installed: vec![inst("m.tag"), inst("m.off"), inst("m.none")],
        facts: Some(facts),
        actions: Some(Box::new(log.clone())),
        safe_by_closes: false,
        discover: None,
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
        grant: None,
        perm: None,
        finder: None,
        fresh: None,
    };
    let (rows, _) = page.rows();
    for r in &rows {
        let p = r.primary.as_ref().unwrap();
        assert_eq!(
            (p.label.as_str(), p.does),
            ("Update Hideout", Does::UpdateHub)
        );
    }
    assert_eq!(page.update_page("m.tag").as_deref(), Some(TAG));
    assert_eq!(page.update_page("m.off"), None);
    assert_eq!(page.update_page("m.none"), None);
    page.actions = None;
    assert_eq!(page.update_page("m.tag"), None);
    assert!(log.0.borrow().is_empty());
}

/// The states #1086 publishes (#983): Waiting names the root by its name with Go to it;
/// Update ready's Force reaches the supervisor; Update waiting for you's Review opens the
/// page; a quarantined row is red with Start again.
#[test]
fn the_waiting_update_and_quarantine_rows() {
    use hideout_shell::modules_list::{Click, Does};
    let facts: Facts = Box::new(|k| match k {
        "module.m.a.state" => Some(json!("waiting")),
        "module.m.a.waiting" => Some(json!("m.l")),
        "module.m.l.state" => Some(json!("crash-stopped")),
        "module.m.b.state" => Some(json!("update-busy")),
        "module.m.c.state" => Some(json!("update-waiting")),
        "module.m.q.state" => Some(json!("quarantined")),
        _ => None,
    });
    let inst = |id: &str, name: &str| Installed {
        adopted: false,
        dev: false,
        dev_folder: None,
        id: id.into(),
        name: name.into(),
        version: "1.0.0".into(),
        enabled: true,
    };
    let log = Log::default();
    let mut page = ModulesPage {
        installed: vec![
            inst("m.a", "Art"),
            inst("m.l", "Link"),
            inst("m.b", "Beat"),
            inst("m.c", "Chat"),
            inst("m.q", "Quill"),
        ],
        facts: Some(facts),
        actions: Some(Box::new(log.clone())),
        safe_by_closes: false,
        discover: None,
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
        grant: None,
        perm: None,
        finder: None,
        fresh: None,
    };
    let (rows, _) = page.rows();
    let get = |id: &str| rows.iter().find(|r| r.id == id).unwrap().clone();
    let a = get("m.a");
    assert_eq!(a.state, "Waiting for Link");
    assert!(!a.stopped, "only the root is red");
    let p = a.primary.unwrap();
    assert_eq!((p.label.as_str(), p.does), ("Go to Link", Does::GoTo));
    let b = get("m.b");
    assert_eq!(b.state, "Update ready");
    assert_eq!(b.primary.unwrap().does, Does::Force);
    let c = get("m.c");
    assert_eq!(c.state, "Update waiting for you");
    assert_eq!(c.primary.unwrap().label, "Review");
    let q = get("m.q");
    assert_eq!(q.state, "Quill's page couldn't be shown");
    assert_eq!(q.label, "Quill's page couldn't be shown");
    assert!(q.stopped);
    assert_eq!(q.primary.unwrap().does, Does::StartAgain);
    page.on_click(Click::Primary("m.b".into(), Does::Force));
    page.on_click(Click::Primary("m.q".into(), Does::StartAgain));
    assert_eq!(*log.0.borrow(), ["force m.b", "start-again m.q"]);
}

/// A withdrawn module's row (#1026): "Withdrawn · 0.5.0" with Check for updates, which
/// reaches the supervisor; turned off, "Off · 0.5.0 was withdrawn", still no Turn on.
#[test]
fn a_withdrawn_row_checks_for_updates() {
    use hideout_shell::modules_list::{Click, Does};
    let off = std::rc::Rc::new(std::cell::Cell::new(false));
    let o = off.clone();
    let check = std::rc::Rc::new(std::cell::Cell::new(None::<&str>));
    let ch = check.clone();
    let facts: Facts = Box::new(move |k| match k {
        "module.m.a.state" => Some(json!(if o.get() { "off" } else { "revoked" })),
        "module.m.a.revoked" => Some(json!({"version": "0.5.0", "reason": "x"})),
        "module.m.a.check" => ch.get().map(|c| json!(c)),
        _ => None,
    });
    let log = Log::default();
    let mut page = ModulesPage {
        installed: vec![Installed {
            adopted: false,
            dev: false,
            dev_folder: None,
            id: "m.a".into(),
            name: "Art".into(),
            version: "0.5.0".into(),
            enabled: true,
        }],
        facts: Some(facts),
        actions: Some(Box::new(log.clone())),
        safe_by_closes: false,
        discover: None,
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
        grant: None,
        perm: None,
        finder: None,
        fresh: None,
    };
    let (rows, _) = page.rows();
    assert_eq!(rows[0].state, "Withdrawn \u{b7} 0.5.0");
    assert!(rows[0].stopped);
    let p = rows[0].primary.clone().unwrap();
    assert_eq!(
        (p.label.as_str(), p.does),
        ("Check for updates", Does::CheckUpdates)
    );
    // The click stays on Apps: the result shows under the row.
    page.on_click(Click::Primary("m.a".into(), Does::CheckUpdates));
    assert_eq!(*log.0.borrow(), ["check m.a"]);
    assert_eq!(rows[0].check_note, None);
    check.set(Some("checking"));
    let (rows, _) = page.rows();
    assert_eq!(
        rows[0].check_note.as_deref(),
        Some("Checking Art's source\u{2026}")
    );
    assert!(rows[0].checking);
    check.set(Some("none"));
    let (rows, _) = page.rows();
    assert_eq!(
        rows[0].check_note.as_deref(),
        Some("No new version yet. Checked just now.")
    );
    assert!(!rows[0].checking);
    off.set(true);
    page.installed[0].enabled = false;
    let (rows, _) = page.rows();
    assert_eq!(rows[0].state, "Off \u{b7} 0.5.0 was withdrawn");
    assert!(rows[0].off && !rows[0].stopped);
    assert_eq!(rows[0].primary.as_ref().unwrap().does, Does::CheckUpdates);
}

/// Safe mode: the banner shows, every enabled row reads "On · not started in safe mode", and
/// Start normally goes to the supervisor. Once `hub.safe_mode` is off the banner goes.
#[test]
fn start_normally_from_the_banner_reaches_the_supervisor() {
    use hideout_shell::modules_list::{Click, Does};
    let safe = std::rc::Rc::new(std::cell::Cell::new(true));
    let s = safe.clone();
    let facts: Facts = Box::new(move |k| (k == "hub.safe_mode").then(|| json!(s.get())));
    let log = Log::default();
    let inst = |id: &str, name: &str, enabled: bool| Installed {
        adopted: false,
        dev: false,
        dev_folder: None,
        id: id.into(),
        name: name.into(),
        version: "1.0.0".into(),
        enabled,
    };
    let mut page = ModulesPage {
        installed: vec![inst("m.a", "Art", true), inst("m.o", "Oak", false)],
        facts: Some(facts),
        actions: Some(Box::new(log.clone())),
        safe_by_closes: true,
        finder: None,
        fresh: None,
        grant: None,
        perm: None,
        discover: None,
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
    };
    assert!(page.safe_mode());
    let (rows, _) = page.rows();
    let words: Vec<_> = rows.iter().map(|r| r.state.as_str()).collect();
    assert_eq!(words, ["On \u{b7} not started in safe mode", "Off"]);
    // Turn on in safe mode (#1033): saved on, the row reads as the others, nothing opens.
    page.on_click(Click::Primary("m.o".into(), Does::TurnOn));
    assert!(page.installed[1].enabled, "Turn on didn't stick to the row");
    let (rows, _) = page.rows();
    assert!(
        rows.iter()
            .all(|r| r.state == "On \u{b7} not started in safe mode"),
        "{:?}",
        rows.iter().map(|r| &r.state).collect::<Vec<_>>()
    );
    page.on_click(Click::StartNormally);
    assert_eq!(*log.0.borrow(), ["turn-on m.o", "start-normally"]);
    safe.set(false);
    assert!(!page.safe_mode());
    let (rows, _) = page.rows();
    assert_eq!(rows[0].state, "On");
    assert_eq!(rows[1].state, "On");
}

/// Remove from Hideout: the menu only asks, a Remove without its confirm does nothing, the
/// confirm removes once (the supervisor stops and the registry forgets), Cancel asks
/// for nothing, and the row goes.
#[test]
fn remove_needs_the_confirm_and_reaches_the_supervisor_once() {
    use hideout_shell::modules_list::Click;
    let inst = |id: &str| Installed {
        adopted: true,
        id: id.into(),
        name: id.into(),
        version: "1.0.0".into(),
        enabled: true,
        dev: false,
        dev_folder: None,
    };
    let log = Log::default();
    let mut page = ModulesPage {
        installed: vec![inst("m.a"), inst("m.b")],
        facts: None,
        actions: Some(Box::new(log.clone())),
        safe_by_closes: false,
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
        grant: None,
        perm: None,
        finder: None,
        fresh: None,
        discover: None,
    };
    let ids =
        |p: &mut ModulesPage| -> Vec<String> { p.rows().0.into_iter().map(|r| r.id).collect() };
    // Not asked: ignored.
    page.on_click(Click::Remove("m.a".into()));
    assert!(log.0.borrow().is_empty());
    // Asking removes nothing.
    page.on_click(Click::AskRemove("m.a".into()));
    assert!(log.0.borrow().is_empty());
    assert_eq!(page.ask.pending(), Some("m.a"));
    // The confirm for another module is not this one's.
    page.on_click(Click::Remove("m.b".into()));
    assert!(log.0.borrow().is_empty());
    // Cancel: nothing, and a later Remove is unasked again.
    page.on_click(Click::CancelRemove);
    page.on_click(Click::Remove("m.a".into()));
    assert!(log.0.borrow().is_empty());
    assert_eq!(ids(&mut page), ["m.a", "m.b"]);
    // Ask, confirm: once.
    page.on_click(Click::AskRemove("m.a".into()));
    page.on_click(Click::Remove("m.a".into()));
    page.on_click(Click::Remove("m.a".into()));
    assert_eq!(*log.0.borrow(), ["remove m.a"]);
    assert_eq!(page.ask.pending(), None);
    // The row does not vanish on Ok: it reads Removing until the inventory's list drops it.
    use hideout_shell::modules_list::Removal;
    assert_eq!(ids(&mut page), ["m.a", "m.b"]);
    let removal = |p: &mut ModulesPage, id: &str| {
        p.rows().0.into_iter().find(|r| r.id == id).unwrap().removal
    };
    assert_eq!(removal(&mut page, "m.a"), Some(Removal::Removing));
    assert_eq!(removal(&mut page, "m.b"), None);
    // The list without it: the row and its state go.
    page.installed.retain(|m| m.id != "m.a");
    page.ask
        .retain_listed(|id| page.installed.iter().any(|m| m.id == id));
    assert_eq!(ids(&mut page), ["m.b"]);
    assert_eq!(page.ask.state("m.a"), None);
}

/// A Remove that fails keeps the row with an error (Try again asks again, Close puts it
/// away); one that fails after the module stopped (the supervisor says so) shows the same.
#[test]
fn a_failed_remove_keeps_the_row_with_an_error() {
    use hideout_shell::modules_list::{Click, Removal};
    let inst = |id: &str| Installed {
        adopted: false,
        id: id.into(),
        name: id.into(),
        version: "1.0.0".into(),
        enabled: true,
        dev: false,
        dev_folder: None,
    };
    let fresh = Fresh::default();
    let mut page = ModulesPage {
        installed: vec![inst("m.bad"), inst("m.late")],
        facts: None,
        actions: Some(Box::new(Log::default())),
        safe_by_closes: false,
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
        grant: None,
        perm: None,
        finder: None,
        fresh: Some(fresh.clone()),
        discover: None,
    };
    let state = |p: &mut ModulesPage, id: &str| {
        p.rows()
            .0
            .into_iter()
            .find(|r| r.id == id)
            .map(|r| r.removal)
    };
    page.on_click(Click::AskRemove("m.bad".into()));
    page.on_click(Click::Remove("m.bad".into()));
    assert_eq!(state(&mut page, "m.bad"), Some(Some(Removal::Failed)));
    // Try again asks (the error goes, the confirm shows); Close puts the error away.
    page.on_click(Click::AskRemove("m.bad".into()));
    assert_eq!(state(&mut page, "m.bad"), Some(None));
    assert_eq!(page.ask.pending(), Some("m.bad"));
    page.on_click(Click::CancelRemove);
    page.on_click(Click::AskRemove("m.bad".into()));
    page.on_click(Click::Remove("m.bad".into()));
    page.on_click(Click::DismissRemove("m.bad".into()));
    assert_eq!(state(&mut page, "m.bad"), Some(None));
    // Failing after it stopped: the supervisor's word reaches the row.
    assert!(fresh.put_failed("m.late"));
    assert_eq!(state(&mut page, "m.late"), Some(Some(Removal::Failed)));
}

/// #1553: a Turn off that fails draws nothing as Off (the supervisor's fact says what the
/// row is), and a Start again refused for a held settings file says so.
#[test]
fn a_failed_turn_off_leaves_the_app_on_in_the_list() {
    use hideout_shell::modules_list::{Click, Does};
    use hideout_supervisor::words::START_AGAIN_BUSY;
    let inst = |id: &str| Installed {
        adopted: false,
        id: id.into(),
        name: id.into(),
        version: "1.0.0".into(),
        enabled: true,
        dev: false,
        dev_folder: None,
    };
    let log = Log::default();
    let mut page = ModulesPage {
        installed: vec![inst("m.stuck"), inst("m.fine"), inst("m.nosave")],
        facts: None,
        actions: Some(Box::new(log.clone())),
        safe_by_closes: false,
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
        grant: None,
        perm: None,
        finder: None,
        fresh: None,
        discover: None,
    };
    let enabled =
        |p: &ModulesPage, id: &str| -> bool { p.installed.iter().any(|m| m.id == id && m.enabled) };
    page.on_click(Click::Primary("m.stuck".into(), Does::TurnOff));
    page.on_click(Click::Primary("m.fine".into(), Does::TurnOff));
    assert_eq!(*log.0.borrow(), ["turn-off m.stuck", "turn-off m.fine"]);
    assert!(enabled(&page, "m.stuck"));
    assert!(!enabled(&page, "m.fine"));
    assert_eq!(page.ask.turn_on_line("m.stuck"), None);
    page.on_click(Click::Primary("m.nosave".into(), Does::StartAgainOn));
    assert_eq!(log.0.borrow().last().unwrap(), "turn-on m.nosave");
    assert_eq!(page.ask.turn_on_line("m.nosave"), Some(START_AGAIN_BUSY));
    // No unsaved Off on the row any more: the line goes.
    page.rows();
    assert_eq!(page.ask.turn_on_line("m.nosave"), None);
    // Turn on refused the same way: the app stays off and its row says so, there.
    page.set_enabled("m.nosave", false);
    page.on_click(Click::Primary("m.nosave".into(), Does::TurnOn));
    let busy = hideout_supervisor::words::TURN_ON_BUSY;
    assert_eq!(page.ask.turn_on_line("m.nosave"), Some(busy));
    assert!(!enabled(&page, "m.nosave"));
    // As after Allow and start: the same line.
    page.ask.clear_turn_on_failed("m.nosave");
    page.turn_on_now("m.nosave");
    assert_eq!(page.ask.turn_on_line("m.nosave"), Some(busy));
    assert!(!enabled(&page, "m.nosave"));
}

/// Without a supervisor (a second hub) the confirm removes nothing and the row stays.
#[test]
fn without_a_supervisor_remove_changes_nothing() {
    use hideout_shell::modules_list::Click;
    let mut page = ModulesPage {
        installed: vec![Installed {
            adopted: false,
            id: "m.a".into(),
            name: "Art".into(),
            version: "1.0.0".into(),
            enabled: true,
            dev: false,
            dev_folder: None,
        }],
        facts: None,
        actions: None,
        safe_by_closes: false,
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
        grant: None,
        perm: None,
        finder: None,
        fresh: None,
        discover: None,
    };
    page.on_click(Click::AskRemove("m.a".into()));
    page.on_click(Click::Remove("m.a".into()));
    assert_eq!(page.installed.len(), 1);
}

/// A rebuild restart is handed to the shell once: not on the first frame (nothing new),
/// once when the fact appears, not again on a redraw, and again after the app left Running.
#[test]
fn a_rebuild_restart_is_told_once_per_appearance() {
    use hideout_shell::Page;
    let facts: std::sync::Arc<
        std::sync::Mutex<std::collections::HashMap<String, serde_json::Value>>,
    > = Default::default();
    let f = facts.clone();
    let mut page = ModulesPage {
        installed: vec![hideout_shell::modules_list::Installed {
            id: "m.a".into(),
            name: "Art".into(),
            version: "1".into(),
            enabled: true,
            adopted: false,
            dev: true,
            dev_folder: None,
        }],
        facts: Some(Box::new(move |k: &str| f.lock().unwrap().get(k).cloned())),
        actions: None,
        safe_by_closes: false,
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
        grant: None,
        perm: None,
        finder: None,
        fresh: None,
        discover: None,
    };
    let set = |state: &str, at: Option<&str>| {
        let mut m = facts.lock().unwrap();
        m.insert("module.m.a.state".into(), state.into());
        match at {
            Some(a) => m.insert("module.m.a.rebuilt".into(), a.into()),
            None => m.remove("module.m.a.rebuilt"),
        };
    };
    set("running", None);
    page.rows();
    assert!(page.take_said().is_empty());
    set("running", Some("20:41"));
    page.rows();
    assert_eq!(page.take_said(), ["Art rebuilt and restarted"]);
    page.rows();
    page.rows();
    assert!(page.take_said().is_empty(), "a redraw says nothing");
    set("restarting", None);
    page.rows();
    set("running", Some("20:41"));
    page.rows();
    assert_eq!(page.take_said(), ["Art rebuilt and restarted"]);
}

/// #1451, checklist 4: a restart that applied a turn-off is handed to the shell once per
/// restart: not on the first frame (the window opening on a line already there), not on a
/// redraw, and again for the next restart. So is the stop when it couldn't restart.
#[test]
fn a_restart_to_apply_is_told_once_per_restart() {
    use hideout_shell::Page;
    let facts: std::sync::Arc<
        std::sync::Mutex<std::collections::HashMap<String, serde_json::Value>>,
    > = Default::default();
    let page = || {
        let f = facts.clone();
        ModulesPage {
            installed: vec![hideout_shell::modules_list::Installed {
                id: "m.a".into(),
                name: "Art".into(),
                version: "1".into(),
                enabled: true,
                adopted: false,
                dev: false,
                dev_folder: None,
            }],
            facts: Some(Box::new(move |k: &str| f.lock().unwrap().get(k).cloned())),
            actions: None,
            safe_by_closes: false,
            restarts: Default::default(),
            done: Default::default(),
            ask: Default::default(),
            told: Default::default(),
            off_for_update: Default::default(),
            focus_row: None,
            no_card: Default::default(),
            host: None,
            grant: None,
            perm: None,
            finder: None,
            fresh: None,
            discover: None,
        }
    };
    let set = |state: &str, at: Option<serde_json::Value>, failed: Option<&str>| {
        let mut m = facts.lock().unwrap();
        m.insert("module.m.a.state".into(), state.into());
        for (k, v) in [("restarted", at), ("failed", failed.map(Into::into))] {
            match v {
                Some(v) => m.insert(format!("module.m.a.{k}"), v),
                None => m.remove(&format!("module.m.a.{k}")),
            };
        }
    };
    const SAID: &str = "Art restarted to apply your change";
    let mut p = page();
    set("running", None, None);
    p.rows();
    assert!(p.take_said().is_empty());
    set("restarting", None, None);
    p.rows();
    assert!(p.take_said().is_empty(), "nothing before it runs again");
    set("running", Some("20:41".into()), None);
    p.rows();
    assert_eq!(p.take_said(), [SAID]);
    p.rows();
    p.rows();
    assert!(p.take_said().is_empty(), "a redraw says nothing");
    // The next restart, in the same minute and with no time known: told again, once.
    set("restarting", None, None);
    p.rows();
    set("running", Some(true.into()), None);
    p.rows();
    p.rows();
    assert_eq!(p.take_said(), [SAID]);
    // A window opened while the line is there says nothing.
    let mut opened = page();
    opened.rows();
    opened.rows();
    assert!(opened.take_said().is_empty(), "not on window open");
    // It couldn't restart: the stop is told once.
    set("install-failed", None, Some("apply"));
    p.rows();
    p.rows();
    assert_eq!(
        p.take_said(),
        ["Art stopped. Couldn't restart to apply your change."]
    );
    // Stopped because a turn-off couldn't be saved: its own line, told once.
    set("install-failed", None, Some("unsaved"));
    p.rows();
    p.rows();
    assert_eq!(
        p.take_said(),
        ["Art stopped. Your change couldn't be saved."]
    );
}

/// A changed app on the Apps page (window-free, a fake machine and a temp hub folder): the row
/// says so with **Update in Hideout** (Not now on the card does not hide it), the click
/// registers the new file, opens the Allow dialog, says "Updated ..." and the row reads the
/// new version; a refused-for-OK app reads "Waits for your OK" afterwards.
#[test]
fn a_changed_app_reads_changed_and_update_in_hideout_registers_it() {
    use crate::discover::tests::{sib, sib_added_and_allowed, sib_write, Pick, GADGET};
    use crate::discover::{DiscoverUi, Note};
    use hideout_shell::modules_list::{Click, Does};
    let mut s = sib("row-changed-click");
    sib_added_and_allowed(&s);
    sib_write(&mut s, "0.2.0", "svc2.exe", b"program v2");
    let home = s.home.clone();
    let router = hideout_router::Router::new(
        hideout_router::Settings::default(),
        Box::new(|_, asked| asked.to_vec()),
    );
    let (events, _rx) = std::sync::mpsc::channel();
    let hub = hideout_router::server::Hub::new(router, events);
    let mut d = DiscoverUi {
        machine: Box::new(s.f),
        picker: Box::new(Pick(None)),
        home: home.clone(),
        state: Default::default(),
        quiet: false,
        update_wanted: None,
        turn_off_wanted: None,
        set_aside: Box::new(|_: &str, _: &str| Ok(())),
    };
    let installed = read_installed(&home).unwrap();
    let ids: Vec<String> = installed.iter().map(|m| m.id.clone()).collect();
    d.state.scan(d.machine.as_ref(), &home, &ids, true);
    assert_eq!(d.state.found.len(), 1);
    let state = std::rc::Rc::new(std::cell::RefCell::new(Vec::<(String, String)>::new()));
    let st = state.clone();
    let facts: Facts = Box::new(move |k| {
        st.borrow()
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| json!(v))
    });
    let mut page = ModulesPage {
        installed,
        facts: Some(facts),
        actions: None,
        safe_by_closes: false,
        finder: None,
        fresh: None,
        grant: None,
        perm: Some(crate::permission_actions::PermUi::new(&home, hub)),
        discover: Some(d),
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
    };
    assert!(!page.installed[0].enabled && page.installed[0].adopted);
    let (rows, _) = page.rows();
    assert_eq!(rows[0].state, "Off \u{b7} changed since you added it");
    let p = rows[0].primary.as_ref().unwrap();
    assert_eq!(
        (p.label.as_str(), p.does),
        ("Update in Hideout", Does::UpdateInHideout)
    );
    assert!(rows[0].off && !rows[0].stopped);
    assert_eq!(
        rows[0].label,
        "Gadget, installed separately, off, changed since you added it"
    );
    // One wording source: the Found card's words are the row's.
    assert_eq!(
        crate::find_installed::Row::NeedsRefresh.line("Gadget"),
        "Gadget \u{b7} Changed since you added it"
    );
    // Not now hides the card, not the row's state.
    page.discover.as_mut().unwrap().state.dismiss();
    assert!(page.discover.as_ref().unwrap().state.shown().is_empty());
    assert_eq!(
        page.rows().0[0].state,
        "Off \u{b7} changed since you added it"
    );
    // The click: registers the new file, opens the Allow dialog, stays on Apps.
    page.on_click(Click::Primary(GADGET.into(), Does::UpdateInHideout));
    let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
    assert_eq!(reg.inventory.modules[GADGET].version, "0.2.0");
    drop(reg);
    assert_eq!(
        page.discover.as_ref().unwrap().state.note,
        Some(Note::about(
            GADGET,
            "Updated Gadget. Choose what it may do."
        ))
    );
    assert_eq!(
        page.perm
            .as_ref()
            .unwrap()
            .dialog
            .as_ref()
            .map(|d| d.id.as_str()),
        Some(GADGET)
    );
    let (rows, _) = page.rows();
    assert_eq!(rows[0].version, "0.2.0 \u{b7} installed separately");
    assert_eq!(rows[0].state, "Off");
    assert_eq!(rows[0].primary.as_ref().unwrap().does, Does::TurnOn);
    // On and refused for the OK: "Waits for your OK" with Review..., no changed state.
    page.installed[0].enabled = true;
    for (k, v) in [("state", "install-failed"), ("failed", "ok")] {
        state
            .borrow_mut()
            .push((format!("module.{GADGET}.{k}"), v.to_string()));
    }
    let (rows, _) = page.rows();
    assert_eq!(rows[0].state, "Waits for your OK");
    assert_eq!(
        rows[0].primary.as_ref().map(|p| p.label.as_str()),
        Some("Review\u{2026}")
    );
    assert!(rows[0].stopped);
}

/// A recording supervisor: what the registry holds the moment the app is stopped.
struct Probe {
    home: std::path::PathBuf,
    log: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
}
impl Actions for Probe {
    fn start_normally(&self) {}
    fn start_again(&self, _: &str) {}
    fn start_with_defaults(&self, _: &str) {}
    fn go_back(&self, _: &str) {}
    fn turn_off(&self, id: &str) -> Result<(), String> {
        let mut reg = hideout_registry::Registry::open_from_env(&self.home).unwrap();
        let rec = &reg.inventory.modules[id];
        self.log.borrow_mut().push(format!(
            "turn-off {id} at {} granted={}",
            rec.version,
            rec.granted.len()
        ));
        // As the supervisor's turn off does: saved as off.
        reg.set_enabled(id, false).unwrap();
        Ok(())
    }
    fn turn_on(&self, id: &str) -> Result<(), String> {
        self.log.borrow_mut().push(format!("turn-on {id}"));
        Ok(())
    }
    fn check_for_updates(&self, _: &str) {}
    fn force_update(&self, _: &str) {}
}

type CallLog = std::rc::Rc<std::cell::RefCell<Vec<String>>>;

/// The card's (or the row's) Turn off of the changed app, as the user presses it.
fn turn_off_from_card(page: &mut ModulesPage) {
    page.on_click(hideout_shell::modules_list::Click::Primary(
        crate::discover::tests::GADGET.into(),
        hideout_shell::modules_list::Does::TurnOff,
    ));
}

/// One frame's accessibility nodes: id, role, label.
#[allow(clippy::type_complexity)]
fn frame_nodes(
    page: &mut ModulesPage,
) -> (
    Vec<String>,
    Vec<(
        hideout_shell::egui::accesskit::NodeId,
        hideout_shell::egui::accesskit::Role,
        Option<String>,
    )>,
) {
    use hideout_shell::egui;
    use hideout_shell::Page;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let t = hideout_shell::theme::tokens(false);
    let out = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| page.ui(ui, &t));
        },
    );
    let nodes = out.platform_output.accesskit_update.unwrap().nodes;
    let texts = nodes
        .iter()
        .flat_map(|(_, n)| n.label().into_iter().chain(n.value()))
        .map(str::to_string)
        .collect();
    let list = nodes
        .iter()
        .map(|(id, n)| (*id, n.role(), n.label().map(str::to_string)))
        .collect();
    (texts, list)
}

/// A page over a changed Gadget (added and allowed at 0.1.0, 0.2.0 on disk). `same_program`
/// keeps the program's bytes, so the update voids nothing and asks for nothing new. Each
/// caller names its own folders (and so its own staging folder).
fn changed_page(name: &str, running: bool, same_program: bool) -> (ModulesPage, CallLog) {
    changed_page_full(name, running, same_program, "0.2.0", false)
}

/// [`changed_page`] with the file's version named.
fn changed_page_at(
    name: &str,
    running: bool,
    same_program: bool,
    version: &str,
) -> (ModulesPage, CallLog) {
    changed_page_full(name, running, same_program, version, false)
}

/// [`changed_page_at`], and `outside`: the program runs outside Hideout (the machine says so).
fn changed_page_full(
    name: &str,
    running: bool,
    same_program: bool,
    version: &str,
    outside: bool,
) -> (ModulesPage, CallLog) {
    use crate::discover::tests::{sib, sib_added_and_allowed, sib_write, Pick, GADGET};
    use crate::discover::DiscoverUi;
    let mut s = sib(name);
    sib_added_and_allowed(&s);
    let body: &[u8] = if same_program {
        b"program v1"
    } else {
        b"program v2"
    };
    sib_write(&mut s, version, "svc.exe", body);
    if outside {
        s.f.running.push(s.folder.join("svc.exe"));
    }
    let home = s.home.clone();
    let mut reg = hideout_registry::Registry::open_from_env(&home).unwrap();
    reg.set_enabled(GADGET, running).unwrap();
    drop(reg);
    let router = hideout_router::Router::new(
        hideout_router::Settings::default(),
        Box::new(|_, asked| asked.to_vec()),
    );
    let (events, _rx) = std::sync::mpsc::channel();
    let hub = hideout_router::server::Hub::new(router, events);
    let mut d = DiscoverUi {
        machine: Box::new(s.f),
        picker: Box::new(Pick(None)),
        home: home.clone(),
        state: Default::default(),
        quiet: false,
        update_wanted: None,
        turn_off_wanted: None,
        set_aside: Box::new(|_: &str, _: &str| Ok(())),
    };
    let installed = read_installed(&home).unwrap();
    assert_eq!(installed[0].enabled, running);
    let ids: Vec<String> = installed.iter().map(|m| m.id.clone()).collect();
    d.state.scan(d.machine.as_ref(), &home, &ids, true);
    let log: CallLog = Default::default();
    let page = ModulesPage {
        installed,
        facts: None,
        actions: Some(Box::new(Probe {
            home: home.clone(),
            log: log.clone(),
        })),
        safe_by_closes: false,
        finder: None,
        fresh: None,
        grant: None,
        perm: Some(crate::permission_actions::PermUi::new(&home, hub)),
        discover: Some(d),
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
    };
    (page, log)
}

fn note_of(page: &ModulesPage) -> Option<String> {
    page.discover
        .as_ref()
        .and_then(|d| d.state.note.as_ref())
        .map(|n| n.text.clone())
}

/// One frame of the Apps page, drawn without a window: every label and text on it.
fn frame_texts(page: &mut ModulesPage) -> Vec<String> {
    use hideout_shell::egui;
    use hideout_shell::Page;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let t = hideout_shell::theme::tokens(false);
    let out = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| page.ui(ui, &t));
        },
    );
    let nodes = out.platform_output.accesskit_update.unwrap().nodes;
    nodes
        .iter()
        .flat_map(|(_, n)| n.label().into_iter().chain(n.value()))
        .map(str::to_string)
        .collect()
}

/// The Apps page over a [`crate::discover::tests::DevApp`], window-free, with the list
/// updates another thread puts.
fn dev_update_page(d: &crate::discover::tests::DevApp) -> (ModulesPage, Fresh, CallLog) {
    use crate::discover::tests::{Disk, Pick};
    let home = d.home.clone();
    let router = hideout_router::Router::new(
        hideout_router::Settings::default(),
        Box::new(|_, asked| asked.to_vec()),
    );
    let (events, _rx) = std::sync::mpsc::channel();
    let hub = hideout_router::server::Hub::new(router, events);
    let log: CallLog = Default::default();
    let fresh = Fresh::default();
    let page = ModulesPage {
        installed: read_installed(&home).unwrap(),
        facts: None,
        actions: Some(Box::new(Probe {
            home: home.clone(),
            log: log.clone(),
        })),
        safe_by_closes: false,
        finder: None,
        fresh: Some(fresh.clone()),
        grant: None,
        perm: Some(crate::permission_actions::PermUi::new(&home, hub)),
        discover: Some(crate::discover::DiscoverUi {
            machine: Box::new(Disk),
            picker: Box::new(Pick(None)),
            home,
            state: Default::default(),
            quiet: false,
            update_wanted: None,
            turn_off_wanted: None,
            set_aside: Box::new(|_: &str, _: &str| Ok(())),
        }),
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
    };
    assert!(page.installed[0].dev && page.installed[0].adopted);
    (page, fresh, log)
}

fn press_update(page: &mut ModulesPage) {
    page.on_click(hideout_shell::modules_list::Click::Primary(
        crate::discover::tests::DEV_APP.into(),
        hideout_shell::modules_list::Does::UpdateInHideout,
    ));
}

const FILE_CHANGED: &str = "Its app file changed. Press Update in Hideout to use it.";

fn line_of(page: &mut ModulesPage) -> Option<String> {
    page.rows().0[0].check_note.clone()
}

/// A dev-folder app's file is read on three events and no other: a rebuild settled or its
/// page shown (both put a look), and the Apps page opening. A page that stays open, and
/// frames and background work with no event, read nothing.
#[test]
fn a_dev_apps_file_is_read_on_the_three_events_only() {
    use crate::discover::tests::{dev_app, DEV_APP};
    use hideout_shell::modules_list::Does;
    use hideout_shell::Page;
    let d = dev_app("events", false);
    let (mut page, fresh, _log) = dev_update_page(&d);
    let frame = |page: &mut ModulesPage| {
        page.background();
        frame_texts(page)
    };
    // The page opens on an unchanged file: no line.
    frame(&mut page);
    assert_eq!(line_of(&mut page), None);
    d.write("Foxglove Two", "\"hub.notify\"");
    // It stays open: nothing reads.
    for _ in 0..3 {
        frame(&mut page);
    }
    assert_eq!(line_of(&mut page), None);
    // A settled rebuild, or the app's page shown: a look is put, and the open page reads.
    fresh.put_look(DEV_APP);
    frame(&mut page);
    let row = page.rows().0.remove(0);
    assert_eq!(row.check_note.as_deref(), Some(FILE_CHANGED));
    assert_eq!(row.state, "Off");
    let primary = row.primary.unwrap();
    assert_eq!(primary.label, "Update in Hideout");
    assert_eq!(primary.does, Does::UpdateInHideout);
    assert_eq!(
        row.label,
        hideout_supervisor::words::row_label(&row.name, "Off")
    );
    // The file is put back: the line stays until the page opens again.
    d.write("Foxglove", "\"hub.notify\"");
    frame(&mut page);
    assert!(line_of(&mut page).is_some());
    page.background();
    page.background();
    frame_texts(&mut page);
    assert_eq!(line_of(&mut page), None);
    // A file that can't be read says so under the row, in one line.
    std::fs::write(d.app.join("module.toml"), "name = 5\n").unwrap();
    fresh.put_look(DEV_APP);
    page.background();
    let line = line_of(&mut page).unwrap();
    assert!(line.ends_with("Fix it, then press Build."), "{line}");
}

/// Update in Hideout on a running dev-folder app: turned off, the new file staged and
/// registered, and, with nothing new asked for, started again with no dialog.
#[test]
fn update_on_a_running_dev_app_registers_and_restarts_it() {
    use crate::discover::tests::{dev_app, DEV_APP};
    use hideout_shell::modules_list::Does;
    use hideout_shell::Page;
    let d = dev_app("restart", true);
    let (mut page, fresh, log) = dev_update_page(&d);
    d.write("Foxglove Two", "\"hub.notify\"");
    fresh.put_look(DEV_APP);
    page.background();
    let row = page.rows().0.remove(0);
    assert_eq!(row.state, "On");
    assert_eq!(row.check_note.as_deref(), Some(FILE_CHANGED));
    assert_eq!(row.primary.unwrap().does, Does::UpdateInHideout);
    press_update(&mut page);
    let reg = d.registry();
    assert_eq!(
        reg.module_name(DEV_APP),
        "Foxglove Two",
        "{:?}",
        note_of(&page)
    );
    assert!(page.installed[0].enabled);
    assert_eq!(reg.inventory.modules[DEV_APP].granted, ["hub.notify"]);
    assert!(reg.dev_folder_of(DEV_APP).is_some());
    assert!(page.perm.as_ref().unwrap().dialog.is_none());
    assert_eq!(
        note_of(&page).as_deref(),
        Some("Updated Foxglove Two. Hideout restarted it.")
    );
    let calls = log.borrow();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[0].starts_with("turn-off foxglove"), "{calls:?}");
    assert_eq!(calls[1], "turn-on foxglove");
    drop(calls);
    assert_eq!(line_of(&mut page), None);
}

/// Slice 8b: a settled rebuild whose app file asks for nothing new is used with no press:
/// the running app is turned off, updated and started again, and no dialog opens.
#[test]
fn a_settled_rebuild_that_asks_for_nothing_new_updates_by_itself() {
    use crate::discover::tests::{dev_app, DEV_APP};
    use hideout_shell::Page;
    let d = dev_app("settled", true);
    let (mut page, fresh, log) = dev_update_page(&d);
    d.write("Foxglove Two", "\"hub.notify\"");
    fresh.put_settled(DEV_APP);
    // The settle's own frame only queues it.
    page.background();
    assert_eq!(d.registry().module_name(DEV_APP), "Foxglove");
    page.background();
    let reg = d.registry();
    assert_eq!(reg.module_name(DEV_APP), "Foxglove Two");
    assert_eq!(reg.inventory.modules[DEV_APP].granted, ["hub.notify"]);
    assert!(page.perm.as_ref().unwrap().dialog.is_none());
    assert_eq!(note_of(&page), None, "nothing pressed, nothing said");
    let calls = log.borrow();
    assert!(calls[0].starts_with("turn-off foxglove"), "{calls:?}");
    assert_eq!(calls.last().map(String::as_str), Some("turn-on foxglove"));
    drop(calls);
    assert_eq!(line_of(&mut page), None);
}

/// Slice 8b, review M1: a settle while the supervisor restarts the app waits, with no note,
/// and the update is made once, when the restart is over.
#[test]
fn a_settled_rebuild_waits_out_the_restart_and_updates_once_without_a_note() {
    use crate::discover::tests::{dev_app, DEV_APP};
    use hideout_shell::Page;
    use std::sync::{Arc, Mutex};
    let d = dev_app("settled-restart", true);
    let (mut page, fresh, log) = dev_update_page(&d);
    let state = Arc::new(Mutex::new(json!("restarting")));
    let s = state.clone();
    let key = format!("module.{DEV_APP}.state");
    page.facts = Some(Box::new(move |k: &str| {
        (k == key).then(|| s.lock().unwrap().clone())
    }));
    d.write("Foxglove Two", "\"hub.notify\"");
    fresh.put_settled(DEV_APP);
    for _ in 0..3 {
        page.background();
    }
    assert_eq!(d.registry().module_name(DEV_APP), "Foxglove");
    assert!(log.borrow().is_empty(), "{:?}", log.borrow());
    assert_eq!(note_of(&page), None);
    // Running again: turned off for the update, which waits for the stop to land.
    *state.lock().unwrap() = json!("running");
    page.background();
    assert_eq!(note_of(&page), None);
    *state.lock().unwrap() = json!("off");
    for _ in 0..3 {
        page.background();
    }
    assert_eq!(d.registry().module_name(DEV_APP), "Foxglove Two");
    assert_eq!(note_of(&page), None);
    let calls = log.borrow();
    let offs = calls.iter().filter(|c| c.starts_with("turn-off")).count();
    let ons = calls.iter().filter(|c| c.starts_with("turn-on")).count();
    assert_eq!((offs, ons), (1, 1), "{calls:?}");
    assert!(page.perm.as_ref().unwrap().dialog.is_none());
}

/// Slice 8b: a settled rebuild whose app file asks for a new permission is not used by
/// itself: the row keeps Update in Hideout, nothing is registered and no dialog opens. The
/// app's page shown (a look, not a rebuild) never updates by itself either.
#[test]
fn a_settled_rebuild_that_asks_for_more_keeps_the_button() {
    use crate::discover::tests::{dev_app, DEV_APP};
    use hideout_shell::modules_list::Does;
    use hideout_shell::Page;
    let d = dev_app("settled-more", true);
    let (mut page, fresh, log) = dev_update_page(&d);
    d.write("Foxglove", "\"hub.notify\", \"ui.window\"");
    fresh.put_settled(DEV_APP);
    page.background();
    let row = page.rows().0.remove(0);
    assert_eq!(row.primary.unwrap().does, Does::UpdateInHideout);
    assert!(page.perm.as_ref().unwrap().dialog.is_none());
    assert!(log.borrow().is_empty(), "{:?}", log.borrow());
    let reg = d.registry();
    assert!(!reg.inventory.modules[DEV_APP]
        .granted
        .iter()
        .any(|g| g == "ui.window"));
    // A look alone (the app's page shown) leaves a file that asks nothing new to the press.
    d.write("Foxglove Two", "\"hub.notify\"");
    fresh.put_look(DEV_APP);
    page.background();
    assert_eq!(d.registry().module_name(DEV_APP), "Foxglove");
    assert_eq!(line_of(&mut page).as_deref(), Some(FILE_CHANGED));
}

/// A new permission in the file opens the Allow dialog; until the user allows it, it is
/// not granted and a running app is not started again.
#[test]
fn a_new_permission_in_a_dev_apps_file_asks_first() {
    use crate::discover::tests::{dev_app, DEV_APP};
    use hideout_shell::Page;
    let d = dev_app("asks", true);
    let (mut page, fresh, log) = dev_update_page(&d);
    d.write("Foxglove", "\"hub.notify\", \"ui.window\"");
    fresh.put_look(DEV_APP);
    page.background();
    press_update(&mut page);
    assert!(
        page.perm.as_ref().unwrap().dialog.is_some(),
        "{:?}",
        note_of(&page)
    );
    let reg = d.registry();
    let granted = &reg.inventory.modules[DEV_APP].granted;
    assert!(!granted.iter().any(|g| g == "ui.window"), "{granted:?}");
    assert!(!reg.hub.enabled(DEV_APP));
    let calls = log.borrow();
    assert!(!calls.iter().any(|c| c.starts_with("turn-on")), "{calls:?}");
}

/// The file changes again between the look and the press: refused with today's words,
/// nothing registered, the app that ran runs again, and the row offers the newer file.
#[test]
fn a_dev_apps_file_swapped_before_the_press_is_refused() {
    use crate::discover::tests::{dev_app, DEV_APP};
    use hideout_shell::Page;
    let d = dev_app("swapped", true);
    let (mut page, fresh, log) = dev_update_page(&d);
    d.write("Foxglove Two", "\"hub.notify\"");
    fresh.put_look(DEV_APP);
    page.background();
    d.write("Foxglove Three", "\"hub.notify\"");
    press_update(&mut page);
    let reg = d.registry();
    assert_eq!(reg.module_name(DEV_APP), "Foxglove");
    assert!(page.installed[0].enabled);
    assert!(page.perm.as_ref().unwrap().dialog.is_none());
    let note = page.discover.as_ref().unwrap().state.note.clone().unwrap();
    assert!(note.error, "{note:?}");
    assert!(note.text.contains("changed"), "{note:?}");
    assert!(log.borrow().iter().any(|c| c == "turn-on foxglove"));
    assert_eq!(line_of(&mut page).as_deref(), Some(FILE_CHANGED));
}

/// Takes Gadget off the hub folder's list outside the page, and hands the page the list
/// read after that, as the inventory watch does.
fn remove_outside(page: &mut ModulesPage, fresh: &Fresh) {
    let home = page.discover.as_ref().unwrap().home.clone();
    let mut reg = hideout_registry::Registry::open_from_env(&home).unwrap();
    reg.remove(crate::discover::tests::GADGET).unwrap();
    drop(reg);
    assert!(fresh.put(read_installed(&home).unwrap()));
}

/// The removal can come before the first frame after the add, when the list reads as it
/// did before the click: no "Added" line stays, and the card offers Add again (#1547).
#[test]
fn a_removal_before_the_next_frame_leaves_no_added_line() {
    use crate::discover::tests::GADGET;
    let (mut page, _log) = changed_page("note-gone-fast", false, false);
    // Not on the list, and drawn so.
    let home = page.discover.as_ref().unwrap().home.clone();
    let mut reg = hideout_registry::Registry::open_from_env(&home).unwrap();
    reg.remove(GADGET).unwrap();
    drop(reg);
    page.installed = read_installed(&home).unwrap();
    frame_texts(&mut page);
    // The card's Add, then the removal with no frame in between.
    let d = page.discover.as_mut().unwrap();
    let id = d.set_up(GADGET, &[]).expect("added");
    page.after_add(&id);
    let said = "Added Gadget. Choose what it may do.";
    assert_eq!(note_of(&page).as_deref(), Some(said));
    let fresh = Fresh::default();
    page.fresh = Some(fresh.clone());
    remove_outside(&mut page, &fresh);
    let texts = frame_texts(&mut page);
    assert!(page.installed.is_empty());
    assert_eq!(note_of(&page), None);
    assert!(!texts.iter().any(|x| x == said), "{texts:?}");
    let add = "Add".to_string();
    assert!(texts.contains(&add), "{texts:?}");
}

/// An app removed after it was added or updated: once the page takes the list without it,
/// nothing says it was added or updated or offers to set what it may do (#1547). The
/// removal is made outside the page, which learns of it from the list alone.
#[test]
fn the_line_about_an_app_goes_when_a_list_without_it_arrives() {
    use crate::discover::tests::GADGET;
    use hideout_shell::modules_list::{Click, Does};
    for (name, said) in [
        ("note-gone-upd", "Updated Gadget. Choose what it may do."),
        ("note-gone-add", "Added Gadget. Choose what it may do."),
    ] {
        let (mut page, _log) = changed_page(name, false, false);
        let fresh = Fresh::default();
        page.fresh = Some(fresh.clone());
        if said.starts_with("Updated") {
            page.on_click(Click::Primary(GADGET.into(), Does::UpdateInHideout));
        } else {
            // Off the list first, then added from the Found card.
            remove_outside(&mut page, &fresh);
            frame_texts(&mut page);
            let d = page.discover.as_mut().unwrap();
            let id = d.set_up(GADGET, &[]).expect("added");
            page.after_add(&id);
        }
        let texts = frame_texts(&mut page);
        assert!(texts.iter().any(|x| x == said), "{name}: {texts:?}");
        assert_eq!(note_of(&page).as_deref(), Some(said), "{name}");
        // A list that still has the app keeps the line.
        let home = page.discover.as_ref().unwrap().home.clone();
        assert!(fresh.put(read_installed(&home).unwrap()), "{name}");
        frame_texts(&mut page);
        assert_eq!(note_of(&page).as_deref(), Some(said), "{name}");
        remove_outside(&mut page, &fresh);
        let texts = frame_texts(&mut page);
        assert!(page.installed.is_empty(), "{name}");
        assert_eq!(note_of(&page), None, "{name}");
        assert!(!texts.iter().any(|x| x == said), "{name}: {texts:?}");
        let add = "Add".to_string();
        assert!(texts.contains(&add), "{name}: {texts:?}");
    }
}

/// A press on Restart asks the supervisor for that app's restart and nothing else.
#[test]
fn restart_asks_the_supervisor_to_restart_that_app() {
    use crate::discover::tests::GADGET;
    let (mut page, _) = changed_page("restart-press", true, true);
    let log = Log::default();
    page.actions = Some(Box::new(log.clone()));
    page.on_click(hideout_shell::modules_list::Click::Primary(
        GADGET.into(),
        hideout_shell::modules_list::Does::Restart,
    ));
    assert_eq!(*log.0.borrow(), [format!("restart {GADGET}")]);
    assert_eq!(page.focus_row.as_deref(), Some(GADGET));
}

/// A supervisor whose Off can't be saved and whose start fails.
struct NotSavedStop;
impl Actions for NotSavedStop {
    fn start_normally(&self) {}
    fn start_again(&self, _: &str) {}
    fn start_with_defaults(&self, _: &str) {}
    fn go_back(&self, _: &str) {}
    fn turn_off(&self, _: &str) -> Result<(), String> {
        Err("not saved".into())
    }
    fn turn_on(&self, _: &str) -> Result<(), String> {
        Err("no start".into())
    }
    fn check_for_updates(&self, _: &str) {}
    fn force_update(&self, _: &str) {}
}

/// A supervisor that holds the app stopped with its Off unsaved, and records what it is asked.
struct Held(std::rc::Rc<std::cell::RefCell<Vec<&'static str>>>);
impl Actions for Held {
    fn start_normally(&self) {}
    fn start_again(&self, _: &str) {
        self.0.borrow_mut().push("start-again");
    }
    fn start_with_defaults(&self, _: &str) {
        self.0.borrow_mut().push("start-with-defaults");
    }
    fn go_back(&self, _: &str) {
        self.0.borrow_mut().push("go-back");
    }
    fn turn_off(&self, _: &str) -> Result<(), String> {
        self.0.borrow_mut().push("turn-off");
        Ok(())
    }
    fn turn_on(&self, _: &str) -> Result<(), String> {
        self.0.borrow_mut().push("turn-on");
        Ok(())
    }
    fn check_for_updates(&self, _: &str) {}
    fn force_update(&self, _: &str) {}
    fn off_held(&self, _: &str) -> bool {
        true
    }
}

/// An app stopped with its Off not saved is not offered Update: the card says so, with no
/// button, and a press registers nothing and asks for no start or stop.
#[test]
fn an_app_stopped_with_its_off_not_saved_is_not_offered_update() {
    use crate::discover::tests::GADGET;
    let line = hideout_shell::done_card::words::off_unsaved("Gadget");
    for (name, same_program) in [("held-waits", false), ("held-nothing-waits", true)] {
        let (mut page, _log) = changed_page(name, true, same_program);
        let asked = std::rc::Rc::<std::cell::RefCell<Vec<&'static str>>>::default();
        page.actions = Some(Box::new(Held(asked.clone())));
        page.off_for_update.insert(GADGET.into());
        assert_eq!(
            page.gate(GADGET),
            crate::discover::Gate::Blocked(line.clone())
        );
        let texts = frame_texts(&mut page);
        assert!(texts.contains(&line), "{name}: {texts:?}");
        assert!(
            !texts.iter().any(|x| x == "Update in Hideout"),
            "{name}: {texts:?}"
        );
        page.update_in_hideout(GADGET);
        assert!(asked.borrow().is_empty(), "{name}: {:?}", asked.borrow());
        assert_eq!(note_of(&page).as_deref(), Some(line.as_str()), "{name}");
        let home = page.discover.as_ref().unwrap().home.clone();
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        assert_eq!(reg.inventory.modules[GADGET].version, "0.1.0", "{name}");
    }
}

/// Press-time gate (#1439): Update in Hideout on an app that runs registers nothing, stops
/// nothing and says what to do first. An unsaved stop changes nothing either: the app is
/// still running as far as the page knows.
#[test]
fn update_while_the_app_runs_registers_nothing_and_says_turn_it_off_first() {
    use crate::discover::tests::GADGET;
    use hideout_supervisor::words::{CHANGED_TURN_OFF_FIRST, OLDER_TURN_OFF_FIRST};
    let (mut page, log) = changed_page("gate-running", true, false);
    page.update_in_hideout(GADGET);
    assert_eq!(note_of(&page).as_deref(), Some(CHANGED_TURN_OFF_FIRST));
    assert!(log.borrow().is_empty(), "{:?}", log.borrow());
    let home = page.discover.as_ref().unwrap().home.clone();
    let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
    assert_eq!(reg.inventory.modules[GADGET].version, "0.1.0");
    assert!(page.perm.as_ref().unwrap().dialog.is_none());
    // An older file says go back.
    let (mut page, log) = changed_page_at("gate-running-older", true, false, "0.0.5");
    page.update_in_hideout(GADGET);
    assert_eq!(note_of(&page).as_deref(), Some(OLDER_TURN_OFF_FIRST));
    assert!(log.borrow().is_empty());
    // A stop that is not saved leaves the gate shut.
    let (mut page, _log) = changed_page("gate-unsaved", true, false);
    page.actions = Some(Box::new(NotSavedStop));
    page.on_click(hideout_shell::modules_list::Click::Primary(
        GADGET.into(),
        hideout_shell::modules_list::Does::TurnOff,
    ));
    page.update_in_hideout(GADGET);
    assert_eq!(note_of(&page).as_deref(), Some(CHANGED_TURN_OFF_FIRST));
}

/// The two presses of the flow: Turn off (the page remembers it), then Update. The old
/// process is stopped while the old version and its grant are still registered; nothing
/// starts the app until the user's Allow when something waits.
#[test]
fn turn_off_then_update_registers_and_waits_for_the_allow() {
    use crate::discover::tests::GADGET;
    let (mut page, log) = changed_page("flow-waits", true, false);
    turn_off_from_card(&mut page);
    assert!(page.off_for_update.contains(GADGET));
    page.update_in_hideout(GADGET);
    assert_eq!(*log.borrow(), ["turn-off vulpes.gadget at 0.1.0 granted=1"]);
    assert!(page.perm.as_ref().unwrap().dialog.is_some());
    let home = page.discover.as_ref().unwrap().home.clone();
    let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
    assert_eq!(reg.inventory.modules[GADGET].version, "0.2.0");
    assert!(reg.inventory.modules[GADGET].granted.is_empty());
    assert!(!reg.hub.enabled(GADGET));
    assert_eq!(page.rows().0[0].state, "Off");
    // The flag ended with the update.
    assert!(page.off_for_update.is_empty());
    assert_eq!(
        note_of(&page).as_deref(),
        Some("Updated Gadget. It stays off until you choose what it may do.")
    );
}

/// The Found card's buttons: Turn off asks the page (never updates), Update asks it too.
#[test]
fn the_found_cards_buttons_ask_the_page() {
    use crate::discover::tests::GADGET;
    let (mut page, log) = changed_page("row-changed-card", true, false);
    let ids = vec![GADGET.to_string()];
    let d = page.discover.as_mut().unwrap();
    assert_eq!(
        d.card_add(GADGET, &ids),
        None,
        "the card does not register itself"
    );
    assert_eq!(d.update_wanted.as_deref(), Some(GADGET));
    d.update_wanted = None;
    assert!(log.borrow().is_empty());
    // A frame draws Turn off for the running app; pressing it is the page's.
    let texts = frame_texts(&mut page);
    assert!(texts.iter().any(|x| x == "Turn off"), "{texts:?}");
    assert!(
        texts.iter().any(|x| x == "Turn it off, then update."),
        "{texts:?}"
    );
    assert!(!texts.iter().any(|x| x == "Update in Hideout"), "{texts:?}");
}

/// A failed update does not leave the app this flow turned off: it is turned on again, with
/// no Done card beside the refusal, and the card offers the update again after Not now.
#[test]
fn a_failed_update_turns_the_app_it_turned_off_back_on() {
    use crate::discover::tests::GADGET;
    let (mut page, log) = changed_page("row-changed-failed", true, false);
    // A Done card from earlier is up, and the user chose Not now on the Found card.
    page.done.show_for(GADGET);
    turn_off_from_card(&mut page);
    let d = page.discover.as_mut().unwrap();
    d.state.dismiss();
    assert!(d.state.shown().is_empty());
    // The file changes again between the look and the add: refused.
    d.state.found[0].text = Some("not the file".into());
    page.update_in_hideout(GADGET);
    assert_eq!(page.done.module(), None);
    let d = page.discover.as_ref().unwrap();
    assert!(d.state.shown().iter().any(|c| c.id == GADGET));
    assert!(note_of(&page).is_some());
    assert_eq!(
        *log.borrow(),
        [
            "turn-off vulpes.gadget at 0.1.0 granted=1",
            "turn-on vulpes.gadget"
        ]
    );
    assert!(page.installed[0].enabled);
    assert!(page.off_for_update.is_empty());
    let home = page.discover.as_ref().unwrap().home.clone();
    let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
    assert_eq!(reg.inventory.modules[GADGET].version, "0.1.0");
}

/// An app the user had turned off some other way stays off after a failed update.
#[test]
fn a_failed_update_leaves_an_app_off_that_was_off() {
    use crate::discover::tests::GADGET;
    let (mut page, log) = changed_page("row-changed-failed-off", false, false);
    page.discover.as_mut().unwrap().state.found[0].text = Some("not the file".into());
    page.update_in_hideout(GADGET);
    assert!(log.borrow().is_empty(), "{:?}", log.borrow());
    assert!(!page.installed[0].enabled);
}

/// An older file is a go back: the card, the button and the note say so, with the same
/// endings as an update. Equal or unparseable versions keep the neutral words.
#[test]
fn an_older_file_reads_as_a_go_back_everywhere() {
    use crate::discover::tests::GADGET;
    use hideout_shell::modules_list::{Click, Does};
    let (mut page, _log) = changed_page_at("older-off", false, false, "0.0.5");
    let c = page.discover.as_ref().unwrap().state.found[0].clone();
    assert!(c.older);
    assert_eq!(c.line(), "Gadget 0.0.5 \u{b7} older than your 0.1.0");
    assert_eq!(c.button(), "Go back to 0.0.5");
    assert_eq!(
        c.hover(),
        format!("Go back to Gadget 0.0.5. Found in {}", c.folder())
    );
    let (rows, _) = page.rows();
    assert_eq!(rows[0].state, "Off \u{b7} older file found");
    let p = rows[0].primary.as_ref().unwrap();
    assert_eq!(
        (p.label.as_str(), p.does),
        ("Go back to 0.0.5", Does::UpdateInHideout)
    );
    page.on_click(Click::Primary(GADGET.into(), Does::UpdateInHideout));
    let note = note_of(&page).unwrap();
    assert!(note.starts_with("Went back to Gadget 0.0.5."), "{note}");
    let home = page.discover.as_ref().unwrap().home.clone();
    let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
    assert_eq!(reg.inventory.modules[GADGET].version, "0.0.5");
    // Newer: the neutral words.
    let (page, _) = changed_page("older-newer", false, false);
    let c = &page.discover.as_ref().unwrap().state.found[0];
    assert!(!c.older);
    assert_eq!(c.button(), "Update in Hideout");
    // Unparseable and equal: neutral too.
    assert!(!crate::discover::is_older("beta", "0.1.0"));
    assert!(!crate::discover::is_older("0.0.5", ""));
    assert!(!crate::discover::is_older("0.1.0", "0.1.0"));
    assert!(crate::discover::is_older("0.0.5", "0.1.0"));
}

/// The gate from the facts, row by row of the plan's table. `enabled = false` with a
/// `running` state is never Off (the race this gate exists for).
#[test]
fn the_gate_reads_the_facts_not_the_enabled_flag() {
    use crate::discover::tests::GADGET;
    use crate::discover::{words, Gate};
    let key = |k: &str| format!("module.{GADGET}.{k}");
    let facts_of = |kv: Vec<(String, serde_json::Value)>| -> Facts {
        Box::new(move |k| kv.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()))
    };
    #[allow(clippy::type_complexity)]
    let cases: Vec<(&str, bool, Vec<(String, serde_json::Value)>, Gate)> = vec![
        (
            "1 running",
            true,
            vec![(key("state"), json!("running"))],
            Gate::Running,
        ),
        (
            "1 starting",
            true,
            vec![(key("state"), json!("starting"))],
            Gate::Running,
        ),
        (
            "1 waiting",
            true,
            vec![(key("state"), json!("waiting"))],
            Gate::Running,
        ),
        (
            "1 idle",
            true,
            vec![(key("state"), json!("idle"))],
            Gate::Running,
        ),
        ("1 none, enabled", true, vec![], Gate::Running),
        (
            "2 race: off in the list, running by the state",
            false,
            vec![(key("state"), json!("running"))],
            Gate::Busy(
                Some(words::turning_off("Gadget")),
                Some(words::TURNING_OFF_BUTTON),
            ),
        ),
        (
            "3 off",
            false,
            vec![(key("state"), json!("off"))],
            Gate::Off { ready: false },
        ),
        (
            "3 off, but turned on",
            true,
            vec![(key("state"), json!("off"))],
            Gate::Running,
        ),
        (
            "3 none, not enabled",
            false,
            vec![],
            Gate::Off { ready: false },
        ),
        (
            "4 earlier copy",
            false,
            vec![
                (key("state"), json!("off")),
                (key("earlier"), json!("unknown")),
            ],
            Gate::Blocked(words::earlier_blocks_update("Gadget")),
        ),
        (
            "6 restarting, counted",
            true,
            vec![
                (key("state"), json!("restarting")),
                (key("restart"), json!({"delay_s": 4, "crash": 2, "of": 5})),
            ],
            Gate::Running,
        ),
        (
            "7 restarting, planned",
            true,
            vec![(key("state"), json!("restarting"))],
            Gate::Busy(Some(words::restarting_wait("Gadget")), None),
        ),
        (
            "8 updating",
            false,
            vec![(key("state"), json!("updating"))],
            Gate::Busy(None, Some(words::UPDATING_BUTTON)),
        ),
        (
            "10 crash-stopped",
            false,
            vec![(key("state"), json!("crash-stopped"))],
            Gate::Off { ready: false },
        ),
        (
            "10 crash-looped",
            false,
            vec![(key("state"), json!("crash-looped"))],
            Gate::Off { ready: false },
        ),
        (
            "10 install-failed",
            false,
            vec![(key("state"), json!("install-failed"))],
            Gate::Off { ready: false },
        ),
        (
            "12 quarantined",
            false,
            vec![(key("state"), json!("quarantined"))],
            Gate::Off { ready: false },
        ),
        (
            "12 revoked",
            false,
            vec![(key("state"), json!("revoked"))],
            Gate::Off { ready: false },
        ),
        (
            "12 needs-hub",
            false,
            vec![(key("state"), json!("needs-hub"))],
            Gate::Off { ready: false },
        ),
    ];
    for (name, on, kv, want) in cases {
        let (mut page, _log) = changed_page(
            &format!("gate-{}", name.replace(' ', "-").replace([',', ':'], "")),
            on,
            false,
        );
        page.facts = Some(facts_of(kv));
        assert_eq!(page.gate(GADGET), want, "{name}");
    }
    // Turned off from the card, now off: the card says it is ready.
    let (mut page, _log) = changed_page("gate-ready", false, false);
    page.off_for_update.insert(GADGET.into());
    assert_eq!(page.gate(GADGET), Gate::Off { ready: true });
}

/// The card's one button keeps the keyboard focus from Turn off, through the waiting
/// Turning off..., to Update in Hideout (a disabled egui widget would drop it).
#[test]
fn the_cards_button_keeps_the_keyboard_focus_from_turn_off_to_update() {
    use crate::discover::tests::GADGET;
    use hideout_shell::egui;
    use hideout_shell::Page;
    let (mut page, _log) = changed_page("card-focus", true, false);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let t = hideout_shell::theme::tokens(false);
    let key = format!("module.{GADGET}.state");
    let phase = |page: &mut ModulesPage, on: bool, state: &'static str| {
        page.installed[0].enabled = on;
        let key = key.clone();
        page.facts = Some(Box::new(move |k| (k == key).then(|| json!(state))));
    };
    let frame = |page: &mut ModulesPage, tab: bool| {
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            ..Default::default()
        };
        if tab {
            raw.events.push(egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: Some(egui::Key::Tab),
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            });
        }
        let out = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| page.ui(ui, &t));
        });
        out.platform_output.accesskit_update.unwrap().nodes
    };
    let label_of = |nodes: &[(egui::accesskit::NodeId, egui::accesskit::Node)], id: egui::Id| {
        nodes
            .iter()
            .find(|(n, _)| n.0 == id.value())
            .and_then(|(_, n)| n.label().map(str::to_string))
    };
    phase(&mut page, true, "running");
    frame(&mut page, false);
    let mut focused = None;
    for _ in 0..40 {
        let nodes = frame(&mut page, true);
        if let Some(id) = ctx.memory(|m| m.focused()) {
            if label_of(&nodes, id).as_deref() == Some("Turn off") {
                focused = Some(id);
                break;
            }
        }
    }
    let id = focused.expect("Tab reaches a Turn off button");
    phase(&mut page, false, "running");
    let nodes = frame(&mut page, false);
    assert_eq!(label_of(&nodes, id).as_deref(), Some("Turning off\u{2026}"));
    assert_eq!(ctx.memory(|m| m.focused()), Some(id), "while turning off");
    phase(&mut page, false, "off");
    let nodes = frame(&mut page, false);
    assert_eq!(label_of(&nodes, id).as_deref(), Some("Update in Hideout"));
    assert_eq!(ctx.memory(|m| m.focused()), Some(id), "after it is off");
}

/// After an update that leaves nothing to choose, the app's row has the focus request; with
/// a dialog to open it does not.
#[test]
fn an_update_asks_for_the_row_focus_unless_a_dialog_opens() {
    use crate::discover::tests::GADGET;
    let (mut page, _log) = changed_page("row-focus-1", false, true);
    page.update_in_hideout(GADGET);
    assert_eq!(page.focus_row.as_deref(), Some(GADGET));
    let (mut page, _log) = changed_page("row-focus-2", false, false);
    page.update_in_hideout(GADGET);
    assert_eq!(page.focus_row, None);
}

/// In a narrow window nothing of the page runs off the right edge, no button covers text,
/// and no text is squeezed into a sliver: the Found card's and the row's buttons, Keep my
/// OK's Turn off, and the long lines and paths. 360 is the popped-out page's minimum width
/// and 560 the main window's; 360 with the sidebar beside it is narrower than either can be
/// made. Also with a 60-character name.
#[test]
fn the_apps_page_stays_readable_at_360_and_560_px() {
    use crate::discover::tests::{GADGET, NOW};
    use hideout_shell::egui;
    use hideout_shell::Page;
    let long = "Long Application Name ".repeat(3).trim().to_string();
    // The crate ships no fonts: without one the text has no width and nothing can
    // overflow. A machine with no system font skips the check.
    let Some(fonts) = hideout_shell::hideout_panels::render::test_fonts() else {
        return;
    };
    for (name, running, app_name) in [
        ("narrow-off", false, "Gadget".to_string()),
        ("narrow-running", true, "Gadget".to_string()),
        ("narrow-long", false, long),
    ] {
        let bar = hideout_shell::kit::RAIL;
        for (width, rail) in [(360.0, 0.0), (360.0, bar), (560.0, 0.0), (560.0, bar)] {
            let name = format!("{name}-{width}-{rail}");
            let (mut page, _log) = changed_page(&name, running, true);
            page.installed[0].name = app_name.clone();
            page.discover.as_mut().unwrap().state.found[0].name = app_name.clone();
            // Keep my OK is on, so its row has the Turn off button.
            let home = page.discover.as_ref().unwrap().home.clone();
            let mut reg = hideout_registry::Registry::open_from_env(&home).unwrap();
            let list = reg.permission_list(GADGET).unwrap();
            reg.keep_keyed(GADGET, list.code(), NOW, "dialog").unwrap();
            drop(reg);
            page.perm.as_mut().unwrap().refresh();
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            ctx.set_fonts(fonts.clone());
            let t = hideout_shell::theme::tokens(false);
            let mut frame = |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 800.0),
                    )),
                    events,
                    ..Default::default()
                };
                ctx.run(raw, |ctx| {
                    if rail > 0.0 {
                        egui::SidePanel::left("rail")
                            .resizable(false)
                            .exact_width(rail)
                            .show(ctx, |_| {});
                    }
                    // The shell's page frame, in the window and in a pop-out.
                    egui::CentralPanel::default()
                        .frame(egui::Frame::new().inner_margin(egui::Margin::same(24)))
                        .show(ctx, |ui| page.ui(ui, &t));
                })
                .platform_output
                .accesskit_update
                .unwrap()
                .nodes
            };
            frame(Vec::new());
            let mut nodes = frame(Vec::new());
            // Open the permission list too: its rows have a Turn off each.
            let show = nodes
                .iter()
                .find(|(_, n)| n.label() == Some("Show each permission"))
                .map(|(id, _)| *id)
                .expect("the list's header");
            frame(vec![egui::Event::AccessKitActionRequest(
                egui::accesskit::ActionRequest {
                    action: egui::accesskit::Action::Click,
                    target: show,
                    data: None,
                },
            )]);
            for _ in 0..30 {
                nodes = frame(Vec::new());
            }
            let said = |text: &str| {
                nodes
                    .iter()
                    .any(|(_, n)| n.label().or(n.value()).is_some_and(|l| l.contains(text)))
            };
            assert!(said("keep my OK for new builds"), "{name}: no Keep row");
            assert!(said("Turn off: "), "{name}: the permission list is shut");
            // The whole path is there for a screen reader, however it wraps.
            let folder = page.discover.as_ref().unwrap().state.found[0].folder();
            assert!(said(&folder), "{name}: no full path {folder}");
            for (_, n) in &nodes {
                let Some(b) = n.bounds() else { continue };
                assert!(
                    b.x0 >= 0.0 && b.x1 <= f64::from(width) - 24.0 + 1.0,
                    "{name}: {:?} {:?} runs off the window: {b:?}",
                    n.role(),
                    n.label().or(n.value())
                );
            }
            use egui::accesskit::Role;
            let drawn = |buttons: bool| {
                nodes.iter().filter_map(move |(_, n)| {
                    let is = match n.role() {
                        Role::Button => buttons,
                        Role::Label | Role::Status => !buttons,
                        _ => false,
                    };
                    let said = n.label().or(n.value()).unwrap_or_default();
                    n.bounds().filter(|_| is).map(|b| (said.to_string(), b))
                })
            };
            // The buttons this is about are all there: Keep my OK's, the card's, the row's.
            for want in ["keep my OK", "More actions for "] {
                assert!(
                    drawn(true).any(|(s, _)| s.contains(want)),
                    "{name}: no {want:?} button"
                );
            }
            let main = drawn(true)
                .filter(|(s, _)| s == "Turn off" || s == "Update in Hideout")
                .count();
            assert!(main >= 2, "{name}: {main} card and row buttons");
            for (said, b) in drawn(true) {
                for (text, l) in drawn(false) {
                    let x = b.x1.min(l.x1) - b.x0.max(l.x0);
                    let y = b.y1.min(l.y1) - b.y0.max(l.y0);
                    assert!(x <= 0.5 || y <= 0.5, "{name}: {said:?} covers {text:?}");
                }
            }
            // The Keep line, the row's version and name, the card's line and the paths.
            let mut seen = 0;
            for (text, l) in drawn(false) {
                let long = text.starts_with("version ")
                        || text.starts_with("Keep my OK")
                        || text.contains(" you have ")
                        || text.contains('\\')
                        // A cut name still shows a part worth reading.
                        || (app_name.len() > 20 && text.starts_with(&format!("{app_name}, ")));
                if long {
                    seen += 1;
                    assert!(l.x1 - l.x0 >= 90.0, "{name}: {text:?} is a sliver: {l:?}");
                }
            }
            assert!(seen >= 4, "{name}: only {seen} lines checked");
        }
    }
}

/// After an update that opens no dialog, real keyboard focus (egui's, not a node id guess)
/// lands on a button of the app's row.
#[test]
fn after_an_update_the_keyboard_focus_lands_on_the_apps_row() {
    use crate::discover::tests::GADGET;
    use hideout_shell::egui;
    use hideout_shell::Page;
    for (name, ran) in [("row-focus-real-off", false), ("row-focus-real-ran", true)] {
        let (mut page, _log) = changed_page(name, ran, true);
        if ran {
            turn_off_from_card(&mut page);
        }
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = hideout_shell::theme::tokens(false);
        let frame = |page: &mut ModulesPage| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 700.0),
                )),
                ..Default::default()
            };
            let out = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| page.ui(ui, &t));
            });
            out.platform_output.accesskit_update.unwrap().nodes
        };
        frame(&mut page);
        page.update_in_hideout(GADGET);
        assert!(page.perm.as_ref().unwrap().dialog.is_none());
        let mut nodes = Vec::new();
        for _ in 0..4 {
            nodes = frame(&mut page);
        }
        let id = ctx
            .memory(|m| m.focused())
            .unwrap_or_else(|| panic!("{name}: a widget has the keyboard focus after the update"));
        let node = nodes
            .iter()
            .find(|(n, _)| n.0 == id.value())
            .expect("the focused widget is in the tree");
        assert_eq!(node.1.role(), egui::accesskit::Role::Button);
        let label = node.1.label().unwrap_or_default().to_string();
        assert!(
            !label.is_empty() && label != "Update in Hideout",
            "{name}: focus is on the app's row, not a leftover card: {label:?}"
        );
    }
}

/// The card draws what the gate says: the label of the one button is its accessible name,
/// the second line is one Status node with the same text, and the button keeps its id
/// across Turn off, Turning off and Update (focus stays).
#[test]
fn the_card_draws_the_gate_with_one_name_and_a_steady_button() {
    use crate::discover::tests::GADGET;
    let key = |k: &str| format!("module.{GADGET}.{k}");
    #[allow(clippy::type_complexity)]
    let states: [(&str, bool, Option<&str>, &str, Option<&str>); 3] = [
        (
            "card-running",
            true,
            Some("running"),
            "Turn off",
            Some("Turn it off, then update."),
        ),
        (
            "card-turning",
            false,
            Some("running"),
            "Turning off\u{2026}",
            Some("Turning off Gadget\u{2026}"),
        ),
        ("card-off", false, Some("off"), "Update in Hideout", None),
    ];
    let mut ids: Vec<Vec<_>> = Vec::new();
    for (name, on, state, button, line2) in states {
        let (mut page, _log) = changed_page(name, on, false);
        let st = state.map(|s| (key("state"), json!(s)));
        let kv: Vec<_> = st.into_iter().collect();
        page.facts = Some(Box::new(move |k| {
            kv.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
        }));
        let (texts, nodes) = frame_nodes(&mut page);
        assert!(texts.iter().any(|x| x == button), "{name}: {texts:?}");
        if let Some(l) = line2 {
            let n = nodes
                .iter()
                .find(|n| n.2.as_deref() == Some(l))
                .unwrap_or_else(|| panic!("{name}: no line 2 in {texts:?}"));
            assert_eq!(n.1, hideout_shell::egui::accesskit::Role::Status, "{name}");
        }
        // Never the old per-app name.
        assert!(
            !texts.iter().any(|x| x == "Update Gadget in Hideout"),
            "{name}"
        );
        // The row may draw a button with the same words; the card's is the id they share.
        let same: Vec<_> = nodes
            .iter()
            .filter(|n| {
                n.2.as_deref() == Some(button)
                    && n.1 == hideout_shell::egui::accesskit::Role::Button
            })
            .map(|n| n.0)
            .collect();
        assert!(!same.is_empty(), "{name}: no button {button}");
        ids.push(same);
    }
    assert!(
        ids[0].iter().any(|i| ids.iter().all(|v| v.contains(i))),
        "{ids:?}"
    );
}

/// The press-time look (D5): the program runs outside Hideout, so the update refuses with
/// one line and registers nothing.
#[test]
fn update_refuses_when_the_program_runs_outside_hideout() {
    use crate::discover::tests::GADGET;
    let (mut page, log) = changed_page_full("outside-runs", false, false, "0.2.0", true);
    page.update_in_hideout(GADGET);
    assert_eq!(
        note_of(&page).as_deref(),
        Some("Gadget is still running. Close it, then update.")
    );
    assert!(log.borrow().is_empty());
    let home = page.discover.as_ref().unwrap().home.clone();
    let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
    assert_eq!(reg.inventory.modules[GADGET].version, "0.1.0");
}

/// The note after an update says whether the app is off and what waits for the user.
#[test]
fn the_update_note_says_what_waits() {
    use crate::discover::tests::GADGET;
    for (name, running, same, want) in [
        (
            "row-changed-note-1",
            true,
            false,
            "Updated Gadget. It stays off until you choose what it may do.",
        ),
        (
            "row-changed-note-2",
            false,
            false,
            "Updated Gadget. Choose what it may do.",
        ),
        ("row-changed-note-3", false, true, "Updated Gadget."),
        ("row-changed-note-4", true, true, "Updated Gadget."),
    ] {
        let (mut page, _log) = changed_page(name, running, same);
        if running {
            turn_off_from_card(&mut page);
        }
        page.update_in_hideout(GADGET);
        assert_eq!(note_of(&page).as_deref(), Some(want), "{name}");
    }
}

/// An app that ran and whose update leaves nothing to choose runs again, as the new version:
/// stopped while the old record stood, started once after the new one was registered.
#[test]
fn an_update_with_nothing_to_choose_starts_the_app_again() {
    use crate::discover::tests::GADGET;
    let (mut page, log) = changed_page("row-changed-restart", true, true);
    turn_off_from_card(&mut page);
    page.update_in_hideout(GADGET);
    assert_eq!(
        *log.borrow(),
        [
            "turn-off vulpes.gadget at 0.1.0 granted=1",
            "turn-on vulpes.gadget"
        ]
    );
    assert!(page.installed[0].enabled);
    assert_ne!(page.rows().0[0].state, "Off");
    let home = page.discover.as_ref().unwrap().home.clone();
    let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
    assert_eq!(reg.inventory.modules[GADGET].version, "0.2.0");
    assert!(!reg.inventory.modules[GADGET].granted.is_empty());
}

/// The Allow dialog opens after an update only when it has something to ask. With nothing to
/// choose, no dialog stands in front of an app that already runs again.
#[test]
fn an_update_with_nothing_to_choose_opens_no_dialog() {
    use crate::discover::tests::GADGET;
    for (name, running, same) in [
        ("row-changed-dialog-1", true, true),
        ("row-changed-dialog-2", false, true),
        ("row-changed-dialog-3", true, false),
        ("row-changed-dialog-4", false, false),
    ] {
        let (mut page, log) = changed_page(name, running, same);
        if running {
            turn_off_from_card(&mut page);
        }
        page.update_in_hideout(GADGET);
        let open = page.perm.as_ref().unwrap().dialog.is_some();
        assert_eq!(open, !same, "{name}");
        if !same {
            assert!(
                !log.borrow().iter().any(|l| l.starts_with("turn-on")),
                "{name}"
            );
        }
    }
}

/// The Apps page scrolls: with more kept programs than the window is high, the Forget
/// button that takes the focus after a Forget at the bottom of the list is on screen.
#[test]
fn the_apps_page_scrolls_to_the_programs_at_its_bottom() {
    use hideout_shell::egui;
    use hideout_shell::Page;
    let home = crate::scratch::temp_dir().join(format!("hideout-mp-{}-scroll", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    hideout_registry::Registry::open(&home, false).unwrap();
    let mut router = hideout_router::Router::new(
        hideout_router::Settings::default(),
        Box::new(|tool, asked| crate::router_start::approve(tool, asked, false)),
    );
    let path = |i: usize| format!(r"C:\Tools\tool-{i}.exe");
    router.load_tools(
        (0..20)
            .map(|i| {
                (
                    path(i),
                    "aa".to_string(),
                    vec!["lighting.write".to_string()],
                )
            })
            .collect(),
    );
    let (events, _rx) = std::sync::mpsc::channel();
    let hub = hideout_router::server::Hub::new(router, events);
    let mut page = ModulesPage {
        installed: Vec::new(),
        facts: None,
        actions: None,
        safe_by_closes: false,
        finder: None,
        fresh: None,
        grant: None,
        perm: Some(crate::permission_actions::PermUi::new(&home, hub)),
        discover: None,
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
    };
    assert_eq!(page.perm.as_ref().unwrap().tools.rows().len(), 20);
    let ctx = egui::Context::default();
    let t = hideout_shell::theme::tokens(true);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0));
    let mut time = 0.0;
    let mut frame = |page: &mut ModulesPage| {
        time += 0.1;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                time: Some(time),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| page.ui(ui, &t));
            },
        );
    };
    frame(&mut page);
    // The first frame sent a worker to look for the program files; its answer adds a "file
    // isn't here" line to every row. Take it now: left to arrive on its own it lands on a
    // loaded machine in the middle of the scroll and moves the button off screen.
    page.perm.as_mut().unwrap().files_looked_for(true);
    frame(&mut page);
    // Forget on the last row (the oldest; the newest is first): the focus goes to the row
    // above it, which is the page's last row now, far below a 700 point window.
    page.perm.as_mut().unwrap().forget_tool(&path(0));
    assert_eq!(page.perm.as_ref().unwrap().tools.focus(), Some(&*path(1)));
    frame(&mut page);
    let focused = ctx
        .memory(|m| m.focused())
        .expect("a Forget button has the focus");
    let before = ctx.read_response(focused).unwrap().rect;
    assert!(
        before.bottom() > screen.bottom(),
        "the list is longer than the window"
    );
    for _ in 0..40 {
        frame(&mut page);
    }
    assert_eq!(ctx.memory(|m| m.focused()), Some(focused));
    let after = ctx.read_response(focused).unwrap().rect;
    assert!(
        after.top() >= screen.top() && after.bottom() <= screen.bottom(),
        "the focused button is on screen: {after:?}"
    );
    let _ = std::fs::remove_dir_all(&home);
}

/// The Found card's Update button is named like the row's: one noun, no app name in it.
#[test]
fn the_update_card_button_has_no_app_name() {
    use hideout_shell::egui;
    let (mut page, _log) = changed_page("row-changed-label", false, false);
    let d = page.discover.as_mut().unwrap();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let t = hideout_shell::theme::tokens(false);
    let out = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                d.ui(ui, &t, &["vulpes.gadget".to_string()], &|_| {
                    crate::discover::Gate::Off { ready: false }
                });
            });
        },
    );
    let nodes = out.platform_output.accesskit_update.unwrap().nodes;
    let labels: Vec<&str> = nodes.iter().filter_map(|(_, n)| n.label()).collect();
    assert!(labels.contains(&"Update in Hideout"), "{labels:?}");
    assert!(!labels.contains(&"Update Gadget in Hideout"), "{labels:?}");
}

/// Writes the hub folder's saved list of apps with the ids `ids`.
fn save_list(home: &std::path::Path, ids: &[&str]) {
    let apps: Vec<String> = ids
        .iter()
        .map(|id| {
            format!(
                r#""{id}": {{"version": "1.0.0", "kind": "service", "family": "foxglove",
                       "visibility": "public", "source": "sideload", "channel": "stable",
                       "installed": "2026-11-10T00:00:00Z", "files": {{}}}}"#
            )
        })
        .collect();
    let text = format!(
        r#"{{"format": "hideout-inventory-v1", "modules": {{{}}}}}"#,
        apps.join(",")
    );
    std::fs::write(home.join("inventory.json"), text).unwrap();
}

fn empty_folder(name: &str) -> std::path::PathBuf {
    let dir = crate::scratch::temp_dir().join(format!("hideout-mp-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// What must hold: what became of an app after a failed Remove is read from the saved list
/// first, then the settings file.
#[test]
fn a_failed_remove_is_told_apart_by_the_saved_files() {
    use hideout_shell::modules_list::RemoveFailure;
    let home = empty_folder("remove-why");
    let folder = home.display().to_string();
    let settings = home.join("hideout.toml");
    let why = || remove_failure_at(&home, "m.a");
    let gone = |settings_unread| RemoveFailure::Gone {
        folder: folder.clone(),
        settings_unread,
    };
    save_list(&home, &["m.a"]);
    assert_eq!(why(), RemoveFailure::Kept);
    std::fs::write(&settings, "not = [settings").unwrap();
    assert_eq!(
        why(),
        RemoveFailure::SettingsNotRead {
            folder: folder.clone()
        }
    );
    save_list(&home, &[]);
    assert_eq!(why(), gone(true));
    std::fs::remove_file(&settings).unwrap();
    assert_eq!(why(), gone(false));
    std::fs::write(&settings, "not = [settings").unwrap();
    for list in ["not json", r#"{"format": "later", "modules": {}}"#] {
        std::fs::write(home.join("inventory.json"), list).unwrap();
        assert_eq!(
            why(),
            RemoveFailure::ListNotRead {
                folder: folder.clone()
            }
        );
    }
    let _ = std::fs::remove_dir_all(&home);
}

/// What must hold: a Finish removing that kept secrets or could not read the list says
/// so, whatever the files show by now; any other failure is told by the files.
#[test]
fn a_failed_finish_removing_keeps_the_supervisors_reason() {
    use hideout_shell::modules_list::RemoveFailure;
    use hideout_supervisor::driver::NotFinished;
    let home = empty_folder("finish-why");
    save_list(&home, &[]);
    let why = |why| finish_failure(&home, "m.a", &why);
    assert_eq!(
        why(NotFinished::SecretsKept("held".into())),
        RemoveFailure::SecretsKept
    );
    assert_eq!(
        why(NotFinished::ListNotRead),
        RemoveFailure::ListNotRead {
            folder: home.display().to_string()
        }
    );
    assert_eq!(
        why(NotFinished::Other("a file is held".into())),
        remove_failure_at(&home, "m.a")
    );
    save_list(&home, &[]);
    assert_eq!(
        why(NotFinished::ListBusy),
        RemoveFailure::Busy {
            folder: home.display().to_string()
        }
    );
    save_list(&home, &["m.a"]);
    assert_eq!(
        why(NotFinished::Other("m.a is listed".into())),
        RemoveFailure::Kept
    );
    // An app that is still listed was not removed: busy is not what the card says.
    assert_eq!(why(NotFinished::ListBusy), RemoveFailure::Kept);
    let _ = std::fs::remove_dir_all(&home);
}

/// A supervisor whose Remove and Finish removing find the list busy. Unless `listed`, the
/// Remove has taken the app's record out by then.
struct BusyRemover {
    home: std::path::PathBuf,
    listed: bool,
    busy: std::cell::Cell<bool>,
}

impl Actions for BusyRemover {
    fn start_normally(&self) {}
    fn start_again(&self, _: &str) {}
    fn start_with_defaults(&self, _: &str) {}
    fn go_back(&self, _: &str) {}
    fn turn_off(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn turn_on(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn check_for_updates(&self, _: &str) {}
    fn force_update(&self, _: &str) {}
    fn remove(&self, _: &str, _: DataChoice) -> Result<(), String> {
        if !self.listed {
            save_list(&self.home, &[]);
        }
        self.busy.set(true);
        Err("the list is held".into())
    }
    fn remove_failure(&self, id: &str) -> hideout_shell::modules_list::RemoveFailure {
        remove_failure_at(&self.home, id)
    }
    fn list_busy(&self, _: &str) -> bool {
        self.busy.take()
    }
    fn finish_removal(
        &self,
        id: &str,
        _: bool,
        _: DataChoice,
    ) -> Result<(), hideout_shell::modules_list::RemoveFailure> {
        let why = hideout_supervisor::driver::NotFinished::ListBusy;
        Err(finish_failure(&self.home, id, &why))
    }
}

/// What must hold: after a Remove or a Finish removing that found the list busy, a removed
/// app's card gives that reason, adopted or installed; an app still listed gets no card.
#[test]
fn a_remove_that_finds_the_list_busy_says_so_on_the_card() {
    use hideout_shell::modules_list::{leftover_line, Click, Removal};
    let first = "Art was removed, but Hideout was busy and couldn't finish cleaning up. \
                     Choose Finish removing in a moment.";
    let again = "Hideout still couldn't finish cleaning up after Art, because Hideout was \
                     busy. Choose Finish removing in a moment. You can also choose Close: some \
                     leftovers may stay on this PC.";
    for (adopted, listed) in [(true, false), (false, false), (true, true), (false, true)] {
        let home = empty_folder(&format!("remove-busy-{adopted}-{listed}"));
        save_list(&home, &["m.a"]);
        let mut page = ModulesPage {
            installed: vec![Installed {
                adopted,
                id: "m.a".into(),
                name: "Art".into(),
                version: "1.0.0".into(),
                enabled: false,
                dev: false,
                dev_folder: None,
            }],
            facts: None,
            actions: Some(Box::new(BusyRemover {
                home: home.clone(),
                listed,
                busy: Default::default(),
            })),
            safe_by_closes: false,
            finder: None,
            fresh: None,
            grant: None,
            perm: None,
            discover: None,
            restarts: Default::default(),
            done: Default::default(),
            ask: Default::default(),
            told: Default::default(),
            off_for_update: Default::default(),
            focus_row: None,
            no_card: Default::default(),
            host: None,
        };
        page.on_click(Click::AskRemove("m.a".into()));
        page.on_click(Click::Remove("m.a".into()));
        if listed {
            assert!(page.ask.leftovers().is_empty());
            assert_eq!(page.ask.state("m.a"), Some(Removal::Failed));
        } else {
            assert_eq!(leftover_line(&page.ask.leftovers()["m.a"]), first);
            page.on_click(Click::FinishRemove("m.a".into()));
            assert_eq!(leftover_line(&page.ask.leftovers()["m.a"]), again);
        }
        let _ = std::fs::remove_dir_all(&home);
    }
}

type Answer = Box<dyn FnOnce(Option<bool>) + Send>;

/// A supervisor whose Remove takes the app out of the saved list and then fails.
#[derive(Clone)]
struct HalfRemover {
    home: std::path::PathBuf,
    log: CallLog,
    asked: std::rc::Rc<std::cell::RefCell<Vec<Answer>>>,
    held: std::rc::Rc<std::cell::Cell<bool>>,
}

impl Actions for HalfRemover {
    fn start_normally(&self) {}
    fn start_again(&self, _: &str) {}
    fn start_with_defaults(&self, _: &str) {}
    fn go_back(&self, _: &str) {}
    fn turn_off(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn turn_on(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn check_for_updates(&self, _: &str) {}
    fn force_update(&self, _: &str) {}
    fn ask_saved_secrets(&self, id: &str, answer: Answer) {
        self.log.borrow_mut().push(format!("ask {id}"));
        self.asked.borrow_mut().push(answer);
    }
    fn remove(&self, id: &str, _: DataChoice) -> Result<(), String> {
        self.log.borrow_mut().push(format!("remove {id}"));
        save_list(&self.home, &[]);
        Err("a file is held".into())
    }
    fn remove_failure(&self, id: &str) -> hideout_shell::modules_list::RemoveFailure {
        remove_failure_at(&self.home, id)
    }
    fn finish_removal(
        &self,
        id: &str,
        adopted: bool,
        _: DataChoice,
    ) -> Result<(), hideout_shell::modules_list::RemoveFailure> {
        self.log.borrow_mut().push(format!("finish {id} {adopted}"));
        if self.held.get() {
            return Err(self.remove_failure(id));
        }
        Ok(())
    }
}

/// What must hold: the confirm asks once whether secrets are saved; a removed app whose
/// cleanup failed keeps its card without a row, also through a list read before the
/// removal, until the saved list holds it again; Finish removing works only from that card.
#[test]
fn a_removed_app_keeps_its_card_until_it_is_listed_again() {
    use hideout_shell::modules_list::{Click, LeftoverState};
    let home = empty_folder("remove-card");
    save_list(&home, &["m.a"]);
    let app = Installed {
        adopted: false,
        id: "m.a".into(),
        name: "Art".into(),
        version: "1.0.0".into(),
        enabled: false,
        dev: false,
        dev_folder: None,
    };
    let fake = HalfRemover {
        home: home.clone(),
        log: Default::default(),
        asked: Default::default(),
        held: Default::default(),
    };
    let fresh = Fresh::default();
    let woke = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let w = woke.clone();
    fresh.set_waker(move || {
        w.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    let mut page = ModulesPage {
        installed: vec![app.clone()],
        facts: None,
        actions: Some(Box::new(fake.clone())),
        safe_by_closes: false,
        finder: None,
        fresh: Some(fresh.clone()),
        grant: None,
        perm: None,
        discover: None,
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
    };
    page.on_click(Click::AskRemove("m.a".into()));
    let _ = page.rows();
    let _ = page.rows();
    assert_eq!(*fake.log.borrow(), ["ask m.a"]);
    assert_eq!(page.ask.stored(), None);
    let answer = fake.asked.borrow_mut().pop().unwrap();
    answer(Some(false));
    assert_eq!(woke.load(std::sync::atomic::Ordering::SeqCst), 1);
    let _ = page.rows();
    assert_eq!(page.ask.stored(), Some(false));

    let state = |page: &ModulesPage| page.ask.leftovers().get("m.a").map(|l| l.state);
    page.on_click(Click::Remove("m.a".into()));
    assert_eq!(state(&page), Some(LeftoverState::Shown));
    fresh.put(Vec::new());
    assert!(page.rows().0.is_empty());
    assert_eq!(state(&page), Some(LeftoverState::Shown));
    // A list read before the removal.
    fresh.put(vec![app.clone()]);
    assert_eq!(page.rows().0.len(), 1);
    assert_eq!(state(&page), Some(LeftoverState::Shown));

    fake.held.set(true);
    page.on_click(Click::FinishRemove("m.a".into()));
    assert_eq!(state(&page), Some(LeftoverState::Again));
    fake.held.set(false);
    page.on_click(Click::FinishRemove("m.a".into()));
    assert_eq!(state(&page), Some(LeftoverState::Done));
    page.on_click(Click::FinishRemove("m.a".into()));
    page.on_click(Click::FinishRemove("m.other".into()));
    assert_eq!(
        fake.log.borrow()[1..],
        ["remove m.a", "finish m.a false", "finish m.a false"]
    );

    // Added again: the card goes with the list that shows it.
    save_list(&home, &["m.a"]);
    fresh.put(Vec::new());
    let _ = page.rows();
    fresh.put(vec![app]);
    let _ = page.rows();
    assert_eq!(state(&page), None);
    let _ = std::fs::remove_dir_all(&home);
}

/// A supervisor whose Remove finds the app added again: it answers at once, or later.
struct AddedAgain {
    later: bool,
    found: std::cell::Cell<bool>,
}

impl Actions for AddedAgain {
    fn start_normally(&self) {}
    fn start_again(&self, _: &str) {}
    fn start_with_defaults(&self, _: &str) {}
    fn go_back(&self, _: &str) {}
    fn turn_off(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn turn_on(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn check_for_updates(&self, _: &str) {}
    fn force_update(&self, _: &str) {}
    fn remove(&self, _: &str, _: DataChoice) -> Result<(), String> {
        self.found.set(true);
        if self.later {
            return Ok(());
        }
        Err("added again".into())
    }
    fn added_again(&self, _: &str) -> bool {
        self.found.take()
    }
}

/// What must hold: a Remove that finds the app added again shows no failure on its row and
/// no leftover card; a note says so while the app is listed, also when the page's list did
/// not show the app yet.
#[test]
fn a_remove_that_finds_the_app_added_again_says_so_while_it_is_listed() {
    use crate::discover::tests::{sib, sib_added_and_allowed, Pick, GADGET};
    use crate::discover::{DiscoverUi, Note};
    use hideout_shell::modules_list::Click;
    let line = "Gadget was added again while Hideout was removing it, so it's still in \
                    Hideout. To remove it, choose Remove from Hideout in its row's menu.";
    for later in [false, true] {
        let s = sib(if later {
            "added-again-later"
        } else {
            "added-again"
        });
        sib_added_and_allowed(&s);
        let home = s.home.clone();
        let installed = read_installed(&home).unwrap();
        let fresh = Fresh::default();
        let mut page = ModulesPage {
            installed,
            facts: None,
            actions: Some(Box::new(AddedAgain {
                later,
                found: Default::default(),
            })),
            safe_by_closes: false,
            finder: None,
            fresh: Some(fresh.clone()),
            grant: None,
            perm: None,
            discover: Some(DiscoverUi {
                machine: Box::new(s.f),
                picker: Box::new(Pick(None)),
                home: home.clone(),
                state: Default::default(),
                quiet: false,
                update_wanted: None,
                turn_off_wanted: None,
                set_aside: Box::new(|_: &str, _: &str| Ok(())),
            }),
            restarts: Default::default(),
            done: Default::default(),
            ask: Default::default(),
            told: Default::default(),
            off_for_update: Default::default(),
            focus_row: None,
            no_card: Default::default(),
            host: None,
        };
        page.on_click(Click::AskRemove(GADGET.into()));
        page.on_click(Click::Remove(GADGET.into()));
        if later {
            assert_eq!(note_of(&page), None);
            // The list was read between the removal and the add.
            fresh.put(Vec::new());
            assert!(fresh.put_failed(GADGET));
        }
        let (rows, _) = page.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].removal, None);
        assert!(page.ask.leftovers().is_empty());
        assert_eq!(
            page.discover.as_ref().unwrap().state.note,
            Some(Note::about(GADGET, line))
        );
        assert!(frame_texts(&mut page).iter().any(|t| t == line));

        // The list no longer shows it.
        page.installed.clear();
        let _ = frame_texts(&mut page);
        assert_eq!(note_of(&page), None);
    }
}

/// What must hold: the update note speaks of saved secrets only when the app was registered
/// as another addition and its new file, or the one before it, declares secrets: in the
/// words for an app with a page, without one, or whose new file declares none.
#[test]
fn the_update_note_speaks_of_secrets_only_when_they_are_left_behind() {
    use crate::discover::tests::{
        sib, sib_added_and_allowed, sib_edit, sib_write, Pick, GADGET, NOW,
    };
    use crate::discover::{words, AddApp, DiscoverUi};
    use hideout_shell::modules_list::{Click, Does};
    let with_secrets = |text: String| {
        let mut text = text.replace(r#"["hub.notify"]"#, r#"["hub.notify", "secrets"]"#);
        text.push_str("\n[[secrets]]\nname = \"token\"\nlabel = \"Token\"\n");
        text
    };
    // `had` / `secrets`: the file added first, and the new one, declare a secret. `panel`:
    // the slot of the new file's one panel, if it declares any.
    for (case, program, had, secrets, panel) in [
        ("page", "svc2.exe", false, true, Some("page")),
        ("nopanel", "svc2.exe", false, true, None),
        ("tile", "svc2.exe", true, true, Some("tile")),
        ("dropped", "svc2.exe", true, false, Some("page")),
        ("same", "svc.exe", false, true, Some("page")),
        ("same-dropped", "svc.exe", true, false, Some("page")),
        ("plain", "svc2.exe", false, false, Some("page")),
    ] {
        let mut s = sib(&format!("note-{case}"));
        if had {
            sib_edit(&mut s, with_secrets);
            let mut a = AddApp::default();
            a.scan(&s.f, &s.home, &[], true);
            let stg = s.home.join("stg");
            let aside: hideout_registry::SetAside = &|_, _| Ok(());
            let added = a.add_found(&s.f, GADGET, &s.home, &stg, NOW, aside);
            assert!(added.is_some(), "{case}: {:?}", a.note);
        } else {
            sib_added_and_allowed(&s);
        }
        sib_write(&mut s, "0.2.0", program, b"program v2");
        sib_edit(&mut s, |mut text| {
            match panel {
                Some(slot) => {
                    assert!(text.contains(r#"slot = "page""#));
                    text = text.replace(r#"slot = "page""#, &format!("slot = \"{slot}\""));
                }
                None => text.truncate(text.find("[[ui.panels]]").unwrap()),
            }
            if secrets {
                text = with_secrets(text);
            }
            text
        });
        let home = s.home.clone();
        let mut d = DiscoverUi {
            machine: Box::new(s.f),
            picker: Box::new(Pick(None)),
            home: home.clone(),
            state: Default::default(),
            quiet: false,
            update_wanted: None,
            turn_off_wanted: None,
            set_aside: Box::new(|_: &str, _: &str| Ok(())),
        };
        let installed = read_installed(&home).unwrap();
        let ids: Vec<String> = installed.iter().map(|m| m.id.clone()).collect();
        d.state.scan(d.machine.as_ref(), &home, &ids, true);
        let mut page = ModulesPage {
            installed,
            facts: None,
            actions: None,
            safe_by_closes: false,
            finder: None,
            fresh: None,
            grant: None,
            perm: None,
            discover: Some(d),
            restarts: Default::default(),
            done: Default::default(),
            ask: Default::default(),
            told: Default::default(),
            off_for_update: Default::default(),
            focus_row: None,
            no_card: Default::default(),
            host: None,
        };
        page.on_click(Click::Primary(GADGET.into(), Does::UpdateInHideout));
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        assert_eq!(reg.inventory.modules[GADGET].version, "0.2.0", "{case}");
        drop(reg);
        let said = note_of(&page).unwrap_or_else(|| panic!("{case}: no note"));
        assert!(said.starts_with("Updated Gadget"), "{case}: {said}");
        let expected = match case {
            "page" => Some(words::SECRETS_BEFORE_PAGE.to_string()),
            "nopanel" | "tile" => Some(words::secrets_before_no_page(Some("Gadget"))),
            "dropped" => Some(words::SECRETS_BEFORE_NONE.to_string()),
            _ => None,
        };
        match expected {
            Some(end) => assert!(said.ends_with(&end), "{case}: {said}"),
            None => assert!(!said.contains("secrets saved before"), "{case}: {said}"),
        }
    }
}

/// A supervisor whose Turn on finds the program file changed: it saves that the OK is taken
/// back, as the real one does, then refuses; at once, or later.
struct NeedsOk {
    home: std::path::PathBuf,
    later: bool,
    waiting: std::rc::Rc<std::cell::RefCell<Option<TurnDone>>>,
}

impl NeedsOk {
    fn refuse(home: &std::path::Path, id: &str) -> Turned {
        // As the real one: a changed file takes the OK back; a busy file or a list that
        // can't be read changes nothing.
        if let Ok(mut reg) = hideout_registry::Registry::open_from_env(home) {
            let _ = reg.void_if_changed(id, crate::discover::tests::NOW);
        }
        Turned::Refused {
            why: "needs your OK".into(),
            busy: false,
        }
    }
}

impl Actions for NeedsOk {
    fn start_normally(&self) {}
    fn start_again(&self, _: &str) {}
    fn start_with_defaults(&self, _: &str) {}
    fn go_back(&self, _: &str) {}
    fn turn_off(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn turn_on(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn ask_turn_on(&self, id: &str, done: TurnDone) -> TurnAsk {
        if self.later {
            *self.waiting.borrow_mut() = Some(done);
            return TurnAsk::Saving;
        }
        TurnAsk::Now(Self::refuse(&self.home, id))
    }
    fn latest_choice(&self, _: &str) -> u64 {
        1
    }
    fn check_for_updates(&self, _: &str) {}
    fn force_update(&self, _: &str) {}
    fn remove(&self, _: &str, _: DataChoice) -> Result<(), String> {
        Ok(())
    }
}

type Waiting = std::rc::Rc<std::cell::RefCell<Option<TurnDone>>>;

/// The page over what is saved in `home`, its Turn on refused by [`NeedsOk`]; with it, the
/// answer a `later` one waits for.
fn refused_page(
    home: &std::path::Path,
    installed: Vec<hideout_shell::modules_list::Installed>,
    machine: Box<dyn crate::find_installed::Machine>,
    later: bool,
) -> (ModulesPage, Waiting) {
    use crate::discover::tests::Pick;
    use crate::discover::DiscoverUi;
    use crate::permission_actions::PermUi;
    let router =
        hideout_router::Router::new(Default::default(), Box::new(|_, asked| asked.to_vec()));
    let (events, _rx) = std::sync::mpsc::channel();
    let mut perm = PermUi::new(home, hideout_router::server::Hub::new(router, events));
    perm.refresh();
    let waiting = Waiting::default();
    let page = ModulesPage {
        installed,
        facts: None,
        actions: Some(Box::new(NeedsOk {
            home: home.to_path_buf(),
            later,
            waiting: waiting.clone(),
        })),
        safe_by_closes: false,
        finder: None,
        fresh: Some(Fresh::default()),
        grant: None,
        perm: Some(perm),
        discover: Some(DiscoverUi {
            machine,
            picker: Box::new(Pick(None)),
            home: home.to_path_buf(),
            state: Default::default(),
            quiet: false,
            update_wanted: None,
            turn_off_wanted: None,
            set_aside: Box::new(|_: &str, _: &str| Ok(())),
        }),
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
    };
    (page, waiting)
}

/// Turn on pressed on an allowed app after `spoil` (given the hub folder and the app's)
/// made something unreadable: the permission count is shown before and still after the
/// refusal, on time and late.
fn a_refused_turn_on_keeps_the_count<T>(
    name: &str,
    spoil: impl Fn(&std::path::Path, &std::path::Path) -> T,
) {
    use crate::discover::tests::{sib, sib_added_and_allowed, GADGET};
    use hideout_shell::modules_list::{Click, Does};
    let counted = |texts: &[String]| texts.iter().any(|t| t.contains("1 allowed"));
    for later in [false, true] {
        let s = sib(&format!("{name}-{later}"));
        sib_added_and_allowed(&s);
        let (home, folder) = (s.home.clone(), s.folder.clone());
        let installed = read_installed(&home).unwrap();
        let (mut page, waiting) = refused_page(&home, installed, Box::new(s.f), later);
        assert!(counted(&frame_texts(&mut page)), "later: {later}");
        let held = spoil(&home, &folder);

        page.on_click(Click::Primary(GADGET.into(), Does::TurnOn));
        if later {
            let done = waiting.borrow_mut().take().unwrap();
            done(1, NeedsOk::refuse(&home, GADGET));
            let _ = page.rows();
        }
        let texts = frame_texts(&mut page);
        assert!(counted(&texts), "later: {later}: {texts:?}");
        drop(held);
        let _ = std::fs::remove_dir_all(&home);
    }
}

/// #1644: a Turn on refused because the app file can't be read keeps the app's saved
/// permissions on the page.
#[test]
fn a_turn_on_with_a_busy_app_file_keeps_the_permissions() {
    use crate::discover::tests::GADGET;
    use std::os::windows::fs::OpenOptionsExt;
    a_refused_turn_on_keeps_the_count("busy-file", |home, folder| {
        // No sharing: nothing else can read the program while this is open.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(folder.join("svc.exe"))
            .unwrap();
        let reg = hideout_registry::Registry::open_from_env(home).unwrap();
        assert!(reg.app_file_unreadable(GADGET));
        held
    });
}

/// #1644: a Turn on refused while the list of apps can't be read leaves the permissions
/// as the page had them.
#[test]
fn a_turn_on_with_an_unreadable_list_keeps_the_permissions() {
    a_refused_turn_on_keeps_the_count("bad-list", |home, _| {
        std::fs::write(home.join("inventory.json"), "not json").unwrap();
    });
}

/// #1644: after a Turn on that is answered "needs your OK", on time or late, the page shows
/// the saved on/off and permission count at once, and still after Not now.
#[test]
fn a_turn_on_that_needs_the_ok_shows_what_is_saved() {
    use crate::discover::tests::{sib, sib_added_and_allowed, sib_write, GADGET};
    use hideout_shell::modules_list::{Click, Does};
    use hideout_shell::permission_dialog::PermAnswer;
    let counted = |texts: &[String]| texts.iter().any(|t| t.contains("1 allowed"));
    for later in [false, true] {
        let mut s = sib(if later { "needs-ok-late" } else { "needs-ok" });
        sib_added_and_allowed(&s);
        let home = s.home.clone();
        let saved_on = read_installed(&home).unwrap()[0].enabled;
        let mut installed = read_installed(&home).unwrap();
        // What the page last read differs from what is saved.
        installed[0].enabled = !saved_on;
        sib_write(&mut s, "0.1.0", "svc.exe", b"another program");
        let (mut page, waiting) = refused_page(&home, installed, Box::new(s.f), later);
        assert!(counted(&frame_texts(&mut page)), "later: {later}");

        page.on_click(Click::Primary(GADGET.into(), Does::TurnOn));
        if later {
            let done = waiting.borrow_mut().take().unwrap();
            done(1, NeedsOk::refuse(&home, GADGET));
            let _ = page.rows();
        }
        // The page's own state, before a frame could read anything again.
        assert_eq!(page.installed[0].enabled, saved_on, "later: {later}");
        let texts = frame_texts(&mut page);
        assert!(!counted(&texts), "later: {later}: {texts:?}");

        // Closed without Allow (a late answer opens no dialog).
        assert!(page
            .perm
            .as_mut()
            .unwrap()
            .answer(PermAnswer::NotNow)
            .is_none());
        assert_eq!(page.installed[0].enabled, saved_on, "later: {later}");
        let texts = frame_texts(&mut page);
        assert!(!counted(&texts), "later: {later}: {texts:?}");
        let _ = std::fs::remove_dir_all(&home);
    }
}

/// A supervisor that records the data choice of each Remove and Finish removing. A Remove
/// takes the record out and fails to delete the data until `held` is cleared.
struct DataRemover {
    home: std::path::PathBuf,
    held: std::cell::Cell<bool>,
    sent: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
}

impl Actions for DataRemover {
    fn start_normally(&self) {}
    fn start_again(&self, _: &str) {}
    fn start_with_defaults(&self, _: &str) {}
    fn go_back(&self, _: &str) {}
    fn turn_off(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn turn_on(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn check_for_updates(&self, _: &str) {}
    fn force_update(&self, _: &str) {}
    fn remove(&self, id: &str, choice: DataChoice) -> Result<(), String> {
        self.sent
            .borrow_mut()
            .push(format!("remove {id} {choice:?}"));
        save_list(&self.home, &[]);
        Err("its data was kept".into())
    }
    fn remove_failure(&self, _: &str) -> hideout_shell::modules_list::RemoveFailure {
        hideout_shell::modules_list::RemoveFailure::DataKept {
            folder: self.home.display().to_string(),
            why: hideout_shell::modules_list::DataWhy::InUse,
        }
    }
    fn finish_removal(
        &self,
        id: &str,
        adopted: bool,
        choice: DataChoice,
    ) -> Result<(), hideout_shell::modules_list::RemoveFailure> {
        self.sent
            .borrow_mut()
            .push(format!("finish {id} {adopted} {choice:?}"));
        if self.held.get() {
            return Err(self.remove_failure(id));
        }
        Ok(())
    }
}

/// What must hold: the page sends the pick of the confirm (Keep unless Delete was picked) with
/// the Remove; a data-kept failure leaves a card that remembers the pick, and Finish removing
/// sends the same pick again until it works.
#[test]
fn the_page_carries_the_data_choice_through_remove_and_finish_removing() {
    use hideout_shell::modules_list::{Click, LeftoverState};
    for (pick, name) in [(DataChoice::Keep, "Keep"), (DataChoice::Delete, "Delete")] {
        let home = empty_folder(&format!("remove-choice-{name}"));
        save_list(&home, &["m.a"]);
        let fake = DataRemover {
            home: home.clone(),
            held: std::cell::Cell::new(true),
            sent: Default::default(),
        };
        let sent = fake.sent.clone();
        let mut page = ModulesPage {
            installed: vec![Installed {
                adopted: false,
                id: "m.a".into(),
                name: "Art".into(),
                version: "1.0.0".into(),
                enabled: false,
                dev: false,
                dev_folder: None,
            }],
            facts: None,
            actions: Some(Box::new(fake)),
            safe_by_closes: false,
            finder: None,
            fresh: None,
            grant: None,
            perm: None,
            discover: None,
            restarts: Default::default(),
            done: Default::default(),
            ask: Default::default(),
            told: Default::default(),
            off_for_update: Default::default(),
            focus_row: None,
            no_card: Default::default(),
            host: None,
        };
        page.on_click(Click::AskRemove("m.a".into()));
        assert_eq!(
            page.ask.choice(),
            DataChoice::Keep,
            "a new question starts at Keep"
        );
        page.ask.set_choice(pick);
        page.on_click(Click::Remove("m.a".into()));
        let leftover = &page.ask.leftovers()["m.a"];
        assert!(leftover.data_kept);
        assert_eq!(leftover.choice, pick);
        page.on_click(Click::FinishRemove("m.a".into()));
        assert_eq!(page.ask.leftovers()["m.a"].state, LeftoverState::Again);
        assert!(page.ask.leftovers()["m.a"].data_kept);
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(
            *sent.borrow(),
            [
                format!("remove m.a {pick:?}"),
                format!("finish m.a false {pick:?}")
            ]
        );
    }
}

/// What must hold: a data-kept reason of a Finish removing reaches the card as such.
#[cfg(windows)]
#[test]
fn a_data_kept_finish_is_told_as_data_kept() {
    use hideout_shell::modules_list::RemoveFailure;
    let home = empty_folder("finish-data-kept");
    save_list(&home, &[]);
    assert_eq!(
        finish_failure(
            &home,
            "m.a",
            &hideout_supervisor::driver::NotFinished::DataKept("a file is held".into())
        ),
        RemoveFailure::DataKept {
            folder: home.display().to_string(),
            why: hideout_shell::modules_list::DataWhy::InUse,
        }
    );
    let _ = std::fs::remove_dir_all(&home);
}

/// A supervisor that records the choice of each Remove, and says whether the app's maker keeps
/// its data.
struct ChoiceRecorder {
    rule: DataRule,
    sent: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
}

impl Actions for ChoiceRecorder {
    fn start_normally(&self) {}
    fn start_again(&self, _: &str) {}
    fn start_with_defaults(&self, _: &str) {}
    fn go_back(&self, _: &str) {}
    fn turn_off(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn turn_on(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn check_for_updates(&self, _: &str) {}
    fn force_update(&self, _: &str) {}
    fn data_rule(&self, _: &str) -> DataRule {
        self.rule
    }
    fn remove(&self, id: &str, choice: DataChoice) -> Result<(), String> {
        self.sent
            .borrow_mut()
            .push(format!("remove {id} {choice:?}"));
        Ok(())
    }
}

fn choice_page(rule: DataRule) -> (ModulesPage, std::rc::Rc<std::cell::RefCell<Vec<String>>>) {
    let fake = ChoiceRecorder {
        rule,
        sent: Default::default(),
    };
    let sent = fake.sent.clone();
    let page = ModulesPage {
        installed: vec![Installed {
            adopted: false,
            id: "m.a".into(),
            name: "Art".into(),
            version: "1.0.0".into(),
            enabled: false,
            dev: false,
            dev_folder: None,
        }],
        facts: None,
        actions: Some(Box::new(fake)),
        safe_by_closes: false,
        finder: None,
        fresh: None,
        grant: None,
        perm: None,
        discover: None,
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host: None,
    };
    (page, sent)
}

/// What must hold (#1983): Remove with nothing picked sends Keep; Delete goes only after a
/// radio's PickData; Cancel forgets the pick; a retry (Try again) keeps the last pick.
#[test]
fn remove_sends_keep_unless_the_user_picked_delete() {
    use hideout_shell::modules_list::Click;
    let (mut page, sent) = choice_page(DataRule::Asks);
    page.on_click(Click::AskRemove("m.a".into()));
    assert_eq!(page.ask.choice(), DataChoice::Keep, "Keep is the default");
    page.on_click(Click::Remove("m.a".into()));
    assert_eq!(*sent.borrow(), ["remove m.a Keep"]);

    // Delete picked, then Cancel: the next question starts at Keep and sends Keep.
    page.on_click(Click::AskRemove("m.a".into()));
    page.on_click(Click::PickData(DataChoice::Delete));
    assert_eq!(page.ask.choice(), DataChoice::Delete);
    page.on_click(Click::CancelRemove);
    page.on_click(Click::AskRemove("m.a".into()));
    assert_eq!(
        page.ask.choice(),
        DataChoice::Keep,
        "Cancel cleared the pick"
    );
    page.on_click(Click::Remove("m.a".into()));
    assert_eq!(sent.borrow()[1], "remove m.a Keep");

    // Delete picked and confirmed.
    page.on_click(Click::AskRemove("m.a".into()));
    page.on_click(Click::PickData(DataChoice::Delete));
    page.on_click(Click::Remove("m.a".into()));
    assert_eq!(sent.borrow()[2], "remove m.a Delete");

    // A Remove that failed, then Try again: the same pick; picking Keep sends Keep.
    page.ask.failed(
        "m.a",
        Some(("Art".into(), false)),
        hideout_shell::modules_list::RemoveFailure::Kept,
    );
    page.on_click(Click::AskRemove("m.a".into()));
    assert_eq!(
        page.ask.choice(),
        DataChoice::Delete,
        "a retry keeps the pick"
    );
    page.on_click(Click::PickData(DataChoice::Keep));
    page.on_click(Click::Remove("m.a".into()));
    assert_eq!(sent.borrow()[3], "remove m.a Keep");
    // A pick without a question, or Remove without one, sends nothing.
    page.on_click(Click::Remove("m.a".into()));
    assert_eq!(sent.borrow().len(), 4);
}

/// What must hold: an app whose maker keeps its data, or whose rule can't be read, shows no
/// choice, and a pick sent anyway (it can't come from the page) still sends Keep.
#[test]
fn an_app_with_no_choice_sends_keep_whatever_arrives() {
    use hideout_shell::modules_list::Click;
    for rule in [DataRule::Keeps, DataRule::CantRead] {
        let (mut page, sent) = choice_page(rule);
        page.on_click(Click::AskRemove("m.a".into()));
        assert_eq!(page.ask.rule(), rule);
        page.on_click(Click::PickData(DataChoice::Delete));
        assert_eq!(page.ask.choice(), DataChoice::Keep);
        page.on_click(Click::Remove("m.a".into()));
        assert_eq!(*sent.borrow(), ["remove m.a Keep"], "{rule:?}");
    }
    // An app that asks shows the choice.
    let (mut page, _) = choice_page(DataRule::Asks);
    page.on_click(Click::AskRemove("m.a".into()));
    assert_eq!(page.ask.rule(), DataRule::Asks);
}

/// What must hold: the supervisor's "couldn't check" reason reaches the card as such, and a link
/// in the way is named only for the app's own folder, never for a folder every app shares.
#[cfg(windows)]
#[test]
fn the_card_tells_not_checked_and_links_apart() {
    use hideout_shell::modules_list::{DataWhy, RemoveFailure};
    use std::os::windows::process::CommandExt as _;
    assert_eq!(
        hideout_shell::modules_list::NOT_CHECKED,
        hideout_supervisor::driver::DATA_NOT_CHECKED
    );
    let home = empty_folder("finish-notchecked");
    save_list(&home, &[]);
    let said = hideout_supervisor::driver::NotFinished::DataKept(
        hideout_supervisor::driver::DATA_NOT_CHECKED.into(),
    );
    assert_eq!(
        finish_failure(&home, "m.a", &said),
        RemoveFailure::DataKept {
            folder: home.display().to_string(),
            why: DataWhy::NotChecked,
        }
    );
    let junction = |link: std::path::PathBuf, target: std::path::PathBuf| {
        std::fs::create_dir_all(&target).unwrap();
        let out = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .creation_flags(0x0800_0000)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    save_list(&home, &["m.a"]);
    // `app-data` a link: shared, no path to name.
    junction(home.join("app-data"), home.join("elsewhere"));
    let why = data_why(&home, "m.a");
    assert_eq!(why, DataWhy::SharedLink);
    assert!(!why.can_retry());
    std::fs::remove_dir(home.join("app-data")).unwrap();
    // The app's own `modules\m.a` a link: that folder, and only that one, is named.
    std::fs::create_dir_all(home.join("modules")).unwrap();
    junction(home.join("modules").join("m.a"), home.join("elsewhere2"));
    let own = home.join("modules").join("m.a");
    let why = data_why(&home, "m.a");
    assert_eq!(why, DataWhy::Link(own.display().to_string()));
    assert!(!why.can_retry());
    let _ = std::fs::remove_dir_all(&home);
}
