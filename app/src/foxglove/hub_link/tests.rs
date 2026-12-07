//! The module link against the hub's own router, in process: no pipe, no window, no keyboard.

use std::time::Instant;

use hideout_contract::capability::{Holder, Source};
use hideout_contract::module::{Context, Module};
use hideout_router::{ConnId, ModuleEntry, Origin, Out, Router, Settings};

use super::*;

mod lab_health;
mod lighting;

const TOKEN: &str = "tok-secret-7";

fn launch() -> Launch {
    Launch {
        pipe: r"\\.\pipe\hideout-test".into(),
        token: TOKEN.into(),
        instance: "i-1".into(),
        hub_pid: 4242,
    }
}

fn args(a: &[&str]) -> Vec<OsString> {
    a.iter().map(OsString::from).collect()
}

fn env_with(pairs: &[(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
    let pairs: Vec<_> = pairs.to_vec();
    move |k| {
        pairs
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v.to_string())
    }
}

const GOOD_ENV: &[(&str, &str)] = &[
    ("HIDEOUT_PIPE", r"\\.\pipe\hideout-me"),
    ("HIDEOUT_TOKEN", "t"),
    ("HIDEOUT_INSTANCE", "i"),
    ("HIDEOUT_HUB_PID", "17"),
];

// ---- start-up: the flag and the environment ----

#[test]
fn without_the_flag_the_app_is_standalone_and_the_environment_is_not_read() {
    for a in [args(&["foxglove.exe"]), args(&["foxglove.exe", "--tray"])] {
        assert_eq!(parse_launch(a, env_with(GOOD_ENV)), Ok(None));
    }
    // The flag counts only as an argument after the program name.
    assert_eq!(
        parse_launch(args(&["--module"]), env_with(GOOD_ENV)),
        Ok(None)
    );
    assert_eq!(
        parse_launch(args(&["foxglove.exe", "--module-x"]), env_with(GOOD_ENV)),
        Ok(None)
    );
}

#[test]
fn the_flag_with_the_hub_values_is_module_mode() {
    let l = parse_launch(args(&["foxglove.exe", "--module"]), env_with(GOOD_ENV))
        .unwrap()
        .unwrap();
    assert_eq!(l.pipe, r"\\.\pipe\hideout-me");
    assert_eq!((l.instance.as_str(), l.hub_pid), ("i", 17));
    assert!(
        !format!("{l:?}").contains("\"t\"") && format!("{l:?}").contains("redacted"),
        "the token is not printed"
    );
}

#[test]
fn the_flag_without_the_hub_values_refuses_and_names_what_is_missing() {
    for missing in 0..GOOD_ENV.len() {
        let mut env: Vec<_> = GOOD_ENV.to_vec();
        let (name, _) = env.remove(missing);
        let e = parse_launch(args(&["foxglove.exe", "--module"]), env_with(&env)).unwrap_err();
        assert!(e.contains(name), "{e}");
        assert!(e.contains("Nothing was started"), "{e}");
        assert!(!e.contains("hideout-me"), "no value is echoed: {e}");
    }
    // Empty is missing.
    let env = [("HIDEOUT_PIPE", ""), ("HIDEOUT_TOKEN", "t")];
    assert!(parse_launch(args(&["x", "--module"]), env_with(&env)).is_err());
}

#[test]
fn a_launch_naming_the_users_own_pipe_or_a_bad_pid_is_refused() {
    // The foxglove-<user> alias is the hub's to serve; the module never opens it.
    for pipe in [
        r"\\.\pipe\foxglove-me",
        r"\\evil\pipe\hideout-me",
        "hideout-me",
    ] {
        let env = [
            ("HIDEOUT_PIPE", pipe),
            ("HIDEOUT_TOKEN", "t"),
            ("HIDEOUT_INSTANCE", "i"),
            ("HIDEOUT_HUB_PID", "17"),
        ];
        let e = parse_launch(args(&["x", "--module"]), env_with(&env)).unwrap_err();
        assert!(e.contains("router pipe"), "{e}");
    }
    for pid in ["0", "abc", "-1", ""] {
        let env = [
            ("HIDEOUT_PIPE", r"\\.\pipe\hideout-me"),
            ("HIDEOUT_TOKEN", "t"),
            ("HIDEOUT_INSTANCE", "i"),
            ("HIDEOUT_HUB_PID", pid),
        ];
        assert!(
            parse_launch(args(&["x", "--module"]), env_with(&env)).is_err(),
            "{pid}"
        );
    }
}

#[test]
fn module_mode_starts_quiet_and_standalone_is_unchanged() {
    use crate::foxglove::settings_open::tray_start_in;
    assert!(tray_start_in(["foxglove.exe", "--module"]));
    assert!(tray_start_in(["foxglove.exe", "--tray"]));
    assert!(!tray_start_in(["foxglove.exe"]));
    assert!(
        !tray_start_in(["--module"]),
        "the program name is not an argument"
    );
    // This test process is not the hub's module.
    assert!(!module_mode());
}

// ---- the manifest ----

#[test]
fn the_embedded_manifest_is_a_valid_adopted_module() {
    let exe = r"C:\Program Files\Foxglove\foxglove.exe";
    let m = Module::parse(&manifest(exe), &Context::default()).expect("manifest");
    assert_eq!(m.id, ID);
    assert_eq!(m.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(m.run, Some(vec![exe.to_string(), FLAG.to_string()]));
    let text = manifest(exe);
    assert!(text.contains("kind = \"adopted\""));
    assert!(text.contains(GRANT) && text.contains("facts:keyboard.*"));
    // The facts and the served methods, nothing else: no device, no `facts.write:*`.
    assert!(!text.contains("hid.raw") && !text.contains("facts.write:*"));
    assert!(!text.contains("facts.write:device"));
}

#[test]
fn the_manifest_declares_identify_with_its_hint() {
    let m = Module::parse(&manifest(r"C:\x\foxglove.exe"), &Context::default()).unwrap();
    let a = m
        .actions
        .iter()
        .find(|a| a.decl.id == IDENTIFY)
        .expect("identify");
    assert_eq!(a.decl.name, "Identify");
    assert_eq!(
        a.hint.as_deref(),
        Some("Press a layer key to see the layer overlay.")
    );
    assert_eq!(m.actions.len(), 1);
}

#[test]
fn identify_shows_the_layer_overlay_and_nothing_else_is_an_action() {
    use hideout_contract::messages::{ActionInvoke, ActionSource};
    let counting = std::sync::Arc::new(Counting::default());
    let invoke = |id: &str| ActionInvoke {
        action: id.into(),
        source: ActionSource::Panel,
    };
    let mut hub = Hub {
        devices: Some(counting.clone()),
        ..Hub::default()
    };
    // Not live: refused, the app is never asked.
    assert!(hub.action(invoke(IDENTIFY)).is_err());
    hub.live = true;
    assert!(hub.action(invoke("nope")).is_err());
    assert!(counting.seen.lock().unwrap().is_empty());
    assert_eq!(hub.action(invoke(IDENTIFY)).unwrap(), json!({}));
    assert_eq!(
        *counting.seen.lock().unwrap(),
        vec![("overlay.set_shown".to_string(), json!({"on": true}))]
    );
}

#[test]
fn the_module_serves_the_plugin_apis_real_version_in_code_and_manifest() {
    // A client built for the SDK's version (1.17) must not get code 7 from this module's hub.
    assert_eq!(API, foxglove_plugin_api::API_VERSION.to_string());
    let m = Module::parse(&manifest(r"C:\x\foxglove.exe"), &Context::default()).unwrap();
    assert_eq!(m.api.get("foxglove").map(String::as_str), Some(API));
}

// ---- the link against the hub's router ----

struct Rig {
    router: Router,
    conn: ConnId,
    link: Link<Vec<u8>>,
    now: Instant,
    /// The panels the hub accepted from the last `ui.register`.
    panels: Vec<Value>,
    /// Every `ui.patch` the hub got, in order.
    patches: Vec<Value>,
}

fn adopted_entry(granted: &[&str]) -> ModuleEntry {
    ModuleEntry {
        id: ID.into(),
        name: "Foxglove".into(),
        holder: Holder::ThirdParty(Source::Sideload),
        granted: granted.iter().map(|s| s.to_string()).collect(),
        catalog_provide: None,
        channel_risk: Default::default(),
        activate_on_call: false,
        panels: None,
        settings_dir: String::new(),
        data_dir: String::new(),
        registered_version: Some(env!("CARGO_PKG_VERSION").into()),
    }
}

impl Rig {
    /// The user granted `granted` and every served method (`provide:`).
    fn new(granted: &[&str]) -> Rig {
        let mut all: Vec<String> = granted.iter().map(|s| s.to_string()).collect();
        all.extend(SERVED.iter().map(|m| format!("provide:{m}")));
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        Rig::with(&all, TOKEN)
    }

    /// The hub holds `hub_token` for the module; the link says `TOKEN`.
    fn with(granted: &[&str], hub_token: &str) -> Rig {
        Rig::approving(granted, hub_token, Box::new(|_, a| a.to_vec()))
    }

    /// [`Rig::with`], with `approve` deciding what an outside tool gets.
    fn approving(granted: &[&str], hub_token: &str, approve: hideout_router::Approver) -> Rig {
        let mut router = Router::new(Settings::default(), approve);
        router.add_module(adopted_entry(granted));
        let m = Module::parse(&manifest(r"C:\x\foxglove.exe"), &Context::default()).unwrap();
        router.apply_manifest(&m);
        router.set_token(ID, hub_token);
        let conn = router.connect(Origin::Pipe);
        Rig {
            router,
            conn,
            link: Link::new(Vec::new(), launch()),
            now: Instant::now(),
            panels: Vec::new(),
            patches: Vec::new(),
        }
    }

    /// Runs the module's output through the router and the router's replies back, until quiet.
    /// Returns the steps the link reported.
    fn pump(&mut self) -> Vec<Step> {
        let mut steps = Vec::new();
        loop {
            let sent = std::mem::take(self.link.writer_mut());
            if sent.is_empty() {
                return steps;
            }
            for line in String::from_utf8(sent).unwrap().lines() {
                let out = self.router.receive(self.conn, line, self.now);
                for o in out {
                    match o {
                        Out::Send(c, v) if c == self.conn => {
                            steps.push(self.link.line(&v.to_string()).unwrap());
                        }
                        Out::Panels { panels, .. } => {
                            self.panels = panels.as_array().cloned().unwrap_or_default();
                        }
                        Out::Patch { params, .. } => self.patches.push(params),
                        _ => {}
                    }
                }
            }
        }
    }

    /// The handshake and the snapshot of `facts`, as the runner does it.
    fn connect(&mut self, facts: &foxglove_devices::facts::Facts) -> Vec<Step> {
        self.link.start().unwrap();
        let steps = self.pump();
        if steps.contains(&Step::Ready) {
            self.link.snapshot(facts.list(FACTS)).unwrap();
            self.link
                .refresh_panels(&facts.list(FACTS), STOPPED_NONE)
                .unwrap();
            self.pump();
        }
        steps
    }

    fn fact(&self, key: &str) -> Option<Value> {
        self.router.fact(key).cloned()
    }
}

const STOPPED_NONE: super::super::hub_panels::Stopped = super::super::hub_panels::Stopped {
    keyboard: false,
    lights: false,
    screens: false,
};

fn keyboard() -> foxglove_devices::facts::Facts {
    let facts = foxglove_devices::facts::Facts::default();
    facts.set("keyboard.connected", Fact::Bool(true));
    super::super::keyboard_facts::layers(&facts, &[0], &[Some("QWERTY".into())]);
    facts
}

#[test]
fn registers_and_the_hub_sees_the_keyboard_facts_including_game_mode() {
    let facts = keyboard();
    let mut rig = Rig::new(&[GRANT]);
    let steps = rig.connect(&facts);
    assert!(steps.contains(&Step::Ready), "{steps:?}");
    assert!(rig.link.live());
    assert_eq!(rig.fact("keyboard.connected"), Some(json!(true)));
    assert_eq!(rig.fact("keyboard.layer"), Some(json!(0)));
    assert_eq!(rig.fact("keyboard.game_mode"), Some(json!(false)));
    // The ready notification went out after the registration (the handshake order of §7.5).
    assert!(
        rig.link.take_log().is_empty(),
        "a clean registration says nothing"
    );
}

#[test]
fn facts_follow_a_layer_change_and_a_disconnect() {
    let facts = keyboard();
    let changes = facts.subscribe(FACTS);
    let mut rig = Rig::new(&[GRANT]);
    rig.connect(&facts);
    let names: Vec<Option<String>> = ["QWERTY", "NUMBER", "SYMBOL", "GAME"]
        .iter()
        .map(|n| Some(n.to_string()))
        .collect();
    super::super::keyboard_facts::layers(&facts, &[0, 3], &names);
    for c in changes.try_iter() {
        rig.link.change(&c).unwrap();
    }
    rig.pump();
    assert_eq!(rig.fact("keyboard.layer"), Some(json!(3)));
    assert_eq!(rig.fact("keyboard.game_mode"), Some(json!(true)));
    // The keyboard goes: the layer facts are removed, connection stays and says false.
    facts.remove_prefix("keyboard.", &["keyboard.connected"]);
    facts.set("keyboard.connected", Fact::Bool(false));
    for c in changes.try_iter() {
        rig.link.change(&c).unwrap();
    }
    rig.pump();
    assert_eq!(rig.fact("keyboard.layer"), None);
    assert_eq!(rig.fact("keyboard.game_mode"), None);
    assert_eq!(rig.fact("keyboard.connected"), Some(json!(false)));
}

#[test]
fn bytes_travel_as_base64_and_only_changes_are_sent() {
    let facts = keyboard();
    let mut rig = Rig::new(&[GRANT]);
    rig.connect(&facts);
    assert_eq!(
        rig.fact("keyboard.layers"),
        Some(json!({"base64": "AA=="})),
        "layers [0] as base64"
    );
    // Facts::set drops a repeat, so the subscription never offers the link a duplicate.
    let changes = facts.subscribe(FACTS);
    facts.set("keyboard.layer", Fact::Int(0));
    assert_eq!(changes.try_iter().count(), 0);
}

#[test]
fn nothing_but_keyboard_facts_leaves_the_app() {
    let mut rig = Rig::new(&[GRANT]);
    rig.connect(&foxglove_devices::facts::Facts::default());
    for key in [
        "device.k.battery",
        "gpu.reserved",
        "module.foxglove.state",
        "hub.x",
        "keyboardx",
    ] {
        rig.link
            .change(&Change {
                key: key.into(),
                value: Some(Fact::Int(1)),
            })
            .unwrap();
    }
    assert!(rig.link.writer_mut().is_empty(), "nothing was written");
}

#[test]
fn without_the_grant_the_module_registers_but_publishes_nothing_and_says_so_once() {
    let facts = keyboard();
    let mut rig = Rig::new(&[]);
    let steps = rig.connect(&facts);
    assert!(steps.contains(&Step::Ready));
    assert!(!rig.link.live());
    rig.link
        .change(&Change {
            key: "keyboard.layer".into(),
            value: Some(Fact::Int(5)),
        })
        .unwrap();
    assert!(rig.link.writer_mut().is_empty());
    let log = rig.link.take_log();
    assert_eq!(log.len(), 1, "{log:?}");
    assert!(log[0].contains(GRANT));
}

#[test]
fn a_denied_fact_stops_publishing_without_a_retry() {
    let mut rig = Rig::new(&[GRANT]);
    rig.connect(&keyboard());
    rig.link
        .change(&Change {
            key: "keyboard.layer".into(),
            value: Some(Fact::Int(2)),
        })
        .unwrap();
    // The hub answers the next facts.set with 5 (a grant withdrawn).
    let id = *rig
        .link
        .session
        .pending()
        .keys()
        .next()
        .expect("a call waits");
    let denied = json!({"jsonrpc":"2.0","id":id,"error":{"code":5,"message":"denied","data":{"reason":"not allowed"}}});
    rig.link.line(&denied.to_string()).unwrap();
    assert!(!rig.link.live());
    rig.link.writer_mut().clear();
    rig.link
        .change(&Change {
            key: "keyboard.layer".into(),
            value: Some(Fact::Int(3)),
        })
        .unwrap();
    assert!(rig.link.writer_mut().is_empty(), "no retry");
    assert_eq!(rig.link.take_log().len(), 1);
}

#[test]
fn a_bad_token_is_refused_and_the_module_ends() {
    let mut rig = Rig::with(&[GRANT], "another-token");
    rig.link.start().unwrap();
    let steps = rig.pump();
    match steps.as_slice() {
        [Step::Refused(why)] => {
            assert!(why.contains("refused"), "{why}");
            assert!(!why.contains(TOKEN), "the token is never logged");
        }
        other => panic!("{other:?}"),
    }
    assert!(!rig.link.live());
}

#[test]
fn another_owner_of_the_facts_is_logged_and_the_grant_still_decides() {
    // Another adopted module also declares `keyboard.*`: neither gets the area, so the
    // registration is refused for it (#1150).
    let mut rig = Rig::new(&[GRANT]);
    let mut other = adopted_entry(&[GRANT]);
    other.id = "example.keys".into();
    rig.router.add_module(other);
    let text = "id = \"example.keys\"
name = \"Keys\"
version = \"0.1.0\"
kind = \"adopted\"
family = \"arete\"
hub = \"1.0\"
run = [\"C:/x/k.exe\"]
provides = [\"facts:keyboard.*\"]
";
    let m = Module::parse(text, &Context::default()).unwrap();
    rig.router.apply_manifest(&m);
    rig.router.set_token("example.keys", "k");
    let c = rig.router.connect(Origin::Pipe);
    let init = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
        "id":"example.keys","version":env!("CARGO_PKG_VERSION"),"instance":"i","token":"k","hub":"1.0","api":{}}});
    rig.router.receive(c, &init.to_string(), rig.now);
    let reg = json!({"jsonrpc":"2.0","id":1,"method":"module.register","params":{"facts":["keyboard.*"]}});
    rig.router.receive(c, &reg.to_string(), rig.now);
    rig.connect(&keyboard());
    let log = rig.link.take_log();
    assert_eq!(log.len(), 1, "{log:?}");
    assert!(log[0].contains("keyboard.*") && log[0].contains("permission.provider"));
}

#[test]
fn the_hub_can_drain_and_exit_the_module() {
    let mut rig = Rig::new(&[GRANT]);
    rig.connect(&keyboard());
    let drain =
        json!({"jsonrpc":"2.0","id":99,"method":"module.drain","params":{"reason":"update"}});
    assert_eq!(rig.link.line(&drain.to_string()).unwrap(), Step::Nothing);
    let out: Value = serde_json::from_slice(rig.link.writer_mut()).unwrap();
    assert_eq!(out["result"], json!({"state": "done"}));
    let exit = json!({"jsonrpc":"2.0","method":"module.exit","params":{"reason":"disable"}});
    assert_eq!(rig.link.line(&exit.to_string()).unwrap(), Step::Exit);
}

// ---- no tray, no pipe: the wiring is in the places that make them ----

#[test]
fn module_mode_makes_no_tray_and_serves_no_pipe() {
    let host = include_str!("../../platform/eframe_host.rs");
    let at = |s: &str| host.find(s).unwrap_or_else(|| panic!("{s}"));
    assert!(
        at("hub_link::module_mode()") < at("create_tray_icon("),
        "the tray is made only after the module-mode check"
    );
    assert!(
        at("hub_link::module_mode()") < at("taskbar::watch("),
        "the taskbar watch too"
    );
    let api = include_str!("../api.rs");
    assert!(
        api.find("hub_link::module_mode()").unwrap() < api.find("pipe::listen(").unwrap(),
        "the foxglove-<user> pipe is claimed only outside module mode"
    );
    // The self-restarts that would start a plain copy.
    assert!(include_str!("../identity.rs").contains("hub_link::module_mode()"));
    // The GPU reset and the updater take the planned exit in module mode instead (#1143 P7).
    for src in [
        include_str!("../gpu_reset.rs"),
        include_str!("../update.rs"),
    ] {
        assert!(src.contains("hub_link::module_mode()"));
        assert!(src.contains("hub_link::planned_exit("));
    }
}

#[test]
fn a_module_tray_is_empty_and_stays_empty() {
    let mut tray = crate::tray::Tray::none();
    tray.update();
    assert!(!tray.has_icon());
}

#[cfg(windows)]
#[test]
fn the_backoff_is_bounded_and_inside_the_grace_period() {
    use super::runner::delay;
    let steps: Vec<_> = (0..8).map(|a| delay(a).as_millis()).collect();
    assert_eq!(steps, [500, 1000, 2000, 4000, 8000, 8000, 8000, 8000]);
    assert!(
        delay(1_000).as_secs() <= 8,
        "no overflow, no unbounded wait"
    );
    assert_eq!(GRACE.as_secs(), 30, "contract §7.9");
}

// ---- reconnect trust, grace, queue and reader cleanup (the review's M1, M2, L1, L2) ----

#[cfg(windows)]
mod reconnect {
    use std::io::{BufRead, Write};
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::time::Duration;

    use foxglove_plugin::channel::{connect_router, unique_pipe_name, ServerPipe};
    use foxglove_plugin::owner::Probe;
    use hideout_acl::Peer;

    use super::super::runner::{self, Ended, Msg, READERS, READER_GONE};
    use super::super::{pick, Grace, HubId, Pending, Pick};
    use super::*;

    const HUB_EXE: &str = r"C:\Program Files\Hideout\hideout.exe";

    fn hub() -> HubId {
        HubId {
            pid: 100,
            path: Some(PathBuf::from(HUB_EXE)),
        }
    }

    fn medium() -> std::io::Result<Peer> {
        Ok(Peer {
            integrity: hideout_acl::MEDIUM_RID,
            app_container: None,
        })
    }

    fn verified(pid: u32, image: &str) -> Probe {
        Probe::Verified {
            pid,
            image: PathBuf::from(image),
        }
    }

    #[test]
    fn while_the_original_hub_lives_only_its_pid_is_allowed_and_the_probe_is_never_asked() {
        let alive = |pid| (pid == 100).then(|| PathBuf::from(HUB_EXE));
        let picked = pick(
            &hub(),
            || panic!("no name-only downgrade"),
            alive,
            |_| panic!("not asked"),
        );
        assert_eq!(picked, Pick::Connect(100));
        // Pid 100 reused by another program: that is not the hub, so the new-hub rules apply.
        let reused = |pid| (pid == 100).then(|| PathBuf::from(r"C:\x\other.exe"));
        let picked = pick(&hub(), || Probe::Free, reused, |_| medium());
        assert!(matches!(picked, Pick::Wait(_)), "{picked:?}");
    }

    #[test]
    fn an_impostor_with_the_right_name_but_another_path_is_refused() {
        let gone = |_| None;
        let a = pick(
            &hub(),
            || verified(666, r"C:\Users\x\AppData\hideout.exe"),
            gone,
            |_| medium(),
        );
        assert!(matches!(a, Pick::Refuse(_)), "{a:?}");
        let b = pick(
            &hub(),
            || Probe::Foreign {
                pid: Some(7),
                why: "pid 7 runs another.exe".into(),
            },
            gone,
            |_| medium(),
        );
        assert!(matches!(b, Pick::Refuse(_)), "{b:?}");
        // The right path but low integrity, in an AppContainer, or unreadable: refused.
        for p in [
            Ok(Peer {
                integrity: 0x1000,
                app_container: None,
            }),
            Ok(Peer {
                integrity: hideout_acl::MEDIUM_RID,
                app_container: Some("S-1-15-2-1".into()),
            }),
            Err(std::io::Error::other("no")),
        ] {
            let c = std::cell::RefCell::new(Some(p));
            let got = pick(
                &hub(),
                || verified(300, HUB_EXE),
                gone,
                |_| c.borrow_mut().take().unwrap(),
            );
            assert!(matches!(got, Pick::Refuse(_)), "{got:?}");
        }
    }

    #[test]
    fn the_original_hub_gone_and_a_new_hub_at_the_recorded_path_is_accepted() {
        let gone = |_| None;
        // Case differences in a Windows path are not a different file.
        let got = pick(
            &hub(),
            || verified(300, &HUB_EXE.to_uppercase()),
            gone,
            |_| medium(),
        );
        assert_eq!(got, Pick::Connect(300));
        // Nothing serving yet: wait, inside the grace period.
        let nothing = pick(&hub(), || Probe::Free, gone, |_| medium());
        assert!(matches!(nothing, Pick::Wait(_)));
        // A hub whose path was never read can't be replaced by a guess.
        let unknown = HubId {
            pid: 100,
            path: None,
        };
        let got = pick(&unknown, || verified(300, HUB_EXE), gone, |_| medium());
        assert!(matches!(got, Pick::Wait(_)), "{got:?}");
    }

    #[test]
    fn the_grace_restarts_only_when_a_connection_was_live() {
        let t0 = Instant::now();
        let g = Grace::new(t0);
        // Connections that opened and sent garbage never call lost_live: it runs out.
        assert!(!g.expired(t0 + Duration::from_secs(29)));
        assert!(g.expired(t0 + GRACE));
        let mut g = Grace::new(t0);
        g.lost_live(t0 + Duration::from_secs(20));
        assert!(!g.expired(t0 + Duration::from_secs(40)));
        assert!(g.expired(t0 + Duration::from_secs(50)));
    }

    #[test]
    fn queued_fact_changes_are_bounded_by_the_keys_and_the_latest_wins() {
        let p = Pending::default();
        let set = |k: &str, v: i64| Change {
            key: k.into(),
            value: Some(Fact::Int(v)),
        };
        assert!(
            p.push(set("keyboard.layer", 0)),
            "the first change wakes the link"
        );
        for i in 1..10_000 {
            assert!(
                !p.push(set("keyboard.layer", i)),
                "no second wake while one waits"
            );
        }
        p.push(Change {
            key: "keyboard.layers".into(),
            value: None,
        });
        let got = p.take();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].value, Some(Fact::Int(9_999)));
        assert!(
            p.push(set("keyboard.layer", 1)),
            "taken: the next change wakes again"
        );
    }

    /// A hub that answers with garbage, and one that never answers: each connection ends, its
    /// reader thread and handle go with it, and the handshake has a deadline.
    #[test]
    fn a_hub_sending_bad_lines_or_silence_leaves_no_reader_behind() {
        let facts = foxglove_devices::facts::Facts::default();
        let (tx, rx) = mpsc::channel::<Msg>();
        let pending = Pending::default();
        let me = std::process::id();
        for round in 0..6u64 {
            let name = unique_pipe_name("test.garbage", &format!("r{round}"));
            let server = ServerPipe::create(&name, true).unwrap();
            let silent = round == 5;
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let hub = std::thread::spawn(move || {
                let mut conn = server.accept().unwrap();
                let mut line = String::new();
                std::io::BufReader::new(conn.clone())
                    .read_line(&mut line)
                    .unwrap();
                assert!(line.contains("\"initialize\""), "{line}");
                if !silent {
                    // Keeps sending bad lines; the write ends when the app closes the pipe.
                    while conn.write_all(b"this is not json\n").is_ok() {}
                    true
                } else {
                    // Silent until the test has seen the app give up on its own: true when
                    // released by the test, false when the pipe was only closed by the timeout.
                    release_rx.recv_timeout(Duration::from_secs(120)).is_ok()
                }
            });
            let conn = connect_router(&name, me).unwrap();
            let t = Instant::now();
            let (ended, live) =
                runner::serve(&launch(), conn, round + 1, &tx, &rx, &pending, &facts);
            match ended {
                Ended::Lost(why) => assert!(!why.is_empty()),
                _ => panic!("a bad hub does not end the module cleanly"),
            }
            assert!(!live, "never reached ready");
            if silent {
                // Only a lower bound: the handshake deadline must have run, and the hub is
                // still silent (the app gave up itself); no upper wall-clock bound under load.
                assert!(t.elapsed() >= Duration::from_secs(4), "{:?}", t.elapsed());
                release_tx.send(()).unwrap();
            }
            // The reader's exit is an event: wait on it (bounded) rather than assuming
            // `stop_reader`'s 2 s was enough on a loaded machine.
            let gone = READER_GONE.0.lock().unwrap();
            let (_gone, timed_out) = READER_GONE
                .1
                .wait_timeout_while(gone, Duration::from_secs(60), |_| {
                    READERS.load(Ordering::SeqCst) != 0
                })
                .unwrap();
            assert!(
                !timed_out.timed_out() && READERS.load(Ordering::SeqCst) == 0,
                "round {round}: the reader is gone"
            );
            drop(_gone);
            assert!(
                hub.join().unwrap(),
                "round {round}: the hub was released by the test"
            );
        }
    }
}

