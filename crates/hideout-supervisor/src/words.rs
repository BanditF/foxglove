// SPDX-License-Identifier: MIT
//! Every string the supervisor puts in front of a person (docs/hideout-supervisor-ux.md,
//! "Wording"). Plain words only: no state ids, error ids, exit codes, pids, hashes or Job Object
//! words ("Never shown"); those go to the log and Copy diagnostics.

use crate::contain::Open;
use crate::instances::Left;

/// The stopped card's title, the Modules row and the panel header for `crash-stopped`.
pub const STOPPED: &str = "Stopped after 5 crashes";
/// The crash bar's second line.
pub const PLACE_KEPT: &str = "Your place on this page is kept.";
pub const OPEN_LOG: &str = "Open log";
pub const START_AGAIN: &str = "Start again";
pub const START_DEFAULTS: &str = "Start with default settings";
pub const COPY_DIAGNOSTICS: &str = "Copy diagnostics";
pub const TRY_AGAIN: &str = "Try again";
/// The rollback note's dismiss button.
pub const OK: &str = "OK";
/// `module.<id>.reason` after a launch failure (the card's title already says "Couldn't start").
pub const DIDNT_START: &str = "It didn't start. Open log to see why.";
/// `module.<id>.reason` when the app's own source no longer lists the installed version
/// (§12.5).
pub const NOT_LISTED: &str = "Its source no longer lists this version, so Hideout won't start \
it. If you changed Hideout's sources, undo that and press Try again. Otherwise remove it from \
Hideout on the Apps page.";
/// `module.<id>.reason` when the installed version can't be checked because its source's list
/// isn't loaded (§12.5). Nothing is wrong with the app: it never says to remove it.
pub const NOT_CHECKED: &str = "Hideout couldn't check this version with its source just now, \
so it won't start it. Your app and its data are kept. Make sure this PC is online, choose Quit \
Hideout in the tray menu, open Hideout again, then press Try again.";
/// `module.<id>.reason` when the launch was refused only because the user's OK is missing (the
/// app file is new or moved since it was allowed). Never the crash wording (UX cut 2).
pub const WAITS_FOR_OK: &str = "Waits for your OK";
/// `module.<id>.reason` when the app file is there but Hideout could not read it at the start
/// (another program had it open). Nothing ran and the user's OK is kept. The row's button in
/// that state is [`TRY_AGAIN`]; nothing retries by itself.
pub const CANT_READ_APP_FILE: &str = "Hideout couldn't read its app file. Press Try again.";
/// The row's button for it: opens the permission dialog.
pub const REVIEW_OK: &str = "Review\u{2026}";

/// A button's label as a sentence names it ("Press Review to give it."): without the trailing
/// ellipsis the button itself wears.
pub fn named(button: &str) -> &str {
    let b = button.trim_end();
    b.strip_suffix('\u{2026}')
        .or_else(|| b.strip_suffix("..."))
        .unwrap_or(b)
        .trim_end()
}
/// The ladder's second step line.
pub const DIDNT_HELP: &str = "Starting again didn't help last time.";
/// `install-failed` after a failed pid or exe-hash check at `initialize` (#959).
pub const FILES_DONT_MATCH: &str = "Its files don't match what was installed.";
/// An adopted module whose program isn't there (`module.<id>.failed` is `missing`): the row's
/// state words, the page's reason and `module.<id>.reason`. Module-agnostic.
pub fn not_installed(module: &str, path: &str) -> String {
    format!("{module} isn't installed on this PC \u{2014} it was registered from {path}")
}

/// An adopted module that says another version than it was registered as (`trust.mismatch`,
/// `module.<id>.failed` is `version`): one sentence, with what to do.
pub fn version_differs(module: &str, said: Option<&str>, registered: &str) -> String {
    match said {
        Some(v) => format!(
            "{module} is version {v} but was registered as {registered} \u{2014} register it again"
        ),
        None => format!(
            "{module} is a different version than the {registered} it was registered as \u{2014} register it again"
        ),
    }
}

/// A Modules row's `install-failed` from launching: the row already has the name (#1029).
pub const COULDNT_START: &str = "Couldn't start";
/// A Modules row's buttons (#1029): Open is the secondary one on every row.
pub const OPEN: &str = "Open";
pub const TURN_ON: &str = "Turn on";
pub const UPDATE_HIDEOUT: &str = "Update Hideout";
/// What an Update Hideout press says when no `hideout-v*` release exists (gap 6): nothing opens.
pub const UPDATE_NO_RELEASE: &str = hideout_contract::release::NO_RELEASE_LINE;
/// An app Hideout holds whose file next to Hideout now differs from the registered one (the Apps
/// row's state words, the Found card's line). Not a store update: never borrows those words.
pub const CHANGED_SINCE_ADDED: &str = "Changed since you added it";
/// The button for [`CHANGED_SINCE_ADDED`]: registers the changed file again.
pub const UPDATE_IN_HIDEOUT: &str = "Update in Hideout";
/// The row of a changed app that is off: it stays an Off row, and Update in Hideout replaces
/// Turn on (Turn on would only end in a refusal).
pub fn off_changed() -> String {
    format!("Off \u{b7} {}", CHANGED_SINCE_ADDED.to_lowercase())
}

/// The row of an app that runs, whose file next to Hideout changed (gap 7): Update in Hideout
/// is offered once it is off, so the one button is Turn off.
pub const CHANGED_TURN_OFF_FIRST: &str = "Changed since you added it. Turn it off, then update.";
/// The same when the file is an older version than Hideout holds.
pub const OLDER_TURN_OFF_FIRST: &str = "Older file found. Turn it off, then go back.";
/// The row of an app that is off, whose file is an older version than Hideout holds.
pub fn off_older() -> String {
    "Off \u{b7} older file found".to_string()
}
/// Under the row of a dev-folder app whose own file differs from Hideout's copy; `button` is
/// the row's button ([`UPDATE_IN_HIDEOUT`], or [`go_back`] for an older version).
pub fn app_file_changed(button: &str) -> String {
    format!("Its app file changed. Press {button} to use it.")
}

/// The stopped row of an app whose file is older than the one Hideout holds.
pub const OLDER_FILE_FOUND: &str = "Older file found";
/// The row while a Turn off pressed for an update hasn't finished.
pub const TURNING_OFF: &str = "Turning off\u{2026}";

/// The row of an app that runs, whose file changed under "Keep my OK": Sensitive items and the
/// keyboard wait for the OK again (#1465). The button is Review….
pub const ON_CHANGED_KEPT: &str = "On \u{b7} changed since you allowed it";

/// A version its publisher withdrew (state `revoked`, §7.8 v1.9, docs/hideout-revoked-ux.md).
/// The short name, for tooltips and the tray tile.
pub const WITHDRAWN: &str = "Withdrawn";
/// The withdrawn card's reason line and `module.<id>.reason` (no "for safety": Hideout doesn't
/// know why).
pub const WITHDRAWN_LINE: &str = "Its publisher withdrew this version, so Hideout stopped it.";
/// The label before the publisher's own words on the card (and nowhere else).
pub const PUBLISHERS_NOTE: &str = "Publisher's note:";
pub const CHECK_FOR_UPDATES: &str = "Check for updates";
/// The button while the check runs (disabled).
pub const CHECKING: &str = "Checking\u{2026}";
pub const NOTHING_NEWER: &str = "No new version yet. Checked just now.";
pub const COULDNT_CHECK: &str = "Couldn't check. Try again later.";
/// The tray tile's two lines.
pub const TILE_WITHDRAWN: (&str, &str) = ("Version withdrawn", "by its publisher");
/// The tab's state words (the strip's tooltip: "Art, withdrawn by its publisher").
pub const WITHDRAWN_TAB: &str = "Withdrawn by its publisher";
/// The longest publisher's note drawn on the card, in characters (decision 1, 11/10).
pub const NOTE_MAX: usize = 160;

/// The safe-mode banner on the Apps page (§7.10, UX plan "Safe mode and finding the
/// culprit"): title, line, main button, second action.
pub const SAFE_MODE: &str = "Safe mode";
pub const SAFE_MODE_LINE: &str = "Hideout closed 3 times in 5 minutes, so no apps were started.";
/// The line when the flag was set by hand (`safe_mode = true` in hideout.toml), not by the
/// closes: it doesn't claim a cause (#1033).
pub const SAFE_MODE_LINE_SET: &str = "Safe mode is on, so no apps were started.";
pub const START_NORMALLY: &str = "Start normally";
pub const FIND_CULPRIT: &str = "Find the app that breaks Hideout";
/// The tooltip of a step that isn't built yet (bisect).
pub const COMES_LATER: &str = "Comes in a later Hideout.";
/// The banner's line: the closes' cause only when they turned safe mode on.
pub fn safe_mode_line(by_closes: bool) -> &'static str {
    if by_closes {
        SAFE_MODE_LINE
    } else {
        SAFE_MODE_LINE_SET
    }
}

/// The tray tooltip in safe mode.
pub const SAFE_MODE_TIP: &str = "Hideout \u{b7} safe mode";

// ---- An app safe mode holds back (#1517) -------------------------------------------------------
// `module.<id>.held` is true: Start again, Start with default settings, Try again and Go back
// would start nothing, so they are hidden and one line says why. The `_SEARCH` form is for a
// search whose bar offers Stop finding. The noun is "app".

/// The line for a hidden start button.
pub const HELD_START: &str = "Safe mode is on, so it won't start. To start it, first press \
Start normally on the Apps page.";
pub const HELD_START_SEARCH: &str = "Safe mode is on, so it won't start. To start it, first \
press Stop finding, then Start normally on the Apps page.";
/// The line where only Go back was hidden.
pub const HELD_BACK: &str = "Safe mode is on, so Hideout can't go back yet. First press Start \
normally on the Apps page.";
pub const HELD_BACK_SEARCH: &str = "Safe mode is on, so Hideout can't go back yet. First press \
Stop finding, then Start normally on the Apps page.";

/// [`HELD_START`] or [`HELD_START_SEARCH`].
pub fn held_start(search: bool) -> &'static str {
    if search {
        HELD_START_SEARCH
    } else {
        HELD_START
    }
}

/// [`HELD_BACK`] or [`HELD_BACK_SEARCH`].
pub fn held_back(search: bool) -> &'static str {
    if search {
        HELD_BACK_SEARCH
    } else {
        HELD_BACK
    }
}

/// [`stopped_to_apply_row`] for a held app: without "Start it again.".
pub fn stopped_to_apply_row_held() -> String {
    "Stopped \u{b7} Couldn't restart to apply your change.".into()
}

/// [`stopped_unsaved_row`] for a held app: without "Start it again to try again.".
pub fn stopped_unsaved_row_held() -> String {
    "Stopped \u{b7} Your change couldn't be saved.".into()
}

/// [`CANT_READ_APP_FILE`] for a held app: without "Press Try again.".
pub const CANT_READ_APP_FILE_HELD: &str = "Hideout couldn't read its app file.";

/// The Done card after a held app was turned on.
pub fn held_turned_on(app: &str, search: bool) -> String {
    let leave = if search {
        "Stop finding, then Start normally"
    } else {
        START_NORMALLY
    };
    format!(
        "{app} is turned on. It won't start while safe mode is on. To leave safe mode, press \
         {leave}."
    )
}

/// The Done card for a held app that is stopped.
pub fn held_stopped(app: &str, search: bool) -> String {
    format!("{app} stopped. {}", held_start(search))
}

/// The permission dialog's line while a held app also runs on its own: Allow leaves it open.
pub fn held_copy_open(app: &str) -> String {
    format!(
        "{app} is open on its own right now. Safe mode is on, so Hideout won't close it or start \
         it here. Close it yourself before you press Start normally."
    )
}

/// The tray's status line and tooltip for a stopped app that is held (a status, not a refusal:
/// the menu offers the way out).
pub fn held_tray_line(app: &str) -> String {
    format!("{app} stopped \u{b7} Safe mode is on")
}

/// The tray item that gives an app back to run on its own (#1705).
pub fn on_its_own_label(app: &str) -> String {
    format!("Run {app} on its own")
}

/// The notification once the app runs on its own again.
pub fn on_its_own_done(app: &str) -> String {
    format!("{app} now runs on its own. To bring it back into Hideout, turn it on in Apps.")
}

/// A copy was open on its own already: the app is turned off in Hideout and nothing started.
pub fn on_its_own_already(app: &str) -> String {
    format!(
        "{app} already runs on its own. Hideout won't start it again until you turn it on in Apps."
    )
}

/// The off couldn't be saved, so nothing was stopped.
pub fn on_its_own_not_saved(app: &str) -> String {
    format!(
        "{app} is still running inside Hideout. Its setting couldn't be saved. Try again in a \
         moment."
    )
}

/// The app inside Hideout didn't close in time, so no copy was started beside it.
pub fn on_its_own_not_closed(app: &str) -> String {
    format!(
        "{app} didn't close inside Hideout. Quit Hideout from its tray, then start {app} from \
         the Start menu."
    )
}

/// The app is off in Hideout, but its program didn't start.
pub fn on_its_own_not_started(app: &str) -> String {
    format!(
        "{app} is off in Hideout but couldn't start on its own. Start {app} from the Start menu."
    )
}

/// The tray tile's two lines for a held app.
pub const TILE_HELD: (&str, &str) = ("Not running", "Safe mode is on");

/// The tab's state words for a held app that never got to show its page: nothing is under
/// way, so not "Starting".
pub const TAB_HELD: &str = "Not running";

/// A Modules row's accessible name: "<Module>, <state>" with the state's first letter
/// lowered ("Art, stopped after 5 crashes", the red mark's words).
pub fn row_label(module: &str, state: &str) -> String {
    let mut c = state.chars();
    let state = match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    };
    format!("{module}, {state}")
}

