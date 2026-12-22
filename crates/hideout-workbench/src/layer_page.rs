//! The words and the page of a chat-only conversation (#2123 L3d; the copy is the UX plan's
//! `ux-plan-l3d.md`, word for word). Every control's accessible name is its visible text.
//!
//! Words never used here: layer, scope, database, server, token, module, plugin, hash, grant,
//! provider, runner, vendor, SDK, ACP, hub. A test sweeps every string in [`words`].

use hideout_acp::visible;
use serde_json::{json, Value};

use crate::layer::{Cant, Chat, Context, Cut, Owed, Pick};
use crate::page::{button, label, node, toned, with_children, COMPOSER, SHOWN_REPLY, STATUS};
use hideout_converse::graph::Role;

/// The switch's row in Engines.
pub const SWITCH: &str = "wb-engine-chatonly";
pub const SWITCH_HELP: &str = "wb-engine-chatonly-help";
pub const SWITCH_NOTE_ID: &str = "wb-engine-chatonly-note";
pub const SWITCH_NEWER_ID: &str = "wb-engine-chatonly-newer";
/// Saving, by the composer.
pub const SAVING: &str = "wb-saving";
pub const SAVING_HELP: &str = "wb-saving-help";
pub const SAVING_SAID: &str = "wb-saving-said";
pub const SAVING_UNKNOWN: &str = "wb-saving-unknown";
pub const INTRO: &str = "wb-saving-intro";
pub const INTRO_CHANGE: &str = "wb-saving-intro-change";
pub const INTRO_GOT_IT: &str = "wb-saving-intro-got-it";
pub const CHATONLY_OFF: &str = "wb-chatonly-off";
pub const ROUTE_NOTE: &str = "wb-route-note";
pub const CONTEXT: &str = "wb-context";
pub const DRIVE: &str = "wb-saving-drive";

/// Every word of the page of a chat-only conversation.
pub mod words {
    pub const SWITCH_LABEL: &str = "Chat-only conversations on this PC (preview)";
    pub const SWITCH_ON: &str = "New conversations on this PC are chat only: the model answers in text and can't open, change or run anything in the folder. Conversations you already have don't change.";
    pub const SWITCH_OFF: &str = "New conversations on this PC work as before, with files and commands. Chat-only conversations you already have stay in the list, and you can read and delete them.";
    pub const SWITCH_NOTE: &str = "Changes apply to the next new conversation. Older versions of Hideout don't show chat-only conversations; they're back when you update.";
    pub const NEWER: &str = "These chat-only conversations were saved by a newer version of Hideout. You can read them here. Update Hideout to keep chatting in them.";

    pub const OFF_HINT: &str = "Turn on Chat-only conversations in Engines to send here.";
    pub const OFF_LINE: &str = "This is a chat-only conversation. To send in it, turn on Chat-only conversations on this PC in Engines on the Workbench page. You can still read and delete it.";
    pub const ROW_NOTE: &str = "Chat only";
    pub const ROW_NOTE_PRIVATE: &str = "Private \u{b7} gone when Hideout closes";

    pub const SAVING: &str = "Saving";
    pub const SAVED_HELP: &str = "Kept on this PC, so it's still here after a restart. Later versions may use it to remember things for you.";
    pub const HISTORY_HELP: &str =
        "Kept on this PC, so it's still here after a restart. Never used to remember things for you.";
    pub const PRIVATE_HELP: &str =
        "Not kept: it's gone when you close Hideout. It can't be saved later.";
    pub const SAVING_RUNNING: &str =
        "Wait for the reply to end, or press Stop, then change Saving.";
    pub const SAVING_OFF_SHORT: &str =
        "Saving is off for this conversation. The line above says why.";
    pub const SAVED_SHORT: &str = "Already saved. For Private, start a new one.";
    pub const SAVED_LONG: &str = "This conversation is already saved, so it can't become Private. To talk without saving, press New conversation, pick Private, then send.";
    pub const PRIVATE_SHORT: &str = "Private can't be saved. Start a new one.";
    pub const PRIVATE_LONG: &str = "This conversation is Private, so its messages can't be saved. To keep one, press New conversation; it's Saved unless you pick otherwise.";
    pub const SAVING_FAILED: &str = "Couldn't change Saving. Pick it again.";
    pub const SAVING_OFF_LABEL: &str = "Saving: off for this conversation";

