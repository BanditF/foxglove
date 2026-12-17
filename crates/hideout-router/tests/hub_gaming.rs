// SPDX-License-Identifier: MIT
//! The hub's `hub.gaming` fact (contract v1.41, section 8.8): the user's toggle plus a running
//! game. The keyboard's game layer, counted only while a live app owns the `keyboard.*` route, is
//! a hint (`hub.gaming.why` reads `keyboard`) and never turns the fact on. What must hold: only
//! the hub writes it; an outside program reads it with no approval; the game layer alone holds
//! no compute; a stale `keyboard.game_mode` from an app that left shows no hint; and the user can
//! always turn it off. Window-free, no pipe.

use std::collections::BTreeMap;
use std::time::Instant;

use hideout_contract::capability::{tool_class, Holder, Source, ToolClass};
use hideout_contract::module::{Context, Module};
use hideout_router::gaming::{View, Why};
use hideout_router::{ConnId, ModuleEntry, Origin, Out, Router, Settings};
use serde_json::{json, Value};

const FOX: &str = "foxglove";
const READER: &str = "example.reader";

fn entry(id: &str, holder: Holder, granted: &[&str], catalog: Option<&[&str]>) -> ModuleEntry {
    ModuleEntry {
        id: id.into(),
        name: id.into(),
        holder,
        granted: granted.iter().map(|s| s.to_string()).collect(),
        catalog_provide: catalog.map(|c| c.iter().map(|s| s.to_string()).collect()),
        channel_risk: BTreeMap::new(),
        activate_on_call: false,
        panels: None,
        settings_dir: String::new(),
        data_dir: String::new(),
        registered_version: None,
    }
}

fn adopted(id: &str, granted: &[&str]) -> ModuleEntry {
    let mut e = entry(id, Holder::ThirdParty(Source::Sideload), granted, None);
    e.registered_version = Some("0.1.0".into());
    e
}

fn manifest(id: &str, provides: &str) -> Module {
    let family = if id == FOX { "foxglove" } else { "arete" };
    let text = format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"0.1.0\"\nkind = \"adopted\"\nfamily = \"{family}\"\nhub = \"1.0\"\nrun = [\"C:\\\\x\\\\x.exe\", \"hub\"]\nprovides = [{provides}]\n"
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

fn module(r: &mut Router, id: &str, now: Instant) -> ConnId {
    r.set_token(id, &format!("tok-{id}"));
    let c = r.connect(Origin::Pipe);
    let init = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
        "id":id,"version":"0.1.0","instance":"i","token":format!("tok-{id}"),"hub":"1.3",
        "api":{"foxglove":"1.13"}}});
    let out = r.receive(c, &init.to_string(), now);
    assert!(sends(&out, c)[0].get("result").is_some(), "{out:?}");
    c
}

fn register_facts(r: &mut Router, c: ConnId, facts: &[&str], now: Instant) -> Value {
    let reg = json!({"jsonrpc":"2.0","id":1,"method":"module.register","params":
        {"methods":[],"facts":facts,"channels":[],"apis":{}}});
    let out = r.receive(c, &reg.to_string(), now);
    r.receive(
        c,
        r#"{"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}"#,
        now,
    );
    sends(&out, c)[0]["result"]["rejected"].clone()
}

fn call(r: &mut Router, c: ConnId, id: i64, method: &str, params: Value, now: Instant) -> Vec<Out> {
    let m = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    r.receive(c, &m.to_string(), now)
}

fn reply(out: &[Out], c: ConnId) -> Value {
    sends(out, c).remove(0)
}

fn set(r: &mut Router, c: ConnId, key: &str, value: Value, now: Instant) -> Value {
    reply(
        &call(
            r,
            c,
            9,
            "facts.set",
            json!({"key": key, "value": value}),
            now,
        ),
        c,
    )
}

