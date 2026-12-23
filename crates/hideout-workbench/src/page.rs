//! A conversation's page as a Hideout panel tree (contract §5.2): header with the Mode and
//! Model choices, the engine's state (a live status line, a quiet context line, the cost
//! where the route has a real one), the one line about what the engine did by itself, the
//! transcript with its cards, the composer.
//!
//! Engine text reaches the tree only through the client's display accessors (`shown_*`,
//! [`hideout_acp::visible`]): never a raw title, path, command, diff or plan. Every control's
//! words are its accessible name. A missing reading is never drawn as 0.

use std::path::Path;

use hideout_acp::model::{
    shown_plan, Answer, Approval, Card, EngineFilesWhy, Failure, Item, LineKind, PictureKey,
    PlanStatus, ToolCall, TurnEnd,
};
use hideout_acp::visible;
use serde_json::{json, Value};

use crate::conversation::{Conversation, Notice, Phase};
use crate::undo::{self, Refusal, StepState, StepView, Why};

/// The longest command a card shows; the rest is counted.
pub const SHOWN_COMMAND: usize = 300;
/// The most characters of one reply's text in the tree (the hub's node text cap is 16 KiB).
pub const SHOWN_REPLY: usize = 12_000;

pub(crate) fn node(kind: &str, id: impl Into<String>, props: Value) -> Value {
    json!({"type": kind, "id": id.into(), "props": props})
}

pub(crate) fn label(id: impl Into<String>, text: impl Into<String>) -> Value {
    node("label", id, json!({"text": text.into()}))
}

/// A heading: the hub has no heading prop on a label, so it is one line of the safe markdown
/// subset (§5.2), `#` for a page's own title and `##` for a section; its words are said as
/// written, without the marks.
pub fn heading(id: impl Into<String>, level: usize, text: &str) -> Value {
    let marks = "#".repeat(level.clamp(1, 3));
    node(
        "markdown",
        id,
        json!({"text": format!("{marks} {}", visible::one_line(text))}),
    )
}

pub(crate) fn toned(id: impl Into<String>, text: impl Into<String>, tone: &str) -> Value {
    node("label", id, json!({"text": text.into(), "tone": tone}))
}

pub(crate) fn button(id: impl Into<String>, words: impl Into<String>) -> Value {
    node(
        "button",
        id,
        json!({"label": words.into(), "focus_after": STATUS}),
    )
}

pub(crate) fn with_children(mut n: Value, children: Vec<Value>) -> Value {
    n["children"] = Value::Array(children);
    n
}

/// The status line's id: buttons hand the keyboard to it after a press.
pub const STATUS: &str = "wb-state";
/// The message field of a conversation's page and of the new-conversation page: the one field
/// that sets `activity` (contract v1.46).
pub const COMPOSER: &str = "wb-composer";

/// The status line's words and tone.
pub fn status(c: &Conversation) -> (String, &'static str) {
    let waiting = c.thread.waiting();
    match c.phase {
        Phase::Starting if c.waiting_room => (live_limit_words(), "attention"),
        Phase::Starting => match &c.preparing {
            Some(step) => (step.clone(), "active"),
            None => (format!("Starting {}…", c.engine), "active"),
        },
        // Under a refused start or a failure with no engine left, "Ready" (or "Closed to save
        // memory") would contradict the line above it (review 1761 S8): nothing runs, and the
        // line says what to do.
        Phase::Ready | Phase::Closed
            if !c.engine_live && (last_failed(c) || last_interrupted(c)) =>
        {
            ("Not running".into(), "off")
        }
        Phase::Closed => (
            "Closed to save memory. Send a message to pick it up again.".into(),
            "off",
        ),
        _ if c.held() => ("Messages paused".into(), "attention"),
        Phase::Working if waiting > 0 => {
            let s = if waiting == 1 { "" } else { "s" };
            (format!("Waiting for you: {waiting} card{s}"), "attention")
        }
        // A0: local compaction can take minutes; it shows as its own state.
        Phase::Working if c.thread.compacting() => ("Compacting…".into(), "active"),
        // (W3-4e) Nothing has come for a while on the user's own key: the one thing the app
        // knows. Only a key conversation ever carries the flag; the route is checked again here.
        Phase::Working if c.still_waiting && c.key_route => {
            (crate::quiet::STILL_WAITING.into(), "active")
        }
        Phase::Working => (format!("{} is working", c.engine), "active"),
        // Muted: right under a failure, a green "Ready" would read as "all good".
        Phase::Ready => ("Ready".into(), "off"),
    }
}

/// The live limit's words (plan A3 §4.2 M): the message is kept and waits for room.
pub fn live_limit_words() -> String {
    format!(
        "{} conversations are working. Your message is kept; it sends when one of them finishes, \
         or press Stop in one of them.",
        hideout_acp::lifecycle::MAX_LIVE
    )
}

/// The last turn ended with a failure (its line and Retry are on the page).
fn last_failed(c: &Conversation) -> bool {
    matches!(
        c.thread.turns.last().and_then(|t| t.end.as_ref()),
        Some(TurnEnd::Failed(_))
    )
}

/// The last turn is one Hideout closed during: nothing runs, and its line says what to do.
fn last_interrupted(c: &Conversation) -> bool {
    interrupted(c.thread.turns.last().and_then(|t| t.end.as_ref()))
}

/// A turn Hideout closed during (the app or the PC stopped mid-reply, plan A3 §4.2 K).
fn interrupted(end: Option<&TurnEnd>) -> bool {
    matches!(end, Some(TurnEnd::Stopped(r)) if r == hideout_acp::model::INTERRUPTED)
}

/// The words under a turn Hideout closed during.
pub const INTERRUPTED_WORDS: &str =
    "Hideout closed during this reply. Send a message to continue. The conversation is kept.";

/// A card's words when Hideout closed before the user answered it.
pub fn closed_before_answer(engine: &str) -> String {
    format!(
        "Hideout closed before you answered, so {engine} was told no. Send your message again \
         to have {engine} ask again."
    )
}

/// Thousands with commas: 262144 -> "262,144".
fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// The context meter, quiet: one muted line of body text, "Context: 42,286 of 262,144
/// tokens". With no reading it says so and shows no number. (The hub's `meter` bar draws full
/// width in the accent colour, and a `value` in large type: both too loud for a line on every
/// page.)
pub fn context_meter(c: &Conversation) -> Value {
    let u = c.thread.usage.clone().unwrap_or_default();
    let words = match (u.used, u.size) {
        (Some(used), Some(size)) => format!("{} of {} tokens", count(used), count(size)),
        _ => "no reading yet".to_string(),
    };
    toned("wb-context", format!("Context: {words}"), "off")
}