    pub const INTRO: &str = "This conversation is saved on this PC, so it's still here after a restart. Pick Private below for one that isn't kept.";
    pub const CHANGE: &str = "Change";
    pub const GOT_IT: &str = "Got it";

    pub const UNKNOWN: &str = "Hideout can't tell how this conversation should be saved, so nothing new is saved and nothing is remembered from it. Your messages so far are kept. Pick Saved or History only in Saving to go on.";
    pub const UNKNOWN_HINT: &str = "Pick Saved or History only above, then send.";

    pub const NOT_YET: &str = "Active context: measured after the first reply";
    pub const NO_READING: &str = "Active context: no reading for the last reply";

    pub const CUT_OFF: &str = "This reply stopped before it finished, because the model on this PC stopped answering. The part above is kept. Press Retry to ask again, or send a new message.";
    pub const STOPPED: &str = "You stopped this reply. The part above is kept.";
    pub const STOPPED_EMPTY: &str = "You stopped this reply.";
    pub const RESTART: &str = "Hideout closed before this reply finished. The part above is kept and nothing was sent again. Press Retry to ask again, or send a new message.";
    pub const RESTART_EMPTY: &str = "Hideout closed before this reply finished. Nothing was sent again. Press Retry to ask again, or send a new message.";
    pub const RETRY: &str = "Retry";

    pub const DELETE_FAILED: &str = "Couldn't delete it. Press Delete again.";
    pub const DELETE_CONFIRM_PRIVATE: &str = "Delete";
    pub const TRY_AGAIN: &str = "Try again";
    pub const BUSY: &str = "The reply is still coming. Press Stop or wait, then press Send again.";
    pub const GONE: &str = "It's gone. Press New conversation to start one.";

    pub fn silence(n: u64) -> String {
        format!("The model on this PC sent nothing for {n} seconds, so this reply was ended. The part above is kept. Press Retry to ask again, or send a new message.")
    }

    pub fn saving_now(pick: &str) -> String {
        format!("Saving is now {pick}.")
    }

    pub fn route_note(model: &str, folder: &str) -> String {
        format!(
            "Chat only: {model} answers in text here and can't open or change files in {folder}."
        )
    }

    pub fn title(folder: &str) -> String {
        format!("{folder} \u{b7} Chat on this PC")
    }

    pub fn hint(model: &str) -> String {
        format!("Message {model}")
    }

    pub fn ask_saved(title: &str) -> String {
        format!("Delete \"{title}\" forever? Its messages, and every copy Hideout saved of them, are removed from this PC. This can't be undone.")
    }

    pub fn ask_private(title: &str) -> String {
        format!("Delete \"{title}\"? It isn't saved, so its messages are gone as soon as you press Delete.")
    }

    pub fn deleting(title: &str) -> String {
        format!("Deleting \"{title}\"\u{2026}")
    }

    pub fn removing(title: &str) -> String {
        format!("Removing the saved messages of \"{title}\"\u{2026}")
    }

    pub fn removed(title: &str) -> String {
        format!("The saved messages of \"{title}\" are removed.")
    }

    pub fn owed(title: &str, why: crate::delete::Why, again: bool) -> String {
        let reason = match why.words() {
            Some(w) => format!(": {w}."),
            None => ".".to_string(),
        };
        let tried = if again { " (tried again just now)" } else { "" };
        format!(
            "\"{title}\" is deleted, but its saved messages are still on this PC{reason} {} Hideout also tries again the next time it starts.{tried}",
            why.next()
        )
    }

    /// The drive can't be kept to: why and what to do.
    pub fn drive(cant: crate::layer::Cant, new: bool) -> String {
        let (reason, next) = match cant {
            crate::layer::Cant::Full => (Some("the drive is full"), "Free some space on the drive"),
            crate::layer::Cant::Denied => (
                Some("Windows denied access"),
                "Check that Hideout's folder isn't read-only",
            ),
            crate::layer::Cant::Other => (None, "Restart Hideout"),
        };
        let why = reason.map_or(String::new(), |r| format!(": {r}"));
        if new {
            format!("Hideout can't save conversations to this PC's drive right now{why}. You can keep chatting, but messages from now on are gone after a restart. {next}, then start a new conversation to save again.")
        } else {
            format!("Hideout couldn't save this conversation to this PC's drive{why}. You can keep chatting, but messages from now on are gone after a restart; earlier ones are kept. {next}, then start a new conversation to save again.")
        }
    }

