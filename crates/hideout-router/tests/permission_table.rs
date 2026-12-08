// SPDX-License-Identifier: MIT
//! What must hold (#1534 S9): every capability, and every kept permission, says what its switch
//! does. Either the hub serves something under it, and then off is refused and on is served, or
//! the hub serves nothing under it, and then nothing the hub does follows the switch. Which of
//! these are listed with no switch is the product's answer (`has_switch`), and each must be one
//! that nothing follows. A switch the hub can't make limit the app, in a way the app can run,
//! keeps its "Not limited" mark. What is held under a switch (a lease, a channel, a stream, a
//! subscription) ends when it is turned off. A new variant doesn't compile until it has a row.
//! Mock apps, an in-memory secret store and no window, process, device or network.
#![cfg(windows)]

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use foxglove_plugin_api::methods::{Kind, METHODS};
use hideout_contract::capability::{has_switch, Capability, GpuClass, Holder, Source};
use hideout_contract::module::{Context, Module};
use hideout_contract::permission::Permission;
use hideout_contract::services::NetOpen;
use hideout_router::checks::{event_permission, may_call, Caps};
use hideout_router::secrets::MemorySecrets;
use hideout_router::{host_methods, ConnId, ModuleEntry, Origin, Out, Router, Settings};
use hideout_supervisor::contain::{plan_for, Held};
use serde_json::{json, Value};

/// Where the hub still hands an app an event its switch should keep from it: the event, and
/// what must hold. A gap that closes fails the table until its line is removed. None today.
const KNOWN_GAPS: &[(&str, &str)] = &[];

/// Proves "off = refused, on = served" for the permission string it is given, and names the
/// rows of the API's method table it went through.
type Probe = fn(&str) -> Vec<&'static str>;

#[derive(Clone, Copy)]
enum Switch {
    /// The hub serves something under it.
    Served(Probe),
    /// The hub serves something under it, and it also decides whether the app is contained.
    ServedAndPlan(Probe),
    /// The hub serves nothing under it: only the app's sandbox plan follows the switch.
    PlanOnly,
    /// Neither the hub nor the sandbox plan follows it.
    Nothing,
}

/// When the switch is marked "Not limited" (or "couldn't check"), by how the app runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    /// The hub is the only way to what it names.
    Never,
    /// Unless the app is known to run contained.
    Secrets,
    /// While the app runs as an ordinary program, or how it runs couldn't be checked.
    Direct,
    /// As `Direct`, and also in a container with a device allowed.
    Device,
    /// In every run mode.
    Always,
}

#[derive(Clone, Copy)]
struct Row {
    sample: &'static str,
    mark: Mark,
    switch: Switch,
}

/// One row per variant: the pattern, a permission string of that variant, its mark and its
/// switch. The patterns make an exhaustive `match`, so there is no arm for "the rest".
macro_rules! classify {
    ($($variant:pat => $sample:literal, $mark:ident, $switch:expr;)*) => {
        fn classified(capability: &Capability) -> Row {
            match capability {
                $($variant => Row {
                    sample: $sample,
                    mark: Mark::$mark,
                    switch: $switch,
                },)*
            }
        }
        const SAMPLES: &[&str] = &[$($sample),*];
    };
}

use Capability as C;
use Permission as P;
use Switch::{Nothing, PlanOnly, Served, ServedAndPlan};

classify! {
    C::LightingLease => "lighting.lease", Never, Served(lighting_lease);
    C::Provide(_) => "provide:example.thing.*", Never, Served(provide);
    C::ChannelOpen { .. } => "channel.open:example.peer/feed", Never, Served(channel_open);
    C::ChannelOffer(_) => "channel.offer:feed", Never, Served(channel_offer);
    C::DeviceHid(_) => "device.hid:example", Device, PlanOnly;
    C::GpuStatus => "gpu.status", Never, Served(gpu_status);
    C::GpuRequest(GpuClass::Chat) => "gpu.request:chat", Never, Served(gpu_request);
    C::GpuRequest(GpuClass::Image) => "gpu.request:image", Never, Served(gpu_request);
    C::GpuRequest(GpuClass::Any) => "gpu.request:any", Never, Served(gpu_request);
    C::AiAsk(_) => "ai.ask:helper", Never, Served(ai_ask);
    C::ImageGenerate => "image.generate", Never, Served(image_generate);
    C::SecretsRef(_) => "secrets.ref:example-key", Direct, Nothing;
    C::HubNotify => "hub.notify", Never, Served(hub_notify);
    C::UiWindow => "ui.window", Always, Nothing;
    C::ModulesManage => "modules.manage", Never, Served(modules_manage);
    C::Kept(P::FactsRead(_)) => "facts.read:example.thing.*", Never, Served(facts_read);
    C::Kept(P::FactsWrite(_)) => "facts.write:example.thing.*", Never, Served(facts_write);
    C::Kept(P::DevicesRead) => "devices.read", Never, Served(method_rows);
    C::Kept(P::LightingWrite) => "lighting.write", Never, Served(method_rows);
    C::Kept(P::BehaviorsInvoke) => "behaviors.invoke", Never, Served(method_rows);
    C::Kept(P::ScreensWrite) => "screens.write", Never, Served(method_rows);
    C::Kept(P::ArtWrite) => "art.write", Never, Served(method_rows);
    C::Kept(P::KeyEvents) => "key.events", Direct, Served(method_rows);
    C::Kept(P::HidRaw) => "hid.raw", Device, Nothing;
    C::Kept(P::ProfilesWrite) => "profiles.write", Never, Served(method_rows);
    C::Kept(P::FocusWrite) => "focus.write", Never, Served(method_rows);
    C::Kept(P::Net) => "net", Direct, ServedAndPlan(net);
    C::Kept(P::NetConnect { .. }) => "net.connect:example.com:443", Direct, Served(net_connect);
    C::Kept(P::NetListenUdp(_)) => "net.listen:udp:127.0.0.1:4000", Direct, Served(net_listen);
    C::Kept(P::NetListenTcp(_)) => "net.listen:tcp:127.0.0.1:4001", Direct, Served(net_listen);
    C::Kept(P::Files) => "files", Direct, PlanOnly;
    C::Kept(P::AudioInputsRead) => "audio.inputs.read", Direct, Served(audio_read);
    C::Kept(P::AudioInputsMute) => "audio.inputs.mute", Direct, Served(audio_mute);
    C::Kept(P::Secrets) => "secrets", Secrets, Served(secrets);
    C::Kept(P::AppWindows) => "app.windows", Never, Served(method_rows);
    C::Kept(P::WallpaperControl) => "wallpaper.control", Never, Served(method_rows);
    C::Kept(P::AppsWatch(_)) => "apps.watch:example.exe", Direct, Served(apps_watch);
    C::Kept(P::LocalService(_)) => "local.service:example-server", Direct, Served(local_service);
}

