// SPDX-License-Identifier: MIT
//! An app's events (contract §8.5, §8.8, #1584). The router passes one on only while the app
//! may speak for its name: it is ready, its version isn't withdrawn, it holds the area that
//! covers the name, still switched on, and no other app's route covers it. An event with a
//! `to` that isn't a live lease of the app's reaches nobody. A withdrawn app version hears no
//! event. Window-free; every app is a stand-in.

use std::collections::BTreeMap;
use std::time::Instant;

use hideout_contract::capability::{Holder, Source};
use hideout_contract::module::{Context, Module};
use hideout_router::{ConnId, ModuleEntry, Origin, Out, Router, Settings};
use serde_json::{json, Value};

/// The app that sends events.
const ART: &str = "foxglove.example-art";
/// The app that hears them.
const SCENES: &str = "foxglove.example-scenes";
/// A second app that hears them.
const CLOCK: &str = "foxglove.example-clock";
/// Another provider.
const OTHER: &str = "foxglove.example-other";
/// An app installed from its manifest, with no catalog entry.
const ADOPTED: &str = "example.adopted";

const VERSION: &str = "0.1.0";

/// What [`ART`] holds: its own methods, an area it only sends events in, and the graphics
/// card's, whose event goes to everyone allowed to see it.
const ART_AREAS: [&str; 3] = ["example.art.*", "example.notes.*", "gpu.*"];

fn entry(id: &str, granted: &[&str], areas: &[&str]) -> ModuleEntry {
    ModuleEntry {
        id: id.into(),
        name: id.into(),
        holder: Holder::FirstParty,
        granted: granted.iter().map(|s| s.to_string()).collect(),
        catalog_provide: Some(areas.iter().map(|s| s.to_string()).collect()),
        channel_risk: BTreeMap::new(),
        activate_on_call: false,
        panels: None,
        settings_dir: String::new(),
        data_dir: String::new(),
        registered_version: None,
    }
}

fn provides(areas: &[&str]) -> Vec<String> {
    areas.iter().map(|a| format!("provide:{a}")).collect()
}

struct Rig {
    r: Router,
    now: Instant,
    next: u64,
}

impl Rig {
    /// A router that knows [`ART`], two apps that may see the graphics card's events, and
    /// [`OTHER`].
    fn new() -> Rig {
        let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
        let art = provides(&ART_AREAS);
        let art: Vec<&str> = art.iter().map(String::as_str).collect();
        r.add_module(entry(ART, &art, &ART_AREAS));
        for id in [SCENES, CLOCK] {
            r.add_module(entry(
                id,
                &[
                    "gpu.status",
                    "facts.read:example.state.*",
                    "apps.watch:example-app.exe",
                ],
                &[],
            ));
        }
        r.add_module(entry(
            OTHER,
            &["provide:example.art.extra.*", "provide:example.other.*"],
            &["example.art.extra.*", "example.other.*"],
        ));
        r.serve(&hideout_router::host_methods());
        Rig {
            r,
            now: Instant::now(),
            next: 0,
        }
    }

    fn send(&mut self, conn: ConnId, msg: Value) -> Vec<Out> {
        self.r.receive(conn, &msg.to_string(), self.now)
    }

    /// A request on `conn`, answered at once by the hub or passed on to a provider.
    fn request(&mut self, conn: ConnId, method: &str, params: Value) -> Vec<Out> {
        self.next += 1;
        let id = self.next;
        self.send(
            conn,
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
        )
    }

    /// A connection of `id` that has said who it is, and nothing more.
    fn connect(&mut self, id: &str) -> ConnId {
        self.r.set_token(id, &format!("tok-{id}"));
        let c = self.r.connect(Origin::Pipe);
        let out = self.request(
            c,
            "initialize",
            json!({"id":id,"version":VERSION,"instance":"i","token":format!("tok-{id}"),
                   "hub":"1.3","api":{"foxglove":"1.13"}}),
        );
        assert!(sends(&out, c)[0].get("result").is_some(), "{out:?}");
        c
    }

