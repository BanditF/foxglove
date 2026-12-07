//! The lab's side of one call to the running app's local API, over any wire (#1736).
//!
//! Kept apart from the pipe and from the rest of the lab (it needs `anyhow`, `serde_json` and the
//! plugin API only), so the app's own tests include this file and drive it through the hub's
//! router with Foxglove hosted (`app/src/foxglove/hub_link/tests.rs`): the same code the lab runs,
//! against the same router and module link Hideout runs, with no pipe and no window.
//!
//! What must hold:
//! - The lab reads the keyboard's health the same way whether Foxglove runs on its own or inside
//!   Hideout, through the address it finds (`foxglove-<user>`, which the hub serves when it hosts
//!   Foxglove).
//! - Hosted, the hub routes no `devices.*` call to Foxglove (contract section 6.3), so
//!   `devices.list` answers -32601. The lab then sends the call without `device`, and Foxglove
//!   answers it for the one keyboard it serves. The lab asks for nothing more than the call
//!   needs: `devices.read`, plus `art.write` for `art.select` only.
//! - A refusal because of who is asking (error 5) is shown in the words the app or the hub gave
//!   (`data.reason`: which permission, and where to allow it), never as a bare "denied" or
//!   "method not found". A call the hub doesn't pass to a hosted Foxglove says so and what to do.
use anyhow::{anyhow, Result};
use foxglove_plugin_api::rpc::{code, Error};
use serde_json::{json, Value};

/// One answer on the API's wire: the result, or the error the other end sent.
pub type Answer = std::result::Result<Value, Error>;

/// The API the lab asks for: the oldest that has what it calls (`art.select` / `art.status`,
/// 1.6, #630), not the newest this build knows. A lab built on a newer tree (#669's 1.7) then
/// still works with an app that speaks 1.6, and an older app is BLOCKED by name, not a FAIL.
pub const NEEDS: foxglove_plugin_api::Version = foxglove_plugin_api::Version { major: 1, minor: 6 };

/// What the hub calls itself in its answer to `initialize` (the router's `Settings::app`): the
/// lab is talking to Hideout, which hosts Foxglove, not to Foxglove on its own.
pub const HUB_APP: &str = "hideout";

/// The running app doesn't serve [`NEEDS`]: its message names the app's version (code 7).
#[derive(Debug)]
pub struct VersionMismatch(pub String);
impl std::fmt::Display for VersionMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "{} (foxglove-lab asks for API {NEEDS}): run the app built from this tree",
            self.0
        )
    }
}
impl std::error::Error for VersionMismatch {}

/// The app, or the hub that hosts it, refused a call because of who is asking (code 5).
/// `reason` is what it said: the refusal's `data.reason` (which permission, and where to allow
/// it) when there is one, else its message.
#[derive(Debug)]
pub struct Denied {
    pub method: String,
    pub reason: String,
    /// Hideout answered (it hosts Foxglove), not Foxglove on its own.
    pub hosted: bool,
}
impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let who = if self.hosted { "Hideout" } else { "Foxglove" };
        write!(
            f,
            "{}: {who} refused foxglove-lab (code 5): {}",
            self.method, self.reason
        )
    }
}
impl std::error::Error for Denied {}

/// Hideout hosts Foxglove and passes it no call by this name (-32601): the call exists only on
/// Foxglove's own pipe (contract section 6.3 keeps its area out of what Foxglove may provide).
#[derive(Debug)]
pub struct NotShared(pub String);
impl std::fmt::Display for NotShared {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "{}: Hideout answered that nothing it runs provides this call (Foxglove inside \
             Hideout serves only part of its API). To run this step, use Run Foxglove on its own \
             in Hideout's tray menu, then run the step again",
            self.0
        )
    }
}
impl std::error::Error for NotShared {}

/// The permissions the lab asks for to make `method`: only what that call needs.
pub fn permissions(method: &str) -> &'static [&'static str] {
    match method {
        "art.select" => &["devices.read", "art.write"],
        _ => &["devices.read"],
    }
}