/// The cost line, only where the route's cost figures are real and the engine sent one.
pub fn cost_line(c: &Conversation) -> Option<Value> {
    if !c.show_cost {
        return None;
    }
    let cost = c.thread.usage.as_ref()?.cost.as_ref()?;
    let amount = if cost.currency == "USD" {
        format!("${:.2}", cost.amount)
    } else {
        format!("{:.2} {}", cost.amount, cost.currency)
    };
    Some(label("wb-cost", format!("Cost so far: {amount}")))
}

/// The words of the one line about the engine moving by itself.
pub fn notice_words(n: &Notice, engine: &str) -> String {
    let stuck = |what: String, back: &str| {
        format!(
            "{engine} switched itself to {what} and wouldn't switch back to {back}, so Hideout \
             won't send messages until it does. Press Retry to switch it back."
        )
    };
    match n {
        Notice::ModeRestored { left, back } => {
            format!("{engine} switched itself to {left}. Hideout switched it back to {back}.")
        }
        Notice::ModeStuck { left, back } => stuck(left.clone(), back),
        Notice::ModelRestored { left, back } => format!(
            "{engine} switched itself to the model {left}. Hideout switched it back to {back}."
        ),
        Notice::ModelStuck { left, back } => stuck(format!("the model {left}"), back),
        // (#2117 slice 5)
        Notice::AsksFirst {
            because,
            about,
            back,
        } => format!(
            "{engine} asks before every change in this reply, because {because} may not have \
             finished. Mode goes back to {back} after you answer about {about}. To stop being \
             asked, press Don't ask about this again under the step."
        ),
        Notice::ModeBack { back } => format!("Mode is back to {back}."),
        Notice::BackFailed { back } => {
            format!("Mode is still Manual. Pick {back} in Mode if you want it back.")
        }
        Notice::AskFailed {
            because,
            about,
            manual,
        } => format!(
            "{engine} didn't switch to {manual}, so this message wasn't sent: {because} may not \
             have finished, and {engine} must ask before changing {about} again. Press Send \
             again; if it still isn't sent, pick {manual} in Mode, then press Send."
        ),
    }
}

/// The one line about the engine moving by itself, with Retry while Send is paused.
fn notice(c: &Conversation) -> Vec<Value> {
    let Some(n) = &c.notice else {
        return vec![];
    };
    // (#2117 slice 5) The Mode is kept by id, and named as the engine names it now.
    let named = match n {
        Notice::AsksFirst {
            because,
            about,
            back,
        } => Notice::AsksFirst {
            because: because.clone(),
            about: about.clone(),
            back: c.mode_shown(back),
        },
        Notice::ModeBack { back } => Notice::ModeBack {
            back: c.mode_shown(back),
        },
        Notice::BackFailed { back } => Notice::BackFailed {
            back: c.mode_shown(back),
        },
        other => other.clone(),
    };
    let words = notice_words(&named, &c.engine);
    if !n.pauses() {
        // (#2117 slice 5) The lines about Manual and the Mode coming back are announced.
        let mut line = match n {
            Notice::AsksFirst { .. } | Notice::AskFailed { .. } | Notice::BackFailed { .. } => {
                toned("wb-notice", words, "attention")
            }
            _ => label("wb-notice", words),
        };
        if matches!(
            n,
            Notice::AsksFirst { .. }
                | Notice::ModeBack { .. }
                | Notice::BackFailed { .. }
                | Notice::AskFailed { .. }
        ) {
            line["props"]["live"] = json!(true);
        }
        return vec![line];
    }
    vec![with_children(
        node("column", "wb-notice-card", json!({})),
        vec![
            toned("wb-notice", words, "attention"),
            with_children(
                node("row", "wb-notice-buttons", json!({})),
                vec![button("wb-retry", "Retry")],
            ),
        ],
    )]
}

/// (#2015) The failed-start line for each way the engine's files can fail. No file names or
/// internals: the log has them. Each says what to do next.
pub fn engine_files_words(why: &EngineFilesWhy, engine: &str) -> String {
    match why {
        // Hideout's default place has no program: nothing installed it, and this version of
        // Hideout can't (nothing in it installs the helper), so neither Test nor a reinstall of
        // Hideout would change it. Every conversation runs through the helper, the ones on the
        // model on this PC too, so the line doesn't offer that as a way around.
        EngineFilesWhy::NoFolder | EngineFilesWhy::NoProgram => format!(
            "{engine}'s helper program isn't installed on this PC, so your message wasn't sent. \
             Every conversation needs it, including ones that use the model on this PC. This \
             version of Hideout can't install it yet: ask whoever set up Hideout on this PC to \
             install it, then press Retry."
        ),
        EngineFilesWhy::SavedGone => format!(
            "The folder set for {engine}'s helper program doesn't have it any more, so your \
             message wasn't sent. Put it back in that folder, then press Retry."
        ),
        EngineFilesWhy::Blocked => format!(
            "Windows didn't let Hideout open {engine}'s helper program, so your message wasn't \
             sent. Check that your security software allows it, then press Retry."
        ),
        EngineFilesWhy::NotPinned => format!(
            "This version of Hideout can't check {engine}'s files, so your message wasn't sent. \
             Update or reinstall Hideout, then press Retry."
        ),
        // The files are there but are not the ones this version expects (or one is extra): a
        // reinstall of Hideout doesn't bring them, so the step is the matching files.
        EngineFilesWhy::Changed { .. } => format!(
            "{engine}'s helper program on this PC isn't the one this version of Hideout expects, \
             so your message wasn't sent. Ask whoever set up Hideout on this PC to put back the \
             matching files, then press Retry."
        ),
        EngineFilesWhy::CantStart => format!(
            "{engine} wouldn't start on this PC, so your message wasn't sent. Press Retry. If it \
             fails again, restart Hideout, then press Retry."
        ),
    }
}

/// A turn's failure, in words that say what to do next (plan §5).
pub fn failure_words(f: &Failure, engine: &str) -> String {
    failure_words_for(f, engine, false)
}