// ---- the v1 methods through the router (P6) ----

/// Every served name as a `provide:` grant, the way `--adopt` records the user's yes.
fn granted_all() -> Vec<String> {
    let mut g = vec![GRANT.to_string()];
    g.extend(SERVED.iter().map(|m| format!("provide:{m}")));
    g
}

/// Counts what reaches the app's handlers.
#[derive(Default)]
struct Counting {
    seen: std::sync::Mutex<Vec<(String, Value)>>,
}

impl foxglove_plugin_host::Devices for Counting {
    fn call_from(
        &self,
        _conn: u64,
        method: &str,
        params: Value,
    ) -> Result<Value, foxglove_plugin_api::rpc::Error> {
        self.seen.lock().unwrap().push((method.into(), params));
        Ok(json!({"served": method}))
    }
}

struct Tool {
    conn: ConnId,
}

impl Rig {
    fn with_devices(
        granted: &[String],
        devices: std::sync::Arc<dyn foxglove_plugin_host::Devices>,
    ) -> Rig {
        let g: Vec<&str> = granted.iter().map(String::as_str).collect();
        let mut rig = Rig::with(&g, TOKEN);
        rig.link = Link::new(Vec::new(), launch()).with_devices(devices);
        rig
    }

    /// An outside tool asking for `asked`; the test router approves what is asked.
    fn tool(&mut self, asked: &[&str]) -> Tool {
        self.tool_named(asked, "cli")
    }