/// `initialize`, the keyboard's id from `devices.list`, then `method` with it, over `ask` (one
/// request, its answer; `Err` when the wire itself failed).
pub fn exchange(
    ask: &mut dyn FnMut(&str, Value) -> Result<Answer>,
    method: &str,
    params: Value,
) -> Result<Value> {
    let init = ask(
        "initialize",
        json!({
            "api": NEEDS.to_string(),
            "client": {"name": "foxglove-lab", "version": env!("CARGO_PKG_VERSION")},
            "permissions": permissions(method),
        }),
    )?
    .map_err(|e| refused("initialize", e, false))?;
    let hosted = init["app"].as_str() == Some(HUB_APP);
    let mut params = params;
    match ask("devices.list", json!({}))? {
        Ok(v) => {
            let devices: foxglove_plugin_api::methods::Devices = serde_json::from_value(v)?;
            let device = devices
                .devices
                .first()
                .ok_or_else(|| anyhow!("the app has no keyboard with Foxglove's host link"))?
                .id
                .clone();
            params["device"] = json!(device);
        }
        // Hosted: `devices.*` stays out of what the hub routes to Foxglove, which answers a call
        // without `device` for the one keyboard it serves.
        Err(e) if hosted && e.code == code::METHOD_NOT_FOUND => {}
        Err(e) => return Err(refused("devices.list", e, hosted)),
    }
    ask(method, params)?.map_err(|e| refused(method, e, hosted))
}

/// The most characters of the other end's words the lab shows (a refusal's reason or an error
/// message); longer text is cut and ends in an ellipsis.
pub const MAX_WORDS: usize = 300;

/// A character that could hide or reorder what the terminal shows: control characters (ESC and
/// line breaks among them), direction marks and overrides, invisible format characters. The same
/// set as the app's `spoofing_char` (app/src/foxglove/api.rs).
fn spoofing_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{2069}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{E0000}'..='\u{E007F}'
        )
}

/// Text from whoever answers on the app's address, made safe to print: what must hold is that
/// it can't move the cursor, change colours, reverse or hide text, or fill the screen. Those
/// characters become spaces, runs of spaces one, and it is cut at [`MAX_WORDS`].
pub fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut n = 0;
    for c in text.chars() {
        let c = if spoofing_char(c) { ' ' } else { c };
        if c == ' ' && (out.is_empty() || out.ends_with(' ')) {
            continue;
        }
        if n == MAX_WORDS {
            out.push('\u{2026}');
            break;
        }
        out.push(c);
        n += 1;
    }
    out.trim_end().to_string()
}

