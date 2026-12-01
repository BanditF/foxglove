// SPDX-License-Identifier: MIT
//! #1534: what a launch and an Allow tell the router from their own read of the registry. Grants
//! the file no longer holds are dropped, what the app asks for is taken in the same step, and a
//! read older than one the router took meanwhile only adds. Nothing is started: a launched app
//! here was never allowed to run and its program is gone by the time the launch looks for it.

use super::*;
use hideout_router::{Asked, Origin, Out, Router, Settings};
use serde_json::{json, Value};

const AT: &str = "2026-11-28T10:00:00Z";
const ID: &str = "example.lab.narrow";
const NOTIFY: &str = "hub.notify";
const READ: &str = "facts.read:sensor.*";
const WRITE: &str = "facts.write:weather.*";

/// The launch seam is process-wide, and every launch and Allow here passes it.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Sets the seam for this test's own thread: other tests launch at the same time.
fn hook_here(f: impl Fn(&str) + Send + Sync + 'static) {
    let here = std::thread::current().id();
    set_launch_hook(Some(Box::new(move |at| {
        if std::thread::current().id() == here {
            f(at);
        }
    })));
}

/// An adopted app that provides `weather.*`, in a hub folder of its own in temp.
struct App {
    base: PathBuf,
}

impl App {
    fn new(tag: &str) -> Arc<App> {
        let name = format!("hideout-narrow-{}-{tag}", std::process::id());
        let base = crate::scratch::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&base);
        for d in ["home", "install", "manifest"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        std::fs::write(base.join("install").join("app.exe"), b"not a program").unwrap();
        Arc::new(App { base })
    }

    fn home(&self) -> PathBuf {
        self.base.join("home")
    }

    fn registry(&self) -> Registry {
        Registry::open(&self.home(), false).unwrap()
    }

    /// Registers the app, or its update, asking for `asks`.
    fn asks(&self, asks: &[&str]) -> Registry {
        let exe = self.base.join("install").join("app.exe");
        let run = exe.display().to_string().replace('\\', "/");
        let asks: Vec<String> = asks.iter().map(|a| format!("\"{a}\"")).collect();
        let folder = self.base.join("manifest");
        std::fs::write(
            folder.join("module.toml"),
            format!(
                "id = \"{ID}\"\nname = \"Narrow\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
                 family = \"arete\"\nhub = \"1.0\"\nrun = ['{run}']\napi = {{ arete = \"1.0\" }}\n\
                 provides = [\"facts:weather.*\"]\npermissions = [{}]\n",
                asks.join(", ")
            ),
        )
        .unwrap();
        let mut reg = self.registry();
        reg.register_adopted(&folder, AT, &|_, _| Ok(())).unwrap();
        reg
    }

    fn remove_program(&self) {
        std::fs::remove_file(self.base.join("install").join("app.exe")).unwrap();
    }