fn table() -> Vec<(Capability, Row)> {
    SAMPLES
        .iter()
        .map(|sample| {
            let capability = Capability::parse(sample).expect(sample);
            let row = classified(&capability);
            assert_eq!(
                row.sample, *sample,
                "the sample is of its own row's variant"
            );
            (capability, row)
        })
        .collect()
}

#[test]
fn off_is_refused_and_on_is_served() {
    let mut covered = BTreeSet::new();
    for (_, row) in table() {
        if let Served(probe) | ServedAndPlan(probe) = row.switch {
            covered.extend(probe(row.sample));
        }
    }
    let in_table: BTreeSet<&str> = METHODS
        .iter()
        .filter(|m| m.permission.is_some())
        .map(|m| m.name)
        .collect();
    assert_eq!(covered, in_table, "every method that needs a permission");
}

#[test]
fn a_switch_the_hub_serves_nothing_under_changes_nothing_in_the_hub() {
    // The comparison sees a switch that does something.
    assert_ne!(
        everything("devices.read", false),
        everything("devices.read", true)
    );
    for (capability, row) in table() {
        if !matches!(row.switch, PlanOnly | Nothing) {
            continue;
        }
        let sample = row.sample;
        let held = Caps(vec![capability.clone()]);
        let none = Caps(vec![]);
        for method in METHODS {
            assert_ne!(method.permission, Some(sample), "{}", method.name);
        }
        let names = METHODS.iter().map(|m| m.name).chain([
            "gpu.status",
            "gpu.request",
            "ai.ask",
            "image.generate",
            "modules.list",
        ]);
        for name in names {
            let params = json!({"class": "chat", "agent": "helper"});
            assert_eq!(
                may_call(&held, name, &params),
                may_call(&none, name, &params),
                "{sample}: {name}"
            );
            assert_ne!(event_permission(name), Some(capability.clone()), "{sample}");
        }
        assert_eq!(
            everything(sample, false),
            everything(sample, true),
            "{sample}"
        );
    }
}

#[test]
fn a_permission_listed_with_no_switch_is_one_nothing_follows() {
    let mut kept = Vec::new();
    for (_, row) in table() {
        let nothing = matches!(row.switch, Nothing);
        if !has_switch(row.sample) {
            assert!(nothing, "{}", row.sample);
        } else if nothing {
            kept.push(row.sample);
        }
    }
    // The two answers differ for raw device data only. The table asks what follows the switch
    // today, and for `hid.raw` nothing does: the hub serves nothing under it and the sandbox
    // plan doesn't change with it. `has_switch` asks what lists offer, and `hid.raw` keeps its
    // Turn off there (#1534): it is something an app can do on its own, marked "Not limited"
    // where that is so, and the person's "no" stays on record.
    assert_eq!(kept, ["hid.raw"]);
}

#[test]
fn only_the_network_files_and_device_switches_change_the_sandbox() {
    let mut changes = Vec::new();
    for (_, row) in table() {
        let changed = plan_for(&[row.sample.to_string()]) != plan_for(&[]);
        let expected = matches!(row.switch, PlanOnly | ServedAndPlan(_));
        assert_eq!(changed, expected, "{}", row.sample);
        if changed {
            changes.push(row.sample);
        }
    }
    assert_eq!(changes, ["device.hid:example", "net", "files"]);
}

#[test]
fn a_switch_that_cannot_limit_the_app_is_marked() {
    let modes = [
        Held::Unsaid,
        Held::Off,
        Held::Outside,
        Held::Contained,
        Held::ContainedDevices,
        Held::Unchecked,
        Held::UncheckedEarlier,
    ];
    for (_, row) in table() {
        // What the hub doesn't serve is never called limited in every run mode.
        if matches!(row.switch, PlanOnly | Nothing) {
            assert_ne!(row.mark, Mark::Never, "{}", row.sample);
        }
        for held in modes {
            // How the app runs. Exhaustive: a new run mode has to be placed.
            let (ordinary, contained, devices) = match held {
                Held::Unsaid => (false, false, false),
                Held::Off | Held::Outside | Held::Unchecked | Held::UncheckedEarlier => {
                    (true, false, false)
                }
                Held::Contained => (false, true, false),
                Held::ContainedDevices => (false, true, true),
            };
            let expected = match row.mark {
                Mark::Never => false,
                Mark::Secrets => !contained,
                Mark::Direct => ordinary,
                Mark::Device => ordinary || devices,
                Mark::Always => true,
            };
            let marked = held.not_limited(row.sample);
            if !has_switch(row.sample) {
                // With no switch it may be marked in more run modes, never fewer.
                assert!(marked || !expected, "{} {held:?}", row.sample);
            } else {
                assert_eq!(marked, expected, "{} {held:?}", row.sample);
            }
        }
    }
}