    /// [`Rig::tool`] with its client name (the router's caller key for a tool).
    fn tool_named(&mut self, asked: &[&str], name: &str) -> Tool {
        let conn = self.router.connect(Origin::Pipe);
        let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "api":"1.13","client":{"name":name,"version":"1"},"permissions":asked}});
        let got = self.deliver(conn, &init.to_string());
        assert!(got[0]["result"].is_object(), "{got:?}");
        Tool { conn }
    }

    /// One call by the tool, carried to the module and back; what the tool receives.
    fn call(&mut self, tool: &Tool, method: &str, params: Value) -> Value {
        let line = json!({"jsonrpc":"2.0","id":7,"method":method,"params":params});
        let got = self.deliver(tool.conn, &line.to_string());
        assert_eq!(got.len(), 1, "{got:?}");
        got.into_iter().next().unwrap()
    }

    /// Runs a line from `from` through the router, and every hop between the router and the
    /// module; returns what the router sent `from`.
    fn deliver(&mut self, from: ConnId, line: &str) -> Vec<Value> {
        let mut mine = Vec::new();
        let mut queue = vec![(from, line.to_string())];
        while let Some((c, l)) = queue.pop() {
            for o in self.router.receive(c, &l, self.now) {
                let Out::Send(to, v) = o else { continue };
                if to == from {
                    mine.push(v);
                } else if to == self.conn {
                    self.link.line(&v.to_string()).unwrap();
                    let sent = std::mem::take(self.link.writer_mut());
                    for l in String::from_utf8(sent).unwrap().lines() {
                        queue.push((self.conn, l.to_string()));
                    }
                }
            }
        }
        mine
    }
}

fn error_code(v: &Value) -> i64 {
    v["error"]["code"].as_i64().unwrap_or_else(|| panic!("{v}"))
}

#[test]
fn the_manifest_and_the_provider_table_are_the_same_list() {
    let text = manifest(r"C:\x\foxglove.exe");
    Module::parse(&text, &Context::default()).unwrap();
    let found = |prefix: &str| -> Vec<String> {
        text.lines()
            .filter_map(|l| {
                l.trim()
                    .trim_end_matches(',')
                    .trim_matches('"')
                    .strip_prefix(prefix)
            })
            .map(String::from)
            .collect()
    };
    let mut table: Vec<String> = SERVED.iter().map(|s| s.to_string()).collect();
    table.sort();
    let (mut declared, mut asked) = (found("method:"), found("provide:"));
    declared.sort();
    asked.sort();
    assert_eq!(declared, table, "method: entries");
    assert_eq!(asked, table, "provide: permissions");
    // Exact names, never a pattern: nothing the table does not list can be claimed.
    assert!(declared.iter().all(|d| !d.contains('*')));
}

#[test]
fn every_served_name_has_a_router_permission_and_none_is_never_list() {
    // The router's own area and hub-name rules are exercised by the registration test below:
    // a name either rule refuses would come back `rejected` and be logged.
    for m in SERVED {
        // The router decides the caller's permission from the API table: every served name
        // has a row with a permission (a row without one is open to every caller).
        let row = foxglove_plugin_api::methods::find(m).unwrap_or_else(|| panic!("{m} has no row"));
        let need = row
            .permission
            .unwrap_or_else(|| panic!("{m} needs a permission"));
        assert!(
            !["key.events", "hid.raw", "secrets", "modules.manage"].contains(&need),
            "{m} needs {need}, a never-list permission"
        );
    }
    for never in [
        "behaviors.invoke",
        "behaviors.list",
        "lighting.set",
        "lighting.lease",
        "lighting.update",
        "lighting.release",
        "devices.list",
        "art.select",
        "screens.panel_override",
        "profiles.activate",
        "focus.set",
        "key.event",
        "hid.raw",
        "secrets.get",
        "facts.set",
        "modules.manage",
    ] {
        assert!(!SERVED.contains(&never), "{never} must not be served");
    }
}

#[test]
fn the_hub_registers_every_served_method_and_refuses_none() {
    let mut rig = Rig::with_devices(&granted_all(), std::sync::Arc::new(Counting::default()));
    let steps = rig.connect(&keyboard());
    assert!(steps.contains(&Step::Ready), "{steps:?}");
    assert!(rig.link.take_log().is_empty(), "no rejected registration");
    let t = rig.tool(&[
        "devices.read",
        "app.windows",
        "lighting.write",
        "wallpaper.control",
    ]);
    for m in SERVED {
        let params = if *m == "overlay.set_shown" {
            json!({"on": true})
        } else {
            json!({"device": "x"})
        };
        let r = rig.call(&t, m, params);
        assert_eq!(r["result"]["served"], json!(m), "{r}");
    }
}

#[test]
fn without_the_users_provide_grant_nothing_is_routed() {
    // Registered, but the user granted no `provide:` (only the facts): the hub refuses the
    // methods at registration, and a call finds no provider.
    let counting = std::sync::Arc::new(Counting::default());
    let mut rig = Rig::with_devices(&[GRANT.to_string()], counting.clone());
    rig.connect(&keyboard());
    let log = rig.link.take_log();
    assert_eq!(log.len(), 1, "{log:?}");
    assert!(
        log[0].contains("health.read") && log[0].contains("permission.provider"),
        "{log:?}"
    );
    let t = rig.tool(&["devices.read"]);
    let r = rig.call(&t, "health.read", json!({"device": "x"}));
    assert!(r["error"].is_object(), "{r}");
    assert!(counting.seen.lock().unwrap().is_empty());
}

#[test]
fn a_caller_without_the_permission_is_refused_by_the_router_and_never_reaches_the_app() {
    let counting = std::sync::Arc::new(Counting::default());
    let mut rig = Rig::with_devices(&granted_all(), counting.clone());
    rig.connect(&keyboard());
    // Reads only: every write method needs more.
    let t = rig.tool(&["devices.read"]);
    for (m, p) in [
        ("tray.set_panel", json!({"open": true})),
        ("overlay.restore", json!({})),
        ("overlay.set_shown", json!({"on": false})),
        ("pc_lighting.set_zone", json!({})),
    ] {
        let r = rig.call(&t, m, p);
        assert_eq!(error_code(&r), 5, "{m}: {r}");
    }
    assert!(
        counting.seen.lock().unwrap().is_empty(),
        "the app was never asked"
    );
    // A caller with nothing at all is refused for the reads too.
    let none = rig.tool(&[]);
    for m in [
        "health.read",
        "lights.page",
        "scenes.page",
        "tray.panel",
        "overlay.window",
        "overlay.shown",
        "pc_lighting.list",
    ] {
        let r = rig.call(&none, m, json!({"device": "x"}));
        assert_eq!(error_code(&r), 5, "{m}: {r}");
    }
    assert!(counting.seen.lock().unwrap().is_empty());
    // With the permission the same call is answered.
    let r = rig.call(&t, "tray.panel", json!({}));
    assert_eq!(r["result"]["served"], "tray.panel");
    assert_eq!(counting.seen.lock().unwrap().len(), 1);
}

#[test]
fn never_list_and_first_party_methods_are_unreachable_through_the_module() {
    let counting = std::sync::Arc::new(Counting::default());
    let mut rig = Rig::with_devices(&granted_all(), counting.clone());
    rig.connect(&keyboard());
    // A caller holding every permission a tool could be given still reaches none of these.
    let t = rig.tool(&[
        "devices.read",
        "lighting.write",
        "behaviors.invoke",
        "app.windows",
        "screens.write",
        "art.write",
        "profiles.write",
        "focus.write",
        "wallpaper.control",
        "key.events",
        "hid.raw",
    ]);
    for m in [
        "behaviors.invoke",
        "behaviors.list",
        "lighting.set",
        "lighting.lease",
        "devices.list",
        "art.select",
        "screens.panel_override",
        "profiles.activate",
        "focus.set",
        "secrets.get",
        "definitely.not.a.method",
    ] {
        let r = rig.call(&t, m, json!({"device": "x", "name": "x"}));
        assert!(r["error"].is_object(), "{m} must not be answered: {r}");
    }
    assert!(
        counting.seen.lock().unwrap().is_empty(),
        "none of them reached the app's handlers: {:?}",
        counting.seen.lock().unwrap()
    );
}

#[test]
fn the_module_answers_only_its_table_even_if_the_hub_forwards_more() {
    // A (wrongly) forwarded call for a name outside the table is -32601 and never reaches the
    // handlers.
    let counting = std::sync::Arc::new(Counting::default());
    let mut rig = Rig::with_devices(&granted_all(), counting.clone());
    rig.connect(&keyboard());
    for m in [
        "behaviors.invoke",
        "lighting.set",
        "key.event",
        "lighting.lease",
        "hid.raw",
    ] {
        let call = json!({"jsonrpc":"2.0","id":5,"method":m,"params":{}});
        rig.link.line(&call.to_string()).unwrap();
        let out: Value = serde_json::from_slice(rig.link.writer_mut()).unwrap();
        assert_eq!(out["error"]["code"], json!(-32601), "{m}");
        rig.link.writer_mut().clear();
    }
    assert!(counting.seen.lock().unwrap().is_empty());
}

#[test]
fn a_call_before_the_hub_has_the_module_is_not_answered() {
    let counting = std::sync::Arc::new(Counting::default());
    let mut link = Link::new(Vec::new(), launch()).with_devices(counting.clone());
    let call = json!({"jsonrpc":"2.0","id":5,"method":"tray.panel","params":{}});
    link.line(&call.to_string()).unwrap();
    let out: Value = serde_json::from_slice(link.writer_mut()).unwrap();
    assert_eq!(out["error"]["code"], json!(2));
    assert!(counting.seen.lock().unwrap().is_empty());
    // No handlers at all answers the same.
    let mut bare = Link::new(Vec::new(), launch());
    bare.line(&call.to_string()).unwrap();
    let out: Value = serde_json::from_slice(bare.writer_mut()).unwrap();
    assert_eq!(out["error"]["code"], json!(2));
}

/// The standalone answer: the app's own handler, as the pipe's host would call it.
fn standalone(method: &str, params: &Value) -> Value {
    use foxglove_plugin_host::Devices;
    match crate::foxglove::api::AppDevices.call_from(0, method, params.clone()) {
        Ok(v) => json!({"result": v}),
        Err(e) => json!({"error": {"code": e.code, "message": e.message}}),
    }
}

#[test]
fn routed_answers_equal_the_standalone_handlers() {
    crate::foxglove::store::test_config_dir();
    let mut rig = Rig::with_devices(
        &granted_all(),
        std::sync::Arc::new(crate::foxglove::api::AppDevices),
    );
    rig.connect(&keyboard());
    let t = rig.tool(&["devices.read", "app.windows", "lighting.write"]);
    let nothing = json!({"device": "nothing"});
    let cases: [(&str, Value); 7] = [
        ("scenes.page", json!({})),
        ("tray.panel", json!({})),
        ("overlay.window", json!({})),
        ("pc_lighting.list", json!({})),
        ("lights.page", nothing.clone()),
        ("health.read", nothing),
        ("pc_lighting.set_zone", json!({"bogus": 1})),
    ];
    for (m, p) in cases {
        let via_hub = rig.call(&t, m, p.clone());
        let alone = standalone(m, &p);
        if alone.get("result").is_some() {
            assert_eq!(via_hub["result"], alone["result"], "{m}");
        } else {
            assert_eq!(
                via_hub["error"]["code"], alone["error"]["code"],
                "{m}: {via_hub} vs {alone}"
            );
            assert_eq!(
                via_hub["error"]["message"], alone["error"]["message"],
                "{m}"
            );
        }
    }
}

#[test]
fn module_mode_is_off_by_default_and_the_standalone_pipe_stays() {
    // This process was started without --module.
    assert!(!module_mode());
    // The link, the only code that registers the methods, starts only from a launch.
    let src = include_str!("../hub_link.rs");
    let start = src.find("pub fn start()").unwrap();
    assert!(src[start..start + 400].contains("LAUNCH.get()"));
    // api.rs serves the pipe in a process without the flag and none with it.
    let api = include_str!("../api.rs");
    let at = |s: &str| api.find(s).unwrap_or_else(|| panic!("{s}"));
    assert!(at("if super::hub_link::module_mode()") < at("pipe::listen"));
}

// ---- #1156: the legacy list, connection-bound arms, and the bounded worker ----

#[test]
fn served_is_exactly_the_routers_legacy_exception_list() {
    // The router lets exactly these names through the reserved areas for the adopted module
    // `foxglove` (#1155: temporary); the module serves exactly the same names.
    let mut served: Vec<&str> = SERVED.to_vec();
    let mut legacy: Vec<&str> = hideout_router::checks::LEGACY_FOXGLOVE_METHODS.to_vec();
    served.sort();
    legacy.sort();
    assert_eq!(served, legacy);
    assert_eq!(ID, hideout_router::checks::LEGACY_FOXGLOVE_ID);
}

