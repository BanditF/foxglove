// SPDX-License-Identifier: MIT
//! The first-run click-count harness (review/ux-plan-first-run.md section 4, slice FR0).
//!
//! It drives the real state layers with no window and counts the user's actions from the first
//! installer screen to "the app is allowed and told to start": the installer's WiX dialog
//! sequence (read as data from `wix/hideout.wxs`), `discover`, the Found card's Add,
//! `ModulesPage::after_add`, the permission dialog (`PermUi`, `PermDialog`) and `after_allow`
//! against a fake supervisor that only records what it was asked. Each element of the path is a
//! user click, and each click is one line in [`Clicks`]. Everything runs in a temp hub folder
//! with a fake `Machine`; nothing reads or writes the real registry, starts a program or opens
//! a window.
//!
//! The bound is a ratchet. Today it is the measured number; each slice of the plan lowers the
//! constants below in its own PR (the test fails on both a regression and a forgotten
//! lowering). Plan targets: installer 2 (or 3 with an accept box), app 4, total 6.
//!
//! Not covered yet (later slices): the module's own "running" fact and a keyboard fact (FR4),
//! the copy test (FR2). The hand-over from a standalone copy (FR5) is covered at the end.

use super::*;
use crate::discover::{DiscoverUi, Picker, MODULES_KEY};
use crate::find_installed::Machine;
use crate::permission_actions::PermUi;
use hideout_registry::Registry;
use hideout_router::server::Hub;
use hideout_router::{Router, Settings};
use hideout_shell::permission_dialog::PermAnswer;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

/// Today's measured bound (FR6: one-page installer with accept box, Open Hideout now ticked). Lower these, never raise them.
const BOUND_INSTALLER: usize = 3;
const BOUND_LAUNCH: usize = 0;
const BOUND_APP: usize = 3;
const BOUND_TOTAL: usize = 6;

const NOW: &str = "2026-11-19T08:00:00Z";
const HUB_WXS: &str = include_str!("../../wix/hideout.wxs");
const FOXGLOVE_MANIFEST: &str = include_str!("../../../../app/src/foxglove/hub_link/module.toml");

/// The sensitive asks of the generic fixture, and how many everyday ones it adds (the plan's
/// "4 sensitive and 17 everyday").
const SENSITIVE: [&str; 4] = [
    "device.hid:keyboard",
    "device.hid:lighting",
    "device.hid:vendor",
    "net",
];
const EVERYDAY: usize = 17;

/// The user's actions, in order, each with the screen it is on.
#[derive(Default)]
struct Clicks(Vec<String>);

impl Clicks {
    fn click(&mut self, what: impl Into<String>) {
        self.0.push(what.into());
    }
    fn len(&self) -> usize {
        self.0.len()
    }
}

/// What one run measured.
struct Run {
    clicks: Clicks,
    installer: usize,
    launch: usize,
    app: usize,
    allowed: usize,
}

// ---------------------------------------------------------------- the installer, as data