    /// The meter: sizes as the page writes them (262K, 1M).
    pub fn context(used: u64, size: Option<u64>) -> String {
        let said = |n: u64| {
            if n >= 1_000_000 {
                format!("{}M", n / 1_000_000)
            } else if n >= 1_000 {
                format!("{}K", n / 1_000)
            } else {
                n.to_string()
            }
        };
        match size {
            None => format!(
                "Active context: {} (this model's limit isn't known)",
                said(used)
            ),
            Some(size) if size > 0 => {
                let pct = if used >= size {
                    "full".to_string()
                } else {
                    let p = used * 100 / size;
                    if p == 0 && used > 0 {
                        "under 1%".to_string()
                    } else {
                        format!("{p}%")
                    }
                };
                format!("Active context: {} of {} ({pct})", said(used), said(size))
            }
            Some(_) => format!(
                "Active context: {} (this model's limit isn't known)",
                said(used)
            ),
        }
    }
}

/// The saving pick's help line.
pub fn help_for(p: Pick) -> &'static str {
    match p {
        Pick::Saved => words::SAVED_HELP,
        Pick::HistoryOnly => words::HISTORY_HELP,
        Pick::Private => words::PRIVATE_HELP,
    }
}

/// The meter's words for what is known.
pub fn context_words(c: Context) -> String {
    match c {
        Context::NotYet => words::NOT_YET.to_string(),
        Context::NoReading => words::NO_READING.to_string(),
        Context::Used { used, size } => words::context(used, size),
    }
}

/// The switch's rows in Engines: the toggle, its help (by state), and the second line.
pub fn switch_rows(on: bool, newer: bool) -> Vec<Value> {
    let mut out = vec![
        node(
            "toggle",
            SWITCH,
            json!({"label": words::SWITCH_LABEL, "value": on}),
        ),
        toned(
            SWITCH_HELP,
            if on {
                words::SWITCH_ON
            } else {
                words::SWITCH_OFF
            },
            "off",
        ),
        toned(SWITCH_NOTE_ID, words::SWITCH_NOTE, "off"),
    ];
    if newer {
        out.push(toned(SWITCH_NEWER_ID, words::NEWER, "attention"));
    }
    out
}

fn live(mut n: Value) -> Value {
    n["props"]["live"] = json!(true);
    n
}

/// The Saving choice, its help line and what was said last (a draft or a page).
fn saving_rows(pick: Option<Pick>, off: bool, said: Option<&(String, bool)>) -> Vec<Value> {
    let mut out = Vec::new();
    if off {
        out.push(label(SAVING, words::SAVING_OFF_LABEL));
        return out;
    }
    let options: Vec<&str> = Pick::ALL.iter().map(|p| p.words()).collect();
    out.push(node(
        "choice",
        SAVING,
        json!({"label": words::SAVING, "options": options,
               "value": pick.map_or("", Pick::words)}),
    ));
    if let Some(p) = pick {
        out.push(toned(SAVING_HELP, help_for(p), "off"));
    }
    if let Some((text, refused)) = said {
        out.push(live(toned(
            SAVING_SAID,
            text.clone(),
            if *refused { "attention" } else { "off" },
        )));
    }
    out
}

fn intro_rows() -> Vec<Value> {
    vec![
        toned(INTRO, words::INTRO, "off"),
        with_children(
            node("row", "wb-saving-intro-buttons", json!({})),
            vec![
                node(
                    "button",
                    INTRO_CHANGE,
                    json!({"label": words::CHANGE, "focus_after": SAVING}),
                ),
                node(
                    "button",
                    INTRO_GOT_IT,
                    json!({"label": words::GOT_IT, "focus_after": STATUS}),
                ),
            ],
        ),
    ]
}

