//! `foxglove-lab health` through the hub with Foxglove hosted (#1736): the lab's own call code
//! (included from the lab crate, not a copy), the hub's router and this module link, in
//! process. No pipe, no window, no keyboard: the app's handlers are a fake with one keyboard.
//!
//! What must hold: the lab reads the keyboard's health through the hub as it does from Foxglove
//! on its own; the hub still routes no `devices.*` call to Foxglove and checks the caller's
//! permission as before; a refusal because of who is asking reaches the lab in the hub's words.

use std::sync::{Arc, Mutex};

use foxglove_plugin_api::methods::{Health, HealthLevel, HealthRow};

use super::*;

#[path = "../../../../../crates/foxglove-lab/src/app_api/wire.rs"]
mod lab_wire;

const KEYBOARD_ID: &str = "kb-1";

/// The app's handlers with one keyboard: `devices.list` names it, `health.read` answers for it
/// alone. Records what reached them.
#[derive(Default)]
struct OneKeyboard {
    seen: Mutex<Vec<(String, Value)>>,
}

fn health() -> Health {
    Health {
        level: HealthLevel::Ok,
        rows: vec![HealthRow {
            subsystem: "knob".into(),
            item: "encoder".into(),
            level: HealthLevel::Ok,
            detail: "turns seen".into(),
            code: None,
        }],
        codes: Vec::new(),
    }
}

impl foxglove_plugin_host::Devices for OneKeyboard {
    fn call_from(
        &self,
        _conn: u64,
        method: &str,
        params: Value,
    ) -> Result<Value, foxglove_plugin_api::rpc::Error> {
        self.seen
            .lock()
            .unwrap()
            .push((method.into(), params.clone()));
        let fail = |code, message: &str| foxglove_plugin_api::rpc::Error {
            code,
            message: message.into(),
            data: None,
        };
        match method {
            "devices.list" => Ok(json!({"devices": [{"id": KEYBOARD_ID, "name": "Corne",
                "kind": "keyboard", "backend": "foxglove", "connected": true, "caps": []}]})),
            "health.read" | "lights.page" if params["device"] == KEYBOARD_ID => Ok(json!(health())),
            "health.read" | "lights.page" => Err(fail(2, "no keyboard with Foxglove's host link")),
            _ => Err(fail(-32601, "no method")),
        }
    }
}

/// The hub hosting Foxglove (handshake done) with `approve` deciding for outside tools.
fn hosted(approve: hideout_router::Approver) -> (Rig, Arc<OneKeyboard>) {
    let app = Arc::new(OneKeyboard::default());
    let g = granted_all();
    let g: Vec<&str> = g.iter().map(String::as_str).collect();
    let mut rig = Rig::approving(&g, TOKEN, approve);
    rig.link = Link::new(Vec::new(), launch()).with_devices(app.clone());
    let steps = rig.connect(&keyboard());
    assert!(steps.contains(&Step::Ready), "{steps:?}");
    (rig, app)
}

/// The lab's `exchange` over a new connection to the hub's address: each request goes through
/// the router (and the module, when routed); the answer is what the lab would read.
fn lab_call(rig: &mut Rig, method: &str) -> anyhow::Result<Value> {
    let conn = rig.router.connect(Origin::Pipe);
    let mut next = 0u64;
    let mut ask = |m: &str, params: Value| -> anyhow::Result<lab_wire::Answer> {
        next += 1;
        let line = json!({"jsonrpc": "2.0", "id": next, "method": m, "params": params});
        let got = rig.deliver(conn, &line.to_string());
        let reply = got
            .into_iter()
            .find(|v| v["id"] == json!(next))
            .ok_or_else(|| anyhow::anyhow!("{m}: no answer"))?;
        Ok(match reply.get("error") {
            Some(e) => Err(serde_json::from_value(e.clone())?),
            None => Ok(reply["result"].clone()),
        })
    };
    lab_wire::exchange(&mut ask, method, json!({}))
}