/// The hub with Foxglove (owner of `keyboard.*`) connected.
fn rig(now: Instant) -> (Router, ConnId) {
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(adopted(FOX, &[]));
    r.apply_manifest(&manifest(FOX, r#""facts:keyboard.*""#));
    let c = module(&mut r, FOX, now);
    assert_eq!(register_facts(&mut r, c, &["keyboard.*"], now), json!([]));
    (r, c)
}

fn why(r: &Router) -> Option<Value> {
    r.fact("hub.gaming.why").cloned()
}

fn code(v: &Value) -> i64 {
    v["error"]["code"].as_i64().expect("an error")
}

#[test]
fn at_rest_the_fact_is_false_and_has_no_reason() {
    let r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(why(&r), None);
    assert_eq!(r.gaming(), View::OFF);
}

#[test]
fn only_the_hub_writes_it() {
    let now = Instant::now();
    let (mut r, fox) = rig(now);
    // Not the app that owns keyboard.*, not an app granted a write to everything.
    let mut other = adopted(READER, &["facts.write:hub.*", "facts.write:hub.gaming"]);
    other.registered_version = Some("0.1.0".into());
    r.add_module(other);
    let o = module(&mut r, READER, now);
    for c in [fox, o] {
        for key in ["hub.gaming", "hub.gaming.why"] {
            let v = set(&mut r, c, key, json!(true), now);
            assert_eq!(code(&v), 5, "{key}: {v}");
        }
    }
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(why(&r), None);
}

/// The hub's own rule for a program outside Hideout: the free set only.
fn free_only() -> Router {
    Router::new(
        Settings::default(),
        Box::new(|_, a| {
            a.iter()
                .filter(|c| tool_class(c, None) == ToolClass::Free)
                .cloned()
                .collect()
        }),
    )
}

fn tool(r: &mut Router, perms: &[&str]) -> (ConnId, Value) {
    let c = r.connect(Origin::Pipe);
    r.set_peer_pid(c, 4242);
    r.set_peer_identity(
        c,
        Some(hideout_router::ToolId {
            image_path: r"C:\Tools\t.exe".into(),
            image_sha256: "aa".into(),
        }),
    );
    let params =
        json!({"client":{"name":"t","version":"1"},"hub":"1.4","api":{},"permissions":perms});
    let out = call(r, c, 0, "initialize", params, Instant::now());
    (c, reply(&out, c)["result"].clone())
}

#[test]
fn an_outside_tool_reads_the_bool_with_no_approval_and_not_the_reason() {
    let mut r = free_only();
    let now = Instant::now();
    let (c, result) = tool(
        &mut r,
        &["facts.read:hub.gaming", "facts.read:hub.gaming.why"],
    );
    // The free set only: the bool, not the reason.
    assert_eq!(result["granted"], json!(["facts.read:hub.gaming"]));
    let v = reply(
        &call(&mut r, c, 1, "facts.get", json!({"key": "hub.gaming"}), now),
        c,
    );
    assert_eq!(v["result"]["value"], json!(false));
    r.set_gaming_toggle(true);
    let v = reply(
        &call(&mut r, c, 2, "facts.get", json!({"key": "hub.gaming"}), now),
        c,
    );
    assert_eq!(v["result"]["value"], json!(true));
    let v = reply(
        &call(
            &mut r,
            c,
            3,
            "facts.get",
            json!({"key": "hub.gaming.why"}),
            now,
        ),
        c,
    );
    assert_eq!(code(&v), 5, "{v}");
    // And it never writes it.
    let v = set(&mut r, c, "hub.gaming", json!(false), now);
    assert_eq!(code(&v), 5, "{v}");
    assert_eq!(r.fact("hub.gaming"), Some(&json!(true)));
}

#[test]
fn the_toggle_publishes_the_fact_and_its_reason_and_tells_a_subscriber() {
    let now = Instant::now();
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(entry(
        READER,
        Holder::FirstParty,
        &["facts.read:hub.gaming"],
        Some(&[]),
    ));
    let c = module(&mut r, READER, now);
    let sub = call(
        &mut r,
        c,
        1,
        "facts.subscribe",
        json!({"pattern": "hub.gaming"}),
        now,
    );
    let n = reply(&sub, c)["result"]["subscription"].clone();
    let out = r.set_gaming_toggle(true);
    let told = sends(&out, c);
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["method"], "facts.changed");
    assert_eq!(told[0]["params"]["subscription"], n);
    assert_eq!(told[0]["params"]["value"], json!(true));
    assert_eq!(why(&r), Some(json!("toggle")));
    // A second `true` says nothing again.
    assert!(sends(&r.set_gaming_toggle(true), c).is_empty());
    let out = r.set_gaming_toggle(false);
    assert_eq!(sends(&out, c)[0]["params"]["value"], json!(false));
    assert_eq!(why(&r), None, "the reason goes with gaming");
    assert_eq!(r.gaming(), View::OFF);
}

#[test]
fn the_keyboard_game_layer_is_a_hint_and_holds_nothing_while_its_app_is_connected() {
    let now = Instant::now();
    let (mut r, fox) = rig(now);
    assert!(set(&mut r, fox, "keyboard.game_mode", json!(true), now)["result"].is_object());
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(why(&r), Some(json!("keyboard")));
    assert_eq!(
        r.gaming(),
        View {
            on: false,
            why: Some(Why::Keyboard)
        }
    );
    assert_eq!(
        r.gaming().line(),
        "off (keyboard game layer is on; it pauses nothing)"
    );
    assert!(set(&mut r, fox, "keyboard.game_mode", json!(false), now)["result"].is_object());
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(why(&r), None);
}

/// The incident's class: the cache keeps an app's last value after it quits.
#[test]
fn a_stale_game_layer_after_the_app_left_is_not_gaming() {
    let now = Instant::now();
    let (mut r, fox) = rig(now);
    set(&mut r, fox, "keyboard.game_mode", json!(true), now);
    assert_eq!(why(&r), Some(json!("keyboard")));
    r.disconnect(fox);
    // The app's word goes with its last connection: unknown, not off.
    assert_eq!(r.fact("keyboard.game_mode"), None);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(why(&r), None);
    // The app comes back: the old value does not, so gaming stays off until it reports again.
    let fox = module(&mut r, FOX, now);
    register_facts(&mut r, fox, &["keyboard.*"], now);
    assert_eq!(
        r.fact("hub.gaming"),
        Some(&json!(false)),
        "a reconnect alone brings nothing back"
    );
    set(&mut r, fox, "keyboard.game_mode", json!(true), now);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(why(&r), Some(json!("keyboard")), "a fresh report is a hint");
    // A stale value the hub finds with no app at all, as at a start, is off too.
    let mut cold = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    cold.publish("keyboard.game_mode", json!(true));
    assert_eq!(cold.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(cold.fact("hub.gaming.why"), None);
}

#[test]
fn a_writer_that_owns_no_route_does_not_count() {
    let now = Instant::now();
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.add_module(adopted(READER, &["facts.write:keyboard.game_mode"]));
    let c = module(&mut r, READER, now);
    set(&mut r, c, "keyboard.game_mode", json!(true), now);
    assert_eq!(r.fact("keyboard.game_mode"), Some(&json!(true)));
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
}

#[test]
fn a_keyboard_that_goes_away_clears_the_layer() {
    let now = Instant::now();
    let (mut r, fox) = rig(now);
    set(&mut r, fox, "keyboard.game_mode", json!(true), now);
    // The app clears it when the keyboard disconnects (a null value removes the fact).
    set(&mut r, fox, "keyboard.game_mode", Value::Null, now);
    assert_eq!(r.fact("keyboard.game_mode"), None);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
}

#[test]
fn the_toggle_names_itself_first_and_off_turns_gaming_off_whatever_the_layer_says() {
    let now = Instant::now();
    let (mut r, fox) = rig(now);
    set(&mut r, fox, "keyboard.game_mode", json!(true), now);
    r.set_gaming_toggle(true);
    assert_eq!(why(&r), Some(json!("toggle")));
    // Off with the layer still on: the user's click turns gaming off.
    r.set_gaming_toggle(false);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert!(!r.gaming_toggle());
}

/// The layer holds nothing, so an off click overrides nothing there: toggle on then off while
/// the layer is on leaves the hint (`why` keyboard, the hint line), never hidden.
#[test]
fn toggling_on_then_off_while_the_layer_is_on_keeps_the_hint() {
    let now = Instant::now();
    let (mut r, fox) = rig(now);
    set(&mut r, fox, "keyboard.game_mode", json!(true), now);
    assert_eq!(why(&r), Some(json!("keyboard")));
    r.set_gaming_toggle(true);
    assert_eq!(why(&r), Some(json!("toggle")));
    r.set_gaming_toggle(false);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(why(&r), Some(json!("keyboard")));
    assert_eq!(
        r.gaming().line(),
        "off (keyboard game layer is on; it pauses nothing)"
    );
    // An off click with no toggle on changes nothing either.
    r.set_gaming_toggle(false);
    assert_eq!(why(&r), Some(json!("keyboard")));
    // The same layer value again, and the layer going off, then on: the hint follows the layer.
    set(&mut r, fox, "keyboard.game_mode", json!(true), now);
    assert_eq!(why(&r), Some(json!("keyboard")));
    set(&mut r, fox, "keyboard.game_mode", json!(false), now);
    assert_eq!(why(&r), None);
    set(&mut r, fox, "keyboard.game_mode", json!(true), now);
    assert_eq!(why(&r), Some(json!("keyboard")));
}

#[test]
fn an_app_that_leaves_takes_its_hint_and_its_old_value_does_not_come_back() {
    let now = Instant::now();
    let (mut r, fox) = rig(now);
    set(&mut r, fox, "keyboard.game_mode", json!(true), now);
    r.set_gaming_toggle(true);
    assert_eq!(why(&r), Some(json!("toggle")));
    r.set_gaming_toggle(false);
    assert_eq!(why(&r), Some(json!("keyboard")));
    // The app leaves: the hint goes with it.
    r.disconnect(fox);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(why(&r), None);
    let fox = module(&mut r, FOX, now);
    register_facts(&mut r, fox, &["keyboard.*"], now);
    assert_eq!(
        r.fact("hub.gaming"),
        Some(&json!(false)),
        "the old layer value does not come back"
    );
    assert_eq!(why(&r), None);
    // A fresh report from the app is a new layer, and shows as a hint.
    set(&mut r, fox, "keyboard.game_mode", json!(true), now);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(why(&r), Some(json!("keyboard")));
}

#[test]
fn turning_it_off_with_no_layer_on_ignores_nothing() {
    let now = Instant::now();
    let (mut r, fox) = rig(now);
    r.set_gaming_toggle(true);
    r.set_gaming_toggle(false);
    set(&mut r, fox, "keyboard.game_mode", json!(true), now);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(why(&r), Some(json!("keyboard")));
}

#[test]
fn the_hub_watch_hears_each_change_for_the_tray() {
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    let early = r.watch_facts(vec![String::new()]);
    assert!(early.iter().any(
        |o| matches!(o, Out::Fact { key, value } if key == "hub.gaming" && *value == json!(false))
    ));
    let out = r.set_gaming_toggle(true);
    let keys: Vec<(&str, &Value)> = out
        .iter()
        .filter_map(|o| match o {
            Out::Fact { key, value } => Some((key.as_str(), value)),
            _ => None,
        })
        .collect();
    assert!(keys.contains(&("hub.gaming", &json!(true))), "{keys:?}");
    assert!(
        keys.contains(&("hub.gaming.why", &json!("toggle"))),
        "{keys:?}"
    );
}

/// The hub issues no model load itself; this is the fact's whole truth table through the router.
#[test]
fn every_input_combination_gives_the_derived_value() {
    let now = Instant::now();
    for toggle in [false, true] {
        for layer in [false, true] {
            for live in [false, true] {
                let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
                let mut fox = None;
                if live {
                    r.add_module(adopted(FOX, &[]));
                    r.apply_manifest(&manifest(FOX, r#""facts:keyboard.*""#));
                    let c = module(&mut r, FOX, now);
                    register_facts(&mut r, c, &["keyboard.*"], now);
                    fox = Some(c);
                }
                if layer {
                    r.publish("keyboard.game_mode", json!(true));
                }
                // (An off click with the layer on keeps the hint, tested above.)
                if toggle {
                    r.set_gaming_toggle(true);
                }
                // The layer never holds: the fact is the toggle alone, whatever the layer says.
                assert_eq!(
                    r.fact("hub.gaming"),
                    Some(&json!(toggle)),
                    "toggle {toggle} layer {layer} live {live}"
                );
                let shown = if toggle {
                    Some(json!("toggle"))
                } else if layer && live {
                    Some(json!("keyboard"))
                } else {
                    None
                };
                assert_eq!(why(&r), shown, "toggle {toggle} layer {layer} live {live}");
                let _ = fox;
            }
        }
    }
}

/// The games class (v1.42): the app watch's bool joins gaming, names itself, and the exit takes
/// it back. Mock only: the router is told what the watch would say.
#[test]
fn a_running_game_holds_gaming_on_until_it_exits() {
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.set_gaming_game(true);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(true)));
    assert_eq!(why(&r), Some(json!("game")));
    assert_eq!(
        r.gaming(),
        View {
            on: true,
            why: Some(Why::Game)
        }
    );
    assert_eq!(r.gaming().line(), "on (game running)");
    // The user's own toggle names itself first, and the game's exit then leaves it on.
    r.set_gaming_toggle(true);
    assert_eq!(why(&r), Some(json!("toggle")));
    r.set_gaming_game(false);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(true)));
    r.set_gaming_toggle(false);
    // Exit clears it.
    r.set_gaming_game(true);
    assert_eq!(why(&r), Some(json!("game")));
    r.set_gaming_game(false);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(why(&r), None);
}