/// The words for a failed turn on the key route (`key_route`) or on this PC.
pub fn failure_words_for(f: &Failure, engine: &str, key_route: bool) -> String {
    match f {
        // (W3-4b) A key start's own lines (the plan's three, plus the shape's).
        Failure::NeedsKey if key_route => format!(
            "{engine} with your API key needs a key first. Open Engines on the Workbench page, paste your key and press Save, then press Retry here."
        ),
        Failure::NeedsKey => {
            format!("{engine} needs your API key. Open Engines, paste the key, then press Save.")
        }
        Failure::KeyNotAllowed => "The app can't use your API key until you allow it in Hideout. Press Allow on the Workbench's card on Hideout's Apps page, then press Retry here. If this still shows after you pressed Allow, restart Hideout."
            .into(),
        Failure::KeyUnreadable => "The app couldn't read your API key on this PC. Press Retry. If it happens again, restart Hideout, then press Retry here."
            .into(),
        Failure::KeyNotApiKey => "The saved key isn't an API key. Open Engines on the Workbench page, press Replace key and paste an API key from your Claude Console account (platform.claude.com, under API keys), then press Retry here."
            .into(),
        Failure::KeyRefused => "Anthropic didn't accept your API key. Open Engines on the Workbench page, press Replace key and paste a new key from your Claude Console account, then press Retry here."
            .into(),
        // (W3-4c) The account, not the key: a new key would fail the same way.
        Failure::AccountRefused => "Anthropic says your account can't do this with your API key right now. Sign in to your Claude Console account (platform.claude.com) to see why, then press Retry."
            .into(),
        Failure::OutOfCredit => "Your Anthropic account is out of credit. Add credit in your Claude Console account (platform.claude.com, under Billing), then press Retry."
            .into(),
        // Claude on this PC talks to a model on this PC, never to Anthropic: its own words.
        Failure::Offline if !key_route => format!(
            "{engine} couldn't reach the model on this PC. Press Retry. If it fails again, open Engines and press Test."
        ),
        Failure::RateLimited | Failure::Overloaded if !key_route => {
            "The model on this PC is busy. Wait a moment, then press Retry. If it fails again, open Engines and press Test."
                .into()
        }
        Failure::Offline => {
            "Can't reach Anthropic. Check this PC's internet connection, then press Retry.".into()
        }
        // (W3-4c) The plan's two lines for Anthropic limiting or being busy.
        Failure::RateLimited => {
            "Anthropic is limiting how fast this account can send. Wait a minute, then press Retry. If this keeps coming back, check the limits in your Claude Console account (platform.claude.com, under Limits)."
                .into()
        }
        Failure::Overloaded => {
            "Anthropic's service is busy right now. Wait a few minutes, then press Retry.".into()
        }
        Failure::NotInstalled => format!(
            "{engine} isn't installed on this PC, so your message wasn't sent. Press Retry. If \
             it fails again, open Engines and press Test."
        ),
        // (#2015) Which check failed, and what to do about it. Every line ends in a step.
        Failure::EngineFiles(why) => engine_files_words(why, engine),
        Failure::EngineStopped => format!(
            "{engine} stopped during this reply. Press Retry to pick up the conversation; \
             nothing was lost."
        ),
        // Plan A3 §4.2 K: resume and load both refused. "Continue with the transcript
        // attached" waits for step 4; until then the words point at a new conversation.
        Failure::ResumeRefused => format!(
            "{engine} couldn't pick this conversation up. Start a new conversation in this \
             folder to go on; this one stays here to read."
        ),
        Failure::ModeNotSet => format!(
            "{engine} couldn't switch this conversation to ask before it acts, so your message \
             wasn't sent. Press Retry. If it fails again, open Engines and press Test."
        ),
        Failure::ModelNotSet => format!(
            "{engine} wouldn't switch to the model this conversation runs on, so your message \
             wasn't sent. Press Retry. If it fails again, open Engines and press Test."
        ),
        // The local route (plan A3 §4.2 F). Names come from the route's data.
        Failure::GpuReserved {
            during_reply: false,
        } => format!(
            "The GPU is set aside for a game, so {engine} can't run on this PC now. Press \
             Release GPU reservation in the tray menu, then press Retry."
        ),
        Failure::Gaming => crate::engines::GAMING_TURN_WORDS.into(),
        Failure::GpuReserved { during_reply: true } => "The GPU was set aside for a game, so \
             this reply stopped. Nothing was lost. Press Retry after the game."
            .into(),
        Failure::ServerMissing { server } => {
            let server = shown_name(server);
            format!(
                "{engine} runs on this PC through {server}, and it isn't installed. Install it, \
                 then press Retry."
            )
        }
        Failure::ServerDown { server } => {
            let server = shown_name(server);
            format!(
                "{server}'s server isn't running. Start it in {server}, or set it to start at login, then press Retry."
            )
        }
        Failure::ToolMissing { server } => {
            let server = shown_name(server);
            format!(
                "{server}'s command-line tool isn't on this PC. Reinstall {server}, then press Retry."
            )
        }
        Failure::ModelMissing { model, server } => format!(
            "{} isn't on this PC. Download it in {}, then press Retry.",
            shown_name(model),
            shown_name(server)
        ),
        Failure::NoFit {
            model,
            need_mib,
            free_mib,
        } => no_fit_words(model, *need_mib, *free_mib),
        Failure::OtherLoaded {
            models,
            can_unload,
            server,
            in_use,
            ..
        } => {
            // Another conversation here is on one of them: that is what to wait for.
            if let Some(model) = in_use {
                let press = if *can_unload {
                    format!("{} and try again", unload_verb(models.len()))
                } else {
                    "Retry".into()
                };
                return format!(
                    "Another conversation here is using {}. Press {press} when its reply ends.",
                    shown_name(model)
                );
            }
            let names = names_words(models);
            let (verb, them, stay) = if models.len() == 1 {
                ("it's", "it", "The model stays")
            } else {
                ("they're", "them", "The models stay")
            };
            let head = format!(
                "Another program on this PC has {names} loaded, and {verb} using the graphics \
                 memory {engine} needs."
            );
            if *can_unload {
                format!(
                    "{head} Press {} and try again. {stay} on this PC.",
                    unload_verb(models.len())
                )
            } else {
                format!(
                    "{head} Unload {them} in {}, then press Retry.",
                    shown_name(server)
                )
            }
        }
        Failure::UnloadFailed {
            model,
            server,
            unloaded,
        } => {
            let server = shown_name(server);
            let failed = format!("couldn't unload {}", shown_name(model));
            let next = format!("Unload it in {server}, then press Retry.");
            if unloaded.is_empty() {
                format!("{server} {failed}. {next}")
            } else {
                format!(
                    "Unloaded {}, but {server} {failed}. {next}",
                    names_words(unloaded)
                )
            }
        }
        Failure::LoadFailed { model, server } => {
            let server = shown_name(server);
            format!(
                "{server} couldn't load {}. Press Retry. If it fails again, restart {server}.",
                shown_name(model)
            )
        }
        Failure::LoadTimedOut {
            model,
            server,
            limit_s,
        } => format!(
            "{} didn't load within {}. Press Retry. If it fails again, restart {}.",
            shown_name(model),
            duration_words(*limit_s),
            shown_name(server)
        ),
        Failure::GpuBusy => {
            "Another AI job is still using the GPU. Press Retry in a minute.".into()
        }
        // (G2a) The other model is answering; nothing was unloaded.
        Failure::OtherModelBusy { busy, wanted } => format!(
            "Claude on this PC is answering in another conversation with the {}, and the {} \
             can't run beside it. Press Retry when that reply is done.",
            shown_name(busy),
            shown_name(wanted)
        ),
        // (SD3) The app's own problems say so, and that nothing was lost.
        Failure::ReadyCheck => format!(
            "The app hit a problem while getting {engine} on this PC ready, so your message \
             wasn't sent. Nothing was lost. Press Retry. If it happens again, open Engines and \
             press Test."
        ),
        Failure::StartProblem => format!(
            "The app hit a problem while starting {engine}, so your message wasn't sent. \
             Nothing was lost. Press Retry."
        ),
        // (#2123 L3e e2) Only a chat-only conversation can end this way; its page says it in its
        // own words, so this one is a plain fallback.
        Failure::ContextFull => format!(
            "This conversation is too long for {engine} to read at once, so your message wasn't answered. Start a new conversation."
        ),
        Failure::Other(why) if key_route => format!(
            "{engine} stopped with an error: {}. Press Retry. If the same error comes back, start a new conversation in this folder; this one stays here to read.",
            // Masked again at the draw: an older log may hold text from before the mask.
            visible::cut(&hideout_acp::env::mask_secrets(why), 300)
        ),
        Failure::Other(why) => format!(
            "{engine} stopped with an error: {}. Press Retry.",
            // Masked again at the draw: an older log may hold text from before the mask.
            visible::cut(&hideout_acp::env::mask_secrets(why), 300)
        ),
    }
}