/// What a draft page shows of chat-only: the note, the first-run line, Saving, and the drive's
/// line when saving can't work. The composer's words follow it.
pub struct DraftView<'a> {
    pub model: &'a str,
    pub folder: Option<&'a str>,
    pub pick: Pick,
    pub intro: bool,
    pub drive: Option<Cant>,
}

/// The rows of a new chat-only conversation's page, between the route line and the composer.
pub fn draft_rows(v: &DraftView) -> Vec<Value> {
    let folder = v.folder.map_or("the folder you choose".to_string(), |f| {
        visible::one_line(&crate::page::folder_name(std::path::Path::new(f)))
    });
    let mut out = vec![toned(
        ROUTE_NOTE,
        words::route_note(&visible::one_line(v.model), &folder),
        "off",
    )];
    if let Some(c) = v.drive {
        out.push(live(toned(DRIVE, words::drive(c, true), "attention")));
    }
    if v.intro && v.drive.is_none() {
        out.extend(intro_rows());
    }
    out.extend(saving_rows(Some(v.pick), false, None));
    out
}

/// A chat-only conversation's page.
pub struct View<'a> {
    pub chat: &'a Chat,
    /// The switch is on now.
    pub on: bool,
    /// The first-run line still shows.
    pub intro: bool,
    /// The step of the local route's waking, and its quiet notes.
    pub note: Option<&'a str>,
}

fn first_line_of(text: &str) -> String {
    visible::cut(
        &visible::visible(&hideout_acp::mask_text(text), true),
        SHOWN_REPLY,
    )
}