#[test]
fn turning_it_off_while_a_game_runs_ignores_that_game_until_it_exits() {
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.set_gaming_game(true);
    // The click on the tray item.
    r.set_gaming_toggle(false);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(
        why(&r),
        Some(json!("not_gaming")),
        "a set-aside game still runs"
    );
    // The watch says it again (another process of the game, a window): still ignored.
    r.set_gaming_game(true);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    // The game exits: the ignore is over, and the next game counts.
    r.set_gaming_game(false);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    r.set_gaming_game(true);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(true)));
    assert_eq!(why(&r), Some(json!("game")));
}

#[test]
fn a_game_can_be_set_aside_and_the_layer_stays_a_hint() {
    let now = Instant::now();
    let (mut r, fox) = rig(now);
    set(&mut r, fox, "keyboard.game_mode", json!(true), now);
    r.set_gaming_game(true);
    assert_eq!(why(&r), Some(json!("game")));
    // One click sets the game aside; the layer was never holding anything. While the set-aside
    // game runs its words come first; when it ends, the hint is there again.
    r.set_gaming_toggle(false);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(why(&r), Some(json!("not_gaming")));
    r.set_gaming_game(false);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(why(&r), Some(json!("keyboard")));
}

#[test]
fn the_hub_watch_hears_a_game_for_the_tray() {
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.watch_facts(vec![String::new()]);
    let out = r.set_gaming_game(true);
    let keys: Vec<(&str, &Value)> = out
        .iter()
        .filter_map(|o| match o {
            Out::Fact { key, value } => Some((key.as_str(), value)),
            _ => None,
        })
        .collect();
    assert!(keys.contains(&("hub.gaming", &json!(true))), "{keys:?}");
    assert!(
        keys.contains(&("hub.gaming.why", &json!("game"))),
        "{keys:?}"
    );
}