/// The names of another program's models, as one phrase: `A`, `A and B`, `A, B and C`, and past
/// three `A, B, C and N more`.
fn names_words(models: &[String]) -> String {
    let mut names: Vec<String> = models.iter().take(3).map(|m| shown_name(m)).collect();
    if models.len() > 3 {
        names.push(format!("{} more", models.len() - 3));
    }
    let last = names.pop().unwrap_or_default();
    if names.is_empty() {
        last
    } else {
        format!("{} and {last}", names.join(", "))
    }
}

/// "Unload it" or "Unload them": the button's start, and the card's words for it.
fn unload_verb(models: usize) -> &'static str {
    if models == 1 {
        "Unload it"
    } else {
        "Unload them"
    }
}

/// A name from the route's data or the server's list (a server's or a model's), as one plain
/// line of at most 80 characters.
pub(crate) fn shown_name(name: &str) -> String {
    visible::cut(&visible::one_line(name), 80)
}

/// MiB as GB the way Task Manager counts them, one decimal at most: 28200 -> "27.6" rounded
/// up, "27.5" down. A need is rounded up and a free amount down, so the two never read alike
/// when the need is bigger.
pub(crate) fn gigabytes(mib: u64, up: bool) -> String {
    let tenths = if up {
        (mib * 10).div_ceil(1024)
    } else {
        mib * 10 / 1024
    };
    if tenths.is_multiple_of(10) {
        format!("{}", tenths / 10)
    } else {
        format!("{}.{}", tenths / 10, tenths % 10)
    }
}

/// The words of a model that needs more graphics memory than is free (also a picture or video
/// job's, G5a).
pub(crate) fn no_fit_words(model: &str, need_mib: u64, free_mib: u64) -> String {
    format!(
        "{} needs about {} GB of graphics memory and {} GB is free. Close what uses the GPU, \
         then press Retry.",
        shown_name(model),
        gigabytes(need_mib, true),
        gigabytes(free_mib, false)
    )
}

/// A time limit in words: 240 -> "4 minutes", 90 -> "90 seconds".
pub(crate) fn duration_words(s: u64) -> String {
    match s {
        60 => "1 minute".into(),
        s if s >= 120 && s.is_multiple_of(60) => format!("{} minutes", s / 60),
        1 => "1 second".into(),
        s => format!("{s} seconds"),
    }
}

/// One tool step as one line, through the call's display accessors.
pub(crate) fn step_words(t: &ToolCall) -> String {
    use hideout_acp::model::ToolStatus::*;
    if t.is_compact() {
        return match t.status {
            Pending | InProgress => "Compacting the conversation…".into(),
            Completed => "Compacted the conversation".into(),
            Failed => "Couldn't compact the conversation".into(),
        };
    }
    let title = t.shown_title();
    let title = if title.is_empty() {
        "A step".to_string()
    } else {
        title
    };
    match t.status {
        Failed => format!("{title} (failed)"),
        _ => title,
    }
}

/// A diff's words: its visible label and its accessible name are the same.
/// The file's name is cut from the engine's path before its hidden characters are written
/// out: the `\` of a written-out `\u{202E}` is not a folder.
fn diff_words(d: &hideout_acp::model::Diff) -> String {
    let name = visible::cut(&visible::one_line(&file_name(&d.path)), 120);
    format!("Changes to {name}")
}

fn diff_node(id: String, d: &hideout_acp::model::Diff) -> Value {
    let lines: Vec<Value> = d
        .shown_lines()
        .into_iter()
        .map(|(k, text)| {
            let kind = match k {
                LineKind::Add => "add",
                LineKind::Del => "del",
                LineKind::Same => "same",
                LineKind::Gap => "gap",
            };
            json!([kind, text])
        })
        .collect();
    node("diff", id, json!({"lines": lines, "name": diff_words(d)}))
}

pub(crate) fn file_name(shown: &str) -> String {
    shown
        .rsplit(['\\', '/'])
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(shown)
        .to_string()
}

/// `a` and `b` equal as paths are on Windows: case ignored, `/` and `\` the same.
fn path_chars(s: &str) -> impl Iterator<Item = char> + '_ {
    s.chars().map(|c| {
        if c == '/' {
            '\\'
        } else {
            c.to_lowercase().next().unwrap_or(c)
        }
    })
}

/// The part of `path` below `folder`, as the engine wrote it, if it is below it (lexically).
fn below<'a>(folder: &str, path: &'a str) -> Option<&'a str> {
    let folder = folder.trim_end_matches(['\\', '/']);
    let mut rest = path.char_indices();
    for f in path_chars(folder) {
        let (_, p) = rest.next()?;
        if path_chars(&p.to_string()).next() != Some(f) {
            return None;
        }
    }
    let (at, sep) = rest.next()?;
    if sep != '\\' && sep != '/' {
        return None;
    }
    let tail = &path[at + sep.len_utf8()..];
    let parent = tail.split(['\\', '/']).any(|p| p == "..");
    (!tail.is_empty() && !parent).then_some(tail)
}

