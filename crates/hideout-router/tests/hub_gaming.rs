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
    assert_eq!(why(&r), None);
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
    // One click sets the game aside; the layer was never holding anything, and stays a hint.
    r.set_gaming_toggle(false);
    assert_eq!(r.fact("hub.gaming"), Some(&json!(false)));
    assert_eq!(why(&r), Some(json!("keyboard")));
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