#[test]
fn lab_health_reads_through_the_hub_with_foxglove_hosted() {
    let (mut rig, app) = hosted(Box::new(|_, a| a.to_vec()));
    let v = lab_call(&mut rig, "health.read").expect("health through the hub");
    let h: Health = serde_json::from_value(v).unwrap();
    assert_eq!(h, health());
    // The hub kept devices.list out (the lab's own one never reached the app); the module
    // looked its keyboard up itself and the handler got the id.
    let seen = app.seen.lock().unwrap();
    let names: Vec<&str> = seen.iter().map(|(m, _)| m.as_str()).collect();
    assert_eq!(names, ["devices.list", "health.read"], "{seen:?}");
    assert_eq!(seen[1].1["device"], KEYBOARD_ID);
}

#[test]
fn the_hub_still_routes_no_devices_call_to_foxglove() {
    let (mut rig, app) = hosted(Box::new(|_, a| a.to_vec()));
    let t = rig.tool_named(&["devices.read"], "foxglove-lab");
    let r = rig.call(&t, "devices.list", json!({}));
    assert_eq!(error_code(&r), -32601, "{r}");
    assert!(app.seen.lock().unwrap().is_empty(), "never reached the app");
}

#[test]
fn a_call_that_names_its_keyboard_is_passed_on_as_it_came() {
    let (mut rig, app) = hosted(Box::new(|_, a| a.to_vec()));
    let t = rig.tool(&["devices.read"]);
    let r = rig.call(&t, "health.read", json!({"device": "another"}));
    assert_eq!(error_code(&r), 2, "{r}");
    let seen = app.seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "no lookup: {seen:?}");
    assert_eq!(seen[0].1, json!({"device": "another"}));
}

#[test]
fn without_devices_read_the_router_refuses_in_words_and_the_app_is_never_asked() {
    // Hideout lets this program do nothing yet: the refusal is about who asks.
    let (mut rig, app) = hosted(Box::new(|_, _| Vec::new()));
    let e = lab_call(&mut rig, "health.read").unwrap_err();
    let d = e
        .downcast_ref::<lab_wire::Denied>()
        .unwrap_or_else(|| panic!("a refusal, not {e:#}"));
    assert!(d.hosted);
    assert_eq!(d.method, "devices.list");
    let said = e.to_string();
    assert!(
        said.contains("Hideout refused foxglove-lab") && !said.contains("-32601"),
        "{said}"
    );
    // The router's own words (data.reason), not its bare message.
    assert!(
        d.reason != "denied" && d.reason.contains("Hideout"),
        "{d:?}"
    );
    assert!(app.seen.lock().unwrap().is_empty());
}

#[test]
fn a_lab_step_the_hub_does_not_pass_to_foxglove_says_what_to_do() {
    let (mut rig, app) = hosted(Box::new(|_, a| a.to_vec()));
    let e = lab_call(&mut rig, "art.status").unwrap_err();
    let n = e
        .downcast_ref::<lab_wire::NotShared>()
        .unwrap_or_else(|| panic!("not shared, not {e:#}"));
    assert_eq!(n.0, "art.status");
    assert!(e.to_string().contains("Run Foxglove on its own"), "{e:#}");
    assert!(app.seen.lock().unwrap().is_empty());
}

#[test]
fn every_served_call_that_takes_only_a_keyboard_may_leave_it_out() {
    // `DeviceParams` alone: the keyboard. (`pc_lighting.set_zone`'s `device` is one of the PC's
    // lighting devices, which `pc_lighting.list` names through the hub.)
    for m in SERVED {
        let row = foxglove_plugin_api::methods::find(m).unwrap();
        let schema = (row.params)();
        let keyboard_only = schema["required"] == json!(["device"]);
        assert_eq!(FOR_THE_KEYBOARD.contains(m), keyboard_only, "{m}");
    }
}