/// The crash retry line: "Restarting in <n> s, try <t> of 5", or "Restarting, try <t> of 5" once
/// the countdown is at 0. `k` is the crashes so far, so the run that follows is try k + 1 (the
/// first start was try 1). The app stops at the fifth crash, so the line reads "try 2 of 5" to
/// "try 5 of 5" and the next thing after "try 5 of 5" failing is "Stopped after 5 crashes".
pub fn restarting_try(secs: u64, k: usize) -> String {
    let t = k + 1;
    match secs.min(60) {
        0 => format!("Restarting, try {t} of 5"),
        n => format!("Restarting in {n} s, try {t} of 5"),
    }
}

/// The crash bar while `restarting`: (first line, second line). `secs` is the backoff step's
/// remaining seconds (never past 60; 0 reads "Restarting, try t of 5"), `k` the crashes in the current
/// ten-minute window.
pub fn crash_bar(module: &str, secs: u64, k: usize) -> (String, String) {
    (
        format!(
            "{module} stopped unexpectedly. {}.",
            restarting_try(secs, k)
        ),
        PLACE_KEPT.into(),
    )
}

/// The Modules page row and the tab tooltip while a planned exit restarts the module (a GPU
/// reset, an update install): no crash happened, so no count (#1159).
pub const RESTARTING_PLANNED: &str = "Restarting\u{2026}";

/// The Modules page row and the tab tooltip while `restarting` after a crash.
pub fn restarting_row(secs: u64, k: usize) -> String {
    restarting_try(secs, k)
}

/// What a screen reader says once per crash (the crash bar's polite live region). The countdown
/// is never announced.
pub fn crash_announcement(module: &str) -> String {
    format!("{module} stopped unexpectedly, restarting")
}

/// The red mark's accessible name for a stopped module.
pub fn stopped_mark(module: &str) -> String {
    format!("{module}, stopped after 5 crashes")
}

/// "Turn off <Module>": the ladder's last step.
pub fn turn_off(module: &str) -> String {
    format!("Turn off {module}")
}

/// "Open <Module>": the notification's second button.
pub fn open_module(module: &str) -> String {
    format!("Open {module}")
}

/// `install-failed` when the failure came from launching (the fact `module.<id>.failed` is
/// `launch`): the tab, the Modules row and the header.
pub fn couldnt_start_title(module: &str) -> String {
    format!("Couldn't start {module}")
}

/// The stopped card's body line.
pub fn stopped_body(module: &str) -> String {
    format!("{module} crashed 5 times in 10 minutes.")
}

/// The ladder's third step line.
pub fn worked_before(module: &str, version: &str) -> String {
    format!("{module} {version} worked before.")
}

/// The line where Go back isn't offered: the app's own source no longer lists the kept
/// version (`module.<id>.unlisted`).
pub fn cant_go_back(version: &str) -> String {
    format!("{version} can't be used again: its source no longer lists it.")
}

/// [`cant_go_back`] where no Go back was pressed on a card (the search's, refused): the
/// `module.<id>.reason` of the "Couldn't start" card, with its next step.
pub fn cant_go_back_try(version: &str) -> String {
    format!(
        "{version} can't be used again: its source no longer lists it. Press Try again to \
         start the version you have."
    )
}

/// The line where Go back isn't offered yet because the source's list isn't loaded
/// (`module.<id>.unchecked`), on the stopped, needs-hub and quarantined cards.
pub fn cant_check_back(version: &str) -> String {
    format!(
        "Hideout couldn't check {version} with its source just now, so Go back isn't offered \
         yet. It shows here once that check succeeds."
    )
}

/// [`cant_check_back`] on the withdrawn card, which has Check for updates.
pub fn cant_check_back_withdrawn(version: &str) -> String {
    format!(
        "Hideout couldn't check {version} with its source just now, so Go back isn't offered \
         yet. Press Check for updates to check again."
    )
}

/// [`cant_go_back_try`] when the source's list isn't loaded.
pub fn cant_check_back_try(version: &str) -> String {
    format!(
        "Hideout couldn't check {version} with its source just now, so it didn't go back. \
         Press Try again to start the version you have."
    )
}

/// "Go back to <previous>".
pub fn go_back(version: &str) -> String {
    format!("Go back to {version}")
}

/// The tray menu lines for a stopped module: (status, action).
pub fn tray_lines(module: &str) -> (String, String) {
    (
        format!("{module} stopped"),
        format!("Open {module} to start it again"),
    )
}

/// The notification for a stopped module (once per module per sign-in): title, body, buttons.
pub fn stopped_notification(module: &str) -> (String, String, Vec<String>) {
    (
        format!("{module} stopped"),
        "It crashed 5 times in 10 minutes.".into(),
        vec![START_AGAIN.into(), open_module(module)],
    )
}

/// The automatic rollback note and notification: (title, body). `old` is the version it went
/// back to, `new` the one that crashed.
pub fn rollback(module: &str, old: &str, new: &str) -> (String, String) {
    (
        format!("Went back to {module} {old}"),
        format!("{new} crashed 5 times after the update."),
    )
}

/// `install-failed` from the launch check: (title, body, buttons).
pub fn couldnt_start(module: &str) -> (String, String, Vec<String>) {
    (
        couldnt_start_title(module),
        FILES_DONT_MATCH.into(),
        vec![TRY_AGAIN.into(), OPEN_LOG.into()],
    )
}

/// The withdrawn card's title: "<Module> <version> was withdrawn" (the version is in it: only
/// that version is).
pub fn withdrawn_title(module: &str, version: &str) -> String {
    format!("{module} {version} was withdrawn")
}

/// The Modules row's state words: "Withdrawn · 0.5.0".
pub fn withdrawn_row(version: &str) -> String {
    format!("{WITHDRAWN} \u{b7} {version}")
}

/// A withdrawn module after Turn off: "Off · 0.5.0 was withdrawn" (row and Off card).
pub fn off_withdrawn(version: &str) -> String {
    format!("Off \u{b7} {version} was withdrawn")
}

/// The red mark's tooltip and accessible name: "Art, withdrawn by its publisher".
pub fn withdrawn_mark(module: &str) -> String {
    row_label(module, WITHDRAWN_TAB)
}

/// The card's status line while Check for updates runs.
pub fn checking_source(module: &str) -> String {
    format!("Checking {module}'s source\u{2026}")
}

/// The one polite announcement when the state arrives with the page on screen. The note is
/// never in it.
pub fn withdrawn_announcement(module: &str, version: &str) -> String {
    format!("{module} {version} was withdrawn by its publisher and stopped")
}

/// The tray menu lines for a withdrawn module: (status, action).
pub fn withdrawn_tray_lines(module: &str) -> (String, String) {
    (
        format!("{module} was withdrawn"),
        format!("Open {module} to check for updates"),
    )
}

/// The notification, once per withdrawn version: title, body, buttons. The publisher's note is
/// never in it (outside the window, no label, no cap).
pub fn withdrawn_notification(module: &str, version: &str) -> (String, String, Vec<String>) {
    (
        withdrawn_title(module, version),
        "Its publisher withdrew it, so Hideout stopped it.".into(),
        vec![CHECK_FOR_UPDATES.into(), open_module(module)],
    )
}

/// Characters dropped from a publisher's note: C0 and C1 controls, bidi marks, overrides and
/// isolates, zero-width characters and other invisible format characters. Whitespace (tabs,
/// newlines) is not dropped here: [`clean_note`] folds it to one space.
pub fn hidden_char(c: char) -> bool {
    if c.is_whitespace() {
        return false;
    }
    matches!(c as u32,
        0x00..=0x1F | 0x7F..=0x9F // C0, DEL, C1
        | 0x00AD // soft hyphen
        | 0x061C // Arabic letter mark
        | 0x180E // Mongolian vowel separator
        | 0x200B..=0x200F // zero-width space and joiners, LRM, RLM
        | 0x202A..=0x202E // bidi embeddings and overrides
        | 0x2060..=0x2064 // word joiner, invisible operators
        | 0x2066..=0x206F // bidi isolates, deprecated format characters
        | 0xFEFF // zero-width no-break space
        | 0xFFF9..=0xFFFB // interlinear annotation
        | 0xE0000..=0xE007F) // tags
}

/// The publisher's note as the card draws it (decision 1, 11/10): plain text, control and
/// format characters dropped, every run of whitespace one space, the ends trimmed, and at most
/// [`NOTE_MAX`] characters, cut on a whole character with "…". Empty: the card leaves the note
/// lines out.
pub fn clean_note(raw: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in raw.chars().filter(|c| !hidden_char(*c)) {
        if c.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
    }
    if out.chars().count() <= NOTE_MAX {
        return out;
    }
    let mut cut: String = out.chars().take(NOTE_MAX - 1).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('\u{2026}');
    cut
}