// The change log (#1987): one line per change of (on, why), never per fact read.

fn logs(out: &[Out]) -> Vec<String> {
    out.iter()
        .filter_map(|o| match o {
            Out::Log(l) => Some(l.clone()),
            _ => None,
        })
        .collect()
}

fn layer(r: &mut Router, c: ConnId, on: bool, now: Instant) -> Vec<String> {
    let out = call(
        r,
        c,
        9,
        "facts.set",
        json!({"key": "keyboard.game_mode", "value": on}),
        now,
    );
    logs(&out)
}

const ON_TOGGLE: &str = "gaming: on (why=toggle; game=none; inputs: toggle=true game=false keyboard_layer=false owner_live=true)";
const HINT: &str = "gaming: keyboard layer GAME seen (hint only, nothing held)";

#[test]
fn the_change_log_says_each_flip_once_with_its_reason() {
    let now = Instant::now();
    let (mut r, fox) = rig(now);
    // Off -> toggle, and the unchanged recompute says nothing.
    assert_eq!(logs(&r.set_gaming_toggle(true)), [ON_TOGGLE]);
    assert!(logs(&r.set_gaming_toggle(true)).is_empty());
    // Toggle -> off.
    assert_eq!(
        logs(&r.set_gaming_toggle(false)),
        ["gaming: off (was toggle for 0s)"]
    );
    assert!(logs(&r.set_gaming_toggle(false)).is_empty());
    // A game starts: the exe file name, never the path; the exit says off.
    assert_eq!(
        logs(&r.set_gaming_game_named(true, Some(r"C:\Games\Tarkov\EscapeFromTarkov.exe".into()))),
        ["gaming: on (why=game; game=EscapeFromTarkov.exe; inputs: toggle=false game=true keyboard_layer=false owner_live=true)"]
    );
    assert!(logs(&r.set_gaming_game_named(true, Some("Other.exe".into()))).is_empty());
    assert_eq!(
        logs(&r.set_gaming_game(false)),
        ["gaming: off (was game for 0s)"]
    );
    // The layer alone is a hint: one line per change, and the same value again says nothing.
    assert_eq!(layer(&mut r, fox, true, now), [HINT]);
    assert!(layer(&mut r, fox, true, now).is_empty());
    assert!(layer(&mut r, fox, false, now).is_empty());
    assert_eq!(layer(&mut r, fox, true, now), [HINT]);
    // The hint never says on/off; the toggle on top of it does, with the layer in the inputs.
    assert_eq!(
        logs(&r.set_gaming_toggle(true)),
        ["gaming: on (why=toggle; game=none; inputs: toggle=true game=false keyboard_layer=true owner_live=true)"]
    );
    // The layer moving while gaming is already on is no hint.
    assert!(layer(&mut r, fox, false, now).is_empty());
    assert!(layer(&mut r, fox, true, now).is_empty());
}