/// The names of the arms of `call_from` that use the connection number (leases, wallpaper
/// pause, screens overrides), read from api.rs.
fn connection_bound_arms() -> Vec<String> {
    let api = include_str!("../api.rs");
    let start = api
        .find("fn call_from(&self, conn: u64")
        .expect("call_from");
    let end = start + api[start..].find("fn closed(&self").expect("closed");
    let mut arms: Vec<(Vec<String>, bool)> = Vec::new();
    for line in api[start..end].lines().skip(1) {
        let t = line.trim_start();
        if t.starts_with('"') && t.contains("=>") {
            let head = t.split("=>").next().unwrap();
            let names = head
                .split('"')
                .skip(1)
                .step_by(2)
                .map(String::from)
                .collect();
            arms.push((names, false));
        }
        if let Some(last) = arms.last_mut() {
            if line
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|w| w == "conn")
            {
                last.1 = true;
            }
        }
    }
    arms.into_iter()
        .filter(|(_, uses)| *uses)
        .flat_map(|(names, _)| names)
        .collect()
}

/// Served names that keep something per connection on purpose: leases under the contract's
/// lease rules (section 8.5). The router keeps their callers apart, `lease.closed` ends one,
/// and the link dropping runs `closed(ROUTED_CONN)` (#1120 slice C; tests below).
const LEASE_ARMS: &[&str] = &[
    "wallpaper-engine.pause",
    "wallpaper-engine.release",
    "wallpaper-engine.status",
];

#[test]
fn no_served_name_reaches_a_connection_bound_arm() {
    // All routed calls share ROUTED_CONN (0), so a served name that kept anything per
    // connection would share it between callers; only the lease arms may, under the hub's rules.
    let bound = connection_bound_arms();
    for must in [
        "lighting.lease",
        "lighting.update",
        "lighting.release",
        "wallpaper-engine.pause",
        "screens.panel_override",
    ] {
        assert!(
            bound.iter().any(|b| b == must),
            "{must} not found in {bound:?}"
        );
    }
    for m in SERVED.iter().filter(|m| !LEASE_ARMS.contains(m)) {
        assert!(
            !bound.iter().any(|b| b == m),
            "{m} uses the connection: {bound:?}"
        );
    }
}

/// A routed request line.
fn routed_line(id: u64, method: &str) -> String {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":{}}).to_string()
}

fn written(rig: &mut Rig) -> Vec<Value> {
    let bytes = std::mem::take(rig.link.writer_mut());
    String::from_utf8(bytes)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn calls_over_the_queue_bound_are_busy_and_nothing_runs_on_the_link_thread() {
    let counting = std::sync::Arc::new(Counting::default());
    let mut rig = Rig::with_devices(&granted_all(), counting.clone());
    rig.connect(&keyboard());
    let queue = rig.link.with_worker();
    let now = Instant::now();
    for i in 0..MAX_QUEUED_CALLS as u64 {
        let step = rig
            .link
            .line_at(&routed_line(i, "overlay.restore"), now)
            .unwrap();
        assert_eq!(step, Step::Nothing);
    }
    assert!(written(&mut rig).is_empty(), "queued, not answered");
    assert!(
        counting.seen.lock().unwrap().is_empty(),
        "nothing ran inline"
    );
    rig.link
        .line_at(&routed_line(99, "health.read"), now)
        .unwrap();
    let out = written(&mut rig);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0]["id"], json!(99));
    assert_eq!(error_code(&out[0]), 3, "BUSY (contract section 8.1)");
    assert!(counting.seen.lock().unwrap().is_empty());
    // The worker drains in order and the answers go out through the link.
    let mut n = 0;
    while let Some(job) = queue.try_pop() {
        let reply = execute(counting.as_ref(), job, now).expect("fresh");
        rig.link.respond(reply).unwrap();
        n += 1;
    }
    assert_eq!(n, MAX_QUEUED_CALLS);
    let out = written(&mut rig);
    assert_eq!(out.len(), MAX_QUEUED_CALLS);
    assert_eq!(out[0]["id"], json!(0));
    assert_eq!(out[0]["result"]["served"], "overlay.restore");
}

#[test]
fn a_call_the_router_already_timed_out_is_dropped_not_run() {
    let counting = std::sync::Arc::new(Counting::default());
    let mut rig = Rig::with_devices(&granted_all(), counting.clone());
    rig.connect(&keyboard());
    let queue = rig.link.with_worker();
    let t0 = Instant::now();
    rig.link
        .line_at(&routed_line(1, "tray.set_panel"), t0)
        .unwrap();
    let job = queue.try_pop().unwrap();
    // The worker got to it only after the expiry: no handler, no answer.
    let late = t0 + CALL_EXPIRY + Duration::from_secs(1);
    assert!(execute(counting.as_ref(), job, late).is_none());
    assert!(counting.seen.lock().unwrap().is_empty());
    // Just inside the expiry it still runs.
    rig.link
        .line_at(&routed_line(2, "tray.set_panel"), t0)
        .unwrap();
    let job = queue.try_pop().unwrap();
    let ok = t0 + CALL_EXPIRY - Duration::from_secs(1);
    assert!(execute(counting.as_ref(), job, ok).is_some());
    assert_eq!(counting.seen.lock().unwrap().len(), 1);
}

#[test]
fn expired_jobs_do_not_hold_the_queue_full() {
    let counting = std::sync::Arc::new(Counting::default());
    let mut rig = Rig::with_devices(&granted_all(), counting);
    rig.connect(&keyboard());
    let queue = rig.link.with_worker();
    let t0 = Instant::now();
    for i in 0..MAX_QUEUED_CALLS as u64 {
        rig.link
            .line_at(&routed_line(i, "overlay.restore"), t0)
            .unwrap();
    }
    let later = t0 + CALL_EXPIRY + Duration::from_secs(1);
    rig.link
        .line_at(&routed_line(500, "health.read"), later)
        .unwrap();
    assert!(written(&mut rig).is_empty(), "accepted, not BUSY");
    let job = queue.try_pop().unwrap();
    assert_eq!(job.id, json!(500));
    assert!(queue.try_pop().is_none(), "the stale ones are gone");
}

/// Stands for a 5-10 s device wait: it must never run on the link thread.
struct Stuck;

impl foxglove_plugin_host::Devices for Stuck {
    fn call_from(
        &self,
        _conn: u64,
        _method: &str,
        _params: Value,
    ) -> Result<Value, foxglove_plugin_api::rpc::Error> {
        panic!("a slow handler must not run on the link thread");
    }
}

#[test]
fn a_slow_handler_cannot_hold_up_facts_or_exit() {
    let mut rig = Rig::with_devices(&granted_all(), std::sync::Arc::new(Stuck));
    let facts = keyboard();
    rig.connect(&facts);
    let _queue = rig.link.with_worker();
    let now = Instant::now();
    for i in 0..3 {
        rig.link
            .line_at(&routed_line(i, "pc_lighting.set_zone"), now)
            .unwrap();
    }
    // Facts still go out at once...
    rig.link.writer_mut().clear();
    rig.link
        .change(&Change {
            key: "keyboard.game_mode".into(),
            value: Some(Fact::Bool(true)),
        })
        .unwrap();
    let out = written(&mut rig);
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(out[0]["method"], "facts.set");
    // ...and the hub's exit is taken at once.
    let exit = json!({"jsonrpc":"2.0","method":"module.exit","params":{}});
    assert_eq!(rig.link.line(&exit.to_string()).unwrap(), Step::Exit);
}

#[test]
fn a_dropped_link_closes_its_queue_and_runs_nothing_more() {
    let counting = std::sync::Arc::new(Counting::default());
    let mut rig = Rig::with_devices(&granted_all(), counting.clone());
    rig.connect(&keyboard());
    let queue = rig.link.with_worker();
    rig.link
        .line_at(&routed_line(1, "overlay.restore"), Instant::now())
        .unwrap();
    drop(rig);
    assert!(queue.wait().is_none(), "closed: the worker ends");
    assert!(counting.seen.lock().unwrap().is_empty());
}

#[test]
fn a_call_before_ready_is_refused_even_with_a_worker() {
    let counting = std::sync::Arc::new(Counting::default());
    let mut link = Link::new(Vec::new(), launch()).with_devices(counting);
    let queue = link.with_worker();
    link.line_at(&routed_line(5, "tray.panel"), Instant::now())
        .unwrap();
    let out: Value = serde_json::from_slice(link.writer_mut()).unwrap();
    assert_eq!(out["error"]["code"], json!(2));
    assert!(queue.try_pop().is_none());
}

/// A routed request line carrying the router's remaining time.
fn routed_with_deadline(id: u64, method: &str, left_ms: u64) -> String {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":{"_deadline_ms":left_ms,"k":1}})
        .to_string()
}

#[test]
fn a_call_expires_against_the_router_deadline_not_its_own_clock() {
    let counting = std::sync::Arc::new(Counting::default());
    let mut rig = Rig::with_devices(&granted_all(), counting.clone());
    rig.connect(&keyboard());
    let queue = rig.link.with_worker();
    let t0 = Instant::now();
    // 6 s left at the router: it is dropped once less than the margin remains.
    rig.link
        .line_at(&routed_with_deadline(1, "tray.set_panel", 6000), t0)
        .unwrap();
    let job = queue.try_pop().unwrap();
    assert!(execute(counting.as_ref(), job, t0 + Duration::from_secs(5)).is_none());
    rig.link
        .line_at(&routed_with_deadline(2, "tray.set_panel", 6000), t0)
        .unwrap();
    let job = queue.try_pop().unwrap();
    assert!(execute(counting.as_ref(), job, t0 + Duration::from_secs(3)).is_some());
    // The key never reaches the handler.
    let seen = counting.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].1, json!({"k": 1}));
}

#[test]
fn a_call_that_arrives_with_no_time_left_is_dropped_at_once() {
    let counting = std::sync::Arc::new(Counting::default());
    let mut rig = Rig::with_devices(&granted_all(), counting.clone());
    rig.connect(&keyboard());
    let queue = rig.link.with_worker();
    rig.link
        .line_at(&routed_with_deadline(1, "tray.panel", 1500), Instant::now())
        .unwrap();
    assert!(queue.try_pop().is_none(), "never queued");
    assert!(
        written(&mut rig).is_empty(),
        "the caller was told by the router"
    );
    assert!(counting.seen.lock().unwrap().is_empty());
}

#[test]
fn the_deadline_key_is_taken_out_of_the_params() {
    let counting = std::sync::Arc::new(Counting::default());
    let mut rig = Rig::with_devices(&granted_all(), counting.clone());
    rig.connect(&keyboard());
    // Inline (no worker): the handler is called with the key removed.
    rig.link
        .line(&routed_with_deadline(1, "overlay.restore", 30000))
        .unwrap();
    let out = written(&mut rig);
    assert_eq!(out.len(), 1, "{out:?}");
    let seen = counting.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].1, json!({"k": 1}));
}

/// A handler that panics.
struct Boom;

impl foxglove_plugin_host::Devices for Boom {
    fn call_from(
        &self,
        _conn: u64,
        _method: &str,
        _params: Value,
    ) -> Result<Value, foxglove_plugin_api::rpc::Error> {
        panic!("a handler bug");
    }
}

#[test]
fn a_panicking_handler_answers_an_internal_error_and_the_worker_lives() {
    let mut rig = Rig::with_devices(&granted_all(), std::sync::Arc::new(Boom));
    rig.connect(&keyboard());
    let queue = rig.link.with_worker();
    let now = Instant::now();
    rig.link
        .line_at(&routed_line(1, "overlay.restore"), now)
        .unwrap();
    rig.link
        .line_at(&routed_line(2, "overlay.restore"), now)
        .unwrap();
    let boom = Boom;
    while let Some(job) = queue.try_pop() {
        let reply = execute(&boom, job, now).expect("answered, not dropped");
        rig.link.respond(reply).unwrap();
    }
    let out = written(&mut rig);
    assert_eq!(out.len(), 2);
    assert_eq!(error_code(&out[0]), -32603);
    assert_eq!(error_code(&out[1]), -32603);
}

#[test]
fn a_dead_worker_closes_the_queue_and_tells_the_link() {
    let counting = std::sync::Arc::new(Counting::default());
    let queue = CallQueue::default();
    let now = Instant::now();
    assert!(queue.push(
        Job {
            id: json!(1),
            method: "tray.panel".into(),
            params: json!({}),
            expires: now + CALL_EXPIRY,
        },
        now
    ));
    let lost = std::cell::Cell::new(false);
    // Delivering the answer panics (outside the handler): the worker dies.
    run_worker(
        &queue,
        counting.as_ref(),
        |_| panic!("deliver failed"),
        || lost.set(true),
    );
    assert!(lost.get(), "the link is told");
    assert!(queue.wait().is_none(), "the queue is closed");
}

#[test]
fn a_slow_call_does_not_hold_the_other_workers() {
    use std::sync::mpsc;
    // The first call blocks until released; the pool still answers the next one.
    struct Gate(std::sync::Mutex<Option<mpsc::Receiver<()>>>);
    impl foxglove_plugin_host::Devices for Gate {
        fn call_from(
            &self,
            _conn: u64,
            method: &str,
            _params: Value,
        ) -> Result<Value, foxglove_plugin_api::rpc::Error> {
            if method == "pc_lighting.set_zone" {
                let rx = self.0.lock().unwrap().take();
                if let Some(rx) = rx {
                    let _ = rx.recv_timeout(Duration::from_secs(10));
                }
            }
            Ok(json!({"served": method}))
        }
    }
    let (release, hold) = mpsc::channel();
    let devices = std::sync::Arc::new(Gate(std::sync::Mutex::new(Some(hold))));
    let queue = std::sync::Arc::new(CallQueue::default());
    let (rtx, rrx) = mpsc::channel::<Reply>();
    let mut threads = Vec::new();
    for _ in 0..CALL_WORKERS {
        let (q, d, tx) = (queue.clone(), devices.clone(), rtx.clone());
        threads.push(std::thread::spawn(move || {
            work(&q, d.as_ref(), |r| {
                let _ = tx.send(r);
            })
        }));
    }
    let now = Instant::now();
    let job = |id: u64, m: &str| Job {
        id: json!(id),
        method: m.into(),
        params: json!({}),
        expires: now + Duration::from_secs(60),
    };
    assert!(queue.push(job(1, "pc_lighting.set_zone"), now));
    assert!(queue.push(job(2, "health.read"), now));
    let quick = rrx
        .recv_timeout(Duration::from_secs(5))
        .expect("not held up");
    assert_eq!(quick.id, json!(2));
    let _ = release.send(());
    let slow = rrx.recv_timeout(Duration::from_secs(5)).expect("released");
    assert_eq!(slow.id, json!(1));
    queue.close();
    for t in threads {
        t.join().unwrap();
    }
}

// ---- the panels (P8) ----

