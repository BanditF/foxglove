// SPDX-License-Identifier: MIT
//! Every app this repository ships, loaded from its own manifest with everything it asks for
//! allowed, writes every status and offers every channel it does without the rule "asked and
//! not allowed is off" (contract §6.4, v1.26). Window-free.

use std::collections::BTreeMap;
use std::time::Instant;

use hideout_contract::capability::{Capability, Holder, Source};
use hideout_contract::module::{Context, Module};
use hideout_router::{ConnId, ModuleEntry, Origin, Out, Router, Settings};
use serde_json::{json, Value};

/// One shipped app: its folder, its manifest, who the hub takes it for, and what the manifest
/// says it writes (one key per pattern) and offers.
struct Shipped {
    folder: &'static str,
    manifest: &'static str,
    holder: Holder,
    writes: &'static [&'static str],
    channels: &'static [&'static str],
}

const ADOPTED: Holder = Holder::ThirdParty(Source::Sideload);

const APPS: &[Shipped] = &[
    Shipped {
        folder: "app/src/foxglove/hub_link",
        manifest: include_str!("../../../app/src/foxglove/hub_link/module.toml"),
        holder: ADOPTED,
        writes: &["keyboard.x"],
        channels: &[],
    },
    Shipped {
        folder: "plugin-broadcast-status",
        manifest: include_str!("../../plugin-broadcast-status/module.toml"),
        holder: Holder::FirstParty,
        writes: &["broadcast.x"],
        channels: &[],
    },
    Shipped {
        folder: "plugin-focus-timer",
        manifest: include_str!("../../plugin-focus-timer/module.toml"),
        holder: Holder::FirstParty,
        writes: &["focus.x"],
        channels: &[],
    },
    Shipped {
        folder: "plugin-icue-mirror",
        manifest: include_str!("../../plugin-icue-mirror/module.toml"),
        holder: Holder::FirstParty,
        writes: &[],
        channels: &[],
    },
    Shipped {
        folder: "plugin-mic-mute",
        manifest: include_str!("../../plugin-mic-mute/module.toml"),
        holder: Holder::FirstParty,
        writes: &[],
        channels: &[],
    },
    Shipped {
        folder: "plugin-openrgb-e131",
        manifest: include_str!("../../plugin-openrgb-e131/module.toml"),
        holder: Holder::FirstParty,
        writes: &[],
        channels: &[],
    },
    Shipped {
        folder: "sensors",
        manifest: include_str!("../../sensors/module.toml"),
        holder: Holder::FirstParty,
        writes: &["sensor.x"],
        channels: &[],
    },
    Shipped {
        folder: "examples/hideout-room-map",
        manifest: include_str!("../../../examples/hideout-room-map/module.toml"),
        holder: ADOPTED,
        writes: &[],
        channels: &["map"],
    },
];

fn parse(text: &str) -> Module {
    let text = text
        .replace("@VERSION@", "0.1.0")
        .replace("@EXE@", "C:/x/foxglove.exe");
    Module::parse(&text, &Context::default()).expect("manifest")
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
    for app in APPS {
        let m = parse(app.manifest);
        let at = app.folder;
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
        assert_eq!(
            keys(facts.clone().into_iter().chain(written)),
            app.writes,
            "{at}"
        );
        let channels = provided("channel:");
        assert_eq!(channels, app.channels, "{at}");

        let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
        r.add_module(ModuleEntry {
            id: m.id.clone(),
            name: m.name.clone(),
            holder: app.holder,
            granted: asked,
            catalog_provide: matches!(app.holder, Holder::FirstParty).then(Vec::new),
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

        for key in app.writes {
            let set = json!({"key": key, "value": true});
            let out = request(&mut r, c, 2, "facts.set", set);
            assert!(out.get("result").is_some(), "{at} {key}: {out}");
        }
    }
}

/// A shipped app added under `crates/` is added to the list above.
#[test]
fn the_list_names_every_manifest_under_crates() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    for entry in std::fs::read_dir(crates).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.join("module.toml").is_file() {
            continue;
        }
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        assert!(APPS.iter().any(|a| a.folder == name), "{name}");
    }
}