#[test]
fn two_inputs_changing_in_one_step_log_once_when_the_view_is_the_same() {
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    assert_eq!(logs(&r.set_gaming_toggle(true)).len(), 1);
    // The game starts under the toggle: the view still says toggle, so no second line.
    assert!(logs(&r.set_gaming_game_named(true, Some("g.exe".into()))).is_empty());
    // Toggle off with the game running: the off click sets the game aside, so it is off.
    assert_eq!(
        logs(&r.set_gaming_toggle(false)),
        ["gaming: off (was toggle for 0s)"]
    );
}

#[test]
fn the_log_is_not_written_by_reads() {
    let r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    let _ = (r.gaming(), r.fact("hub.gaming"), r.fact("hub.gaming.why"));
}

// ---- Gaming v2, hub part (contract v1.50): named games, set aside per process, check state ----

use hideout_router::gaming::{Check, Proc};

const TARKOV: &str = "Escape from Tarkov";

fn proc(pid: u32, created: u64, name: &str) -> Proc {
    Proc {
        pid,
        created,
        exe: format!("{}.exe", name.replace(' ', "")),
        name: name.into(),
    }
}

fn hub() -> Router {
    Router::new(Settings::default(), Box::new(|_, a| a.to_vec()))
}

fn games(r: &Router) -> Value {
    r.fact("hub.gaming.games").cloned().expect("the games fact")
}