/// A file card's "where" line (#2117): "In P1 · src\hello.txt" for a path inside the
/// conversation's folder, "Outside P1 · C:\other\x.txt" (and true) for one outside it; several
/// files: "In P1 · src\a.txt and 2 more files". Its words are its accessible name.
fn file_where(c: &Conversation, paths: &[String]) -> (String, bool) {
    let folder = c.folder.display().to_string();
    let project = visible::cut(&visible::one_line(&file_name(&folder)), 120);
    let shown = |p: &str| {
        visible::cut(
            &visible::one_line(&hideout_acp::mask_text(p)),
            hideout_acp::model::SHOWN_LINE,
        )
    };
    let more = |n: usize| match n {
        0 => String::new(),
        1 => " and 1 more file".to_string(),
        n => format!(" and {n} more files"),
    };
    // The first path that is not below the folder decides: that is the one to notice.
    let outside = paths.iter().position(|p| below(&folder, p).is_none());
    match (outside, paths.first()) {
        (Some(i), _) => (
            format!(
                "Outside {project} \u{b7} {}{}",
                shown(&paths[i]),
                more(paths.len() - 1)
            ),
            true,
        ),
        (None, Some(first)) => {
            let rel = below(&folder, first).unwrap_or(first);
            (
                format!(
                    "In {project} \u{b7} {}{}",
                    shown(rel),
                    more(paths.len() - 1)
                ),
                false,
            )
        }
        (None, None) => (format!("In {project}"), false),
    }
}

/// A card (plan §2.4), drawn from the approval's display accessors, with its buttons while it
/// waits and its outcome after.
fn card(
    id: &str,
    a: &Approval,
    answer: Option<&Answer>,
    closed: bool,
    c: &Conversation,
    open: Option<&crate::outcome::Open>,
    again: Option<&crate::outcome::Again>,
) -> Value {
    let t = &a.tool;
    let mut kids = vec![match open {
        Some(o) => toned(
            format!("{id}-title"),
            crate::outcome::title(o, c),
            crate::outcome::tone(o, c),
        ),
        None => label(format!("{id}-title"), step_words(t)),
    }];
    // (#2117 slice 5) A card about a step that may not have finished says so and what was asked
    // last time, before the card of this time.
    if let Some(g) = again {
        kids.push(toned(
            format!("{id}-again"),
            {
                if g.stopped {
                    crate::outcome::words::again_line_stopped(g.last.class)
                } else {
                    crate::outcome::words::again_line(g.last.class)
                }
            },
            "attention",
        ));
        kids.push(last_time(id, g, c));
    }
    match a.card() {
        Card::File => {
            // (#2117) Where the change goes, before Allow: the project and the path in it.
            let (words, outside) = file_where(c, &t.paths());
            kids.push(if outside {
                toned(format!("{id}-where"), words, "attention")
            } else {
                label(format!("{id}-where"), words)
            });
            for (i, d) in t.shown_diffs().iter().enumerate() {
                kids.push(label(format!("{id}-file-{i}"), diff_words(d)));
                kids.push(node(
                    "text",
                    format!("{id}-path-{i}"),
                    json!({"text": d.shown_path(), "mono": true}),
                ));
                kids.push(diff_node(format!("{id}-d{i}"), d));
            }
        }
        Card::Command => {
            let folder = c.folder.display().to_string();
            let name = file_name(&folder);
            kids.push(label(
                format!("{id}-where"),
                visible::one_line(&format!("In {name} · {folder}")),
            ));
            if let Some(cmd) = t.shown_command(SHOWN_COMMAND) {
                kids.push(node(
                    "text",
                    format!("{id}-command"),
                    json!({"text": cmd, "mono": true}),
                ));
            }
            kids.push(label(
                format!("{id}-undo"),
                "Undo doesn't cover what commands change.",
            ));
        }
        Card::Plain => {
            if let Some(plan) = t.shown_plan() {
                // Drawn as the replies are: the engine writes the plan in markdown.
                kids.push(node(
                    "markdown",
                    format!("{id}-plan"),
                    json!({"text": plan}),
                ));
            } else {
                for (i, p) in t.shown_paths().into_iter().enumerate() {
                    kids.push(node(
                        "text",
                        format!("{id}-path-{i}"),
                        json!({"text": p, "mono": true}),
                    ));
                }
            }
        }
    }
    // A plan to approve keeps the engine's own words ("Yes, and manually approve edits", "No,
    // keep planning"): "Allow" would drop what each choice does next.
    let plan = t.shown_plan().is_some();
    let words = |o: &hideout_acp::model::ApprovalOption| {
        if plan {
            o.engine_label()
        } else {
            o.label()
        }
    };
    // (#2076, contract 1.55) The card that waits for Allow or Deny says it asks, so the page
    // brings it into view once. A card with no buttons to press (nothing to answer), and one
    // already answered, is a plain block.
    let mut asking = false;
    match answer {
        None => {
            // Allow and Deny only on a card that asks again: never an "always" option.
            let shown: Vec<usize> = match again {
                Some(_) => crate::outcome::once_options(a),
                None => (0..a.options.len()).collect(),
            };
            if let Some((g, w)) = again.and_then(|g| g.why.as_ref().map(|w| (g, w))) {
                kids.push(label(
                    format!("{id}-why"),
                    crate::outcome::words::again_why(g.last.class, w.mode.as_deref(), w.always),
                ));
            }
            if again.is_some() && shown.is_empty() {
                kids.push(toned(
                    format!("{id}-nobuttons"),
                    crate::outcome::words::no_buttons(&c.engine),
                    "attention",
                ));
            }
            let buttons: Vec<Value> = shown
                .into_iter()
                .map(|i| button(format!("{id}-o{i}"), words(&a.options[i])))
                .collect();
            asking = !buttons.is_empty();
            kids.push(with_children(
                node("row", format!("{id}-buttons"), json!({})),
                buttons,
            ));
            kids.push(label(format!("{id}-wait"), "Waiting for you"));
        }
        Some(Answer::Selected(opt)) => {
            let chosen = a
                .options
                .iter()
                .find(|o| &o.id == opt)
                .map(words)
                .unwrap_or_else(|| "Deny".into());
            kids.push(label(
                format!("{id}-answer"),
                format!("You chose {chosen}."),
            ));
        }
        Some(Answer::Cancelled) if closed => {
            kids.push(toned(
                format!("{id}-answer"),
                closed_before_answer(&c.engine),
                "attention",
            ));
        }
        Some(Answer::Cancelled) => {
            kids.push(label(
                format!("{id}-answer"),
                "Stopped before you answered.",
            ));
        }
        Some(Answer::Expired) => {
            let minutes = (c.card_limit.as_secs() / 60).max(1);
            kids.push(toned(
                format!("{id}-answer"),
                format!(
                    "No answer in {minutes} minutes, so Hideout said no for you. Send your \
                     message again to have {} ask again.",
                    c.engine
                ),
                "attention",
            ));
        }
    }
    let props = if asking {
        json!({"asks": true})
    } else {
        json!({})
    };
    with_children(node("column", id, props), kids)
}