// ---- the mock hub ----

const APP: &str = "example.app";
const PEER: &str = "example.peer";
const HELPER: &str = "example.helper.take";

/// The app under test, as installed.
#[derive(Default)]
struct App<'a> {
    /// What its manifest asks for.
    asks: &'a [&'a str],
    /// Allowed from the start and never switched.
    base: &'a [&'a str],
    /// More manifest lines.
    manifest: &'a str,
    /// The method areas its catalog entry gives it.
    areas: &'a [&'a str],
}

fn router() -> Router {
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.set_secret_store(Box::new(MemorySecrets::default()));
    router.serve(&host_methods());
    router
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn entry(id: &str, holder: Holder, granted: &[&str], areas: &[&str]) -> ModuleEntry {
    ModuleEntry {
        id: id.into(),
        name: id.into(),
        holder,
        granted: strings(granted),
        catalog_provide: Some(strings(areas)),
        channel_risk: BTreeMap::from([("feed".to_string(), "normal".to_string())]),
        activate_on_call: false,
        panels: None,
        settings_dir: String::new(),
        data_dir: String::new(),
        registered_version: None,
    }
}

fn add_app(router: &mut Router, app: &App) {
    router.add_module(entry(
        APP,
        Holder::ThirdParty(Source::Catalog),
        app.base,
        app.areas,
    ));
    let asks: Vec<String> = app.asks.iter().map(|a| format!("\"{a}\"")).collect();
    // `[[local_service]]` is new in hub 1.15 (v1.39).
    let hub = if app.manifest.contains("[[local_service]]") {
        "1.15"
    } else {
        "1.0"
    };
    let text = format!(
        "id = \"{APP}\"\nname = \"Example app\"\nversion = \"1.0.0\"\nkind = \"service\"\n\
         family = \"foxglove\"\nhub = \"{hub}\"\napi = {{ foxglove = \"1.2\" }}\n\
         run = [\"example.exe\"]\ndescription = \"An example.\"\npermissions = [{}]\n{}",
        asks.join(", "),
        app.manifest
    );
    router.apply_manifest(&Module::parse(&text, &Context::default()).expect(&text));
}

fn line(router: &mut Router, conn: ConnId, message: Value) -> Vec<Out> {
    router.receive(conn, &message.to_string(), Instant::now())
}

/// Connects `id` over the module pipe, registers `register` and says it is ready.
fn join(router: &mut Router, id: &str, register: Value) -> ConnId {
    router.set_token(id, "test-token");
    let conn = router.connect(Origin::Pipe);
    let hello = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "id":id,"version":"1.0.0","instance":"i","token":"test-token","hub":"1.3",
        "api":{"foxglove":"1.13"}}});
    let out = line(router, conn, hello);
    assert!(
        answer_to(&out, conn, 1).is_some_and(|a| a.get("result").is_some()),
        "{out:?}"
    );
    let mut params = json!({"methods": [], "facts": [], "channels": [], "apis": {}});
    for (k, v) in register.as_object().expect("an object") {
        params[k] = v.clone();
    }
    let out = line(
        router,
        conn,
        json!({"jsonrpc":"2.0","id":2,"method":"module.register","params":params}),
    );
    assert!(
        answer_to(&out, conn, 2).is_some_and(|a| a.get("result").is_some()),
        "{out:?}"
    );
    line(
        router,
        conn,
        json!({"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}),
    );
    conn
}

/// What `out` answers `conn`'s request `id`.
fn answer_to(out: &[Out], conn: ConnId, id: i64) -> Option<Value> {
    out.iter().find_map(|o| match o {
        Out::Send(c, v) if *c == conn && v["id"] == id && v.get("method").is_none() => {
            Some(v.clone())
        }
        _ => None,
    })
}

/// The request or notification `method` that `out` sends `conn`.
fn sent(out: &[Out], conn: ConnId, method: &str) -> Option<Value> {
    out.iter().find_map(|o| match o {
        Out::Send(c, v) if *c == conn && v["method"] == method => Some(v.clone()),
        _ => None,
    })
}

/// The app and a peer that provides what the app calls, both connected.
struct Bench {
    router: Router,
    app: ConnId,
    peer: ConnId,
    held: Vec<String>,
    next: i64,
}

/// The peer: who it is to the hub, what it holds, and what it registers.
struct Peer<'a> {
    holder: Holder,
    holds: &'a [&'a str],
    methods: &'a [&'a str],
    channels: &'a [&'a str],
    /// Events it may send besides: held and listed in its catalog entry, not registered.
    events: &'a [&'a str],
}

impl Default for Peer<'_> {
    fn default() -> Self {
        Peer {
            holder: Holder::FirstParty,
            holds: &[],
            methods: &[],
            channels: &[],
            events: &[],
        }
    }
}

impl Bench {
    fn new(app: App, register: Value, peer: Peer) -> Bench {
        let mut router = router();
        add_app(&mut router, &app);
        let areas: Vec<&str> = peer.methods.iter().chain(peer.events).copied().collect();
        let provides: Vec<String> = areas.iter().map(|a| format!("provide:{a}")).collect();
        let mut holds: Vec<&str> = provides.iter().map(String::as_str).collect();
        holds.extend(peer.holds);
        router.add_module(entry(PEER, peer.holder, &holds, &areas));
        let registers = json!({"methods": peer.methods, "channels": peer.channels});
        let peer = join(&mut router, PEER, registers);
        let app_conn = join(&mut router, APP, register);
        Bench {
            router,
            app: app_conn,
            peer,
            held: strings(app.base),
            next: 10,
        }
    }