/// The full note for Copy diagnostics: as written, with control and format characters (and
/// whitespace other than a space) escaped as `\u{202e}`, so the text can't reorder or hide
/// itself.
pub fn escape_note(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if hidden_char(c) || (c.is_whitespace() && c != ' ') {
                format!("\\u{{{:x}}}", c as u32)
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// Which step of the recovery ladder the stopped card offers (UX plan, one action per step).
/// Published as the fact `module.<id>.recovery`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recovery {
    StartAgain,
    Defaults,
    GoBack,
    /// No previous version to go back to: Copy diagnostics and Turn off <Module>.
    Last,
}

impl Recovery {
    /// The step for the `stops`-th crash stop this sign-in (1-based). Without a previous version
    /// the third stop goes to the last step (step 3 is hidden).
    pub fn for_stops(stops: u32, has_previous: bool) -> Recovery {
        match stops {
            0 | 1 => Recovery::StartAgain,
            2 => Recovery::Defaults,
            _ if has_previous => Recovery::GoBack,
            _ => Recovery::Last,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Recovery::StartAgain => "start-again",
            Recovery::Defaults => "defaults",
            Recovery::GoBack => "go-back",
            Recovery::Last => "last",
        }
    }

    /// The step a `module.<id>.recovery` value names; anything else is the first step.
    pub fn from_id(id: Option<&str>) -> Recovery {
        match id {
            Some("defaults") => Recovery::Defaults,
            Some("go-back") => Recovery::GoBack,
            Some("last") => Recovery::Last,
            _ => Recovery::StartAgain,
        }
    }

    /// The card's main button for this step. `previous` is the version to go back to; a
    /// `go-back` without one reads like the last step.
    pub fn button(self, module: &str, previous: Option<&str>) -> String {
        match (self, previous) {
            (Recovery::StartAgain, _) => START_AGAIN.into(),
            (Recovery::Defaults, _) => START_DEFAULTS.into(),
            (Recovery::GoBack, Some(v)) => go_back(v),
            (Recovery::GoBack, None) | (Recovery::Last, _) => turn_off(module),
        }
    }

    /// The line under the card's body for this step, if any.
    pub fn line(self, module: &str, previous: Option<&str>) -> Option<String> {
        match (self, previous) {
            (Recovery::Defaults, _) => Some(DIDNT_HELP.into()),
            (Recovery::GoBack, Some(v)) => Some(worked_before(module, v)),
            _ => None,
        }
    }
}

/// `waiting` (§7.8): the UI name, its way out and the reason line, naming the root once.
pub fn waiting_for(root: &str) -> String {
    format!("Waiting for {root}")
}
pub fn go_to(root: &str) -> String {
    format!("Go to {root}")
}
pub fn waiting_reason(root: &str) -> String {
    format!("{root} is not running.")
}

/// `module.<id>.reason` when sandboxing is on and the module can't run in one (§7.7).
pub const NO_SANDBOX: &str = "It can't run in a sandbox, and Hideout is set to sandbox apps.";

/// `needs-hub` (§7.8).
pub const NEEDS_HUB: &str = "Needs a newer Hideout";

/// `quarantined` (§5.5): the UI name and `module.<id>.reason`.
pub fn quarantined_title(module: &str) -> String {
    format!("{module}'s page couldn't be shown")
}
pub const QUARANTINED_LINE: &str = "Hideout stopped twice while drawing it.";

/// The hot swap's states (§7.6, §7.8).
pub const UPDATING: &str = "Updating\u{2026}";
pub const UPDATE_READY: &str = "Update ready";
pub const UPDATE_WAITING: &str = "Update waiting for you";
pub const FORCE: &str = "Force";
pub const NOT_NOW: &str = "Not now";
pub const REVIEW: &str = "Review";
/// `module.<id>.reason` for `update-busy`; `reason` is the module's own drain reason ("a flash
/// running").
pub fn update_busy(reason: &str) -> String {
    format!(
        "Waits until you finish {}",
        reason.trim().trim_end_matches('.')
    )
}
/// `module.<id>.reason` for `update-waiting`: the first new permission in plain words (a
/// [`hideout_contract::permission::Permission::describe`] line, "see every key you press"),
/// and whether more come with it. `None`: no plain words for it.
pub fn update_asks(first: Option<&str>, more: bool) -> String {
    match (first, more) {
        (Some(p), false) => format!("The new version wants to {p}."),
        (Some(p), true) => format!("The new version wants to {p}, and more."),
        (None, _) => "The new version asks for more permissions.".into(),
    }
}

/// "Never shown" (UX plan): none of these may reach a drawn string.
pub const NEVER_SHOWN: &[&str] = &[
    "crash-stopped",
    "revoked",
    "trust.",
    "lease",
    "catalog",
    "seq",
    "signature",
    "install-failed",
    "rpc.",
    "frame-too-large",
    "exit code",
    "pid",
    "hash",
    "Job Object",
    "AppContainer",
    "initialize",
    "backoff",
];

/// Every string this file makes, for the "Never shown" tests (here and in the shell).
pub fn every_string() -> Vec<String> {
    let (a, b) = crash_bar("Art", 4, 2);
    let (t, m) = tray_lines("Art");
    let (nt, nb, na) = stopped_notification("Art");
    let (rt, rb) = rollback("Art", "0.4.2", "0.5.0");
    let (ct, cb, ca) = couldnt_start("Art");
    let (wt, wm) = withdrawn_tray_lines("Art");
    let (wnt, wnb, wna) = withdrawn_notification("Art", "0.5.0");
    let mut v = vec![
        withdrawn_title("Art", "0.5.0"),
        withdrawn_row("0.5.0"),
        off_withdrawn("0.5.0"),
        withdrawn_mark("Art"),
        off_older(),
        off_changed(),
        checking_source("Art"),
        withdrawn_announcement("Art", "0.5.0"),
        wt,
        wm,
        wnt,
        wnb,
        a,
        b,
        restarting_row(4, 2),
        stopped_body("Art"),
        worked_before("Art", "0.4.2"),
        go_back("0.4.2"),
        cant_go_back("0.4.2"),
        cant_go_back_try("0.4.2"),
        cant_check_back("0.4.2"),
        cant_check_back_withdrawn("0.4.2"),
        cant_check_back_try("0.4.2"),
        crash_bar("Art", 0, 4).0,
        restarting_row(0, 4),
        crash_announcement("Art"),
        stopped_mark("Art"),
        turn_off("Art"),
        open_module("Art"),
        couldnt_start_title("Art"),
        not_installed("Art", "C:/Apps/Art/art.exe"),
        version_differs("Art", Some("0.5.0"), "0.4.0"),
        version_differs("Art", None, "0.4.0"),
        t,
        m,
        nt,
        nb,
        rt,
        rb,
        ct,
        cb,
    ];
    v.extend(na);
    v.extend(ca);
    v.extend(wna);
    v.extend([
        waiting_for("Link"),
        go_to("Link"),
        waiting_reason("Link"),
        quarantined_title("Art"),
        update_busy("a flash running"),
        update_asks(Some("see every key you press"), false),
        update_asks(Some("see every key you press"), true),
        update_asks(None, false),
    ]);
    // The consent lines for fact permissions reach this surface through `update_asks`.
    v.extend(
        hideout_contract::permission::fact_lines()
            .iter()
            .map(|l| update_asks(Some(l), false)),
    );
    for s in [
        NEEDS_HUB,
        NO_SANDBOX,
        QUARANTINED_LINE,
        UPDATING,
        UPDATE_READY,
        UPDATE_WAITING,
        FORCE,
        NOT_NOW,
        REVIEW,
    ] {
        v.push(s.into());
    }
    for r in [
        Recovery::StartAgain,
        Recovery::Defaults,
        Recovery::GoBack,
        Recovery::Last,
    ] {
        for prev in [Some("0.4.2"), None] {
            v.push(r.button("Art", prev));
            v.extend(r.line("Art", prev));
        }
    }
    for s in [
        STOPPED,
        PLACE_KEPT,
        OPEN_LOG,
        START_AGAIN,
        START_DEFAULTS,
        COPY_DIAGNOSTICS,
        TRY_AGAIN,
        DIDNT_HELP,
        OK,
        DIDNT_START,
        NOT_LISTED,
        NOT_CHECKED,
        WAITS_FOR_OK,
        CANT_READ_APP_FILE,
        REVIEW_OK,
        COULDNT_START,
        OPEN,
        TURN_ON,
        UPDATE_HIDEOUT,
        UPDATE_NO_RELEASE,
        CHANGED_TURN_OFF_FIRST,
        OLDER_TURN_OFF_FIRST,
        OLDER_FILE_FOUND,
        TURNING_OFF,
        SAFE_MODE,
        SAFE_MODE_LINE,
        SAFE_MODE_LINE_SET,
        START_NORMALLY,
        FIND_CULPRIT,
        COMES_LATER,
        SAFE_MODE_TIP,
        WITHDRAWN,
        WITHDRAWN_LINE,
        PUBLISHERS_NOTE,
        CHECK_FOR_UPDATES,
        CHECKING,
        NOTHING_NEWER,
        COULDNT_CHECK,
        TILE_WITHDRAWN.0,
        TILE_WITHDRAWN.1,
        WITHDRAWN_TAB,
    ] {
        v.push(s.into());
    }
    // Rebuilds of an app in a dev folder (the folder lines need a path, which the rule below
    // keeps out of drawn text; their path-free reasons are here).
    v.extend([
        rebuilt_row("20:41"),
        rebuilt_said("Art"),
        restarted_row(Some("20:41")),
        restarted_row(None),
        restarted_said("Art"),
        app_file_changed(UPDATE_IN_HIDEOUT),
        app_file_changed(&go_back("1.0")),
        COULDNT_RESTART_TO_APPLY.into(),
        stopped_to_apply_row(),
        stopped_to_apply_said("Art"),
        turned_off_restarts("Art"),
        turned_off_unreached("Art"),
        turned_off_still_can("Art"),
        turned_off_still_devices("Art"),
        turned_off_keeps_read(Some("Art")),
        turned_off_keeps_read(None),
        turned_off_live_stream(false, Some("Art")),
        turned_off_live_stream(true, Some("Art")),
        PIPE_LIVE_STREAM.into(),
        NOT_SAVED_STOPPED.into(),
        NOT_SAVED.into(),
        STOPPED_OFF_UNSAVED.into(),
        off_unsaved_line(OffUnsaved::Busy, r"C:\Hideout"),
        off_unsaved_line(OffUnsaved::Unsaved, r"C:\Hideout"),
        START_AGAIN_BUSY.into(),
        TURN_ON_BUSY.into(),
        not_saved_keeps_read(Some("Art")),
        not_saved_keeps_read(None),
        not_saved_live_stream(false, Some("Art")),
        not_saved_live_stream(true, Some("Art")),
        PIPE_SECRETS_LATER.into(),
        PIPE_SECRETS_WITH_UPDATE.into(),
        PIPE_ACCESS_LATER.into(),
        allowed_access_later(Some("Art")),
        allowed_access_later(None),
        allowed_access_restarting(Some("Art")),
        allowed_access_restarting(None),
        allowed_secrets_later(Some("Art")),
        allowed_secrets_later(None),
        allowed_secrets_with_update(Some("Art")),
        allowed_secrets_with_update(None),
        permissions_unread(Some("Art")),
        permissions_unread(None),
        STOPPED_UNSAVED.into(),
        stopped_unsaved_row(),
        stopped_unsaved_said("Art"),
        DEV_CHIP_SAID.into(),
        NEW_BUILD_HELD_FOR_GAME.into(),
        NEW_BUILD_READY.into(),
        REBUILD_STARTS_IT.into(),
        restart_with_new_build("Art"),
        build_unfinished_running("Art"),
        build_unfinished_stopped("Art"),
        build_unreadable("Art"),
        build_needs_ok("Art"),
        build_asks_for_more("Art", 1),
        build_asks_for_more("Art", 3),
        waiting_for_ok("Art", 1),
        waiting_for_ok("Art", 3),
        RUNS_WITH_WHAT_YOU_ALLOWED.into(),
        not_carried(NotCarried::DevModeOff, ""),
        not_carried(NotCarried::AllowedFromCommandLine, ""),
        not_carried(NotCarried::OutsideDevFolders, ""),
    ]);
    for why in [Open::Own, Open::Devices, Open::Unchecked, Open::Earlier] {
        v.push(pipe_not_limited_listed(why, "net, files"));
        v.push(pipe_not_limited_allowed(why, "net, files"));
        v.push(pipe_not_limited_turned_off(why, "net, files"));
    }
    // A copy from before a Hideout restart (#1534).
    for why in [Left::Unchecked, Left::Unidentified, Left::NotEnded] {
        v.extend([earlier_row(why), earlier_said(why, "Art")]);
    }
    v.extend([
        EARLIER_OFF_ROW.into(),
        CHECKING_EARLIER.into(),
        relaunched_row(Some("20:41")),
        relaunched_row(None),
        relaunched_said("Art"),
        turned_off_unchecked("Art"),
        turned_off_earlier("Art"),
    ]);
    for w in [
        NewBuild::Kept,
        NewBuild::AsksMore(1),
        NewBuild::AsksMore(2),
        NewBuild::KeptWaiting(1),
        NewBuild::KeptWaiting(2),
        NewBuild::Unfinished,
        NewBuild::Unreadable,
        NewBuild::HeldForOk,
        NewBuild::StoppedAfterCrashes,
    ] {
        v.push(new_build_line("19 Nov 2026, 20:41", w));
    }
    // An app safe mode holds back (#1517).
    v.extend(held_strings("Art"));
    // Finding the module that breaks Hideout (#1033).
    v.extend(crate::bisect::words::every_string());
    v
}

/// Every string for an app safe mode holds back (#1517), for the string tests.
fn held_strings(app: &str) -> Vec<String> {
    let mut v: Vec<String> = vec![
        stopped_to_apply_row_held(),
        stopped_unsaved_row_held(),
        CANT_READ_APP_FILE_HELD.into(),
        held_copy_open(app),
        held_tray_line(app),
        TILE_HELD.0.into(),
        TILE_HELD.1.into(),
        TAB_HELD.into(),
    ];
    for search in [false, true] {
        v.push(held_start(search).into());
        v.push(held_back(search).into());
        v.push(held_turned_on(app, search));
        v.push(held_stopped(app, search));
    }
    v
}

// ---- Rebuilds of an app in a dev folder (UX plan: 0-click rebuild, section 3) ------------------
// The noun is "app". Never "module", "hash", "enrol" or "grant" in these lines.

/// The Dev chip's tooltip and accessible description, for the dev folder `folder`.
pub fn dev_chip_said(folder: &str) -> String {
    format!("Dev build from {folder}. Rebuilds keep what you allowed.")
}

/// The Dev chip's description when the folder is not known.
pub const DEV_CHIP_SAID: &str = "Dev build. Rebuilds keep what you allowed.";

/// The row's state line after a rebuild restart, until the next state change. `at` is the local
/// time of day, "20:41".
pub fn rebuilt_row(at: &str) -> String {
    format!("On \u{b7} Rebuilt and restarted at {at}")
}

/// What a screen reader is told, once per rebuild restart (polite, only while the window is
/// open).
pub fn rebuilt_said(name: &str) -> String {
    format!("{name} rebuilt and restarted")
}

// ---- Restart, on the row of a running app whose rebuilds are kept -----------------------------

/// The row's button.
pub const RESTART: &str = "Restart";

/// The button's accessible name.
pub fn restart_app(name: &str) -> String {
    format!("Restart {name}")
}

/// The row's state line after that restart, until the next state change. `at` as in
/// [`restarted_row`].
pub fn hand_restarted_row(at: Option<&str>) -> String {
    match at.filter(|t| !t.is_empty()) {
        Some(at) => format!("On \u{b7} Restarted at {at}"),
        None => "On \u{b7} Restarted".to_string(),
    }
}

/// What a screen reader is told, once per such restart.
pub fn hand_restarted_said(name: &str) -> String {
    format!("{name} restarted")
}

/// The line under a running app whose Restart did nothing: its program didn't pass the check.
pub fn restart_refused(name: &str) -> String {
    format!("Hideout couldn't restart {name}, so the running copy stays. Build it again, then choose Restart.")
}

/// The same, when the program there now needs the user's OK.
pub fn restart_refused_needs_ok(name: &str) -> String {
    format!("{name}'s program needs your OK, so the running copy stays. Choose Turn off under More actions, then turn it on to review.")
}

/// The same, when dev folders are off or the app's dev folder no longer keeps its rebuilds.
pub fn restart_refused_not_kept(name: &str) -> String {
    format!("Hideout no longer keeps {name}'s rebuilds, so the running copy stays. Turn on Use dev folders and check the app's folder in Settings > Developer.")
}

// ---- A turn-off that changes how a running app is contained (#1451) ----------------------------
// The app is restarted so the change applies now. The noun is "app".

/// The row's state line after a restart that applied a turn-off, until the next state change.
/// `at` is the local time of day, "20:41"; a time that is not known is left out, never shown
/// as "00:00" or as a blank.
pub fn restarted_row(at: Option<&str>) -> String {
    match at.filter(|t| !t.is_empty()) {
        Some(at) => format!("On \u{b7} Restarted at {at} to apply your change"),
        None => "On \u{b7} Restarted to apply your change".to_string(),
    }
}

/// What a screen reader is told, once per such restart (polite, only while the window is open).
pub fn restarted_said(name: &str) -> String {
    format!("{name} restarted to apply your change")
}

/// `module.<id>.reason` when the app could not be started again after a turn-off: it is stopped,
/// never left running as it was.
pub const COULDNT_RESTART_TO_APPLY: &str = "Couldn't restart to apply your change. Start it again.";

/// The row's state line for [`COULDNT_RESTART_TO_APPLY`]; its button is [`START_AGAIN`].
pub fn stopped_to_apply_row() -> String {
    format!("Stopped \u{b7} {COULDNT_RESTART_TO_APPLY}")
}

/// What a screen reader is told, once, when that happens.
pub fn stopped_to_apply_said(name: &str) -> String {
    format!("{name} stopped. Couldn't restart to apply your change.")
}

/// `module.<id>.reason` when the app was stopped because a turn-off could not be saved (no
/// restart was tried): `module.<id>.failed` is "unsaved".
pub const STOPPED_UNSAVED: &str = "Your change couldn't be saved. Start it again to try again.";

/// The row's state line for [`STOPPED_UNSAVED`]; its button is [`START_AGAIN`].
pub fn stopped_unsaved_row() -> String {
    format!("Stopped \u{b7} {STOPPED_UNSAVED}")
}

/// What a screen reader is told, once, when that happens.
pub fn stopped_unsaved_said(name: &str) -> String {
    format!("{name} stopped. Your change couldn't be saved.")
}

/// The Access page's status after a turn-off that restarts the running app.
pub fn turned_off_restarts(name: &str) -> String {
    format!("Turned off. {name} restarts to apply.")
}

/// The control pipe's one line after "turned off; still allowed: n", for a turn-off that
/// changes how the app is contained: it was restarted, it could not be and is stopped, or it
/// was not running.
pub const PIPE_RESTARTED: &str = "restarted to apply";
pub const PIPE_STOPPED: &str =
    "stopped: couldn't restart to apply; start it again from the Apps page";
pub const PIPE_NOT_RUNNING: &str = "not running; applies at the next start";
/// The same place, when the restart has no outcome yet after the pipe's wait.
pub const PIPE_STILL_RESTARTING: &str = "still restarting to apply; check the Apps page";
/// The same place, when nothing here could tell whether the app runs.
pub const PIPE_UNREACHED: &str =
    "couldn't check if the app is running; if it is, choose Turn off in its row's menu on the \
    Apps page, then Turn on";
/// The control pipe's line after a turn-off of saved secrets under a running app (#1534).
pub const PIPE_KEEPS_READ: &str = "the running app keeps what it already read until it stops";
/// The control pipe's line after a grant, when the running app connected before it and so is
/// still refused its saved secrets (#1561).
pub const PIPE_SECRETS_LATER: &str =
    "the running app gets its saved secrets when it starts again: to start it again now, on the \
     Apps page open More actions on its row, choose Turn off, then choose Turn on";
/// [`PIPE_SECRETS_LATER`] when a waiting update restarts the app by itself.
pub const PIPE_SECRETS_WITH_UPDATE: &str =
    "the running app gets its saved secrets when it restarts for its update, or, if you choose \
     Not now on the update, when you turn it off and on again on the Apps page";

/// The control pipe's line for [`allowed_access_later`]'s case (#1570).
pub const PIPE_ACCESS_LATER: &str =
    "the running app gets this when it starts again: to start it again now, on the Apps page \
     open More actions on its row, choose Turn off, then choose Turn on";

/// The line after an Allow in the same case (the Apps page, an app's page).
pub fn allowed_secrets_later(name: Option<&str>) -> String {
    let name = name.unwrap_or("This app");
    format!(
        "Allowed. {name} is running, so it gets its saved secrets when it starts again. To \
         start it again now, on the Apps page open More actions on its row, choose Turn off, \
         then choose Turn on."
    )
}

/// [`allowed_secrets_later`] when a waiting update restarts the app (#1561).
pub fn allowed_secrets_with_update(name: Option<&str>) -> String {
    let name = name.unwrap_or("This app");
    format!("Allowed. {name} gets its saved secrets when it restarts for its update.")
}

/// The line after an Allow of any network or your files while the app runs inside Windows'
/// limits (#1570): the running copy keeps them until it starts again.
pub fn allowed_access_later(name: Option<&str>) -> String {
    let name = name.unwrap_or("This app");
    format!(
        "Allowed. {name} is running, so it gets this when it starts again. To start it again \
         now, on the Apps page open More actions on its row, choose Turn off, then choose Turn on."
    )
}

/// [`allowed_access_later`]'s case while the app's row offers no Turn off because a new copy
/// is starting anyway (an update's swap, a planned restart).
pub fn allowed_access_restarting(name: Option<&str>) -> String {
    let name = name.unwrap_or("This app");
    format!("Allowed. {name} is starting again, so it gets this once it has started.")
}

/// The name a line may use for the app `id` (#1561): the one given, unless it is empty or only
/// the id (the app list falls back to it). A line never shows the id.
pub fn app_name<'a>(id: &str, name: &'a str) -> Option<&'a str> {
    Some(name).filter(|n| !n.trim().is_empty() && *n != id)
}