/// The "Last time" block of a card that asks again: the step as it was asked, with its target
/// and arguments (a command in mono, a change's diff cut to its first lines).
fn last_time(id: &str, g: &crate::outcome::Again, c: &Conversation) -> Value {
    use crate::outcome::Class;
    let folder = c.folder.display().to_string();
    let project = visible::cut(&visible::one_line(&file_name(&folder)), 120);
    let t = &g.last.tool;
    let paths = t.paths();
    let shown = |p: &str| {
        let rel = below(&folder, p).unwrap_or(p);
        visible::cut(
            &visible::one_line(&hideout_acp::mask_text(rel)),
            hideout_acp::model::SHOWN_LINE,
        )
    };
    let inside = |p: &str| below(&folder, p).is_some();
    let chose = g
        .last
        .chose
        .as_ref()
        .map(|w| format!(" (you chose {w})"))
        .unwrap_or_default();
    let mut kids = vec![label(
        format!("{id}-last-label"),
        crate::outcome::words::LAST_TIME,
    )];
    let at = |ps: &[String]| {
        ps.first()
            .map(|p| {
                let more = ps.len() - 1;
                let tail = if more == 0 {
                    String::new()
                } else if more == 1 {
                    " and 1 more file".to_string()
                } else {
                    format!(" and {more} more files")
                };
                let place = if inside(p) {
                    format!(" in {project}")
                } else {
                    String::new()
                };
                (format!("{}{tail}", shown(p)), place)
            })
            .unwrap_or_default()
    };
    match g.last.class {
        Class::Command => {
            kids.push(label(
                format!("{id}-last-what"),
                crate::outcome::words::last_run(&project),
            ));
            let cmd = t
                .shown_command(SHOWN_COMMAND)
                .unwrap_or_else(|| step_words(t));
            kids.push(node(
                "text",
                format!("{id}-last-command"),
                json!({"text": cmd, "mono": true}),
            ));
        }
        class => {
            let words = match class {
                Class::Move if paths.len() == 2 => {
                    let place = if inside(&paths[0]) {
                        format!(" in {project}")
                    } else {
                        String::new()
                    };
                    format!("Move {} to {}{place}", shown(&paths[0]), shown(&paths[1]))
                }
                Class::Delete => {
                    let (what, place) = at(&paths);
                    format!("Delete {what}{place}")
                }
                _ => {
                    let (what, place) = at(&paths);
                    format!("Changes to {what}{place}")
                }
            };
            kids.push(node(
                "text",
                format!("{id}-last-what"),
                json!({"text": format!("{words}{chose}"), "mono": true}),
            ));
            for (i, d) in t.shown_diffs().iter().take(3).enumerate() {
                kids.push(diff_node(format!("{id}-last-d{i}"), d));
            }
        }
    }
    with_children(node("column", format!("{id}-last"), json!({})), kids)
}

fn plan_block(id: &str, entries: &[hideout_acp::model::PlanEntry]) -> Value {
    let (shown, more) = shown_plan(entries);
    let mut kids = vec![label(format!("{id}-title"), "Plan")];
    for (i, (status, text)) in shown.into_iter().enumerate() {
        let lead = match status {
            PlanStatus::Completed => "Done",
            PlanStatus::InProgress => "Doing",
            PlanStatus::Pending => "To do",
        };
        kids.push(label(format!("{id}-{i}"), format!("{lead}: {text}")));
    }
    if more > 0 {
        let s = if more == 1 { "" } else { "s" };
        kids.push(label(
            format!("{id}-more"),
            format!("…and {more} more step{s}."),
        ));
    }
    with_children(node("column", id, json!({})), kids)
}

/// The Undo row under a completed step that changed files (plan A3 §4.2 J): a row of buttons,
/// then the line that says what happened. `id` is the step's item id (the row's nodes are
/// `{id}-u-undo`, `-u-redo`, `-u-show`, `-u-row` and `-u-line`); each button hands the
/// keyboard to the line after a press (`focus_after`), and its words are its accessible name.
pub fn undo_rows(id: &str, v: &StepView, engine: &str) -> Vec<Value> {
    use undo::words;
    let line_id = format!("{id}-u-line");
    let button = |suffix: &str, w: &str| {
        node(
            "button",
            format!("{id}-u-{suffix}"),
            json!({"label": w, "focus_after": line_id}),
        )
    };
    let again = |redo: bool| {
        if redo {
            button("redo", words::REDO)
        } else {
            button("undo", words::UNDO)
        }
    };
    let (name, files) = (&v.name, v.files);
    let one = |p: &std::path::Path| undo::names(&[p.to_path_buf()]);
    let (buttons, line, tone) = match (&v.refusal, &v.state) {
        (_, StepState::NoCopy(why)) => {
            let words = match why {
                Why::Unknown => words::no_copy(name, engine),
                Why::Outside { folder } => words::outside(name, folder, engine),
                Why::TooBig => words::too_big(name, engine),
                Why::Dropped => words::dropped(name, engine),
            };
            return vec![toned(line_id, words, "off")];
        }
        // The press checks again, so Undo (or Redo) stays beside Show file.
        (Some(Refusal::Drift { redo, path }), _) => (
            vec![button("show", words::SHOW), again(*redo)],
            Some(words::drift(&one(path), engine, *redo)),
            Some("attention"),
        ),
        (Some(Refusal::RevealFailed { redo, path }), _) => (
            vec![button("show", words::SHOW), again(*redo)],
            Some(words::reveal_failed(&visible::one_line(
                &path.display().to_string(),
            ))),
            Some("attention"),
        ),
        (Some(Refusal::Gone { redo, path }), _) => {
            let file = if files > 1 { one(path) } else { name.clone() };
            (
                vec![],
                Some(words::gone(&file, engine, *redo, files)),
                Some("attention"),
            )
        }
        (Some(Refusal::Running { redo }), _) => (
            vec![again(*redo)],
            Some(words::running(engine, *redo)),
            Some("attention"),
        ),
        (Some(Refusal::WriteFailed { redo, path, reason }), _) => (
            vec![again(*redo)],
            Some(words::write_failed(&one(path), *reason, *redo)),
            Some("attention"),
        ),
        (Some(Refusal::CopyLost { redo }), _) => (
            vec![],
            Some(words::copy_lost(name, engine, *redo)),
            Some("attention"),
        ),
        (None, StepState::Ready) => (vec![again(false)], None, None),
        (None, StepState::Undone { created, redo }) => {
            let mut words = if *created {
                words::undone_created(name, engine, files)
            } else {
                words::undone(name, engine, files)
            };
            let buttons = if *redo {
                vec![again(true)]
            } else {
                words.push_str(&words::no_redo(engine));
                vec![]
            };
            (buttons, Some(words), None)
        }
        (None, StepState::Redone) => (vec![again(false)], Some(words::redone(name, engine)), None),
    };
    let mut out = Vec::new();
    if !buttons.is_empty() {
        out.push(with_children(
            node("row", format!("{id}-u-row"), json!({})),
            buttons,
        ));
    }
    if let Some(line) = line {
        let mut props = json!({"value": line, "live": true});
        if let Some(t) = tone {
            props["tone"] = json!(t);
        }
        out.push(node("value", line_id, props));
    }
    out
}