    /// An app that asks for `permission` and calls the peer's `methods`.
    fn calling(permission: &str, methods: &[&str]) -> Bench {
        Bench::new(
            App {
                asks: &[permission],
                ..App::default()
            },
            json!({}),
            Peer {
                methods,
                ..Peer::default()
            },
        )
    }

    fn allow(&mut self, permission: &str) -> Vec<Out> {
        self.held.push(permission.into());
        self.router.set_module_grants(APP, self.held.clone())
    }

    fn turn_off(&mut self, permission: &str) -> Vec<Out> {
        self.held.retain(|h| h != permission);
        self.router
            .drop_module_grants(APP, Some(&[permission.to_string()]))
    }

    fn request(&mut self, conn: ConnId, method: &str, params: Value) -> (i64, Vec<Out>) {
        self.next += 1;
        let id = self.next;
        let message = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        (id, line(&mut self.router, conn, message))
    }

    fn reply(&mut self, conn: ConnId, request: &Value, result: Value) -> Vec<Out> {
        let message = json!({"jsonrpc":"2.0","id":request["id"],"result":result});
        line(&mut self.router, conn, message)
    }

    fn notify(&mut self, conn: ConnId, method: &str, params: Value) -> Vec<Out> {
        let message = json!({"jsonrpc":"2.0","method":method,"params":params});
        line(&mut self.router, conn, message)
    }

    /// The app calls the peer's `method`: `true` when the peer gets it, `false` when the app
    /// is refused as not allowed. Anything else fails.
    fn forwarded(&mut self, method: &str, params: Value) -> bool {
        let (id, out) = self.request(self.app, method, params);
        if let Some(call) = sent(&out, self.peer, method) {
            self.reply(self.peer, &call, json!({}));
            return true;
        }
        let answer = answer_to(&out, self.app, id);
        assert!(
            answer.as_ref().is_some_and(|a| a["error"]["code"] == 5),
            "{method}: {out:?}"
        );
        false
    }

    /// The hub answers the app's `method` itself: `true` with a result, `false` when refused
    /// as not allowed. Anything else fails.
    fn answered(&mut self, method: &str, params: Value) -> bool {
        let (id, out) = self.request(self.app, method, params);
        let answer = answer_to(&out, self.app, id).unwrap_or_else(|| panic!("{method}: {out:?}"));
        if answer.get("result").is_some() {
            return true;
        }
        assert_eq!(answer["error"]["code"], 5, "{method}: {answer}");
        false
    }

    /// Whether the app hears the peer's event.
    fn hears(&mut self, event: &str, params: Value) -> bool {
        let out = self.notify(self.peer, event, params);
        sent(&out, self.app, event).is_some()
    }

    /// Whether the app hears a change of the fact `key`.
    fn told(&mut self, key: &str) -> bool {
        self.next += 1;
        let out = self.router.publish(key, json!(self.next));
        sent(&out, self.app, "facts.changed").is_some()
    }
}

/// Off is refused, on is served, and off again is refused.
fn switched(bench: &mut Bench, permission: &str, mut served: impl FnMut(&mut Bench) -> bool) {
    assert!(!served(bench), "{permission}: served before it was allowed");
    bench.allow(permission);
    assert!(served(bench), "{permission}: refused while allowed");
    bench.turn_off(permission);
    assert!(
        !served(bench),
        "{permission}: served after it was turned off"
    );
}

/// Every message `method` that `out` sends `conn`.
fn every(out: &[Out], conn: ConnId, method: &str) -> Vec<Value> {
    out.iter()
        .filter_map(|o| match o {
            Out::Send(c, v) if *c == conn && v["method"] == method => Some(v.clone()),
            _ => None,
        })
        .collect()
}

/// `out` tells `provider` that the lease `L2` ended with the permission, once.
fn told_lease_ended(out: &[Out], provider: ConnId, what: &str) {
    let closed = every(out, provider, "lease.closed");
    assert_eq!(closed.len(), 1, "{what}: {out:?}");
    let ended = json!({"lease": "L2", "reason": "revoked"});
    assert_eq!(closed[0]["params"], ended, "{what}");
}

/// A lease the app takes while allowed, in the peer's answer to `method`, ends when the
/// permission is turned off.
fn lease_ends(bench: &mut Bench, permission: &str, method: &str, params: Value) {
    bench.allow(permission);
    let (id, out) = bench.request(bench.app, method, params);
    let Some(call) = sent(&out, bench.peer, method) else {
        panic!("{permission}: {method}: {out:?}");
    };
    let out = bench.reply(bench.peer, &call, json!({"lease": "L2"}));
    let answer = answer_to(&out, bench.app, id).expect("an answer");
    assert_eq!(answer["result"]["lease"], "L2", "{permission}: {method}");
    assert!(sent(&out, bench.peer, "lease.closed").is_none(), "{out:?}");
    let out = bench.turn_off(permission);
    told_lease_ended(&out, bench.peer, &format!("{permission}: {method}"));
}

/// A channel `consumer` is handed by `provider` (the app `module`) while `permission` is
/// allowed ends when it is turned off: the provider is told so, once.
fn channel_ends(
    bench: &mut Bench,
    permission: &str,
    consumer: ConnId,
    provider: ConnId,
    module: &str,
) {
    bench.allow(permission);
    let params = json!({"module": module, "channel": "feed"});
    let (id, out) = bench.request(consumer, "channel.open", params);
    let Some(create) = sent(&out, provider, "channel.create") else {
        panic!("{permission}: {out:?}");
    };
    let pipe = json!({"pipe": r"\\.\pipe\hideout-ch-1-0-a-b"});
    let out = bench.reply(provider, &create, pipe);
    let answer = answer_to(&out, consumer, id).expect("an answer");
    assert!(answer.get("result").is_some(), "{permission}: {answer}");
    assert!(sent(&out, provider, "channel.closed").is_none(), "{out:?}");
    let out = bench.turn_off(permission);
    let closed = every(&out, provider, "channel.closed");
    assert_eq!(closed.len(), 1, "{permission}: {out:?}");
    assert_eq!(closed[0]["params"]["channel"], "feed", "{permission}");
    assert_eq!(closed[0]["params"]["reason"], "revoked", "{permission}");
}