/// The note when the Allow dialog can't open because the app's permissions can't be read.
pub fn permissions_unread(name: Option<&str>) -> String {
    let whose = name.map_or_else(|| "this app's".into(), |n| format!("{n}'s"));
    format!(
        "Hideout couldn't read {whose} permissions. Try again in a moment. If it keeps \
         happening, choose Quit Hideout in the tray menu, then open Hideout again."
    )
}

/// The control pipe's line after a turn-off of a permission to open or offer a live stream (#1534).
pub const PIPE_LIVE_STREAM: &str =
    "a live stream already coming from an app may stay open until that app stops";
/// The control pipe's line after the error of a turn-off that couldn't be saved, when the
/// running app was stopped for it.
pub const PIPE_STOPPED_UNSAVED: &str =
    "stopped: the change couldn't be saved; it may be on again after a restart; turn it off again";
/// The same, when nothing was stopped.
pub const PIPE_NOT_SAVED: &str =
    "not saved: turned off for now; it may be on again after a restart; turn it off again";

/// A turn-off that holds for now and couldn't be saved (the Access page, an app's page).
pub const NOT_SAVED: &str = "Turned off for now, but the change couldn't be saved. It may be on again after Hideout restarts. Turn it off again.";

/// Why a whole app's Off isn't saved (#1553): the fact `module.<id>.off`, null otherwise. While
/// it is set the app is stopped, and no surface draws or words it as Off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OffUnsaved {
    /// Another writer held the settings file for the whole wait.
    Busy,
    /// Any other failure.
    Unsaved,
    /// Asked for, and still waiting for the settings file: no answer yet.
    Saving,
}

impl OffUnsaved {
    /// The fact's value.
    pub fn id(self) -> &'static str {
        match self {
            OffUnsaved::Busy => "busy",
            OffUnsaved::Unsaved => "unsaved",
            OffUnsaved::Saving => "saving",
        }
    }

    /// A fact's value; one not known here reads as unsaved.
    pub fn from_id(v: &str) -> OffUnsaved {
        [OffUnsaved::Busy, OffUnsaved::Saving]
            .into_iter()
            .find(|why| why.id() == v)
            .unwrap_or(OffUnsaved::Unsaved)
    }

    /// By the error's kind, never its text.
    pub fn of(e: &hideout_registry::Failure) -> OffUnsaved {
        match e {
            hideout_registry::Failure::Io(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                OffUnsaved::Busy
            }
            _ => OffUnsaved::Unsaved,
        }
    }
}

/// The row, the tab and its card for an app whose Off isn't saved.
pub const STOPPED_OFF_UNSAVED: &str = "Stopped, Off not saved";

/// The line under that row, on the tab's card and under the finder's result (#1561). `folder`:
/// Hideout's own folder.
pub fn off_unsaved_line(why: OffUnsaved, folder: &str) -> String {
    off_line(why, folder, "this app")
}

/// [`off_unsaved_line`] under a finder's result that holds more than one app.
pub fn off_unsaved_line_many(why: OffUnsaved, folder: &str) -> String {
    off_line(why, folder, "these apps")
}

fn off_line(why: OffUnsaved, folder: &str, apps: &str) -> String {
    match why {
        OffUnsaved::Saving => "Saving\u{2026}".into(),
        OffUnsaved::Busy => format!("Stopped until Hideout closes. Hideout was busy and couldn't save Off, so {apps} may start again the next time Hideout opens. Choose Turn off in a moment to save it."),
        OffUnsaved::Unsaved => format!("Stopped until Hideout closes. Hideout couldn't save Off, so {apps} may start again the next time Hideout opens. Close any program that has hideout.toml in {folder} open. If that file is set to read-only, clear that setting. Then choose Turn off."),
    }
}

/// Turn on, refused because the settings file was held.
pub const TURN_ON_BUSY: &str =
    "Hideout was busy, so this app wasn't turned on. Turn it on again in a moment.";

/// Start again on that row, refused because the settings file was held.
pub const START_AGAIN_BUSY: &str =
    "Hideout was busy, so this app didn't start. Choose Start again in a moment.";

/// A turn-off that couldn't be saved, and the running app was stopped so it doesn't keep
/// running as it was allowed before.
pub const NOT_SAVED_STOPPED: &str = "Turned off for now, but the change couldn't be saved. The app was stopped. Starting it again may allow it again, so turn it off again first.";

/// The Access page's line for a turn-off when nothing could tell whether the app runs.
pub fn turned_off_unreached(name: &str) -> String {
    format!(
        "Turned off. If {name} is running, choose Turn off in its row's menu on the Apps page, \
         then Turn on, to apply."
    )
}

// ---- A copy from before a Hideout restart (#1534) ----------------------------------------------
// One that was neither taken back nor ended may still run. Nothing starts a second copy beside
// it, and every line says the way out. `module.<id>.failed` is "earlier".

/// The row's state line while Hideout looks for it; Try again is disabled meanwhile.
pub const CHECKING_EARLIER: &str = "Checking for an earlier copy\u{2026}";

/// The way out, whatever the reason: an app may have no window to close, and a name can read as
/// an outside program's.
macro_rules! restart_to_end {
    () => {
        "Restart your PC to end it."
    };
}

fn earlier_body(why: Left) -> String {
    let what = match why {
        Left::NotEnded => "end",
        Left::Unchecked | Left::Unidentified => "check",
    };
    format!("Couldn't {what} an earlier copy. {}", restart_to_end!())
}

/// `module.<id>.reason` and the row's state line for an app that is on and not started because
/// of it; its button is [`TRY_AGAIN`].
pub fn earlier_row(why: Left) -> String {
    format!("Not started \u{b7} {}", earlier_body(why))
}

/// What a screen reader is told, once, when that happens.
pub fn earlier_said(why: Left, name: &str) -> String {
    format!("{name} not started. {}", earlier_body(why))
}

/// The row's state line of such an app that is off.
pub const EARLIER_OFF_ROW: &str = concat!(
    "Off \u{b7} An earlier copy may still be running. ",
    restart_to_end!()
);

/// The row's state line after an app that couldn't be taken back after a Hideout restart was
/// ended and started again, until the next state change. `at` as in [`restarted_row`].
pub fn relaunched_row(at: Option<&str>) -> String {
    match at.filter(|t| !t.is_empty()) {
        Some(at) => format!("On \u{b7} Restarted at {at}: Hideout couldn't reconnect to it"),
        None => "On \u{b7} Restarted: Hideout couldn't reconnect to it".to_string(),
    }
}

/// What a screen reader is told, once per such restart.
pub fn relaunched_said(name: &str) -> String {
    format!("{name} restarted. Hideout couldn't reconnect to it.")
}

/// The status after a turn-off of an item the app does on its own, when Hideout couldn't check
/// whether the running app is limited.
pub fn turned_off_unchecked(name: &str) -> String {
    format!("Turned off. Couldn't check if {name} can still do this on its own. Restart your PC so Hideout can check again.")
}

/// The same, when an earlier copy may run.
pub fn turned_off_earlier(name: &str) -> String {
    format!("Turned off. An earlier copy of {name} may still do this. Restart your PC to end it.")
}

// ---- What a switch does not limit (#1529) -------------------------------------------------------
// An app that runs as an ordinary program does some things on its own, and a contained app with
// a device allowed has them all. The noun is "app".

/// The Access page's status after turning off an item the app can still do on its own.
pub fn turned_off_still_can(name: &str) -> String {
    format!("Turned off. {name} can still do this on its own.")
}

/// The same, for a device while another device permission is allowed.
pub fn turned_off_still_devices(name: &str) -> String {
    format!("Turned off. {name} can still do this while any device permission is allowed: Windows treats them as one.")
}

/// The status after turning off saved secrets while the app runs (#1534): no further read is
/// answered, and what it read before stays with it.
pub fn turned_off_keeps_read(name: Option<&str>) -> String {
    format!("Turned off. {}", still_has_read(name))
}

/// [`turned_off_keeps_read`] for a turn-off that couldn't be saved (#1561).
pub fn not_saved_keeps_read(name: Option<&str>) -> String {
    format!("{NOT_SAVED} {}", still_has_read(name))
}

fn still_has_read(name: Option<&str>) -> String {
    let name = name.unwrap_or("The app");
    format!("{name} keeps anything it already read until it stops.")
}

/// The status after turning off a permission to open or offer a live stream (#1534). A provider
/// older than contract 1.24 is not told to end one, so it may stay open. `keeps_read`:
/// [`turned_off_keeps_read`] applies too, and its line names the app.
pub fn turned_off_live_stream(keeps_read: bool, name: Option<&str>) -> String {
    let first = if keeps_read {
        turned_off_keeps_read(name)
    } else {
        "Turned off.".into()
    };
    format!("{first} {LIVE_STREAM_MAY_STAY}")
}

/// [`NOT_SAVED`] after a turn-off of a permission to open or offer a live stream (#1534).
/// `keeps_read`: [`not_saved_keeps_read`] applies too, and its line names the app.
pub fn not_saved_live_stream(keeps_read: bool, name: Option<&str>) -> String {
    let first = if keeps_read {
        not_saved_keeps_read(name)
    } else {
        NOT_SAVED.into()
    };
    format!("{first} {LIVE_STREAM_MAY_STAY}")
}

const LIVE_STREAM_MAY_STAY: &str =
    "A live stream already coming from an app may stay open until that app stops.";

/// The control pipe's closing line of a permission list: the raw `items`, comma-separated, that
/// are open for the reason `why`.
pub fn pipe_not_limited_listed(why: Open, items: &str) -> String {
    match why {
        Open::Own => format!("not limited by Hideout (the app can do these on its own): {items}"),
        Open::Devices => format!(
            "not limited while any device permission is allowed (Windows treats them as one): {items}"
        ),
        Open::Unchecked => format!(
            "couldn't check whether these are limited: {items}; restart the PC so Hideout can check again"
        ),
        Open::Earlier => format!(
            "couldn't check whether these are limited: {items}; restart the PC to end an earlier copy"
        ),
    }
}