fn fact_keys(out: &[Out]) -> Vec<String> {
    out.iter()
        .filter_map(|o| match o {
            Out::Fact { key, .. } => Some(key.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_games_fact_is_there_at_rest_and_names_the_running_games() {
    let mut r = hub();
    assert_eq!(
        games(&r),
        json!({"check": "ok", "running": [], "set_aside": []})
    );
    r.set_gaming_games(vec![
        proc(10, 1, TARKOV),
        proc(11, 2, "Rust"),
        proc(12, 3, TARKOV),
    ]);
    // One entry per name, in start order.
    assert_eq!(
        games(&r),
        json!({"check": "ok", "running": [TARKOV, "Rust"], "set_aside": []})
    );
    assert_eq!(r.fact("hub.gaming"), Some(&json!(true)));
    assert_eq!(
        r.gaming_reading().line(),
        "on (Escape from Tarkov and Rust are running)"
    );
}

/// The fact goes out with the others, and only when something changed.
#[test]
fn the_games_fact_is_published_only_on_change() {
    let mut r = hub();
    r.watch_facts(vec![String::new()]);
    let out = r.set_gaming_games(vec![proc(10, 1, TARKOV)]);
    assert!(fact_keys(&out).contains(&"hub.gaming.games".to_string()));
    // The same report again: nothing at all.
    assert!(fact_keys(&r.set_gaming_games(vec![proc(10, 1, TARKOV)])).is_empty());
    // A second process of the same game: the fact's value is the same, so it is not sent.
    let out = r.set_gaming_games(vec![proc(10, 1, TARKOV), proc(11, 2, TARKOV)]);
    assert!(
        !fact_keys(&out).contains(&"hub.gaming.games".to_string()),
        "{out:?}"
    );
    // The toggle on top: hub.gaming stays true, why changes, games does not.
    let keys = fact_keys(&r.set_gaming_toggle(true));
    assert_eq!(keys, ["hub.gaming.why"]);
}

#[test]
fn before_the_first_scan_the_check_is_checking_and_nothing_holds() {
    let mut r = hub();
    let out = r.set_gaming_watch_expected();
    assert_eq!(
        logs(&out),
        ["gaming: the game check is now checking (was ok)"]
    );
    assert_eq!(games(&r)["check"], "checking");
    assert!(!r.gaming_reading().on && r.gaming_reading().unknown());
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(why(&r), None);
    // The first scan, with no game: ok, off.
    r.set_gaming_games(Vec::new());
    assert_eq!(games(&r)["check"], "ok");
    assert!(!r.gaming_reading().unknown());
    assert_eq!(r.gaming_reading().line(), "off");
}

#[test]
fn the_toggle_holds_through_checking_and_unavailable() {
    let mut r = hub();
    r.set_gaming_watch_expected();
    r.set_gaming_toggle(true);
    assert_eq!(r.gaming_reading().line(), "on (you turned it on)");
    r.set_gaming_watch_ended();
    assert_eq!(r.gaming_reading().line(), "on (you turned it on)");
    assert_eq!(r.fact("hub.gaming"), Some(&json!(true)));
    r.set_gaming_toggle(false);
    assert!(r.gaming_reading().unknown());
}

#[test]
fn an_ended_watch_is_unavailable_clears_the_games_and_the_set_aside() {
    let mut r = hub();
    r.set_gaming_watch_expected();
    r.set_gaming_games(vec![proc(10, 1, TARKOV)]);
    r.set_gaming_not_gaming();
    assert_eq!(games(&r)["set_aside"], json!([TARKOV]));
    let out = r.set_gaming_watch_ended();
    assert_eq!(
        logs(&out),
        ["gaming: the game check is now unavailable (was ok)"]
    );
    assert_eq!(
        games(&r),
        json!({"check": "unavailable", "running": [], "set_aside": []})
    );
    assert!(r.gaming_reading().unknown() && !r.gaming_reading().on);
    assert_eq!(why(&r), None);
    // A watch that reports again is back: and the old set-aside is not remembered.
    r.set_gaming_games(vec![proc(10, 1, TARKOV)]);
    assert_eq!(
        r.gaming_reading().line(),
        "on (Escape from Tarkov is running)"
    );
}

#[test]
fn not_gaming_sets_the_running_games_aside_until_their_own_process_exits() {
    let mut r = hub();
    r.set_gaming_games(vec![proc(10, 1, TARKOV)]);
    let out = r.set_gaming_not_gaming();
    assert_eq!(
        logs(&out)[0],
        "Gaming mode: \"I'm not gaming\" from the tray (set aside: Escape from Tarkov)"
    );
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(why(&r), Some(json!("not_gaming")));
    assert_eq!(
        games(&r),
        json!({"check": "ok", "running": [], "set_aside": [TARKOV]})
    );
    assert_eq!(
        r.gaming_reading().line(),
        "off (you said you're not gaming; Escape from Tarkov stays set aside until it closes)"
    );
    // The same process reported again, with a window or a helper: still aside.
    r.set_gaming_games(vec![proc(10, 1, TARKOV)]);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    // Its exit ends the override: plain off, nothing set aside.
    r.set_gaming_games(Vec::new());
    assert_eq!(why(&r), None);
    assert_eq!(
        games(&r),
        json!({"check": "ok", "running": [], "set_aside": []})
    );
    assert_eq!(r.gaming_reading().line(), "off");
}

#[test]
fn the_same_game_started_again_is_a_new_process_and_holds_again() {
    let mut r = hub();
    r.set_gaming_games(vec![proc(10, 1, TARKOV)]);
    r.set_gaming_not_gaming();
    // Closed and started again: a new id.
    r.set_gaming_games(Vec::new());
    r.set_gaming_games(vec![proc(20, 5, TARKOV)]);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(true)));
    assert_eq!(why(&r), Some(json!("game")));
    // The same pid with a new creation time (Windows reuses ids): also a new process, even if
    // the exit was never seen.
    r.set_gaming_not_gaming();
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    r.set_gaming_games(vec![proc(20, 6, TARKOV)]);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(true)));
}

#[test]
fn a_second_game_while_the_first_is_set_aside_holds_and_is_named_alone() {
    let mut r = hub();
    r.set_gaming_games(vec![proc(10, 1, TARKOV)]);
    r.set_gaming_not_gaming();
    r.set_gaming_games(vec![proc(10, 1, TARKOV), proc(11, 2, "Rust")]);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(true)));
    assert_eq!(why(&r), Some(json!("game")));
    assert_eq!(
        games(&r),
        json!({"check": "ok", "running": ["Rust"], "set_aside": [TARKOV]})
    );
    assert_eq!(r.gaming_reading().line(), "on (Rust is running)");
    // "I'm not gaming" sets it aside too, and the log names only the one that held.
    let out = r.set_gaming_not_gaming();
    assert_eq!(
        logs(&out)[0],
        "Gaming mode: \"I'm not gaming\" from the tray (set aside: Rust)"
    );
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(
        games(&r),
        json!({"check": "ok", "running": [], "set_aside": [TARKOV, "Rust"]})
    );
    // The first game exits: the second stays aside.
    r.set_gaming_games(vec![proc(11, 2, "Rust")]);
    assert_eq!(games(&r)["set_aside"], json!(["Rust"]));
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
}

/// Set aside is per process: a game with two processes holds until both are set aside, and a
/// process that starts later holds.
#[test]
fn set_aside_is_per_process_not_per_name() {
    let mut r = hub();
    r.set_gaming_games(vec![proc(10, 1, TARKOV)]);
    r.set_gaming_not_gaming();
    r.set_gaming_games(vec![proc(10, 1, TARKOV), proc(11, 2, TARKOV)]);
    assert_eq!(
        r.fact("hub.gaming"),
        Some(&json!(true)),
        "the new process holds"
    );
    assert_eq!(games(&r)["running"], json!([TARKOV]));
    assert_eq!(games(&r)["set_aside"], json!([]));
    r.set_gaming_not_gaming();
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    // Only the old process exits: the game is still set aside (its other process is).
    r.set_gaming_games(vec![proc(11, 2, TARKOV)]);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(games(&r)["set_aside"], json!([TARKOV]));
}