/// An app with the trigger `trigger`, not running, is started by `key` only while allowed.
fn starts_only_while_allowed(permission: &str, trigger: &str, key: &str) {
    for (allow, turn_off) in [(false, false), (true, false), (true, true)] {
        let mut router = router();
        let manifest = format!("[activation]\non = [\"{trigger}\"]\n");
        add_app(
            &mut router,
            &App {
                asks: &[permission],
                manifest: &manifest,
                ..App::default()
            },
        );
        if allow {
            router.set_module_grants(APP, strings(&[permission]));
        }
        if turn_off {
            router.drop_module_grants(APP, Some(&strings(&[permission])));
        }
        let out = router.publish(key, json!(true));
        let started = out.contains(&Out::Activate(APP.into()));
        assert_eq!(
            started,
            allow && !turn_off,
            "{permission}: {trigger}, allowed {allow}, turned off {turn_off}: {out:?}"
        );
    }
}

/// The provider's `event`, sent to everyone and sent to a lease the app holds from a call that
/// needs no permission (a lease a permission paid for ends with it): both follow the switch.
/// The lease stays live throughout, so turning the switch off narrows what may be sent to it,
/// and an event that needs no permission still arrives there.
fn event(permission: &str, event: &'static str) {
    const UNGATED: &str = "example.helper.changed";
    let mut bench = Bench::new(
        App {
            asks: &[permission],
            ..App::default()
        },
        json!({}),
        Peer {
            methods: &[HELPER],
            events: &[event, UNGATED],
            ..Peer::default()
        },
    );
    let (_, out) = bench.request(bench.app, HELPER, json!({}));
    let call = sent(&out, bench.peer, HELPER).expect("forwarded");
    bench.reply(bench.peer, &call, json!({"lease": "L1"}));
    let to_lease = json!({"to": "L1"});
    let gap = KNOWN_GAPS.iter().any(|(name, _)| *name == event);

    for (step, allowed) in [
        ("before it was allowed", false),
        ("allowed", true),
        ("turned off", false),
        ("allowed again", true),
    ] {
        let out = match (step, allowed) {
            ("before it was allowed", _) => Vec::new(),
            (_, true) => bench.allow(permission),
            (_, false) => bench.turn_off(permission),
        };
        assert!(
            sent(&out, bench.peer, "lease.closed").is_none(),
            "{permission} {step}: the lease ended: {out:?}"
        );
        assert_eq!(
            bench.hears(event, json!({})),
            allowed,
            "{event} to everyone, {permission} {step}"
        );
        assert_eq!(
            bench.hears(event, to_lease.clone()),
            allowed || gap,
            "{event} to a lease, {permission} {step} (a known gap: {gap})"
        );
        assert!(
            bench.hears(UNGATED, to_lease.clone()),
            "{UNGATED} to the same lease, {permission} {step}"
        );
    }
}

// ---- one probe per kind of service ----

/// The permissions whose whole service is rows of the API's method table.
fn method_rows(permission: &str) -> Vec<&'static str> {
    let mut covered = Vec::new();
    for method in METHODS.iter().filter(|m| m.permission == Some(permission)) {
        match method.kind {
            Kind::Call => {
                let mut bench = Bench::calling(permission, &[method.name]);
                switched(&mut bench, permission, |b| {
                    b.forwarded(method.name, json!({}))
                });
                lease_ends(&mut bench, permission, method.name, json!({}));
            }
            Kind::Event => event(permission, method.name),
        }
        covered.push(method.name);
    }
    assert!(!covered.is_empty(), "{permission}: no method to try");
    covered
}

fn lighting_lease(permission: &str) -> Vec<&'static str> {
    const METHOD: &str = "lighting.lease";
    let mut bench = Bench::new(
        App {
            asks: &["lighting.write", permission],
            base: &["lighting.write"],
            ..App::default()
        },
        json!({}),
        Peer {
            methods: &[METHOD],
            ..Peer::default()
        },
    );
    switched(&mut bench, permission, |b| b.forwarded(METHOD, json!({})));
    lease_ends(&mut bench, permission, METHOD, json!({}));
    vec![]
}

/// An app that isn't adopted registers again when the hub tells it of an Allow; turning the
/// permission off then needs nothing from the app.
fn provide(permission: &str) -> Vec<&'static str> {
    const METHOD: &str = "example.thing.do";
    let mut bench = Bench::new(
        App {
            asks: &[permission],
            areas: &["example.thing.*"],
            ..App::default()
        },
        json!({"methods": [METHOD]}),
        Peer::default(),
    );
    let served = |b: &mut Bench| {
        let (id, out) = b.request(b.peer, METHOD, json!({}));
        if let Some(call) = sent(&out, b.app, METHOD) {
            b.reply(b.app, &call, json!({}));
            return true;
        }
        let answer = answer_to(&out, b.peer, id).expect("an answer");
        assert_eq!(answer["error"]["code"], 5, "{answer}");
        false
    };
    assert!(
        !served(&mut bench),
        "{permission}: served before it was allowed"
    );
    let told = bench.allow(permission);
    assert!(
        sent(&told, bench.app, "module.grants").is_some(),
        "{told:?}"
    );
    let register = json!({"methods": [METHOD], "facts": [], "channels": [], "apis": {}});
    bench.request(bench.app, "module.register", register);
    assert!(served(&mut bench), "{permission}: refused while allowed");
    bench.turn_off(permission);
    assert!(
        !served(&mut bench),
        "{permission}: served after it was turned off"
    );
    // A lease it handed out while allowed ends with the permission.
    bench.allow(permission);
    let register = json!({"methods": [METHOD], "facts": [], "channels": [], "apis": {}});
    bench.request(bench.app, "module.register", register);
    let (_, out) = bench.request(bench.peer, METHOD, json!({}));
    let call = sent(&out, bench.app, METHOD).expect("forwarded");
    let out = bench.reply(bench.app, &call, json!({"lease": "L2"}));
    assert!(sent(&out, bench.app, "lease.closed").is_none(), "{out:?}");
    let out = bench.turn_off(permission);
    told_lease_ended(&out, bench.app, permission);
    vec![]
}

