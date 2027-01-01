//! The words and the page of a chat-only conversation (#2123 L3d; the copy is the UX plan's
//! `ux-plan-l3d.md`, word for word). Every control's accessible name is its visible text.
//!
//! Words never used here: layer, scope, database, server, token, module, plugin, hash, grant,
//! provider, runner, vendor, SDK, ACP, hub. A test sweeps every string in [`words`].

use hideout_acp::visible;
use serde_json::{json, Value};

use crate::layer::{Cant, Chat, Context, Cut, Health, NewerFacts, Owed, PageWhy, Pick};
use crate::page::{button, label, node, toned, with_children, COMPOSER, SHOWN_REPLY, STATUS};
use hideout_converse::graph::Role;
use hideout_converse::import::Kind;

/// The switch's row in Engines.
pub const SWITCH: &str = "wb-engine-chatonly";
pub const SWITCH_HELP: &str = "wb-engine-chatonly-help";
pub const SWITCH_NOTE_ID: &str = "wb-engine-chatonly-note";
/// (#2151 item 5) Engines: what a newer Hideout still owes, and what can't be shown.
pub const SWITCH_OWED: &str = "wb-engine-chatonly-owed";
pub const SWITCH_LEFT: &str = "wb-engine-chatonly-left";
pub const SWITCH_LEFT_LINKS: &str = "wb-engine-chatonly-left-links";
/// (#2151 item 5) A conversation saved by a newer Hideout: the line on its page, and the line on
/// a page that can't be shown.
pub const NEWER_LINE_ID: &str = "wb-newer-line";
pub const NEWER_CANT_ID: &str = "wb-newer-cant";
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
/// (L3e) A conversation's copy: the button, its confirm, the lines, the links.
pub const COPY: &str = "wb-copy";
pub const COPY_ASK: &str = "wb-copy-ask";
pub const COPY_YES: &str = "wb-copy-yes";
pub const COPY_NO: &str = "wb-copy-no";
pub const COPY_SAID: &str = "wb-copy-said";
pub const COPIED: &str = "wb-copied";
pub const COPY_OF: &str = "wb-copy-of";
/// (L3e e2) The one-time line on a copy that can be sent in, until a message is sent there.
pub const COPY_CONTINUE: &str = "wb-copy-continue";
pub const OPEN_ORIGINAL: &str = "wb-copy-original";
pub const OPEN_COPY: &str = "wb-copy-open";

/// Every word of the page of a chat-only conversation.
pub mod words {
    pub const SWITCH_LABEL: &str = "Chat-only conversations on this PC (preview)";
    pub const SWITCH_ON: &str = "New conversations on this PC are chat only: the model answers in text and can't open, change or run anything in the folder. Conversations you already have don't change.";
    pub const SWITCH_OFF: &str = "New conversations on this PC work as before, with files and commands. Chat-only conversations you already have stay in the list, and you can read and delete them.";
    pub const SWITCH_NOTE: &str = "Changes apply to the next new conversation. Older versions of Hideout don't show chat-only conversations or copies; they're back when you update. The originals are never changed.";
    pub const NEWER: &str = "Chat-only conversations on this PC were saved by a newer version of Hideout, so they don't show here, and new conversations work as before, with files and commands. Update Hideout to use them.";
    pub const BROKEN: &str = "Hideout couldn't read the chat-only conversations on this PC, so they don't show right now, and new conversations work as before, with files and commands. Restart Hideout to try again.";
    /// (#2151 item 5) The plan's words, one for one (`plan-2151-item5.md` section 3).
    pub const READ_ONLY_HELP: &str = "Chat-only conversations on this PC were saved by a newer version of Hideout. You can read them here, but not send in them, change them or delete them, and new conversations work as before, with files and commands. Update Hideout to use them again.";
    pub const UNREADABLE_NOW: &str = "Chat-only conversations on this PC were saved by a newer version of Hideout, and they can't be read right now. If a newer Hideout is still open, close it, then restart this one. If this stays, update Hideout.";
    pub const ROW_NOTE_RO: &str = "Chat only \u{b7} read only";
    pub const ROW_COPY_RO: &str = "Chat-only copy \u{b7} read only";
    pub const NEWER_LINE: &str = "This conversation was saved by a newer version of Hideout, so you can only read it here. Update Hideout to send in it or delete it.";
    pub const NEWER_HINT: &str = "Update Hideout to send here.";
    pub const PAGE_CANT: &str = "This conversation has parts this version of Hideout can't show, so it isn't opened here. Nothing was changed. Update Hideout to read it.";
    pub const REFUSE_SEND: &str = "Saved by a newer Hideout. Update it to send.";
    pub const REFUSE_DELETE: &str = "Saved by a newer Hideout. Update it to delete this.";
    /// The one short refusal the plan has no words for (a stale press on Copy to chat only).
    pub const REFUSE_COPY: &str = "A newer Hideout saved the copies. Update it to copy.";
    /// Engines' note under the switch while the file is a newer Hideout's (the usual note says
    /// older versions don't show chat-only conversations, which this one does or says it can't).
    pub const SWITCH_NOTE_NEWER: &str =
        "The switch takes effect once Hideout is updated. The originals are never changed.";
    /// Engines' note while the file couldn't be read: new conversations don't use it then, so no
    /// "next new conversation" promise.
    pub const SWITCH_NOTE_BROKEN: &str = "The originals are never changed.";
    /// A copy whose link to its original can't be read is shown as an ordinary conversation.
    pub const LEFT_OUT_LINKS: &str = "Some chat-only copies can't be matched to their originals by this version of Hideout, so they show as ordinary conversations. Update Hideout to see them as copies.";
    /// The last message is the user's and the newer file keeps no reply and no cut for it (the
    /// newer Hideout may still be answering, or it may have failed).
    pub const NO_REPLY_RO: &str =
        "This message has no reply here yet. If it stays that way, update Hideout to ask again.";
    /// (#2167) The last message is a reply the newer file never marks as ended.
    pub const UNENDED_RO: &str = "A newer Hideout may still be writing this reply.";
    pub const RESTART_RO: &str = "Hideout closed before this reply finished. The part above is kept and nothing was sent again.";
    pub const RESTART_EMPTY_RO: &str =
        "Hideout closed before this reply finished. Nothing was sent again.";
    pub const LEFT_OUT: &str = "Some chat-only conversations can't be shown by this version of Hideout. Update Hideout to see them.";
    /// The first sentences of the cut-reply lines, with "Press Retry" left out.
    pub const CUT_OFF_RO: &str = "This reply stopped before it finished, because the model on this PC stopped answering. The part above is kept.";