/// Removes `<!-- ... -->` so comments never count as installer content.
fn strip_xml_comments(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("<!--") {
        out.push_str(&rest[..i]);
        match rest[i..].find("-->") {
            Some(j) => rest = &rest[i + j + 3..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// The clicks the installer asks for, from its dialog set. A dialog set this harness has no
/// sequence for fails loudly: whoever changes the installer adds its screens here.
fn installer_clicks(wxs: &str) -> Vec<String> {
    let wxs = strip_xml_comments(wxs);
    if wxs.contains(r#"<Dialog Id="HideoutInstallDlg""#)
        && wxs.contains(r#"<Control Id="LicenseAccepted""#)
    {
        // FR6: one page (tick I accept, Install; the license is a read-only button), then finish.
        vec![
            "installer: tick I accept the terms of the license".into(),
            "installer: Install".into(),
            "installer: Finish".into(),
        ]
    } else if wxs.contains(r#"<Dialog Id="HideoutInstallDlg""#) {
        vec!["installer: Install".into(), "installer: Finish".into()]
    } else if wxs.contains(r#"<UIRef Id="WixUI_Minimal""#) {
        // WixUI_Minimal: one welcome+license page (accept box, Install), then the finish page.
        vec![
            "installer: tick I accept the terms in the License Agreement".into(),
            "installer: Install".into(),
            "installer: Finish".into(),
        ]
    } else {
        panic!("first-run harness: the installer's dialog set has no click sequence here yet");
    }
}

/// The click that opens Hideout after the installer: none when the finish page offers (and
/// ticks) "Open Hideout now", else the user finds it in the Start menu.
fn launch_clicks(wxs: &str) -> Vec<String> {
    let wxs = strip_xml_comments(wxs);
    if wxs.contains("WIXUI_EXITDIALOGOPTIONALCHECKBOX") {
        Vec::new()
    } else {
        vec!["start menu: open Hideout".into()]
    }
}

/// The installer never starts anything at sign-in: no Run value, no Startup folder entry.
fn assert_installer_has_no_autostart(wxs: &str) {
    let wxs = strip_xml_comments(wxs);
    for banned in [
        r"CurrentVersion\Run",
        "StartupFolder",
        "Hideout.lnk",
        "--tray",
    ] {
        assert!(
            !wxs.contains(banned),
            "the installer must not write {banned}"
        );
    }
}

// ---------------------------------------------------------------- the fake PC

#[derive(Default)]
struct Pc {
    reg: BTreeMap<(String, String), String>,
    subkeys: Vec<String>,
    files: BTreeMap<PathBuf, Option<String>>,
}

impl Machine for Pc {
    fn registry_string(&self, key: &str, value: &str) -> Option<String> {
        self.reg.get(&(key.into(), value.into())).cloned()
    }
    fn env(&self, _name: &str) -> Option<String> {
        None
    }
    fn is_file(&self, p: &Path) -> bool {
        self.files.contains_key(p)
    }
    fn exe_version(&self, p: &Path) -> Option<String> {
        self.files.contains_key(p).then(|| "1.0.0".to_string())
    }
    fn read_text(&self, p: &Path) -> Option<String> {
        self.files.get(p).cloned().flatten()
    }
    fn registry_subkeys(&self, key: &str) -> Vec<String> {
        if key == MODULES_KEY {
            self.subkeys.clone()
        } else {
            Vec::new()
        }
    }
    fn canonical(&self, p: &Path) -> Option<PathBuf> {
        Some(p.to_path_buf())
    }
    fn is_local_fixed(&self, _p: &Path) -> bool {
        true
    }
}

struct NoPicker;
impl Picker for NoPicker {
    fn pick_folder(&self) -> Option<PathBuf> {
        None
    }
}

/// What a worker's own start was asked for (it runs off the page's thread).
type StartLog = Arc<Mutex<Vec<String>>>;

/// What the page asked of the supervisor. Shared so the test reads it while the page owns it.
#[derive(Clone, Default)]
struct Asked(
    std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    /// The hand-over holds only: `begin <id>` and `end <id> <went>`.
    std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    /// Safe mode holds every app (#1517).
    std::rc::Rc<std::cell::Cell<bool>>,
    /// Turned off since the hand-over began (#1561): the supervisor's mark.
    std::rc::Rc<std::cell::Cell<bool>>,
    /// What the startup pass held (#1703), listed once.
    std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    /// The worker's own start: with `Some`, each `start_after_hand_over` is recorded here.
    std::rc::Rc<std::cell::RefCell<Option<StartLog>>>,
);

impl Actions for Asked {
    fn start_normally(&self) {}
    fn start_again(&self, id: &str) {
        self.0.borrow_mut().push(format!("start-again {id}"));
    }
    fn start_with_defaults(&self, _id: &str) {}
    fn go_back(&self, _id: &str) {}
    fn turn_off(&self, _id: &str) -> Result<(), String> {
        self.3.set(true);
        Ok(())
    }
    fn turn_on(&self, id: &str) -> Result<(), String> {
        self.0.borrow_mut().push(format!("turn-on {id}"));
        Ok(())
    }
    fn begin_hand_over(&self, id: &str) -> Result<(), String> {
        self.1.borrow_mut().push(format!("begin {id}"));
        self.3.set(false);
        Ok(())
    }
    fn end_hand_over(&self, id: &str, went: bool) -> bool {
        self.1.borrow_mut().push(format!("end {id} {went}"));
        !self.3.get()
    }
    fn check_for_updates(&self, _id: &str) {}
    fn force_update(&self, _id: &str) {}
    fn held(&self, _id: &str) -> bool {
        self.2.get()
    }
    fn held_at_start(&self) -> Vec<String> {
        std::mem::take(&mut *self.4.borrow_mut())
    }
    fn starter(&self) -> Option<crate::permission_actions::Starter> {
        let started = self.5.borrow().clone()?;
        Some(Arc::new(move |id: &str| {
            started.lock().unwrap().push(id.to_string());
            Ok(())
        }))
    }
}

// ---------------------------------------------------------------- the fixture apps

/// A generic keyboard app: 4 sensitive asks and 17 everyday ones, no product name anywhere.
fn gizmo_manifest(exe: &Path) -> String {
    let run = exe.display().to_string().replace('\\', "/");
    let mut perms: Vec<String> = SENSITIVE.iter().map(|s| s.to_string()).collect();
    perms.push("facts.write:keyboard.*".into());
    perms.push("facts.read:module.*".into());
    perms.push("files".into());
    let mut provides = vec!["\"facts:keyboard.*\"".to_string()];
    for i in 0..EVERYDAY - 3 {
        perms.push(format!("provide:gizmo.m{i:02}"));
        provides.push(format!("\"method:gizmo.m{i:02}\""));
    }
    let perms: Vec<String> = perms.iter().map(|p| format!("\"{p}\"")).collect();
    format!(
        "id = \"gizmo-keys\"\nname = \"Gizmo Keys\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
         family = \"arete\"\nhub = \"1.0\"\nrun = ['{run}', '--module']\n\
         api = {{ arete = \"1.0\" }}\npermissions = [{}]\n",
        perms.join(", ")
    )
}

/// Foxglove's shipped manifest with this PC's program path filled in.
fn foxglove_manifest(exe: &Path) -> String {
    FOXGLOVE_MANIFEST
        .replace("@VERSION@", "0.3.0")
        .replace("@EXE@", &exe.display().to_string().replace('\\', "/"))
}

struct Fx {
    base: PathBuf,
    id: String,
    page: ModulesPage,
    asked: Asked,
}

impl Fx {
    fn new(tag: &str, id: &str, manifest: impl Fn(&Path) -> String) -> Fx {
        let base = crate::scratch::temp_dir()
            .join(format!("hideout-firstrun-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let install = base.join("install");
        std::fs::create_dir_all(&install).unwrap();
        let exe = install.join("app.exe");
        std::fs::write(&exe, b"program").unwrap();
        let text = manifest(&exe);
        std::fs::write(install.join("module.toml"), &text).unwrap();
        // The app registered itself under Hideout's Modules key, as an installed app does.
        let mut pc = Pc::default();
        pc.files.insert(exe, None);
        pc.files.insert(install.join("module.toml"), Some(text));
        pc.subkeys.push(id.to_string());
        pc.reg.insert(
            (format!(r"{MODULES_KEY}\{id}"), String::new()),
            install.display().to_string(),
        );
        // The hub folder: empty, as on a first start.
        let home = base.join("home");
        Registry::open(&home, false).unwrap();
        let router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
        let (events, _rx) = mpsc::channel();
        let perm = PermUi::new(&home, Hub::new(router, events));
        let asked = Asked::default();
        let page = ModulesPage {
            installed: Vec::new(),
            facts: None,
            actions: Some(Box::new(asked.clone())),
            safe_by_closes: false,
            finder: None,
            fresh: None,
            grant: None,
            perm: Some(perm),
            discover: Some(DiscoverUi {
                machine: Box::new(pc),
                picker: Box::new(NoPicker),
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
        };
        Fx {
            base,
            id: id.into(),
            page,
            asked,
        }
    }

    fn home(&self) -> PathBuf {
        self.page.discover.as_ref().unwrap().home.clone()
    }

    fn view(&self) -> hideout_registry::permission::View {
        Registry::open_from_env(&self.home())
            .unwrap()
            .permission_view(&self.id)
            .unwrap()
    }

    /// The Found card is up, with exactly this app on it (a look, not a click).
    fn look(&mut self) {
        let d = self.page.discover.as_mut().unwrap();
        let ids: Vec<String> = self.page.installed.iter().map(|m| m.id.clone()).collect();
        d.state.scan(&*d.machine, &d.home, &ids, false);
        let shown: Vec<_> = d.state.shown().iter().map(|c| c.id.clone()).collect();
        let why = d.state.found.is_empty().then(|| {
            crate::discover::from_folder(&*d.machine, &d.home, &self.base.join("install")).err()
        });
        assert_eq!(
            shown,
            vec![self.id.clone()],
            "the Found card offers the app ({why:?})"
        );
    }

    /// **Add** on the Found card. Registers the app and opens the Allow dialog; grants nothing.
    fn add(&mut self, clicks: &mut Clicks) {
        clicks.click("hideout: Add on the Found card");
        let staging = self.base.join("staging");
        let id = {
            let d = self.page.discover.as_mut().unwrap();
            let home = d.home.clone();
            d.state
                .add_found(&*d.machine, &self.id, &home, &staging, NOW, &*d.set_aside)
                .expect("Add registers the app")
        };
        self.page.after_add(&id);
        // Registered, listed, dialog open, and still nothing allowed, on or started.
        assert!(self.page.installed.iter().any(|m| m.id == id && !m.enabled));
        assert!(self.view().granted.is_empty(), "Add grants nothing");
        assert!(self.page.perm.as_ref().unwrap().dialog.is_some());
        assert!(self.asked.0.borrow().is_empty(), "Add starts nothing");
    }

    /// The one **I understand** for the sensitive group: it ticks and confirms every sensitive
    /// item. Nothing counts before it.
    fn tick_sensitive(&mut self, clicks: &mut Clicks) {
        let dlg = self.page.perm.as_mut().unwrap().dialog.as_mut().unwrap();
        assert_eq!(
            dlg.view.group_ack,
            Some(false),
            "first run offers one I understand for the sensitive group"
        );
        for raw in SENSITIVE {
            assert!(
                !dlg.allowed().chosen.contains(&raw.to_string()),
                "{raw} counts before the I understand"
            );
        }
        clicks.click("dialog: I understand (the sensitive group)");
        dlg.set_group_ack(true);
    }

    /// **Allow**: records the shown list, then the page turns the app on. Returns how many
    /// items were recorded.
    fn allow(&mut self, clicks: &mut Clicks) -> usize {
        clicks.click("dialog: Allow");
        let perm = self.page.perm.as_mut().unwrap();
        let a = perm.dialog.as_ref().unwrap().allowed();
        let n = a.chosen.len();
        let done = perm.answer(PermAnswer::Allow(a)).expect("Allow records");
        assert_eq!(done.then, crate::permission_actions::Then::TurnOn);
        self.page.after_allow(done);
        // A hand-over runs on a worker; the page looks at it once per frame.
        self.page.settle_hand_over(true);
        n
    }

    /// No shortcut (so no Startup entry) appeared anywhere under the temp folder.
    fn assert_no_autostart_files(&self) {
        fn walk(p: &Path, out: &mut Vec<PathBuf>) {
            if let Ok(rd) = std::fs::read_dir(p) {
                for e in rd.flatten() {
                    let path = e.path();
                    if path.is_dir() {
                        walk(&path, out);
                    } else {
                        out.push(path);
                    }
                }
            }
        }
        let mut files = Vec::new();
        walk(&self.base, &mut files);
        assert!(
            !files
                .iter()
                .any(|f| f.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk"))),
            "a shortcut appeared: {files:?}"
        );
    }
}

/// The whole path, today's way: installer, open Hideout, Add, tick and confirm each sensitive
/// item, Allow.
fn run_first_run(fx: &mut Fx) -> Run {
    let mut c = Clicks::default();
    for s in installer_clicks(HUB_WXS) {
        c.click(s);
    }
    let installer = c.len();
    for s in launch_clicks(HUB_WXS) {
        c.click(s);
    }
    let launch = c.len() - installer;
    fx.look();
    let before_app = c.len();
    fx.add(&mut c);
    fx.tick_sensitive(&mut c);
    let allowed = fx.allow(&mut c);
    let app = c.len() - before_app;
    assert_eq!(
        fx.asked.0.borrow().as_slice(),
        [format!("turn-on {}", fx.id)],
        "Allow turns the app on, and that is the only thing asked of the supervisor"
    );
    assert!(fx.page.installed.iter().any(|m| m.id == fx.id && m.enabled));
    fx.assert_no_autostart_files();
    println!(
        "first run: {} allowed after {} clicks (installer {installer}, launch {launch}, in-app {app}): {:#?}",
        fx.id,
        c.len(),
        c.0
    );
    Run {
        clicks: c,
        installer,
        launch,
        app,
        allowed,
    }
}

// ---------------------------------------------------------------- the tests

#[test]
fn the_installer_sequence_is_read_as_data_and_starts_nothing_at_sign_in() {
    assert_eq!(installer_clicks(HUB_WXS).len(), BOUND_INSTALLER);
    assert_eq!(launch_clicks(HUB_WXS).len(), BOUND_LAUNCH);
    assert_installer_has_no_autostart(HUB_WXS);
    // A comment that names a Run value is not an installer entry.
    assert_eq!(strip_xml_comments("a<!-- Hideout.lnk -->b"), "ab");
}

/// The ratchet. Today: 3 installer + 1 Start menu + 1 Add + 4 x (tick + I understand) + 1
/// Allow = 14. A slice that lowers the path lowers the constants at the top of this file.
#[test]
fn first_run_with_a_generic_keyboard_app_costs_exactly_the_bound() {
    let mut fx = Fx::new("gizmo", "gizmo-keys", gizmo_manifest);
    let r = run_first_run(&mut fx);
    assert_eq!(r.allowed, SENSITIVE.len() + EVERYDAY, "all 21 recorded");
    assert!(fx.view().pending.is_empty());
    assert_eq!(r.installer + r.launch + r.app, r.clicks.len());
    assert_eq!(
        (r.installer, r.launch, r.app, r.clicks.len()),
        (BOUND_INSTALLER, BOUND_LAUNCH, BOUND_APP, BOUND_TOTAL),
        "the first-run click count changed: lower the BOUND_* constants if it dropped, \
         fix the regression if it grew"
    );
}

/// The same path for Foxglove's real manifest: the keyboard-sharing section is not on the
/// first-run dialog (FR2), so it costs nothing and shows no concept. The harness code names no product; only the file
/// it reads does.
#[test]
fn first_run_with_the_shipped_foxglove_manifest_costs_the_same() {
    let mut fx = Fx::new("foxglove", "foxglove", foxglove_manifest);
    let r = run_first_run(&mut fx);
    // 21 plus Foxglove's optional `facts.read:sensor.*` (Temperature readings) and its 3 scene/lights provides.
    assert_eq!(r.allowed, 25);
    assert_eq!(r.app, BOUND_APP);
    assert_eq!(r.clicks.len(), BOUND_TOTAL);
    assert!(fx.view().pending.is_empty());
}

#[test]
fn not_now_grants_and_starts_nothing() {
    let mut fx = Fx::new("notnow", "gizmo-keys", gizmo_manifest);
    let mut c = Clicks::default();
    fx.look();
    fx.add(&mut c);
    assert!(fx
        .page
        .perm
        .as_mut()
        .unwrap()
        .answer(PermAnswer::NotNow)
        .is_none());
    assert!(fx.view().granted.is_empty());
    assert!(fx.asked.0.borrow().is_empty());
    assert!(!fx.page.installed.iter().any(|m| m.enabled));
    assert!(fx.page.perm.as_ref().unwrap().needs_ok(&fx.id));
    fx.assert_no_autostart_files();
}

/// Allow with the sensitive items ticked but not understood, or never ticked, records only the
/// everyday ones: no sensitive item is granted without its own I understand.
#[test]
fn no_sensitive_item_is_granted_without_its_i_understand() {
    for ticked in [false, true] {
        let mut fx = Fx::new(&format!("sens{ticked}"), "gizmo-keys", gizmo_manifest);
        let mut c = Clicks::default();
        fx.look();
        fx.add(&mut c);
        if ticked {
            let dlg = fx.page.perm.as_mut().unwrap().dialog.as_mut().unwrap();
            for s in SENSITIVE {
                dlg.set_checked(s, true);
            }
        }
        let n = fx.allow(&mut c);
        assert_eq!(n, EVERYDAY);
        let v = fx.view();
        for s in SENSITIVE {
            assert!(!v.granted.iter().any(|g| g.raw == s), "{s} was granted");
        }
        assert_eq!(v.granted.len(), EVERYDAY);
    }
}

/// FR2: what the first-run dialog says and offers, for the generic fixture and for the shipped
/// manifest. No product name is behind it, the keyboard-sharing section stays out, and the
/// dialog still grants nothing on its own.
#[test]
fn the_first_run_dialog_shows_what_the_app_can_do_and_what_needs_ok() {
    use hideout_shell::permission_dialog::{needs_ok_heading, ALLOW_AND_START};
    for (tag, id, manifest, can, everyday) in [
        (
            "fr2-gizmo",
            "gizmo-keys",
            gizmo_manifest as fn(&Path) -> String,
            "Gizmo Keys can: use your keyboard and PC lights, talk to other devices from the \
             same maker, use any network, and read and write your files.",
            EVERYDAY,
        ),
        (
            "fr2-foxglove",
            "foxglove",
            foxglove_manifest as fn(&Path) -> String,
            "Foxglove can: use your keyboard and PC lights",
            // Plus the optional read of the PC sensors' readings and the three scene/lights
            // methods the app serves (lights.status, scene.status, scene.start).
            EVERYDAY + 4,
        ),
    ] {
        let mut fx = Fx::new(tag, id, manifest);
        let mut c = Clicks::default();
        fx.look();
        fx.add(&mut c);
        let d = fx.page.perm.as_ref().unwrap().dialog.as_ref().unwrap();
        assert!(
            d.keyboard.is_none(),
            "{id}: no keyboard-sharing section on first run"
        );
        assert!(d.view.starts, "{id}: Allow starts the app");
        assert_eq!(d.sensitive_count(), SENSITIVE.len(), "{id}");
        assert_eq!(d.everyday(), everyday, "{id}");
        assert!(
            !d.everyday_shown(),
            "{id}: the everyday items start collapsed"
        );
        assert_eq!(
            needs_ok_heading(d.sensitive_count()),
            "These need your OK (4)"
        );
        let line = d.capability_line().expect("the capability line");
        assert!(line.starts_with(can), "{id}: {line}");
        assert!(
            d.source_line().unwrap().starts_with("Not signed \u{b7} "),
            "{id}"
        );
        assert_eq!(
            d.allow_label(),
            format!("Allow {everyday}"),
            "{id}: sensitive items unticked"
        );
        let _ = ALLOW_AND_START;
        // Collapsed means still ticked: Allow alone records the 17 and no sensitive item.
        assert_eq!(d.count(), everyday, "{id}");
        assert!(
            fx.view().granted.is_empty(),
            "{id}: showing the dialog grants nothing"
        );
        let n = fx.allow(&mut c);
        assert_eq!(n, everyday, "{id}");
    }
}

/// Allow with the keyboard section gone leaves the keyboard unasked, so the app's Permissions
/// offer it later.
#[test]
fn leaving_the_keyboard_section_out_of_first_run_records_nothing_for_it() {
    let mut fx = Fx::new("fr2-kbd", "foxglove", foxglove_manifest);
    let mut c = Clicks::default();
    fx.look();
    fx.add(&mut c);
    fx.tick_sensitive(&mut c);
    fx.allow(&mut c);
    let reg = Registry::open_from_env(&fx.home()).unwrap();
    assert!(matches!(
        reg.keyboard_state("foxglove"),
        hideout_registry::keyboard::KeyboardState::NotAsked
    ));
}

/// FR4: after the user's Allow starts the app, the Done card says so from the app's own facts,
/// the button comes from the manifest or falls back to Open, and every later offer is a button
/// nobody pressed: showing the card changes no setting and starts nothing at sign-in.
#[test]
fn after_allow_the_done_card_is_live_and_no_offer_is_preselected() {
    use hideout_shell::done_card::{Offer, Press};
    use serde_json::json;
    let mut fx = Fx::new("fr4", "gizmo-keys", gizmo_manifest);
    assert!(fx.page.done_card().is_none(), "no card before an Allow");
    let _ = run_first_run(&mut fx);
    let id = fx.id.clone();
    // Cold: running, no keyboard facts yet.
    fx.page.facts = Some(Box::new(|k| match k {
        "module.gizmo-keys.state" => Some(json!("running")),
        "keyboard.connected" => Some(json!(false)),
        _ => None,
    }));
    let card = fx.page.done_card().expect("the Allow started the app");
    assert_eq!(card.status.head, "Gizmo Keys is running.");
    assert!(card.status.rest.starts_with("No keyboard found yet."));
    // No identify action is declared: the button is "Open <app>" only when the app has a page
    // (the shell's registry may not hold this test app), never one that goes nowhere.
    assert!(
        matches!(card.show.as_deref(), None | Some("Open Gizmo Keys")),
        "{:?}",
        card.show
    );
    // The keyboard arrives: the same card reads it from the facts.
    fx.page.facts = Some(Box::new(|k| match k {
        "module.gizmo-keys.state" => Some(json!("running")),
        "keyboard.connected" => Some(json!(true)),
        "keyboard.name" => Some(json!("Test Board")),
        "keyboard.layer_name" => Some(json!("Base")),
        "keyboard.left.battery" => Some(json!(82)),
        _ => None,
    }));
    let card = fx.page.done_card().unwrap();
    assert_eq!(
        card.status.rest,
        "Keyboard: Test Board \u{b7} Base layer \u{b7} battery 82 %"
    );
    // The offers exist, and none was run, ticked or recorded by being shown.
    assert!(card
        .offers
        .iter()
        .any(|o| o.offer == Offer::StartWithWindows));
    assert_eq!(
        fx.asked.0.borrow().as_slice(),
        [format!("turn-on {id}")],
        "the card asks the supervisor for nothing"
    );
    fx.assert_no_autostart_files();
    // Not now on each offer, then Hide: only the card's own state changes.
    for o in card
        .offers
        .iter()
        .map(|o| o.offer.clone())
        .collect::<Vec<_>>()
    {
        fx.page.on_done(Press::NotNow(o), &[]);
    }
    assert!(fx.page.done_card().unwrap().offers.is_empty());
    fx.page.on_done(Press::Hide, &[]);
    assert!(fx.page.done_card().is_none());
    assert_eq!(fx.asked.0.borrow().len(), 1);
    fx.assert_no_autostart_files();
}

/// Hideout already starts at sign-in (its fact says so): the offer is not made. Without the
/// fact it is made, as an unpressed button.
#[test]
fn the_start_with_windows_offer_follows_the_hubs_own_fact() {
    use hideout_shell::done_card::Offer;
    use serde_json::json;
    let mut fx = Fx::new("fr4-start", "gizmo-keys", gizmo_manifest);
    let _ = run_first_run(&mut fx);
    let has = |fx: &Fx| {
        fx.page
            .done_card()
            .unwrap()
            .offers
            .iter()
            .any(|o| o.offer == Offer::StartWithWindows)
    };
    // Not running yet (no state fact): no offers at all.
    assert!(!has(&fx));
    fx.page.facts = Some(Box::new(|k| match k {
        "module.gizmo-keys.state" => Some(json!("running")),
        _ => None,
    }));
    assert!(has(&fx));
    fx.page.facts = Some(Box::new(|k| match k {
        "module.gizmo-keys.state" => Some(json!("running")),
        "module.gizmo-keys.starts_at_sign_in" => Some(json!(true)),
        _ => None,
    }));
    assert!(!has(&fx));
}

// ---------------------------------------------------------------- FR5: the hand-over

use crate::handover::{Seen, Standalone};
use std::sync::{Arc, Mutex};

/// A standalone copy that is open, answers the request as told, and is gone after a yes.
struct Copy {
    slow: bool,
    open: Mutex<bool>,
    quits: bool,
    asked: Mutex<u32>,
    unsure: bool,
}

impl Copy {
    fn new(open: bool, quits: bool) -> Arc<Copy> {
        Arc::new(Copy {
            slow: false,
            open: Mutex::new(open),
            quits,
            asked: Mutex::new(0),
            unsure: false,
        })
    }
}

impl Standalone for Copy {
    fn seen(&self, _: &str) -> Seen {
        if self.unsure {
            Seen::Unsure
        } else if *self.open.lock().unwrap() {
            Seen::Standalone
        } else {
            Seen::No
        }
    }
    fn ask_to_quit(&self, _: &str) -> bool {
        *self.asked.lock().unwrap() += 1;
        if self.slow {
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
        if self.quits {
            *self.open.lock().unwrap() = false;
        }
        self.quits
    }
}

fn with_copy(fx: &mut Fx, c: &Arc<Copy>) {
    let p = fx.page.perm.take().unwrap();
    fx.page.perm = Some(p.with_standalone(c.clone()));
}

fn line_shown(fx: &Fx) -> bool {
    let d = fx.page.perm.as_ref().unwrap().dialog.as_ref().unwrap();
    d.handover_line().is_some()
}

/// No copy open: no line, and the path costs exactly the bound, nothing asked of anyone.
#[test]
fn no_standalone_copy_means_no_line_and_the_same_clicks() {
    let mut fx = Fx::new("fr5-none", "gizmo-keys", gizmo_manifest);
    let c = Copy::new(false, true);
    with_copy(&mut fx, &c);
    let mut clicks = Clicks::default();
    fx.look();
    fx.add(&mut clicks);
    assert!(!line_shown(&fx));
    fx.tick_sensitive(&mut clicks);
    fx.allow(&mut clicks);
    assert_eq!(*c.asked.lock().unwrap(), 0);
    assert_eq!(fx.asked.0.borrow().as_slice(), ["turn-on gizmo-keys"]);
    fx.assert_no_autostart_files();
}

/// A copy is open: the line shows, Allow closes it, then the app starts. No extra click.
#[test]
fn an_open_copy_is_closed_by_allow_and_the_app_then_starts() {
    let mut fx = Fx::new("fr5-quit", "gizmo-keys", gizmo_manifest);
    let c = Copy::new(true, true);
    with_copy(&mut fx, &c);
    let mut clicks = Clicks::default();
    fx.look();
    fx.add(&mut clicks);
    assert!(line_shown(&fx), "the dialog says the copy will be closed");
    fx.tick_sensitive(&mut clicks);
    let before = clicks.len();
    fx.allow(&mut clicks);
    assert_eq!(clicks.len() - before, 1, "Allow stays one click");
    assert_eq!(*c.asked.lock().unwrap(), 1);
    assert_eq!(fx.asked.0.borrow().as_slice(), ["turn-on gizmo-keys"]);
    assert!(fx.page.installed.iter().any(|m| m.enabled));
    fx.assert_no_autostart_files();
}

/// A copy that refuses (or does not go): it stays, nothing starts, a note with Start again
/// shows, and Start again tries once more; it then starts once the copy has gone.
#[test]
fn a_copy_that_stays_is_left_alone_and_start_again_retries() {
    let mut fx = Fx::new("fr5-stay", "gizmo-keys", gizmo_manifest);
    let c = Copy::new(true, false);
    with_copy(&mut fx, &c);
    let mut clicks = Clicks::default();
    fx.look();
    fx.add(&mut clicks);
    fx.tick_sensitive(&mut clicks);
    fx.allow(&mut clicks);
    assert!(*c.open.lock().unwrap(), "the copy is still open");
    assert!(fx.asked.0.borrow().is_empty(), "nothing started");
    assert!(!fx.page.installed.iter().any(|m| m.enabled));
    let note = fx
        .page
        .perm
        .as_ref()
        .unwrap()
        .handover_notes
        .first()
        .cloned()
        .unwrap();
    assert!(note.line().contains("Gizmo Keys"), "{}", note.line());
    fx.assert_no_autostart_files();
    // The user closed it from its tray, then pressed Start again.
    *c.open.lock().unwrap() = false;
    fx.page.perm.as_mut().unwrap().retry = Some(fx.id.clone());
    fx.page.start_again_pending();
    fx.page.settle_hand_over(true);
    assert_eq!(fx.asked.0.borrow().as_slice(), ["turn-on gizmo-keys"]);
    assert!(fx.page.perm.as_ref().unwrap().handover_notes.is_empty());
    fx.assert_no_autostart_files();
}

/// A copy opens after the dialog was drawn (so it said nothing about closing one): Allow does
/// not start the app beside it and does not close it unasked; the note shows instead.
#[test]
fn a_copy_that_opens_after_the_dialog_is_not_started_beside() {
    let mut fx = Fx::new("fr5-late", "gizmo-keys", gizmo_manifest);
    let c = Copy::new(false, true);
    with_copy(&mut fx, &c);
    let mut clicks = Clicks::default();
    fx.look();
    fx.add(&mut clicks);
    assert!(!line_shown(&fx), "no copy when the dialog opened");
    fx.tick_sensitive(&mut clicks);
    *c.open.lock().unwrap() = true;
    fx.allow(&mut clicks);
    assert_eq!(*c.asked.lock().unwrap(), 0, "nothing is closed unasked");
    assert!(fx.asked.0.borrow().is_empty(), "nothing started");
    assert!(!fx.page.installed.iter().any(|m| m.enabled));
    let note = fx
        .page
        .perm
        .as_ref()
        .unwrap()
        .handover_notes
        .first()
        .cloned();
    assert!(note.is_some_and(|n| n.line().contains("Gizmo Keys")));
    fx.assert_no_autostart_files();
}

/// Something is on the pipe that did not verify: no line, no request, the plain start.
#[test]
fn an_unverified_pipe_is_never_asked_and_never_called_a_copy() {
    let mut fx = Fx::new("fr5-unsure", "gizmo-keys", gizmo_manifest);
    let c = Arc::new(Copy {
        slow: false,
        open: Mutex::new(true),
        quits: true,
        asked: Mutex::new(0),
        unsure: true,
    });
    with_copy(&mut fx, &c);
    let mut clicks = Clicks::default();
    fx.look();
    fx.add(&mut clicks);
    assert!(!line_shown(&fx));
    fx.tick_sensitive(&mut clicks);
    fx.allow(&mut clicks);
    assert_eq!(*c.asked.lock().unwrap(), 0);
}

/// #1517: while safe mode holds the app, Allow only saves it as on. A copy that is open, then or
/// by the time of the Allow, is never asked to quit: no hand-over, no look for a late copy, and
/// no note with Start again.
#[test]
fn a_held_apps_own_copy_is_left_alone_by_allow() {
    // The copy was open when the dialog opened, or it opened after it.
    for open_first in [true, false] {
        let mut fx = Fx::new(&format!("held-{open_first}"), "gizmo-keys", gizmo_manifest);
        let c = Copy::new(open_first, true);
        with_copy(&mut fx, &c);
        fx.asked.2.set(true);
        let p = fx.page.perm.take().unwrap();
        fx.page.perm = Some(p.with_held(Arc::new(|_: &str| true)));
        let mut clicks = Clicks::default();
        fx.look();
        fx.add(&mut clicks);
        let d = fx.page.perm.as_ref().unwrap().dialog.as_ref().unwrap();
        assert!(!d.view.starts && !d.view.handover);
        assert_eq!(
            d.handover_line(),
            open_first.then(|| hideout_supervisor::words::held_copy_open("Gizmo Keys"))
        );
        fx.tick_sensitive(&mut clicks);
        *c.open.lock().unwrap() = true;
        fx.allow(&mut clicks);
        assert_eq!(
            *c.asked.lock().unwrap(),
            0,
            "the copy is never asked to quit"
        );
        assert!(*c.open.lock().unwrap());
        // Saved as on (the supervisor starts nothing while it holds the app).
        assert_eq!(fx.asked.0.borrow().as_slice(), ["turn-on gizmo-keys"]);
        assert!(fx.asked.1.borrow().is_empty(), "no hand-over began");
        let perm = fx.page.perm.as_ref().unwrap();
        assert!(perm.handover_notes.is_empty() && perm.retry.is_none());
        assert!(fx.page.installed.iter().any(|m| m.enabled));
        // Start again on a note from before the app was held closes nothing either.
        fx.page.perm.as_mut().unwrap().retry = Some(fx.id.clone());
        fx.page.start_again_pending();
        fx.page.settle_hand_over(true);
        assert_eq!(*c.asked.lock().unwrap(), 0);
        assert!(fx.asked.1.borrow().is_empty());
    }
}

/// The wait is on a worker: Allow returns at once, nothing starts until the copy has gone, and
/// the page shows it is closing meanwhile.
#[test]
fn the_wait_never_blocks_the_page() {
    let mut fx = Fx::new("fr5-slow", "gizmo-keys", gizmo_manifest);
    let c = Arc::new(Copy {
        slow: true,
        open: Mutex::new(true),
        quits: true,
        asked: Mutex::new(0),
        unsure: false,
    });
    with_copy(&mut fx, &c);
    let mut clicks = Clicks::default();
    fx.look();
    fx.add(&mut clicks);
    fx.tick_sensitive(&mut clicks);
    let perm = fx.page.perm.as_mut().unwrap();
    let a = perm.dialog.as_ref().unwrap().allowed();
    let done = perm.answer(PermAnswer::Allow(a)).unwrap();
    let t = std::time::Instant::now();
    fx.page.after_allow(done);
    assert!(
        t.elapsed() < std::time::Duration::from_millis(300),
        "Allow waited"
    );
    fx.page.settle_hand_over(false);
    assert!(
        fx.asked.0.borrow().is_empty(),
        "not started while the copy is closing"
    );
    fx.page.settle_hand_over(true);
    assert_eq!(fx.asked.0.borrow().as_slice(), ["turn-on gizmo-keys"]);
}

/// Allow with a promised hand-over, then only the hub's per-frame `background` (the Apps page
/// is never drawn): the hold ends and the app starts once, and a second frame does nothing.
#[test]
fn a_hand_over_settles_with_no_page_draw() {
    use hideout_shell::Page;
    let mut fx = Fx::new("fr5-bg-ok", "gizmo-keys", gizmo_manifest);
    let c = Copy::new(true, true);
    with_copy(&mut fx, &c);
    let mut clicks = Clicks::default();
    fx.look();
    fx.add(&mut clicks);
    fx.tick_sensitive(&mut clicks);
    let perm = fx.page.perm.as_mut().unwrap();
    let a = perm.dialog.as_ref().unwrap().allowed();
    let done = perm.answer(PermAnswer::Allow(a)).unwrap();
    fx.page.after_allow(done);
    assert_eq!(fx.asked.1.borrow().as_slice(), ["begin gizmo-keys"]);
    // The worker is done once the oldest handle answers; then only `background` runs.
    let t = std::time::Instant::now();
    while fx.asked.1.borrow().len() < 2 && t.elapsed() < std::time::Duration::from_secs(10) {
        fx.page.background();
        std::thread::yield_now();
    }
    assert_eq!(
        fx.asked.1.borrow().as_slice(),
        ["begin gizmo-keys", "end gizmo-keys true"]
    );
    assert_eq!(fx.asked.0.borrow().as_slice(), ["turn-on gizmo-keys"]);
    fx.page.background();
    fx.page.background();
    assert_eq!(fx.asked.0.borrow().len(), 1, "no double start");
    assert_eq!(fx.asked.1.borrow().len(), 2, "the hold ends once");
}

/// The copy stays: with no page draw the hold still ends as failed (the row is saved back as
/// off by `end_hand_over`), nothing starts, and the note is waiting for the page.
#[test]
fn a_failed_hand_over_ends_the_hold_with_no_page_draw() {
    use hideout_shell::Page;
    let mut fx = Fx::new("fr5-bg-fail", "gizmo-keys", gizmo_manifest);
    let c = Copy::new(true, false);
    with_copy(&mut fx, &c);
    let mut clicks = Clicks::default();
    fx.look();
    fx.add(&mut clicks);
    fx.tick_sensitive(&mut clicks);
    let perm = fx.page.perm.as_mut().unwrap();
    let a = perm.dialog.as_ref().unwrap().allowed();
    let done = perm.answer(PermAnswer::Allow(a)).unwrap();
    fx.page.after_allow(done);
    let t = std::time::Instant::now();
    while fx.asked.1.borrow().len() < 2 && t.elapsed() < std::time::Duration::from_secs(10) {
        fx.page.background();
        std::thread::yield_now();
    }
    assert_eq!(
        fx.asked.1.borrow().as_slice(),
        ["begin gizmo-keys", "end gizmo-keys false"]
    );
    assert!(fx.asked.0.borrow().is_empty(), "nothing started");
    assert!(!fx.page.installed.iter().any(|m| m.enabled));
    assert_eq!(fx.page.perm.as_ref().unwrap().handover_notes.len(), 1);
    fx.page.background();
    assert_eq!(fx.asked.1.borrow().len(), 2, "the hold ends once");
}

/// #1561: a Turn off while the copy is being closed (a command, or a card) wins: nothing starts,
/// the row stays off, and a copy that stayed leaves no "Start again" note. The row offers no Turn
/// on until the hand-over is done.
#[test]
fn a_turn_off_during_a_hand_over_starts_nothing() {
    use hideout_shell::modules_list::Does;
    for (tag, quits) in [("fr5-off-gone", true), ("fr5-off-stays", false)] {
        let mut fx = Fx::new(tag, "gizmo-keys", gizmo_manifest);
        let c = Copy::new(true, quits);
        with_copy(&mut fx, &c);
        let mut clicks = Clicks::default();
        fx.look();
        fx.add(&mut clicks);
        fx.tick_sensitive(&mut clicks);
        let perm = fx.page.perm.as_mut().unwrap();
        let a = perm.dialog.as_ref().unwrap().allowed();
        let done = perm.answer(PermAnswer::Allow(a)).unwrap();
        fx.page.after_allow(done);
        let turn_on = |fx: &mut Fx| {
            let (rows, _) = fx.page.rows();
            let row = rows.into_iter().find(|r| r.id == fx.id).unwrap();
            row.primary.is_some_and(|p| p.does == Does::TurnOn)
        };
        assert!(!turn_on(&mut fx), "{tag}: held");
        let actions = fx.page.actions.as_deref().unwrap();
        actions.turn_off(&fx.id).unwrap();
        fx.page.settle_hand_over(true);
        assert_eq!(
            fx.asked.1.borrow().as_slice(),
            [
                "begin gizmo-keys".to_string(),
                format!("end gizmo-keys {quits}")
            ]
        );
        assert!(fx.asked.0.borrow().is_empty(), "{tag}: nothing started");
        assert!(!fx.page.installed.iter().any(|m| m.enabled), "{tag}");
        let perm = fx.page.perm.as_ref().unwrap();
        assert!(perm.handover_notes.is_empty(), "{tag}");
        assert!(turn_on(&mut fx), "{tag}: offered again");
    }
}

// ---------------------------------------------------------------- #1703: held at start

use crate::handover::Quit;

/// A standalone copy with a set answer, which a test may change between steps.
struct Answer {
    seen: Mutex<Seen>,
    quit: Quit,
    admin: bool,
    asked: Mutex<u32>,
}

impl Answer {
    fn new(seen: Seen, quit: Quit, admin: bool) -> Arc<Answer> {
        Arc::new(Answer {
            seen: Mutex::new(seen),
            quit,
            admin,
            asked: Mutex::new(0),
        })
    }
}

impl Standalone for Answer {
    fn seen(&self, _: &str) -> Seen {
        *self.seen.lock().unwrap()
    }
    fn ask_to_quit(&self, id: &str) -> bool {
        self.ask(id) == Quit::Gone
    }
    fn ask(&self, _: &str) -> Quit {
        *self.asked.lock().unwrap() += 1;
        if self.quit == Quit::Gone {
            *self.seen.lock().unwrap() = Seen::No;
        }
        self.quit
    }
    fn cannot_close(&self, _: &str) -> bool {
        self.admin
    }
}

/// The notifications raised, as their XML, and the last one's press.
#[derive(Clone, Default)]
struct Toasts(Arc<Mutex<Vec<(String, hideout_shell::notify::OnClick)>>>);

/// An allowed Foxglove in a page whose window is `hidden`, beside the copy `c`.
fn beside(tag: &str, c: Arc<dyn Standalone>, hidden: bool) -> (Fx, Toasts) {
    let mut fx = Fx::new(tag, "foxglove", foxglove_manifest);
    let mut clicks = Clicks::default();
    fx.look();
    fx.add(&mut clicks);
    fx.page.perm.as_mut().unwrap().dialog = None;
    let toasts = Toasts::default();
    let raised = toasts.clone();
    let p = fx.page.perm.take().unwrap();
    fx.page.perm = Some(p.with_standalone(c).with_stay_toast(
        Box::new(move || hidden),
        Box::new(move |title, body, buttons, arg, press| {
            let xml = hideout_shell::notify::toast_xml(&title, &body, &buttons, &arg);
            raised.0.lock().unwrap().push((xml, press));
        }),
    ));
    (fx, toasts)
}

/// The startup pass held the app; the page's first frame and the worker's end.
fn first_frame(fx: &mut Fx) {
    use hideout_shell::Page;
    fx.asked.4.borrow_mut().push(fx.id.clone());
    fx.page.background();
    fx.page.settle_hand_over(true);
}

#[test]
fn a_held_app_starts_once_its_copy_has_gone() {
    use hideout_shell::Page;
    let c = Answer::new(Seen::Standalone, Quit::Gone, false);
    let (mut fx, toasts) = beside("start-gone", c.clone(), true);
    let started = Arc::new(Mutex::new(Vec::new()));
    *fx.asked.5.borrow_mut() = Some(started.clone());
    first_frame(&mut fx);
    fx.page.background();
    assert_eq!(*c.asked.lock().unwrap(), 1);
    assert_eq!(started.lock().unwrap().as_slice(), ["foxglove"]);
    // The startup pass began the hold; the page only ends it.
    assert_eq!(fx.asked.1.borrow().as_slice(), ["end foxglove true"]);
    assert!(fx.asked.0.borrow().is_empty(), "no second start");
    assert!(fx.page.installed.iter().any(|m| m.enabled));
    assert_eq!(fx.page.done.module(), None, "no Done card: nobody pressed");
    assert!(toasts.0.lock().unwrap().is_empty());
    fx.assert_no_autostart_files();
}

#[test]
fn a_held_app_whose_copy_stays_is_not_started_and_says_so() {
    const LINE: &str = "Foxglove is still open on its own. Quit it from its tray icon, then press \
                        Start again.";
    const ADMIN: &str = "Foxglove is still open on its own. Hideout can't close it while running \
                         as administrator. Quit it from its tray icon, then press Start again.";
    for (tag, seen, quit, admin, asked) in [
        ("refused", Seen::Standalone, Quit::Refused, false, 1),
        ("late", Seen::Standalone, Quit::TimedOut, false, 1),
        ("unsure", Seen::Unsure, Quit::Gone, false, 0),
        ("admin", Seen::Standalone, Quit::Refused, true, 1),
    ] {
        let c = Answer::new(seen, quit, admin);
        let (mut fx, toasts) = beside(&format!("start-{tag}"), c.clone(), true);
        let started = Arc::new(Mutex::new(Vec::new()));
        *fx.asked.5.borrow_mut() = Some(started.clone());
        first_frame(&mut fx);
        assert_eq!(*c.asked.lock().unwrap(), asked, "{tag}");
        assert!(started.lock().unwrap().is_empty(), "{tag}: nothing started");
        assert!(fx.asked.0.borrow().is_empty(), "{tag}: nothing started");
        assert_eq!(fx.asked.1.borrow().as_slice(), ["end foxglove false"]);
        let line = if admin { ADMIN } else { LINE };
        let notes = &fx.page.perm.as_ref().unwrap().handover_notes;
        assert_eq!(notes.len(), 1, "{tag}");
        assert_eq!(notes[0].line(), line, "{tag}");
        let raised = toasts.0.lock().unwrap().clone();
        assert_eq!(raised.len(), 1, "{tag}");
        let (xml, press) = &raised[0];
        assert!(xml.contains("<text>Foxglove</text>"), "{xml}");
        assert!(xml.contains(&line.replace('\'', "&apos;")), "{xml}");
        assert!(xml.contains("content=\"Start again\""), "{xml}");
        // Its button does what the note's does, once the copy has been quit by hand.
        *c.seen.lock().unwrap() = Seen::No;
        press("start-again:foxglove");
        press("start-again:foxglove");
        fx.page.start_again_pending();
        fx.page.settle_hand_over(true);
        fx.page.start_again_pending();
        fx.page.settle_hand_over(true);
        assert_eq!(started.lock().unwrap().as_slice(), ["foxglove"], "{tag}");
        assert!(fx.page.perm.as_ref().unwrap().handover_notes.is_empty());
        fx.assert_no_autostart_files();
    }
}

#[test]
fn a_shown_window_gets_the_note_and_no_notification() {
    let c = Answer::new(Seen::Standalone, Quit::Refused, false);
    let (mut fx, toasts) = beside("start-shown", c, false);
    first_frame(&mut fx);
    assert_eq!(fx.page.perm.as_ref().unwrap().handover_notes.len(), 1);
    assert!(toasts.0.lock().unwrap().is_empty());
}

#[test]
fn a_held_app_turned_off_meanwhile_starts_nothing_and_says_nothing() {
    for (tag, quit) in [("off-gone", Quit::Gone), ("off-stays", Quit::Refused)] {
        let c = Answer::new(Seen::Standalone, quit, false);
        let (mut fx, toasts) = beside(&format!("start-{tag}"), c, true);
        fx.asked.3.set(true);
        first_frame(&mut fx);
        assert!(fx.asked.0.borrow().is_empty(), "{tag}: nothing started");
        assert!(!fx.page.installed.iter().any(|m| m.enabled), "{tag}");
        assert!(fx.page.perm.as_ref().unwrap().handover_notes.is_empty());
        assert!(toasts.0.lock().unwrap().is_empty(), "{tag}");
    }
}

/// A plain Turn on of an allowed app beside an open copy is a hand-over, not a bare start.
#[test]
fn a_plain_turn_on_beside_a_copy_hands_over() {
    use hideout_shell::modules_list::{Click, Does};
    for (tag, seen, quit, asked, starts) in [
        ("closed", Seen::No, Quit::Gone, 0, true),
        ("gone", Seen::Standalone, Quit::Gone, 1, true),
        ("stays", Seen::Standalone, Quit::Refused, 1, false),
        ("unsure", Seen::Unsure, Quit::Gone, 0, false),
    ] {
        let c = Answer::new(Seen::No, quit, false);
        let (mut fx, _) = beside(&format!("on-{tag}"), c.clone(), false);
        let mut clicks = Clicks::default();
        fx.page
            .perm
            .as_mut()
            .unwrap()
            .open("foxglove", crate::permission_actions::Opener::TurnOn);
        fx.tick_sensitive(&mut clicks);
        fx.allow(&mut clicks);
        fx.page.set_enabled("foxglove", false);
        fx.page.done.hide();
        fx.asked.0.borrow_mut().clear();
        fx.asked.1.borrow_mut().clear();
        *c.seen.lock().unwrap() = seen;
        fx.page
            .on_click(Click::Primary("foxglove".into(), Does::TurnOn));
        fx.page.settle_hand_over(true);
        assert_eq!(*c.asked.lock().unwrap(), asked, "{tag}");
        let began = fx.asked.1.borrow().iter().any(|l| l == "begin foxglove");
        assert_eq!(began, seen != Seen::No, "{tag}");
        let on = fx.asked.0.borrow().iter().any(|l| l == "turn-on foxglove");
        assert_eq!(on, starts, "{tag}");
        let notes = fx.page.perm.as_ref().unwrap().handover_notes.len();
        assert_eq!(notes, usize::from(!starts), "{tag}");
    }
}