fn channel_offer(permission: &str) -> Vec<&'static str> {
    let open = format!("channel.open:{APP}/feed");
    let offering = || {
        Bench::new(
            App {
                asks: &[permission],
                manifest: "provides = [\"channel:feed\"]\n",
                ..App::default()
            },
            json!({"channels": ["feed"]}),
            Peer {
                holds: &[&open],
                ..Peer::default()
            },
        )
    };
    let mut bench = offering();
    switched(&mut bench, permission, |b| {
        let params = json!({"module": APP, "channel": "feed"});
        let (id, out) = b.request(b.peer, "channel.open", params);
        if sent(&out, b.app, "channel.create").is_some() {
            return true;
        }
        let answer = answer_to(&out, b.peer, id).expect("an answer");
        assert_eq!(answer["error"]["code"], -32601, "{answer}");
        false
    });
    let mut bench = offering();
    let (consumer, provider) = (bench.peer, bench.app);
    channel_ends(&mut bench, permission, consumer, provider, APP);
    vec![]
}

fn channel_open(permission: &str) -> Vec<&'static str> {
    let opening = || {
        Bench::new(
            App {
                asks: &[permission],
                ..App::default()
            },
            json!({}),
            Peer {
                holds: &["channel.offer:feed"],
                channels: &["feed"],
                ..Peer::default()
            },
        )
    };
    let mut bench = opening();
    switched(&mut bench, permission, |b| {
        let params = json!({"module": PEER, "channel": "feed"});
        let (id, out) = b.request(b.app, "channel.open", params);
        if sent(&out, b.peer, "channel.create").is_some() {
            return true;
        }
        let answer = answer_to(&out, b.app, id).expect("an answer");
        assert_eq!(answer["error"]["code"], 5, "{answer}");
        false
    });
    let mut bench = opening();
    let (consumer, provider) = (bench.app, bench.peer);
    channel_ends(&mut bench, permission, consumer, provider, PEER);
    vec![]
}

fn hub_notify(permission: &str) -> Vec<&'static str> {
    let mut bench = Bench::calling(permission, &[]);
    switched(&mut bench, permission, |b| {
        let (id, out) = b.request(b.app, "hub.notify", json!({"title": "x", "body": "y"}));
        let shown = out.iter().any(|o| matches!(o, Out::Notify { .. }));
        let answer = answer_to(&out, b.app, id).expect("an answer");
        assert_eq!(shown, answer.get("result").is_some(), "{answer}");
        if !shown {
            assert_eq!(answer["error"]["code"], 5, "{answer}");
        }
        shown
    });
    vec![]
}

fn gpu_status(permission: &str) -> Vec<&'static str> {
    let mut bench = Bench::calling(permission, &["gpu.status"]);
    switched(&mut bench, permission, |b| {
        b.forwarded("gpu.status", json!({}))
    });
    lease_ends(&mut bench, permission, "gpu.status", json!({}));
    // Not a row of the method table.
    event(permission, "gpu.changed");
    vec![]
}

fn gpu_request(permission: &str) -> Vec<&'static str> {
    let classes: &[&str] = match permission {
        "gpu.request:chat" => &["chat"],
        "gpu.request:image" => &["image"],
        _ => &["chat", "image", "any"],
    };
    for class in classes {
        let mut bench = Bench::calling(permission, &["gpu.request"]);
        switched(&mut bench, permission, |b| {
            b.forwarded("gpu.request", json!({"class": class, "why": "x"}))
        });
        let params = json!({"class": class, "why": "x"});
        lease_ends(&mut bench, permission, "gpu.request", params);
    }
    let mut bench = Bench::calling(permission, &["gpu.request"]);
    bench.allow(permission);
    for other in ["chat", "image", "any"] {
        if !classes.contains(&other) {
            let params = json!({"class": other, "why": "x"});
            assert!(!bench.forwarded("gpu.request", params), "{permission}");
        }
    }
    vec![]
}

fn ai_ask(permission: &str) -> Vec<&'static str> {
    let mut bench = Bench::calling(permission, &["ai.ask"]);
    switched(&mut bench, permission, |b| {
        b.forwarded("ai.ask", json!({"agent": "helper", "prompt": "x"}))
    });
    let params = json!({"agent": "helper", "prompt": "x"});
    lease_ends(&mut bench, permission, "ai.ask", params);
    bench.allow(permission);
    assert!(!bench.forwarded("ai.ask", json!({"agent": "other", "prompt": "x"})));
    vec![]
}

fn image_generate(permission: &str) -> Vec<&'static str> {
    let mut bench = Bench::calling(permission, &["image.generate"]);
    switched(&mut bench, permission, |b| {
        b.forwarded("image.generate", json!({"prompt": "x"}))
    });
    let params = json!({"prompt": "x"});
    lease_ends(&mut bench, permission, "image.generate", params);
    vec![]
}

