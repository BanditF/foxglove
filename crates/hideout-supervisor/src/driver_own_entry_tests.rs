// SPDX-License-Identifier: MIT
//! #1640: what the router holds of an app's catalog entry follows the installed copy, after an
//! accepted source list and at each start. The app's program is missing, so nothing is started;
//! keys are made per run.

use super::*;
use foxglove_plugin_trust::{sha256_hex, sign};
use hideout_contract::module::Visibility;
use hideout_router::{Origin, Out, Router, Settings};
use serde_json::{json, Value};

const ID: &str = "example.test.app";
const NOW: &str = "2026-12-01T12:00:00Z";
const BOTH: &[&str] = &["mine.*", "extra.*"];

struct Fx {
    home: PathBuf,
    secret: String,
}

impl Fx {
    /// A hub folder with one source and the app installed from it as `version`; each of
    /// `versions` has a folder.
    fn new(tag: &str, version: &str, previous: Option<&str>, versions: &[&str]) -> Fx {
        let name = format!("hideout-own-entry-{}-{tag}", std::process::id());
        let home = crate::scratch::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let k = sign::keygen(Some(String::new())).unwrap();
        std::fs::write(
            home.join("hideout.toml"),
            format!(
                "[[trust.anchors]]\nid = \"test-user\"\nkind = \"user\"\nkey = \"{}\"\n\
                 scope = [\"example.test.*\"]\n\n[[sources]]\nid = \"mine\"\nkind = \"catalog\"\n\
                 visibility = \"private\"\nurl = \"https://catalog.example.invalid/c.json\"\n\
                 anchor = \"test-user\"\n",
                k.public_base64
            ),
        )
        .unwrap();
        for v in versions {
            let dir = home.join("modules").join(ID).join(v);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("module.toml"), manifest(v)).unwrap();
        }
        let mut reg = Registry::open(&home, false).unwrap();
        let record = json!({
            "version": version, "kind": "service", "family": "third-party",
            "visibility": "private", "source": "mine", "anchor": "test-user", "installed": NOW,
            "files": files(version), "previous": previous,
            "granted": ["provide:mine.*", "provide:extra.*"],
        });
        reg.inventory
            .modules
            .insert(ID.into(), serde_json::from_value(record).unwrap());
        reg.inventory.save(&home.join("inventory.json")).unwrap();
        reg.set_enabled(ID, true).unwrap();
        Fx {
            home,
            secret: k.secret,
        }
    }

    /// Stores a source list with one entry for each of `listed`: `(version, method areas)`.
    fn accept(&self, listed: &[(&str, &[&str])]) {
        let modules: Vec<Value> = listed
            .iter()
            .map(|(v, provide)| {
                json!({"id": ID, "version": v, "sha256": "00", "files": files(v),
                       "provide": provide})
            })
            .collect();
        let doc = json!({
            "format": "hideout-catalog-v1", "epoch": 0, "sequence": 1,
            "expires": "2099-01-01T00:00:00Z", "modules": modules, "revocations": [],
        });
        let bytes = serde_json::to_vec_pretty(&doc).unwrap();
        let key = sign::load_secret(&self.secret, Some(String::new())).unwrap();
        let signature = sign::sign(&key, &bytes).unwrap();
        let mut reg = Registry::open(&self.home, false).unwrap();
        reg.accept_catalog(
            &bytes,
            &signature,
            "test-user",
            "mine",
            Visibility::Private,
            NOW,
        )
        .unwrap();
    }

    /// A supervisor over a router loaded from the folder as it reads now (the hub's start).
    fn start(&self) -> (Supervisor, Hub) {
        let mut router = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
        router.load_registry(&Registry::open_from_env(&self.home).unwrap());
        let (events, rx) = mpsc::channel();
        std::mem::forget(rx);
        let hub = Hub::new(router, events);
        (Supervisor::start(&self.home, hub.clone()), hub)
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn manifest(version: &str) -> String {
    format!(
        "id = \"{ID}\"\nname = \"Example\"\nversion = \"{version}\"\nkind = \"service\"\n\
         family = \"third-party\"\nhub = \"1.0\"\nrun = [\"missing.exe\"]\n"
    )
}

fn files(version: &str) -> BTreeMap<String, String> {
    let hash = sha256_hex(manifest(version).as_bytes());
    BTreeMap::from([("module.toml".to_string(), hash)])
}

/// The app connects and registers `mine.go` and `extra.go`: the ones the router refuses.
fn refused(hub: &Hub) -> Vec<String> {
    let mut rejected = Vec::new();
    hub.act(|r| {
        r.set_token(ID, "tok");
        let now = Instant::now();
        let c = r.connect(Origin::Bridged(ID.to_string()));
        let init = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
            "id":ID,"version":"0.5.0","instance":"i","token":"tok","hub":"1.5"}});
        r.receive(c, &init.to_string(), now);
        let lists = json!({"jsonrpc":"2.0","id":1,"method":"module.register","params":{
            "methods":["mine.go","extra.go"],"facts":[],"channels":[],"apis":{}}});
        for o in r.receive(c, &lists.to_string(), now) {
            if let Out::Send(to, v) = o {
                if to == c && v["id"] == 1 {
                    let items = v["result"]["rejected"].as_array().expect("registered");
                    rejected = items
                        .iter()
                        .map(|i| i["item"].as_str().unwrap().to_string())
                        .collect();
                }
            }
        }
        r.disconnect(c);
        Vec::new()
    });
    rejected
}