#[test]
fn unchecking_with_the_toggle_and_a_game_sets_the_game_aside_and_one_click_ends_the_hold() {
    let mut r = hub();
    r.set_gaming_games(vec![proc(10, 1, TARKOV)]);
    r.set_gaming_toggle(true);
    assert_eq!(
        r.gaming_reading().line(),
        "on (you turned it on; Escape from Tarkov is running)"
    );
    r.set_gaming_toggle(false);
    assert_eq!(
        r.fact("hub.gaming"),
        Some(&json!(false)),
        "one click ends the hold"
    );
    assert_eq!(games(&r)["set_aside"], json!([TARKOV]));
    assert_eq!(why(&r), Some(json!("not_gaming")));
    // The toggle on keeps the set-aside list, and a later off click doesn't bring it back.
    r.set_gaming_toggle(true);
    assert_eq!(why(&r), Some(json!("toggle")));
    assert_eq!(games(&r)["set_aside"], json!([TARKOV]));
    assert_eq!(r.gaming_reading().line(), "on (you turned it on)");
    r.set_gaming_toggle(false);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
}

/// The toggle always wins: "I'm not gaming" while it is on changes nothing that holds.
#[test]
fn the_toggle_wins_over_not_gaming() {
    let mut r = hub();
    r.set_gaming_toggle(true);
    r.set_gaming_games(vec![proc(10, 1, TARKOV)]);
    r.set_gaming_not_gaming();
    assert_eq!(r.fact("hub.gaming"), Some(&json!(true)));
    assert_eq!(why(&r), Some(json!("toggle")));
    assert_eq!(r.gaming_reading().line(), "on (you turned it on)");
}

/// A Hideout restart is a new router: nothing is set aside, and a game that runs holds again
/// after the first scan (checking before it).
#[test]
fn a_restart_forgets_the_set_aside_and_the_game_holds_again() {
    let mut r = hub();
    r.set_gaming_games(vec![proc(10, 1, TARKOV)]);
    r.set_gaming_not_gaming();
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    drop(r);
    let mut r = hub();
    r.set_gaming_watch_expected();
    assert!(r.gaming_reading().unknown());
    assert_eq!(games(&r)["set_aside"], json!([]));
    r.set_gaming_games(vec![proc(10, 1, TARKOV)]);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(true)));
    assert_eq!(why(&r), Some(json!("game")));
}

#[test]
fn long_names_are_cut_in_the_fact() {
    let mut r = hub();
    r.set_gaming_games(vec![proc(1, 1, &"x".repeat(40))]);
    let name = games(&r)["running"][0].as_str().unwrap().to_string();
    assert_eq!(name.chars().count(), 30);
    assert!(name.ends_with('\u{2026}'));
}

/// Mutation guard for the precedence and the per-process rule: these four facts must differ
/// between a hub that follows the rules and the two natural mistakes. If someone makes the
/// set-aside per name, or lets it beat the toggle, this test fails.
#[test]
fn the_rules_fail_when_the_set_aside_is_per_name_or_beats_the_toggle() {
    // Per-name would keep Tarkov quiet after a restart of the game.
    let mut r = hub();
    r.set_gaming_games(vec![proc(1, 1, TARKOV)]);
    r.set_gaming_not_gaming();
    r.set_gaming_games(vec![]);
    r.set_gaming_games(vec![proc(2, 2, TARKOV)]);
    assert!(r.gaming_reading().on, "the relaunched game holds");
    // A set-aside that beats the toggle would turn this off.
    let mut r = hub();
    r.set_gaming_games(vec![proc(1, 1, TARKOV)]);
    r.set_gaming_not_gaming();
    r.set_gaming_toggle(true);
    assert!(r.gaming_reading().on, "the toggle wins");
    assert_eq!(r.gaming_reading().check, Check::Ok);
}

#[test]
fn the_change_log_still_says_the_exe_name_and_each_flip_once() {
    let mut r = hub();
    let out = r.set_gaming_games(vec![proc(10, 1, TARKOV)]);
    assert_eq!(
        logs(&out),
        ["gaming: on (why=game; game=EscapefromTarkov.exe; inputs: toggle=false game=true keyboard_layer=false owner_live=false)"]
    );
    assert!(logs(&r.set_gaming_games(vec![proc(10, 1, TARKOV)])).is_empty());
    // Setting it aside is the flip to off.
    let out = r.set_gaming_not_gaming();
    assert_eq!(logs(&out).len(), 2, "{:?}", logs(&out));
    assert!(logs(&out)[1].starts_with("gaming: off (was game for"));
    // The exit while aside: not_gaming to none is no flip of on/off.
    assert!(logs(&r.set_gaming_games(Vec::new())).is_empty());
}

/// A module holding `facts.read:hub.gaming.games`, as `holder` (the grant is in the entry: the
/// hub's own gate is what is tested, not the grant).
fn reader_of_games(r: &mut Router, id: &str, holder: Holder, now: Instant) -> ConnId {
    let mut e = entry(id, holder, &["facts.read:hub.*"], None);
    e.registered_version = Some("0.1.0".into());
    r.add_module(e);
    r.apply_manifest(&manifest(id, ""));
    module(r, id, now)
}