/// The control pipe's line after a grant that allowed such items.
pub fn pipe_not_limited_allowed(why: Open, items: &str) -> String {
    match why {
        Open::Own => format!(
            "not limited by Hideout: {items}; the app can do these even if you don't allow them"
        ),
        Open::Devices | Open::Unchecked | Open::Earlier => pipe_not_limited_listed(why, items),
    }
}

/// The control pipe's line after a turn-off of such items.
pub fn pipe_not_limited_turned_off(why: Open, items: &str) -> String {
    match why {
        Open::Own => format!(
            "turned off in Hideout; not limited: {items}; the app can still do these on its own"
        ),
        Open::Devices => format!(
            "turned off in Hideout; not limited while any device permission is allowed (Windows treats them as one): {items}"
        ),
        Open::Unchecked => format!(
            "turned off in Hideout; couldn't check whether the app can still do these: {items}; restart the PC so Hideout can check again"
        ),
        Open::Earlier => format!(
            "turned off in Hideout; an earlier copy may still do these: {items}; restart the PC to end it"
        ),
    }
}

// ---- No switch (#1534) --------------------------------------------------------------------------
// An item Hideout serves nothing for is listed, with nothing to turn on or off.

/// The pipe's state of a saved item with no switch.
pub const PIPE_NO_SWITCH: &str = "no switch";

/// The control pipe's line of a list or a deny that holds such `items`, comma-separated.
pub fn pipe_no_switch_listed(items: &str) -> String {
    format!("no switch, because Hideout has nothing to turn on or off: {items}")
}

/// The refusal of a revoke that names such items: nothing of the request was applied. `more`:
/// the request also names something that can be turned off (#1586, as in the two below).
pub fn pipe_no_switch_revoke(items: &[&str], more: bool) -> String {
    let (have, them) = match items {
        [_] => ("has", "it"),
        _ => ("have", "them"),
    };
    let again = if more {
        format!(" To turn off other items, run the command again without {them}.")
    } else {
        String::new()
    };
    format!(
        "hideout: {} {have} no switch, so nothing was turned off. To stop the app, choose Turn \
         off in its row's menu on the Apps page.{again}",
        items.join(", ")
    )
}

/// The refusal of a revoke that names items that can't be allowed.
pub fn pipe_cant_be_allowed_revoke(items: &[&str], more: bool) -> String {
    format!(
        "hideout: {} can't be allowed, so nothing was turned off. {}",
        items.join(", "),
        after_refused_revoke(items.len(), more)
    )
}

/// The refusal of a revoke that names items that aren't allowed.
pub fn pipe_not_allowed_revoke(items: &[&str], more: bool) -> String {
    let are = if items.len() == 1 { "is" } else { "are" };
    format!(
        "hideout: {} {are} not allowed, so nothing was turned off. {}",
        items.join(", "),
        after_refused_revoke(items.len(), more)
    )
}

/// The one next step of the two refusals above.
fn after_refused_revoke(named: usize, more: bool) -> &'static str {
    match (more, named) {
        (false, _) => "To see what is allowed, check the Apps page.",
        (true, 1) => "Run the command again without it.",
        (true, _) => "Run the command again without them.",
    }
}

/// Under the reply of a revoke of everything: the saved `items` it did not touch.
pub fn pipe_no_switch_left(items: &str) -> String {
    format!("no switch, so left as saved: {items}")
}

/// The first line of such a reply when no item with a switch was allowed.
pub fn pipe_nothing_turned_off(allowed: usize) -> String {
    format!("nothing turned off; still allowed: {allowed}")
}

/// The refusal of a grant that names only such items.
pub fn pipe_no_switch_grant(items: &[&str]) -> String {
    let have = if items.len() == 1 { "has" } else { "have" };
    format!(
        "hideout: {} {have} no switch, so nothing was queued. To ask for the whole list, run it \
         with --all-listed instead.",
        items.join(", ")
    )
}

/// The refusal of a grant a lab hub would apply itself that names only secret references: they
/// are never recorded allowed (#1586).
pub fn pipe_no_switch_allow(items: &[&str]) -> String {
    let have = if items.len() == 1 { "has" } else { "have" };
    format!(
        "hideout: {} {have} no switch, so nothing was allowed. To answer the whole list, run it \
         with --all-listed instead.",
        items.join(", ")
    )
}

/// Under the reply of a grant that named such `items` among others.
pub fn pipe_no_switch_not_queued(items: &str) -> String {
    format!("no switch: {items}; not queued by name. The window still lists them.")
}

/// The reply of `grant --all-listed` for a list with nothing to turn on or off.
pub fn pipe_queued_list(name: &str) -> String {
    format!(
        "Queued the list for {name}. Nothing is allowed yet. In Hideout, open the Apps page and \
         press Review, then Allow. There is nothing to turn on or off."
    )
}

/// The refusal of a command that names an app Hideout doesn't have (#1570). `id`: the typed
/// text, shown cleaned and cut. `revoke`: the command was a turn-off.
pub fn pipe_no_app(id: &str, revoke: bool) -> String {
    let id = typed(id, PIPE_ID_MAX);
    let done = if revoke { "turned off" } else { "changed" };
    format!(
        "hideout: there is no app {id}, so nothing was {done}. To see your apps, check the Apps \
         page."
    )
}

/// The refusal of a command asking to allow an item that can't be (#1570). `item`: the typed
/// text, shown cleaned.
pub fn pipe_cant_be_allowed_grant(item: &str) -> String {
    let item = typed(item, usize::MAX);
    format!(
        "hideout: {item} can't be allowed, so nothing was queued. Run the command again without it."
    )
}

/// The most characters of a typed app id a line shows.
const PIPE_ID_MAX: usize = 64;

/// Typed text as one plain line of at most `max` characters; "…" when nothing of it shows.
fn typed(raw: &str, max: usize) -> String {
    hideout_contract::module::clean_line(raw, max).unwrap_or_else(|| "\u{2026}".into())
}

/// A rebuild is carried but waits for the end of a game.
pub const NEW_BUILD_HELD_FOR_GAME: &str = "New build ready. Restarts after your game.";
/// A rebuild is carried, and the "Restart apps after a rebuild" switch is off.
pub const NEW_BUILD_READY: &str = "New build ready";
/// The extra line under a dev app that stopped after crashes.
pub const REBUILD_STARTS_IT: &str = "Rebuild it and Hideout starts the new build.";
/// The accessible name of the Restart button of a [`NEW_BUILD_READY`] row.
pub fn restart_with_new_build(name: &str) -> String {
    format!("Restart {name} with the new build")
}

/// The new build was written but looks unfinished, and an earlier copy runs.
pub fn build_unfinished_running(name: &str) -> String {
    format!("The new build of {name} looks unfinished. The earlier one keeps running.")
}
/// The same, with nothing running.
pub fn build_unfinished_stopped(name: &str) -> String {
    format!("The new build of {name} looks unfinished. Hideout starts it when the build is done.")
}
/// The new build could not be read at all; the row's button is [`TRY_AGAIN`].
pub fn build_unreadable(name: &str) -> String {
    format!("Hideout couldn't read the new build of {name}. Build it again, or Try again.")
}
/// The new build is not carried (a [`not_carried`] line follows in Details).
pub fn build_needs_ok(name: &str) -> String {
    format!("The new build of {name} needs your OK")
}

fn more_things(n: usize) -> String {
    if n == 1 {
        "1 more thing".into()
    } else {
        format!("{n} more things")
    }
}

/// The header when a rebuilt app asks for more than it was allowed: `n` new items.
pub fn build_asks_for_more(name: &str, n: usize) -> String {
    format!("{name}'s new build asks for {}", more_things(n))
}
/// The header while the new items' origin is not known (before S2's diff): true whether the
/// build grew or items were left unanswered earlier.
pub fn waiting_for_ok(name: &str, n: usize) -> String {
    let things = if n == 1 {
        "1 thing".to_string()
    } else {
        format!("{n} things")
    };
    format!("{name} has {things} waiting for your OK")
}
/// Its second line.
pub const RUNS_WITH_WHAT_YOU_ALLOWED: &str = "It runs with what you allowed until then.";
/// That line's place when every waiting item has no switch (#1586): `n` items, `first` the
/// line of the first. It doesn't say the new build asked: they may be left from earlier.
pub fn waiting_no_switch(n: usize, first: &str) -> String {
    if n == 1 {
        format!("It is “{first}”. Hideout has nothing to turn on or off for it.")
    } else {
        format!("They include “{first}”. Hideout has nothing to turn on or off for them.")
    }
}

/// What happened to a new build, for the Details history line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewBuild {
    /// Carried, nothing new asked.
    Kept,
    /// Carried; `n` new items wait for the user.
    AsksMore(usize),
    /// Carried; `n` items (new or left over) still wait for the user.
    KeptWaiting(usize),
    Unfinished,
    Unreadable,
    HeldForOk,
    StoppedAfterCrashes,
}

/// The Details history line for a new build at `when` ("19 Nov 2026, 20:41").
pub fn new_build_line(when: &str, what: NewBuild) -> String {
    let head = format!("New build on {when}");
    match what {
        NewBuild::Kept => format!("{head}. What you allowed stayed."),
        NewBuild::AsksMore(n) => {
            let wait = if n == 1 { "that waits" } else { "those wait" };
            format!("{head}. It asks for {}; {wait} for you.", more_things(n))
        }
        NewBuild::KeptWaiting(n) => {
            let (things, wait) = if n == 1 {
                ("1 thing".to_string(), "waits")
            } else {
                (format!("{n} things"), "wait")
            };
            format!("{head}. What you allowed stayed; {things} still {wait} for you.")
        }
        NewBuild::Unfinished => format!("{head}, not used: it looked unfinished."),
        NewBuild::Unreadable => format!("{head}, not used: Hideout couldn't read it."),
        NewBuild::HeldForOk => format!("{head}, held for your OK."),
        NewBuild::StoppedAfterCrashes => format!(
            "{head} stopped after {} crashes.",
            crate::policy::CRASH_LIMIT
        ),
    }
}

/// Why a new build is not carried (the row 9 reason lines).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotCarried {
    DevModeOff,
    FolderGone,
    OthersCanWrite,
    AllowedFromCommandLine,
    OutsideDevFolders,
}

/// The one Details line for [`NotCarried`]; `folder` is the dev folder where it applies.
pub fn not_carried(why: NotCarried, folder: &str) -> String {
    match why {
        NotCarried::DevModeOff => "Dev folders are off, so Hideout asks again.".into(),
        NotCarried::FolderGone => {
            format!("{folder} is no longer a dev folder, so Hideout asks again.")
        }
        NotCarried::OthersCanWrite => format!(
            "Other accounts on this PC can change {folder} or this app, so Hideout no longer trusts its builds."
        ),
        NotCarried::AllowedFromCommandLine => "This app was allowed from the command line. Allow it here once to keep its OK over rebuilds.".into(),
        NotCarried::OutsideDevFolders => {
            "This build is outside your dev folders, so Hideout asks again.".into()
        }
    }
}

// A program an app's page keeps running (§4.11, `hosted`): its row and what is said once.

/// The row of an entry never started in this run.
pub const HOST_STOPPED: &str = "Stopped";
pub const HOST_STARTING: &str = "Starting\u{2026}";
/// The row's name for an entry without a label.
pub const HOST_PROGRAM: &str = "Program";
/// Safe mode holds the app.
pub const HOST_SAFE_MODE: &str = "Safe mode is on. Press Start normally in the Apps page.";
/// A newer build of the app waits to be started (the `launch` button's line).
pub const HOST_NEW_BUILD_SHORT: &str =
    "A new build is waiting. Restart it in Apps, then try again.";
/// The hub is under lab control.
pub const HOST_LAB: &str = "Hideout is under lab control, so it starts nothing from here.";

/// A newer build of `app` waits to be started (the row's line).
pub fn host_new_build(app: &str) -> String {
    format!("A new build of {app} is waiting. Restart {app} in Apps, then press Start.")
}

/// The row of a running entry; `at` is the local time of day it started.
pub fn host_running(at: &str, by_hideout: bool) -> String {
    if by_hideout {
        format!("Running since {at} \u{b7} started with Hideout")
    } else {
        format!("Running since {at}")
    }
}

/// The row of an entry that ended; `exit` only when it ended on its own with a failure.
pub fn host_stopped_at(at: &str, exit: Option<u32>) -> String {
    match exit {
        Some(code) => format!(
            "Stopped at {at} \u{b7} exit code {code}. Show the log to see why, then press Start."
        ),
        None => format!("Stopped at {at}"),
    }
}

/// The row of an entry stopped because its app was turned off, while it still is.
pub fn host_stopped_off(app: &str) -> String {
    format!("Stopped because {app} is off. Turn it on in Apps, then press Start.")
}

/// Said once when an entry named `name` starts or ends.
pub fn host_said_running(name: &str) -> String {
    format!("{name} running")
}