/// The tool call an item draws (a step's line or its card).
pub fn item_tool(item: &Item) -> Option<&str> {
    match item {
        Item::Tool(t) => Some(&t.id),
        Item::Approval { approval, .. } => Some(&approval.tool.id),
        _ => None,
    }
}

/// (W3-4b) The engine as the title says it, so two kinds of conversation are told apart:
/// "Claude on this PC" or "Claude with your API key".
pub fn engine_title(c: &Conversation) -> String {
    if c.key_route {
        format!("{} with your API key", c.engine)
    } else {
        format!("{} on this PC", c.engine)
    }
}

/// The header: the folder, the engine, its Mode and its Model.
fn header(c: &Conversation) -> Vec<Value> {
    let folder = c.folder.display().to_string();
    let mut out = vec![label(
        "wb-title",
        visible::one_line(&format!("{} · {}", file_name(&folder), engine_title(c))),
    )];
    if let Some(m) = &c.modes {
        let options: Vec<String> = m.available.iter().map(|(id, _)| m.name_of(id)).collect();
        out.push(node(
            "choice",
            "wb-mode",
            json!({"label": "Mode", "options": options, "value": m.name_of(&m.current)}),
        ));
    }
    if c.models.is_none() {
        // The engine lists no models of its own (the local route): the index's name for the
        // route's model, so the page always says which model runs.
        if let Some(name) = c.model_name.as_deref().filter(|n| !n.trim().is_empty()) {
            out.push(label(
                "wb-model",
                format!("Model: {}", visible::one_line(name)),
            ));
        }
    }
    if let Some(m) = &c.models {
        let options: Vec<String> = m.available.iter().map(|(id, _)| m.name_of(id)).collect();
        let current = m.name_of(&m.current);
        // One model on this route: its name in body text, not a choice of one (a `value`
        // draws large, louder than the Mode chip beside it).
        out.push(if options.len() > 1 {
            node(
                "choice",
                "wb-model",
                json!({"label": "Model", "options": options, "value": current}),
            )
        } else {
            label("wb-model", format!("Model: {current}"))
        });
    }
    // (W3-3) Memory, after Mode and Model: only where Long is offered for this model.
    if let Some(h) = &c.memory {
        out.push(h.node());
    }
    // (#2123 L3e) Copy to chat only: nothing here unless the app set rows.
    out.extend(c.copy_rows.iter().cloned());
    out
}

/// The conversation's page.
pub fn page(c: &Conversation) -> Value {
    page_from(c, 0)
}

/// The words in place of the turns a long conversation's page leaves out.
pub const EARLIER: &str = "Earlier messages aren't shown here to keep the page quick. They are \
                           kept in the conversation.";

/// The words in place of the start of a record too long to read in full.
pub const CUT_RECORD: &str = "This conversation has grown too long to show in full, so its \
                              start is left out here. It is still kept on this PC.";
/// The node id of the Show file button under [`CUT_RECORD`].
pub const RECORD_SHOW: &str = "wb-record-show";

/// Show file couldn't open File Explorer: where the conversation's record is.
pub fn record_at(path: &str) -> String {
    format!("Couldn't open File Explorer. The conversation is kept at {path}.")
}