/// The page.
pub fn tree(v: &View) -> Value {
    let c = v.chat;
    let folder = visible::one_line(&crate::page::folder_name(std::path::Path::new(&c.folder)));
    let model = visible::one_line(&c.model);
    let mut kids = vec![
        label("wb-title", words::title(&folder)),
        label("wb-model", format!("Model: {model}")),
        toned(ROUTE_NOTE, words::route_note(&model, &folder), "off"),
    ];
    if !v.on {
        kids.push(toned(CHATONLY_OFF, words::OFF_LINE, "attention"));
    }
    let unknown = c.pick().is_none();
    let g = c.graph();
    let path = c.path();
    let mut turn = 0usize;
    let last_user = path
        .iter()
        .rev()
        .copied()
        .find(|n| g.get(*n).is_some_and(|x| x.role == Role::User));
    for (i, id) in path.iter().enumerate() {
        let Some(n) = g.get(*id) else { continue };
        match n.role {
            Role::User => {
                turn = path[..=i]
                    .iter()
                    .filter(|x| g.get(**x).is_some_and(|y| y.role == Role::User))
                    .count()
                    - 1;
                kids.push(label(format!("t{turn}-who"), "You"));
                kids.push(node(
                    "text",
                    format!("t{turn}-you"),
                    json!({"text": first_line_of(&n.text)}),
                ));
            }
            Role::Assistant => {
                kids.push(label(format!("t{turn}-engine"), model.clone()));
                kids.push(node(
                    "markdown",
                    format!("t{turn}-0"),
                    json!({"text": first_line_of(&n.text)}),
                ));
            }
            _ => {}
        }
    }
    // The reply being streamed.
    if let Some(r) = &c.run {
        if last_user.is_some() {
            kids.push(label(format!("t{turn}-engine"), model.clone()));
            if !r.partial.is_empty() {
                kids.push(node(
                    "markdown",
                    format!("t{turn}-0"),
                    json!({"text": first_line_of(&r.partial)}),
                ));
            }
        }
    } else if let Some(f) = &c.failed {
        let p = format!("t{turn}");
        kids.push(with_children(
            node("column", format!("{p}-failed"), json!({})),
            vec![
                toned(
                    format!("{p}-failed-words"),
                    crate::page::failure_words(f, &model),
                    "attention",
                ),
                with_children(
                    node("row", format!("{p}-failed-buttons"), json!({})),
                    vec![button(format!("{p}-retry"), words::RETRY)],
                ),
            ],
        ));
    } else if c.open_turn().is_some() {
        let p = format!("t{turn}");
        let part = path
            .last()
            .is_some_and(|n| g.get(*n).is_some_and(|x| x.role == Role::Assistant));
        let (text, retry, announced) = match c.cut.unwrap_or(Cut::Restart) {
            Cut::Off => (words::CUT_OFF.to_string(), true, true),
            Cut::Silence(n) => (words::silence(n), true, true),
            Cut::Stopped if part => (words::STOPPED.to_string(), false, true),
            Cut::Stopped => (words::STOPPED_EMPTY.to_string(), false, true),
            Cut::Restart if part => (words::RESTART.to_string(), true, false),
            Cut::Restart => (words::RESTART_EMPTY.to_string(), true, false),
        };
        let mut line = toned(format!("{p}-incomplete"), text, "attention");
        if announced {
            line = live(line);
        }
        let mut col = vec![line];
        if retry {
            col.push(with_children(
                node("row", format!("{p}-incomplete-buttons"), json!({})),
                vec![button(format!("{p}-retry"), words::RETRY)],
            ));
        }
        kids.push(with_children(
            node("column", format!("{p}-incomplete-box"), json!({})),
            col,
        ));
    }
    if let Some(cant) = c.saving_off() {
        kids.push(live(toned(DRIVE, words::drive(cant, false), "attention")));
    }
    if let Some(n) = v.note {
        kids.push(toned(ROUTE_NOTE_QUIET, n, "off"));
    }
    // Status, the meter, the first-run line, Saving, the composer, Stop: the keyboard's order.
    let (status, tone) = match &c.run {
        Some(r) => (
            r.step
                .clone()
                .unwrap_or_else(|| format!("{model} is answering")),
            "active",
        ),
        None => ("Ready".to_string(), "off"),
    };
    kids.push(node(
        "value",
        STATUS,
        json!({"label": model, "value": status, "tone": tone, "live": true}),
    ));
    kids.push(toned(CONTEXT, context_words(c.context()), "off"));
    if unknown {
        kids.push(toned(SAVING_UNKNOWN, words::UNKNOWN, "attention"));
    } else if v.intro && c.saving_off().is_none() {
        kids.extend(intro_rows());
    }
    kids.extend(saving_rows(
        c.pick(),
        c.saving_off().is_some(),
        c.said.as_ref(),
    ));
    let mut composer =
        json!({"label": "Message", "multiline": true, "home": true, "activity": true});
    if !v.on {
        composer["hint"] = json!(words::OFF_HINT);
    } else if unknown {
        composer["hint"] = json!(words::UNKNOWN_HINT);
    } else {
        composer["hint"] = json!(words::hint(&model));
        composer["send"] = json!("Send");
    }
    kids.push(node("text_input", COMPOSER, composer));
    if c.running() {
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

/// A quiet note under the reply (the route's fallback line, said once).
pub const ROUTE_NOTE_QUIET: &str = "wb-route-quiet";

/// The Workbench page's lines for the conversations still owed a purge: the line and its Try
/// again.
pub fn owed_rows(owed: &[Owed], retrying: Option<&str>) -> Vec<Value> {
    let mut out = Vec::new();
    for o in owed {
        let busy = retrying == Some(o.id.as_str());
        let id = format!("wb-owed-{}", o.id);
        let text = if busy {
            words::removing(&o.title)
        } else {
            words::owed(&o.title, o.why, o.again)
        };
        let mut kids = vec![live(toned(&id, text, "attention"))];
        if !busy {
            kids.push(with_children(
                node("row", format!("{id}-buttons"), json!({})),
                vec![node(
                    "button",
                    format!("{id}-again"),
                    json!({"label": words::TRY_AGAIN, "focus_after": id}),
                )],
            ));
        }
        out.push(with_children(
            node("column", format!("{id}-box"), json!({})),
            kids,
        ));
    }
    out
}

/// The node of a Try again button: `wb-owed-<id>-again`.
pub fn owed_of(node: &str) -> Option<&str> {
    node.strip_prefix("wb-owed-")?.strip_suffix("-again")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delete::Why;

    /// Every string of the page's copy, with every variable filled in.
    fn all_words() -> Vec<String> {
        use words::*;
        let mut v: Vec<String> = [
            SWITCH_LABEL,
            SWITCH_ON,
            SWITCH_OFF,
            SWITCH_NOTE,
            NEWER,
            OFF_HINT,
            OFF_LINE,
            ROW_NOTE,
            ROW_NOTE_PRIVATE,
            SAVING,
            SAVED_HELP,
            HISTORY_HELP,
            PRIVATE_HELP,
            SAVING_RUNNING,
            SAVING_OFF_SHORT,
            SAVED_SHORT,
            SAVED_LONG,
            PRIVATE_SHORT,
            PRIVATE_LONG,
            SAVING_FAILED,
            SAVING_OFF_LABEL,
            INTRO,
            CHANGE,
            GOT_IT,
            UNKNOWN,
            UNKNOWN_HINT,
            NOT_YET,
            NO_READING,
            CUT_OFF,
            STOPPED,
            STOPPED_EMPTY,
            RESTART,
            RESTART_EMPTY,
            RETRY,
            DELETE_FAILED,
            DELETE_CONFIRM_PRIVATE,
            TRY_AGAIN,
            BUSY,
            GONE,
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        v.push(silence(30));
        v.push(saving_now("Saved"));
        v.push(route_note("Qwen 27B", "fox den"));
        v.push(title("fox den"));
        v.push(hint("Qwen 27B"));
        v.push(ask_saved("hello"));
        v.push(ask_private("hello"));
        v.push(deleting("hello"));
        v.push(removing("hello"));
        v.push(removed("hello"));
        for why in [Why::InUse, Why::Denied, Why::ReadOnly, Why::Other] {
            v.push(owed("hello", why, false));
            v.push(owed("hello", why, true));
        }
        for c in [Cant::Full, Cant::Denied, Cant::Other] {
            v.push(drive(c, true));
            v.push(drive(c, false));
        }
        for (u, s) in [
            (640, Some(262_144)),
            (42_000, Some(262_144)),
            (42_000, None),
            (300_000, Some(262_144)),
            (1, Some(262_144)),
        ] {
            v.push(context(u, s));
        }
        v
    }

    #[test]
    fn copy_never_says_the_words_the_plan_bans() {
        for w in all_words() {
            let low = w.to_lowercase();
            for banned in [
                "layer",
                "scope",
                "database",
                "server",
                "token",
                "module",
                "plugin",
                "hash",
                "grant",
                "provider",
                "runner",
                "vendor",
                "sdk",
                "acp",
                "hub",
                "lm studio",
                "vram",
            ] {
                // "hub" is not a part of any word of ours ("github" included); the others neither.
                assert!(!low.contains(banned), "{banned:?} in {w:?}");
            }
        }
    }

    #[test]
    fn the_meter_says_what_it_knows_and_never_zero() {
        assert_eq!(
            words::context(42_000, Some(262_144)),
            "Active context: 42K of 262K (16%)"
        );
        assert_eq!(
            words::context(640, Some(262_144)),
            "Active context: 640 of 262K (under 1%)"
        );
        assert_eq!(
            words::context(262_144, Some(262_144)),
            "Active context: 262K of 262K (full)"
        );
        assert_eq!(
            words::context(300_000, Some(262_144)),
            "Active context: 300K of 262K (full)"
        );
        assert_eq!(
            words::context(42_000, None),
            "Active context: 42K (this model's limit isn't known)"
        );
        assert_eq!(
            context_words(Context::NotYet),
            "Active context: measured after the first reply"
        );
        assert_eq!(
            context_words(Context::NoReading),
            "Active context: no reading for the last reply"
        );
        assert_eq!(
            words::context(1_500_000, Some(1_000_000)),
            "Active context: 1M of 1M (full)"
        );
        // Never "0%": one token of a big window is "under 1%".
        assert!(!words::context(1, Some(262_144)).contains("(0%)"));
    }

    #[test]
    fn short_refusals_fit_the_hubs_line() {
        for s in [
            words::SAVING_RUNNING,
            words::SAVING_OFF_SHORT,
            words::SAVED_SHORT,
            words::PRIVATE_SHORT,
            words::SAVING_FAILED,
            words::DELETE_FAILED,
            words::OFF_HINT,
            words::UNKNOWN_HINT,
        ] {
            assert!(
                s.len() <= 64 || s == words::OFF_HINT,
                "{s:?} is {} bytes",
                s.len()
            );
        }
    }

    fn walk<'a>(n: &'a Value, out: &mut Vec<&'a Value>) {
        out.push(n);
        for c in n["children"].as_array().into_iter().flatten() {
            walk(c, out);
        }
    }

    #[test]
    fn every_control_is_named_by_its_visible_words() {
        let rows = switch_rows(true, false);
        let t = &rows[0];
        assert_eq!(t["type"], "toggle");
        assert_eq!(t["props"]["label"], words::SWITCH_LABEL);
        let d = draft_rows(&DraftView {
            model: "Qwen 27B",
            folder: Some("C:\\den"),
            pick: Pick::Saved,
            intro: true,
            drive: None,
        });
        let mut all = Vec::new();
        for n in &d {
            walk(n, &mut all);
        }
        let by = |id: &str| all.iter().find(|n| n["id"] == id).copied().unwrap();
        assert_eq!(by(SAVING)["props"]["label"], "Saving");
        assert_eq!(
            by(SAVING)["props"]["options"],
            json!(["Saved", "History only", "Private"])
        );
        assert_eq!(by(SAVING)["props"]["value"], "Saved");
        assert_eq!(by(INTRO_CHANGE)["props"]["label"], "Change");
        assert_eq!(by(INTRO_GOT_IT)["props"]["label"], "Got it");
        assert_eq!(by(INTRO)["props"]["text"], words::INTRO);
        assert_eq!(by(SAVING_HELP)["props"]["text"], words::SAVED_HELP);
        // Change moves the keyboard to Saving.
        assert_eq!(by(INTRO_CHANGE)["props"]["focus_after"], SAVING);
        // With the first-run line gone it isn't drawn.
        let d = draft_rows(&DraftView {
            model: "Qwen 27B",
            folder: None,
            pick: Pick::Private,
            intro: false,
            drive: None,
        });
        assert!(d.iter().all(|n| n["id"] != INTRO));
        assert_eq!(
            d.iter().find(|n| n["id"] == SAVING_HELP).unwrap()["props"]["text"],
            words::PRIVATE_HELP
        );
        assert!(d[0]["props"]["text"]
            .as_str()
            .unwrap()
            .contains("the folder you choose"));
    }

    #[test]
    fn the_switch_has_its_two_help_lines_and_the_second_line() {
        let on = switch_rows(true, false);
        let off = switch_rows(false, false);
        assert_eq!(on[1]["props"]["text"], words::SWITCH_ON);
        assert_eq!(off[1]["props"]["text"], words::SWITCH_OFF);
        assert_eq!(on[2]["props"]["text"], words::SWITCH_NOTE);
        assert_eq!(off.len(), 3);
        assert_eq!(switch_rows(true, true).len(), 4);
    }

    #[test]
    fn an_unreadable_saving_has_no_value_and_no_off_word() {
        let rows = saving_rows(None, false, None);
        assert_eq!(rows[0]["props"]["value"], "");
        assert!(rows.len() == 1, "no help line for a value that isn't known");
        let off = saving_rows(Some(Pick::Saved), true, None);
        assert_eq!(off[0]["type"], "label");
        assert_eq!(off[0]["props"]["text"], words::SAVING_OFF_LABEL);
    }

    #[test]
    fn the_owed_line_has_try_again_and_says_the_retry() {
        let o = Owed {
            id: "ab".into(),
            title: "hello".into(),
            why: Why::InUse,
            again: false,
        };
        let rows = owed_rows(std::slice::from_ref(&o), None);
        let mut all = Vec::new();
        walk(&rows[0], &mut all);
        let line = all.iter().find(|n| n["id"] == "wb-owed-ab").unwrap();
        assert_eq!(
            line["props"]["text"],
            "\"hello\" is deleted, but its saved messages are still on this PC: a file in it is in use. Close it in other apps, then press Try again. Hideout also tries again the next time it starts."
        );
        let b = all.iter().find(|n| n["id"] == "wb-owed-ab-again").unwrap();
        assert_eq!(b["props"]["label"], "Try again");
        assert_eq!(owed_of("wb-owed-ab-again"), Some("ab"));
        let again = Owed { again: true, ..o };
        assert!(words::owed("hello", again.why, true).ends_with("(tried again just now)"));
    }
}