    fn register(&mut self, c: ConnId, methods: &[&str]) {
        let out = self.request(
            c,
            "module.register",
            json!({"methods":methods,"facts":[],"channels":[],"apis":{}}),
        );
        assert!(sends(&out, c)[0].get("result").is_some(), "{out:?}");
    }

    fn ready(&mut self, c: ConnId) {
        self.send(
            c,
            json!({"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}),
        );
    }

    /// A ready connection of `id` serving `methods`.
    fn app(&mut self, id: &str, methods: &[&str]) -> ConnId {
        let c = self.connect(id);
        self.register(c, methods);
        self.ready(c);
        c
    }

    /// [`ART`], ready, serving the call that hands out its leases.
    fn art(&mut self) -> ConnId {
        self.app(ART, &["example.art.lease"])
    }

    /// `caller` takes the lease `lease` from `provider` by calling `method`.
    fn lease(&mut self, provider: ConnId, caller: ConnId, method: &str, lease: &str) {
        let out = self.request(caller, method, json!({}));
        let asked = sends(&out, provider).pop().expect("passed on");
        let out = self.send(
            provider,
            json!({"jsonrpc":"2.0","id":asked["id"],"result":{"lease":lease}}),
        );
        assert_eq!(sends(&out, caller)[0]["result"]["lease"], lease, "{out:?}");
    }

    /// What `conn` sending the event `method` puts on the wire.
    fn event(&mut self, conn: ConnId, method: &str, params: Value) -> Vec<Out> {
        self.send(
            conn,
            json!({"jsonrpc":"2.0","method":method,"params":params}),
        )
    }
}

/// The manifest of an app with no catalog entry, whose `provides` lists `provides`.
fn manifest(id: &str, provides: &str) -> Module {
    let text = format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"{VERSION}\"\nkind = \"adopted\"\nfamily = \"arete\"\nhub = \"1.5\"\nrun = [\"C:\\\\x\\\\x.exe\", \"hub\"]\nprovides = [{provides}]\n"
    );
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

/// The methods of what `out` sends to `to`.
fn heard(out: &[Out], to: ConnId) -> Vec<String> {
    sends(out, to)
        .iter()
        .filter_map(|v| v["method"].as_str().map(str::to_string))
        .collect()
}

fn reaches_nobody(out: &[Out], what: &str) {
    assert!(
        !out.iter().any(|o| matches!(o, Out::Send(..))),
        "{what}: {out:?}"
    );
}

#[test]
fn an_app_that_is_not_ready_sends_no_event() {
    let mut rig = Rig::new();
    let scenes = rig.app(SCENES, &[]);
    let art = rig.connect(ART);
    reaches_nobody(&rig.event(art, "gpu.changed", json!({})), "before register");
    rig.register(art, &["example.art.lease"]);
    reaches_nobody(&rig.event(art, "gpu.changed", json!({})), "before ready");
    rig.ready(art);
    let out = rig.event(art, "gpu.changed", json!({}));
    assert_eq!(heard(&out, scenes), ["gpu.changed"]);

    // A second instance of the app isn't ready because the first one is: not even to a lease.
    rig.lease(art, scenes, "example.art.lease", "L1");
    let next = rig.connect(ART);
    reaches_nobody(&rig.event(next, "gpu.changed", json!({})), "new instance");
    let addressed = json!({"to":"L1"});
    reaches_nobody(
        &rig.event(next, "example.art.changed", addressed.clone()),
        "new instance, to a lease",
    );
    rig.ready(next);
    let out = rig.event(next, "example.art.changed", addressed);
    assert_eq!(heard(&out, scenes), ["example.art.changed"]);
}

#[test]
fn a_withdrawn_version_sends_no_event() {
    let mut rig = Rig::new();
    let art = rig.art();
    let scenes = rig.app(SCENES, &[]);
    rig.lease(art, scenes, "example.art.lease", "L1");
    let events = [
        ("gpu.changed", json!({})),
        ("gpu.changed", json!({"to":"L1"})),
        ("example.art.changed", json!({"to":"L1"})),
    ];
    for (method, params) in &events {
        let out = rig.event(art, method, params.clone());
        assert_eq!(heard(&out, scenes), [*method]);
    }

    rig.r.revoke(ART, VERSION, "withdrawn");
    for (method, params) in &events {
        reaches_nobody(&rig.event(art, method, params.clone()), method);
    }
    // One it makes while withdrawn is no different, ready as it is.
    let again = rig.art();
    for (method, params) in &events {
        reaches_nobody(&rig.event(again, method, params.clone()), method);
    }

    // The withdrawal lifted: a connection made from then on sends as usual.
    rig.r.disconnect(art);
    rig.r.disconnect(again);
    rig.r.lift_revocation(ART);
    let art = rig.art();
    let out = rig.event(art, "gpu.changed", json!({}));
    assert_eq!(heard(&out, scenes), ["gpu.changed"]);
}

#[test]
fn an_app_sends_events_only_in_an_area_it_holds() {
    let mut rig = Rig::new();
    let art = rig.art();
    let scenes = rig.app(SCENES, &[]);
    rig.lease(art, scenes, "example.art.lease", "L1");
    let to = json!({"to":"L1"});
    let out = rig.event(art, "example.notes.changed", to.clone());
    assert_eq!(heard(&out, scenes), ["example.notes.changed"]);
    // A name in no area of the app's.
    reaches_nobody(
        &rig.event(art, "example.elsewhere.changed", to.clone()),
        "no area",
    );
    // An app with no area at all, ready as it is.
    reaches_nobody(&rig.event(scenes, "gpu.changed", json!({})), "no area");
}

#[test]
fn a_permission_the_catalog_does_not_list_covers_no_event() {
    let mut rig = Rig::new();
    rig.r.add_module(entry(
        ART,
        &["provide:example.art.*", "provide:gpu.*"],
        &["example.art.*"],
    ));
    let art = rig.art();
    let scenes = rig.app(SCENES, &[]);
    reaches_nobody(&rig.event(art, "gpu.changed", json!({})), "not listed");
    rig.lease(art, scenes, "example.art.lease", "L1");
    reaches_nobody(
        &rig.event(art, "gpu.changed", json!({"to":"L1"})),
        "not listed, to a lease",
    );
}

#[test]
fn an_area_switched_off_covers_no_event_until_it_is_allowed_again() {
    let mut rig = Rig::new();
    let art = rig.art();
    let scenes = rig.app(SCENES, &[]);
    rig.lease(art, scenes, "example.art.lease", "L1");
    let all = rig.r.module_grants(ART);
    let off = ["provide:example.notes.*", "provide:gpu.*"].map(String::from);
    rig.r.drop_module_grants(ART, Some(&off));
    reaches_nobody(&rig.event(art, "gpu.changed", json!({})), "off");
    reaches_nobody(
        &rig.event(art, "example.notes.changed", json!({"to":"L1"})),
        "off, to a lease",
    );
    // What stayed on still speaks.
    let out = rig.event(art, "example.art.changed", json!({"to":"L1"}));
    assert_eq!(heard(&out, scenes), ["example.art.changed"]);

    rig.r.set_module_grants(ART, all);
    let out = rig.event(art, "gpu.changed", json!({}));
    assert_eq!(heard(&out, scenes), ["gpu.changed"]);
    let out = rig.event(art, "example.notes.changed", json!({"to":"L1"}));
    assert_eq!(heard(&out, scenes), ["example.notes.changed"]);
}

#[test]
fn a_name_another_apps_route_covers_is_not_this_apps_to_send() {
    let mut rig = Rig::new();
    let other = rig.app(OTHER, &["example.art.extra.*"]);
    let art = rig.art();
    let scenes = rig.app(SCENES, &[]);
    rig.lease(art, scenes, "example.art.lease", "L1");
    let to = json!({"to":"L1"});
    reaches_nobody(
        &rig.event(art, "example.art.extra.changed", to.clone()),
        "another app's route",
    );
    let out = rig.event(art, "example.art.changed", to.clone());
    assert_eq!(heard(&out, scenes), ["example.art.changed"]);
    // That app gone, the name is free again.
    rig.r.disconnect(other);
    let out = rig.event(art, "example.art.extra.changed", to);
    assert_eq!(heard(&out, scenes), ["example.art.extra.changed"]);
}

#[test]
fn an_app_with_no_catalog_entry_sends_only_events_its_method_lines_cover() {
    let cases: [(&str, &[&str], bool); 2] = [
        (r#""method:gpu.*""#, &["gpu.*"], true),
        (
            r#""method:gpu.request", "method:gpu.release""#,
            &["gpu.request", "gpu.release"],
            false,
        ),
    ];
    for (provides, serves, covered) in cases {
        let mut rig = Rig::new();
        // No catalog entry assigns the graphics card's area to another app.
        let art = entry(ART, &["provide:example.art.*"], &["example.art.*"]);
        rig.r.add_module(art);
        rig.r
            .add_module(entry(SCENES, &["gpu.status", "gpu.request:any"], &[]));
        rig.r.add_module(ModuleEntry {
            holder: Holder::ThirdParty(Source::Sideload),
            catalog_provide: None,
            registered_version: Some(VERSION.into()),
            ..entry(ADOPTED, &["provide:gpu.*"], &[])
        });
        rig.r.apply_manifest(&manifest(ADOPTED, provides));
        let app = rig.app(ADOPTED, serves);
        let scenes = rig.app(SCENES, &[]);
        // Its calls are served either way.
        rig.lease(app, scenes, "gpu.request", "L1");
        for params in [json!({}), json!({"to":"L1"})] {
            let out = rig.event(app, "gpu.changed", params.clone());
            if covered {
                assert_eq!(heard(&out, scenes), ["gpu.changed"], "{params}");
            } else {
                reaches_nobody(&out, &format!("{provides}: {params}"));
            }
        }
    }
}

#[test]
fn an_event_to_no_live_lease_of_the_app_reaches_nobody() {
    let mut rig = Rig::new();
    let art = rig.art();
    let other = rig.app(OTHER, &["example.other.lease"]);
    let scenes = rig.app(SCENES, &[]);
    let clock = rig.app(CLOCK, &[]);
    rig.lease(art, scenes, "example.art.lease", "L1");
    rig.lease(other, scenes, "example.other.lease", "C1");

    // With no `to` it goes to everyone allowed it, and with a lease to that holder only.
    let out = rig.event(art, "gpu.changed", json!({}));
    assert_eq!(heard(&out, scenes), ["gpu.changed"]);
    assert_eq!(heard(&out, clock), ["gpu.changed"]);
    let out = rig.event(art, "gpu.changed", json!({"to":"L1"}));
    assert_eq!(heard(&out, scenes), ["gpu.changed"]);
    assert!(heard(&out, clock).is_empty(), "{out:?}");

    for to in [
        Value::Null,
        json!(1),
        json!(true),
        json!([]),
        json!(["L1"]),
        json!({}),
        json!({"lease":"L1"}),
        json!(""),
        json!("L9"),
        json!("l1"),
        json!("L1 "),
        json!("x".repeat(4096)),
        // Another app's lease.
        json!("C1"),
    ] {
        for method in ["gpu.changed", "example.art.changed"] {
            let out = rig.event(art, method, json!({"to":to}));
            reaches_nobody(&out, &format!("{method} to {to}"));
        }
    }
}

#[test]
fn a_withdrawn_version_hears_no_event() {
    let mut rig = Rig::new();
    let art = rig.art();
    let scenes = rig.app(SCENES, &[]);
    let clock = rig.app(CLOCK, &[]);
    // Both subscribe to a fact and watch an app.
    let watch = |rig: &mut Rig, c: ConnId| {
        let out = rig.request(
            c,
            "facts.subscribe",
            json!({"pattern":"example.state.mode"}),
        );
        assert!(sends(&out, c)[0].get("result").is_some(), "{out:?}");
        let out = rig.request(c, "apps.watch", json!({"exe":"example-app.exe"}));
        assert!(sends(&out, c)[0].get("result").is_some(), "{out:?}");
    };
    watch(&mut rig, scenes);
    watch(&mut rig, clock);
    let all = ["facts.changed", "app.window.appeared"];
    let publish = |rig: &mut Rig, round: u64| {
        let mut out = rig.r.publish("example.state.mode", json!(round));
        out.extend(
            rig.r
                .publish("apps.running.example-app", json!(round % 2 == 1)),
        );
        out
    };
    let out = publish(&mut rig, 1);
    assert_eq!(heard(&out, scenes), all);
    assert_eq!(heard(&out, clock), all);

    rig.r.revoke(SCENES, VERSION, "withdrawn");
    let out = publish(&mut rig, 2);
    assert!(heard(&out, scenes).is_empty(), "{out:?}");
    assert_eq!(heard(&out, clock), ["facts.changed", "app.window.closed"]);
    let out = rig.event(art, "gpu.changed", json!({}));
    assert!(heard(&out, scenes).is_empty(), "{out:?}");
    assert_eq!(heard(&out, clock), ["gpu.changed"]);

    // A connection it makes while withdrawn hears none either, and gets no lease to hear one
    // through (#1575): the provider's lease is ended at once and the caller is refused.
    let again = rig.app(SCENES, &[]);
    watch(&mut rig, again);
    let out = rig.request(again, "example.art.lease", json!({}));
    let asked = sends(&out, art).pop().expect("passed on");
    let out = rig.send(
        art,
        json!({"jsonrpc":"2.0","id":asked["id"],"result":{"lease":"L2"}}),
    );
    assert_eq!(heard(&out, art), ["lease.closed"]);
    assert!(sends(&out, again)[0].get("error").is_some(), "{out:?}");
    let out = publish(&mut rig, 3);
    for c in [scenes, again] {
        assert!(heard(&out, c).is_empty(), "{out:?}");
    }
    assert_eq!(heard(&out, clock), all);
    let out = rig.event(art, "gpu.changed", json!({}));
    for c in [scenes, again] {
        assert!(heard(&out, c).is_empty(), "{out:?}");
    }
    for method in ["gpu.changed", "example.art.changed"] {
        reaches_nobody(&rig.event(art, method, json!({"to":"L2"})), method);
    }

    // The withdrawal lifted: a connection made from then on hears as usual.
    rig.r.disconnect(scenes);
    rig.r.disconnect(again);
    rig.r.lift_revocation(SCENES);
    let back = rig.app(SCENES, &[]);
    watch(&mut rig, back);
    let out = publish(&mut rig, 4);
    assert_eq!(heard(&out, back), ["facts.changed", "app.window.closed"]);
    let out = rig.event(art, "gpu.changed", json!({}));
    assert_eq!(heard(&out, back), ["gpu.changed"]);
}

#[test]
fn a_withdrawn_provider_is_still_told_its_lease_ended() {
    let mut rig = Rig::new();
    let art = rig.art();
    let scenes = rig.app(SCENES, &[]);
    rig.lease(art, scenes, "example.art.lease", "L1");
    rig.r.revoke(ART, VERSION, "withdrawn");
    let out = rig.r.disconnect(scenes);
    assert_eq!(heard(&out, art), ["lease.closed"]);
}