fn modules_manage(permission: &str) -> Vec<&'static str> {
    let mut bench = Bench::new(
        App {
            asks: &[permission],
            ..App::default()
        },
        json!({}),
        Peer {
            holder: Holder::ModulesModule,
            methods: &["modules.list"],
            ..Peer::default()
        },
    );
    switched(&mut bench, permission, |b| {
        b.forwarded("modules.list", json!({}))
    });
    lease_ends(&mut bench, permission, "modules.list", json!({}));
    vec![]
}

fn facts_read(permission: &str) -> Vec<&'static str> {
    const KEY: &str = "example.thing.state";
    let mut bench = Bench::calling(permission, &[]);
    switched(&mut bench, permission, |b| {
        b.answered("facts.get", json!({"key": KEY}))
    });
    switched(&mut bench, permission, |b| {
        b.answered("facts.list", json!({"pattern": "example.thing.*"}))
    });
    switched(&mut bench, permission, |b| {
        b.answered("facts.subscribe", json!({"pattern": "example.thing.*"}))
    });
    // A subscription taken while allowed ends with the permission.
    bench.allow(permission);
    assert!(bench.answered("facts.subscribe", json!({"pattern": KEY})));
    assert!(bench.told(KEY));
    bench.turn_off(permission);
    assert!(!bench.told(KEY), "{permission}: still told");
    starts_only_while_allowed(permission, &format!("fact:{KEY}"), KEY);
    vec![]
}

fn facts_write(permission: &str) -> Vec<&'static str> {
    const KEY: &str = "example.thing.state";
    // Without and with a manifest that says the app provides these facts: asked and not
    // allowed, the declaration is not the permission.
    for (manifest, registers) in [
        ("", json!({})),
        (
            "provides = [\"facts:example.thing.*\"]\n",
            json!({"facts": ["example.thing.*"]}),
        ),
    ] {
        let mut bench = Bench::new(
            App {
                asks: &[permission],
                manifest,
                ..App::default()
            },
            registers,
            Peer::default(),
        );
        switched(&mut bench, permission, |b| {
            b.next += 1;
            let value = b.next;
            let written = b.answered("facts.set", json!({"key": KEY, "value": value}));
            assert_eq!(
                b.router.fact(KEY) == Some(&json!(value)),
                written,
                "a refused write changes nothing"
            );
            written
        });
        assert_eq!(
            bench.router.fact(KEY),
            None,
            "what it wrote goes with the permission"
        );
    }
    vec![]
}

fn audio_read(permission: &str) -> Vec<&'static str> {
    let mut bench = Bench::calling(permission, &[]);
    switched(&mut bench, permission, |b| {
        b.answered("facts.get", json!({"key": "mic.state"}))
    });
    switched(&mut bench, permission, |b| {
        b.answered("facts.subscribe", json!({"pattern": "mic.*"}))
    });
    bench.allow(permission);
    assert!(bench.answered("facts.subscribe", json!({"pattern": "mic.*"})));
    assert!(bench.told("mic.state"));
    bench.turn_off(permission);
    assert!(!bench.told("mic.state"), "{permission}: still told");
    vec![]
}

/// Whether the hub hands the app's call on to the host service that does it. Nothing runs it.
fn served_by_the_host(bench: &mut Bench, method: &str, params: Value) -> bool {
    let (id, out) = bench.request(bench.app, method, params);
    if out.iter().any(|o| matches!(o, Out::Service(_))) {
        return true;
    }
    let answer = answer_to(&out, bench.app, id).unwrap_or_else(|| panic!("{method}: {out:?}"));
    assert_eq!(answer["error"]["code"], 5, "{method}: {answer}");
    false
}

fn audio_mute(permission: &str) -> Vec<&'static str> {
    const METHOD: &str = "audio.inputs.set_mute";
    let mut bench = Bench::calling(permission, &[]);
    switched(&mut bench, permission, |b| {
        served_by_the_host(b, METHOD, json!({"muted": true}))
    });
    vec![METHOD]
}

fn secrets(permission: &str) -> Vec<&'static str> {
    let mut bench = Bench::new(
        App {
            asks: &[permission],
            manifest: "[[secrets]]\nname = \"pw\"\nlabel = \"Password\"\n",
            ..App::default()
        },
        json!({}),
        Peer::default(),
    );
    switched(&mut bench, permission, |b| {
        b.answered("secrets.get", json!({"name": "pw"}))
    });
    switched(&mut bench, permission, |b| {
        b.answered("secrets.set", json!({"name": "pw", "value": "example"}))
    });
    vec!["secrets.get", "secrets.set"]
}

fn apps_watch(permission: &str) -> Vec<&'static str> {
    const KEY: &str = "apps.running.example";
    let mut bench = Bench::calling(permission, &[]);
    switched(&mut bench, permission, |b| {
        b.answered("apps.watch", json!({"exe": "example.exe"}))
    });
    switched(&mut bench, permission, |b| {
        b.answered("facts.get", json!({"key": KEY}))
    });
    // A watch taken while allowed ends with the permission.
    bench.allow(permission);
    assert!(bench.answered("apps.watch", json!({"exe": "example.exe"})));
    let out = bench.router.publish(KEY, json!(true));
    assert!(
        sent(&out, bench.app, "app.window.appeared").is_some(),
        "{out:?}"
    );
    bench.router.publish(KEY, json!(false));
    bench.turn_off(permission);
    let out = bench.router.publish(KEY, json!(true));
    assert!(
        sent(&out, bench.app, "app.window.appeared").is_none(),
        "{out:?}"
    );
    starts_only_while_allowed(permission, "app:example.exe", KEY);
    vec![]
}

