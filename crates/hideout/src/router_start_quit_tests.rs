//! (v1.44) The hub's side of `stop_with_app` at a quit, window-free and mock-only: what
//! `router_start` registers with the shell, and what the registered stop does with the router's
//! list. A fake runner stands in for every program and port; the record lives in a scratch
//! folder under the build target. What must hold:
//! - `start` registers the quit stop, and only where local services exist;
//! - the registered stop stops the service the hub started, for an app whose grant still holds;
//! - it stops nothing for an app whose grant was taken back or whose version was withdrawn.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hideout_contract::capability::Holder;
use hideout_contract::module::{Context, LaunchAddress, Module};
use hideout_router::server::Hub;
use hideout_router::{ModuleEntry, Router, Settings};
use hideout_services::local::{LocalServices, Owner, QuitStop, Runner, Started};

const APP: &str = "org.example.bench";
const MANIFEST: &str = r#"
id = "org.example.bench"
name = "Example Bench"
version = "1.0.0"
kind = "service"
family = "third-party"
hub = "1.16"
run = ["bench.exe"]
permissions = ["local.service:model-server"]

[[local_service]]
id = "model-server"
name = "Model Server"
start = [['%USERPROFILE%\tool\tool.exe', "server", "start"]]
stop = [['%USERPROFILE%\tool\tool.exe', "server", "stop"]]
health = "http://127.0.0.1:41234/api/models"
stop_with_app = true
"#;

#[derive(Default)]
struct Pc {
    up: bool,
    ran: Vec<String>,
}

struct Fake(Arc<Mutex<Pc>>);
struct Done;
impl Started for Done {
    fn wait(&mut self, _limit: Duration) -> Option<i64> {
        Some(0)
    }
}

impl Runner for Fake {
    fn var(&self, name: &str) -> Option<String> {
        match name {
            "USERPROFILE" => Some(r"C:\Users\someone".into()),
            "SystemRoot" => Some(r"C:\Windows".into()),
            _ => None,
        }
    }
    fn canonical(&self, path: &Path) -> Option<std::path::PathBuf> {
        Some(path.to_path_buf())
    }
    fn exists(&self, program: &Path) -> bool {
        program.ends_with(r"tool\tool.exe")
    }
    fn spawn(&self, program: &Path, args: &[String]) -> io::Result<Box<dyn Started>> {
        let mut pc = self.0.lock().unwrap();
        pc.ran
            .push(format!("{} {}", program.display(), args.join(" ")));
        if args.last().map(String::as_str) == Some("stop") {
            pc.up = false;
        }
        Ok(Box::new(Done))
    }
    fn healthy(&self, _address: &LaunchAddress, _limit: Duration) -> bool {
        self.0.lock().unwrap().up
    }
    fn pause(&self, _d: Duration) {}
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn boot(&self) -> u64 {
        0
    }
    fn port_owner(&self, _address: &LaunchAddress) -> Option<Owner> {
        self.0
            .lock()
            .unwrap()
            .up
            .then_some(Owner { pid: 7, created: 7 })
    }
}

fn hub(granted: &[&str]) -> Hub {
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.add_module(ModuleEntry {
        id: APP.into(),
        name: "Example Bench".into(),
        holder: Holder::FirstParty,
        granted: granted.iter().map(|s| s.to_string()).collect(),
        catalog_provide: Some(vec![]),
        channel_risk: BTreeMap::new(),
        activate_on_call: false,
        panels: None,
        settings_dir: String::new(),
        data_dir: String::new(),
        registered_version: None,
    });
    router.apply_manifest(&Module::parse(MANIFEST, &Context::default()).unwrap());
    let (events, rx) = mpsc::channel();
    std::mem::forget(rx);
    Hub::new(router, events)
}

/// A local service the hub started (its record names process 7), up, in a scratch folder.
fn started(name: &str) -> (LocalServices, Arc<Mutex<Pc>>) {
    let dir = crate::scratch::temp_dir().join(format!("quit-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let record = dir.join("local-services.json");
    std::fs::write(
        &record,
        r#"{"boot": 0, "started": [{"module": "org.example.bench", "service": "model-server",
            "owner": {"pid": 7, "created": 7}}]}"#,
    )
    .unwrap();
    let pc = Arc::new(Mutex::new(Pc {
        up: true,
        ran: Vec::new(),
    }));
    (LocalServices::new(Arc::new(Fake(pc.clone())), record), pc)
}

#[test]
fn the_hub_registers_a_quit_stop_with_local_services_and_start_calls_it() {
    let h = hub(&["local.service:model-server"]);
    let before = hideout_shell::session_end::quit_stops();
    super::register_quit_stop(&h, None);
    assert_eq!(
        hideout_shell::session_end::quit_stops(),
        before,
        "none on a lab hub"
    );
    let (local, _pc) = started("reg");
    super::register_quit_stop(&h, Some(local));
    assert_eq!(hideout_shell::session_end::quit_stops(), before + 1);
    // `start` is what calls it: removing that call fails here.
    let src = include_str!("router_start.rs");
    assert_eq!(
        src.matches(concat!("register_quit_stop(", "&hub, local.clone())"))
            .count(),
        1
    );
}

#[test]
fn the_registered_stop_stops_what_the_hub_started() {
    let (local, pc) = started("stops");
    let h = hub(&["local.service:model-server"]);
    let done = super::quit_stop(&h, &local, Duration::from_secs(5));
    assert_eq!(done, [(format!("{APP}/model-server"), QuitStop::Stopped)]);
    assert!(!pc.lock().unwrap().up);
    assert_eq!(pc.lock().unwrap().ran.len(), 1);
}

#[test]
fn it_stops_nothing_for_an_app_whose_grant_is_gone_or_whose_version_was_withdrawn() {
    // The user took the permission back.
    let (local, pc) = started("grant");
    let h = hub(&[]);
    assert!(super::quit_stop(&h, &local, Duration::from_secs(5)).is_empty());
    assert!(pc.lock().unwrap().up && pc.lock().unwrap().ran.is_empty());
    // The version was withdrawn.
    let (local, pc) = started("revoked");
    let h = hub(&["local.service:model-server"]);
    h.act(|r| r.revoke(APP, "1.0.0", "withdrawn"));
    assert!(super::quit_stop(&h, &local, Duration::from_secs(5)).is_empty());
    assert!(pc.lock().unwrap().up && pc.lock().unwrap().ran.is_empty());
}