/// A keyboard that is connected over Bluetooth with both batteries and lights on.
fn board() -> foxglove_devices::facts::Facts {
    let facts = keyboard();
    for (k, v) in [
        ("keyboard.link", Fact::Text("ble".into())),
        ("keyboard.left.battery", Fact::Int(77)),
        ("keyboard.right.battery", Fact::Int(91)),
        ("keyboard.lighting.on", Fact::Bool(true)),
        ("keyboard.lighting.effect", Fact::Text("Solid".into())),
        ("keyboard.lighting.brightness", Fact::Int(80)),
        ("keyboard.lighting.color_name", Fact::Text("Orange".into())),
        ("keyboard.lighting.source", Fact::Text("keyboard".into())),
    ] {
        facts.set(k, v);
    }
    facts
}

fn said(v: &[Value], text: &str) -> bool {
    serde_json::to_string(v).unwrap().contains(text)
}

fn ids(v: &[Value]) -> Vec<String> {
    v.iter()
        .map(|p| p["id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn the_panels_register_when_the_module_is_ready_and_are_what_the_manifest_declares() {
    let mut rig = Rig::new(&[GRANT]);
    rig.connect(&board());
    assert_eq!(ids(&rig.panels), super::super::hub_panels::declared());
    assert!(said(&rig.panels, "Connected over Bluetooth"));
    assert!(said(&rig.panels, "Left 77 % · Right 91 %"));
    // None was refused (an undeclared or over-cap panel would be logged).
    assert!(rig.link.take_log().is_empty());
    assert!(rig.patches.is_empty(), "one register, no patch yet");
}

#[test]
fn a_change_patches_the_panels_that_show_it_and_nothing_re_registers() {
    let facts = board();
    let mut rig = Rig::new(&[GRANT]);
    rig.connect(&facts);
    let before = rig.panels.clone();
    facts.set("keyboard.left.battery", Fact::Int(60));
    rig.link
        .refresh_panels(&facts.list(FACTS), STOPPED_NONE)
        .unwrap();
    rig.pump();
    let panels: Vec<_> = rig
        .patches
        .iter()
        .map(|p| p["panel"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        panels,
        ["keyboard", "page"],
        "the tile and the page that say it"
    );
    assert!(said(&rig.patches, "Left 60 %"));
    assert_eq!(rig.panels, before, "no second ui.register");
    // The same facts again say nothing.
    rig.patches.clear();
    rig.link
        .refresh_panels(&facts.list(FACTS), STOPPED_NONE)
        .unwrap();
    assert!(rig.link.writer_mut().is_empty());
}

#[test]
fn a_stopped_page_shows_its_notice_and_a_retry_takes_it_away() {
    let facts = board();
    let mut rig = Rig::new(&[GRANT]);
    rig.connect(&facts);
    let stopped = super::super::hub_panels::Stopped {
        lights: true,
        ..STOPPED_NONE
    };
    rig.link
        .refresh_panels(&facts.list(FACTS), stopped)
        .unwrap();
    rig.pump();
    let notice = "Foxglove's page stopped working.";
    assert!(said(&rig.panels, notice) || said(&rig.patches, notice));
    rig.patches.clear();
    rig.link
        .refresh_panels(&facts.list(FACTS), STOPPED_NONE)
        .unwrap();
    rig.pump();
    assert!(!rig.link.shown.as_ref().is_some_and(|p| said(p, notice)));
}

/// A restarted module says the same things: a new link over the same facts registers the
/// same panels.
#[test]
fn a_restart_registers_the_same_panels() {
    let facts = board();
    let mut first = Rig::new(&[GRANT]);
    first.connect(&facts);
    let mut second = Rig::new(&[GRANT]);
    second.connect(&facts);
    assert_eq!(first.panels, second.panels);
    assert!(!first.panels.is_empty());
}

#[test]
fn a_disconnect_clears_the_panels_to_not_connected() {
    let facts = board();
    let changes = facts.subscribe(FACTS);
    let mut rig = Rig::new(&[GRANT]);
    rig.connect(&facts);
    facts.remove_prefix("keyboard.", &["keyboard.connected"]);
    facts.set("keyboard.connected", Fact::Bool(false));
    for c in changes.try_iter() {
        rig.link.change(&c).unwrap();
    }
    rig.link
        .refresh_panels(&facts.list(FACTS), STOPPED_NONE)
        .unwrap();
    rig.pump();
    let shown = rig.link.shown.clone().unwrap();
    assert!(said(&shown, "Not connected"));
    assert!(!said(&shown, "Orange") && !said(&shown, "77 %"));
}

#[test]
fn a_click_opens_settings_at_the_matching_page_and_nothing_else_does() {
    use crate::foxglove::shell::Page;
    let opened = Arc::new(Mutex::new(Vec::new()));
    let seen = opened.clone();
    let mut rig = Rig::new(&[GRANT]);
    rig.link = Link::new(Vec::new(), launch())
        .with_opener(Arc::new(move |p| seen.lock().unwrap().push(p)));
    rig.connect(&board());
    let click = |panel: &str, node: &str, kind: &str| {
        json!({"jsonrpc":"2.0","id":7,"method":"ui.event","params":
            {"panel":panel,"node":node,"kind":kind,"value":null}})
        .to_string()
    };
    for (panel, node) in [
        ("keyboard", "go"),
        ("lights", "go"),
        ("art", "go"),
        ("page", "go-lights"),
        ("lighting", "lt-open-lights"),
    ] {
        rig.link.line(&click(panel, node, "click")).unwrap();
    }
    assert_eq!(
        *opened.lock().unwrap(),
        [
            Page::Keyboard,
            Page::Lights,
            Page::Screens,
            Page::Lights,
            Page::Lights
        ]
    );
    // Not a click, not a button, not ours: nothing opens, and each is still answered.
    opened.lock().unwrap().clear();
    rig.link.writer_mut().clear();
    for (panel, node, kind) in [
        ("lights", "go", "change"),
        ("lights", "glance", "click"),
        ("nope", "go", "click"),
    ] {
        rig.link.line(&click(panel, node, kind)).unwrap();
    }
    assert!(opened.lock().unwrap().is_empty());
    let answers = String::from_utf8(std::mem::take(rig.link.writer_mut())).unwrap();
    assert_eq!(answers.lines().count(), 3, "{answers}");
}

/// Wallpaper Engine installed and running, held by whoever the hub names (#1142).
fn we_probe(holders: &[String]) -> Option<super::super::hub_panels::Wallpaper> {
    Some(super::super::hub_panels::Wallpaper {
        running: true,
        holders: holders.to_vec(),
        reasons: if holders.is_empty() {
            vec![]
        } else {
            vec!["loading a model".into()]
        },
        ..Default::default()
    })
}

/// #1142: the hub's `module.foxglove.lease_holders` names who holds the pause on the page;
/// Resume asks the hub to end the family's leases (`lease.end`) and answers the click.
#[test]
fn the_page_names_the_hubs_holders_and_resume_ends_their_leases() {
    let mut rig = Rig::new(&[GRANT]);
    rig.link = Link::new(Vec::new(), launch()).with_wallpaper(we_probe);
    let facts = board();
    rig.connect(&facts);
    assert!(
        said(&rig.panels, "No app is pausing your wallpapers"),
        "nobody holds it yet"
    );
    let holders = |v: Value| {
        json!({"jsonrpc":"2.0","method":"facts.changed","params":
            {"subscription":1,"key":"module.foxglove.lease_holders","value":v}})
        .to_string()
    };
    rig.link
        .line(&holders(
            json!({"wallpaper-engine": ["Arete"], "lighting": ["X"]}),
        ))
        .unwrap();
    assert!(rig.link.take_panels_stale());
    assert!(!rig.link.take_panels_stale(), "once");
    rig.link
        .refresh_panels(&facts.list(FACTS), STOPPED_NONE)
        .unwrap();
    let shown = rig.link.shown.clone().unwrap();
    assert!(said(&shown, "Wallpapers paused by Arete") && said(&shown, "Resume wallpapers"));
    assert!(
        !said(&shown, "Wallpapers paused by X"),
        "another family's holder isn't named"
    );
    written(&mut rig);
    let click = json!({"jsonrpc":"2.0","id":9,"method":"ui.event","params":
        {"panel":"page","node":"we-resume","kind":"click","value":null}});
    rig.link.line(&click.to_string()).unwrap();
    let out = written(&mut rig);
    assert!(
        out.iter()
            .any(|m| m["id"] == 9 && m.get("result").is_some()),
        "{out:?}"
    );
    let ask: Vec<&Value> = out.iter().filter(|m| m["method"] == "lease.end").collect();
    assert_eq!(ask.len(), 1, "{out:?}");
    assert_eq!(ask[0]["params"], json!({"family": "wallpaper-engine"}));
    // The hub drops the fact: the page plays again.
    rig.link.line(&holders(Value::Null)).unwrap();
    assert!(rig.link.take_panels_stale());
    rig.link
        .refresh_panels(&facts.list(FACTS), STOPPED_NONE)
        .unwrap();
    let shown = rig.link.shown.as_ref().unwrap();
    assert!(said(shown, "No app is pausing your wallpapers"));
    assert!(
        said(shown, "Resumed. Arete can pause them again."),
        "Resume says so once"
    );
}

/// #1142 UX plan 4: a stopped app is named only when its connection closed (the hub's
/// `lease.closed {reason: "disconnect"}`) and it held the last pause; a hub reconnect says nothing.
#[test]
fn the_page_says_which_app_stopped_and_a_new_connection_says_nothing() {
    let mut rig = Rig::new(&[GRANT]);
    rig.link = Link::new(Vec::new(), launch()).with_wallpaper(we_probe);
    let facts = board();
    rig.connect(&facts);
    let holders = |v: Value| {
        json!({"jsonrpc":"2.0","method":"facts.changed","params":
            {"subscription":1,"key":"module.foxglove.lease_holders","value":v}})
        .to_string()
    };
    rig.link
        .line(&holders(json!({"wallpaper-engine": ["Arete"]})))
        .unwrap();
    rig.link
        .refresh_panels(&facts.list(FACTS), STOPPED_NONE)
        .unwrap();
    // It released itself: nothing is said.
    rig.link.line(&holders(Value::Null)).unwrap();
    rig.link
        .refresh_panels(&facts.list(FACTS), STOPPED_NONE)
        .unwrap();
    assert!(!said(rig.link.shown.as_ref().unwrap(), "stopped"));
    // It stopped.
    rig.link
        .line(&holders(json!({"wallpaper-engine": ["Arete"]})))
        .unwrap();
    rig.link
        .refresh_panels(&facts.list(FACTS), STOPPED_NONE)
        .unwrap();
    crate::foxglove::we_after::holder_stopped(Instant::now());
    rig.link.line(&holders(Value::Null)).unwrap();
    rig.link
        .refresh_panels(&facts.list(FACTS), STOPPED_NONE)
        .unwrap();
    assert!(said(
        rig.link.shown.as_ref().unwrap(),
        "Arete stopped, so its pause ended."
    ));
    assert!(rig.link.take_note_deadline().is_some(), "one wake-up");
    assert!(rig.link.take_note_deadline().is_none());
    // A new connection never saw who was there.
    crate::foxglove::we_after::holder_stopped(Instant::now());
    let mut rig = Rig::new(&[GRANT]);
    rig.link = Link::new(Vec::new(), launch()).with_wallpaper(we_probe);
    rig.connect(&facts);
    assert!(!said(rig.link.shown.as_ref().unwrap(), "stopped"));
}

/// Sign-in hand-over slice 2: the hub's `module.foxglove.starts_at_sign_in` fact reaches the
/// link's sink, from a change and from the survey; no sink, no effect. The store is not touched.
#[test]
fn the_hubs_starts_at_sign_in_fact_reaches_the_sink() {
    let told = Arc::new(Mutex::new(Vec::<bool>::new()));
    let seen = told.clone();
    let mut link = Link::new(Vec::new(), launch())
        .with_signin(Box::new(move |on| seen.lock().unwrap().push(on)));
    let changed = |v: Value| {
        json!({"jsonrpc":"2.0","method":"facts.changed","params":
            {"subscription":1,"key":"module.foxglove.starts_at_sign_in","value":v}})
        .to_string()
    };
    link.line(&changed(json!(true))).unwrap();
    link.line(&changed(json!(false))).unwrap();
    // Not a bool (or a removed fact): nothing to learn.
    link.line(&changed(Value::Null)).unwrap();
    link.line(&changed(json!("yes"))).unwrap();
    // Another module's fact of the same name is not the hub's word to this module.
    link.line(
        &json!({"jsonrpc":"2.0","method":"facts.changed","params":
            {"subscription":1,"key":"module.other.starts_at_sign_in","value":true}})
        .to_string(),
    )
    .unwrap();
    assert_eq!(*told.lock().unwrap(), [true, false]);
    // Without a sink the same notification is ignored.
    let mut plain = Link::new(Vec::new(), launch());
    plain.line(&changed(json!(true))).unwrap();
}

#[test]
fn before_the_hub_has_the_module_nothing_registers_and_a_click_opens_nothing() {
    use crate::foxglove::shell::Page;
    let opened = Arc::new(Mutex::new(Vec::<Page>::new()));
    let seen = opened.clone();
    let mut link = Link::new(Vec::new(), launch())
        .with_opener(Arc::new(move |p| seen.lock().unwrap().push(p)));
    // Standalone (no `--module`) never makes a link at all; a link not yet ready sends nothing.
    assert!(!module_mode());
    link.refresh_panels(&board().list(FACTS), STOPPED_NONE)
        .unwrap();
    assert!(link.writer_mut().is_empty());
    let click = json!({"jsonrpc":"2.0","id":1,"method":"ui.event","params":
        {"panel":"keyboard","node":"go","kind":"click","value":null}});
    link.line(&click.to_string()).unwrap();
    assert!(opened.lock().unwrap().is_empty());
    // The wiring: the standalone host never sets the hub's opener, the module host does.
    let host = include_str!("../../platform/eframe_host.rs");
    let at = |s: &str| host.find(s).unwrap_or_else(|| panic!("{s}"));
    assert!(at("hub_link::module_mode()") < at("set_hub_opener("));
    assert!(at("set_hub_opener(") < at("create_tray_icon("));
}

// ---- the feature hand-off (P9) ----

const STUB: &str = "example.stub";

impl Rig {
    /// Routes what the hub sent the module (`outs`) into the link, then runs the exchange.
    fn feed(&mut self, outs: Vec<Out>) -> Vec<Step> {
        let mut steps = Vec::new();
        for o in outs {
            if let Out::Send(c, v) = o {
                if c == self.conn {
                    steps.push(self.link.line(&v.to_string()).unwrap());
                }
            }
        }
        steps.extend(self.pump());
        steps
    }

    /// A stub module (first party, no catalog entry) that provides `methods`; returns its
    /// connection and what the hub sent the legacy module when it registered.
    fn stub_registers(&mut self, methods: &[&str]) -> (ConnId, Vec<Step>) {
        let grants: Vec<String> = methods.iter().map(|m| format!("provide:{m}")).collect();
        self.router.add_module(ModuleEntry {
            id: STUB.into(),
            name: "Stub".into(),
            holder: Holder::FirstParty,
            granted: grants,
            catalog_provide: None,
            channel_risk: Default::default(),
            activate_on_call: false,
            panels: None,
            settings_dir: String::new(),
            data_dir: String::new(),
            registered_version: None,
        });
        self.router.set_token(STUB, "stub-token");
        let c = self.router.connect(Origin::Pipe);
        let init = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
            "id":STUB,"version":"0.1.0","instance":"s","token":"stub-token","hub":"1.3",
            "api":{"foxglove":"1.13"}}});
        self.router.receive(c, &init.to_string(), self.now);
        let reg = json!({"jsonrpc":"2.0","id":1,"method":"module.register","params":
            {"methods":methods,"facts":[],"channels":[],"apis":{}}});
        let mut outs = self.router.receive(c, &reg.to_string(), self.now);
        outs.extend(self.router.receive(
            c,
            r#"{"jsonrpc":"2.0","method":"module.ready","params":{"instance":"s"}}"#,
            self.now,
        ));
        (c, self.feed(outs))
    }

    fn stub_leaves(&mut self, c: ConnId) -> Vec<Step> {
        let outs = self.router.disconnect(c);
        self.feed(outs)
    }

    /// The methods the hub routes to the legacy module now.
    fn routed(&self) -> Vec<String> {
        self.router
            .fact(&format!("module.{ID}.provides"))
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect()
    }
}