pub fn host_said_stopped(name: &str, exit: Option<u32>) -> String {
    match exit {
        Some(code) => format!("{name} stopped with exit code {code}"),
        None => format!("{name} stopped"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §3.1: the rows of a kept program, word for word, and no banned word in any of them.
    #[test]
    fn a_kept_programs_lines_say_what_to_do() {
        assert_eq!(host_running("14:02", false), "Running since 14:02");
        assert_eq!(
            host_running("09:12", true),
            "Running since 09:12 \u{b7} started with Hideout"
        );
        assert_eq!(host_stopped_at("14:10", None), "Stopped at 14:10");
        assert_eq!(
            host_stopped_at("14:10", Some(1)),
            "Stopped at 14:10 \u{b7} exit code 1. Show the log to see why, then press Start."
        );
        assert_eq!(
            host_stopped_off("hello"),
            "Stopped because hello is off. Turn it on in Apps, then press Start."
        );
        assert_eq!(
            host_said_stopped("Web page", Some(1)),
            "Web page stopped with exit code 1"
        );
        let lines = [
            HOST_STOPPED.to_string(),
            HOST_STARTING.into(),
            HOST_PROGRAM.into(),
            HOST_SAFE_MODE.into(),
            HOST_NEW_BUILD_SHORT.into(),
            HOST_LAB.into(),
            host_new_build("hello"),
            host_running("09:12", true),
            host_stopped_at("14:10", Some(3)),
            host_stopped_off("hello"),
            host_said_running("Web page"),
            host_said_stopped("Web page", None),
        ];
        for l in &lines {
            let low = l.to_lowercase();
            for banned in [
                "module", "plugin", "provider", "runner", "grant", "hash", "host", "launch",
                "manifest", "sideload",
            ] {
                assert!(!low.contains(banned), "{l:?} says {banned:?}");
            }
        }
        assert!(HOST_NEW_BUILD_SHORT.len() <= 64 && HOST_LAB.len() <= 64);
        assert!(HOST_SAFE_MODE.len() <= 64);
    }

    #[test]
    fn a_button_named_in_a_sentence_loses_its_ellipsis() {
        assert_eq!(named(REVIEW_OK), "Review");
        assert_eq!(named("Turn on..."), "Turn on");
        assert_eq!(named(TURN_ON), "Turn on");
        assert_eq!(named("Wait\u{2026} what"), "Wait\u{2026} what");
    }

    #[test]
    fn no_ids_in_drawn_strings() {
        for s in every_string() {
            for n in NEVER_SHOWN {
                assert!(
                    !s.to_lowercase().contains(&n.to_lowercase()),
                    "{s:?} shows {n:?}"
                );
            }
        }
    }

    /// #1553: the lines of an unsaved Off use no internal word, never say it is off, and each
    /// refusal ends with what to do.
    #[test]
    fn an_unsaved_off_is_never_worded_off() {
        let folder = r"C:\Hideout";
        let refusals = [
            off_unsaved_line(OffUnsaved::Busy, folder),
            off_unsaved_line(OffUnsaved::Unsaved, folder),
            off_unsaved_line_many(OffUnsaved::Busy, folder),
            off_unsaved_line_many(OffUnsaved::Unsaved, folder),
            START_AGAIN_BUSY.to_string(),
        ];
        for s in refusals
            .iter()
            .map(String::as_str)
            .chain([STOPPED_OFF_UNSAVED])
        {
            for bad in ["module", "hash", "grant", "turned off"] {
                assert!(!s.to_lowercase().contains(bad), "{bad:?} in {s:?}");
            }
        }
        for s in &refusals {
            let last = s.trim_end_matches('.').rsplit(". ").next().unwrap();
            assert!(
                last.starts_with("Choose ") || last.starts_with("Then choose "),
                "{s}"
            );
        }
    }

    #[test]
    fn wording_matches_the_ux_plan() {
        assert_eq!(
            crash_bar("Art", 4, 2).0,
            "Art stopped unexpectedly. Restarting in 4 s, try 3 of 5."
        );
        assert!(crash_bar("Art", 300, 1).0.contains("60 s"));
        assert_eq!(
            rollback("Art", "0.4.2", "0.5.0"),
            (
                "Went back to Art 0.4.2".to_string(),
                "0.5.0 crashed 5 times after the update.".to_string()
            )
        );
        assert_eq!(STOPPED, "Stopped after 5 crashes");
        assert_eq!(stopped_body("Art"), "Art crashed 5 times in 10 minutes.");
        assert_eq!(
            stopped_notification("Art").2,
            vec!["Start again".to_string(), "Open Art".into()]
        );
        assert_eq!(tray_lines("Art").1, "Open Art to start it again");
        assert_eq!(row_label("Art", STOPPED), stopped_mark("Art"));
        assert_eq!(row_label("Dock", COULDNT_START), "Dock, couldn't start");
        assert_eq!(
            (SAFE_MODE, SAFE_MODE_LINE, START_NORMALLY, FIND_CULPRIT),
            (
                "Safe mode",
                "Hideout closed 3 times in 5 minutes, so no apps were started.",
                "Start normally",
                "Find the app that breaks Hideout"
            )
        );
    }

    #[test]
    fn restart_lines_say_what_is_happening_in_plain_words() {
        let mut all = vec![RESTARTING_PLANNED.to_string()];
        for secs in [0, 4, 90] {
            // The crash counts that can show: the fifth crash stops the app instead.
            for k in 1..=4 {
                all.push(restarting_row(secs, k));
                all.push(crash_bar("Art", secs, k).0);
            }
        }
        for s in &all {
            // No bare "(2 of 5)": say "try 3 of 5". A planned restart has no count at all.
            assert!(
                !s.contains('(') && !s.contains(')'),
                "bracket count in {s:?}"
            );
            assert!(
                s.starts_with("Art stopped") || s.starts_with("Restarting"),
                "{s:?}"
            );
            assert!(!s.to_lowercase().contains("module"), "module in {s:?}");
        }
        assert_eq!(RESTARTING_PLANNED, "Restarting\u{2026}");
        assert_eq!(
            (RESTART, restart_app("hello").as_str()),
            ("Restart", "Restart hello")
        );
        assert_eq!(
            hand_restarted_row(Some("14:05")),
            "On \u{b7} Restarted at 14:05"
        );
        assert_eq!(hand_restarted_row(Some("")), "On \u{b7} Restarted");
        // Every refusal says the running copy stays and what to do next, in plain words.
        for s in [
            restart_refused("hello"),
            restart_refused_needs_ok("hello"),
            restart_refused_not_kept("hello"),
        ] {
            assert!(s.contains("the running copy stays"), "{s:?}");
            assert!(s.contains("hoose ") || s.contains("Turn on "), "{s:?}");
            let low = s.to_lowercase();
            for no in ["module", "provider", "runner", "grant", "hash", "manifest"] {
                assert!(!low.contains(no), "{no} in {s:?}");
            }
        }
        assert_eq!(restarting_row(0, 1), "Restarting, try 2 of 5");
        assert_eq!(restarting_row(4, 4), "Restarting in 4 s, try 5 of 5");
        assert_eq!(
            row_label("Art", &restarting_row(4, 2)),
            "Art, restarting in 4 s, try 3 of 5"
        );
    }

    #[test]
    fn ladder_steps() {
        assert_eq!(Recovery::for_stops(1, true), Recovery::StartAgain);
        assert_eq!(Recovery::for_stops(2, true), Recovery::Defaults);
        assert_eq!(Recovery::for_stops(3, true), Recovery::GoBack);
        assert_eq!(Recovery::for_stops(3, false), Recovery::Last);
        assert_eq!(Recovery::for_stops(7, false), Recovery::Last);
        for r in [
            Recovery::StartAgain,
            Recovery::Defaults,
            Recovery::GoBack,
            Recovery::Last,
        ] {
            assert_eq!(Recovery::from_id(Some(r.id())), r);
        }
        assert_eq!(Recovery::from_id(None), Recovery::StartAgain);
        assert_eq!(
            Recovery::GoBack.button("Art", Some("0.4.2")),
            "Go back to 0.4.2"
        );
        assert_eq!(
            Recovery::GoBack.line("Art", Some("0.4.2")).as_deref(),
            Some("Art 0.4.2 worked before.")
        );
        assert_eq!(Recovery::Last.button("Art", None), "Turn off Art");
        assert_eq!(Recovery::Last.line("Art", None), None);
    }

    /// The withdrawn strings (docs/hideout-revoked-ux.md, decided 11/10).
    #[test]
    fn withdrawn_wording_matches_the_ux_plan() {
        assert_eq!(withdrawn_title("Art", "0.5.0"), "Art 0.5.0 was withdrawn");
        assert_eq!(
            WITHDRAWN_LINE,
            "Its publisher withdrew this version, so Hideout stopped it."
        );
        assert!(!WITHDRAWN_LINE.contains("safety"));
        assert_eq!(withdrawn_row("0.5.0"), "Withdrawn \u{b7} 0.5.0");
        assert_eq!(off_withdrawn("0.5.0"), "Off \u{b7} 0.5.0 was withdrawn");
        assert_eq!(withdrawn_mark("Art"), "Art, withdrawn by its publisher");
        assert_eq!(
            withdrawn_tray_lines("Art"),
            (
                "Art was withdrawn".to_string(),
                "Open Art to check for updates".to_string()
            )
        );
        assert_eq!(
            withdrawn_notification("Art", "0.5.0"),
            (
                "Art 0.5.0 was withdrawn".to_string(),
                "Its publisher withdrew it, so Hideout stopped it.".to_string(),
                vec!["Check for updates".to_string(), "Open Art".into()]
            )
        );
        assert_eq!(checking_source("Art"), "Checking Art's source\u{2026}");
    }

    /// Decision 1: the note is cleaned and capped at 160 characters.
    #[test]
    fn the_publishers_note_is_cleaned_and_capped() {
        // A bidi override, a newline, a tab, zero-width characters, a C1 control.
        let raw = "  Please\u{202e}draw\u{202c} update\n\tto 0.5.1.\u{200b}\u{feff} \u{85}See https://x.test  ";
        assert_eq!(
            clean_note(raw),
            "Pleasedraw update to 0.5.1. See https://x.test"
        );
        assert_eq!(clean_note(""), "");
        assert_eq!(clean_note("\u{2066}\u{2069}\n \u{200d}"), "");
        // 300 characters: at most 160, ending in the ellipsis, cut on a whole character.
        let long: String = "\u{e9}a".repeat(150);
        let c = clean_note(&long);
        assert_eq!(c.chars().count(), NOTE_MAX);
        assert!(c.ends_with('\u{2026}'));
        let words = "word ".repeat(60);
        let c = clean_note(&words);
        assert!(
            c.chars().count() <= NOTE_MAX && c.ends_with("word\u{2026}"),
            "{c:?}"
        );
        // Exactly 160 stays whole.
        let exact = "x".repeat(NOTE_MAX);
        assert_eq!(clean_note(&exact), exact);
        // Copy diagnostics keeps every character, escaped.
        assert_eq!(escape_note("a\u{202e}b\nc d"), "a\\u{202e}b\\u{a}c d");
    }

    #[test]
    fn the_countdown_never_reads_0_s() {
        assert_eq!(
            crash_bar("Art", 0, 2).0,
            "Art stopped unexpectedly. Restarting, try 3 of 5."
        );
        assert_eq!(restarting_row(0, 2), "Restarting, try 3 of 5");
        assert_eq!(restarting_row(90, 2), "Restarting in 60 s, try 3 of 5");
        for secs in 0..200 {
            assert!(!crash_bar("Art", secs, 1).0.contains(" 0 s"));
        }
    }

    #[test]
    fn the_rebuild_lines_read_as_the_plan_words_them() {
        assert_eq!(
            dev_chip_said("C:\\dev\\out"),
            "Dev build from C:\\dev\\out. Rebuilds keep what you allowed."
        );
        assert_eq!(
            rebuilt_row("20:41"),
            "On \u{b7} Rebuilt and restarted at 20:41"
        );
        assert_eq!(rebuilt_said("Foxglove"), "Foxglove rebuilt and restarted");
    }

    /// #1451: the lines of a restart that applies a turn-off, as the plan words them. A time
    /// that is not known leaves the time out.
    #[test]
    fn the_restart_to_apply_lines_read_as_the_plan_words_them() {
        assert_eq!(
            restarted_row(Some("20:41")),
            "On \u{b7} Restarted at 20:41 to apply your change"
        );
        for none in [None, Some("")] {
            assert_eq!(
                restarted_row(none),
                "On \u{b7} Restarted to apply your change"
            );
        }
        assert_eq!(
            restarted_said("Foxglove"),
            "Foxglove restarted to apply your change"
        );
        assert_eq!(
            stopped_to_apply_row(),
            "Stopped \u{b7} Couldn't restart to apply your change. Start it again."
        );
        assert_eq!(
            stopped_to_apply_said("Foxglove"),
            "Foxglove stopped. Couldn't restart to apply your change."
        );
        // Stopped for a change that couldn't be saved: no restart was tried, and none is named.
        assert_eq!(
            stopped_unsaved_row(),
            "Stopped \u{b7} Your change couldn't be saved. Start it again to try again."
        );
        assert_eq!(
            stopped_unsaved_said("Foxglove"),
            "Foxglove stopped. Your change couldn't be saved."
        );
        assert_eq!(
            NOT_SAVED,
            "Turned off for now, but the change couldn't be saved. It may be on again after Hideout restarts. Turn it off again."
        );
        assert_eq!(
            NOT_SAVED_STOPPED,
            "Turned off for now, but the change couldn't be saved. The app was stopped. Starting it again may allow it again, so turn it off again first."
        );
        assert_eq!(
            turned_off_restarts("Foxglove"),
            "Turned off. Foxglove restarts to apply."
        );
        assert_eq!(PIPE_RESTARTED, "restarted to apply");
        assert_eq!(
            PIPE_STOPPED,
            "stopped: couldn't restart to apply; start it again from the Apps page"
        );
        assert_eq!(PIPE_NOT_RUNNING, "not running; applies at the next start");
    }

    /// #1561: a name that is empty or only the id is no name. No line shows the id; with no
    /// name a line says "this app" or "the app", and with one it names the app.
    #[test]
    fn a_line_for_an_app_with_no_name_never_shows_its_id() {
        let id = "com.example.idonly";
        for none in [id, "", "  "] {
            assert_eq!(app_name(id, none), None, "{none:?}");
        }
        assert_eq!(app_name(id, "Art"), Some("Art"));
        let no = app_name(id, id);
        let keeps = "The app keeps anything it already read until it stops.";
        let stays = "A live stream already coming from an app may stay open until that app stops.";
        for (line, want) in [
            (
                allowed_secrets_later(no),
                "Allowed. This app is running, so it gets its saved secrets when it starts again. To start it again now, on the Apps page open More actions on its row, choose Turn off, then choose Turn on.".to_string(),
            ),
            (
                allowed_access_later(no),
                "Allowed. This app is running, so it gets this when it starts again. To start it again now, on the Apps page open More actions on its row, choose Turn off, then choose Turn on.".into(),
            ),
            (
                allowed_access_restarting(no),
                "Allowed. This app is starting again, so it gets this once it has started.".into(),
            ),
            (
                allowed_secrets_with_update(no),
                "Allowed. This app gets its saved secrets when it restarts for its update.".into(),
            ),
            (
                permissions_unread(no),
                "Hideout couldn't read this app's permissions. Try again in a moment. If it keeps happening, choose Quit Hideout in the tray menu, then open Hideout again.".into(),
            ),
            (turned_off_keeps_read(no), format!("Turned off. {keeps}")),
            (not_saved_keeps_read(no), format!("{NOT_SAVED} {keeps}")),
            (
                turned_off_live_stream(true, no),
                format!("Turned off. {keeps} {stays}"),
            ),
            (turned_off_live_stream(false, no), format!("Turned off. {stays}")),
            (
                not_saved_live_stream(true, no),
                format!("{NOT_SAVED} {keeps} {stays}"),
            ),
            (not_saved_live_stream(false, no), format!("{NOT_SAVED} {stays}")),
        ] {
            assert!(!line.contains(id), "{line}");
            assert_eq!(line, want);
        }
        assert_eq!(
            allowed_secrets_later(Some("Art")),
            "Allowed. Art is running, so it gets its saved secrets when it starts again. To start it again now, on the Apps page open More actions on its row, choose Turn off, then choose Turn on."
        );
        assert_eq!(
            allowed_access_later(Some("Art")),
            "Allowed. Art is running, so it gets this when it starts again. To start it again now, on the Apps page open More actions on its row, choose Turn off, then choose Turn on."
        );
        assert_eq!(
            allowed_access_restarting(Some("Art")),
            "Allowed. Art is starting again, so it gets this once it has started."
        );
        assert_eq!(
            PIPE_ACCESS_LATER,
            "the running app gets this when it starts again: to start it again now, on the Apps page open More actions on its row, choose Turn off, then choose Turn on"
        );
        assert_eq!(
            allowed_secrets_with_update(Some("Art")),
            "Allowed. Art gets its saved secrets when it restarts for its update."
        );
        assert_eq!(
            permissions_unread(Some("Art")),
            "Hideout couldn't read Art's permissions. Try again in a moment. If it keeps happening, choose Quit Hideout in the tray menu, then open Hideout again."
        );
        assert_eq!(
            PIPE_SECRETS_WITH_UPDATE,
            "the running app gets its saved secrets when it restarts for its update, or, if you choose Not now on the update, when you turn it off and on again on the Apps page"
        );
    }

    /// #1529: what a switch does not limit, as the UX plan and its review word it.
    #[test]
    fn the_not_limited_lines_read_as_the_plan_words_them() {
        assert_eq!(
            turned_off_still_can("Foxglove"),
            "Turned off. Foxglove can still do this on its own."
        );
        assert_eq!(
            turned_off_still_devices("Foxglove"),
            "Turned off. Foxglove can still do this while any device permission is allowed: Windows treats them as one."
        );
        assert_eq!(
            turned_off_keeps_read(Some("Foxglove")),
            "Turned off. Foxglove keeps anything it already read until it stops."
        );
        assert_eq!(
            turned_off_live_stream(false, Some("Foxglove")),
            "Turned off. A live stream already coming from an app may stay open until that app stops."
        );
        assert_eq!(
            turned_off_live_stream(true, Some("Foxglove")),
            "Turned off. Foxglove keeps anything it already read until it stops. A live stream already coming from an app may stay open until that app stops."
        );
        assert_eq!(
            not_saved_live_stream(false, Some("Foxglove")),
            "Turned off for now, but the change couldn't be saved. It may be on again after Hideout restarts. Turn it off again. A live stream already coming from an app may stay open until that app stops."
        );
        assert_eq!(STOPPED_OFF_UNSAVED, "Stopped, Off not saved");
        assert_eq!(
            off_unsaved_line(OffUnsaved::Busy, r"C:\Hideout"),
            "Stopped until Hideout closes. Hideout was busy and couldn't save Off, so this app may start again the next time Hideout opens. Choose Turn off in a moment to save it."
        );
        assert_eq!(
            off_unsaved_line(OffUnsaved::Unsaved, r"C:\Hideout"),
            r"Stopped until Hideout closes. Hideout couldn't save Off, so this app may start again the next time Hideout opens. Close any program that has hideout.toml in C:\Hideout open. If that file is set to read-only, clear that setting. Then choose Turn off."
        );
        assert_eq!(
            off_unsaved_line_many(OffUnsaved::Busy, r"C:\Hideout"),
            "Stopped until Hideout closes. Hideout was busy and couldn't save Off, so these apps may start again the next time Hideout opens. Choose Turn off in a moment to save it."
        );
        assert_eq!(
            off_unsaved_line_many(OffUnsaved::Unsaved, r"C:\Hideout"),
            r"Stopped until Hideout closes. Hideout couldn't save Off, so these apps may start again the next time Hideout opens. Close any program that has hideout.toml in C:\Hideout open. If that file is set to read-only, clear that setting. Then choose Turn off."
        );
        assert_eq!(
            TURN_ON_BUSY,
            "Hideout was busy, so this app wasn't turned on. Turn it on again in a moment."
        );
        assert_eq!(
            START_AGAIN_BUSY,
            "Hideout was busy, so this app didn't start. Choose Start again in a moment."
        );
        assert_eq!(
            not_saved_keeps_read(Some("Foxglove")),
            "Turned off for now, but the change couldn't be saved. It may be on again after Hideout restarts. Turn it off again. Foxglove keeps anything it already read until it stops."
        );
        assert_eq!(
            not_saved_live_stream(true, Some("Foxglove")),
            "Turned off for now, but the change couldn't be saved. It may be on again after Hideout restarts. Turn it off again. Foxglove keeps anything it already read until it stops. A live stream already coming from an app may stay open until that app stops."
        );
        assert_eq!(
            PIPE_LIVE_STREAM,
            "a live stream already coming from an app may stay open until that app stops"
        );
        assert_eq!(
            pipe_not_limited_listed(Open::Own, "net, files"),
            "not limited by Hideout (the app can do these on its own): net, files"
        );
        assert_eq!(
            pipe_not_limited_allowed(Open::Own, "net"),
            "not limited by Hideout: net; the app can do these even if you don't allow them"
        );
        assert_eq!(
            pipe_not_limited_turned_off(Open::Own, "files"),
            "turned off in Hideout; not limited: files; the app can still do these on its own"
        );
        let mut all = vec![
            turned_off_still_can("Foxglove"),
            turned_off_still_devices("Foxglove"),
            turned_off_keeps_read(Some("Foxglove")),
            turned_off_live_stream(true, Some("Foxglove")),
            not_saved_keeps_read(Some("Foxglove")),
            not_saved_live_stream(true, Some("Foxglove")),
            PIPE_KEEPS_READ.to_string(),
            PIPE_LIVE_STREAM.to_string(),
        ];
        for why in [Open::Own, Open::Devices] {
            all.push(pipe_not_limited_listed(why, "x"));
            all.push(pipe_not_limited_allowed(why, "x"));
            all.push(pipe_not_limited_turned_off(why, "x"));
        }
        for s in all {
            let s = s.to_lowercase();
            for bad in [
                "module",
                "hash",
                "grant",
                "sandbox",
                "contain",
                "either way",
            ] {
                assert!(!s.contains(bad), "{bad:?} in {s:?}");
            }
        }
    }

    /// #1586: a lab grant of secret references alone, as the plan words it.
    #[test]
    fn a_grant_of_secret_references_alone_reads_as_the_plan_words_it() {
        assert_eq!(
            pipe_no_switch_allow(&["secrets.ref:vault"]),
            "hideout: secrets.ref:vault has no switch, so nothing was allowed. To answer the whole list, run it with --all-listed instead."
        );
        assert_eq!(
            pipe_no_switch_allow(&["secrets.ref:env", "secrets.ref:vault"]),
            "hideout: secrets.ref:env, secrets.ref:vault have no switch, so nothing was allowed. To answer the whole list, run it with --all-listed instead."
        );
    }

    /// #1534: the command pipe's lines for items with no switch, as the plan words them.
    #[test]
    fn the_no_switch_lines_read_as_the_plan_words_them() {
        assert_eq!(PIPE_NO_SWITCH, "no switch");
        assert_eq!(
            pipe_no_switch_listed("ui.window"),
            "no switch, because Hideout has nothing to turn on or off: ui.window"
        );
        assert_eq!(
            pipe_no_switch_revoke(&["ui.window"], true),
            "hideout: ui.window has no switch, so nothing was turned off. To stop the app, choose Turn off in its row's menu on the Apps page. To turn off other items, run the command again without it."
        );
        assert_eq!(
            pipe_no_switch_revoke(&["secrets.ref:vault", "ui.window"], true),
            "hideout: secrets.ref:vault, ui.window have no switch, so nothing was turned off. To stop the app, choose Turn off in its row's menu on the Apps page. To turn off other items, run the command again without them."
        );
        // #1586: with nothing else to turn off there is nothing to run again.
        assert_eq!(
            pipe_no_switch_revoke(&["ui.window"], false),
            "hideout: ui.window has no switch, so nothing was turned off. To stop the app, choose Turn off in its row's menu on the Apps page."
        );
        assert_eq!(
            pipe_not_allowed_revoke(&["hub.notify"], false),
            "hideout: hub.notify is not allowed, so nothing was turned off. To see what is allowed, check the Apps page."
        );
        assert_eq!(
            pipe_not_allowed_revoke(&["hub.notify", "lighting.write"], false),
            "hideout: hub.notify, lighting.write are not allowed, so nothing was turned off. To see what is allowed, check the Apps page."
        );
        assert_eq!(
            pipe_not_allowed_revoke(&["hub.notify"], true),
            "hideout: hub.notify is not allowed, so nothing was turned off. Run the command again without it."
        );
        assert_eq!(
            pipe_not_allowed_revoke(&["hub.notify", "lighting.write"], true),
            "hideout: hub.notify, lighting.write are not allowed, so nothing was turned off. Run the command again without them."
        );
        assert_eq!(
            pipe_cant_be_allowed_revoke(&["key.events"], false),
            "hideout: key.events can't be allowed, so nothing was turned off. To see what is allowed, check the Apps page."
        );
        assert_eq!(
            pipe_cant_be_allowed_revoke(&["key.events"], true),
            "hideout: key.events can't be allowed, so nothing was turned off. Run the command again without it."
        );
        assert_eq!(
            pipe_no_switch_left("ui.window"),
            "no switch, so left as saved: ui.window"
        );
        assert_eq!(
            pipe_nothing_turned_off(2),
            "nothing turned off; still allowed: 2"
        );
        assert_eq!(
            pipe_no_switch_grant(&["ui.window"]),
            "hideout: ui.window has no switch, so nothing was queued. To ask for the whole list, run it with --all-listed instead."
        );
        assert_eq!(
            pipe_no_switch_grant(&["secrets.ref:vault", "ui.window"]),
            "hideout: secrets.ref:vault, ui.window have no switch, so nothing was queued. To ask for the whole list, run it with --all-listed instead."
        );
        assert_eq!(
            pipe_no_switch_not_queued("ui.window"),
            "no switch: ui.window; not queued by name. The window still lists them."
        );
        assert_eq!(
            pipe_queued_list("Art"),
            "Queued the list for Art. Nothing is allowed yet. In Hideout, open the Apps page and press Review, then Allow. There is nothing to turn on or off."
        );
        let one = ["x"];
        let two = ["x", "y"];
        for s in [
            PIPE_NO_SWITCH.to_string(),
            pipe_no_switch_listed("x"),
            pipe_no_switch_revoke(&one, true),
            pipe_no_switch_revoke(&two, false),
            pipe_cant_be_allowed_revoke(&one, false),
            pipe_not_allowed_revoke(&two, true),
            pipe_no_switch_left("x"),
            pipe_nothing_turned_off(1),
            pipe_no_switch_grant(&one),
            pipe_no_switch_grant(&two),
            pipe_no_switch_allow(&one),
            pipe_no_switch_allow(&two),
            pipe_no_switch_not_queued("x"),
            pipe_queued_list("Art"),
        ] {
            let s = s.to_lowercase();
            for bad in [
                "module",
                "hash",
                "grant",
                "sandbox",
                "contain",
                "either way",
            ] {
                assert!(!s.contains(bad), "{bad:?} in {s:?}");
            }
        }
    }

    /// #1570: the command pipe's lines for an unknown app and for an item that can't be queued.
    #[test]
    fn the_unknown_app_and_cant_be_queued_lines_read_as_the_plan_words_them() {
        assert_eq!(
            pipe_no_app("typo", true),
            "hideout: there is no app typo, so nothing was turned off. To see your apps, check \
             the Apps page."
        );
        assert_eq!(
            pipe_no_app("typo", false),
            "hideout: there is no app typo, so nothing was changed. To see your apps, check the \
             Apps page."
        );
        assert_eq!(
            pipe_cant_be_allowed_grant("key.events"),
            "hideout: key.events can't be allowed, so nothing was queued. Run the command again \
             without it."
        );
        // Typed text: control and hidden characters go, and a long id is cut at 64.
        assert_eq!(
            pipe_no_app("ty\u{1b}p\u{202e}o", true),
            pipe_no_app("typo", true)
        );
        assert_eq!(
            pipe_cant_be_allowed_grant("key\u{7}.events"),
            pipe_cant_be_allowed_grant("key.events")
        );
        let whole = "a".repeat(64);
        assert!(pipe_no_app(&whole, true).contains(&format!("app {whole},")));
        let cut = format!("app {}\u{2026},", "a".repeat(63));
        assert!(pipe_no_app(&"a".repeat(65), true).contains(&cut));
        assert!(pipe_no_app("\u{1b}", false).contains("app \u{2026},"));
        for s in [
            pipe_no_app("x", true),
            pipe_no_app("x", false),
            pipe_cant_be_allowed_grant("x"),
        ] {
            let s = s.to_lowercase();
            for bad in ["module", "hash", "grant"] {
                assert!(!s.contains(bad), "{bad:?} in {s:?}");
            }
        }
    }

    /// #1534: the lines for a copy from before a Hideout restart, and for what Hideout couldn't
    /// check, as the plan words them. The way out is a restart; no line says to close an app.
    #[test]
    fn the_earlier_copy_lines_read_as_the_plan_words_them() {
        for why in [Left::Unchecked, Left::Unidentified] {
            assert_eq!(
                earlier_row(why),
                "Not started \u{b7} Couldn't check an earlier copy. Restart your PC to end it."
            );
            assert_eq!(
                earlier_said(why, "Art"),
                "Art not started. Couldn't check an earlier copy. Restart your PC to end it."
            );
        }
        assert_eq!(
            earlier_row(Left::NotEnded),
            "Not started \u{b7} Couldn't end an earlier copy. Restart your PC to end it."
        );
        assert_eq!(
            earlier_said(Left::NotEnded, "Art"),
            "Art not started. Couldn't end an earlier copy. Restart your PC to end it."
        );
        assert_eq!(
            EARLIER_OFF_ROW,
            "Off \u{b7} An earlier copy may still be running. Restart your PC to end it."
        );
        assert_eq!(CHECKING_EARLIER, "Checking for an earlier copy\u{2026}");
        assert_eq!(
            relaunched_row(Some("20:41")),
            "On \u{b7} Restarted at 20:41: Hideout couldn't reconnect to it"
        );
        assert_eq!(
            relaunched_row(Some("")),
            "On \u{b7} Restarted: Hideout couldn't reconnect to it"
        );
        assert_eq!(
            relaunched_said("Art"),
            "Art restarted. Hideout couldn't reconnect to it."
        );
        assert_eq!(
            turned_off_unchecked("Art"),
            "Turned off. Couldn't check if Art can still do this on its own. Restart your PC so Hideout can check again."
        );
        assert_eq!(
            turned_off_earlier("Art"),
            "Turned off. An earlier copy of Art may still do this. Restart your PC to end it."
        );
        assert_eq!(
            pipe_not_limited_listed(Open::Unchecked, "net, files"),
            "couldn't check whether these are limited: net, files; restart the PC so Hideout can check again"
        );
        assert_eq!(
            pipe_not_limited_allowed(Open::Earlier, "net"),
            "couldn't check whether these are limited: net; restart the PC to end an earlier copy"
        );
        assert_eq!(
            pipe_not_limited_turned_off(Open::Unchecked, "net"),
            "turned off in Hideout; couldn't check whether the app can still do these: net; restart the PC so Hideout can check again"
        );
        assert_eq!(
            pipe_not_limited_turned_off(Open::Earlier, "net"),
            "turned off in Hideout; an earlier copy may still do these: net; restart the PC to end it"
        );
    }

    /// #1517: the held lines as the plan words them, with the house noun and no jargon.
    #[test]
    fn the_held_lines_read_as_the_plan_words_them() {
        assert_eq!(
            held_start(false),
            "Safe mode is on, so it won't start. To start it, first press Start normally on the Apps page."
        );
        assert_eq!(
            held_start(true),
            "Safe mode is on, so it won't start. To start it, first press Stop finding, then Start normally on the Apps page."
        );
        assert_eq!(
            held_back(false),
            "Safe mode is on, so Hideout can't go back yet. First press Start normally on the Apps page."
        );
        assert_eq!(
            held_back(true),
            "Safe mode is on, so Hideout can't go back yet. First press Stop finding, then Start normally on the Apps page."
        );
        assert_eq!(
            stopped_to_apply_row_held(),
            "Stopped \u{b7} Couldn't restart to apply your change."
        );
        assert_eq!(
            stopped_unsaved_row_held(),
            "Stopped \u{b7} Your change couldn't be saved."
        );
        assert_eq!(
            CANT_READ_APP_FILE_HELD,
            "Hideout couldn't read its app file."
        );
        assert_eq!(
            held_turned_on("Foxglove", false),
            "Foxglove is turned on. It won't start while safe mode is on. To leave safe mode, press Start normally."
        );
        assert_eq!(
            held_turned_on("Foxglove", true),
            "Foxglove is turned on. It won't start while safe mode is on. To leave safe mode, press Stop finding, then Start normally."
        );
        assert_eq!(
            held_stopped("Foxglove", false),
            format!("Foxglove stopped. {HELD_START}")
        );
        assert_eq!(
            held_stopped("Foxglove", true),
            format!("Foxglove stopped. {HELD_START_SEARCH}")
        );
        assert_eq!(
            held_copy_open("Foxglove"),
            "Foxglove is open on its own right now. Safe mode is on, so Hideout won't close it or start it here. Close it yourself before you press Start normally."
        );
        assert_eq!(
            held_tray_line("Foxglove"),
            "Foxglove stopped \u{b7} Safe mode is on"
        );
        assert_eq!(TILE_HELD, ("Not running", "Safe mode is on"));
        assert_eq!(TAB_HELD, "Not running");
        for line in held_strings("Art") {
            let low = line.to_lowercase();
            for bad in ["module", "hash", "grant", "foxglove", "vulpes", "arete"] {
                assert!(!low.contains(bad), "{bad:?} in {line:?}");
            }
        }
    }

    #[test]
    fn the_rebuild_asks_lines_read_as_the_plan_words_them() {
        assert_eq!(
            build_asks_for_more("Foxglove", 1),
            "Foxglove's new build asks for 1 more thing"
        );
        assert_eq!(
            build_asks_for_more("Foxglove", 2),
            "Foxglove's new build asks for 2 more things"
        );
        let at = "19 Nov 2026, 20:41";
        assert_eq!(
            new_build_line(at, NewBuild::Kept),
            "New build on 19 Nov 2026, 20:41. What you allowed stayed."
        );
        assert_eq!(
            new_build_line(at, NewBuild::AsksMore(2)),
            "New build on 19 Nov 2026, 20:41. It asks for 2 more things; those wait for you."
        );
        assert_eq!(
            new_build_line(at, NewBuild::AsksMore(1)),
            "New build on 19 Nov 2026, 20:41. It asks for 1 more thing; that waits for you."
        );
        assert_eq!(
            new_build_line(at, NewBuild::StoppedAfterCrashes),
            "New build on 19 Nov 2026, 20:41 stopped after 5 crashes."
        );
        assert_eq!(
            new_build_line(at, NewBuild::Unfinished),
            "New build on 19 Nov 2026, 20:41, not used: it looked unfinished."
        );
        assert_eq!(
            new_build_line(at, NewBuild::Unreadable),
            "New build on 19 Nov 2026, 20:41, not used: Hideout couldn't read it."
        );
        assert_eq!(
            new_build_line(at, NewBuild::HeldForOk),
            "New build on 19 Nov 2026, 20:41, held for your OK."
        );
        assert_eq!(
            NEW_BUILD_HELD_FOR_GAME,
            "New build ready. Restarts after your game."
        );
        assert_eq!(NEW_BUILD_READY, "New build ready");
        assert_eq!(
            REBUILD_STARTS_IT,
            "Rebuild it and Hideout starts the new build."
        );
        assert_eq!(
            restart_with_new_build("Foxglove"),
            "Restart Foxglove with the new build"
        );
        assert_eq!(
            build_unfinished_running("Foxglove"),
            "The new build of Foxglove looks unfinished. The earlier one keeps running."
        );
        assert_eq!(
            build_unfinished_stopped("Foxglove"),
            "The new build of Foxglove looks unfinished. Hideout starts it when the build is done."
        );
        assert_eq!(
            build_unreadable("Foxglove"),
            "Hideout couldn't read the new build of Foxglove. Build it again, or Try again."
        );
        assert_eq!(
            build_needs_ok("Foxglove"),
            "The new build of Foxglove needs your OK"
        );
        assert_eq!(
            RUNS_WITH_WHAT_YOU_ALLOWED,
            "It runs with what you allowed until then."
        );
        assert_eq!(
            waiting_no_switch(1, "Open a window"),
            "It is \u{201c}Open a window\u{201d}. Hideout has nothing to turn on or off for it."
        );
        assert_eq!(
            waiting_no_switch(2, "Open a window"),
            "They include \u{201c}Open a window\u{201d}. Hideout has nothing to turn on or off for them."
        );
        let d = "D:/out";
        assert_eq!(
            not_carried(NotCarried::DevModeOff, d),
            "Dev folders are off, so Hideout asks again."
        );
        assert_eq!(
            not_carried(NotCarried::FolderGone, d),
            "D:/out is no longer a dev folder, so Hideout asks again."
        );
        assert_eq!(
            not_carried(NotCarried::OthersCanWrite, d),
            "Other accounts on this PC can change D:/out or this app, so Hideout no longer trusts its builds."
        );
        assert_eq!(
            not_carried(NotCarried::AllowedFromCommandLine, d),
            "This app was allowed from the command line. Allow it here once to keep its OK over rebuilds."
        );
        assert_eq!(
            not_carried(NotCarried::OutsideDevFolders, d),
            "This build is outside your dev folders, so Hideout asks again."
        );
    }

    #[test]
    fn the_rebuild_lines_use_the_house_noun_and_no_jargon() {
        let mut all = vec![
            dev_chip_said("D:\\out"),
            DEV_CHIP_SAID.into(),
            rebuilt_row("20:41"),
            rebuilt_said("Foxglove"),
            restarted_row(Some("20:41")),
            restarted_row(None),
            restarted_said("Foxglove"),
            stopped_to_apply_row(),
            stopped_to_apply_said("Foxglove"),
            turned_off_restarts("Foxglove"),
            PIPE_RESTARTED.into(),
            PIPE_STOPPED.into(),
            PIPE_NOT_RUNNING.into(),
            PIPE_STILL_RESTARTING.into(),
            PIPE_UNREACHED.into(),
            PIPE_STOPPED_UNSAVED.into(),
            NOT_SAVED_STOPPED.into(),
            NOT_SAVED.into(),
            STOPPED_OFF_UNSAVED.into(),
            off_unsaved_line(OffUnsaved::Busy, r"C:\Hideout"),
            off_unsaved_line(OffUnsaved::Unsaved, r"C:\Hideout"),
            off_unsaved_line_many(OffUnsaved::Busy, r"C:\Hideout"),
            off_unsaved_line_many(OffUnsaved::Unsaved, r"C:\Hideout"),
            START_AGAIN_BUSY.into(),
            TURN_ON_BUSY.into(),
            PIPE_SECRETS_LATER.into(),
            allowed_secrets_later(Some("Foxglove")),
            PIPE_ACCESS_LATER.into(),
            allowed_access_later(Some("Foxglove")),
            allowed_access_restarting(Some("Foxglove")),
            not_saved_keeps_read(Some("Foxglove")),
            not_saved_live_stream(true, Some("Foxglove")),
            PIPE_NOT_SAVED.into(),
            stopped_unsaved_row(),
            stopped_unsaved_said("Foxglove"),
            turned_off_unreached("Foxglove"),
            NEW_BUILD_HELD_FOR_GAME.into(),
            NEW_BUILD_READY.into(),
            REBUILD_STARTS_IT.into(),
            restart_with_new_build("Foxglove"),
            build_unfinished_running("Foxglove"),
            build_unfinished_stopped("Foxglove"),
            build_unreadable("Foxglove"),
            build_needs_ok("Foxglove"),
            build_asks_for_more("Foxglove", 3),
            RUNS_WITH_WHAT_YOU_ALLOWED.into(),
            waiting_no_switch(1, "Open a window"),
            waiting_no_switch(2, "Open a window"),
            SAFE_MODE_LINE.into(),
            SAFE_MODE_LINE_SET.into(),
            FIND_CULPRIT.into(),
            NO_SANDBOX.into(),
        ];
        for w in [
            NewBuild::Kept,
            NewBuild::AsksMore(2),
            NewBuild::Unfinished,
            NewBuild::Unreadable,
            NewBuild::HeldForOk,
            NewBuild::StoppedAfterCrashes,
        ] {
            all.push(new_build_line("19 Nov 2026, 20:41", w));
        }
        for w in [
            NotCarried::DevModeOff,
            NotCarried::FolderGone,
            NotCarried::OthersCanWrite,
            NotCarried::AllowedFromCommandLine,
            NotCarried::OutsideDevFolders,
        ] {
            all.push(not_carried(w, "D:\\out"));
        }
        for s in crate::bisect::words::every_string() {
            assert!(!s.to_lowercase().contains("module"), "module in {s:?}");
        }
        for line in &all {
            // The Apps page's rows and the permission dialog's copy has the same guard in
            // hideout-shell (modules_list.rs, permission_dialog.rs): this crate can't see them.
            for bad in ["module", "hash", "enrol", "grant", "sha", "bound"] {
                assert!(!line.to_lowercase().contains(bad), "{bad:?} in {line:?}");
            }
        }
    }
}