fn game_check(r: &mut Router, c: ConnId, now: Instant) -> Vec<Value> {
    let get = reply(
        &call(
            r,
            c,
            20,
            "facts.get",
            json!({"key": "hub.gaming.games"}),
            now,
        ),
        c,
    );
    let list = reply(
        &call(r, c, 21, "facts.list", json!({"pattern": "hub.*"}), now),
        c,
    );
    vec![get, list]
}

/// #2022: the names of the running games are never a program outside Hideout's to read, as the app
/// facts are not. It is never granted, is refused with a plain next step, and a wide read leaves
/// the key out.
#[test]
fn an_outside_tool_never_reads_the_games_even_when_the_hub_would_grant_all() {
    let mut r = hub();
    let now = Instant::now();
    r.set_gaming_games(vec![proc(10, 1, TARKOV)]);
    let (c, result) = tool(&mut r, &["facts.read:hub.gaming.games", "facts.read:hub.*"]);
    let granted = result["granted"].to_string();
    assert!(!granted.contains("hub.gaming.games"), "{granted}");
    let got = game_check(&mut r, c, now);
    assert_eq!(code(&got[0]), 5, "{}", got[0]);
    let why = got[0]["error"]["data"]["reason"].to_string() + &got[0].to_string();
    assert!(
        why.contains("Only an app you allowed in Hideout can"),
        "{why}"
    );
    assert!(!got[0].to_string().contains(TARKOV));
    // Whatever a wide read lists, the games are not in it.
    if let Some(list) = got[1]["result"]["facts"].as_array() {
        assert!(
            list.iter().all(|f| f["key"] != "hub.gaming.games"),
            "{list:?}"
        );
    }
    assert!(!got[1].to_string().contains(TARKOV), "{}", got[1]);
    // A subscriber to the wide pattern hears the other facts and never the games.
    let s = reply(
        &call(
            &mut r,
            c,
            22,
            "facts.subscribe",
            json!({"pattern": "hub.*"}),
            now,
        ),
        c,
    );
    if s.get("result").is_some() {
        let out = r.set_gaming_games(vec![proc(10, 1, TARKOV), proc(11, 2, "Rust")]);
        for v in sends(&out, c) {
            assert_ne!(v["params"]["key"], json!("hub.gaming.games"), "{v}");
            assert!(!v.to_string().contains("Rust"), "{v}");
        }
    }
}

/// An app (a module, whatever its holder) needs the Allow, as for any status: with no grant it is
/// refused, with the grant it reads the names. A program outside Hideout never gets it.
#[test]
fn a_module_needs_the_allow_and_an_outside_program_never_gets_it() {
    let mut r = hub();
    let now = Instant::now();
    r.set_gaming_games(vec![proc(10, 1, TARKOV)]);
    // No grant: refused, and the wide read leaves the names out.
    let mut e = entry(
        "example.nogrant",
        Holder::ThirdParty(Source::Sideload),
        &["facts.read:hub.gaming"],
        None,
    );
    e.registered_version = Some("0.1.0".into());
    r.add_module(e);
    r.apply_manifest(&manifest("example.nogrant", ""));
    let c = module(&mut r, "example.nogrant", now);
    let got = game_check(&mut r, c, now);
    assert_eq!(code(&got[0]), 5, "{}", got[0]);
    assert!(!got[1].to_string().contains(TARKOV), "{}", got[1]);
    // The Allow (here a sideloaded module's grant): it reads the names.
    let c = reader_of_games(
        &mut r,
        "example.allowed",
        Holder::ThirdParty(Source::Sideload),
        now,
    );
    let got = game_check(&mut r, c, now);
    assert_eq!(
        got[0]["result"]["value"]["running"],
        json!([TARKOV]),
        "{}",
        got[0]
    );
    assert!(got[1].to_string().contains(TARKOV), "{}", got[1]);
    // An outside program is refused whatever it is allowed.
    let (t, _) = tool(&mut r, &["facts.read:hub.*"]);
    let got = game_check(&mut r, t, now);
    assert_eq!(code(&got[0]), 5, "{}", got[0]);
    assert!(!got[1].to_string().contains(TARKOV), "{}", got[1]);
}

/// The permission itself: not grantable to an outside program or an MCP client, an ordinary ask
/// for an app.
#[test]
fn the_games_permission_is_not_grantable_to_an_outside_program() {
    use hideout_contract::capability::{check_grantable, Capability};
    let cap = Capability::parse("facts.read:hub.gaming.games").unwrap();
    assert_eq!(tool_class(&cap, None), ToolClass::Never);
    for h in [Holder::OutsideTool, Holder::Mcp] {
        assert!(check_grantable(&cap, h).is_err());
    }
    for h in [
        Holder::FirstParty,
        Holder::ModulesModule,
        Holder::HideoutCli,
        Holder::ThirdParty(Source::Sideload),
        Holder::ThirdParty(Source::Unsigned),
        Holder::Private(Source::UserKey),
    ] {
        assert!(check_grantable(&cap, h).is_ok());
    }
    // The consent line is still plain.
    assert_eq!(
        hideout_contract::permission::fact_words(true, "hub.gaming.games"),
        "see which games are running"
    );
}