/// The conversation's page from turn `first` on (a long conversation's page stays under the
/// hub's caps). Nodes keep their turn's own number, so a card's buttons mean the same card
/// whichever turns are drawn.
pub fn page_from(c: &Conversation, first: usize) -> Value {
    let mut kids = header(c);
    let first = first.max(c.turn_base);
    if c.cut {
        kids.push(toned("wb-earlier", CUT_RECORD, "off"));
        if let Some(n) = &c.record_note {
            kids.push(toned("wb-record-note", n.clone(), "attention"));
        }
        kids.push(with_children(
            node("row", "wb-record-buttons", json!({})),
            vec![node(
                "button",
                RECORD_SHOW,
                json!({"label": crate::earlier::words::SHOW_FILE, "focus_after": "wb-earlier"}),
            )],
        ));
    } else if first > 0 {
        kids.push(toned("wb-earlier", EARLIER, "off"));
    }
    // (#1848) The pictures the page draws as pictures: the newest few that are made.
    let drawn = crate::reply_pictures::drawn(c, first);
    for (n, turn) in c.thread.turns.iter().enumerate().skip(first) {
        let p = format!("t{n}");
        kids.push(label(format!("{p}-who"), "You"));
        kids.push(node(
            "text",
            format!("{p}-you"),
            json!({"text": visible::cut(&visible::visible(&hideout_acp::mask_text(&turn.user), true), SHOWN_REPLY)}),
        ));
        let mut said = false;
        let closed = interrupted(turn.end.as_ref());
        // (#2117 slice 6) Hideout stopped this reply: it did not close during it.
        let stopped = crate::outcome::stopped_by(c, n);
        // (#2117) The steps that were running when Hideout closed.
        let open = if closed {
            crate::outcome::open_steps(turn)
        } else {
            Vec::new()
        };
        let open_at = |tool: &str| open.iter().find(|o| o.tool.id == tool);
        // (A3 S4) A step's Undo row goes under the last item that draws it (its card, when it
        // had one after its line).
        let mut undo_after: std::collections::HashMap<usize, &StepView> = Default::default();
        let mut last: std::collections::HashMap<&str, usize> = Default::default();
        for (i, item) in turn.items.iter().enumerate() {
            if let Some(tool) = item_tool(item).filter(|t| c.undo.contains_key(*t)) {
                last.insert(tool, i);
            }
        }
        for (tool, i) in last {
            undo_after.insert(i, &c.undo[tool]);
        }
        for (i, item) in turn.items.iter().enumerate() {
            let id = format!("{p}-{i}");
            match item {
                Item::Text(t) => {
                    if !said {
                        kids.push(label(format!("{p}-engine"), c.engine.clone()));
                        said = true;
                    }
                    // Masked again as it is drawn: a log kept before the mask may hold a key.
                    let text = visible::cut(
                        &visible::visible(&hideout_acp::mask_text(t), true),
                        SHOWN_REPLY,
                    );
                    kids.push(node("markdown", id.clone(), json!({"text": text})));
                }
                Item::Picture(pic) => {
                    let node = crate::reply_pictures::picture_node(
                        c,
                        &id,
                        &PictureKey::Reply(pic.ordinal),
                        false,
                        &drawn,
                    );
                    // A reply that starts with a picture is still Claude's.
                    if node.is_some() && !said {
                        kids.push(label(format!("{p}-engine"), c.engine.clone()));
                        said = true;
                    }
                    kids.extend(node);
                }
                Item::Thought(_) => {}
                Item::Tool(t) => {
                    match open_at(&t.id) {
                        Some(o) => kids.push(toned(
                            id.clone(),
                            crate::outcome::title(o, c),
                            crate::outcome::tone(o, c),
                        )),
                        None => kids.push(label(id.clone(), step_words(t))),
                    }
                    // A step's pictures, right under its line (its Undo rows come after).
                    for k in 0..t.pictures.len() {
                        kids.extend(crate::reply_pictures::picture_node(
                            c,
                            &format!("{id}-p{k}"),
                            &PictureKey::Step(t.id.clone(), k),
                            true,
                            &drawn,
                        ));
                    }
                }
                Item::Plan(entries) => kids.push(plan_block(&id, entries)),
                Item::Approval { approval, answer } => {
                    // A step with no line of its own is named by its card.
                    let named = open_at(&approval.tool.id).filter(|o| o.line.is_none());
                    let again = c.again.get(&(n, i));
                    kids.push(card(
                        &id,
                        approval,
                        answer.as_ref(),
                        closed && stopped.is_none(),
                        c,
                        named,
                        again,
                    ))
                }
                Item::Mode(m) => kids.push(label(id.clone(), format!("Mode: {}", c.mode_name(m)))),
            }
            // (#2117) What the check found comes first, then Undo when the change is there.
            if let Some(o) = open.iter().find(|o| o.last == i) {
                let said = c.open_said.get(&o.tool.id).map(String::as_str);
                let latest = n + 1 == c.thread.turns.len();
                kids.extend(crate::outcome::rows(
                    &id,
                    o,
                    c,
                    said,
                    latest,
                    c.undo.get(&o.tool.id),
                ));
            }
            if let Some(v) = undo_after.get(&i) {
                kids.extend(undo_rows(&id, v, &c.engine));
            }
        }
        kids.extend(crate::reply_pictures::more_node(c, n));
        if let Some(TurnEnd::Failed(f)) = &turn.end {
            // (#1848) Only the newest turn's card may unload: an older one, read later, could name
            // a model the user has since loaded again. It reads as the card with no press.
            let mut older = f.clone();
            if n + 1 < c.thread.turns.len() {
                if let Failure::OtherLoaded { can_unload, .. } = &mut older {
                    *can_unload = false;
                }
            }
            let f = &older;
            let words = match (f, &c.gaming_turn) {
                (Failure::Gaming, Some(w)) => w.clone(),
                _ => failure_words_for(f, &c.engine, c.key_route),
            };
            let mut lines = vec![toned(format!("{p}-why"), words, "attention")];
            // Retry can't pick up a conversation the engine refused to resume: the words say
            // to start a new one instead.
            if *f != Failure::ResumeRefused {
                let press = match f {
                    Failure::OtherLoaded {
                        models,
                        can_unload: true,
                        ..
                    } => button(
                        format!("{p}-unload"),
                        format!("{} and try again", unload_verb(models.len())),
                    ),
                    _ => button(format!("{p}-retry"), "Retry"),
                };
                lines.push(with_children(
                    node("row", format!("{p}-failed-buttons"), json!({})),
                    vec![press],
                ));
            }
            kids.push(with_children(
                node("column", format!("{p}-failed"), json!({})),
                lines,
            ));
        } else if let Some(t) = stopped {
            // Said once when it is drawn, and announced.
            let mut line = toned(
                format!("{p}-closed"),
                crate::outcome::unasked_words(t, c),
                "attention",
            );
            line["props"]["live"] = json!(true);
            kids.push(line);
        } else if closed {
            let words = crate::outcome::closed_words(&open, c)
                .unwrap_or_else(|| INTERRUPTED_WORDS.to_string());
            kids.push(toned(format!("{p}-closed"), words, "attention"));
        }
    }
    kids.extend(notice(c));
    // (#2117 slice 5) The files a message asks Claude about again are being read before it goes.
    if let Some(files) = &c.send_checking {
        let mut line = toned(
            "wb-send-check",
            crate::outcome::words::checking(files),
            "off",
        );
        line["props"]["live"] = json!(true);
        kids.push(line);
    }
    if let Some(note) = &c.route_note {
        kids.push(toned("wb-route-note", note.clone(), "off"));
    }
    let (words, tone) = status(c);
    kids.push(node(
        "value",
        STATUS,
        json!({"label": c.engine, "value": words, "tone": tone, "live": true}),
    ));
    kids.push(context_meter(c));
    // (W3-3) What the next message does after a Memory change: live, so it is announced.
    if let Some(words) = &c.memory_next {
        let mut line = toned(crate::memory::NEXT, words.clone(), "off");
        line["props"]["live"] = json!(true);
        kids.push(line);
    }
    if let Some(words) = &c.memory_short {
        let mut line = toned("wb-memory-short", words.clone(), "attention");
        line["props"]["live"] = json!(true);
        kids.push(line);
    }
    kids.extend(cost_line(c));
    // While Send is paused the composer has no Send: the notice's Retry is the next step.
    let mut composer =
        json!({"label": "Message", "multiline": true, "home": true, "activity": true});
    if c.held() {
        composer["hint"] = json!("Sending is paused. Press Retry above first.");
    } else {
        composer["hint"] = json!(format!("Message {}", c.engine));
        composer["send"] = json!("Send");
    }
    kids.push(node("text_input", COMPOSER, composer));
    // Stop also while starting: the local route's preparation (the GPU lock, a load) can take
    // minutes, and a Stop then loads nothing more (review 1761 S5).
    if matches!(c.phase, Phase::Working | Phase::Starting) {
        kids.push(with_children(
            node("row", "wb-buttons", json!({})),
            vec![button("wb-stop", "Stop")],
        ));
    }
    with_children(
        node("column", "conversation", json!({"follow_end": true})),
        kids,
    )
}

/// The folder a conversation works in, for words: its last name.
pub fn folder_name(folder: &Path) -> String {
    file_name(&folder.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_have_commas() {
        assert_eq!(count(0), "0");
        assert_eq!(count(999), "999");
        assert_eq!(count(262144), "262,144");
        assert_eq!(count(1234567), "1,234,567");
    }

    #[test]
    fn file_names_are_the_last_part() {
        assert_eq!(file_name("C:\\dev\\fox-den"), "fox-den");
        assert_eq!(file_name("a/b.txt"), "b.txt");
        assert_eq!(folder_name(Path::new("C:\\dev\\x")), "x");
    }
}