    pub fn owed_newer(n: usize) -> String {
        if n == 1 {
            "A chat-only conversation deleted in a newer version of Hideout still has saved messages on this PC. Update Hideout to finish removing them.".to_string()
        } else {
            format!("{n} chat-only conversations deleted in a newer version of Hideout still have saved messages on this PC. Update Hideout to finish removing them.")
        }
    }

    pub fn silence_ro(n: u64) -> String {
        format!("The model on this PC sent nothing for {n} seconds, so this reply was ended. The part above is kept.")
    }

    /// A press of Copy to chat only that arrives on a Hideout that can only read the copies.
    pub fn copy_unavailable_ro(title: &str, busy: bool) -> String {
        format!(
            "Couldn't copy \"{title}\". {}",
            if busy { UNREADABLE_NOW } else { READ_ONLY_HELP }
        )
    }

    pub const OWED_TITLE: &str = "A chat-only conversation";
    pub const UNKNOWN_PRIVATE_SHORT: &str = "Pick Saved or History only here.";
    pub const UNKNOWN_PRIVATE_LONG: &str = "Pick Saved or History only in Saving to go on. Private can't be picked for this conversation: to talk without saving, press New conversation, pick Private, then send.";
    pub const PRIVATE_NOT_HERE: &str = "Private needs chat-only conversations on this PC to be on and working. Check Engines, or press New conversation.";
    pub const SMALLER_WINDOW: &str = "This reply was given a smaller context size than usual, so the model fits on your graphics card.";
    pub const FALLBACK_MODEL: &str = "A different model answered this time, because the usual one didn't fit on your graphics card.";
    pub const WAITING: &str = "Waiting for your message";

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

    // ---- (L3e) Copying a conversation to chat only. The UX plan's words, one for one.
    pub const COPY_BUTTON: &str = "Copy to chat only";
    pub const COPY_YES: &str = "Copy";
    pub const COPY_NO: &str = "Cancel";
    pub const OPEN_COPY: &str = "Open copy";
    pub const OPEN_ORIGINAL: &str = "Open original";
    pub const ROW_COPY: &str = "Chat-only copy";
    pub const ROW_HAS_COPY: &str = "Has a chat-only copy";
    pub const GAP: &str =
        "A part of the original couldn't be read here, so it's missing from this copy.";
    pub const NOT_ANSWERED: &str = "Stopped before you answered.";
    pub const OPEN_STEP_LINE: &str = "Hideout closed while this was running in the original conversation. Here it's only a note: nothing in this copy runs or checks it. To check it, open the original.";
    /// (L3e e2) The same line once the original has been deleted: there is nothing to open.
    pub const OPEN_STEP_LINE_GONE: &str = "Hideout closed while this was running in the original conversation, which has since been deleted. Here it's only a note: nothing in this copy runs or checks it. Look in the folder yourself if it matters.";
    /// (L3e e2) What the model is told, once, ahead of the history, on every request from a copy.
    /// Never shown as a message and never kept as one.
    pub const COPY_MODEL_LINE: &str = "This conversation was copied from one where another assistant could read and change files and run commands. Its steps are not included. You can't open, change or run anything: answer in text.";
    /// (L3e e2) The refusal of a press on a conversation the model can't read at once.
    pub const TOO_LONG_SHORT: &str = "Too long for this model. Start a new conversation.";
    pub const NO_ANSWER_IN_TIME: &str = "No answer in time, so Hideout said no for you.";
    pub const BUSY_RUN_SHORT: &str = "Wait for the reply to end, then copy it.";
    pub const BUSY_CARD_SHORT: &str = "Answer the question first, then copy it.";
    pub const BUSY_RUN: &str = "Wait for the reply to end, or press Stop, then copy it.";
    pub const BUSY_CARD: &str = "Answer the question below first, then copy it.";
    pub const LONG_NOTE: &str = "It's long, so copying may take a minute.";