fn watching_rig() -> Rig {
    Rig::new(&[GRANT, GRANT_REGISTRY])
}

#[test]
fn without_another_module_everything_is_served_and_nothing_is_off() {
    let mut rig = watching_rig();
    let steps = rig.connect(&keyboard());
    assert!(steps.contains(&Step::Ready), "{steps:?}");
    assert!(rig.link.off().is_empty());
    let mut routed = rig.routed();
    routed.sort();
    let mut all: Vec<String> = SERVED.iter().map(|m| m.to_string()).collect();
    all.sort();
    assert_eq!(routed, all);
    assert!(rig.link.take_log().is_empty());
}

#[test]
fn a_stub_that_provides_a_v1_method_turns_its_feature_off_and_the_table_omits_it() {
    let mut rig = watching_rig();
    rig.connect(&keyboard());
    let (_c, steps) = rig.stub_registers(&["scenes.page"]);
    assert!(steps.contains(&Step::Handoff), "{steps:?}");
    assert_eq!(rig.link.off(), ["hideout.scenes"]);
    // Neither the registration the link sent nor the hub's routes hold scenes.* for it.
    assert!(!rig.link.claimed().iter().any(|m| m.starts_with("scenes.")));
    assert!(!rig.routed().iter().any(|m| m.starts_with("scenes.")));
    // The other features keep their methods; the stub holds the method alone (no double writer).
    assert!(rig.routed().contains(&"lights.page".to_string()));
    assert!(rig.routed().contains(&"health.read".to_string()));
    let stub = rig.router.fact(&format!("module.{STUB}.provides")).cloned();
    assert_eq!(stub, Some(json!(["scenes.page"])));
    // The legacy module says so once.
    let log = rig.link.take_log();
    assert_eq!(log.len(), 1, "{log:?}");
    assert!(log[0].contains("hideout.scenes"), "{log:?}");
}

#[test]
fn a_stub_registered_before_the_legacy_module_starts_is_found_at_initialize() {
    let mut rig = watching_rig();
    // The stub registers first, on the same hub (the legacy module has not connected yet).
    let (_c, _) = rig.stub_registers(&["lights.page"]);
    let steps = rig.connect(&keyboard());
    assert!(steps.contains(&Step::Ready), "{steps:?}");
    assert_eq!(rig.link.off(), ["foxglove.lights"]);
    assert!(!rig.link.claimed().contains(&"lights.page".to_string()));
    assert!(!rig.routed().contains(&"lights.page".to_string()));
}

#[test]
fn a_stub_that_provides_nothing_of_the_features_leaves_them_alone() {
    let mut rig = watching_rig();
    rig.connect(&keyboard());
    let (_c, steps) = rig.stub_registers(&["unrelated.thing"]);
    assert!(!steps.contains(&Step::Handoff), "{steps:?}");
    assert!(rig.link.off().is_empty());
    assert_eq!(rig.link.claimed().len(), SERVED.len());
    assert_eq!(rig.routed().len(), SERVED.len());
}

#[test]
fn the_legacy_modules_own_registration_does_not_turn_itself_off() {
    let mut rig = watching_rig();
    let steps = rig.connect(&keyboard());
    assert!(steps.contains(&Step::Ready));
    // Its own provides fact came back through the subscription.
    assert!(!rig.routed().is_empty());
    assert!(rig.link.off().is_empty());
}

#[test]
fn without_the_registry_grant_nothing_is_handed_off() {
    let mut rig = Rig::new(&[GRANT]);
    rig.connect(&keyboard());
    let (_c, steps) = rig.stub_registers(&["scenes.page"]);
    assert!(!steps.contains(&Step::Handoff), "{steps:?}");
    assert!(rig.link.off().is_empty());
    assert_eq!(rig.link.claimed().len(), SERVED.len());
}

#[test]
fn a_module_that_leaves_gives_the_methods_back() {
    let mut rig = watching_rig();
    rig.connect(&keyboard());
    let (c, _) = rig.stub_registers(&["scenes.page", "pc_lighting.list"]);
    assert_eq!(rig.link.off(), ["hideout.scenes", "hideout.pclights"]);
    rig.link.take_log();
    let steps = rig.stub_leaves(c);
    assert!(steps.contains(&Step::Handoff), "{steps:?}");
    assert!(rig.link.off().is_empty());
    assert_eq!(rig.link.claimed().len(), SERVED.len());
    assert_eq!(rig.routed().len(), SERVED.len());
    let log = rig.link.take_log();
    assert!(log.iter().any(|l| l.contains("is gone")), "{log:?}");
}

// ---- #1120 slice C: Wallpaper Engine's pause through the hub, over a fake Wallpaper Engine ----

/// Wallpaper Engine's command line, recorded: it never starts the real exe.
#[derive(Default)]
struct FakeRunner {
    calls: Vec<String>,
}

impl crate::foxglove::wallpaper_sync::Apply for &mut FakeRunner {
    fn ready(&mut self) -> bool {
        true
    }
    fn apply(&mut self, _: &str, _: &str) -> Result<(), String> {
        unreachable!("leases never push properties")
    }
    fn control(&mut self, command: &str) -> Result<(), String> {
        self.calls.push(command.into());
        Ok(())
    }
    fn interfaces(&mut self) -> Vec<(String, String)> {
        vec![]
    }
}

/// The app's lease table and the API's own `wallpaper-engine.*` handling, over [`FakeRunner`]:
/// what the app does, without the sync worker's thread or a Wallpaper Engine.
#[derive(Default)]
struct FakeWe {
    inner: std::sync::Mutex<(
        crate::foxglove::wallpaper_leases::Leases,
        FakeRunner,
        Vec<u64>,
    )>,
}

impl FakeWe {
    fn calls(&self) -> Vec<String> {
        self.inner.lock().unwrap().1.calls.clone()
    }
    fn leases(&self) -> u32 {
        self.inner.lock().unwrap().0.count()
    }
    /// The connection numbers the handlers were called with.
    fn conns(&self) -> Vec<u64> {
        self.inner.lock().unwrap().2.clone()
    }
}

impl crate::foxglove::api::WallpaperControl for FakeWe {
    fn pause(
        &self,
        conn: u64,
        reason: &str,
    ) -> Result<(String, bool), crate::foxglove::wallpaper_leases::Fail> {
        let mut g = self.inner.lock().unwrap();
        let (leases, runner, _) = &mut *g;
        leases.pause(&mut &mut *runner, conn, reason, false)
    }
    fn release(
        &self,
        conn: u64,
        lease: String,
    ) -> Result<crate::foxglove::wallpaper_leases::Ended, crate::foxglove::wallpaper_leases::Fail>
    {
        let mut g = self.inner.lock().unwrap();
        let (leases, runner, _) = &mut *g;
        leases.release(&mut &mut *runner, conn, &lease, false)
    }
    fn status(&self) -> (bool, u32, bool) {
        let g = self.inner.lock().unwrap();
        (true, g.0.count(), g.0.paused_by_lease())
    }
}

impl foxglove_plugin_host::Devices for FakeWe {
    fn call_from(
        &self,
        conn: u64,
        method: &str,
        params: Value,
    ) -> Result<Value, foxglove_plugin_api::rpc::Error> {
        self.inner.lock().unwrap().2.push(conn);
        crate::foxglove::api::wallpaper_call(self, conn, method, params)
    }
    fn closed(&self, conn: u64) {
        let mut g = self.inner.lock().unwrap();
        let (leases, runner, _) = &mut *g;
        leases.drop_conn(&mut &mut *runner, conn, false);
    }
    fn lease_closed(&self, conn: u64, lease: &str) {
        let mut g = self.inner.lock().unwrap();
        let (leases, runner, _) = &mut *g;
        leases.hub_closed(&mut &mut *runner, conn, lease, false);
    }
}

impl Rig {
    /// The router's messages for the module, run through the link (inline, no worker); the
    /// link's answers go back through the router. What the router sent `watch`.
    fn feed_link(&mut self, out: Vec<Out>, watch: ConnId) -> Vec<Value> {
        let mut mine = Vec::new();
        let mut queue = vec![out];
        while let Some(out) = queue.pop() {
            for o in out {
                let Out::Send(to, v) = o else { continue };
                if to == watch {
                    mine.push(v);
                } else if to == self.conn {
                    self.link.line(&v.to_string()).unwrap();
                    let sent = std::mem::take(self.link.writer_mut());
                    for l in String::from_utf8(sent).unwrap().lines() {
                        queue.push(self.router.receive(self.conn, l, self.now));
                    }
                }
            }
        }
        mine
    }
}

fn we_rig() -> (Rig, std::sync::Arc<FakeWe>) {
    let we = std::sync::Arc::new(FakeWe::default());
    let mut rig = Rig::with_devices(&granted_all(), we.clone());
    let steps = rig.connect(&keyboard());
    assert!(steps.contains(&Step::Ready), "{steps:?}");
    assert!(rig.link.take_log().is_empty(), "every method registered");
    (rig, we)
}

fn pause(rig: &mut Rig, t: &Tool, reason: &str) -> Value {
    rig.call(t, "wallpaper-engine.pause", json!({ "reason": reason }))
}