/// An error answer as the lab reports it. The other end's words go through [`plain`].
pub fn refused(method: &str, e: Error, hosted: bool) -> anyhow::Error {
    let reason = e
        .data
        .as_ref()
        .and_then(|d| d["reason"].as_str())
        .map(plain)
        .filter(|r| !r.is_empty());
    let message = plain(&e.message);
    match e.code {
        code::VERSION => VersionMismatch(message).into(),
        code::DENIED => Denied {
            method: method.into(),
            reason: reason.unwrap_or(message),
            hosted,
        }
        .into(),
        code::METHOD_NOT_FOUND if hosted => NotShared(method.into()).into(),
        c => match reason {
            Some(r) => anyhow!("{method}: {message} (code {c}): {r}"),
            None => anyhow!("{method}: {message} (code {c})"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(code: i32, message: &str, reason: Option<&str>) -> Error {
        Error {
            code,
            message: message.into(),
            data: reason.map(|r| json!({ "reason": r })),
        }
    }

    /// A scripted other end: answers by method, records what was asked.
    fn script<'a>(
        answers: Vec<(&'static str, Answer)>,
        asked: &'a mut Vec<(String, Value)>,
    ) -> impl FnMut(&str, Value) -> Result<Answer> + 'a {
        move |m, p| {
            asked.push((m.to_string(), p));
            Ok(answers
                .iter()
                .find(|(n, _)| *n == m)
                .map(|(_, a)| a.clone())
                .unwrap_or_else(|| Err(err(code::METHOD_NOT_FOUND, "method not found", None))))
        }
    }

    #[test]
    fn alone_the_call_names_the_first_keyboard() {
        let mut asked = Vec::new();
        let mut ask = script(
            vec![
                (
                    "initialize",
                    Ok(json!({"api": "1.19", "app": "0.3.0", "granted": []})),
                ),
                (
                    "devices.list",
                    Ok(json!({"devices": [{"id": "kb-1", "name": "Corne",
                    "kind": "keyboard", "backend": "foxglove", "connected": true, "caps": []}]})),
                ),
                ("health.read", Ok(json!({"ok": true}))),
            ],
            &mut asked,
        );
        let v = exchange(&mut ask, "health.read", json!({})).unwrap();
        drop(ask);
        assert_eq!(v, json!({"ok": true}));
        assert_eq!(asked[2].1, json!({"device": "kb-1"}));
        assert_eq!(asked[0].1["permissions"], json!(["devices.read"]));
    }

    #[test]
    fn hosted_the_call_goes_without_a_device() {
        let mut asked = Vec::new();
        let mut ask = script(
            vec![
                (
                    "initialize",
                    Ok(json!({"api": "1.19", "app": HUB_APP, "granted": []})),
                ),
                ("health.read", Ok(json!({"ok": true}))),
            ],
            &mut asked,
        );
        exchange(&mut ask, "health.read", json!({})).unwrap();
        drop(ask);
        assert_eq!(asked[2].1, json!({}));
    }

    #[test]
    fn alone_a_missing_devices_list_is_still_an_error() {
        let mut asked = Vec::new();
        let mut ask = script(
            vec![(
                "initialize",
                Ok(json!({"api": "1.19", "app": "0.3.0", "granted": []})),
            )],
            &mut asked,
        );
        let e = exchange(&mut ask, "health.read", json!({})).unwrap_err();
        drop(ask);
        assert_eq!(asked.len(), 2, "never sent without a device");
        assert!(e.to_string().contains("devices.list"), "{e:#}");
        assert!(e.downcast_ref::<NotShared>().is_none());
    }

    #[test]
    fn a_refusal_says_what_the_hub_said_not_denied() {
        let words = "Hideout hasn't let \"foxglove-lab\" read the keyboard yet. Open Hideout, go \
                     to Apps and press Review\u{2026} on its line.";
        let e = refused(
            "health.read",
            err(code::DENIED, "denied", Some(words)),
            true,
        );
        let d = e.downcast_ref::<Denied>().expect("Denied");
        assert!(d.hosted);
        assert_eq!(d.reason, words);
        assert!(e.to_string().contains("Hideout refused") && e.to_string().contains("Review"));
        // No reason: the message stands in.
        let e = refused("art.select", err(code::DENIED, "not allowed", None), false);
        assert!(
            e.to_string().contains("Foxglove refused") && e.to_string().contains("not allowed")
        );
    }

    #[test]
    fn hosted_a_call_the_hub_does_not_pass_says_what_to_do() {
        let e = refused(
            "art.status",
            err(code::METHOD_NOT_FOUND, "method not found", None),
            true,
        );
        assert!(e.downcast_ref::<NotShared>().is_some());
        let s = e.to_string();
        assert!(
            s.contains("inside Hideout") && s.contains("Run Foxglove on its own"),
            "{s}"
        );
        // Alone, -32601 stays what it was.
        let e = refused(
            "art.status",
            err(code::METHOD_NOT_FOUND, "method not found", None),
            false,
        );
        assert!(e.downcast_ref::<NotShared>().is_none());
        assert!(e.to_string().contains("-32601"));
    }

    #[test]
    fn the_other_ends_words_cannot_steer_the_terminal() {
        // ESC sequences, a direction override, a line break and a zero-width space.
        let sly = "Allow it\u{1b}[2J\u{1b}[31m in \u{202E}edih\u{202C} Apps\nOK\u{200B}!";
        let e = refused("health.read", err(code::DENIED, sly, Some(sly)), true);
        let d = e.downcast_ref::<Denied>().unwrap();
        for s in [d.reason.as_str(), e.to_string().as_str()] {
            assert!(!s.chars().any(spoofing_char), "{s:?}");
        }
        assert_eq!(d.reason, "Allow it [2J [31m in edih Apps OK !");
        // The message too, on every arm.
        for code in [code::VERSION, code::BACKEND] {
            let e = refused("art.status", err(code, sly, None), false);
            assert!(!e.to_string().chars().any(spoofing_char), "{e}");
        }
        // Long words are cut.
        let long = "x".repeat(5000);
        let e = refused(
            "health.read",
            err(code::DENIED, "denied", Some(&long)),
            true,
        );
        let d = e.downcast_ref::<Denied>().unwrap();
        assert_eq!(d.reason.chars().count(), MAX_WORDS + 1);
        assert!(d.reason.ends_with('\u{2026}'));
        // Nothing left: the message stands in.
        let e = refused(
            "health.read",
            err(code::DENIED, "denied", Some("\u{1b}\u{202E}")),
            true,
        );
        assert_eq!(e.downcast_ref::<Denied>().unwrap().reason, "denied");
    }

    #[test]
    fn only_art_select_asks_for_art_write() {
        assert_eq!(permissions("art.select"), ["devices.read", "art.write"]);
        for m in ["health.read", "art.status", "behaviors.list"] {
            assert_eq!(permissions(m), ["devices.read"], "{m}");
        }
    }
}
