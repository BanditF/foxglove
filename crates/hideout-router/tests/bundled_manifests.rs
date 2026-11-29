// SPDX-License-Identifier: MIT
//! Every app this repository ships, found in the tree and loaded from its own manifest with
//! everything it asks for allowed, writes every status and offers every channel it does without
//! the rule "asked and not allowed is off" (contract §6.4, v1.26). Window-free.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use hideout_contract::capability::{Capability, Holder, Source};
use hideout_contract::module::{Context, Module};
use hideout_router::{ConnId, ModuleEntry, Origin, Out, Router, Settings};
use serde_json::{json, Value};

/// The folders apps ship from, and whether the hub takes an app there for its own.
const ROOTS: &[(&str, bool)] = &[("app", false), ("crates", true), ("examples", false)];

/// Folders under [`ROOTS`] that hold no shipped app: builds, copied sources and test fixtures.
const NOT_SHIPPED: &[&str] = &["node_modules", "target", "tests", "vendor"];

/// The least the tree ships. Fewer means an app or a declaration is no longer looked at.
const APPS_AT_LEAST: usize = 8;
const STATUSES_AT_LEAST: usize = 4;
const CHANNELS_AT_LEAST: usize = 1;

/// Every `module.toml` under `dir`, outside [`NOT_SHIPPED`].
fn manifests(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("folder") {
        let entry = entry.expect("entry");
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().expect("file type").is_dir() {
            if !name.starts_with('.') && !NOT_SHIPPED.contains(&name.as_str()) {
                manifests(&entry.path(), found);
            }
        } else if name == "module.toml" {
            found.push(entry.path());
        }
    }
}

fn parse(path: &Path) -> Module {
    let text = std::fs::read_to_string(path)
        .expect("manifest file")
        .replace("@VERSION@", "0.1.0")
        .replace("@EXE@", "C:/x/app.exe");
    Module::parse(&text, &Context::default()).unwrap_or_else(|e| panic!("{path:?}: {e:?}"))
}

fn sends(out: &[Out], to: ConnId) -> Vec<Value> {
    out.iter()
        .filter_map(|o| match o {
            Out::Send(c, v) if *c == to => Some(v.clone()),
            _ => None,
        })
        .collect()
}

fn request(r: &mut Router, c: ConnId, n: u32, method: &str, params: Value) -> Value {
    let m = json!({"jsonrpc": "2.0", "id": n, "method": method, "params": params});
    sends(&r.receive(c, &m.to_string(), Instant::now()), c).remove(0)
}

/// Each pattern of `patterns` as one key it covers, sorted, without repeats.
fn keys(patterns: impl Iterator<Item = String>) -> Vec<String> {
    let mut keys: Vec<String> = patterns.map(|p| p.replace('*', "x")).collect();
    keys.sort();
    keys.dedup();
    keys
}

#[test]
fn every_shipped_app_writes_and_offers_what_it_declares_when_all_it_asks_is_allowed() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut apps = Vec::new();
    for (root, own) in ROOTS {
        let mut found = Vec::new();
        manifests(&repo.join(root), &mut found);
        assert!(!found.is_empty(), "no app found under {root}");
        apps.extend(found.into_iter().map(|path| (path, *own)));
    }
    assert!(apps.len() >= APPS_AT_LEAST, "{apps:?}");

    let mut statuses = BTreeSet::new();
    let mut offered = 0;
    for (path, own) in apps {
        let m = parse(&path);
        let at = path.display();
        let holder = if own {
            Holder::FirstParty
        } else {
            Holder::ThirdParty(Source::Sideload)
        };
        let provided = |prefix: &str| -> Vec<String> {
            m.provides
                .iter()
                .filter_map(|p| p.strip_prefix(prefix))
                .map(String::from)
                .collect()
        };
        let asked: Vec<String> = m.permissions.iter().map(Capability::to_string).collect();
        let facts = provided("facts:");
        let written = asked
            .iter()
            .filter_map(|p| p.strip_prefix("facts.write:"))
            .map(String::from);
        let writes = keys(facts.clone().into_iter().chain(written));
        let channels = provided("channel:");
        statuses.extend(writes.iter().cloned());
        offered += channels.len();

        let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
        r.add_module(ModuleEntry {
            id: m.id.clone(),
            name: m.name.clone(),
            holder,
            granted: asked,
            catalog_provide: own.then(Vec::new),
            channel_risk: BTreeMap::new(),
            activate_on_call: false,
            panels: None,
            settings_dir: String::new(),
            data_dir: String::new(),
            registered_version: Some(m.version.clone()),
        });
        r.apply_manifest(&m);
        r.set_token(&m.id, "tok");
        let c = r.connect(Origin::Pipe);
        let init = json!({"id": m.id, "version": m.version, "instance": "i", "token": "tok",
            "hub": "1.5", "api": {}});
        let out = request(&mut r, c, 0, "initialize", init);
        assert!(out.get("result").is_some(), "{at}: {out}");
        let reg = json!({"methods": [], "facts": facts, "channels": channels, "apis": {}});
        let out = request(&mut r, c, 1, "module.register", reg);
        assert_eq!(out["result"]["rejected"], json!([]), "{at}: {out}");
        let ready = r#"{"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}"#;
        r.receive(c, ready, Instant::now());

        for key in &writes {
            let set = json!({"key": key, "value": true});
            let out = request(&mut r, c, 2, "facts.set", set);
            assert!(out.get("result").is_some(), "{at} {key}: {out}");
        }
    }
    assert!(statuses.len() >= STATUSES_AT_LEAST, "{statuses:?}");
    assert!(offered >= CHANNELS_AT_LEAST, "{offered} channels");
}