fn lease_id(v: &Value) -> String {
    v["result"]["lease"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string()
}

#[test]
fn a_pause_lease_whose_caller_disconnects_resumes_wallpaper_engine() {
    let (mut rig, we) = we_rig();
    let arete = rig.tool(&["wallpaper.control"]);
    let r = pause(&mut rig, &arete, "GPU claim");
    let lease = lease_id(&r);
    assert!(hideout_contract::lease::valid_id(&lease), "{lease}");
    assert_eq!(r["result"]["paused"], true);
    assert_eq!(we.calls(), ["pause"]);
    assert!(we.conns().iter().all(|c| *c == ROUTED_CONN));
    // The caller dies: the hub tells the module, and the module plays.
    let out = rig.router.disconnect(arete.conn);
    rig.feed_link(out, arete.conn);
    assert_eq!(we.calls(), ["pause", "play"]);
    assert_eq!(we.leases(), 0);
}

#[test]
fn two_callers_cannot_release_each_others_lease() {
    let (mut rig, we) = we_rig();
    let (a, b) = (
        rig.tool(&["wallpaper.control"]),
        rig.tool(&["wallpaper.control"]),
    );
    let la = lease_id(&pause(&mut rig, &a, "a"));
    let lb = lease_id(&pause(&mut rig, &b, "b"));
    assert_ne!(la, lb);
    // B names A's lease: refused by the hub, never reaches the module.
    let seen = we.conns().len();
    let r = rig.call(&b, "wallpaper-engine.release", json!({ "lease": la }));
    assert_eq!(r["error"]["code"], -32602, "{r}");
    assert_eq!(r["error"]["data"]["id"], "lease.unknown");
    assert_eq!(we.conns().len(), seen, "the module was never asked");
    assert_eq!((we.leases(), we.calls()), (2, vec!["pause".to_string()]));
    // Each releases its own: the first holds, the last plays, once (the release and the hub's
    // `lease.closed {released}` after it end one lease).
    let r = rig.call(&a, "wallpaper-engine.release", json!({ "lease": la }));
    assert_eq!(
        (&r["result"]["played"], &r["result"]["why"]),
        (&json!(false), &json!("held"))
    );
    let r = rig.call(&b, "wallpaper-engine.release", json!({ "lease": lb }));
    assert_eq!(r["result"]["played"], true, "{r}");
    assert_eq!(we.calls(), ["pause", "play"]);
    // A's lease is dead for A too now.
    let r = rig.call(&a, "wallpaper-engine.release", json!({ "lease": la }));
    assert_eq!(r["error"]["data"]["id"], "lease.unknown");
}

#[test]
fn lease_closed_with_any_reason_ends_that_lease_only() {
    let (mut rig, we) = we_rig();
    let t = rig.tool(&["wallpaper.control"]);
    let first = lease_id(&pause(&mut rig, &t, "a"));
    let second = lease_id(&pause(&mut rig, &t, "b"));
    // A reason this module has never heard of still means ended.
    for (lease, plays) in [(&first, false), (&second, true)] {
        let n = json!({"jsonrpc":"2.0","method":"lease.closed",
                       "params":{"lease": lease, "reason": "some-later-reason"}});
        rig.link.line(&n.to_string()).unwrap();
        assert_eq!(we.calls().last().map(String::as_str) == Some("play"), plays);
    }
    assert_eq!(
        (we.leases(), we.calls()),
        (0, vec!["pause".into(), "play".into()])
    );
    // An unknown or repeated id changes nothing.
    let n = json!({"jsonrpc":"2.0","method":"lease.closed",
                   "params":{"lease": first, "reason": "disconnect"}});
    rig.link.line(&n.to_string()).unwrap();
    assert_eq!(we.calls().len(), 2);
}

#[test]
fn the_hub_link_dropping_ends_every_routed_lease() {
    let (mut rig, we) = we_rig();
    let (a, b) = (
        rig.tool(&["wallpaper.control"]),
        rig.tool(&["wallpaper.control"]),
    );
    pause(&mut rig, &a, "a");
    pause(&mut rig, &b, "b");
    assert_eq!(we.leases(), 2);
    drop(rig);
    assert_eq!(we.leases(), 0);
    assert_eq!(we.calls(), ["pause", "play"]);
}

#[test]
fn one_caller_cannot_fill_the_modules_lease_table() {
    use hideout_router::MAX_LEASES_PER_CALLER as CAP;
    let (mut rig, we) = we_rig();
    let greedy = rig.tool_named(&["wallpaper.control"], "greedy");
    for _ in 0..CAP {
        lease_id(&pause(&mut rig, &greedy, "greedy"));
    }
    let r = pause(&mut rig, &greedy, "one more");
    assert_eq!(r["error"]["code"], 8, "{r}");
    assert_eq!(r["error"]["data"]["id"], "lease.limit");
    assert_eq!(
        we.leases() as usize,
        CAP,
        "the refused one was ended at once"
    );
    // A second connection of the same caller shares its room.
    let again = rig.tool_named(&["wallpaper.control"], "greedy");
    assert_eq!(pause(&mut rig, &again, "again")["error"]["code"], 8);
    // Another caller still gets its lease.
    let arete = rig.tool_named(&["wallpaper.control"], "arete");
    lease_id(&pause(&mut rig, &arete, "GPU claim"));
    assert_eq!(we.leases() as usize, CAP + 1);
    assert_eq!(we.calls(), ["pause"]);
}

#[test]
fn a_lease_made_after_the_link_dropped_is_ended_by_the_worker() {
    let (mut rig, we) = we_rig();
    let queue = rig.link.with_worker();
    let call = json!({"jsonrpc":"2.0","id":3,"method":"wallpaper-engine.pause",
                      "params":{"reason":"late"}});
    rig.link.line_at(&call.to_string(), Instant::now()).unwrap();
    let job = queue.try_pop().expect("queued");
    // The link goes while the call runs.
    drop(rig);
    let reply = execute(we.as_ref(), job, Instant::now()).expect("ran");
    assert_eq!(we.leases(), 1);
    let mut delivered = 0;
    hand_over(&queue, we.as_ref(), reply, &mut |_| delivered += 1);
    assert_eq!(delivered, 0, "nobody to answer");
    assert_eq!(we.leases(), 0);
    assert_eq!(we.calls(), ["pause", "play"]);
}

#[test]
fn the_link_names_lease_closed_as_the_contract_does() {
    assert_eq!(LEASE_CLOSED, hideout_contract::lease::LEASE_CLOSED);
}

#[test]
fn the_link_names_lease_end_as_the_contract_does() {
    assert_eq!(LEASE_END, hideout_contract::lease::LEASE_END);
}

/// #1248: the hub's `lease.end {family}` (the tray's Resume) is the hub's word, not ours to
/// echo: the link sends no `lease.end` request back.
#[test]
fn the_hubs_lease_end_is_not_sent_back() {
    let (mut rig, _we) = we_rig();
    let n = json!({"jsonrpc":"2.0","method":"lease.end",
                   "params":{"family": WE_FAMILY}});
    rig.link.line(&n.to_string()).unwrap();
    assert!(
        std::mem::take(rig.link.writer_mut()).is_empty(),
        "no echo to the hub"
    );
}

#[test]
fn an_orphaned_module_restarts_standalone_only_when_the_hubs_exe_is_gone_and_once() {
    use crate::foxglove::signin_handoff::Orphan;
    let hub = HubId {
        pid: 1,
        path: Some(std::path::PathBuf::from(r"C:\gone\hideout.exe")),
    };
    assert_eq!(
        orphan_after_grace(&hub, |_| false, false),
        Orphan::RestartStandalone
    );
    // Once per run.
    assert_eq!(orphan_after_grace(&hub, |_| false, true), Orphan::Nothing);
    // The hub's exe is still there (only restarting): the old exit stands, no restart.
    assert_eq!(orphan_after_grace(&hub, |_| true, false), Orphan::Stay);
    // The hub's image was never readable: never a restart on a guess.
    let unknown = HubId { pid: 1, path: None };
    assert_eq!(orphan_after_grace(&unknown, |_| false, false), Orphan::Stay);
}

#[test]
fn an_unreadable_hub_image_counts_as_present() {
    use std::io::{Error, ErrorKind};
    assert!(super::present_from(Err(Error::from(
        ErrorKind::PermissionDenied
    ))));
    assert!(super::present_from(Ok(true)));
    assert!(!super::present_from(Ok(false)));
    let nowhere = crate::scratch::temp_dir().join("foxglove-no-such-hub-image.exe");
    assert!(!super::image_present(&nowhere));
}

/// The tests that write the allow list share one saved settings store: they take turns.
static ALLOW_STORE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// S5b: a switch means the row the hub was last shown, by index; an index the hub was never shown
/// is refused with the fixed words, and nothing is saved.
#[test]
fn a_switch_the_hub_was_never_shown_is_refused_in_fixed_words() {
    let _one = ALLOW_STORE.lock().unwrap_or_else(|e| e.into_inner());
    fn probe(_: &[String]) -> Option<super::super::hub_panels::Wallpaper> {
        Some(super::super::hub_panels::Wallpaper {
            running: true,
            allow: Some(super::super::we_panel::Inputs {
                feed_on: true,
                engine_running: true,
                ..Default::default()
            }),
            ..Default::default()
        })
    }
    let mut rig = Rig::new(&[GRANT]);
    rig.link = Link::new(Vec::new(), launch()).with_wallpaper(probe);
    let facts = board();
    rig.connect(&facts);
    rig.link
        .refresh_panels(&facts.list(FACTS), STOPPED_NONE)
        .unwrap();
    assert!(rig.link.hub.we_keys.is_empty(), "no rows were shown");
    written(&mut rig);
    let before = super::super::live_feed::settings().allowed;
    for (id, node, value) in [
        (4, "we-allow:7", json!(true)),
        (5, "we-allow:0", Value::Null),
        (6, "we-mystery:0", json!(true)),
        (7, "we-reconnect:7", Value::Null),
    ] {
        let flip = json!({"jsonrpc":"2.0","id":id,"method":"ui.event","params":
            {"panel":"page","node":node,"kind":"change","value":value}});
        rig.link.line(&flip.to_string()).unwrap();
        let out = written(&mut rig);
        let answer = out.iter().find(|m| m["id"] == id).expect("answered");
        assert_eq!(
            answer["error"]["message"], "Couldn't change this. Try again.",
            "{node}"
        );
    }
    assert_eq!(
        super::super::live_feed::settings().allowed,
        before,
        "nothing was saved"
    );
}

/// A click made against an older tree (the rows moved or grew since) means the wallpaper it was
/// drawn on, never whichever row has that number now (review of #1327).
#[test]
fn a_stale_click_lands_on_its_own_wallpaper() {
    let _one = ALLOW_STORE.lock().unwrap_or_else(|e| e.into_inner());
    use super::super::we_panel::{Ask, Inputs};
    use std::sync::atomic::{AtomicBool, Ordering};
    static LATER: AtomicBool = AtomicBool::new(false);
    fn ask(key: &str, title: &str, allowed: bool) -> Ask {
        Ask {
            key: key.into(),
            title: title.into(),
            on_screen: true,
            allowed,
            needs_update: false,
        }
    }
    fn probe(_: &[String]) -> Option<super::super::hub_panels::Wallpaper> {
        let later = LATER.load(Ordering::SeqCst);
        // Later: B is allowed (sorts first) and a new wallpaper Z appeared.
        let mut asks = vec![
            ask("stale-a", "Atlas", false),
            ask("stale-b", "Bandit", later),
        ];
        if later {
            asks.push(ask("stale-0", "Aardvark", false));
        }
        Some(super::super::hub_panels::Wallpaper {
            running: true,
            allow: Some(Inputs {
                feed_on: true,
                engine_running: true,
                asks,
                slots: vec!["stale-a".into(), "stale-b".into()],
                ..Default::default()
            }),
            ..Default::default()
        })
    }
    let mut rig = Rig::new(&[GRANT]);
    rig.link = Link::new(Vec::new(), launch()).with_wallpaper(probe);
    let facts = board();
    rig.connect(&facts);
    rig.link
        .refresh_panels(&facts.list(FACTS), STOPPED_NONE)
        .unwrap();
    LATER.store(true, Ordering::SeqCst);
    rig.link
        .refresh_panels(&facts.list(FACTS), STOPPED_NONE)
        .unwrap();
    assert_eq!(rig.link.hub.we_keys, ["stale-a", "stale-b", "stale-0"]);
    written(&mut rig);
    // The click the hub drew against the first tree: slot 0 is Atlas.
    let flip = json!({"jsonrpc":"2.0","id":4,"method":"ui.event","params":
        {"panel":"page","node":"we-allow:0","kind":"change","value":true}});
    rig.link.line(&flip.to_string()).unwrap();
    let out = written(&mut rig);
    assert!(out.iter().any(|m| m["id"] == 4 && m.get("error").is_none()));
    let saved = super::super::live_feed::settings().allowed;
    assert!(saved.contains(&"stale-a".to_string()), "{saved:?}");
    assert!(!saved.contains(&"stale-b".to_string()), "{saved:?}");
    assert!(!saved.contains(&"stale-0".to_string()), "{saved:?}");
    super::super::live_feed::allow_wallpaper("stale-a", false).unwrap();
}

// ---- Temperature's reading feed (slice 2) ----

use super::super::temperature_feed::Status as Reading;

/// A rig that has the facts grants and, when `sensors`, the optional sensors grant.
fn sensor_rig(sensors: bool) -> Rig {
    let mut g = vec![GRANT, GRANT_REGISTRY];
    if sensors {
        g.push(GRANT_SENSORS);
    }
    Rig::new(&g)
}

impl Rig {
    /// The scene's wish, told to the link; returns how many lines it wrote to the hub.
    fn want_sensors(&mut self, on: bool) -> usize {
        self.link.sync_sensors(on).unwrap();
        let wrote = String::from_utf8_lossy(self.link.writer_mut())
            .lines()
            .count();
        self.pump();
        wrote
    }

    /// A hub fact changes (a sensor reading, the sensors app's state), routed to the link.
    fn hub_fact(&mut self, key: &str, value: Value) {
        let outs = self.router.publish(key, value);
        self.feed(outs);
    }

    fn reading(&mut self) -> Reading {
        self.link.take_sensor_status();
        self.link.sensors.feed.status()
    }
}

const APP_STATE: &str = "module.org.foxglove.sensors.state";

#[test]
fn the_manifest_asks_for_the_sensors_grant_and_the_module_runs_without_it() {
    assert_eq!(GRANT_SENSORS, "facts.read:sensor.*");
    let lines = MANIFEST
        .lines()
        .filter(|l| l.trim() == "\"facts.read:sensor.*\",");
    assert_eq!(lines.count(), 1);
    // Optional: not granted, the module still registers and goes ready.
    let mut rig = sensor_rig(false);
    let steps = rig.connect(&keyboard());
    assert!(steps.contains(&Step::Ready), "{steps:?}");
}

#[test]
fn a_fed_temperature_reads_and_a_missing_one_never_does() {
    let mut rig = sensor_rig(true);
    rig.connect(&keyboard());
    rig.hub_fact(APP_STATE, json!("running"));
    // Nothing is asked of the hub until the scene wants it.
    assert!(!rig.link.sensors_listening());
    assert_eq!(rig.reading(), Reading::Reading);
    assert_eq!(rig.want_sensors(true), 2, "one subscribe, one list");
    assert!(rig.link.sensors_listening());
    assert_eq!(
        rig.reading(),
        Reading::Reading,
        "no value yet is not a number"
    );
    rig.hub_fact("sensor.gpu.state", json!("ok"));
    rig.hub_fact("sensor.gpu.temp_c", json!(64.0));
    assert_eq!(
        rig.reading(),
        Reading::Working {
            temp_c: 64.0,
            game: false
        }
    );
    // The card stops reporting: the value is not kept.
    rig.hub_fact("sensor.gpu.state", json!("unavailable"));
    assert_eq!(rig.reading(), Reading::Missing);
    assert_eq!(rig.reading().reading(), None);
    // Another group's facts do not count.
    rig.hub_fact("sensor.cpu.temp_c", json!(30.0));
    assert_eq!(rig.reading(), Reading::Missing);
}

#[test]
fn it_subscribes_once_unsubscribes_once_and_forgets_the_reading() {
    let mut rig = sensor_rig(true);
    rig.connect(&keyboard());
    rig.hub_fact(APP_STATE, json!("running"));
    assert_eq!(
        rig.want_sensors(false),
        0,
        "off and not wanted: nothing sent"
    );
    assert_eq!(rig.want_sensors(true), 2);
    assert_eq!(rig.want_sensors(true), 0, "told again: nothing sent twice");
    rig.hub_fact("sensor.gpu.state", json!("ok"));
    rig.hub_fact("sensor.gpu.temp_c", json!(70.0));
    assert!(rig.reading().reading().is_some());
    assert_eq!(rig.want_sensors(false), 1, "one unsubscribe");
    assert!(!rig.link.sensors_listening());
    assert_eq!(rig.want_sensors(false), 0);
    // The last value is gone, and the hub sends no more (nothing is listening).
    assert_eq!(rig.reading().reading(), None);
    rig.hub_fact("sensor.gpu.temp_c", json!(95.0));
    assert_eq!(rig.reading().reading(), None);
}

#[test]
fn a_reconnect_subscribes_again_once_and_starts_without_the_old_reading() {
    let mut rig = sensor_rig(true);
    rig.connect(&keyboard());
    rig.hub_fact(APP_STATE, json!("running"));
    rig.want_sensors(true);
    rig.hub_fact("sensor.gpu.state", json!("ok"));
    rig.hub_fact("sensor.gpu.temp_c", json!(64.0));
    assert!(rig.reading().reading().is_some());
    // The hub goes away and comes back: a fresh link on a fresh connection.
    let outs = rig.router.disconnect(rig.conn);
    drop(outs);
    rig.conn = rig.router.connect(Origin::Pipe);
    rig.link = Link::new(Vec::new(), launch());
    let steps = rig.connect(&keyboard());
    assert!(steps.contains(&Step::Ready), "{steps:?}");
    assert!(!rig.link.sensors_listening());
    assert_eq!(rig.reading().reading(), None);
    // The runner tells the wish after each message: one subscribe.
    assert_eq!(rig.want_sensors(true), 2);
    assert_eq!(rig.want_sensors(true), 0);
}

#[test]
fn without_the_grant_nothing_is_subscribed_and_it_is_said_once_only_when_asked() {
    let mut rig = sensor_rig(false);
    rig.connect(&keyboard());
    rig.link.take_log();
    // Not asked: no word.
    assert_eq!(rig.want_sensors(false), 0);
    assert!(rig.link.take_log().is_empty());
    // Asked: nothing sent, one line, once.
    assert_eq!(rig.want_sensors(true), 0);
    assert!(!rig.link.sensors_listening());
    let log = rig.link.take_log();
    assert_eq!(log.len(), 1, "{log:?}");
    assert!(log[0].contains("facts.read:sensor.*"), "{log:?}");
    assert_eq!(rig.want_sensors(true), 0);
    assert!(rig.link.take_log().is_empty());
    assert_eq!(rig.reading(), Reading::NotAllowed);
}

#[test]
fn the_sensors_apps_state_is_read_with_or_without_listening() {
    let mut rig = sensor_rig(true);
    rig.connect(&keyboard());
    // Not installed: the hub has no such module.
    assert_eq!(rig.reading(), Reading::AppOff);
    rig.hub_fact(APP_STATE, json!("running"));
    assert_eq!(rig.reading(), Reading::Reading);
    rig.want_sensors(true);
    rig.hub_fact("sensor.gpu.state", json!("ok"));
    rig.hub_fact("sensor.gpu.temp_c", json!(64.0));
    assert!(rig.reading().reading().is_some());
    // It stops: no reading, and the old value is not shown.
    rig.hub_fact(APP_STATE, json!("crash-stopped"));
    assert_eq!(rig.reading(), Reading::AppStopped);
    assert_eq!(rig.reading().reading(), None);
    rig.hub_fact(APP_STATE, json!("off"));
    assert_eq!(rig.reading(), Reading::AppOff);
}

#[test]
fn a_status_is_handed_over_only_when_it_changed() {
    let mut rig = sensor_rig(true);
    rig.connect(&keyboard());
    assert!(rig.link.take_sensor_status().is_some());
    assert!(rig.link.take_sensor_status().is_none());
    rig.hub_fact(APP_STATE, json!("running"));
    assert_eq!(rig.link.take_sensor_status(), Some(Reading::Reading));
    assert!(rig.link.take_sensor_status().is_none());
}

#[test]
fn another_group_ends_the_old_subscription_and_subscribes_to_its_own_pattern() {
    let mut rig = sensor_rig(true);
    rig.connect(&keyboard());
    rig.hub_fact(APP_STATE, json!("running"));
    assert_eq!(rig.want_sensors(true), 2);
    rig.hub_fact("sensor.gpu.state", json!("ok"));
    rig.hub_fact("sensor.gpu.temp_c", json!(64.0));
    assert!(rig.reading().reading().is_some());
    // The same group: nothing to do.
    assert!(rig.link.follow_source("gpu").unwrap());
    // A plain name that is another group: the old one ends, the readings start over.
    assert!(rig.link.follow_source("cpu").unwrap());
    assert!(!rig.link.sensors_listening());
    assert_eq!(rig.link.sensors.feed.group(), "cpu");
    assert_eq!(rig.reading().reading(), None);
    assert_eq!(
        rig.want_sensors(true),
        3,
        "the old one ended, then one subscribe and one list for cpu"
    );
    rig.hub_fact("sensor.cpu.state", json!("ok"));
    rig.hub_fact("sensor.cpu.temp_c", json!(50.0));
    assert_eq!(rig.reading().reading(), Some(50.0));
    // Something that is not a plain name is the default group, never a wider pattern.
    assert!(rig.link.follow_source("*").unwrap());
    assert_eq!(rig.link.sensors.feed.group(), "gpu");
    assert!(rig.link.follow_source("a.b").unwrap());
    assert_eq!(rig.link.sensors.feed.group(), "gpu");
}

/// #1120 slice 1: callers on Foxglove's own local API are named to the hub (`lease.holders`),
/// which merges them with the callers it routes into the one `lease_holders` fact the page and
/// Hideout's tray read. Sent on a change only; an empty list clears them.
#[test]
fn local_holders_reach_the_hubs_fact_with_the_routed_ones() {
    let (mut rig, _we) = we_rig();
    let _ = rig.router.watch_facts(vec![String::new()]);
    let key = "module.foxglove.lease_holders";
    // Not before the hub has the module.
    let mut early = Link::new(Vec::new(), launch());
    early
        .sync_local_holders(&["Render queue".into()], false)
        .unwrap();
    assert!(early.writer_mut().is_empty());
    // Local only.
    rig.link
        .sync_local_holders(&["Render queue".to_string()], false)
        .unwrap();
    rig.pump();
    assert_eq!(
        rig.fact(key),
        Some(json!({"wallpaper-engine": ["Render queue"]}))
    );
    // The same list again sends nothing.
    rig.link
        .sync_local_holders(&["Render queue".to_string()], false)
        .unwrap();
    assert!(rig.link.writer_mut().is_empty());
    // With a routed holder: one sorted list, each name once. A program outside Hideout is
    // named inside quote marks: the name is only its own word.
    let t = rig.tool_named(&["wallpaper.control"], "Arete");
    pause(&mut rig, &t, "model");
    let fact = rig.fact(key).unwrap();
    let names = fact["wallpaper-engine"].as_array().unwrap().clone();
    assert_eq!(names.len(), 2, "{fact}");
    assert!(
        names.contains(&json!("Render queue")) && names.contains(&json!("\u{201c}Arete\u{201d}"))
    );
    // None left: the local name goes, the routed one stays.
    rig.now += std::time::Duration::from_millis(200);
    rig.link.sync_local_holders(&[], false).unwrap();
    rig.pump();
    assert_eq!(
        rig.fact(key),
        Some(json!({"wallpaper-engine": ["\u{201c}Arete\u{201d}"]}))
    );
}

/// #1420: Foxglove sends `owed` (its play is owed) with `lease.holders`: true once when a play
/// failed, false after a good one, and again when only `owed` flips with the same names. The hub
/// keeps the family as `[]` meanwhile, which the page never reads as held.
#[test]
fn an_owed_play_is_told_to_the_hub_and_flips_resend() {
    let (mut rig, _we) = we_rig();
    let _ = rig.router.watch_facts(vec![String::new()]);
    let key = "module.foxglove.lease_holders";
    // What the link wrote, left in place for `pump` to feed the router.
    let sent = |rig: &mut Rig| -> Vec<Value> {
        let bytes = rig.link.writer_mut().clone();
        String::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    };
    // A failed play: owed, nobody holds it.
    rig.link.sync_local_holders(&[], true).unwrap();
    let out = sent(&mut rig);
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(out[0]["method"], "lease.holders");
    assert_eq!(
        out[0]["params"],
        json!({"family": "wallpaper-engine", "names": [], "owed": true})
    );
    rig.pump();
    assert_eq!(rig.fact(key), Some(json!({"wallpaper-engine": []})));
    // The page reads the empty family as nobody holding it.
    assert!(we_holders(&json!({"wallpaper-engine": []})).is_empty());
    // The same again is sent once only.
    rig.link.sync_local_holders(&[], true).unwrap();
    assert!(rig.link.writer_mut().is_empty());
    // A good play: owed false with the same (empty) names is a change and goes out.
    rig.now += std::time::Duration::from_millis(200);
    rig.link.sync_local_holders(&[], false).unwrap();
    let out = sent(&mut rig);
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(out[0]["params"]["owed"], false);
    rig.pump();
    assert_eq!(rig.fact(key), None);
    // An owed flip with the same non-empty names also resends.
    rig.now += std::time::Duration::from_millis(200);
    rig.link
        .sync_local_holders(&["Render queue".to_string()], false)
        .unwrap();
    rig.pump();
    rig.now += std::time::Duration::from_millis(200);
    rig.link
        .sync_local_holders(&["Render queue".to_string()], true)
        .unwrap();
    let out = sent(&mut rig);
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(out[0]["params"]["owed"], true);
    assert_eq!(out[0]["params"]["names"], json!(["Render queue"]));
}

/// #1420: the owed fact changes on its own (the play fails after the leases are gone), so the
/// runner must be woken by it, like by the reasons and the local holders.
#[test]
fn the_runner_wakes_on_the_owed_fact() {
    use crate::foxglove::wallpaper_sync as ws;
    let keys: Vec<&str> = super::runner::GUARD_FACTS.iter().map(|(k, _)| *k).collect();
    assert_eq!(keys, [ws::PAUSED_BY, ws::LOCAL_HOLDERS, ws::PLAY_OWED]);
}

/// #1420: an older hub (before 1.23) reads `lease.holders` by field and answers `{}`: nothing
/// changes, nothing is logged, and the same state is not sent again.
#[test]
fn an_older_hub_answering_empty_to_owed_changes_nothing() {
    let (mut rig, _we) = we_rig();
    rig.link.sync_local_holders(&[], true).unwrap();
    let sent = String::from_utf8(std::mem::take(rig.link.writer_mut())).unwrap();
    let req: Value = serde_json::from_str(sent.lines().next().unwrap()).unwrap();
    let old = json!({"jsonrpc":"2.0","id":req["id"],"result":{}});
    let step = rig.link.line(&old.to_string()).unwrap();
    assert_eq!(step, Step::Nothing);
    assert!(rig.link.take_log().is_empty());
    rig.link.sync_local_holders(&[], true).unwrap();
    assert!(rig.link.writer_mut().is_empty());
}

/// #1420: an empty `wallpaper-engine` family in the hub's fact is never "held" on the page: no
/// "paused by", no Resume, and the page's own owed line is what shows.
#[test]
fn an_empty_family_in_the_fact_never_reads_as_held() {
    let mut rig = Rig::new(&[GRANT]);
    rig.link = Link::new(Vec::new(), launch()).with_wallpaper(we_probe);
    let facts = board();
    rig.connect(&facts);
    let line = json!({"jsonrpc":"2.0","method":"facts.changed","params":
        {"subscription":1,"key":"module.foxglove.lease_holders",
         "value":{"wallpaper-engine": []}}})
    .to_string();
    rig.link.line(&line).unwrap();
    rig.link
        .refresh_panels(&facts.list(FACTS), STOPPED_NONE)
        .unwrap();
    let shown = rig.link.shown.clone().unwrap();
    assert!(
        said(&shown, "No app is pausing your wallpapers"),
        "nobody holds it"
    );
    assert!(!said(&shown, "paused by"));
}

/// A local caller's own name is untrusted text: control and direction characters go, 32 characters
/// at most, "An app" when it gave none.
#[test]
fn a_local_callers_name_is_cleaned() {
    use crate::foxglove::api::clean_client_name as clean;
    assert_eq!(clean("Render queue"), "Render queue");
    assert_eq!(clean(""), "An app");
    assert_eq!(clean("\u{202e}\n\t"), "An app");
    assert_eq!(clean("evil\u{202e}\nname\u{200b}"), "evilname");
    let long = clean(&"x".repeat(80));
    assert_eq!(long.chars().count(), 32);
    assert!(long.ends_with('\u{2026}'));
    assert_eq!(clean("a   b"), "a b");
}

/// An older hub refuses `lease.holders`: said once, nothing breaks.
#[test]
fn an_older_hub_refusing_lease_holders_is_logged_once() {
    let (mut rig, _we) = we_rig();
    rig.link
        .sync_local_holders(&["A".to_string()], false)
        .unwrap();
    let sent = String::from_utf8(std::mem::take(rig.link.writer_mut())).unwrap();
    let req: Value = serde_json::from_str(sent.lines().next().unwrap()).unwrap();
    assert_eq!(req["method"], "lease.holders");
    assert_eq!(
        req["params"],
        json!({"family": "wallpaper-engine", "names": ["A"], "owed": false})
    );
    // A rate-limited answer (not "no such method") clears the memory: the next message resends.
    let limited =
        json!({"jsonrpc":"2.0","id":req["id"],"error":{"code":8,"message":"rate limited"}});
    rig.link.line(&limited.to_string()).unwrap();
    rig.link
        .sync_local_holders(&["A".to_string()], false)
        .unwrap();
    let sent = String::from_utf8(std::mem::take(rig.link.writer_mut())).unwrap();
    let req: Value = serde_json::from_str(sent.lines().next().unwrap()).unwrap();
    assert_eq!(req["method"], "lease.holders");
    let mut last = req;
    for names in [vec!["A".to_string(), "B".to_string()], vec![]] {
        let no =
            json!({"jsonrpc":"2.0","id":last["id"],"error":{"code":-32601,"message":"no method"}});
        rig.link.line(&no.to_string()).unwrap();
        rig.link.sync_local_holders(&names, false).unwrap();
        let sent = String::from_utf8(std::mem::take(rig.link.writer_mut())).unwrap();
        last = serde_json::from_str(sent.lines().next().unwrap()).unwrap();
    }
    let no = json!({"jsonrpc":"2.0","id":last["id"],"error":{"code":-32601,"message":"no method"}});
    rig.link.line(&no.to_string()).unwrap();
    let log = rig.link.take_log();
    assert_eq!(log.len(), 1, "{log:?}");
}

/// #1377: `scene.status` and `lights.status` are reads; `scene.start` needs `lighting.write`. A
/// caller holding only `devices.read` can read, is refused the start by the router, and the app
/// never sees the refused call; with the grant the call arrives with its params.
#[test]
fn scene_start_is_behind_lighting_write_and_the_reads_are_not() {
    let counting = std::sync::Arc::new(Counting::default());
    let mut rig = Rig::with_devices(&granted_all(), counting.clone());
    rig.connect(&keyboard());
    let reader = rig.tool(&["devices.read"]);
    for m in ["scene.status", "lights.status"] {
        let r = rig.call(&reader, m, json!({}));
        assert_eq!(r["result"]["served"], json!(m), "{r}");
    }
    let before = counting.seen.lock().unwrap().len();
    let r = rig.call(&reader, "scene.start", json!({"look": "temperature"}));
    assert!(r["error"].is_object(), "{r}");
    assert_eq!(
        counting.seen.lock().unwrap().len(),
        before,
        "never reached the app"
    );
    let writer = rig.tool(&["devices.read", "lighting.write"]);
    let r = rig.call(&writer, "scene.start", json!({"look": "temperature"}));
    assert_eq!(r["result"]["served"], json!("scene.start"), "{r}");
}
