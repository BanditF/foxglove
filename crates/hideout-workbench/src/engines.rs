//! The Engines section of the Workbench page (plan A3 §4.2 B): whether Claude can run on this
//! PC, with Test, and the gaming reservation's line. The Workbench page (S1) puts
//! [`section`] under its own lines; a press of [`TEST`] runs
//! [`crate::route_local::LocalRoute::test`] off the page's thread and draws the answer.
//!
//! Every control's words are its accessible name. Nothing here says a number it doesn't have.

use std::path::Path;

use hideout_acp::model::EngineFilesWhy;
use hideout_acp::EngineSpec;
use serde_json::{json, Value};

use crate::page::{heading, node, shown_name, toned, with_children};
use crate::route_local::warm::Sleep;
use crate::route_local::Readiness;
use crate::sleep::{self, Setting};

/// The section's id.
pub const SECTION: &str = "wb-engines";
/// The local route's status value: Test hands the keyboard to it.
pub const LOCAL: &str = "wb-engine-local";
/// The Test button's id.
pub const TEST: &str = "wb-engine-test";

/// Said wherever the local route is paused because Gaming mode is on: the failed turn, the
/// prewarm line and the Engines section. One place, so the words and the accessible names agree.
pub const GAMING_WORDS: &str = crate::gaming::ENGINE_UNNAMED;
/// Said on a failed turn (and a reply that stopped while gaming): turning Gaming mode off changes
/// nothing on a conversation's page, so the step that is needed, Retry, is said.
pub const GAMING_TURN_WORDS: &str = crate::gaming::TURN_UNNAMED;
/// The Engines section's value while Gaming mode is on.
pub const PAUSED: &str = "Paused";
/// The Engines section's gaming line.
pub const GAMING_LINE: &str = "wb-engine-gaming";

/// The Engines value while Claude is ready and its model is unloaded, loading, or loaded (SD3).
/// Gaming mode, the reservation and every problem line win over these.
pub const READY_ASLEEP: &str = "Ready, asleep";
pub const READY_WAKING: &str = "Ready, waking…";
pub const READY_AWAKE: &str = "Ready, awake";

/// What the Engines section shows of the sleep setting (SD3): the live state (None: the app
/// doesn't know it, so no sleep word is said) and the setting as the file says it.
pub struct SleepView<'a> {
    pub state: Option<Sleep>,
    pub setting: &'a Setting,
}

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
        Readiness::NotInstalled { why } => (engine_files_words(why, engine), "attention"),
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
/// it is on, Test, and (SD3, where the app has a local route) how long Claude may sit unused
/// before it sleeps.
pub fn section(
    r: &Readiness,
    reserved: bool,
    gaming: bool,
    engine: &str,
    sleep: Option<&SleepView>,
) -> Value {
    section_with(r, reserved, gaming, engine, sleep, None)
}

/// [`section`] with the Memory rows (W3-3): the default for new conversations, after the sleep
/// note and before Long conversations. Drawn while Gaming mode is on too: a pick saves, and
/// nothing loads.
pub fn section_with(
    r: &Readiness,
    reserved: bool,
    gaming: bool,
    engine: &str,
    sleep: Option<&SleepView>,
    memory: Option<&crate::memory::View>,
) -> Value {
    section_say(
        r,
        reserved,
        gaming,
        engine,
        sleep,
        memory,
        &crate::gaming::Cause::Unnamed,
        None,
    )
}

