//! The Engines section of the Workbench page (plan A3 §4.2 B): whether Claude can run on this
//! PC, with Test, and the gaming reservation's line. The Workbench page (S1) puts
//! [`section`] under its own lines; a press of [`TEST`] runs
//! [`crate::route_local::LocalRoute::test`] off the page's thread and draws the answer.
//!
//! Every control's words are its accessible name. Nothing here says a number it doesn't have.

use std::path::Path;

use hideout_acp::EngineSpec;
use serde_json::{json, Value};

use crate::page::{heading, node, shown_name, toned, with_children};
use crate::route_local::Readiness;

/// The section's id.
pub const SECTION: &str = "wb-engines";
/// The local route's status value: Test hands the keyboard to it.
pub const LOCAL: &str = "wb-engine-local";
/// The Test button's id.
pub const TEST: &str = "wb-engine-test";

/// Said wherever the local route is paused because Gaming mode is on: the failed turn, the
/// prewarm line and the Engines section. One place, so the words and the accessible names agree.
pub const GAMING_WORDS: &str =
    "Paused while you're gaming. Turn off Gaming mode in the tray menu to continue.";
/// Said on a failed turn (and a reply that stopped while gaming): turning Gaming mode off changes
/// nothing on a conversation's page, so the step that is needed, Retry, is said.
pub const GAMING_TURN_WORDS: &str =
    "Paused while you're gaming. Turn off Gaming mode in the tray menu, then press Retry.";
/// The Engines section's value while Gaming mode is on.
pub const PAUSED: &str = "Paused";
/// The Engines section's gaming line.
pub const GAMING_LINE: &str = "wb-engine-gaming";

/// The status value's words and tone.
pub fn readiness_words(r: &Readiness, engine: &str) -> (String, &'static str) {
    match r {
        Readiness::NotChecked => ("Not checked yet. Press Test.".into(), "off"),
        Readiness::Checking => ("Checking…".into(), "active"),
        Readiness::Ready => ("Ready".into(), "ok"),
        Readiness::ServerStopped { server } => {
            let server = shown_name(server);
            (
                format!(
                    "{server}'s server isn't running. Start it in {server}, or set it to start at login, then press Test."
                ),
                "attention",
            )
        }
        Readiness::ToolMissing { server } => {
            let server = shown_name(server);
            (
                format!(
                    "{server}'s command-line tool isn't on this PC. Reinstall {server}, then press Test."
                ),
                "attention",
            )
        }
        Readiness::NeedsServer { server } => (
            format!(
                "Needs {}: install it on this PC, then press Test.",
                shown_name(server)
            ),
            "attention",
        ),
        Readiness::NeedsModel { model, server } => (
            format!(
                "Needs the model {}: download it in {}, then press Test.",
                shown_name(model),
                shown_name(server)
            ),
            "attention",
        ),
        Readiness::NotInstalled => (
            format!(
                "{engine} isn't installed on this PC. Press Test. If it still says this, \
                 reinstall Hideout."
            ),
            "attention",
        ),
    }
}

/// The reservation's line under the status, while the GPU is set aside for a game.
pub fn reserved_words(engine: &str) -> String {
    format!(
        "The GPU is set aside for a game, so {engine} can't run on this PC now. Press Release \
         GPU reservation in the tray menu when you're done."
    )
}

/// The section: its title, "{engine} on this PC" with its state, the reservation's line while
/// it is on, and Test.
pub fn section(r: &Readiness, reserved: bool, gaming: bool, engine: &str) -> Value {
    // While the GPU is set aside, "Ready" in green would contradict the line under it.
    let (words, tone) = match r {
        Readiness::Ready if gaming => (PAUSED.to_string(), "attention"),
        Readiness::Ready if reserved => ("Ready after the game.".to_string(), "attention"),
        r => readiness_words(r, engine),
    };
    let mut kids = vec![
        heading(format!("{SECTION}-title"), 2, "Engines"),
        node(
            "value",
            LOCAL,
            json!({
                "label": format!("{engine} on this PC"),
                "value": words,
                "tone": tone,
                "live": true,
            }),
        ),
    ];
    // Gaming mode's words win: the reservation's show only when it is on alone.
    if gaming {
        kids.push(toned(GAMING_LINE, GAMING_WORDS.to_string(), "attention"));
    } else if reserved {
        kids.push(toned(
            "wb-engine-reserved",
            reserved_words(engine),
            "attention",
        ));
    }
    kids.push(with_children(
        node("row", "wb-engine-buttons", json!({})),
        vec![node(
            "button",
            TEST,
            json!({"label": "Test", "focus_after": LOCAL}),
        )],
    ));
    with_children(node("column", SECTION, json!({})), kids)
}

/// Whether the engine's install at `install` matches its pins (Test's engine check). An
/// install not known yet is not installed.
pub fn engine_installed(spec: &EngineSpec, install: Option<&Path>) -> bool {
    install.is_some_and(|dir| spec.verify(dir).is_ok())
}