#[test]
fn an_accepted_source_list_gives_the_app_its_methods() {
    let fx = Fx::new("accepted", "0.5.0", None, &["0.5.0"]);
    let (sup, hub) = fx.start();
    assert_eq!(refused(&hub), ["mine.go", "extra.go"]);
    fx.accept(&[("0.5.0", BOTH)]);
    sup.catalog_accepted();
    assert!(refused(&hub).is_empty());
}

#[test]
fn a_start_that_passes_its_check_gives_the_app_its_methods() {
    let fx = Fx::new("again", "0.5.0", None, &["0.5.0"]);
    let (sup, hub) = fx.start();
    // Stored without the supervisor hearing of it: only the start reads it.
    fx.accept(&[("0.5.0", BOTH)]);
    assert_eq!(refused(&hub), ["mine.go", "extra.go"]);
    let why = sup.launch(ID, None).unwrap_err();
    assert!(why.starts_with(NOT_INSTALLED), "{why}");
    assert!(refused(&hub).is_empty());
}

#[test]
fn the_copy_gone_back_to_has_its_own_entrys_methods_only() {
    let fx = Fx::new("back", "0.5.0", Some("0.4.2"), &["0.4.2", "0.5.0"]);
    fx.accept(&[("0.4.2", &["mine.*"]), ("0.5.0", BOTH)]);
    let (sup, hub) = fx.start();
    assert!(refused(&hub).is_empty());
    let mut reg = Registry::open_from_env(&fx.home).unwrap();
    assert_eq!(reg.roll_back(ID).unwrap(), "0.4.2");
    let why = sup.launch(ID, None).unwrap_err();
    assert!(why.starts_with(NOT_INSTALLED), "{why}");
    assert_eq!(refused(&hub), ["extra.go"]);
}

/// Runs a start and reads the reason the app's card gets.
fn card_reason(sup: &Supervisor, hub: &Hub) -> String {
    sup.run(vec![Cmd::Launch { id: ID.into() }]);
    let mut said = String::new();
    hub.act(|r| {
        let fact = r.fact(&format!("module.{ID}.reason"));
        said = fact.and_then(Value::as_str).unwrap_or_default().to_string();
        Vec::new()
    });
    said
}

#[test]
fn a_refused_start_says_whether_the_source_could_be_asked() {
    let fx = Fx::new("reason", "0.5.0", None, &["0.5.0"]);
    let (sup, hub) = fx.start();
    assert_eq!(card_reason(&sup, &hub), crate::words::NOT_CHECKED);
    fx.accept(&[("0.4.2", BOTH)]);
    assert_eq!(card_reason(&sup, &hub), crate::words::NOT_LISTED);
}

#[test]
fn withdrawn_diagnostics_read_the_kept_version_as_it_is_now() {
    let fx = Fx::new("diag", "0.5.0", Some("0.4.2"), &["0.4.2", "0.5.0"]);
    let (sup, _hub) = fx.start();
    let withdrawal = Withdrawal {
        version: "0.5.0".into(),
        reason: String::new(),
        source: "mine".into(),
        at: None,
        leases_ended: 0,
        last_check: None,
    };
    let mut all = sup.0.withdrawals.lock().unwrap();
    all.insert(ID.into(), withdrawal);
    drop(all);
    let says = |what: &str| {
        let text = sup.diagnostics(ID, "0.3");
        assert!(text.contains(&format!("0.4.2 ({what}")), "{text}");
    };
    says("its source's list isn't loaded; not offered)");
    fx.accept(&[("0.5.0", BOTH)]);
    says("not listed by its source; not offered)");
    fx.accept(&[("0.4.2", BOTH), ("0.5.0", BOTH)]);
    says("not withdrawn; Go back offered)");
}