    pub fn closed_one() -> &'static str {
        "Hideout closed during this reply, while a change was running. The step below says what was known when it was copied."
    }

    pub fn closed_many(n: usize) -> String {
        format!("Hideout closed during this reply, while {n} changes were running. Each step below says what was known when it was copied.")
    }

    /// The confirm, a block of the page (not a row's question: the hub's 240 bytes don't apply).
    /// `title` is a shown title already.
    pub fn ask_copy(title: &str, unfinished: bool, long: bool) -> String {
        let steps = if unfinished {
            "Its steps, including the one running when Hideout closed, become notes that never run."
        } else {
            "Its steps become notes and never run again."
        };
        let tail = if long {
            format!(" {LONG_NOTE}")
        } else {
            String::new()
        };
        format!("Copy \"{title}\" to chat only? Its messages are copied as text for the model on this PC. {steps} Undo isn't copied. The original stays as it is.{tail}")
    }

    pub fn copying(title: &str) -> String {
        format!("Copying \"{title}\"\u{2026}")
    }

    pub fn copied(title: &str) -> String {
        format!("Copied \"{title}\". The chat-only copy is at the top of the list.")
    }

    pub fn partial(title: &str, n: u32) -> String {
        if n == 1 {
            format!("Copied \"{title}\", but 1 part of it couldn't be read, so it's missing from the copy. The gap is marked there. The original is unchanged.")
        } else {
            format!("Copied \"{title}\", but {n} parts of it couldn't be read, so they're missing from the copy. Each gap is marked there. The original is unchanged.")
        }
    }

    pub fn already(title: &str) -> String {
        format!("\"{title}\" is already copied. Press Open copy to see it.")
    }

    pub fn deleted_meanwhile(title: &str) -> String {
        format!("\"{title}\" was deleted, so it wasn't copied.")
    }

    /// The saved messages can't be opened: the reason and the next step.
    pub fn copy_failed(title: &str, why: crate::delete::Why) -> String {
        use crate::delete::Why;
        let (reason, next) = match why {
            Why::InUse => (
                Some("another app has it open"),
                "Close it in other apps, then press Copy to chat only again.",
            ),
            Why::Denied => (
                Some("Windows denied access"),
                "Check that Hideout's folder isn't read-only, then press Copy to chat only again.",
            ),
            Why::ReadOnly => (
                Some("the drive is read-only"),
                "Make it writable, then press Copy to chat only again.",
            ),
            Why::Other => (
                None,
                "Close it in other apps, then press Copy to chat only again.",
            ),
        };
        let reason = reason.map_or(String::new(), |r| format!(": {r}"));
        format!("Couldn't copy \"{title}\"{reason}. Nothing was copied and the original is unchanged. {next}")
    }

    /// Hideout can't save to this PC's drive right now.
    pub fn copy_drive(title: &str, cant: crate::layer::Cant) -> String {
        let (reason, next) = match cant {
            crate::layer::Cant::Full => (Some("the drive is full"), "Free some space on the drive"),
            crate::layer::Cant::Denied => (
                Some("Windows denied access"),
                "Check that Hideout's folder isn't read-only",
            ),
            crate::layer::Cant::Other => (None, "Restart Hideout"),
        };
        let why = reason.map_or(String::new(), |r| format!(": {r}"));
        format!("Couldn't copy \"{title}\": Hideout can't save conversations to this PC's drive right now{why}. Nothing was copied. {next}, then press Copy to chat only again.")
    }

    /// Chat-only conversations can't be used now (written by a newer Hideout, or not readable).
    pub fn copy_unavailable(title: &str, newer: bool) -> String {
        format!(
            "Couldn't copy \"{title}\". {}",
            if newer { NEWER } else { BROKEN }
        )
    }

    pub fn unreadable(title: &str) -> String {
        format!("Couldn't copy \"{title}\": Hideout can't read any of its saved messages. Nothing was copied and the original is unchanged. Open it to see what's kept, and keep using it as before.")
    }

    pub fn too_long(title: &str) -> String {
        format!("\"{title}\" is too long to copy to chat only. Nothing was copied. Keep using it as before, or start a new chat-only conversation.")
    }

    /// The copy's line about its original. `date` is the day it was copied.
    pub fn copy_of(date: &str, original_there: bool) -> String {
        if original_there {
            format!("Copied on {date} from a conversation that's still in the list. Messages sent in either one after that aren't in the other. Deleting one leaves the other.")
        } else {
            format!("Copied on {date} from a conversation that has since been deleted. This copy is the only one left.")
        }
    }

    /// The original's line about its copy.
    pub fn copied_on(date: &str) -> String {
        format!("A chat-only copy of this conversation was made on {date}. Messages sent in either one after that aren't in the other. Deleting one leaves the other.")
    }

    /// The one-time line on a copy that can be sent in. `gaps`: parts of the original that
    /// couldn't be read.
    pub fn copy_continue(model: &str, gaps: u32) -> String {
        let more = if gaps > 0 {
            " It doesn't get the missing parts either."
        } else {
            ""
        };
        format!("You can keep talking here. {model} reads your messages and the replies after the first of them, but not the steps, notes and answers between them. It's told it can't open, change or run anything, and nothing above runs again.{more}")
    }

    /// A conversation too long for the model to read at once. `original_there`: a copy whose
    /// original is still in the list, where talking on in the original is a way to go on.
    pub fn too_long_for_model(model: &str, original_there: bool) -> String {
        let next = if original_there {
            "To go on, start a new chat-only conversation, or keep talking in the original."
        } else {
            "To go on, start a new chat-only conversation."
        };
        format!("This conversation is too long for {model} to read at once, so your message wasn't answered. It's kept here. {next}")
    }

    /// (#2123) The model answered, but read only the first part of the last message: its window
    /// was smaller than the message. The reply is kept, and so is the message; the way on is a
    /// shorter message in a new conversation.
    pub fn read_a_part(model: &str) -> String {
        let who = if model.trim().is_empty() {
            "The model"
        } else {
            model
        };
        format!("{who} read only the first part of your message; the rest didn't fit, so this reply is about that part. Your message is kept above. To have a message read in full, start a new chat-only conversation and send a shorter one.")
    }

    pub fn ask_delete_copy(title: &str) -> String {
        fitted(title, |t| {
            format!("Delete the copy \"{t}\" forever? Its messages are removed from this PC. The original it was copied from stays as it is. This can't be undone.")
        })
    }

    /// A day as the page says it: "22 December 2026", the day it was on this PC's clock.
    pub fn date(secs: i64) -> String {
        let (y, m, d) = civil(local_secs(secs));
        format!("{d} {} {y}", month_name(m))
    }

    fn month_name(m: i64) -> &'static str {
        const MONTHS: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        MONTHS[(m.clamp(1, 12) - 1) as usize]
    }

    /// The civil date `(year, month, day)` of unix seconds read as a clock.
    pub fn civil(secs: i64) -> (i64, i64, i64) {
        // Days since 1970-01-01 to a civil date (Hinnant).
        let z = secs.div_euclid(86_400) + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        (yoe + era * 400 + i64::from(month <= 2), month, day)
    }

    /// Unix seconds as this PC's clock read at that moment (its zone and daylight time then).
    #[cfg(windows)]
    pub fn local_secs(secs: i64) -> i64 {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::Time::SystemTimeToTzSpecificLocalTime;
        let (y, mo, d) = civil(secs);
        let r = secs.rem_euclid(86_400);
        let utc = SYSTEMTIME {
            wYear: y as u16,
            wMonth: mo as u16,
            wDayOfWeek: 0,
            wDay: d as u16,
            wHour: (r / 3600) as u16,
            wMinute: (r % 3600 / 60) as u16,
            wSecond: (r % 60) as u16,
            wMilliseconds: 0,
        };
        // SAFETY: plain values in and out; no time zone given means this PC's own.
        let local = unsafe {
            let mut local: SYSTEMTIME = std::mem::zeroed();
            if SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0 {
                return secs;
            }
            local
        };
        let days = days_from_civil(
            i64::from(local.wYear),
            i64::from(local.wMonth),
            i64::from(local.wDay),
        );
        days * 86_400
            + i64::from(local.wHour) * 3600
            + i64::from(local.wMinute) * 60
            + i64::from(local.wSecond)
    }

    #[cfg(not(windows))]
    pub fn local_secs(secs: i64) -> i64 {
        secs
    }

    fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
        let y = y - i64::from(m <= 2);
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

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

    /// `make(title)` with the title cut (ending in an ellipsis) until the whole fits the hub's
    /// question limit, so the sentences after it are never the ones that are cut.
    fn fitted(title: &str, make: impl Fn(&str) -> String) -> String {
        let mut n = title.chars().count();
        loop {
            let cut: String = if n >= title.chars().count() {
                title.to_string()
            } else {
                let mut c: String = title.chars().take(n.saturating_sub(1)).collect();
                c.push('\u{2026}');
                c
            };
            let s = make(&cut);
            if s.len() <= crate::delete::ASK_BYTES || n <= 1 {
                return s;
            }
            n -= 1;
        }
    }

    pub fn ask_saved(title: &str) -> String {
        fitted(title, |t| {
            format!("Delete \"{t}\" forever? Its messages, and every copy Hideout saved of them, are removed from this PC. This can't be undone.")
        })
    }

    pub fn ask_private(title: &str) -> String {
        fitted(title, |t| {
            format!("Delete \"{t}\"? It isn't saved, so its messages are gone as soon as you press Delete.")
        })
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
        // No tokens counted is no reading, never "0 of 262K".
        if used == 0 {
            return NO_READING.to_string();
        }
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

/// The quiet line under a reply about how the model was got ready: the fallback model, or a
/// smaller context size. The route's own words speak of another engine, so these are ours.
pub fn route_line(note: bool, short: bool) -> Option<&'static str> {
    if note {
        Some(words::FALLBACK_MODEL)
    } else if short {
        Some(words::SMALLER_WINDOW)
    } else {
        None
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
pub fn switch_rows(on: bool, health: Health) -> Vec<Value> {
    switch_rows_with(on, health, NewerFacts::default())
}

/// [`switch_rows`], with what a newer Hideout's file says besides its conversations.
pub fn switch_rows_with(on: bool, health: Health, facts: NewerFacts) -> Vec<Value> {
    // The help line tells the truth about the stored conversations: when they can't be read it
    // says so, and never the line that promises they can be read.
    let help = match health {
        Health::Newer => toned(SWITCH_HELP, words::NEWER, "attention"),
        Health::ReadOnly => toned(SWITCH_HELP, words::READ_ONLY_HELP, "attention"),
        Health::NewerUnreadable => toned(SWITCH_HELP, words::UNREADABLE_NOW, "attention"),
        Health::Broken => toned(SWITCH_HELP, words::BROKEN, "attention"),
        Health::Ok => toned(
            SWITCH_HELP,
            if on {
                words::SWITCH_ON
            } else {
                words::SWITCH_OFF
            },
            "off",
        ),
    };
    let mut out = vec![
        node(
            "toggle",
            SWITCH,
            json!({"label": words::SWITCH_LABEL, "value": on}),
        ),
        help,
    ];
    if health == Health::ReadOnly {
        if facts.owed > 0 {
            out.push(toned(SWITCH_OWED, words::owed_newer(facts.owed), "off"));
        }
        if facts.left_out > 0 {
            out.push(toned(SWITCH_LEFT, words::LEFT_OUT, "off"));
        }
        if facts.links_left_out > 0 {
            out.push(toned(SWITCH_LEFT_LINKS, words::LEFT_OUT_LINKS, "off"));
        }
    }
    // The usual note says older versions don't show these conversations: not true while the file
    // is a newer Hideout's (read here, or not).
    let note = if matches!(
        health,
        Health::Newer | Health::ReadOnly | Health::NewerUnreadable
    ) {
        words::SWITCH_NOTE_NEWER
    } else if health == Health::Broken {
        words::SWITCH_NOTE_BROKEN
    } else {
        words::SWITCH_NOTE
    };
    out.push(toned(SWITCH_NOTE_ID, note, "off"));
    out
}

/// A button that opens another conversation's page (`child:<id>`): no event is sent.
pub fn opens(id: &str, label: &str, child: &str) -> Value {
    node(
        "button",
        id,
        json!({"label": label, "opens": format!("child:{child}")}),
    )
}

/// (L3e) What a legacy conversation's page shows about copying it to chat only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyUi {
    /// The button, when it may be shown.
    Button,
    /// The confirm.
    Ask { unfinished: bool, long: bool },
    /// The progress line.
    Copying,
}

/// The rows of a legacy conversation's page for its copy (appended after its header). Empty when
/// nothing is to be said, so a page with the switch off is as it was.
pub struct LegacyView<'a> {
    pub title: &'a str,
    /// The state of a press, when one is going.
    pub ui: Option<CopyUi>,
    /// The line a press ended with and its tone ("ok", "attention", "neutral").
    pub said: Option<(&'a str, &'a str)>,
    /// The copy made of it: its id and the day (unix seconds).
    pub copy: Option<(&'a str, i64)>,
    /// The button may show: the switch is on, saved and idle, the layer readable.
    pub can: bool,
}

pub fn legacy_rows(v: &LegacyView) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some((id, at)) = v.copy {
        out.push(toned(COPIED, words::copied_on(&words::date(at)), "off"));
        out.push(opens(OPEN_COPY, words::OPEN_COPY, id));
    } else {
        match &v.ui {
            Some(CopyUi::Copying) => {}
            Some(CopyUi::Ask { unfinished, long }) => {
                out.push(toned(
                    COPY_ASK,
                    words::ask_copy(v.title, *unfinished, *long),
                    "off",
                ));
                out.push(with_children(
                    node("row", "wb-copy-buttons", json!({})),
                    vec![
                        node(
                            "button",
                            COPY_YES,
                            json!({"label": words::COPY_YES, "focus_after": COPY_SAID}),
                        ),
                        node(
                            "button",
                            COPY_NO,
                            json!({"label": words::COPY_NO, "focus_after": COPY}),
                        ),
                    ],
                ));
            }
            _ => {
                if v.can {
                    out.push(node(
                        "button",
                        COPY,
                        json!({"label": words::COPY_BUTTON, "focus_after": COPY_NO}),
                    ));
                }
            }
        }
    }
    if let Some((said, tone)) = v.said {
        out.push(live(toned(COPY_SAID, said, tone)));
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

fn intro_rows(after_got_it: &str) -> Vec<Value> {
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
                    json!({"label": words::GOT_IT, "focus_after": after_got_it}),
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
    out.push(toned(CONTEXT, words::NOT_YET, "off"));
    if v.intro && v.drive.is_none() {
        // A new conversation has no status line: Got it hands the keyboard to Saving.
        out.extend(intro_rows(SAVING));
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
    /// (L3e) For a copy: whether its original is still in the list.
    pub original_there: bool,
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
    ];
    let ro = c.read_only();
    if ro {
        // The page line replaces the route's note: nothing here sends, saves or deletes.
        kids.push(toned(NEWER_LINE_ID, words::NEWER_LINE, "attention"));
    } else {
        kids.push(toned(ROUTE_NOTE, words::route_note(&model, &folder), "off"));
    }
    if let Some(of) = &c.copy {
        kids.push(toned(
            COPY_OF,
            words::copy_of(&words::date(of.at), v.original_there),
            "off",
        ));
        if v.original_there {
            kids.push(opens(OPEN_ORIGINAL, words::OPEN_ORIGINAL, &of.legacy_id));
        }
    }
    // (Its line says you can still delete it: a read-only one has its own line.)
    if !v.on && !ro {
        kids.push(toned(CHATONLY_OFF, words::OFF_LINE, "attention"));
    }
    let unknown = !ro && c.pick().is_none();
    let g = c.graph();
    let path = c.path();
    let mut turn = 0usize;
    // The replies of the turn so far: a copy may hold several (a reply, a step, a reply).
    let mut replies = 0usize;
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
                replies = 0;
                kids.push(label(format!("t{turn}-who"), "You"));
                kids.push(node(
                    "text",
                    format!("t{turn}-you"),
                    json!({"text": first_line_of(&n.text)}),
                ));
            }
            Role::Assistant => {
                // While a retry streams, the kept part of the earlier try is not drawn: the
                // streamed reply has its place (a node id is used once on a page).
                // Only the unfinished reply that is the last node of the page is the one being
                // retried; an earlier one (a stopped reply, then a new message) stays.
                if c.running() && c.incomplete_reply(*id) && path.last() == Some(id) {
                    continue;
                }
                let (engine, text) = if replies == 0 {
                    (format!("t{turn}-engine"), format!("t{turn}-0"))
                } else {
                    (
                        format!("t{turn}-engine-{replies}"),
                        format!("t{turn}-{replies}-more"),
                    )
                };
                replies += 1;
                kids.push(label(engine, visible::one_line(c.reply_model(*id))));
                kids.push(node(
                    "markdown",
                    text,
                    json!({"text": first_line_of(&n.text)}),
                ));
            }
            Role::Tool => {
                let (kind, text) = hideout_converse::import::read_tool(&n.text);
                let nid = format!("t{turn}-n{id}");
                let text = first_line_of(text);
                match kind {
                    Kind::Step | Kind::Answer => kids.push(label(nid, text)),
                    Kind::OpenStep => {
                        kids.push(toned(nid.clone(), text, "off"));
                        let line = if v.original_there {
                            words::OPEN_STEP_LINE
                        } else {
                            words::OPEN_STEP_LINE_GONE
                        };
                        kids.push(toned(format!("{nid}-o-line"), line, "off"));
                    }
                    Kind::Note | Kind::Closed => kids.push(toned(nid, text, "off")),
                    Kind::Gap => kids.push(toned(format!("{nid}-gap"), text, "off")),
                }
            }
            Role::System => {}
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
    } else if matches!(c.failed, Some(hideout_acp::model::Failure::ContextFull)) {
        // Too long for the model: asking again can't help, so there is no Retry. The message is
        // kept above; the way on is a new conversation.
        let p = format!("t{turn}");
        let words = words::too_long_for_model(&model, c.copy.is_some() && v.original_there);
        let line = toned(format!("{p}-failed-words"), words, "attention");
        kids.push(with_children(
            node("column", format!("{p}-failed"), json!({})),
            vec![if c.failed_now { live(line) } else { line }],
        ));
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
    } else if let Some(cut) = c.read_cut() {
        // Read from a newer file: how the turn was cut, with no Retry (nothing is sent from here).
        let p = format!("t{turn}");
        let part = path
            .last()
            .is_some_and(|n| g.get(*n).is_some_and(|x| x.role == Role::Assistant));
        let text = match cut {
            Cut::Off => words::CUT_OFF_RO.to_string(),
            Cut::Silence(n) => words::silence_ro(n),
            Cut::Stopped if part => words::STOPPED.to_string(),
            Cut::Stopped => words::STOPPED_EMPTY.to_string(),
            Cut::Restart if part => words::RESTART_RO.to_string(),
            Cut::Restart => words::RESTART_EMPTY_RO.to_string(),
        };
        kids.push(with_children(
            node("column", format!("{p}-incomplete-box"), json!({})),
            vec![toned(format!("{p}-incomplete"), text, "attention")],
        ));
    } else if ro
        && path
            .last()
            .is_some_and(|n| g.get(*n).is_some_and(|x| x.role == Role::User))
    {
        // Read from a newer file: the last message is the user's and there is no reply and no
        // kept cut (the turn failed, or was open when the newer Hideout closed).
        let p = format!("t{turn}");
        kids.push(with_children(
            node("column", format!("{p}-incomplete-box"), json!({})),
            vec![toned(
                format!("{p}-incomplete"),
                words::NO_REPLY_RO,
                "attention",
            )],
        ));
    } else if c.unended_reply().is_some() {
        // Read from a newer file: the last reply has no end saved (still being written, or cut
        // with no end kept). One line, under the last message, not live; no Retry.
        let p = format!("t{turn}");
        kids.push(with_children(
            node("column", format!("{p}-unended-box"), json!({})),
            vec![toned(
                format!("{p}-unended"),
                words::UNENDED_RO,
                "attention",
            )],
        ));
    } else if c.cut_input {
        // (#2123) The reply finished, and the model had read only the first part of the message:
        // said under the reply, which stays. Nothing to send again, so no Retry.
        let p = format!("t{turn}");
        kids.push(with_children(
            node("column", format!("{p}-cut-input-box"), json!({})),
            vec![{
                let line = toned(
                    format!("{p}-cut-input"),
                    words::read_a_part(&model),
                    "attention",
                );
                if c.failed_now {
                    live(line)
                } else {
                    line
                }
            }],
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
        // Never "Ready" when it may not be: held, unreadable Saving, after a failure or a cut.
        None => {
            let can_send = !ro && v.on && !unknown && c.failed.is_none() && c.open_turn().is_none();
            (
                if can_send {
                    words::WAITING.to_string()
                } else {
                    String::new()
                },
                "off",
            )
        }
    };
    kids.push(node(
        "value",
        STATUS,
        json!({"label": model, "value": status, "tone": tone, "live": true}),
    ));
    // Held for a read-only conversation: the meter (no reading is not "0"), the first-run line
    // and Saving (no value is shown, never a guessed "Saved").
    if !ro {
        kids.push(toned(CONTEXT, context_words(c.context()), "off"));
        if unknown {
            kids.push(toned(SAVING_UNKNOWN, words::UNKNOWN, "attention"));
        } else if v.intro && c.saving_off().is_none() {
            kids.extend(intro_rows(STATUS));
        }
        kids.extend(saving_rows(
            c.pick(),
            c.saving_off().is_some(),
            c.said.as_ref(),
        ));
    }
    let mut composer =
        json!({"label": "Message", "multiline": true, "home": true, "activity": true});
    // (L3e e2) A copy that can be sent in says once what the model reads, until the first message
    // is sent there (worked out from the data, so it survives a restart).
    if let Some(of) = &c.copy {
        if !ro && v.on && !unknown && !c.said_here() {
            kids.push(toned(
                COPY_CONTINUE,
                words::copy_continue(&model, of.gaps),
                "off",
            ));
        }
    }
    if ro {
        composer["hint"] = json!(words::NEWER_HINT);
    } else if !v.on {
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

/// (#2151 item 5) The page of a newer Hideout's conversation that can't be shown: its title and
/// one line that says why and what to do.
pub fn refused_tree(folder: &str, why: PageWhy) -> Value {
    let folder = visible::one_line(&crate::page::folder_name(std::path::Path::new(folder)));
    let text = match why {
        PageWhy::Parts => words::PAGE_CANT,
        PageWhy::Busy => words::UNREADABLE_NOW,
    };
    with_children(
        node("column", "conversation", json!({})),
        vec![
            label("wb-title", words::title(&folder)),
            toned(NEWER_CANT_ID, text, "attention"),
        ],
    )
}

/// A quiet note under the reply (the route's fallback line, said once).
pub const ROUTE_NOTE_QUIET: &str = "wb-route-quiet";

/// The Workbench page's lines for the conversations still owed a purge: the line and its Try
/// again.
pub fn owed_rows(owed: &[Owed], retrying: &[&str]) -> Vec<Value> {
    let mut out = Vec::new();
    for o in owed {
        let busy = retrying.contains(&o.id.as_str());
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
            BROKEN,
            OWED_TITLE,
            UNKNOWN_PRIVATE_SHORT,
            UNKNOWN_PRIVATE_LONG,
            PRIVATE_NOT_HERE,
            SMALLER_WINDOW,
            FALLBACK_MODEL,
            WAITING,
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
        // (L3e) Copying to chat only.
        for w in [
            COPY_BUTTON,
            COPY_YES,
            COPY_NO,
            OPEN_COPY,
            OPEN_ORIGINAL,
            ROW_COPY,
            ROW_HAS_COPY,
            GAP,
            NOT_ANSWERED,
            OPEN_STEP_LINE,
            OPEN_STEP_LINE_GONE,
            COPY_MODEL_LINE,
            TOO_LONG_SHORT,
            NO_ANSWER_IN_TIME,
            BUSY_RUN,
            BUSY_RUN_SHORT,
            BUSY_CARD,
            BUSY_CARD_SHORT,
            LONG_NOTE,
            closed_one(),
        ] {
            v.push(w.to_string());
        }
        v.push(closed_many(3));
        for (unfinished, long) in [(false, false), (true, false), (false, true), (true, true)] {
            v.push(ask_copy("hello", unfinished, long));
        }
        v.push(copying("hello"));
        v.push(copied("hello"));
        v.push(partial("hello", 1));
        v.push(partial("hello", 4));
        v.push(already("hello"));
        v.push(deleted_meanwhile("hello"));
        v.push(unreadable("hello"));
        v.push(too_long("hello"));
        v.push(copy_continue("Qwen 27B", 0));
        v.push(copy_continue("Qwen 27B", 2));
        v.push(too_long_for_model("Qwen 27B", true));
        v.push(too_long_for_model("Qwen 27B", false));
        v.push(read_a_part("Qwen 27B"));
        v.push(read_a_part(""));
        v.push(copy_of("22 December 2026", true));
        v.push(copy_of("22 December 2026", false));
        v.push(copied_on("22 December 2026"));
        v.push(ask_delete_copy("hello"));
        for why in [Why::InUse, Why::Denied, Why::ReadOnly, Why::Other] {
            v.push(copy_failed("hello", why));
        }
        for c in [Cant::Full, Cant::Denied, Cant::Other] {
            v.push(copy_drive("hello", c));
        }
        v.push(copy_unavailable("hello", true));
        v.push(copy_unavailable("hello", false));
        for why in [Why::InUse, Why::Denied, Why::ReadOnly, Why::Other] {
            v.push(owed("hello", why, false));
            v.push(owed("hello", why, true));
        }
        for c in [Cant::Full, Cant::Denied, Cant::Other] {
            v.push(drive(c, true));
            v.push(drive(c, false));
        }
        // (#2151 item 5) Reading what a newer Hideout saved.
        for w in [
            READ_ONLY_HELP,
            UNREADABLE_NOW,
            ROW_NOTE_RO,
            ROW_COPY_RO,
            NEWER_LINE,
            NEWER_HINT,
            PAGE_CANT,
            REFUSE_SEND,
            REFUSE_DELETE,
            REFUSE_COPY,
            LEFT_OUT,
            CUT_OFF_RO,
            SWITCH_NOTE_NEWER,
            SWITCH_NOTE_BROKEN,
            LEFT_OUT_LINKS,
            NO_REPLY_RO,
            UNENDED_RO,
            RESTART_RO,
            RESTART_EMPTY_RO,
        ] {
            v.push(w.to_string());
        }
        v.push(owed_newer(1));
        v.push(owed_newer(3));
        v.push(silence_ro(30));
        v.push(copy_unavailable_ro("hello", true));
        v.push(copy_unavailable_ro("hello", false));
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
                "claude",
                "memory",
                "vram",
            ] {
                // "hub" is not a part of any word of ours ("github" included); the others neither.
                assert!(!low.contains(banned), "{banned:?} in {w:?}");
            }
        }
    }

    /// (#2151 item 5) The plan's words, one for one, and a refusal that fits a refusal line.
    #[test]
    fn the_read_only_words_are_the_plans_and_the_refusals_fit() {
        assert_eq!(words::NEWER_HINT, "Update Hideout to send here.");
        assert_eq!(
            words::REFUSE_SEND,
            "Saved by a newer Hideout. Update it to send."
        );
        assert_eq!(
            words::REFUSE_DELETE,
            "Saved by a newer Hideout. Update it to delete this."
        );
        for r in [words::REFUSE_SEND, words::REFUSE_DELETE, words::REFUSE_COPY] {
            assert!(r.len() <= 64, "{} bytes: {r}", r.len());
        }
        // Every refusal says what to do next.
        for r in [words::REFUSE_SEND, words::REFUSE_DELETE, words::REFUSE_COPY] {
            assert!(r.contains("Update"), "{r}");
        }
        assert!(words::READ_ONLY_HELP.ends_with("Update Hideout to use them again."));
        assert!(words::UNREADABLE_NOW.contains("close it, then restart this one."));
        assert!(words::NEWER_LINE.ends_with("Update Hideout to send in it or delete it."));
        assert!(words::PAGE_CANT.contains("Nothing was changed. Update Hideout to read it."));
        // No Retry is offered by a line that has no Retry.
        for w in [words::CUT_OFF_RO.to_string(), words::silence_ro(30)] {
            assert!(!w.contains("Retry"), "{w}");
            assert!(w.ends_with("The part above is kept."), "{w}");
        }
    }

    #[test]
    fn the_read_only_rows_have_their_tones_and_unique_ids() {
        use crate::layer::NewerFacts;
        let facts = NewerFacts {
            owed: 2,
            left_out: 1,
            links_left_out: 1,
        };
        for h in [
            Health::Ok,
            Health::Newer,
            Health::ReadOnly,
            Health::NewerUnreadable,
            Health::Broken,
        ] {
            let rows = switch_rows_with(true, h, facts);
            let ids: Vec<&str> = rows.iter().filter_map(|r| r["id"].as_str()).collect();
            let mut u = ids.clone();
            u.sort();
            u.dedup();
            assert_eq!(ids.len(), u.len(), "{h:?}: {ids:?}");
            // What is owed and left out is said only where it can be read.
            assert_eq!(ids.contains(&SWITCH_OWED), h == Health::ReadOnly, "{h:?}");
            assert_eq!(ids.contains(&SWITCH_LEFT), h == Health::ReadOnly, "{h:?}");
        }
        let rows = switch_rows_with(true, Health::ReadOnly, facts);
        let tone = |id: &str| {
            rows.iter().find(|r| r["id"] == id).unwrap()["props"]["tone"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(tone(SWITCH_HELP), "attention");
        assert_eq!(tone(SWITCH_OWED), "off");
        assert_eq!(tone(SWITCH_LEFT), "off");
        // A Hideout that can't read the file says so, and is never "Saved" or "ready".
        let busy = switch_rows(true, Health::NewerUnreadable);
        assert_eq!(busy[1]["props"]["text"], words::UNREADABLE_NOW);
        assert_eq!(busy[1]["props"]["tone"], "attention");
    }

    #[test]
    fn the_too_long_refusal_is_the_plans_words_and_fits_a_refusal_line() {
        // The plan says "51 bytes"; its string is 50. The words are the plan's, word for word.
        assert_eq!(
            words::TOO_LONG_SHORT,
            "Too long for this model. Start a new conversation."
        );
        assert!(words::TOO_LONG_SHORT.len() <= 64);
    }

    /// The words this page takes from the rest of the app are held to the same list.
    #[test]
    fn reused_words_are_held_to_the_same_list() {
        use hideout_acp::model::Failure;
        let mut v = Vec::new();
        for f in [
            Failure::Offline,
            Failure::Overloaded,
            Failure::Gaming,
            Failure::StartProblem,
            Failure::ContextFull,
            Failure::GpuReserved { during_reply: true },
            Failure::GpuReserved {
                during_reply: false,
            },
        ] {
            v.push(crate::page::failure_words(&f, "Qwen 27B"));
        }
        for why in [Why::InUse, Why::Denied, Why::ReadOnly, Why::Other] {
            v.push(why.words().unwrap_or_default().to_string());
            v.push(why.next().to_string());
        }
        for w in v {
            let low = w.to_lowercase();
            for banned in [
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
                "lm studio",
                "vram",
                "claude",
                "memory",
            ] {
                assert!(!low.contains(banned), "{banned:?} in reused {w:?}");
            }
        }
    }

    #[test]
    fn a_day_reads_as_day_month_year_and_the_confirm_reads_as_the_plan_words_it() {
        assert_eq!(words::civil(0), (1970, 1, 1));
        assert_eq!(words::civil(1_797_900_000), (2026, 12, 22));
        assert_eq!(words::civil(951_782_400), (2000, 2, 29));
        // The shown day is the PC's own: within a day of the UTC one, with the plan's shape.
        let d = words::date(1_797_900_000 + 12 * 3600);
        assert!(
            d.ends_with(" December 2026") || d.ends_with(" January 2027"),
            "{d}"
        );
        // The plan's sentences, word for word.
        assert_eq!(
            words::ask_copy("Fix", false, false),
            "Copy \"Fix\" to chat only? Its messages are copied as text for the model on this PC. Its steps become notes and never run again. Undo isn't copied. The original stays as it is."
        );
        assert!(words::ask_copy("Fix", true, true)
            .ends_with("It's long, so copying may take a minute."));
    }

    #[test]
    fn delete_questions_fit_the_hub_with_any_title_and_keep_their_last_sentences() {
        let emoji = "\u{1F98A}".repeat(60);
        let cjk = "\u{72D0}\u{72F8}\u{5C71}".repeat(20);
        for t in [emoji.as_str(), cjk.as_str(), "short", &"x".repeat(400)] {
            for q in [
                words::ask_saved(t),
                words::ask_private(t),
                words::ask_delete_copy(t),
            ] {
                assert!(q.len() <= crate::delete::ASK_BYTES, "{} bytes", q.len());
            }
            assert!(words::ask_saved(t).ends_with("This can't be undone."));
            let c = words::ask_delete_copy(t);
            assert!(c.ends_with(
                "The original it was copied from stays as it is. This can't be undone."
            ));
            assert!(words::ask_private(t).ends_with("gone as soon as you press Delete."));
        }
        // A short title is never touched.
        assert!(words::ask_saved("short").contains("\"short\""));
    }

    #[test]
    fn the_route_line_tells_a_fallback_from_a_smaller_window() {
        assert_eq!(route_line(true, true), Some(words::FALLBACK_MODEL));
        assert_eq!(route_line(true, false), Some(words::FALLBACK_MODEL));
        assert_eq!(route_line(false, true), Some(words::SMALLER_WINDOW));
        assert_eq!(route_line(false, false), None);
        assert_ne!(words::FALLBACK_MODEL, words::SMALLER_WINDOW);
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
        // A count of nothing is no reading, never "0 of 262K".
        assert_eq!(words::context(0, Some(262_144)), words::NO_READING);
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
        let rows = switch_rows(true, Health::Ok);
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
        let on = switch_rows(true, Health::Ok);
        let off = switch_rows(false, Health::Ok);
        assert_eq!(on[1]["props"]["text"], words::SWITCH_ON);
        assert_eq!(off[1]["props"]["text"], words::SWITCH_OFF);
        assert_eq!(on[2]["props"]["text"], words::SWITCH_NOTE);
        assert_eq!(off.len(), 3);
    }

    #[test]
    fn the_switch_never_promises_what_can_t_be_read() {
        for (health, line) in [
            (Health::Newer, words::NEWER),
            (Health::Broken, words::BROKEN),
            (Health::ReadOnly, words::READ_ONLY_HELP),
            (Health::NewerUnreadable, words::UNREADABLE_NOW),
        ] {
            for on in [true, false] {
                let rows = switch_rows(on, health);
                assert_eq!(rows.len(), 3, "{health:?}");
                assert_eq!(rows[1]["props"]["text"], line);
                assert_eq!(rows[1]["props"]["tone"], "attention");
                // The note under it never says older versions hide these while the file is a
                // newer Hideout's, which the help line above it contradicts.
                let note = rows[2]["props"]["text"].as_str().unwrap();
                let newer = !matches!(health, Health::Broken);
                // New conversations don't use the layer in these states (it needs a readable,
                // current file), so "applies to the next new conversation" would be false.
                assert!(
                    !note.contains("next new conversation"),
                    "{health:?}: {note}"
                );
                assert!(!note.contains("Older versions"), "{health:?}: {note}");
                if !newer {
                    assert_eq!(note, words::SWITCH_NOTE_BROKEN);
                }
            }
        }
        assert!(!words::NEWER.contains("read them here"));
        assert!(words::NEWER.ends_with("Update Hideout to use them."));
        assert!(words::BROKEN.ends_with("Restart Hideout to try again."));
        assert_eq!(
            words::SWITCH_NOTE_NEWER,
            "The switch takes effect once Hideout is updated. The originals are never changed."
        );
        assert!(words::SWITCH_NOTE_NEWER.len() <= 100);
        assert!(words::UNREADABLE_NOW.ends_with("If this stays, update Hideout."));
        assert!(words::READ_ONLY_HELP.ends_with("Update Hideout to use them again."));
    }

    #[test]
    fn the_new_lines_say_what_to_do_and_the_refusals_fit() {
        for w in [
            words::NO_REPLY_RO,
            words::RESTART_RO,
            words::RESTART_EMPTY_RO,
        ] {
            assert!(!w.contains("Retry"), "{w}");
        }
        assert_eq!(
            words::NO_REPLY_RO,
            "This message has no reply here yet. If it stays that way, update Hideout to ask again."
        );
        assert!(words::NO_REPLY_RO.len() <= 100);
        assert_eq!(
            words::UNENDED_RO,
            "A newer Hideout may still be writing this reply."
        );
        assert!(words::UNENDED_RO.len() <= 100 && !words::UNENDED_RO.contains("Retry"));
        assert_eq!(words::REFUSE_COPY.len(), 52);
        assert!(!words::REFUSE_COPY.contains("Saved by"));
        // A copy press that is refused with words for a conversation page says "newer Hideout".
        let line = words::copy_unavailable_ro("hello", true);
        assert!(line.ends_with("If this stays, update Hideout."));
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
        let rows = owed_rows(std::slice::from_ref(&o), &[]);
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