/// [`section_with`] with what Gaming mode says (gaming v2): `cause` names why the hold is on
/// (said when `gaming`), and `note` is the line for a check that can't say no game runs (said
/// only while nothing is held).
#[allow(clippy::too_many_arguments)]
pub fn section_say(
    r: &Readiness,
    reserved: bool,
    gaming: bool,
    engine: &str,
    sleep: Option<&SleepView>,
    memory: Option<&crate::memory::View>,
    cause: &crate::gaming::Cause,
    note: Option<&str>,
) -> Value {
    // While the GPU is set aside, "Ready" in green would contradict the line under it.
    let (words, tone) = match r {
        Readiness::Ready if gaming => (PAUSED.to_string(), "attention"),
        Readiness::Ready if reserved => ("Ready after the game.".to_string(), "attention"),
        // (SD3) Only a state the app knows adds a sleep word.
        Readiness::Ready => match sleep.and_then(|s| s.state) {
            Some(Sleep::Asleep) => (READY_ASLEEP.to_string(), "ok"),
            Some(Sleep::Waking) => (READY_WAKING.to_string(), "active"),
            Some(Sleep::Awake) => (READY_AWAKE.to_string(), "ok"),
            None => readiness_words(r, engine),
        },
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
        kids.push(toned(GAMING_LINE, cause.engine(), "attention"));
    } else if reserved {
        kids.push(toned(
            "wb-engine-reserved",
            reserved_words(engine),
            "attention",
        ));
    }
    // Nothing is held here: the line says the check isn't sure, and what to do.
    if let (false, Some(words)) = (gaming, note) {
        kids.push(toned(GAMING_LINE, words.to_string(), "info"));
    }
    kids.push(with_children(
        node("row", "wb-engine-buttons", json!({})),
        vec![node(
            "button",
            TEST,
            json!({"label": "Test", "focus_after": LOCAL}),
        )],
    ));
    // After Test, so that Test stays next to the value it re-checks. Drawn while Gaming mode is
    // on too: a pick saves, and nothing loads.
    if let Some(s) = sleep {
        kids.extend(sleep::rows(engine, s.setting));
    }
    if let Some(v) = memory {
        kids.extend(crate::memory::rows(v));
    }
    with_children(node("column", SECTION, json!({})), kids)
}

/// Whether the engine's install at `install` matches its pins (Test's engine check). An
/// install not known yet is not installed.
pub fn engine_installed(spec: &EngineSpec, install: Option<&Path>) -> bool {
    engine_check(spec, install, false).is_none()
}

/// (#2015) Why the engine at `install` isn't installed, as one phrase for the log (None: it
/// is). The same check as [`engine_installed`].
pub fn engine_problem(spec: &EngineSpec, install: Option<&Path>) -> Option<String> {
    engine_check(spec, install, false).map(|(_, why)| why)
}

/// The Engines check, once: which of the card's cases it is and one phrase for the log, or None
/// when the engine matches its pins. `saved`: the folder came from `engine_install`, so a
/// missing program there is the saved folder gone. Hashes the engine's files at most once, and
/// never looks at a network or device folder.
pub fn engine_check(
    spec: &EngineSpec,
    install: Option<&Path>,
    saved: bool,
) -> Option<(EngineFilesWhy, String)> {
    use hideout_acp::EngineProblem as P;
    let Some(dir) = install else {
        return Some((
            EngineFilesWhy::NoFolder,
            "no folder to look for the engine in".into(),
        ));
    };
    if crate::settings::not_local(dir) {
        let why = if saved {
            EngineFilesWhy::SavedGone
        } else {
            EngineFilesWhy::NoProgram
        };
        return Some((why, crate::settings::Found::NotLooked.phrase()));
    }
    let e = spec.verify(dir).err()?;
    let why = match &e {
        P::NotInstalled if saved => EngineFilesWhy::SavedGone,
        P::NotInstalled => EngineFilesWhy::NoProgram,
        P::NotPinned => EngineFilesWhy::NotPinned,
        P::Damaged { path } => EngineFilesWhy::Changed { file: path.clone() },
        P::Denied { .. } => EngineFilesWhy::Blocked,
        P::Spec(_) => EngineFilesWhy::CantStart,
    };
    Some((why, e.to_string()))
}

/// The Engines value for an engine whose check failed: the same case the card would show, in
/// Test's words (no message was sent).
pub fn engine_files_words(why: &EngineFilesWhy, engine: &str) -> String {
    match why {
        EngineFilesWhy::NoFolder | EngineFilesWhy::NoProgram => format!(
            "{engine}'s helper program isn't installed on this PC. Every conversation needs it. \
             This version of Hideout can't install it yet: ask whoever set up Hideout on this \
             PC, then press Test."
        ),
        EngineFilesWhy::SavedGone => format!(
            "The folder set for {engine}'s helper program doesn't have it any more. Put it back \
             in that folder, then press Test."
        ),
        EngineFilesWhy::Blocked => format!(
            "Windows didn't let Hideout open {engine}'s helper program. Check that your \
             security software allows it, then press Test."
        ),
        EngineFilesWhy::NotPinned => format!(
            "This version of Hideout can't check {engine}'s files. Update or reinstall \
             Hideout, then press Test."
        ),
        EngineFilesWhy::Changed { .. } => format!(
            "{engine}'s helper program on this PC isn't the one this version of Hideout \
             expects. Ask whoever set up Hideout on this PC to put back the matching files, \
             then press Test."
        ),
        EngineFilesWhy::CantStart => format!(
            "{engine} wouldn't start on this PC. Press Test. If it fails again, restart Hideout, \
             then press Test."
        ),
    }
}