/// (v1.39) A start and a stop of the app's own `[[local_service]]` reach the hub's service only
/// while it is allowed; one the manifest doesn't list never does.
fn local_service(permission: &str) -> Vec<&'static str> {
    let mut bench = Bench::new(
        App {
            asks: &[permission],
            manifest: r#"[[local_service]]
id = "example-server"
name = "Example server"
start = [['C:\Example\server.exe', "start"]]
stop = [['C:\Example\server.exe', "stop"]]
health = "http://127.0.0.1:4100/up"
"#,
            ..App::default()
        },
        json!({}),
        Peer::default(),
    );
    for method in ["local.service.start", "local.service.stop"] {
        switched(&mut bench, permission, |b| {
            served_by_the_host(b, method, json!({"service": "example-server"}))
        });
    }
    bench.allow(permission);
    assert!(!served_by_the_host(
        &mut bench,
        "local.service.start",
        json!({"service": "another-server"})
    ));
    vec![]
}

/// Each of `served` is handed to the host only while `permission` is allowed, and a stream
/// opened then is to be closed afterwards; each of `outside` is refused even while allowed.
fn network(permission: &str, served: &[Value], outside: &[Value]) {
    for params in served {
        let mut bench = Bench::calling(permission, &[]);
        switched(&mut bench, permission, |b| {
            served_by_the_host(b, "net.open", params.clone())
        });
        let open: NetOpen = serde_json::from_value(params.clone()).expect("net.open params");
        bench.allow(permission);
        assert!(
            bench.router.net_lost(bench.app, &open, true).is_none(),
            "{permission}: {params} closed while allowed"
        );
        let out = bench.turn_off(permission);
        assert!(out.contains(&Out::ServiceNarrowed(bench.app)), "{out:?}");
        assert!(
            bench.router.net_lost(bench.app, &open, true).is_some(),
            "{permission}: {params} stays open after it was turned off"
        );
    }
    let mut bench = Bench::calling(permission, &[]);
    bench.allow(permission);
    for params in outside {
        assert!(
            !served_by_the_host(&mut bench, "net.open", params.clone()),
            "{permission}: {params}"
        );
    }
}

fn connect_to(host: &str, port: u16) -> Value {
    json!({"kind": "tcp", "host": host, "port": port})
}

fn listen(kind: &str, port: u16) -> Value {
    json!({"kind": kind, "host": "127.0.0.1", "port": port})
}

fn net(permission: &str) -> Vec<&'static str> {
    let all = [
        connect_to("example.com", 443),
        listen("udp", 4000),
        listen("tcp-listen", 4001),
    ];
    network(permission, &all, &[]);
    vec![]
}

fn net_connect(permission: &str) -> Vec<&'static str> {
    network(
        permission,
        &[connect_to("example.com", 443)],
        &[
            connect_to("other.example.com", 443),
            connect_to("example.com", 80),
            listen("udp", 4000),
        ],
    );
    vec![]
}

fn net_listen(permission: &str) -> Vec<&'static str> {
    let (own, other) = if permission.contains(":udp:") {
        (listen("udp", 4000), listen("tcp-listen", 4000))
    } else {
        (listen("tcp-listen", 4001), listen("udp", 4001))
    };
    let next = listen(own["kind"].as_str().expect("a kind"), 4002);
    network(
        permission,
        &[own],
        &[other, next, connect_to("example.com", 443)],
    );
    vec![]
}

/// All the hub does when a connected app that asks for `permission` tries everything, and when
/// a peer sends every event (it may send each one that takes a permission): with the permission
/// allowed, or not.
fn everything(permission: &str, allowed: bool) -> Vec<Vec<Out>> {
    let base: &[&str] = if allowed { &[permission] } else { &[] };
    let events: Vec<&str> = METHODS
        .iter()
        .filter(|m| m.kind == Kind::Event)
        .map(|m| m.name)
        .chain(["gpu.changed"])
        .collect();
    let gated: Vec<&str> = events
        .iter()
        .copied()
        .filter(|name| event_permission(name).is_some())
        .collect();
    let mut bench = Bench::new(
        App {
            asks: &[permission],
            base,
            ..App::default()
        },
        json!({}),
        Peer {
            events: &gated,
            ..Peer::default()
        },
    );
    let mut calls: Vec<(&str, Value)> = METHODS
        .iter()
        .filter(|m| m.kind == Kind::Call)
        .map(|m| (m.name, json!({"name": "pw", "exe": "example.exe"})))
        .collect();
    calls.extend([
        ("gpu.status", json!({})),
        ("gpu.request", json!({"class": "chat", "why": "x"})),
        ("ai.ask", json!({"agent": "helper", "prompt": "x"})),
        ("image.generate", json!({"prompt": "x"})),
        ("modules.list", json!({})),
        ("hub.notify", json!({"title": "x", "body": "y"})),
        ("ui.window.open", json!({})),
        ("channel.open", json!({"module": PEER, "channel": "feed"})),
        ("net.open", connect_to("example.com", 443)),
        ("net.open", listen("udp", 4000)),
        ("net.open", listen("tcp-listen", 4001)),
        ("audio.inputs.set_mute", json!({"muted": true})),
        ("apps.watch", json!({"exe": "example.exe"})),
        ("facts.get", json!({"key": "example.thing.state"})),
        ("facts.get", json!({"key": "mic.state"})),
        ("facts.list", json!({"pattern": "*"})),
        ("facts.subscribe", json!({"pattern": "*"})),
        (
            "facts.set",
            json!({"key": "example.thing.state", "value": 1}),
        ),
    ]);
    let mut seen = Vec::new();
    for (method, params) in calls {
        seen.push(bench.request(bench.app, method, params).1);
    }
    for name in events {
        seen.push(bench.notify(bench.peer, name, json!({})));
    }
    for key in ["example.thing.state", "mic.state", "apps.running.example"] {
        seen.push(bench.router.publish(key, json!(true)));
    }
    seen
}
