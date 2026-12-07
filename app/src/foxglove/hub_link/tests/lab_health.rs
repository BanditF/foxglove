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
/// A VIA board's id: `devices.list` names it too, and it is never the one filled in.
const VIA_ID: &str = "via-3434:0250-sSERIAL42";

/// The app's handlers: `host` is the keyboard with Foxglove's host link (if any), `devices.list`
/// also names a VIA board (first, when there is no host keyboard), and `health.read` /
/// `lights.page` answer for the host keyboard alone. `fail_naming_it`: the handler fails with a
/// message that names the id it was given. Records what reached the handlers.
#[derive(Default)]
struct OneKeyboard {
    host: Option<&'static str>,
    fail_naming_it: bool,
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
    fn host_keyboard(&self) -> Option<String> {
        self.host.map(str::to_string)
    }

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
        let fail = |code, message: String| foxglove_plugin_api::rpc::Error {
            code,
            message,
            data: Some(json!({ "device": params["device"] })),
        };
        let device = params["device"].as_str().unwrap_or("");
        match method {
            "devices.list" => {
                let ids: Vec<&str> = [VIA_ID].into_iter().chain(self.host).collect();
                Ok(json!({ "devices": ids.iter().map(|id| json!({"id": id})).collect::<Vec<_>>() }))
            }
            "health.read" | "lights.page" if self.fail_naming_it => {
                Err(fail(6, format!("the read of {device} timed out")))
            }
            "health.read" | "lights.page" if self.host == Some(device) => Ok(json!(health())),
            "health.read" | "lights.page" => Err(fail(
                2,
                format!("no keyboard {device} with Foxglove's host link"),
            )),
            _ => Err(fail(-32601, "no method".into())),
        }
    }
}

/// The hub hosting Foxglove (handshake done) with `approve` deciding for outside tools.
fn hosted(approve: hideout_router::Approver) -> (Rig, Arc<OneKeyboard>) {
    hosted_with(
        approve,
        OneKeyboard {
            host: Some(KEYBOARD_ID),
            ..Default::default()
        },
    )
}

fn hosted_with(approve: hideout_router::Approver, app: OneKeyboard) -> (Rig, Arc<OneKeyboard>) {
    let app = Arc::new(app);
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
    // filled in its host keyboard and the handler got that id.
    let seen = app.seen.lock().unwrap();
    let names: Vec<&str> = seen.iter().map(|(m, _)| m.as_str()).collect();
    assert_eq!(names, ["health.read"], "{seen:?}");
    assert_eq!(seen[0].1["device"], KEYBOARD_ID);
}

#[test]
fn lights_page_reads_through_the_hub_without_a_device() {
    let (mut rig, app) = hosted(Box::new(|_, a| a.to_vec()));
    let t = rig.tool(&["devices.read"]);
    let r = rig.call(&t, "lights.page", json!({}));
    assert!(r["result"].is_object(), "{r}");
    assert_eq!(app.seen.lock().unwrap()[0].1["device"], KEYBOARD_ID);
}

#[test]
fn no_reply_to_a_call_the_module_filled_in_names_the_id() {
    // Answered, a handler that fails naming the id, and no host keyboard (a VIA board listed
    // first): none of the replies carries an id.
    let cases = [
        (Some(KEYBOARD_ID), false, None),
        (Some(KEYBOARD_ID), true, Some(6)),
        (None, false, Some(2)),
    ];
    for (host, fail_naming_it, code) in cases {
        let app = OneKeyboard {
            host,
            fail_naming_it,
            ..Default::default()
        };
        let (mut rig, app) = hosted_with(Box::new(|_, a| a.to_vec()), app);
        let t = rig.tool(&["devices.read"]);
        for m in FOR_THE_KEYBOARD {
            let r = rig.call(&t, m, json!({}));
            let text = r.to_string();
            assert!(
                !text.contains(KEYBOARD_ID) && !text.contains(VIA_ID),
                "{m} {host:?}: {text}"
            );
            match code {
                None => assert!(r["result"].is_object(), "{r}"),
                Some(c) => {
                    assert_eq!(error_code(&r), c, "{r}");
                    let words = if c == 2 && host.is_none() {
                        NO_KEYBOARD
                    } else {
                        FILLED_FAILED
                    };
                    assert_eq!(r["error"]["message"], words, "{r}");
                    assert!(r["error"].get("data").is_none(), "{r}");
                }
            }
        }
        // No host keyboard: the VIA board is never filled in, and the handler isn't asked.
        if host.is_none() {
            assert!(app.seen.lock().unwrap().is_empty());
        }
    }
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
    // Not filled in: the handler's own words, as standalone.
    assert_eq!(
        r["error"]["message"],
        "no keyboard another with Foxglove's host link"
    );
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