    /// A running hub's router, loaded from the registry as it is now.
    fn hub(&self) -> Hub {
        let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
        r.set_launch_check(Box::new(|_, _| Ok(())));
        r.load_registry(&self.registry());
        let (events, rx) = mpsc::channel();
        std::mem::forget(rx);
        Hub::new(r, events)
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// Connects as the app and writes a fact it provides: whether the router took it.
fn may_write(hub: &Hub) -> bool {
    let mut took = false;
    hub.act(|r| {
        let now = Instant::now();
        r.set_token(ID, "tok");
        let c = r.connect(Origin::Bridged(ID.to_string()));
        let call = |r: &mut Router, id: u64, method: &str, params: Value| {
            let m = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
            let out = r.receive(c, &m.to_string(), now);
            out.iter().any(|o| {
                matches!(o, Out::Send(to, v)
                    if *to == c && v.get("id") == Some(&json!(id)) && v.get("result").is_some())
            })
        };
        let init = json!({"id":ID,"version":"1.0.0","instance":"i","token":"tok","hub":"1.5",
            "api":{"arete":"1.0"}});
        assert!(call(r, 0, "initialize", init), "initialize");
        let lists = json!({"methods":[],"facts":["weather.*"],"channels":[],"apis":{}});
        assert!(call(r, 1, "module.register", lists), "module.register");
        let ready = r#"{"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}"#;
        r.receive(c, ready, now);
        let set = json!({"key":"weather.temp","value":21});
        took = call(r, 2, "facts.set", set);
        r.disconnect(c);
        Vec::new()
    });
    took
}

fn grants(hub: &Hub) -> Vec<String> {
    hub.read(|r| r.module_grants(ID))
}

/// The router holds `items` for the app, as after an earlier Allow.
fn holds(hub: &Hub, items: &[&str]) {
    let items: Vec<String> = items.iter().map(|i| i.to_string()).collect();
    hub.act(|r| r.set_module_grants(ID, items));
}

/// The user's Allow of `chosen` against the list shown now.
fn allow(app: &App, hub: &Hub, chosen: &str) {
    let list = app.registry().permission_list(ID).unwrap();
    let chosen = [chosen.to_string()];
    let out = grant_listed_in(&app.home(), hub, ID, list.code(), &chosen, &[], "dialog").unwrap();
    assert_eq!(out.granted, chosen);
}

/// While a launch or an Allow is at `stage`, the app is updated to ask to write too, and the
/// router takes that newer read, as from the file watch.
fn update_at(stage: &'static str, app: &Arc<App>, hub: &Hub, then: fn(&App)) {
    let (app, hub) = (app.clone(), hub.clone());
    hook_here(move |at| {
        if at == stage {
            let seq = hub.read(|r| r.asked_seq());
            let asked = Asked::read(&app.asks(&[NOTIFY, WRITE]));
            hub.act(|r| {
                r.set_asked(asked, seq);
                Vec::new()
            });
            then(&app);
        }
    });
}

#[test]
fn a_launch_narrows_the_router_to_its_read() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let app = App::new("launch");
    app.asks(&[NOTIFY]);
    let hub = app.hub();
    let sup = Supervisor::start(&app.home(), hub.clone());
    holds(&hub, &[NOTIFY]);
    assert!(may_write(&hub), "an app that never asked to write");

    // The file no longer holds the grant, and the app now asks to write: no watch has run.
    app.asks(&[NOTIFY, WRITE]);
    app.remove_program();
    assert!(sup.launch_checked(ID, None, true).is_err());
    assert!(grants(&hub).is_empty(), "{:?}", grants(&hub));
    assert!(!may_write(&hub), "asked and not allowed");
}

#[test]
fn a_launchs_read_does_not_narrow_a_later_allow() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let app = App::new("launch-allow");
    app.asks(&[NOTIFY]);
    let hub = app.hub();
    let sup = Supervisor::start(&app.home(), hub.clone());

    // The user allows the item after the launch read the file, which held no grant.
    let later = hub.clone();
    hook_here(move |at| {
        if at == "asked-read" {
            holds(&later, &[NOTIFY]);
        }
    });
    app.remove_program();
    let started = sup.launch_checked(ID, None, true);
    set_launch_hook(None);
    assert!(started.is_err());
    assert_eq!(grants(&hub), [NOTIFY]);
}

#[test]
fn a_launchs_older_read_only_adds_to_what_is_asked() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let app = App::new("launch-older");
    app.asks(&[NOTIFY]);
    let hub = app.hub();
    let sup = Supervisor::start(&app.home(), hub.clone());
    assert!(may_write(&hub), "an app that never asked to write");

    update_at("asked-read", &app, &hub, App::remove_program);
    let started = sup.launch_checked(ID, None, true);
    set_launch_hook(None);
    assert!(started.is_err());
    assert!(
        !may_write(&hub),
        "the launch's older read replaced the list"
    );
}

#[test]
fn an_allow_narrows_the_router_to_its_read() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let app = App::new("allow");
    app.asks(&[NOTIFY, READ]);
    let hub = app.hub();
    allow(&app, &hub, NOTIFY);
    assert_eq!(grants(&hub), [NOTIFY]);
    assert!(may_write(&hub), "an app that never asked to write");

    // The file no longer holds the first grant, and the app now asks to write: no watch has
    // run. The next Allow carries neither along.
    let mut reg = app.asks(&[NOTIFY, READ, WRITE]);
    reg.revoke_items(ID, Some(&[NOTIFY.to_string()])).unwrap();
    allow(&app, &hub, READ);
    assert_eq!(grants(&hub), [READ]);
    assert!(!may_write(&hub), "asked and not allowed");
}

#[test]
fn an_allows_older_read_only_adds_to_what_is_asked() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let app = App::new("allow-older");
    app.asks(&[NOTIFY]);
    let hub = app.hub();
    assert!(may_write(&hub), "an app that never asked to write");

    update_at("allow-read", &app, &hub, |_| {});
    allow(&app, &hub, NOTIFY);
    set_launch_hook(None);
    assert_eq!(grants(&hub), [NOTIFY]);
    assert!(!may_write(&hub), "the Allow's older read replaced the list");
}
