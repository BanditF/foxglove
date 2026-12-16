// SPDX-License-Identifier: MIT
//! The Modules page's rows (docs/hideout-supervisor-ux.md, column **M**): one row per installed
//! module with its name, version, the state in plain words, one main button for the state and
//! **Open**. Generic: the hub hands in what is installed and reads facts; this file names no
//! module (§2.2).
//!
//! Layout (designer review of #1028, #1029): `[mark] Name  version` over the state words; the
//! red warning mark before a row that needs the user, so the warning doesn't rest on colour;
//! those rows first, then the others A–Z, Off last and muted. In safe mode the banner sits above
//! the rows with **Start normally** (§7.10) and **Find the module that breaks Hideout**. While a
//! search runs (#1033) the shell's bar takes the banner's place, the rows say whether each
//! module is on in the round, and Turn on and Turn off are locked.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::time::Instant;

use hideout_panels::state_words;
use hideout_supervisor::data_choice::{DataChoice, DataRule};
use hideout_supervisor::instances::Left;
use hideout_supervisor::words;
use serde_json::Value;

use crate::egui;
use crate::theme::{Rgb, Tokens};

/// An installed module, as the registry has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub id: String,
    pub name: String,
    pub version: String,
    pub enabled: bool,
    /// An `adopted` module (§3): an install the hub registered but did not make. Its row's
    /// version reads "1.2.0 · installed separately" (UX plan #1117: "adopted" is jargon).
    pub adopted: bool,
    /// Developer mode: the module runs from a dev folder and keeps its grants over rebuilds.
    /// Its row's version ends with the **Dev** marker.
    pub dev: bool,
    /// The dev folder it runs from, for the Dev marker's tooltip; None when not known.
    pub dev_folder: Option<String>,
}

/// The marker after an adopted module's version.
pub const ADOPTED: &str = "installed separately";
/// The marker after the version of a module that runs from a dev folder (developer mode).
pub const DEV: &str = "Dev";
/// What a screen reader says for [`DEV`].
pub const DEV_SAID: &str = "dev build";

/// What a row's main button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Does {
    /// The ladder (§7.8): Start again, Start with default settings, Go back, Turn off.
    StartAgain,
    StartDefaults,
    GoBack,
    TurnOff,
    /// Off: Turn on.
    TurnOn,
    /// Needs a newer Hideout: Update Hideout.
    UpdateHub,
    /// Couldn't start: Try again.
    TryAgain,
    /// Withdrawn by its publisher (#1026), on or off: Check for updates.
    CheckUpdates,
    /// Waiting for another module (§7.8): Go to <module>, the root named by
    /// `module.<id>.waiting`.
    GoTo,
    /// Update ready (`update-busy`, §7.6): Force.
    Force,
    /// Update waiting for you (`update-waiting`): Review, which opens the permission dialog
    /// (#1178) on the user's click.
    Review,
    /// A changed app (its file next to Hideout differs from the registered one): Update in
    /// Hideout registers the file again, then the Allow dialog opens.
    UpdateInHideout,
    /// The menu's **Start again** on a row stopped with its Off not saved (#1553): turns the
    /// app on. Not the ladder's [`Does::StartAgain`].
    StartAgainOn,
    /// A running app whose rebuilds are kept ([`Installed::dev`]): Restart.
    Restart,
}

/// The row menu's button (its accessible name is "More actions for <module>").
pub const MORE: &str = "More actions";
/// The menu's first item on the row of an app that can be turned off there
/// ([`Row::can_turn_off`], #1561).
pub const TURN_OFF: &str = "Turn off";
/// The menu's first item on a row stopped with its Off not saved ([`Row::can_start_again`]).
pub const START_AGAIN_ON: &str = "Start again";
/// The menu's item on every row, set apart below [`TURN_OFF`].
pub const REMOVE_MENU: &str = "Remove from Hideout\u{2026}";
/// The confirm's question, for `name`.
pub fn remove_question(name: &str) -> String {
    format!("Remove {name} from Hideout?")
}
/// What Remove does, for the confirm: `adopted` is an install Hideout only registered (made
/// elsewhere); otherwise Hideout's own copy in its `modules` folder goes too. `stored` is
/// whether any secret is saved for the app; None (still asking, or unknown) never claims none.
pub fn remove_detail(adopted: bool, stored: Option<bool>) -> &'static str {
    match (adopted, stored) {
        (true, Some(true)) => "Hideout forgets its permissions and stops it. Hideout also deletes the secrets saved for it. Its own settings and files stay. You can add it again later.",
        (false, Some(true)) => "Hideout forgets its permissions, stops it and deletes the copy Hideout installed. Hideout also deletes the secrets saved for it. Its settings stay. You can add it again later.",
        (true, Some(false)) => "Hideout forgets its permissions and stops it. Its own settings and files stay. You can add it again later.",
        (false, Some(false)) => "Hideout forgets its permissions, stops it and deletes the copy Hideout installed. Its settings stay. You can add it again later.",
        (true, None) => "Hideout forgets its permissions and stops it. Hideout also deletes any secrets saved for it. Its own settings and files stay. You can add it again later.",
        (false, None) => "Hideout forgets its permissions, stops it and deletes the copy Hideout installed. Hideout also deletes any secrets saved for it. Its settings stay. You can add it again later.",
    }
}
/// The confirm's buttons.
pub const REMOVE: &str = "Remove";
pub const CANCEL: &str = "Cancel";
/// The confirm's **Remove** while Delete is picked: the one click says what it does (#1972).
pub const REMOVE_AND_DELETE: &str = "Remove and delete data";
/// The confirm's **Remove** for the data pick `choice`.
pub fn remove_button(choice: DataChoice) -> &'static str {
    match choice {
        DataChoice::Keep => REMOVE,
        DataChoice::Delete => REMOVE_AND_DELETE,
    }
}
/// The two radios of the confirm, exactly as they read and as a screen reader names them.
pub const KEEP_DATA: &str = "Keep my data";
pub const DELETE_DATA: &str = "Delete my data too";
/// The radios' group label, for `name`.
pub fn data_question(name: &str) -> String {
    format!("What should Hideout do with the data {name} saved?")
}
/// The line under **Keep my data**, for `name`.
pub fn keep_detail(name: &str) -> String {
    format!("It stays on this PC. If you add {name} again, it picks up where it left off.")
}
/// The line under **Delete my data too**: `adopted` is an install Hideout only registered, whose
/// own install and files are never touched.
pub fn delete_detail(adopted: bool, name: &str) -> String {
    if adopted {
        format!("Hideout deletes what {name} saved in Hideout's folders. {name}'s own install and files stay, and so do its settings. This can't be undone.")
    } else {
        format!("Hideout deletes what {name} saved in Hideout's folders. Its settings stay. This can't be undone.")
    }
}
/// Why a Delete that was asked for kept the data: its rule could not be read, so nothing was
/// checked. The same words as the supervisor's `DATA_NOT_CHECKED` (a test in the app keeps them
/// equal).
pub const NOT_CHECKED: &str = "Hideout couldn't check that it may delete its data, so it kept it";
/// What stands in place of the radios for an app whose rule for its data can't be read.
pub fn data_cant_read(name: &str) -> String {
    format!("Hideout can't read what {name} says about its data, so its data stays on this PC. If you add {name} again, it can use it again.")
}
/// What stands in place of the radios for an app whose maker says its data always stays.
pub fn data_always_kept(name: &str) -> String {
    format!("{name} keeps its data when it's removed, so it stays on this PC. If you add {name} again, it picks up where it left off.")
}
/// A row whose Remove waits for the module to stop: not clickable until it is gone.
pub const REMOVING: &str = "Removing\u{2026}";
/// The error under a row whose Remove did not work, for `name`. Never the raw error.
pub fn remove_failed(name: &str) -> String {
    format!("Couldn't remove {name}. It may still be running or a file is in use. Try again.")
}
/// [`remove_failed`] when the list of apps in the hub folder `folder` can't be read.
pub fn remove_list_not_read(name: &str, folder: &str) -> String {
    format!(
        "Couldn't remove {name}. Hideout couldn't read its list of apps. {}",
        hideout_router::start_new_list(Path::new(folder))
    )
}
/// [`remove_failed`] when the app is listed and the settings file in `folder` can't be read.
pub fn remove_settings_not_read(name: &str, folder: &str) -> String {
    format!(
        "Couldn't remove {name}. Hideout couldn't read its settings file. Close any program that has hideout.toml in {folder} open, and undo any change you made to it. If that doesn't help, move it out of that folder, which resets Hideout's own settings, such as which apps are on. Then choose Try again."
    )
}
/// The card of an app that was removed while cleanup failed: the button that runs the rest.
pub const FINISH_REMOVING: &str = "Finish removing";

/// The card's steps, for the settings file in `folder`.
fn leftover_steps(l: &Leftover) -> String {
    let folder = &l.folder;
    if l.settings_unread {
        format!("Close any program that has hideout.toml in {folder} open, and undo any change you made to it. If that doesn't help, move it out of that folder, which resets Hideout's own settings, such as which apps are on. Then choose Finish removing.")
    } else if l.adopted {
        format!("Close any program that has hideout.toml in {folder} open. If the file is read-only, turn that off. Then choose Finish removing.")
    } else {
        format!("Close any program or folder window using its files, or Hideout's settings file (hideout.toml in {folder}). If that file is read-only, turn that off. Then choose Finish removing.")
    }
}

/// The line the card shows.
pub fn leftover_line(l: &Leftover) -> String {
    let name = &l.name;
    match l.state {
        LeftoverState::Done => format!("Finished removing {name}."),
        // Only the data is left: the app, its secrets and its record are gone.
        LeftoverState::Shown | LeftoverState::Again if l.data_kept => match &l.data_why {
            DataWhy::NotChecked => format!(
                "{name} was removed, but {NOT_CHECKED}. To delete it, add {name} again, then remove it and pick {DELETE_DATA}. Or choose Close to leave the data on this PC."
            ),
            DataWhy::Link(folder) => format!(
                "{name} was removed. Hideout didn't delete its data, because one of its folders points to another place. If you want the data gone, delete the folder {folder} yourself. That also deletes {name}'s settings. Leave the folders next to it alone: they belong to other apps. Or choose Close."
            ),
            DataWhy::SharedLink => format!(
                "{name} was removed. Hideout didn't delete {name}'s data because a folder it keeps its apps in points somewhere else. Leave the folders around it alone: they belong to other apps. Choose Close to continue."
            ),
            DataWhy::InUse if l.state == LeftoverState::Shown => format!(
                "{name} was removed, but Hideout couldn't delete all of its data because a file is in use. Close any program or folder window using {name}'s files, then choose Finish removing."
            ),
            DataWhy::InUse => format!(
                "Hideout still couldn't delete all of {name}'s data because a file is in use. Close any program or folder window using it, then choose Finish removing. You can also choose Close: {name} stays removed and some of its data stays on this PC."
            ),
        },
        LeftoverState::Again if l.busy => format!(
            "Hideout still couldn't finish cleaning up after {name}, because Hideout was busy. Choose Finish removing in a moment. You can also choose Close: some leftovers may stay on this PC."
        ),
        LeftoverState::Shown if l.busy => format!(
            "{name} was removed, but Hideout was busy and couldn't finish cleaning up. Choose Finish removing in a moment."
        ),
        LeftoverState::Again if l.secrets_kept => format!(
            "Hideout still couldn't finish cleaning up after {name}, because it couldn't delete the secrets saved for it. Choose Finish removing to try again. You can also choose Close: {name} stays removed and its saved secrets may stay on this PC."
        ),
        LeftoverState::Again if l.list_unread => format!(
            "Hideout still couldn't finish cleaning up after {name}, because it couldn't read its list of apps. Close any program that has inventory.json in {} open, and undo any change you made to it. Then choose Finish removing. You can also choose Close: some leftovers may stay on this PC.",
            l.folder
        ),
        LeftoverState::Again => format!(
            "Hideout still couldn't finish cleaning up after {name}. {} You can also choose Close: {name} stays removed and some leftovers stay on this PC.",
            leftover_steps(l)
        ),
        LeftoverState::Shown => {
            let first = if l.settings_unread {
                "Hideout couldn't read its settings file"
            } else if l.adopted {
                "Hideout couldn't update its settings file"
            } else {
                "Hideout couldn't finish cleaning up"
            };
            format!("{name} was removed, but {first}. {}", leftover_steps(l))
        }
    }
}
/// The line under a row whose Turn on did not work after the user's Allow, for `name`. `why` is
/// the supervisor's raw error: it only picks the plain reason and is never shown.
pub fn turn_on_failed(name: Option<&str>, why: &str) -> String {
    let name = name.unwrap_or("this app");
    if why.contains("trust.revoked") || why.contains("withdrawn") {
        format!(
            "Couldn't turn on {name}: its maker withdrew this version. Press {} to look for a new one.",
            words::CHECK_FOR_UPDATES
        )
    } else if why.contains("OK first") {
        format!(
            "Couldn't turn on {name}: it still needs your OK. Press {} to give it.",
            words::named(words::REVIEW_OK)
        )
    } else if why.contains("app-file-unreadable") {
        // The app file is there but could not be read (another program has it open). The
        // user's OK is kept, so the same button is the retry.
        format!(
            "Couldn't turn on {name}: Hideout couldn't read its app file. Try {} again.",
            words::TURN_ON
        )
    } else {
        format!(
            "Couldn't turn on {name}: the app didn't start. Try {} again.",
            words::TURN_ON
        )
    }
}
/// The error's choices: ask again (the confirm shows again), or put the message away.
pub const TRY_AGAIN: &str = "Try again";
pub const CLOSE: &str = "Close";

/// The temporary egui data that asks the list to give one app's row the keyboard focus and
/// bring it into view (a `String`, the app's id).
pub fn focus_row_id() -> egui::Id {
    egui::Id::new("hub.modules.focus_row")
}

/// Like [`focus_row_id`], for a way in that an app's own button opened: the row's **Open** takes
/// the focus, never a button that acts, so a held or doubled Enter turns nothing off.
pub fn focus_open_id() -> egui::Id {
    egui::Id::new("hub.modules.focus_open")
}

/// Where a Remove from Hideout stands for one row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Removal {
    /// Stopping, then removed; the row stays, grey and not clickable, until the list drops it.
    Removing,
    /// It did not work: the row stays with the error under it.
    Failed,
    /// It did not work because the list of apps in this hub folder can't be read.
    ListNotRead(String),
    /// It did not work because the settings file in this hub folder can't be read.
    SettingsNotRead(String),
}

/// What the hub folder says after a Remove (or Finish removing) did not work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoveFailure {
    /// The app is still listed and nothing more is known.
    Kept,
    /// The list of apps can't be read.
    ListNotRead { folder: String },
    /// The app is listed and the settings file can't be read.
    SettingsNotRead { folder: String },
    /// The app's record is gone; the cleanup after it failed.
    Gone {
        folder: String,
        settings_unread: bool,
    },
    /// Not every secret saved for the app could be deleted. Only Finish removing says it.
    SecretsKept,
    /// The app's record is gone; the cleanup after it could not finish because Hideout was
    /// saving its list of apps.
    Busy { folder: String },
    /// The app is removed, its secrets too; the data the user asked to delete could not all be
    /// deleted and stays. Finish removing tries the delete again.
    DataKept { folder: String, why: DataWhy },
}

/// Why an app's data was kept after the user asked to delete it. `InUse` also stands for the
/// rare "installed again" and "running" refusals: Finish removing settles those.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DataWhy {
    /// A file is in use, or the delete failed otherwise: Finish removing tries again.
    #[default]
    InUse,
    /// What the app's maker says about its data could not be read, so nothing was checked and
    /// nothing deleted; a retry would give the same answer. Nothing to retry.
    NotChecked,
    /// The app's own folder is a link (a junction or shortcut folder): nothing is deleted
    /// through it. The path is that folder, which holds its settings too. Nothing to retry.
    Link(String),
    /// A folder that holds other apps' folders too is a link: no path is named, so no card can
    /// point the user at it. Nothing to retry.
    SharedLink,
}

impl DataWhy {
    /// Whether Finish removing can still do something about it.
    pub fn can_retry(&self) -> bool {
        matches!(self, DataWhy::InUse)
    }
}

/// A removed app whose cleanup is not finished: a card of its own, since its row goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leftover {
    /// The name and kind the app had when the user confirmed the Remove.
    pub name: String,
    pub adopted: bool,
    /// The hub folder.
    pub folder: String,
    pub settings_unread: bool,
    /// The last Finish removing could not read the list of apps.
    pub list_unread: bool,
    /// The last Finish removing could not delete the saved secrets.
    pub secrets_kept: bool,
    /// The last try could not finish because Hideout was busy.
    pub busy: bool,
    /// Everything but deleting the app's data worked: Finish removing only retries the delete.
    pub data_kept: bool,
    /// Why, when `data_kept`.
    pub data_why: DataWhy,
    /// What the user chose for the app's data when confirming; Finish removing carries it.
    pub choice: DataChoice,
    pub state: LeftoverState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeftoverState {
    /// Just failed.
    Shown,
    /// Finish removing failed again.
    Again,
    /// Finish removing worked: the success line.
    Done,
}

/// The cards, by module id.
pub type Leftovers = BTreeMap<String, Leftover>;

/// The one-step confirm of Remove from Hideout: the menu only [`RemoveAsk::ask`]s, nothing is
/// removed until [`RemoveAsk::confirm`] answers for the same module.
#[derive(Debug, Default)]
pub struct RemoveAsk {
    asked: Option<String>,
    /// Whether a secret is saved for the app asked about; None: not (yet) known.
    stored: Option<bool>,
    states: BTreeMap<String, Removal>,
    /// Name and kind of each app whose Remove was confirmed: its row may be gone when the
    /// failure arrives.
    confirmed: BTreeMap<String, (String, bool)>,
    leftovers: Leftovers,
    /// A Turn on that did not work, by module id: the plain line for the row.
    turn_on: BTreeMap<String, String>,
    /// What the user picked for the data of the app asked about: Keep until they pick Delete,
    /// kept across a failed Remove's Try again (it is a retry, not a new question) and put back
    /// to Keep by Cancel.
    choice: DataChoice,
    /// What the app asked about allows ([`DataRule`]): only `Asks` offers the choice; for the
    /// others nothing but Keep is ever sent.
    rule: DataRule,
    /// The choice each confirmed Remove went with, for its card.
    confirmed_choice: BTreeMap<String, DataChoice>,
}

impl RemoveAsk {
    /// The menu item (or Try again): the confirm shows for `id` (replacing another's), and an
    /// earlier error of that row goes, as do earlier success lines.
    pub fn ask(&mut self, id: &str) {
        // A row whose Remove failed (the states that offer Try again) is asked again: the pick it
        // had stays. Any other question starts at Keep.
        let retry = matches!(
            self.states.remove(id),
            Some(Removal::Failed | Removal::ListNotRead(_) | Removal::SettingsNotRead(_))
        );
        self.leftovers.retain(|_, l| l.state != LeftoverState::Done);
        self.choice = match self.confirmed_choice.get(id) {
            Some(c) if retry => *c,
            _ => DataChoice::Keep,
        };
        self.asked = Some(id.into());
        self.stored = None;
        self.rule = DataRule::Asks;
    }
    /// What the app asked about allows; taken only while `id`'s confirm shows.
    pub fn set_rule(&mut self, id: &str, rule: DataRule) {
        if self.asked.as_deref() == Some(id) {
            self.rule = rule;
            if rule != DataRule::Asks {
                self.choice = DataChoice::Keep;
            }
        }
    }
    pub fn rule(&self) -> DataRule {
        self.rule
    }
    /// The user's pick for the data of the app asked about; ignored where no choice is offered.
    pub fn set_choice(&mut self, choice: DataChoice) {
        if self.rule == DataRule::Asks {
            self.choice = choice;
        }
    }
    pub fn choice(&self) -> DataChoice {
        self.choice
    }
    /// The answer to "is a secret saved for `id`"; taken only while `id`'s confirm shows.
    pub fn set_stored(&mut self, id: &str, stored: Option<bool>) {
        if self.asked.as_deref() == Some(id) {
            self.stored = stored;
        }
    }
    pub fn stored(&self) -> Option<bool> {
        self.stored
    }
    /// What the confirmed app is called and whether it is adopted.
    pub fn capture(&mut self, id: &str, name: &str, adopted: bool) {
        self.confirmed.insert(id.into(), (name.into(), adopted));
    }
    /// A Remove that went to the supervisor.
    pub fn set(&mut self, id: &str, r: Removal) {
        self.states.insert(id.into(), r);
    }
    /// A Remove that did not work. `row` is the app's name and kind as listed now, used only
    /// when none was captured; with neither, the app counts as adopted (no file is deleted).
    pub fn failed(&mut self, id: &str, row: Option<(String, bool)>, why: RemoveFailure) {
        let state = match why {
            RemoveFailure::Kept | RemoveFailure::SecretsKept => Removal::Failed,
            RemoveFailure::ListNotRead { folder } => Removal::ListNotRead(folder),
            RemoveFailure::SettingsNotRead { folder } => Removal::SettingsNotRead(folder),
            RemoveFailure::Gone {
                folder,
                settings_unread,
            } => self.leave_card(id, row, folder, settings_unread, false),
            RemoveFailure::Busy { folder } => self.leave_card(id, row, folder, false, true),
            RemoveFailure::DataKept { folder, why } => {
                let state = self.leave_card(id, row, folder, false, false);
                if let Some(l) = self.leftovers.get_mut(id) {
                    l.data_kept = true;
                    l.data_why = why;
                }
                state
            }
        };
        self.states.insert(id.into(), state);
    }
    /// The card of an app whose record went, and where that leaves its row.
    fn leave_card(
        &mut self,
        id: &str,
        row: Option<(String, bool)>,
        folder: String,
        settings_unread: bool,
        busy: bool,
    ) -> Removal {
        let (name, adopted) = self
            .confirmed
            .get(id)
            .cloned()
            .or(row)
            .unwrap_or_else(|| (id.into(), true));
        self.leftovers.insert(
            id.into(),
            Leftover {
                name,
                adopted,
                folder,
                settings_unread,
                list_unread: false,
                secrets_kept: false,
                busy,
                data_kept: false,
                data_why: DataWhy::default(),
                choice: self.confirmed_choice.get(id).copied().unwrap_or_default(),
                state: LeftoverState::Shown,
            },
        );
        // A row that still shows waits for the list to drop it.
        Removal::Removing
    }
    /// What Finish removing came to.
    pub fn finished(&mut self, id: &str, outcome: Result<(), RemoveFailure>) {
        let Some(l) = self.leftovers.get_mut(id) else {
            return;
        };
        match outcome {
            Ok(()) => {
                l.state = LeftoverState::Done;
                self.confirmed_choice.remove(id);
            }
            Err(RemoveFailure::Gone {
                settings_unread, ..
            }) => {
                l.settings_unread = settings_unread;
                (l.list_unread, l.secrets_kept, l.busy) = (false, false, false);
                l.data_kept = false;
                l.state = LeftoverState::Again;
            }
            Err(RemoveFailure::ListNotRead { .. }) => {
                (l.list_unread, l.secrets_kept, l.busy) = (true, false, false);
                l.data_kept = false;
                l.state = LeftoverState::Again;
            }
            Err(RemoveFailure::SecretsKept) => {
                (l.list_unread, l.secrets_kept, l.busy) = (false, true, false);
                l.data_kept = false;
                l.state = LeftoverState::Again;
            }
            Err(RemoveFailure::Busy { .. }) => {
                (l.list_unread, l.secrets_kept, l.busy) = (false, false, true);
                l.data_kept = false;
                l.state = LeftoverState::Again;
            }
            Err(RemoveFailure::DataKept { why, .. }) => {
                (l.list_unread, l.secrets_kept, l.busy) = (false, false, false);
                l.data_kept = true;
                l.data_why = why;
                l.state = LeftoverState::Again;
            }
            Err(why) => self.listed_again(id, &why),
        }
    }
    /// A new list shows `id` while it has a card: the card and the row's state go only when
    /// the saved list holds the app again (`now`). A list read earlier drops nothing.
    pub fn listed_again(&mut self, id: &str, now: &RemoveFailure) {
        if matches!(
            now,
            RemoveFailure::Kept | RemoveFailure::SettingsNotRead { .. }
        ) && self.leftovers.remove(id).is_some()
        {
            self.states.remove(id);
        }
    }
    /// The card's Close.
    pub fn close_leftover(&mut self, id: &str) {
        self.leftovers.remove(id);
        self.confirmed_choice.remove(id);
    }
    pub fn leftovers(&self) -> &Leftovers {
        &self.leftovers
    }
    /// Puts a row's Remove state away (the error's Close).
    pub fn clear(&mut self, id: &str) {
        self.states.remove(id);
    }
    pub fn state(&self, id: &str) -> Option<Removal> {
        match self.leftovers.get(id) {
            Some(l) if l.state != LeftoverState::Done => Some(Removal::Removing),
            _ => self.states.get(id).cloned(),
        }
    }
    /// Keeps the states of modules still listed (a removed module's row is gone). The cards
    /// stay.
    pub fn retain_listed(&mut self, listed: impl Fn(&str) -> bool) {
        self.states.retain(|id, _| listed(id));
        // A pick is kept only for a Remove that is still open: failed (Try again) or with a card.
        self.confirmed_choice
            .retain(|id, _| self.states.contains_key(id) || self.leftovers.contains_key(id));
        self.turn_on.retain(|id, _| listed(id));
    }
    /// A Turn on that did not work: the row says so until the next try.
    pub fn set_turn_on_failed(&mut self, id: &str, line: String) {
        self.turn_on.insert(id.into(), line);
    }

    /// Puts a row's Turn on or Turn off line away (the next try, or it worked).
    pub fn clear_turn_on_failed(&mut self, id: &str) {
        self.turn_on.remove(id);
    }
    pub fn turn_on_line(&self, id: &str) -> Option<&str> {
        self.turn_on.get(id).map(String::as_str)
    }
    /// The module whose confirm shows.
    pub fn pending(&self) -> Option<&str> {
        self.asked.as_deref()
    }
    /// Cancel: the question and the pick go (the next ask starts at Keep).
    pub fn cancel(&mut self) {
        if let Some(id) = self.asked.take() {
            self.confirmed_choice.remove(&id);
        }
        self.stored = None;
        self.rule = DataRule::Asks;
        self.choice = DataChoice::Keep;
    }
    /// The pick `id`'s confirm went with (Keep unless Delete was picked), for its Remove and its
    /// Finish removing.
    pub fn confirmed_choice(&self, id: &str) -> DataChoice {
        self.confirmed_choice.get(id).copied().unwrap_or_default()
    }
    /// The confirm's Remove for `id`: `true` once, and only when that module was asked about.
    pub fn confirm(&mut self, id: &str) -> bool {
        if self.asked.as_deref() == Some(id) {
            self.asked = None;
            self.stored = None;
            self.confirmed_choice.insert(id.into(), self.choice);
            return true;
        }
        false
    }
}

/// A row's one main button (never two on a row).
#[derive(Clone, Debug, PartialEq)]
pub struct Primary {
    pub label: String,
    pub does: Does,
}

/// The line where safe mode hid a row's button (#1517): the button would start nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// A button that starts the app: Start again, Start with default settings, Try again.
    Start,
    /// Go back.
    Back,
}

impl Held {
    /// The line in place of `does` on a held app; `None` for a button that still works.
    fn of(does: Does) -> Option<Held> {
        match does {
            Does::StartAgain | Does::StartDefaults | Does::TryAgain => Some(Held::Start),
            Does::GoBack => Some(Held::Back),
            _ => None,
        }
    }

    /// The words; `search` while the search bar offers Stop finding ([`Top::locked`]).
    pub fn line(self, search: bool) -> &'static str {
        match self {
            Held::Start => words::held_start(search),
            Held::Back => words::held_back(search),
        }
    }
}

/// A row narrower than this has its buttons under the text: beside them the name and version
/// have no room. It covers the main window at its minimum; the width alone decides, so a button
/// keeps its id, and the focus, when its label changes.
const ROW_STACK_BELOW: f32 = 440.0;
/// The least a cut name keeps beside the version; with less, the version goes under it.
const NAME_MIN: f32 = 120.0;

/// One drawn row.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub version: String,
    /// What a screen reader says for the version: "version 0.1.0, installed separately" (some
    /// readers say "dot" for the visible middle dot).
    pub version_said: String,
    /// The Dev marker's tooltip and accessible description; None for an app not in a dev folder.
    pub dev_said: Option<String>,
    /// What the shell announces once when a rebuild restart finishes; None otherwise.
    pub rebuilt_said: Option<String>,
    /// What the shell announces once after a turn-off restarted the app to apply it, or
    /// stopped it because it couldn't be restarted, or after **Restart** (done or refused);
    /// None otherwise. Never with `rebuilt_said`.
    pub restarted_said: Option<String>,
    /// The state in plain words (never an id).
    pub state: String,
    /// It needs the user (stopped, couldn't start or install, needs a newer Hideout): the red
    /// mark before the name, the state in the danger colour, and the top of the list.
    pub stopped: bool,
    /// Off: last in the list, muted.
    pub off: bool,
    /// The row's accessible name: "Art, stopped after 5 crashes".
    pub label: String,
    /// The main button for the state; Open is always there besides.
    pub primary: Option<Primary>,
    /// An install Hideout registered but did not make: Remove only forgets it (the confirm's
    /// words say so).
    pub adopted: bool,
    /// A Remove in progress or failed ([`Removal`]).
    pub removal: Option<Removal>,
    /// A Turn on that did not work: one plain line under the row.
    pub turn_on_note: Option<String>,
    /// A withdrawn row's Check for updates (`module.<id>.check`): the muted line under the
    /// row ("Checking Art's source\u{2026}", nothing newer, couldn't check); None before a check
    /// and once a new version moves the row on. On a running dev app, why its Restart did
    /// nothing (`module.<id>.restart_refused`).
    pub check_note: Option<String>,
    /// A check is running and the button is disabled. A withdrawn row's reads
    /// "Checking\u{2026}"; the **Try again** of a look at an earlier copy (#1534) keeps its
    /// words and can still have the focus.
    pub checking: bool,
    /// A Turn on or Turn off waits for the settings file (#1553): see [`saving_words`].
    pub saving: bool,
    /// The state line is drawn in the attention colour (#1534): an earlier copy may run, or
    /// the app was started again because Hideout couldn't reconnect to it.
    pub attention: bool,
    /// Safe mode holds the app (`module.<id>.held`) and its button would start nothing: no
    /// `primary`, this line under the row instead (#1517).
    pub held: Option<Held>,
    /// The app is on and running, starting, waiting, not running yet or restarting after a
    /// crash: the row's menu offers **Turn off** (#1561). Not during an update or a planned
    /// restart; a stopped row has its own button instead.
    pub can_turn_off: bool,
    /// The app is stopped and its Off isn't saved (`module.<id>.off`, #1553): never drawn as
    /// Off. Its line is set by [`off_unsaved_words`].
    pub off_unsaved: Option<words::OffUnsaved>,
    /// The row's menu offers **Start again** ([`Does::StartAgainOn`]), apart from Remove.
    pub can_start_again: bool,
}

/// What a click on the page asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Click {
    /// **Open** on a row: the module's page.
    Open(String),
    /// A row's main button.
    Primary(String, Does),
    /// The row's **...** menu, **Remove from Hideout...**: only asks; nothing is removed.
    AskRemove(String),
    /// The confirm's **Remove**: the one click that removes.
    Remove(String),
    /// A radio of the confirm: the user's pick for the app's data. Only a pick, nothing is
    /// removed.
    PickData(DataChoice),
    /// The confirm's **Cancel** (or Escape).
    CancelRemove,
    /// The error under a row: put it away.
    DismissRemove(String),
    /// A removed app's card: **Finish removing**.
    FinishRemove(String),
    /// A removed app's card: **Close** (or Escape).
    DismissLeftover(String),
    /// The safe-mode banner's **Start normally**.
    StartNormally,
    /// The banner's **Find the module that breaks Hideout** (or "Check whether <Module> …").
    FindCulprit,
    /// The banner's **Copy diagnostics** (no module would start: it's Hideout itself).
    CopyDiagnostics,
}

/// The safe-mode banner's link to the search (#1033).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Find<'a> {
    /// No search in this hub: the greyed link with "Comes in a later Hideout.".
    Later,
    /// The link's words.
    Link(&'a str),
    /// No module would start: no link; the line says it's Hideout itself, with Copy
    /// diagnostics · Start normally.
    Nothing,
}

/// The safe-mode banner: its line, a line after a search stopped, the search's link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Banner<'a> {
    pub line: &'a str,
    /// "Stopped finding. Nothing changed."
    pub note: Option<&'a str>,
    pub find: Find<'a>,
}

/// What sits above the rows, and whether the rows' Turn on / Turn off are locked (a search).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Top<'a> {
    pub banner: Option<Banner<'a>>,
    pub locked: bool,
    /// The module whose Remove confirm shows under its row ([`RemoveAsk`]).
    pub remove: Option<&'a str>,
    /// Whether a secret is saved for that module ([`RemoveAsk::stored`]).
    pub stored: Option<bool>,
    /// What the confirm's radios show picked ([`RemoveAsk::choice`]); Keep unless the user
    /// picked Delete.
    pub choice: DataChoice,
    /// Why the confirm offers no choice ([`RemoveAsk::rule`]): `Keeps` (its maker keeps the data)
    /// or `CantRead` (its rule can't be read, so the data stays); `None` shows the radios.
    pub no_choice: Option<DataRule>,
    /// The cards of removed apps whose cleanup is not finished ([`RemoveAsk::leftovers`]).
    pub leftovers: Option<&'a Leftovers>,
    /// Whether this hub can remove a module (a supervisor runs); without one the menu is not
    /// offered.
    pub can_remove: bool,
}

/// An on app's row with entries Hideout keeps running (slice 8 F15): "On, Web page running"
/// (a middle dot on screen), on the row and in its accessible name. Other states keep theirs.
pub fn host_words(r: &mut Row, running: &[String]) {
    if running.is_empty() || r.state != "On" {
        return;
    }
    let line = crate::host_strip::row_running(&r.state, running);
    r.label = words::row_label(&r.name, &line.replace(" \u{b7} ", ", "));
    r.state = line;
}

/// A row's words during a search (#1033): `on` is `Some(true)` for a module on in this round,
/// `Some(false)` off for it, `None` not in the search. Rows that need the user keep theirs; an
/// Off row is not part of the search.
pub fn search_words(r: &mut Row, on: Option<bool>) {
    use hideout_supervisor::bisect::words as w;
    if r.stopped {
        return;
    }
    let state = match (r.off, on) {
        (true, _) => w::NOT_IN_SEARCH,
        (false, Some(true)) => w::ON_IN_ROUND,
        (false, Some(false)) => w::OFF_FOR_ROUND,
        (false, None) => return,
    };
    r.state = state.into();
    r.attention = false;
    r.label = words::row_label(&r.name, state);
}

/// The row while its Turn on or Turn off waits for the settings file (#1553): "Saving\u{2026}",
/// and its button keeps its place and does nothing. Nothing is drawn as saved or as refused.
pub fn saving_words(r: &mut Row) {
    let saving = crate::dev_settings::SAVING;
    r.saving = true;
    r.checking = true;
    r.state = saving.into();
    r.label = words::row_label(&r.name, saving);
    r.stopped = false;
    r.attention = false;
    r.can_turn_off = false;
    r.can_start_again = false;
    r.turn_on_note = None;
}

/// The row of an app that is on, whose file changed under "Keep my OK" (#1465): it runs with what
/// carried over, and Review... opens the Allow dialog for the rest. Only a plain On row changes;
/// anything that needs the user more (stopped, off, restarting) keeps its own words.
pub fn kept_changed_words(r: &mut Row) {
    if r.stopped || r.off || r.state != "On" {
        return;
    }
    r.state = words::ON_CHANGED_KEPT.into();
    r.label = words::row_label(&r.name, words::ON_CHANGED_KEPT);
    r.primary = Some(Primary {
        label: words::REVIEW_OK.into(),
        does: Does::Review,
    });
}

/// The row of a dev-folder app whose own file differs from Hideout's copy, after
/// [`row_changed_older`] was told it changed (`older`: as there). Its line says so and its
/// button is **Update in Hideout**, also while it runs: the press turns it off first. A row
/// that needs something else of the user keeps its own words.
pub fn app_file_changed_words(r: &mut Row, older: Option<&str>) {
    use hideout_supervisor::words as w;
    if r.removal.is_some() || r.held.is_some() || r.off_unsaved.is_some() {
        return;
    }
    let label = older.map_or_else(|| w::UPDATE_IN_HIDEOUT.to_string(), w::go_back);
    let runs = [w::CHANGED_TURN_OFF_FIRST, w::OLDER_TURN_OFF_FIRST].contains(&r.state.as_str());
    match r.primary.as_ref().map(|p| p.does) {
        Some(Does::TurnOff) if runs => {
            r.state = "On".into();
            r.primary = primary(&label, Does::UpdateInHideout);
        }
        Some(Does::UpdateInHideout) => {
            if [w::off_changed(), w::off_older()].contains(&r.state) {
                r.state = "Off".into();
            }
        }
        _ => return,
    }
    r.label = words::row_label(&r.name, &r.state);
    r.check_note = Some(words::app_file_changed(&label));
}

/// The row of a dev-folder app whose own file can't be used: `line` under it, nothing else
/// changed.
pub fn app_file_unreadable_words(r: &mut Row, line: &str) {
    if r.removal.is_none() {
        r.check_note = Some(line.to_string());
    }
}

/// The line under a row stopped with its Off not saved (#1553); a line already there (a refused
/// Start again) stays in its place. `folder`: Hideout's own folder.
pub fn off_unsaved_words(r: &mut Row, folder: &str) {
    if let Some(why) = r.off_unsaved.filter(|w| *w != words::OffUnsaved::Saving) {
        r.turn_on_note
            .get_or_insert_with(|| words::off_unsaved_line(why, folder));
    }
}

/// Turn on, Turn off, Update in Hideout and Restart: the buttons a search locks.
fn toggles(d: Does) -> bool {
    matches!(
        d,
        Does::TurnOn | Does::TurnOff | Does::UpdateInHideout | Does::Restart
    )
}

/// Seconds left of a `restarting` module's backoff, counted from when its
/// `module.<id>.restart` fact was first seen (as the crash bar counts).
#[derive(Default)]
pub struct Restarts(HashMap<String, (Value, Instant)>);

impl Restarts {
    /// (seconds left, crash number) for the module's restart fact, or `None` without one.
    pub fn left(&mut self, id: &str, fact: Option<&Value>, now: Instant) -> Option<(u64, usize)> {
        let Some(v) = fact.filter(|v| !v.is_null()) else {
            self.0.remove(id);
            return None;
        };
        let e = self.0.entry(id.to_string()).or_insert((v.clone(), now));
        if e.0 != *v {
            *e = (v.clone(), now);
        }
        let delay = v.get("delay_s").and_then(Value::as_u64).unwrap_or(0);
        let k = v.get("crash").and_then(Value::as_u64).unwrap_or(1) as usize;
        let gone = now.saturating_duration_since(e.1).as_secs();
        Some((delay.saturating_sub(gone).min(60), k))
    }
}

/// Whether the menu of an app that is on offers [`TURN_OFF`] in `state`: also while it is on
/// but not running yet, and while it restarts after a crash (`counted`: it has a restart
/// fact). Not while a swap or a planned restart is under way.
pub fn offers_turn_off(state: Option<&str>, counted: bool) -> bool {
    match state {
        None | Some("running" | "starting" | "waiting" | "idle") => true,
        Some("restarting") => counted,
        _ => false,
    }
}

fn primary(label: &str, does: Does) -> Option<Primary> {
    Some(Primary {
        label: label.into(),
        does,
    })
}

/// The row for a module from its facts (`fact` takes the full fact name). `restart` is
/// [`Restarts::left`]'s answer for it. A waiting module's root isn't named without the list
/// ([`row_in`]).
pub fn row(
    m: &Installed,
    fact: &dyn Fn(&str) -> Option<Value>,
    restart: Option<(u64, usize)>,
) -> Row {
    row_in(m, &[], fact, restart)
}

/// [`row`] with the installed list, so "Waiting for <module>" names the root by its name (never
/// its id; a root not in the list reads "Waiting for another module").
pub fn row_in(
    m: &Installed,
    all: &[Installed],
    fact: &dyn Fn(&str) -> Option<Value>,
    restart: Option<(u64, usize)>,
) -> Row {
    row_changed(m, all, fact, restart, false)
}

/// [`row_in`] for an app whose file next to Hideout differs from the registered one
/// (`changed`, from the page's scan; only an installed-separately app can be changed). The
/// changed state wins over On, Off, "Waits for your OK" and the missing-program and
/// other-version sentences, and its one button is **Update in Hideout**. Every other state
/// keeps its own words (withdrawn, safe mode, starting, waiting, updating, quarantined,
/// crashed, couldn't start, needs a newer Hideout). The words are never the store update's.
pub fn row_changed(
    m: &Installed,
    all: &[Installed],
    fact: &dyn Fn(&str) -> Option<Value>,
    restart: Option<(u64, usize)>,
    changed: bool,
) -> Row {
    row_changed_older(m, all, fact, restart, changed, None)
}

/// [`row_changed`] that also knows when the changed file is an older version than the one
/// Hideout holds (`older` is that file's version): its words go back instead of update (gap 7).
/// While the app runs, the one button is Turn off; Update in Hideout (or Go back to <version>)
/// comes once it is off, never before.
pub fn row_changed_older(
    m: &Installed,
    all: &[Installed],
    fact: &dyn Fn(&str) -> Option<Value>,
    restart: Option<(u64, usize)>,
    changed: bool,
    older: Option<&str>,
) -> Row {
    let changed = changed && m.adopted;
    // The button and the words of a changed app that is stopped: update, or go back.
    let update_main = || match older {
        Some(v) => primary(&words::go_back(v), Does::UpdateInHideout),
        None => primary(words::UPDATE_IN_HIDEOUT, Does::UpdateInHideout),
    };
    let changed_said = || match older {
        Some(_) => words::OLDER_FILE_FOUND.to_string(),
        None => words::CHANGED_SINCE_ADDED.to_string(),
    };
    let get =
        |k: &str| fact(&format!("module.{}.{k}", m.id)).and_then(|v| v.as_str().map(String::from));
    let state = get("state");
    // The version its publisher withdrew, while the router's fact says so (#1026).
    let withdrawn = fact(&format!("module.{}.revoked", m.id))
        .and_then(|v| v.get("version").and_then(Value::as_str).map(String::from));
    let safe_mode = fact("hub.safe_mode").and_then(|v| v.as_bool()) == Some(true);
    // Safe mode holds this app back (#1517): nothing here would start it.
    let held = fact(&format!("module.{}.held", m.id)).and_then(|v| v.as_bool()) == Some(true);
    // The adopted failures with their one sentence (missing program, another version).
    let sentence = state.as_deref() == Some("install-failed")
        && matches!(get("failed").as_deref(), Some("missing" | "version"))
        && get("reason").is_some();
    // A restart that applied a turn-off finished (`module.<id>.restarted`), or one after
    // Hideout couldn't reconnect to the app did (`module.<id>.relaunched`, #1534): the clock
    // time, or no time when it is not known (the fact is then `true`; never shown as 00:00 or
    // blank).
    let clock = |k: &str| {
        fact(&format!("module.{}.{k}", m.id))
            .filter(|v| !v.is_null())
            .map(|v| v.as_str().filter(|t| !t.is_empty()).map(String::from))
    };
    let restarted = clock("restarted");
    let restarted_line = restarted
        .as_ref()
        .map(|at| words::restarted_row(at.as_deref()));
    let relaunched = clock("relaunched");
    let relaunched_line = relaunched
        .as_ref()
        .map(|at| words::relaunched_row(at.as_deref()));
    // The user's Restart finished (`module.<id>.hand_restarted`), or did nothing and says why
    // (`module.<id>.restart_refused`).
    let by_hand = clock("hand_restarted");
    let by_hand_line = by_hand
        .as_ref()
        .map(|at| words::hand_restarted_row(at.as_deref()));
    let refused = get("restart_refused").filter(|_| state.as_deref() == Some("running"));
    // #1534: a copy from before a Hideout restart that was neither taken back nor ended
    // (`module.<id>.earlier`): why, or "checking" while Hideout looks again. A reason not known
    // here reads as not checked.
    let earlier = get("earlier");
    let why = earlier
        .as_deref()
        .and_then(Left::from_id)
        .unwrap_or(Left::Unchecked);
    let looking = earlier.as_deref() == Some("checking");
    let not_started =
        state.as_deref() == Some("install-failed") && get("failed").as_deref() == Some("earlier");
    // A withdrawn row's check, said on the row itself (the same words as the module's page).
    let check = get("check");
    let checking = check.as_deref() == Some("checking");
    let check_button = || {
        let label = if checking {
            words::CHECKING
        } else {
            words::CHECK_FOR_UPDATES
        };
        primary(label, Does::CheckUpdates)
    };
    // Stopped, and its Off isn't saved (#1553): before every branch that could read Off.
    let off_unsaved = get("off")
        .filter(|_| matches!(state.as_deref(), None | Some("off")))
        .map(|v| words::OffUnsaved::from_id(&v));
    let (words, stopped, main) = match state.as_deref() {
        _ if off_unsaved.is_some() => (
            words::STOPPED_OFF_UNSAVED.into(),
            true,
            primary(TURN_OFF, Does::TurnOff),
        ),
        Some("revoked") => (
            words::withdrawn_row(withdrawn.as_deref().unwrap_or(&m.version)),
            true,
            check_button(),
        ),
        // Turned off after the withdrawal: no Turn on, Check for updates instead.
        None | Some("off") if !m.enabled && withdrawn.is_some() => (
            words::off_withdrawn(withdrawn.as_deref().unwrap_or(&m.version)),
            false,
            check_button(),
        ),
        // Off, and an earlier copy may still run: Update waits (it would go on under a program
        // that runs), and Turn on looks again first.
        None | Some("running") | Some("off")
            if earlier.is_some() && (!m.enabled || state.as_deref() == Some("off")) =>
        {
            (
                words::EARLIER_OFF_ROW.into(),
                false,
                primary(words::TURN_ON, Does::TurnOn),
            )
        }
        // Turned off here, and the program hasn't ended yet: nothing to press until it has.
        Some("running") if changed && !m.enabled => (words::TURNING_OFF.into(), false, None),
        // Off but changed: still an Off row; Turn on would only end in a refusal.
        None | Some("running") | Some("off") if changed && !m.enabled => (
            match older {
                Some(_) => words::off_older(),
                None => words::off_changed(),
            },
            false,
            update_main(),
        ),
        None | Some("running") | Some("off") if !m.enabled => (
            "Off".to_string(),
            false,
            primary(words::TURN_ON, Does::TurnOn),
        ),
        None if safe_mode => ("On \u{b7} not started in safe mode".into(), false, None),
        // It runs: the one button is Turn off, and Update in Hideout comes when it is off.
        None | Some("running" | "starting" | "waiting" | "idle") if changed => (
            match older {
                Some(_) => words::OLDER_TURN_OFF_FIRST.into(),
                None => words::CHANGED_TURN_OFF_FIRST.into(),
            },
            false,
            primary(TURN_OFF, Does::TurnOff),
        ),
        // A rebuild restart finished (`module.<id>.rebuilt` is the clock time) until the next
        // state change. So for a restart that applied a turn-off, and for one after Hideout
        // couldn't reconnect; one line shows at a time.
        None | Some("running") => (
            match (
                restarted_line
                    .as_ref()
                    .or(relaunched_line.as_ref())
                    .or(by_hand_line.as_ref()),
                get("rebuilt").filter(|t| !t.is_empty()),
            ) {
                (Some(line), _) => line.clone(),
                (None, Some(at)) => words::rebuilt_row(&at),
                (None, None) => "On".into(),
            },
            false,
            // Only an app that is on and really runs, and whose rebuilds are kept.
            primary(words::RESTART, Does::Restart)
                .filter(|_| m.dev && m.enabled && state.as_deref() == Some("running")),
        ),
        Some("starting") => ("Starting\u{2026}".into(), false, None),
        Some("updating") => (words::UPDATING.into(), false, None),
        // Root cause once (§7.8): the root's name and Go to it; never red, never first.
        Some("waiting") => {
            let root = get("waiting")
                .and_then(|r| all.iter().find(|i| i.id == r))
                .map(|i| i.name.clone());
            match root {
                Some(r) => (
                    words::waiting_for(&r),
                    false,
                    primary(&words::go_to(&r), Does::GoTo),
                ),
                None => (state_words("waiting").to_string(), false, None),
            }
        }
        Some("update-busy") => (
            words::UPDATE_READY.into(),
            false,
            primary(words::FORCE, Does::Force),
        ),
        Some("update-waiting") => (
            words::UPDATE_WAITING.into(),
            false,
            primary(words::REVIEW, Does::Review),
        ),
        Some("quarantined") => (
            words::quarantined_title(&m.name),
            true,
            primary(words::START_AGAIN, Does::StartAgain),
        ),
        Some("restarting") => {
            // A restart fact means a crash restart (counted); a planned exit publishes none.
            let text = match restart {
                Some((secs, k)) => words::restarting_row(secs, k),
                None => words::RESTARTING_PLANNED.into(),
            };
            (text, false, None)
        }
        Some("crash-stopped") | Some("crash-looped") => {
            // The ladder's step, worded as the stopped card's main button.
            let step = words::Recovery::from_id(get("recovery").as_deref());
            let previous = get("previous");
            let does = match (step, previous.is_some()) {
                (words::Recovery::StartAgain, _) => Does::StartAgain,
                (words::Recovery::Defaults, _) => Does::StartDefaults,
                (words::Recovery::GoBack, true) => Does::GoBack,
                (words::Recovery::GoBack, false) | (words::Recovery::Last, _) => Does::TurnOff,
            };
            let label = step.button(&m.name, previous.as_deref());
            (words::STOPPED.into(), true, primary(&label, does))
        }
        // Not started beside an earlier copy (#1534). Try again looks once more; while it
        // does, the row keeps its place and its button.
        Some("install-failed") if not_started => (
            if looking {
                words::CHECKING_EARLIER.into()
            } else {
                words::earlier_row(why)
            },
            true,
            primary(words::TRY_AGAIN, Does::TryAgain),
        ),
        // Refused (program missing, another version, or only the OK) and changed: the update is
        // what fixes it. Still red and first, the app is not running.
        Some("install-failed")
            if changed && (sentence || get("failed").as_deref() == Some("ok")) =>
        {
            (changed_said(), true, update_main())
        }
        // An adopted module whose program is missing, or that says another version than it was
        // registered as: the supervisor's one sentence (`module.<id>.reason`), not a bare
        // "Couldn't start". Rows that need the user keep Try again, as for any launch failure.
        Some("install-failed") if sentence => (
            get("reason").unwrap_or_default(),
            true,
            primary(words::TRY_AGAIN, Does::TryAgain),
        ),
        // Refused only because the user's OK is missing: not a crash. Review… opens the dialog
        // (a Turn on that waits for the OK), and Allow then starts it.
        Some("install-failed") if get("failed").as_deref() == Some("ok") => (
            words::WAITS_FOR_OK.into(),
            true,
            primary(words::REVIEW_OK, Does::TurnOn),
        ),
        // It was ended to apply a turn-off and couldn't be started again: stopped, never
        // left running as it was allowed before. Start again starts it as it is allowed now.
        Some("install-failed") if get("failed").as_deref() == Some("apply") => (
            if held {
                words::stopped_to_apply_row_held()
            } else {
                words::stopped_to_apply_row()
            },
            true,
            primary(words::START_AGAIN, Does::StartAgain),
        ),
        // Stopped because a turn-off couldn't be saved: the same row, its own words.
        Some("install-failed") if get("failed").as_deref() == Some("unsaved") => (
            if held {
                words::stopped_unsaved_row_held()
            } else {
                words::stopped_unsaved_row()
            },
            true,
            primary(words::START_AGAIN, Does::StartAgain),
        ),
        Some("install-failed") if get("failed").as_deref() == Some("launch") => (
            words::COULDNT_START.into(),
            true,
            primary(words::TRY_AGAIN, Does::TryAgain),
        ),
        // After an Update Hideout press that opened nothing (no release exists): the line says so.
        Some("needs-hub") => (
            hideout_contract::release::no_release_note()
                .unwrap_or_else(|| state_words("needs-hub"))
                .to_string(),
            true,
            primary(words::UPDATE_HIDEOUT, Does::UpdateHub),
        ),
        Some("off") => ("Off".into(), false, primary(words::TURN_ON, Does::TurnOn)),
        Some(s) => (state_words(s).to_string(), s == "install-failed", None),
    };
    let shows_changed = matches!(&main, Some(p) if p.does == Does::UpdateInHideout);
    let checks = matches!(&main, Some(p) if p.does == Does::CheckUpdates);
    let earlier_off = earlier.is_some() && words == words::EARLIER_OFF_ROW;
    let relaunch_shown = relaunched_line.as_ref() == Some(&words);
    let held = main
        .as_ref()
        .filter(|_| held)
        .and_then(|p| Held::of(p.does));
    let main = main.filter(|_| held.is_none());
    let on = m.enabled && state.as_deref().is_none_or(|s| s == "running");
    let can_turn_off = m.enabled && offers_turn_off(state.as_deref(), restart.is_some());
    let check_note = checks
        .then(|| match check.as_deref() {
            Some("checking") => Some(words::checking_source(&m.name)),
            Some("none") => Some(words::NOTHING_NEWER.to_string()),
            Some("failed") => Some(words::COULDNT_CHECK.to_string()),
            _ => None,
        })
        .flatten()
        .or_else(|| refused.clone());
    let mut row = Row {
        removal: None,
        turn_on_note: None,
        can_turn_off,
        off_unsaved,
        // Not while safe mode holds the app (#1517): it would start nothing.
        can_start_again: off_unsaved.is_some()
            && fact(&format!("module.{}.held", m.id)).and_then(|v| v.as_bool()) != Some(true),
        check_note,
        checking: (checks && checking) || (not_started && looking),
        saving: false,
        attention: not_started || earlier_off || relaunch_shown,
        held,
        adopted: m.adopted,
        id: m.id.clone(),
        name: m.name.clone(),
        version: {
            let mut v = m.version.clone();
            if m.adopted {
                v = format!("{v} \u{b7} {ADOPTED}");
            }
            if m.dev {
                v = format!("{v} \u{b7} {DEV}");
            }
            v
        },
        dev_said: m.dev.then(|| match &m.dev_folder {
            Some(f) => words::dev_chip_said(f),
            None => words::DEV_CHIP_SAID.to_string(),
        }),
        rebuilt_said: on
            .then(|| get("rebuilt").filter(|t| !t.is_empty()))
            .flatten()
            .filter(|_| restarted.is_none() && relaunched.is_none() && refused.is_none())
            .map(|_| words::rebuilt_said(&m.name)),
        // Only with its line on the row: what is announced is what can be read.
        restarted_said: if refused.is_some() {
            refused.clone()
        } else if by_hand_line.as_ref() == Some(&words) {
            Some(words::hand_restarted_said(&m.name))
        } else if restarted_line.as_ref() == Some(&words) {
            Some(words::restarted_said(&m.name))
        } else if relaunch_shown {
            Some(words::relaunched_said(&m.name))
        } else if not_started && words == words::earlier_row(why) {
            Some(words::earlier_said(why, &m.name))
        } else if state.as_deref() == Some("install-failed")
            && get("failed").as_deref() == Some("apply")
        {
            Some(words::stopped_to_apply_said(&m.name))
        } else if state.as_deref() == Some("install-failed")
            && get("failed").as_deref() == Some("unsaved")
        {
            Some(words::stopped_unsaved_said(&m.name))
        } else {
            None
        },
        version_said: {
            let mut v = format!("version {}", m.version);
            if m.adopted {
                v = format!("{v}, {ADOPTED}");
            }
            if m.dev {
                v = format!("{v}, {DEV_SAID}");
            }
            v
        },
        // "Art's page couldn't be shown" and the adopted failures' sentences already name the
        // module. An adopted module's name carries the marker, so a screen reader says
        // "Example AI, installed separately, on" (the visible version text is a separate node).
        label: if state.as_deref() == Some("quarantined") || (sentence && !shows_changed) {
            words.clone()
        } else if m.adopted {
            // "Off · changed since you added it" is said with a comma, not "dot".
            let said = if shows_changed {
                words.replacen(" \u{b7} ", ", ", 1)
            } else {
                words.clone()
            };
            words::row_label(&format!("{}, {ADOPTED}", m.name), &said)
        } else {
            words::row_label(&m.name, &words)
        },
        off: words == "Off" || words.starts_with("Off \u{b7}"),
        state: words,
        stopped,
        primary: main,
    };
    // A Turn off still waiting for the settings file (#1553): no answer to word yet.
    if row.off_unsaved == Some(words::OffUnsaved::Saving) {
        saving_words(&mut row);
    }
    row
}

/// The list's order: rows that need the user first, then the others A–Z, Off last. No
/// headings (fewer than about 8 modules).
pub fn order(rows: &mut [Row]) {
    rows.sort_by_cached_key(|r| {
        let group = if r.stopped {
            0
        } else if r.off {
            2
        } else {
            1
        };
        (group, r.name.to_lowercase())
    });
}

/// The page's empty state.
/// The page's name: the heading, the sidebar label, the window title and the palette entry.
pub const TITLE: &str = "Apps";
pub const EMPTY_HEADING: &str = "No apps yet";
pub const EMPTY_BODY: &str = "Apps add pages, tray tiles, status items and commands to \
Hideout. Installed apps will be listed here, with their state and version.";
/// The rows' secondary button.
pub const OPEN: &str = words::OPEN;

fn c(x: Rgb) -> egui::Color32 {
    egui::Color32::from_rgb(x.0, x.1, x.2)
}

/// The safe-mode banner (§7.10): "Safe mode" / the line / **Start normally** · Find the module
/// that breaks Hideout. `line` is [`words::safe_mode_line`]'s. Bisect isn't built: its link is
/// greyed with "Comes in a later Hideout." as its tooltip and its accessible description (a
/// screen reader reads it without hovering). Amber, like the tray's dot. True when Start
/// normally was clicked.
pub fn safe_mode_banner(ui: &mut egui::Ui, t: &Tokens, line: &str) -> bool {
    let b = Banner {
        line,
        note: None,
        find: Find::Later,
    };
    banner_ui(ui, t, &b) == Some(Click::StartNormally)
}

/// The safe-mode banner with its search parts (#1033): **Start normally** · the link; with no
/// module to search, **Copy diagnostics** · Start normally. Returns what was clicked.
pub fn banner_ui(ui: &mut egui::Ui, t: &Tokens, b: &Banner) -> Option<Click> {
    use egui::RichText;
    let mut click = None;
    egui::Frame::new()
        .fill(c(crate::theme::warn_fill(t)))
        .stroke(egui::Stroke::new(1.0_f32, c(t.warn)))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(words::SAFE_MODE)
                    .size(16.0)
                    .strong()
                    .color(c(t.text)),
            );
            ui.add_space(2.0);
            let line = match b.find {
                Find::Nothing => hideout_supervisor::bisect::words::NONE_ON,
                _ => b.line,
            };
            ui.label(RichText::new(line).color(c(t.text)));
            if let Some(note) = b.note {
                ui.label(RichText::new(note).color(c(t.text)));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let primary = |ui: &mut egui::Ui, text: &str| {
                    let b = egui::Button::new(RichText::new(text).color(c(t.on_accent)))
                        .fill(c(t.accent));
                    ui.add(b).clicked()
                };
                let dot = |ui: &mut egui::Ui| {
                    ui.label(RichText::new("\u{b7}").color(c(t.text_muted)));
                };
                match b.find {
                    Find::Nothing => {
                        if primary(ui, words::COPY_DIAGNOSTICS) {
                            click = Some(Click::CopyDiagnostics);
                        }
                        dot(ui);
                        let link = RichText::new(words::START_NORMALLY).color(c(t.text));
                        if ui.link(link).clicked() {
                            click = Some(Click::StartNormally);
                        }
                    }
                    Find::Link(words_) => {
                        if primary(ui, words::START_NORMALLY) {
                            click = Some(Click::StartNormally);
                        }
                        dot(ui);
                        if ui.link(RichText::new(words_).color(c(t.text))).clicked() {
                            click = Some(Click::FindCulprit);
                        }
                    }
                    Find::Later => {
                        if primary(ui, words::START_NORMALLY) {
                            click = Some(Click::StartNormally);
                        }
                        dot(ui);
                        let later = ui
                            .add_enabled(
                                false,
                                egui::Link::new(
                                    RichText::new(words::FIND_CULPRIT).color(c(t.text_muted)),
                                ),
                            )
                            .on_disabled_hover_text(words::COMES_LATER);
                        ui.ctx().accesskit_node_builder(later.id, |n| {
                            n.set_description(words::COMES_LATER);
                        });
                    }
                }
            });
        });
    ui.add_space(16.0);
    click
}

/// Whether a dialog shows or a text field has the focus: a new card leaves it where it is.
fn focus_is_taken(ctx: &egui::Context) -> bool {
    if ctx.memory(|m| m.top_modal_layer()).is_some() {
        return true;
    }
    ctx.memory(|m| m.focused())
        .is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some())
}

/// The cards of removed apps, and which of them an Escape closes (the first with buttons).
fn leftovers_ui(
    ui: &mut egui::Ui,
    t: &Tokens,
    cards: &Leftovers,
    hold_focus: bool,
    click: &mut Option<Click>,
) -> Option<String> {
    use egui::RichText;
    // Finish removing takes the focus once, when its card appears. A card that appears while
    // the focus is held elsewhere doesn't take it later either.
    let seen = egui::Id::new("hub.modules.leftover.focus");
    let had: BTreeSet<String> = ui.data_mut(|d| d.get_temp(seen)).unwrap_or_default();
    let mut open = BTreeSet::new();
    let mut esc = None;
    for (id, l) in cards {
        ui.push_id(("hub.modules.leftover", id), |ui| {
            crate::kit::card(t).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let line = leftover_line(l);
                if l.state == LeftoverState::Done {
                    // A polite live region: said once, when the line appears.
                    let note = ui.label(RichText::new(&line).color(c(t.text)));
                    ui.ctx().accesskit_node_builder(note.id, |n| {
                        n.set_live(egui::accesskit::Live::Polite);
                        n.set_label(line);
                    });
                    return;
                }
                ui.label(RichText::new(line).color(c(t.danger)));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    // Nothing to retry (the data folder is a link, or Hideout was restarted):
                    // only Close, which takes the focus instead.
                    let retry = !l.data_kept || l.data_why.can_retry();
                    let first = if retry {
                        let finish = ui.add(
                            egui::Button::new(RichText::new(FINISH_REMOVING).color(c(t.on_accent)))
                                .fill(c(t.accent)),
                        );
                        if finish.clicked() {
                            *click = Some(Click::FinishRemove(id.clone()));
                        }
                        finish
                    } else {
                        let close = ui.button(CLOSE);
                        if close.clicked() {
                            *click = Some(Click::DismissLeftover(id.clone()));
                        }
                        close
                    };
                    if !hold_focus && !had.contains(id) {
                        first.request_focus();
                    }
                    if retry && ui.button(CLOSE).clicked() {
                        *click = Some(Click::DismissLeftover(id.clone()));
                    }
                });
                open.insert(id.clone());
                esc.get_or_insert_with(|| id.clone());
            });
        });
        ui.add_space(8.0);
    }
    ui.data_mut(|d| d.insert_temp(seen, open));
    esc
}

/// Escape on the page closes a removed app's card, after everything else on the page had its
/// chance to take it; never with a confirm, a dialog or a menu open. The window's close button
/// leaves the card: it is the only way left to finish the removal.
fn leftover_esc(ui: &egui::Ui, id: Option<String>, busy: bool) -> Option<Click> {
    let id = id?;
    if busy || ui.ctx().memory(|m| m.top_modal_layer()).is_some() {
        return None;
    }
    ui.ctx()
        .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        .then_some(Click::DismissLeftover(id))
}

/// Draws the page: title, the safe-mode banner with its line when `banner` is set, then the rows
/// (or the empty state). Returns what was clicked.
pub fn page_ui(ui: &mut egui::Ui, t: &Tokens, rows: &[Row], banner: Option<&str>) -> Option<Click> {
    let top = Top {
        banner: banner.map(|line| Banner {
            line,
            note: None,
            find: Find::Later,
        }),
        locked: false,
        remove: None,
        stored: None,
        choice: DataChoice::Keep,
        no_choice: None,
        leftovers: None,
        can_remove: true,
    };
    page_ui_with(ui, t, rows, top)
}

/// [`page_ui_with_head`] with nothing above the banner.
pub fn page_ui_with(ui: &mut egui::Ui, t: &Tokens, rows: &[Row], top: Top) -> Option<Click> {
    page_ui_with_head(ui, t, rows, top, &mut |_| {})
}

/// The width `text` takes on one line.
fn text_width(ui: &egui::Ui, text: egui::RichText) -> f32 {
    let wrap = Some(egui::TextWrapMode::Extend);
    egui::WidgetText::from(text)
        .into_galley(ui, wrap, f32::INFINITY, egui::TextStyle::Body)
        .size()
        .x
}

/// The row's version words, with what a screen reader says for them.
fn version_ui(ui: &mut egui::Ui, t: &Tokens, r: &Row) {
    let version = ui.label(egui::RichText::new(&r.version).color(c(t.text_muted)));
    let said = r.version_said.clone();
    let desc = r.dev_said.clone();
    ui.ctx().accesskit_node_builder(version.id, |n| {
        n.set_label(said);
        if let Some(d) = desc {
            n.set_description(d);
        }
    });
    if let Some(tip) = &r.dev_said {
        version.on_hover_text(tip);
    }
}

/// The confirm's choice for the app's data: the group label, then a radio with its line under it
/// for each of Keep and Delete. Returns the pick when the user changed it, by a click or an
/// arrow key on a radio (the arrows move the pick and the focus like any radio group, and are
/// not left to the page's own focus moves). Picking removes nothing.
fn data_choice_ui(
    ui: &mut egui::Ui,
    t: &Tokens,
    r: &Row,
    choice: DataChoice,
) -> Option<DataChoice> {
    use egui::RichText;
    let group = data_question(&r.name);
    let options = [
        (DataChoice::Keep, KEEP_DATA, keep_detail(&r.name)),
        (
            DataChoice::Delete,
            DELETE_DATA,
            delete_detail(r.adopted, &r.name),
        ),
    ];
    let mut picked = None;
    let mut ids = [egui::Id::NULL; 2];
    let mut focused = None;
    let grp = ui.scope(|ui| {
        // The radios' parent is this scope's node, so the group is named once, by that node.
        let gid = ui.unique_id();
        ui.ctx().accesskit_node_builder(gid, |n| {
            n.set_role(egui::accesskit::Role::RadioGroup);
            n.set_label(group.clone());
        });
        let said = ui.label(RichText::new(&group).color(c(t.text)));
        ui.ctx().accesskit_node_builder(said.id, |n| n.set_hidden());
        for (i, (value, label, detail)) in options.iter().enumerate() {
            let radio = ui.radio(choice == *value, *label);
            ids[i] = radio.id;
            if radio.clicked() && choice != *value {
                picked = Some(*value);
            }
            if radio.has_focus() {
                focused = Some(i);
                // The arrows belong to the group while a radio has the focus.
                let keys = egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                };
                ui.memory_mut(|m| m.set_focus_lock_filter(radio.id, keys));
            }
            ui.horizontal(|ui| {
                ui.add_space(ui.spacing().icon_width + ui.spacing().item_spacing.x);
                ui.add(egui::Label::new(RichText::new(detail).color(c(t.text_muted))).wrap());
            });
        }
    });
    if let Some(at) = focused {
        let step = ui.input_mut(|i| {
            let down = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)
                | i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight);
            let up = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)
                | i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft);
            (down, up)
        });
        let n = options.len();
        let to = match step {
            (true, false) => Some((at + 1) % n),
            (false, true) => Some((at + n - 1) % n),
            _ => None,
        };
        if let Some(to) = to {
            ui.memory_mut(|m| m.request_focus(ids[to]));
            if options[to].0 != choice {
                picked = Some(options[to].0);
            }
        }
    }
    let _ = grp;
    picked
}

/// [`page_ui`] with the banner's search parts and, during a search, Turn on and Turn off
/// locked: they keep the focus, say the lock line as their description and do nothing, and
/// the line shows under the list (#1033).
/// `head` draws between the title and the banner (the keyboard grant's header line and
/// Permissions block, #1155): above the list, so a long list can't push it off the screen.
pub fn page_ui_with_head(
    ui: &mut egui::Ui,
    t: &Tokens,
    rows: &[Row],
    top: Top,
    head: &mut dyn FnMut(&mut egui::Ui),
) -> Option<Click> {
    use egui::RichText;
    let lock_line = hideout_supervisor::bisect::words::LOCKED;
    ui.label(RichText::new(TITLE).size(24.0).strong().color(c(t.text)));
    ui.add_space(20.0);
    // Asked before the rows draw: an open menu takes Escape for itself and closes.
    let menu_open = egui::Popup::is_any_open(ui.ctx());
    let busy = menu_open || top.remove.is_some();
    let hold_focus = busy || focus_is_taken(ui.ctx());
    let mut click = None;
    let esc = top
        .leftovers
        .and_then(|cards| leftovers_ui(ui, t, cards, hold_focus, &mut click));
    head(ui);
    if let Some(b) = &top.banner {
        click = banner_ui(ui, t, b).or(click);
    }
    if rows.is_empty() {
        ui.label(RichText::new(EMPTY_HEADING).size(17.0).color(c(t.text)));
        ui.add_space(4.0);
        ui.label(RichText::new(EMPTY_BODY).color(c(t.text_muted)));
        return click.or_else(|| leftover_esc(ui, esc, busy));
    }
    for r in rows {
        let (name_col, state_col) = match (r.stopped, r.off) {
            (true, _) => (t.text, t.danger),
            (false, true) => (t.text_muted, t.text_muted),
            (false, false) => (t.text, t.text_muted),
        };
        let (state_col, mark_col) = if r.attention {
            (t.attention, t.attention)
        } else {
            (state_col, t.danger)
        };
        ui.push_id(("hub.modules.row", &r.id), |ui| {
            egui::Frame::new()
                .fill(c(t.surface))
                .stroke(egui::Stroke::new(1.0_f32, c(t.border)))
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(16, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    // Buttons first and kept whole; the name and state take what is left (the
                    // name is cut with an ellipsis, the state wraps). In a narrow window the
                    // buttons go under the text instead, and wrap there.
                    let text = |ui: &mut egui::Ui| {
                        ui.vertical(|ui| {
                            let mut beside = true;
                            ui.horizontal(|ui| {
                                if r.stopped {
                                    ui.label(
                                        RichText::new("\u{26A0}").size(15.0).color(c(mark_col)),
                                    );
                                }
                                let name_text = RichText::new(&r.name)
                                    .size(15.0)
                                    .strong()
                                    .color(c(name_col));
                                let name_w = text_width(ui, name_text.clone());
                                let version_w = text_width(ui, RichText::new(&r.version));
                                let room =
                                    ui.available_width() - version_w - ui.spacing().item_spacing.x;
                                beside = room >= name_w.min(NAME_MIN);
                                let add = |ui: &mut egui::Ui| {
                                    ui.add(egui::Label::new(name_text).truncate())
                                };
                                let name = if beside && name_w > room {
                                    ui.scope(|ui| {
                                        ui.set_max_width(room);
                                        add(ui)
                                    })
                                    .inner
                                } else {
                                    add(ui)
                                };
                                let said = r.label.clone();
                                ui.ctx()
                                    .accesskit_node_builder(name.id, |n| n.set_label(said));
                                if beside {
                                    version_ui(ui, t, r);
                                }
                            });
                            if !beside {
                                version_ui(ui, t, r);
                            }
                            if r.removal == Some(Removal::Removing) {
                                ui.label(RichText::new(REMOVING).color(c(t.text_muted)));
                            } else {
                                // The visible words are the accessible label; a finished rebuild
                                // restart is told once through the shell's announcement.
                                let state = ui.label(RichText::new(&r.state).color(c(state_col)));
                                if r.saving {
                                    ui.ctx().accesskit_node_builder(state.id, |n| {
                                        n.set_live(egui::accesskit::Live::Polite);
                                    });
                                }
                            }
                        });
                    };
                    let buttons = |ui: &mut egui::Ui| {
                        let busy = r.removal == Some(Removal::Removing);
                        {
                            if busy {
                                return;
                            }
                            // No menu in a hub that can't remove (no supervisor).
                            if top.can_remove {
                                let said = format!("{MORE} for {}", r.name);
                                let more =
                                    ui.menu_button(RichText::new("\u{2026}").size(16.0), |ui| {
                                        // A search locks both like Turn on / Turn off.
                                        if r.can_start_again {
                                            let on = egui::Button::new(START_AGAIN_ON);
                                            if ui.add_enabled(!top.locked, on).clicked() {
                                                let id = r.id.clone();
                                                click =
                                                    Some(Click::Primary(id, Does::StartAgainOn));
                                                ui.close();
                                            }
                                            ui.separator();
                                        }
                                        if r.can_turn_off {
                                            let off = egui::Button::new(TURN_OFF);
                                            if ui.add_enabled(!top.locked, off).clicked() {
                                                let id = r.id.clone();
                                                click = Some(Click::Primary(id, Does::TurnOff));
                                                ui.close();
                                            }
                                            // Apart from Remove: one stops, one forgets.
                                            ui.separator();
                                        }
                                        if ui
                                            .add_enabled(
                                                !top.locked && !r.saving,
                                                egui::Button::new(REMOVE_MENU),
                                            )
                                            .clicked()
                                        {
                                            click = Some(Click::AskRemove(r.id.clone()));
                                            ui.close();
                                        }
                                    });
                                more.response.widget_info(move || {
                                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &said)
                                });
                            }
                            let b = ui.button(OPEN).on_hover_text(words::open_module(&r.name));
                            if b.clicked() {
                                click = Some(Click::Open(r.id.clone()));
                            }
                            let asked = focus_open_id();
                            if ui.data(|d| d.get_temp::<String>(asked)).as_deref()
                                == Some(r.id.as_str())
                            {
                                b.request_focus();
                                b.scroll_to_me(None);
                                ui.data_mut(|d| d.remove::<String>(asked));
                            }
                            // Asked by the page (after an update): a row with no main button
                            // yet (the app is starting) takes it on Open, the stable widget.
                            // So does a row whose button is Restart: a held or doubled Enter
                            // restarts nothing.
                            if r.primary.as_ref().is_none_or(|p| p.does == Does::Restart) {
                                let want = focus_row_id();
                                if ui.data(|d| d.get_temp::<String>(want)).as_deref()
                                    == Some(r.id.as_str())
                                {
                                    b.request_focus();
                                    b.scroll_to_me(None);
                                    ui.data_mut(|d| d.remove::<String>(want));
                                }
                            }
                            if let Some(p) = &r.primary {
                                let locked = top.locked && toggles(p.does);
                                let (fg, bg) = if locked || r.checking {
                                    (t.text_muted, t.surface)
                                } else {
                                    (t.on_accent, t.accent)
                                };
                                let b = egui::Button::new(RichText::new(&p.label).color(c(fg)))
                                    .fill(c(bg));
                                // A running check: the button waits, and the row or the line
                                // under it says what is happening. Try again stays focusable,
                                // so the focus keeps its place until the row changes (#1534).
                                let waits = r.saving || (r.checking && p.does == Does::TryAgain);
                                let resp = ui.add_enabled(!r.checking || waits, b);
                                // Asked by the page (after an update): once, for this row.
                                let want = focus_row_id();
                                if p.does != Does::Restart
                                    && ui.data(|d| d.get_temp::<String>(want)).as_deref()
                                        == Some(r.id.as_str())
                                {
                                    resp.request_focus();
                                    resp.scroll_to_me(None);
                                    ui.data_mut(|d| d.remove::<String>(want));
                                }
                                // "Restart" alone doesn't say which app.
                                if p.does == Does::Restart {
                                    let said = words::restart_app(&r.name);
                                    let on = !r.checking;
                                    resp.widget_info(move || {
                                        egui::WidgetInfo::labeled(
                                            egui::WidgetType::Button,
                                            on,
                                            &said,
                                        )
                                    });
                                }
                                if waits {
                                    ui.ctx()
                                        .accesskit_node_builder(resp.id, |n| n.set_disabled());
                                } else if locked {
                                    // Focusable, so its description is read (#1033 follow-up 5).
                                    ui.ctx().accesskit_node_builder(resp.id, |n| {
                                        n.set_description(lock_line);
                                    });
                                } else if resp.clicked() {
                                    click = Some(Click::Primary(r.id.clone(), p.does));
                                }
                            }
                        }
                    };
                    if ui.available_width() < ROW_STACK_BELOW {
                        text(ui);
                        ui.add_space(4.0);
                        let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
                        let row = egui::Layout::right_to_left(egui::Align::Center);
                        ui.allocate_ui_with_layout(size, row.with_main_wrap(true), buttons);
                    } else {
                        egui::containers::Sides::new()
                            .shrink_left()
                            .wrap()
                            .show(ui, text, buttons);
                    }
                    if top.remove == Some(r.id.as_str()) {
                        ui.add_space(8.0);
                        ui.separator();
                        ui.label(
                            RichText::new(remove_question(&r.name))
                                .strong()
                                .color(c(t.text)),
                        );
                        let line = remove_detail(r.adopted, top.stored);
                        ui.label(RichText::new(line).color(c(t.text_muted)));
                        ui.add_space(4.0);
                        // A pick only counts where the choice shows: Keep otherwise.
                        let choice = if top.no_choice.is_some() {
                            DataChoice::Keep
                        } else {
                            top.choice
                        };
                        if let Some(rule) = top.no_choice {
                            let line = match rule {
                                DataRule::CantRead => data_cant_read(&r.name),
                                _ => data_always_kept(&r.name),
                            };
                            ui.label(RichText::new(line).color(c(t.text_muted)));
                        } else if let Some(pick) = data_choice_ui(ui, t, r, choice) {
                            click = Some(Click::PickData(pick));
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            // A search that started after the ask locks it too.
                            let go = ui.add_enabled(
                                !top.locked,
                                egui::Button::new(
                                    RichText::new(remove_button(choice)).color(c(t.on_accent)),
                                )
                                .fill(c(t.danger)),
                            );
                            if go.clicked() {
                                click = Some(Click::Remove(r.id.clone()));
                            }
                            let cancel = ui.button(CANCEL);
                            // The safe choice has the focus when the confirm appears.
                            let seen = egui::Id::new("hub.modules.remove.focus");
                            let first = ui.data_mut(|d| {
                                let was = d.get_temp::<String>(seen);
                                d.insert_temp(seen, r.id.clone());
                                was.as_deref() != Some(r.id.as_str())
                            });
                            if first {
                                cancel.request_focus();
                            }
                            // Escape is taken here, so it closes nothing else; the window's
                            // close button cancels too.
                            if cancel.clicked() || crate::dismiss::dismissed_taking_esc(ui.ctx()) {
                                click = Some(Click::CancelRemove);
                            }
                        });
                    }
                    // Why Turn on or Turn off didn't take, heard like the check's result.
                    if let Some(line) = &r.turn_on_note {
                        ui.add_space(8.0);
                        let note = ui.label(RichText::new(line).color(c(t.danger)));
                        let said = line.clone();
                        ui.ctx().accesskit_node_builder(note.id, |n| {
                            n.set_live(egui::accesskit::Live::Polite);
                            n.set_label(said);
                        });
                    }
                    // The check's result, a polite live region so a screen reader hears it
                    // without the focus moving.
                    if let Some(line) = &r.check_note {
                        ui.add_space(8.0);
                        let note = ui.label(RichText::new(line).color(c(t.text_muted)));
                        let said = line.clone();
                        ui.ctx().accesskit_node_builder(note.id, |n| {
                            n.set_live(egui::accesskit::Live::Polite);
                            n.set_label(said);
                        });
                    }
                    // Where safe mode hid the button (#1517): a plain note, no live region.
                    if let Some(h) = r.held.filter(|_| r.removal != Some(Removal::Removing)) {
                        ui.add_space(8.0);
                        ui.label(RichText::new(h.line(top.locked)).color(c(t.text_muted)));
                    }
                    let failed = match &r.removal {
                        Some(Removal::Failed) => Some(remove_failed(&r.name)),
                        Some(Removal::ListNotRead(folder)) => {
                            Some(remove_list_not_read(&r.name, folder))
                        }
                        Some(Removal::SettingsNotRead(folder)) => {
                            Some(remove_settings_not_read(&r.name, folder))
                        }
                        Some(Removal::Removing) | None => None,
                    };
                    if let Some(line) = failed {
                        ui.add_space(8.0);
                        ui.separator();
                        ui.label(RichText::new(line).color(c(t.danger)));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.button(TRY_AGAIN).clicked() {
                                click = Some(Click::AskRemove(r.id.clone()));
                            }
                            if ui.button(CLOSE).clicked() {
                                click = Some(Click::DismissRemove(r.id.clone()));
                            }
                        });
                    }
                });
        });
        ui.add_space(8.0);
    }
    if top.remove.is_none() {
        ui.data_mut(|d| d.remove::<String>(egui::Id::new("hub.modules.remove.focus")));
    }
    if top.locked {
        ui.label(RichText::new(lock_line).color(c(t.text_muted)));
    }
    click.or_else(|| leftover_esc(ui, esc, busy))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_failed_turn_on_has_one_plain_line_and_never_the_raw_error() {
        let line = turn_on_failed(Some("Art"), "trust.revoked: a@1 was withdrawn");
        assert_eq!(
            line,
            "Couldn't turn on Art: its maker withdrew this version. Press Check for updates to look for a new one."
        );
        let other = turn_on_failed(Some("Art"), "Io(Os { code: 5 })");
        assert_eq!(
            other,
            "Couldn't turn on Art: the app didn't start. Try Turn on again."
        );
        assert!(!other.contains("Os"));
        // A button named in a sentence has no ellipsis.
        assert_eq!(
            turn_on_failed(
                Some("Art"),
                "Hideout needs your OK first. Press Turn on\u{2026} to review."
            ),
            "Couldn't turn on Art: it still needs your OK. Press Review to give it."
        );
        assert_eq!(
            turn_on_failed(
                Some("Art"),
                "app-file-unreadable: the app file could not be read"
            ),
            "Couldn't turn on Art: Hideout couldn't read its app file. Try Turn on again."
        );
        let mut a = RemoveAsk::default();
        a.set_turn_on_failed("m", other.clone());
        assert_eq!(a.turn_on_line("m"), Some(other.as_str()));
        a.clear_turn_on_failed("m");
        assert_eq!(a.turn_on_line("m"), None);
        a.set_turn_on_failed("m", other.clone());
        a.retain_listed(|_| false);
        assert_eq!(a.turn_on_line("m"), None);
    }

    /// #1561: with no name each reason says "this app", whatever the raw error names.
    #[test]
    fn a_failed_turn_on_of_an_app_with_no_name_says_this_app() {
        let id = "com.example.idonly";
        for (why, want) in [
            (
                "trust.revoked: com.example.idonly@1 was withdrawn",
                "Couldn't turn on this app: its maker withdrew this version. Press Check for updates to look for a new one.",
            ),
            (
                "Hideout needs your OK first for com.example.idonly.",
                "Couldn't turn on this app: it still needs your OK. Press Review to give it.",
            ),
            (
                "app-file-unreadable: com.example.idonly",
                "Couldn't turn on this app: Hideout couldn't read its app file. Try Turn on again.",
            ),
            (
                "com.example.idonly: Io(Os { code: 5 })",
                "Couldn't turn on this app: the app didn't start. Try Turn on again.",
            ),
        ] {
            let line = turn_on_failed(hideout_supervisor::words::app_name(id, id), why);
            assert_eq!(line, want);
        }
    }

    use super::*;
    use serde_json::json;
    use std::time::Duration;

    fn m(id: &str, enabled: bool) -> Installed {
        Installed {
            adopted: false,
            dev: false,
            dev_folder: None,
            id: id.into(),
            name: "Art".into(),
            version: "0.5.0".into(),
            enabled,
        }
    }

    fn with(facts: &[(&str, Value)]) -> impl Fn(&str) -> Option<Value> {
        let f: HashMap<String, Value> = facts
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        move |k| f.get(k).cloned()
    }

    type Case<'a> = (
        bool,
        Vec<(&'a str, Value)>,
        Option<(u64, usize)>,
        &'a str,
        bool,
    );

    #[test]
    fn each_state_reads_the_row_words_and_never_an_id() {
        let cases: Vec<Case> = vec![
            (true, vec![], None, "On", false),
            (
                true,
                vec![("module.m.art.state", json!("running"))],
                None,
                "On",
                false,
            ),
            (false, vec![], None, "Off", false),
            (
                false,
                vec![("module.m.art.state", json!("off"))],
                None,
                "Off",
                false,
            ),
            (
                true,
                vec![("module.m.art.state", json!("starting"))],
                None,
                "Starting\u{2026}",
                false,
            ),
            (
                true,
                vec![("module.m.art.state", json!("restarting"))],
                Some((4, 2)),
                "Restarting in 4 s, try 3 of 5",
                false,
            ),
            (
                true,
                vec![("module.m.art.state", json!("restarting"))],
                None,
                "Restarting\u{2026}",
                false,
            ),
            (
                true,
                vec![("module.m.art.state", json!("restarting"))],
                Some((0, 2)),
                "Restarting, try 3 of 5",
                false,
            ),
            (
                true,
                vec![("module.m.art.state", json!("crash-stopped"))],
                None,
                "Stopped after 5 crashes",
                true,
            ),
            (
                true,
                vec![
                    ("module.m.art.state", json!("install-failed")),
                    ("module.m.art.failed", json!("launch")),
                ],
                None,
                "Couldn't start",
                true,
            ),
            (
                true,
                vec![
                    ("module.m.art.state", json!("install-failed")),
                    ("module.m.art.failed", json!("ok")),
                ],
                None,
                "Waits for your OK",
                true,
            ),
            (
                true,
                vec![("module.m.art.state", json!("install-failed"))],
                None,
                "Couldn't install or update",
                true,
            ),
            (
                true,
                vec![("module.m.art.state", json!("needs-hub"))],
                None,
                "Needs a newer Hideout",
                true,
            ),
            (
                true,
                vec![("hub.safe_mode", json!(true))],
                None,
                "On \u{b7} not started in safe mode",
                false,
            ),
        ];
        for (enabled, facts, restart, want, stopped) in cases {
            let r = row(&m("m.art", enabled), &with(&facts), restart);
            assert_eq!((r.state.as_str(), r.stopped), (want, stopped), "{facts:?}");
            let mut drawn = vec![r.state.clone(), r.label.clone()];
            drawn.extend(r.primary.iter().map(|p| p.label.clone()));
            for s in &drawn {
                for never in words::NEVER_SHOWN {
                    assert!(!s.contains(never), "{never} in {s}");
                }
                assert!(!s.contains("m.art"), "{s}");
            }
        }
    }

    type ButtonCase<'a> = (bool, Vec<(&'a str, Value)>, Option<(&'a str, Does)>);

    /// One main button per state (designer review of #1028): the ladder's wording for a
    /// stopped row, Turn on, Update Hideout, Try again; none for the other states.
    #[test]
    fn each_state_has_at_most_one_main_button() {
        let stopped = |extra: Vec<(&'static str, Value)>| {
            let mut f = vec![("module.m.art.state", json!("crash-stopped"))];
            f.extend(extra);
            f
        };
        let cases: Vec<ButtonCase> = vec![
            (
                true,
                stopped(vec![]),
                Some(("Start again", Does::StartAgain)),
            ),
            (
                true,
                stopped(vec![("module.m.art.recovery", json!("defaults"))]),
                Some(("Start with default settings", Does::StartDefaults)),
            ),
            (
                true,
                stopped(vec![
                    ("module.m.art.recovery", json!("go-back")),
                    ("module.m.art.previous", json!("0.4.2")),
                ]),
                Some(("Go back to 0.4.2", Does::GoBack)),
            ),
            (
                true,
                stopped(vec![("module.m.art.recovery", json!("last"))]),
                Some(("Turn off Art", Does::TurnOff)),
            ),
            (false, vec![], Some(("Turn on", Does::TurnOn))),
            (
                true,
                vec![("module.m.art.state", json!("off"))],
                Some(("Turn on", Does::TurnOn)),
            ),
            (
                true,
                vec![("module.m.art.state", json!("needs-hub"))],
                Some(("Update Hideout", Does::UpdateHub)),
            ),
            (
                true,
                vec![
                    ("module.m.art.state", json!("install-failed")),
                    ("module.m.art.failed", json!("launch")),
                ],
                Some(("Try again", Does::TryAgain)),
            ),
            (
                true,
                vec![
                    ("module.m.art.state", json!("install-failed")),
                    ("module.m.art.failed", json!("ok")),
                ],
                Some((words::REVIEW_OK, Does::TurnOn)),
            ),
            (
                true,
                vec![("module.m.art.state", json!("install-failed"))],
                None,
            ),
            (true, vec![], None),
            (true, vec![("module.m.art.state", json!("starting"))], None),
            (
                true,
                vec![("module.m.art.state", json!("restarting"))],
                None,
            ),
            (true, vec![("hub.safe_mode", json!(true))], None),
        ];
        for (enabled, facts, want) in cases {
            let r = row(&m("m.art", enabled), &with(&facts), None);
            let got = r.primary.as_ref().map(|p| (p.label.as_str(), p.does));
            assert_eq!(got, want, "{facts:?}");
        }
        let r = row(&m("m.art", true), &with(&stopped(vec![])), None);
        assert_eq!(r.label, "Art, stopped after 5 crashes");
    }

    /// #1465: an On row whose file changed under "Keep my OK" says so and offers Review...;
    /// a row that is off or stopped keeps its own words.
    #[test]
    fn a_kept_changed_row_says_so_and_offers_review() {
        let on = with(&[("module.m.art.state", json!("running"))]);
        let mut r = row(&m("m.art", true), &on, None);
        assert_eq!(r.state, "On");
        kept_changed_words(&mut r);
        assert_eq!(r.state, "On \u{b7} changed since you allowed it");
        assert_eq!(r.label, "Art, on \u{b7} changed since you allowed it");
        let p = r.primary.unwrap();
        assert_eq!((p.label.as_str(), p.does), ("Review\u{2026}", Does::Review));
        let mut off = row(&m("m.art", false), &on, None);
        kept_changed_words(&mut off);
        assert_eq!(off.state, "Off");
    }

    /// Rows that need the user first, then A–Z, Off last.
    /// Check for updates on a withdrawn row says its result under the row (on or turned off):
    /// the button waits while the check runs, then nothing newer or couldn't check; a row
    /// that is not withdrawn never shows a check line.
    #[test]
    fn a_withdrawn_rows_check_shows_under_the_row() {
        let m = |enabled: bool| Installed {
            adopted: false,
            dev: false,
            dev_folder: None,
            id: "m.a".into(),
            name: "Art".into(),
            version: "0.5.0".into(),
            enabled,
        };
        let row_with = |enabled: bool, state: &'static str, check: Option<&'static str>| {
            row(
                &m(enabled),
                &|k: &str| match k {
                    "module.m.a.state" => Some(json!(state)),
                    "module.m.a.revoked" => Some(json!({"version": "0.5.0", "reason": "x"})),
                    "module.m.a.check" => check.map(|c| json!(c)),
                    _ => None,
                },
                None,
            )
        };
        for (enabled, state) in [(true, "revoked"), (false, "off")] {
            let r = row_with(enabled, state, None);
            assert_eq!((r.check_note.as_deref(), r.checking), (None, false));
            assert_eq!(r.primary.unwrap().label, "Check for updates");
            let r = row_with(enabled, state, Some("checking"));
            assert_eq!(
                r.check_note.as_deref(),
                Some("Checking Art's source\u{2026}")
            );
            assert!(r.checking);
            let p = r.primary.unwrap();
            assert_eq!(
                (p.label.as_str(), p.does),
                ("Checking\u{2026}", Does::CheckUpdates)
            );
            let r = row_with(enabled, state, Some("none"));
            assert_eq!(
                r.check_note.as_deref(),
                Some("No new version yet. Checked just now.")
            );
            assert!(!r.checking);
            assert_eq!(r.primary.unwrap().label, "Check for updates");
            let r = row_with(enabled, state, Some("failed"));
            assert_eq!(
                r.check_note.as_deref(),
                Some("Couldn't check. Try again later.")
            );
            assert!(!r.checking);
        }
        // Not withdrawn any more (the new version arrived): no line, whatever the fact says.
        let r = row(
            &m(true),
            &|k: &str| match k {
                "module.m.a.state" => Some(json!("running")),
                "module.m.a.check" => Some(json!("none")),
                _ => None,
            },
            None,
        );
        assert_eq!((r.check_note, r.checking), (None, false));
    }

    #[test]
    fn needs_you_first_then_a_to_z_then_off() {
        let mk = |name: &str, stopped: bool, off: bool| Row {
            id: name.to_lowercase(),
            name: name.into(),
            version: "1".into(),
            version_said: String::new(),
            dev_said: None,
            rebuilt_said: None,
            restarted_said: None,
            state: String::new(),
            stopped,
            off,
            label: String::new(),
            primary: None,
            adopted: false,
            removal: None,
            turn_on_note: None,
            check_note: None,
            checking: false,
            saving: false,
            attention: false,
            held: None,
            can_turn_off: false,
            off_unsaved: None,
            can_start_again: false,
        };
        let mut rows = vec![
            mk("Beat", false, false),
            mk("Alpha", false, true),
            mk("Zed", true, false),
            mk("art", false, false),
            mk("Dock", true, false),
        ];
        order(&mut rows);
        let names: Vec<_> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Dock", "Zed", "art", "Beat", "Alpha"]);
    }

    /// The banner's words and the tray item's are the UX plan's, and none is an id.
    #[test]
    fn safe_mode_words_never_show_an_id() {
        for s in [
            words::SAFE_MODE,
            words::SAFE_MODE_LINE,
            words::SAFE_MODE_LINE_SET,
            words::START_NORMALLY,
            words::FIND_CULPRIT,
            words::COMES_LATER,
            crate::tray::START_NORMALLY_LABEL,
        ] {
            for never in words::NEVER_SHOWN {
                assert!(!s.to_lowercase().contains(&never.to_lowercase()), "{s}");
            }
        }
        assert_eq!(crate::tray::START_NORMALLY_LABEL, "Start normally");
    }

    #[test]
    fn the_restart_countdown_runs_from_when_the_fact_was_seen() {
        let mut r = Restarts::default();
        let t0 = Instant::now();
        let f = json!({"delay_s": 8, "crash": 2, "of": 5});
        assert_eq!(r.left("m", Some(&f), t0), Some((8, 2)));
        assert_eq!(
            r.left("m", Some(&f), t0 + Duration::from_millis(2500)),
            Some((6, 2))
        );
        assert_eq!(
            r.left("m", Some(&f), t0 + Duration::from_secs(20)),
            Some((0, 2))
        );
        let g = json!({"delay_s": 16, "crash": 3, "of": 5});
        assert_eq!(
            r.left("m", Some(&g), t0 + Duration::from_secs(21)),
            Some((16, 3))
        );
        assert_eq!(r.left("m", None, t0), None);
    }

    /// A module that runs from a dev folder (developer mode) shows the Dev marker after its
    /// version, and says "dev build" to a screen reader.
    #[test]
    fn a_dev_folder_module_shows_the_dev_marker() {
        let fact = |_: &str| None;
        let mut a = m("vulpes", true);
        a.adopted = true;
        a.dev = true;
        let r = row(&a, &fact, None);
        assert_eq!(r.version, "0.5.0 \u{b7} installed separately \u{b7} Dev");
        assert_eq!(
            r.version_said,
            "version 0.5.0, installed separately, dev build"
        );
        a.adopted = false;
        assert_eq!(row(&a, &fact, None).version, "0.5.0 \u{b7} Dev");
    }

    /// The Dev marker's tooltip and accessible description name the folder.
    #[test]
    fn the_dev_marker_says_where_the_build_comes_from() {
        let fact = |_: &str| None;
        let mut a = m("vulpes", true);
        assert_eq!(row(&a, &fact, None).dev_said, None);
        a.dev = true;
        assert_eq!(
            row(&a, &fact, None).dev_said.as_deref(),
            Some("Dev build. Rebuilds keep what you allowed.")
        );
        a.dev_folder = Some("D:\\dev\\out".into());
        assert_eq!(
            row(&a, &fact, None).dev_said.as_deref(),
            Some("Dev build from D:\\dev\\out. Rebuilds keep what you allowed.")
        );
    }

    /// Restart is on the row only of an app that is on, runs and has its rebuilds kept; its
    /// name says which app, a search locks it, and the lines after a press are its own.
    #[test]
    fn restart_shows_only_on_a_running_app_whose_rebuilds_are_kept() {
        let mut a = m("hello", true);
        a.name = "hello".into();
        a.dev = true;
        let id = format!("module.{}.", a.id);
        let with = |state: &'static str, extra: Option<(&'static str, &'static str)>| {
            let id = id.clone();
            move |k: &str| -> Option<Value> {
                let k = k.strip_prefix(&id)?;
                if k == "state" {
                    return Some(Value::String(state.into()));
                }
                extra
                    .filter(|e| e.0 == k)
                    .map(|e| Value::String(e.1.into()))
            }
        };
        let restart = |r: &Row| r.primary.as_ref().map(|p| p.does) == Some(Does::Restart);
        assert!(restart(&row(&a, &with("running", None), None)));
        for state in [
            "starting",
            "restarting",
            "updating",
            "update-busy",
            "update-waiting",
            "waiting",
            "idle",
            "off",
            "crash-stopped",
            "revoked",
            "quarantined",
        ] {
            assert!(!restart(&row(&a, &with(state, None), None)), "{state}");
        }
        let mut kept_not = a.clone();
        kept_not.dev = false;
        assert!(!restart(&row(&kept_not, &with("running", None), None)));
        let mut off = a.clone();
        off.enabled = false;
        assert!(!restart(&row(&off, &with("running", None), None)));

        let r = row(
            &a,
            &with("running", Some(("hand_restarted", "14:05"))),
            None,
        );
        assert_eq!(r.state, "On \u{b7} Restarted at 14:05");
        assert_eq!(r.restarted_said.as_deref(), Some("hello restarted"));
        assert!(restart(&r));
        let r = row(
            &a,
            &with("running", Some(("restart_refused", "Not now."))),
            None,
        );
        assert_eq!(r.state, "On");
        assert_eq!(r.check_note.as_deref(), Some("Not now."));
        assert_eq!(r.restarted_said.as_deref(), Some("Not now."));
        assert!(restart(&r));

        let rows = [row(&a, &with("running", None), None)];
        let name = "Restart hello";
        let (l, click) = pressed(&rows, false, &[name]);
        assert_eq!(named(&l, name), Some(false), "{l:?}");
        assert_eq!(click, Some(Click::Primary(a.id.clone(), Does::Restart)));
        // Locked by a search it stays focusable, as Turn on does, and a press does nothing.
        let (l, click) = pressed(&rows, true, &[name]);
        assert_eq!(named(&l, name), Some(false), "{l:?}");
        assert_eq!(click, None);
    }

    /// After a rebuild restart the row says when, and a screen reader hears it once; any other
    /// state drops the line.
    #[test]
    fn a_rebuild_restart_shows_its_time_and_is_told_to_a_screen_reader() {
        let a = m("vulpes", true);
        let id = format!("module.{}.", a.id);
        let with = |state: &'static str| {
            let id = id.clone();
            move |k: &str| -> Option<Value> {
                match k.strip_prefix(&id)? {
                    "state" => Some(Value::String(state.into())),
                    "rebuilt" => Some(Value::String("20:41".into())),
                    _ => None,
                }
            }
        };
        let r = row(&a, &with("running"), None);
        assert_eq!(r.state, "On \u{b7} Rebuilt and restarted at 20:41");
        assert_eq!(
            r.rebuilt_said.as_deref(),
            Some(format!("{} rebuilt and restarted", a.name).as_str())
        );
        assert!(!r.off && !r.stopped);
        let r = row(&a, &with("restarting"), None);
        assert_eq!(r.state, "Restarting\u{2026}");
        assert_eq!(r.rebuilt_said, None);
        assert_eq!(row(&a, &|_: &str| None, None).state, "On");
    }

    /// #1451: after a restart that applied a turn-off the row says so, with the time when it
    /// is known and without one when it is not (checklist 2: never 00:00 or blank); a rebuild
    /// line never shows with it (6); any other state drops the line.
    #[test]
    fn a_restart_to_apply_shows_its_line_and_is_told_to_a_screen_reader() {
        let a = m("vulpes", true);
        let id = format!("module.{}.", a.id);
        let with = |state: &'static str, at: Value, rebuilt: bool| {
            let id = id.clone();
            move |k: &str| -> Option<Value> {
                match k.strip_prefix(&id)? {
                    "state" => Some(Value::String(state.into())),
                    "restarted" => Some(at.clone()),
                    "rebuilt" if rebuilt => Some(Value::String("20:30".into())),
                    _ => None,
                }
            }
        };
        let said = format!("{} restarted to apply your change", a.name);
        let r = row(&a, &with("running", "20:41".into(), false), None);
        assert_eq!(r.state, "On \u{b7} Restarted at 20:41 to apply your change");
        assert_eq!(r.restarted_said.as_deref(), Some(said.as_str()));
        assert!(!r.off && !r.stopped && r.primary.is_none());
        // Checklist 7: the accessible label is the visible line, after the app's name.
        assert_eq!(r.label, words::row_label(&a.name, &r.state));
        // The time is not known: the line names none.
        for unknown in [Value::Bool(true), Value::String(String::new())] {
            let r = row(&a, &with("running", unknown, false), None);
            assert_eq!(r.state, "On \u{b7} Restarted to apply your change");
            assert!(!r.state.contains("00:00") && !r.state.contains("at "));
            assert_eq!(r.restarted_said.as_deref(), Some(said.as_str()));
            assert_eq!(r.label, words::row_label(&a.name, &r.state));
        }
        // Both facts set: one line, the restart's, and one announcement.
        let r = row(&a, &with("running", "20:41".into(), true), None);
        assert_eq!(r.state, "On \u{b7} Restarted at 20:41 to apply your change");
        assert_eq!(r.rebuilt_said, None);
        assert!(r.restarted_said.is_some());
        // Not while it restarts, and not once the fact is gone.
        let r = row(&a, &with("restarting", "20:41".into(), false), None);
        assert_eq!(r.state, "Restarting\u{2026}");
        assert_eq!(r.restarted_said, None);
        let r = row(&a, &with("running", Value::Null, false), None);
        assert_eq!(r.state, "On");
        assert_eq!(r.restarted_said, None);
    }

    /// #1451, checklist 3: an app that couldn't be restarted to apply a turn-off is stopped:
    /// red-marked, at the top of the list, with Start again.
    #[test]
    fn an_app_that_couldnt_restart_to_apply_is_a_stopped_row_with_start_again() {
        let a = m("vulpes", true);
        let b = m("aardvark", true);
        let id = format!("module.{}.", a.id);
        let fact = move |k: &str| -> Option<Value> {
            match k.strip_prefix(&id)? {
                "state" => Some("install-failed".into()),
                "failed" => Some("apply".into()),
                "reason" => Some(words::COULDNT_RESTART_TO_APPLY.into()),
                _ => None,
            }
        };
        let r = row(&a, &fact, None);
        assert_eq!(
            r.state,
            "Stopped \u{b7} Couldn't restart to apply your change. Start it again."
        );
        assert!(r.stopped && !r.off);
        assert_eq!(
            r.primary,
            Some(Primary {
                label: words::START_AGAIN.into(),
                does: Does::StartAgain,
            })
        );
        assert_eq!(
            r.restarted_said.as_deref(),
            Some(format!("{} stopped. Couldn't restart to apply your change.", a.name).as_str())
        );
        // Checklist 7.
        assert_eq!(r.label, words::row_label(&a.name, &r.state));
        // Above a running app that sorts before it by name.
        let mut rows = vec![row(&b, &|_: &str| None, None), r];
        order(&mut rows);
        assert_eq!(rows[0].id, a.id);

        // Stopped because the turn-off couldn't be saved: the same row with its own words.
        let id = format!("module.{}.", a.id);
        let fact = move |k: &str| -> Option<Value> {
            match k.strip_prefix(&id)? {
                "state" => Some("install-failed".into()),
                "failed" => Some("unsaved".into()),
                "reason" => Some(words::STOPPED_UNSAVED.into()),
                _ => None,
            }
        };
        let r = row(&a, &fact, None);
        assert_eq!(
            r.state,
            "Stopped \u{b7} Your change couldn't be saved. Start it again to try again."
        );
        assert!(r.stopped && !r.off);
        assert_eq!(
            r.primary,
            Some(Primary {
                label: words::START_AGAIN.into(),
                does: Does::StartAgain,
            })
        );
        assert_eq!(
            r.restarted_said.as_deref(),
            Some(format!("{} stopped. Your change couldn't be saved.", a.name).as_str())
        );
        assert_eq!(r.label, words::row_label(&a.name, &r.state));
        let mut rows = vec![row(&b, &|_: &str| None, None), r];
        order(&mut rows);
        assert_eq!(rows[0].id, a.id);
    }

    /// #1534: the rows of an app with an earlier copy, in the exact words, with the button
    /// each offers and what a screen reader hears.
    #[test]
    fn an_app_with_an_earlier_copy_says_so_and_offers_a_way_on() {
        for (why, row_says, said, off_says) in [
            (
                "unchecked",
                "Not started \u{b7} Couldn't check an earlier copy. Restart your PC to end it.",
                "PC sensors not started. Couldn't check an earlier copy. Restart your PC to end it.",
                "Off \u{b7} An earlier copy may still be running. Restart your PC to end it.",
            ),
            (
                "not-ended",
                "Not started \u{b7} Couldn't end an earlier copy. Restart your PC to end it.",
                "PC sensors not started. Couldn't end an earlier copy. Restart your PC to end it.",
                "Off \u{b7} An earlier copy may still be running. Restart your PC to end it.",
            ),
            (
                "unidentified",
                "Not started \u{b7} Couldn't check an earlier copy. Restart your PC to end it.",
                "PC sensors not started. Couldn't check an earlier copy. Restart your PC to end it.",
                "Off \u{b7} An earlier copy may still be running. Restart your PC to end it.",
            ),
        ] {
            let on = facts_of(&[
                ("state", "install-failed"),
                ("failed", "earlier"),
                ("earlier", why),
            ]);
            let r = row(&changed_app(true), &on, None);
            assert_eq!(r.state, row_says);
            assert_eq!(r.restarted_said.as_deref(), Some(said));
            assert!(r.stopped && r.attention && !r.off && !r.checking);
            assert_eq!(
                r.primary,
                Some(Primary {
                    label: words::TRY_AGAIN.into(),
                    does: Does::TryAgain,
                })
            );
            // A changed file doesn't hide it.
            let changed = row_changed(&changed_app(true), &[], &on, None, true);
            assert_eq!(changed.state, row_says);

            // Off, before and after the state says so.
            for pairs in [
                vec![("state", "off"), ("earlier", why)],
                vec![("earlier", why)],
            ] {
                let r = row(&changed_app(false), &facts_of(&pairs), None);
                assert_eq!(r.state, off_says);
                assert!(r.off && r.attention && !r.stopped);
                assert_eq!(r.primary.map(|p| p.does), Some(Does::TurnOn));
                assert_eq!(r.restarted_said, None);
            }
        }
    }

    /// #1534: while Hideout looks again the row says so, keeps its place and its disabled Try
    /// again, and nothing is announced. A reason not known reads as not checked.
    #[test]
    fn a_look_at_an_earlier_copy_keeps_the_row_and_its_button() {
        let looking = facts_of(&[
            ("state", "install-failed"),
            ("failed", "earlier"),
            ("earlier", "checking"),
        ]);
        let r = row(&changed_app(true), &looking, None);
        assert_eq!(r.state, "Checking for an earlier copy\u{2026}");
        assert!(r.stopped && r.attention && r.checking);
        assert_eq!(
            r.primary,
            Some(Primary {
                label: words::TRY_AGAIN.into(),
                does: Does::TryAgain,
            })
        );
        assert_eq!(r.restarted_said, None);
        for pairs in [
            vec![("state", "install-failed"), ("failed", "earlier")],
            vec![
                ("state", "install-failed"),
                ("failed", "earlier"),
                ("earlier", "something-new"),
            ],
        ] {
            let r = row(&changed_app(true), &facts_of(&pairs), None);
            assert_eq!(
                r.state,
                "Not started \u{b7} Couldn't check an earlier copy. Restart your PC to end it."
            );
        }
        // Without such a copy the rows are the usual ones.
        let r = row(&changed_app(false), &facts_of(&[("state", "off")]), None);
        assert_eq!((r.state.as_str(), r.attention), ("Off", false));
    }

    /// #1534: safe mode holds Try again like any button that would start the app.
    #[test]
    fn safe_mode_holds_the_try_again_of_an_earlier_copy() {
        let pairs = [
            ("module.vulpes.state", json!("install-failed")),
            ("module.vulpes.failed", json!("earlier")),
            ("module.vulpes.earlier", json!("unchecked")),
            ("module.vulpes.held", json!(true)),
            ("hub.safe_mode", json!(true)),
        ];
        let fact = |k: &str| pairs.iter().find(|p| p.0 == k).map(|p| p.1.clone());
        let r = row(&changed_app(true), &fact, None);
        assert_eq!((r.primary, r.held), (None, Some(Held::Start)));
        assert!(r.state.starts_with("Not started \u{b7} "));
    }

    /// #1534: an app started again because Hideout couldn't reconnect to it says so, once to a
    /// screen reader, only while it runs.
    #[test]
    fn a_restart_after_a_failed_reconnect_shows_its_line_and_is_told() {
        let a = changed_app(true);
        let with = |state: &'static str, at: Value| {
            move |k: &str| -> Option<Value> {
                match k.strip_prefix("module.vulpes.")? {
                    "state" => Some(Value::String(state.into())),
                    "relaunched" => Some(at.clone()),
                    "rebuilt" => Some(Value::String("20:30".into())),
                    _ => None,
                }
            }
        };
        let said = "PC sensors restarted. Hideout couldn't reconnect to it.";
        let r = row(&a, &with("running", "20:41".into()), None);
        assert_eq!(
            r.state,
            "On \u{b7} Restarted at 20:41: Hideout couldn't reconnect to it"
        );
        assert_eq!(r.restarted_said.as_deref(), Some(said));
        assert_eq!(r.rebuilt_said, None);
        assert!(r.attention && !r.stopped && !r.off && r.primary.is_none());
        let r = row(&a, &with("running", Value::Bool(true)), None);
        assert_eq!(
            r.state,
            "On \u{b7} Restarted: Hideout couldn't reconnect to it"
        );
        assert_eq!(r.restarted_said.as_deref(), Some(said));
        // A start that failed keeps its own row.
        let r = row(&a, &with("crash-stopped", "20:41".into()), None);
        assert_eq!((r.restarted_said, r.attention), (None, false));
    }

    fn changed_app(enabled: bool) -> Installed {
        let mut a = m("vulpes", enabled);
        a.name = "PC sensors".into();
        a.version = "0.1.0".into();
        a.adopted = true;
        a
    }

    fn facts_of(pairs: &[(&'static str, &'static str)]) -> impl Fn(&str) -> Option<Value> {
        let pairs: Vec<(String, &'static str)> = pairs
            .iter()
            .map(|(k, v)| (format!("module.vulpes.{k}"), *v))
            .collect();
        move |k: &str| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| json!(v))
    }

    /// An installed-separately app whose file changed: the changed words and **Update in
    /// Hideout** win over On, Off, "Waits for your OK" and the missing/version sentences; a row
    /// that is refused keeps the red mark.
    #[test]
    fn a_changed_row_says_so_and_offers_update_in_hideout() {
        let update = Some(("Update in Hideout".to_string(), Does::UpdateInHideout));
        let main = |r: &Row| r.primary.as_ref().map(|p| (p.label.clone(), p.does));
        // On: an app that runs is turned off first, then updated.
        let turn_off = Some(("Turn off".to_string(), Does::TurnOff));
        let r = row_changed(&changed_app(true), &[], &|_: &str| None, None, true);
        assert_eq!(
            r.state,
            "Changed since you added it. Turn it off, then update."
        );
        assert_eq!(main(&r), turn_off);
        assert!(!r.stopped && !r.off);
        assert_eq!(
            r.label,
            "PC sensors, installed separately, changed since you added it. Turn it off, then update."
        );
        let r = row_changed(
            &changed_app(true),
            &[],
            &facts_of(&[("state", "running")]),
            None,
            true,
        );
        assert_eq!(
            r.state,
            "Changed since you added it. Turn it off, then update."
        );
        assert_eq!(main(&r), turn_off);
        // Off: stays an Off row, Update in Hideout instead of Turn on.
        let r = row_changed(&changed_app(false), &[], &|_: &str| None, None, true);
        assert_eq!(r.state, "Off \u{b7} changed since you added it");
        assert!(r.off && !r.stopped);
        assert_eq!(main(&r), update);
        assert_eq!(
            r.label,
            "PC sensors, installed separately, off, changed since you added it"
        );
        // Waits for your OK, missing program, another version: the changed words, red mark.
        for facts in [
            vec![("state", "install-failed"), ("failed", "ok")],
            vec![
                ("state", "install-failed"),
                ("failed", "missing"),
                ("reason", "PC sensors isn't installed on this PC"),
            ],
            vec![
                ("state", "install-failed"),
                ("failed", "version"),
                ("reason", "PC sensors is another version"),
            ],
        ] {
            let r = row_changed(&changed_app(true), &[], &facts_of(&facts), None, true);
            assert_eq!(r.state, "Changed since you added it", "{facts:?}");
            assert_eq!(main(&r), update);
            assert!(r.stopped, "red mark kept: {facts:?}");
            assert_eq!(
                r.label,
                "PC sensors, installed separately, changed since you added it"
            );
        }
    }

    /// A search locks Update in Hideout with Turn on and Turn off, and nothing else.
    #[test]
    fn a_search_locks_update_in_hideout() {
        assert!(toggles(Does::UpdateInHideout));
        assert!(toggles(Does::TurnOn) && toggles(Does::TurnOff));
        assert!(!toggles(Does::Force));
    }

    /// The states that are not this one keep their own words and button, changed or not.
    #[test]
    fn a_changed_row_leaves_the_other_states_alone() {
        for facts in [
            vec![("state", "revoked")],
            vec![("state", "updating")],
            vec![("state", "update-waiting")],
            vec![("state", "update-busy")],
            vec![("state", "quarantined")],
            vec![("state", "crash-stopped")],
            vec![("state", "needs-hub")],
            vec![("state", "install-failed"), ("failed", "launch")],
        ] {
            let f = facts_of(&facts);
            let a = changed_app(true);
            let plain = row_in(&a, &[], &f, None);
            let with = row_changed(&a, &[], &f, None, true);
            assert_eq!(with, plain, "{facts:?}");
            assert_ne!(with.state, "Changed since you added it");
        }
        // Withdrawn and then turned off, and safe mode.
        let off = changed_app(false);
        let f = facts_of(&[("state", "off")]);
        let withdrawn = |k: &str| match k {
            "module.vulpes.revoked" => Some(json!({"version": "0.1.0"})),
            _ => f(k),
        };
        assert_eq!(
            row_changed(&off, &[], &withdrawn, None, true).state,
            "Off \u{b7} 0.1.0 was withdrawn"
        );
        let safe = |k: &str| (k == "hub.safe_mode").then_some(json!(true));
        let r = row_changed(&changed_app(true), &[], &safe, None, true);
        assert_eq!(r.state, "On \u{b7} not started in safe mode");
        assert!(r.primary.is_none());
    }

    /// Not changed, or not installed separately: every row is what `row_in` gave before.
    #[test]
    fn a_row_that_is_not_changed_is_the_same_as_before() {
        for (enabled, facts) in [
            (true, vec![]),
            (false, vec![]),
            (false, vec![("state", "off")]),
            (true, vec![("state", "running")]),
            (true, vec![("state", "install-failed"), ("failed", "ok")]),
            (
                true,
                vec![
                    ("state", "install-failed"),
                    ("failed", "version"),
                    ("reason", "x"),
                ],
            ),
        ] {
            let f = facts_of(&facts);
            let a = changed_app(enabled);
            assert_eq!(
                row_changed(&a, &[], &f, None, false),
                row_in(&a, &[], &f, None)
            );
            // Not installed separately: the flag does nothing.
            let mut own = changed_app(enabled);
            own.adopted = false;
            assert_eq!(
                row_changed(&own, &[], &f, None, true),
                row_in(&own, &[], &f, None)
            );
        }
        let r = row_in(&changed_app(true), &[], &|_: &str| None, None);
        assert_eq!(r.state, "On");
        let r = row_in(&changed_app(false), &[], &|_: &str| None, None);
        assert_eq!(
            (r.state.as_str(), r.primary.unwrap().label.as_str()),
            ("Off", "Turn on")
        );
    }

    /// During a search (#1033): rows say on or off for the round, Off rows aren't part of it,
    /// rows that need the user keep their words; a locked Turn on keeps its focus, says the
    /// lock line as its description and does nothing.
    #[test]
    fn an_adopted_module_reads_as_a_row_with_its_version_and_the_marker() {
        let fact = |_: &str| None;
        let mut a = m("vulpes", true);
        a.name = "Example AI".into();
        a.version = "0.4.0".into();
        a.adopted = true;
        let r = row(&a, &fact, None);
        assert_eq!(r.name, "Example AI");
        assert_eq!(r.version, "0.4.0 \u{b7} installed separately");
        assert_eq!(r.version_said, "version 0.4.0, installed separately");
        assert_eq!(r.state, "On");
        // Any other row keeps its bare version.
        assert_eq!(row(&m("x", true), &fact, None).version, "0.5.0");
        assert_eq!(
            row(&m("x", true), &fact, None).version_said,
            "version 0.5.0"
        );
        // A path that isn't there is the launch's failure, worded as for any module.
        let failed = |k: &str| match k {
            "module.vulpes.state" => Some(json!("install-failed")),
            "module.vulpes.failed" => Some(json!("launch")),
            _ => None,
        };
        let r = row(&a, &failed, None);
        assert!(r.stopped);
        assert_eq!(r.state, words::COULDNT_START);
    }

    /// The row's accessible name says "installed separately" (the visible version text is a
    /// separate node a reader may skip), and the two adopted failures read as one sentence.
    #[test]
    fn an_adopted_row_is_named_and_its_failures_are_one_sentence() {
        let mut a = m("vulpes", true);
        a.name = "Example AI".into();
        a.version = "0.4.0".into();
        a.adopted = true;
        let r = row(&a, &|_: &str| None, None);
        assert_eq!(r.label, "Example AI, installed separately, on");
        // In the accessibility tree, too.
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = crate::theme::tokens(true);
        let rows = [r];
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 400.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = page_ui(ui, &t, &rows, None);
                });
            },
        );
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        assert!(
            nodes
                .iter()
                .any(|(_, n)| n.label() == Some("Example AI, installed separately, on")),
            "no row name with the marker"
        );
        // The program is gone.
        let missing = |k: &str| match k {
            "module.vulpes.state" => Some(json!("install-failed")),
            "module.vulpes.failed" => Some(json!("missing")),
            "module.vulpes.reason" => {
                Some(json!(words::not_installed("Example AI", "C:/x/ai.exe")))
            }
            _ => None,
        };
        let r = row(&a, &missing, None);
        assert!(r.stopped);
        assert_eq!(
            r.state,
            "Example AI isn't installed on this PC \u{2014} it was registered from C:/x/ai.exe"
        );
        assert_eq!(r.label, r.state, "the sentence already names the module");
        // Another version than it was registered as.
        let other = |k: &str| match k {
            "module.vulpes.state" => Some(json!("install-failed")),
            "module.vulpes.failed" => Some(json!("version")),
            "module.vulpes.reason" => Some(json!(words::version_differs(
                "Example AI",
                Some("0.5.0"),
                "0.4.0"
            ))),
            _ => None,
        };
        let r = row(&a, &other, None);
        assert!(r.stopped);
        assert_eq!(
            r.state,
            "Example AI is version 0.5.0 but was registered as 0.4.0 \u{2014} register it again"
        );
    }

    #[test]
    fn a_search_words_the_rows_and_locks_the_toggles() {
        use hideout_supervisor::bisect::words as w;
        let fact = |k: &str| match k {
            "hub.safe_mode" => Some(json!(true)),
            "module.m.c.state" => Some(json!("crash-stopped")),
            _ => None,
        };
        let m = |id: &str, name: &str, enabled| Installed {
            adopted: false,
            dev: false,
            dev_folder: None,
            id: id.into(),
            name: name.into(),
            version: "1.0.0".into(),
            enabled,
        };
        let mut a = row(&m("m.a", "Art", true), &fact, None);
        let mut b = row(&m("m.b", "Beat", true), &fact, None);
        let mut c_ = row(&m("m.c", "Chat", true), &fact, None);
        let mut o = row(&m("m.o", "Oak", false), &fact, None);
        search_words(&mut a, Some(true));
        search_words(&mut b, Some(false));
        search_words(&mut c_, Some(false));
        search_words(&mut o, None);
        assert_eq!(a.state, w::ON_IN_ROUND);
        assert_eq!(b.state, w::OFF_FOR_ROUND);
        assert_eq!(b.label, "Beat, off for this round");
        assert_eq!(c_.state, words::STOPPED, "a stopped row keeps its words");
        assert_eq!(o.state, w::NOT_IN_SEARCH);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = crate::theme::tokens(false);
        let rows = vec![a, o];
        let mut clicked = None;
        let mut frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 700.0),
                )),
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let top = Top {
                        banner: None,
                        locked: true,
                        remove: None,
                        stored: None,
                        choice: DataChoice::Keep,
                        no_choice: None,
                        leftovers: None,
                        can_remove: true,
                    };
                    if let Some(c) = page_ui_with(ui, &t, &rows, top) {
                        clicked = Some(c);
                    }
                });
            })
        };
        let out = frame(Vec::new());
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let turn_on = nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.label() == Some(words::TURN_ON))
            .expect("no Turn on node");
        assert!(!turn_on.is_disabled(), "locked, but still focusable");
        assert_eq!(turn_on.description(), Some(w::LOCKED));
        let labels: Vec<_> = nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()))
            .collect();
        assert!(labels.contains(&w::LOCKED), "the lock line under the list");
        // Tab to it and press Enter: nothing.
        for _ in 0..4 {
            let key = |pressed| egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            frame(vec![key(true), key(false)]);
            let enter = |pressed| egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            frame(vec![enter(true), enter(false)]);
        }
        assert!(
            !matches!(clicked, Some(Click::Primary(_, Does::TurnOn))),
            "{clicked:?}"
        );
    }

    /// The banner's link starts the search; with nothing to search the line says it's Hideout
    /// itself and Copy diagnostics leads (#1033).
    #[test]
    fn the_banner_offers_the_search_or_says_its_hideout_itself() {
        use hideout_supervisor::bisect::words as w;
        let t = crate::theme::tokens(false);
        let labels = |b: Banner| {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let out = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    banner_ui(ui, &t, &b);
                });
            });
            let nodes = out.platform_output.accesskit_update.unwrap().nodes;
            nodes
                .iter()
                .filter_map(|(_, n)| n.label().or(n.value()).map(String::from))
                .collect::<Vec<_>>()
        };
        let one = w::check_one("Art");
        let l = labels(Banner {
            line: words::SAFE_MODE_LINE,
            note: Some(w::STOPPED),
            find: Find::Link(&one),
        });
        for s in [
            words::SAFE_MODE_LINE,
            w::STOPPED,
            words::START_NORMALLY,
            one.as_str(),
        ] {
            assert!(l.iter().any(|x| x == s), "{s} not in {l:?}");
        }
        let l = labels(Banner {
            line: words::SAFE_MODE_LINE,
            note: None,
            find: Find::Nothing,
        });
        assert!(l.iter().any(|x| x == w::NONE_ON), "{l:?}");
        assert!(!l.iter().any(|x| x == words::SAFE_MODE_LINE), "{l:?}");
        assert!(!l.iter().any(|x| x == words::FIND_CULPRIT), "{l:?}");
        assert!(l.iter().any(|x| x == words::COPY_DIAGNOSTICS), "{l:?}");
    }

    /// The banner says the line it's given, and the greyed bisect link carries "Comes in a later
    /// Hideout." as its accessible description, not only as a hover tooltip (#1033).
    #[test]
    fn the_banner_says_its_line_and_the_greyed_link_why() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = crate::theme::tokens(false);
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                page_ui(ui, &t, &[], Some(words::SAFE_MODE_LINE_SET));
            });
        });
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let link = nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.label() == Some(words::FIND_CULPRIT))
            .expect("no bisect link node");
        assert!(link.is_disabled());
        assert_eq!(link.description(), Some(words::COMES_LATER));
        // Labels carry their text as the value, buttons and links as the label.
        let labels: Vec<_> = nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()))
            .collect();
        assert!(labels.contains(&words::SAFE_MODE_LINE_SET), "{labels:?}");
        assert!(!labels.contains(&words::SAFE_MODE_LINE), "{labels:?}");
    }

    /// The menu only asks; the confirm answers once, for the module it asked about.
    #[test]
    fn remove_needs_the_confirm_for_that_module_and_answers_once() {
        let mut a = RemoveAsk::default();
        assert!(!a.confirm("art"), "nothing was asked");
        a.ask("art");
        assert_eq!(a.pending(), Some("art"));
        assert!(!a.confirm("beat"), "another module's confirm");
        assert_eq!(a.pending(), Some("art"));
        assert!(a.confirm("art"));
        assert!(!a.confirm("art"), "answers once");
        a.ask("art");
        a.cancel();
        assert!(!a.confirm("art"), "cancelled");
        a.ask("art");
        a.ask("beat");
        assert!(!a.confirm("art"), "a newer ask replaces the older");
    }

    fn labels_of(rows: &[Row], remove: Option<&str>) -> (Vec<String>, Option<Click>) {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = crate::theme::tokens(false);
        let mut clicked = None;
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let top = Top {
                    remove,
                    can_remove: true,
                    ..Top::default()
                };
                clicked = page_ui_with(ui, &t, rows, top);
            });
        });
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let labels = nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()).map(String::from))
            .collect();
        (labels, clicked)
    }

    /// The window's close button cancels an open Remove confirm, like Esc; a frame without it
    /// answers nothing.
    #[test]
    fn the_windows_close_button_cancels_the_remove_confirm() {
        let rows = [row_of("art", "Art", false)];
        let t = crate::theme::tokens(false);
        let ctx = egui::Context::default();
        let mut got = Vec::new();
        for close in [false, false, true] {
            let mut raw = egui::RawInput::default();
            if close {
                raw.viewports
                    .entry(egui::ViewportId::ROOT)
                    .or_default()
                    .events
                    .push(egui::ViewportEvent::Close);
            }
            let mut clicked = None;
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let top = Top {
                        remove: Some("art"),
                        can_remove: true,
                        ..Top::default()
                    };
                    clicked = page_ui_with(ui, &t, &rows, top);
                });
            });
            got.push(clicked);
        }
        assert_eq!(got, [None, None, Some(Click::CancelRemove)]);
    }

    fn row_of(id: &str, name: &str, adopted: bool) -> Row {
        row(
            &Installed {
                id: id.into(),
                name: name.into(),
                version: "1.0.0".into(),
                enabled: true,
                dev: false,
                dev_folder: None,
                adopted,
            },
            &|_| None,
            None,
        )
    }

    /// Removing reads "Removing…" with no buttons; a failure says so plainly under the row with
    /// Try again and Close; a hub that can't remove has no menu; a search locks the confirm.
    #[test]
    fn removing_and_failed_rows_say_so_and_a_hub_without_a_supervisor_has_no_menu() {
        let mut one = row_of("m.one", "One", false);
        let mut two = row_of("m.two", "Two", false);
        one.removal = Some(Removal::Removing);
        two.removal = Some(Removal::Failed);
        let (l, _) = labels_of(&[one, two], None);
        assert!(l.iter().any(|x| x == REMOVING), "{l:?}");
        assert!(!l.iter().any(|x| x == "More actions for One"), "{l:?}");
        assert!(l.iter().any(|x| x == "More actions for Two"), "{l:?}");
        assert!(l.iter().any(|x| x == &remove_failed("Two")), "{l:?}");
        assert!(l.iter().any(|x| x == TRY_AGAIN) && l.iter().any(|x| x == CLOSE));
        for never in words::NEVER_SHOWN {
            assert!(!remove_failed("x")
                .to_lowercase()
                .contains(&never.to_lowercase()));
        }

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = crate::theme::tokens(false);
        let rows = [row_of("m.one", "One", false)];
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let top = Top {
                    remove: Some("m.one"),
                    can_remove: false,
                    locked: true,
                    ..Top::default()
                };
                page_ui_with(ui, &t, &rows, top);
            });
        });
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let find = |s: &str| nodes.iter().find(|(_, n)| n.label() == Some(s));
        assert!(
            find("More actions for One").is_none(),
            "no menu without a supervisor"
        );
        let remove = find(REMOVE).expect("the confirm shows");
        assert!(remove.1.is_disabled(), "a search locks Remove");
        let cancel = find(CANCEL).expect("Cancel");
        assert!(!cancel.1.is_disabled());
    }

    /// Draws `rows`, clicks the nodes named in `press` one after another through the
    /// accessibility tree, and answers the last frame's (name, disabled) and the click that came
    /// out.
    fn pressed(rows: &[Row], locked: bool, press: &[&str]) -> (Vec<(String, bool)>, Option<Click>) {
        use egui::accesskit::{Action, ActionRequest};
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = crate::theme::tokens(false);
        let mut clicked = None;
        let mut frame = |events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                events,
                ..Default::default()
            };
            let out = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let top = Top {
                        locked,
                        can_remove: true,
                        ..Top::default()
                    };
                    let now = page_ui_with(ui, &t, rows, top);
                    clicked = clicked.take().or(now);
                });
            });
            out.platform_output.accesskit_update.unwrap().nodes
        };
        let mut nodes = frame(Vec::new());
        for name in press {
            let target = nodes
                .iter()
                .find(|(_, n)| n.label() == Some(*name))
                .unwrap_or_else(|| panic!("nothing named {name}"))
                .0;
            frame(vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target,
                data: None,
            })]);
            // A menu's first frame only measures it.
            frame(Vec::new());
            nodes = frame(Vec::new());
        }
        let names = nodes
            .iter()
            .filter_map(|(_, n)| Some((n.label()?.to_string(), n.is_disabled())))
            .collect();
        (names, clicked)
    }

    /// Whether a node of that name is there, and if so whether it is disabled.
    fn named(nodes: &[(String, bool)], name: &str) -> Option<bool> {
        nodes.iter().find(|(l, _)| l == name).map(|(_, d)| *d)
    }

    /// A running app's menu holds Turn off and Remove; Turn off is the row's turn-off click, and
    /// a search locks it (#1561).
    #[test]
    fn a_running_rows_menu_turns_the_app_off() {
        let rows = [row_of("m.one", "One", false)];
        let more = "More actions for One";
        let (l, click) = pressed(&rows, false, &[more]);
        assert_eq!(click, None, "opening the menu does nothing");
        for name in [OPEN, TURN_OFF, REMOVE_MENU] {
            assert_eq!(named(&l, name), Some(false), "{name}: {l:?}");
        }
        let (_, click) = pressed(&rows, false, &[more, TURN_OFF]);
        let off = Click::Primary("m.one".into(), Does::TurnOff);
        assert_eq!(click, Some(off));
        let (l, click) = pressed(&rows, true, &[more]);
        assert_eq!(named(&l, TURN_OFF), Some(true), "{l:?}");
        assert_eq!(click, None);
    }

    /// An app that is on has Turn off in its row menu while it runs, starts, waits, restarts
    /// after a crash or isn't running; the click is the row's turn-off, and a search locks it.
    /// A row that is off, stopped, changing over or being removed has none.
    #[test]
    fn the_row_menu_offers_turn_off_only_while_there_is_something_to_turn_off() {
        let app = |enabled| Installed {
            id: "m.one".into(),
            name: "One".into(),
            version: "1.0.0".into(),
            enabled,
            adopted: false,
            dev: false,
            dev_folder: None,
        };
        let with = |enabled, state: Option<&str>, restart| {
            let fact = |k: &str| {
                let said = state.filter(|_| k == "module.m.one.state");
                said.map(Value::from)
            };
            row(&app(enabled), &fact, restart)
        };
        let more = "More actions for One";
        // A restart after a crash is counted; a planned one isn't.
        let crash = Some((5, 1));
        for (state, restart) in [
            (None, None),
            (Some("running"), None),
            (Some("starting"), None),
            (Some("waiting"), None),
            (Some("restarting"), crash),
            (Some("idle"), None),
        ] {
            let rows = [with(true, state, restart)];
            let (menu, _) = pressed(&rows, false, &[more]);
            assert_eq!(named(&menu, TURN_OFF), Some(false), "{state:?}: {menu:?}");
            assert_eq!(named(&menu, REMOVE_MENU), Some(false), "{state:?}");
            let (_, click) = pressed(&rows, false, &[more, TURN_OFF]);
            let off = Click::Primary("m.one".into(), Does::TurnOff);
            assert_eq!(click, Some(off), "{state:?}");
            let (menu, _) = pressed(&rows, true, &[more]);
            assert_eq!(named(&menu, TURN_OFF), Some(true), "{state:?}: {menu:?}");
            assert!(!with(false, state, restart).can_turn_off, "{state:?}");
        }

        let off = with(false, None, None);
        let (l, _) = pressed(&[off], false, &[more]);
        assert_eq!(named(&l, words::TURN_ON), Some(false), "{l:?}");
        assert_eq!(named(&l, REMOVE_MENU), Some(false), "{l:?}");
        assert_eq!(named(&l, TURN_OFF), None, "{l:?}");
        for state in [
            "restarting",
            "updating",
            "update-busy",
            "update-waiting",
            "off",
            "crash-stopped",
            "crash-looped",
            "install-failed",
            "revoked",
            "quarantined",
            "needs-hub",
        ] {
            let rows = [with(true, Some(state), None)];
            assert!(!rows[0].can_turn_off, "{state}");
            let (menu, _) = pressed(&rows, false, &[more]);
            assert_eq!(named(&menu, REMOVE_MENU), Some(false), "{state}: {menu:?}");
            assert_eq!(named(&menu, TURN_OFF), None, "{state}: {menu:?}");
        }
        let mut removing = with(true, Some("running"), None);
        removing.removal = Some(Removal::Removing);
        let (l, _) = pressed(&[removing], false, &[]);
        assert_eq!(named(&l, more), None, "{l:?}");
        assert_eq!(named(&l, TURN_OFF), None, "{l:?}");
    }

    /// Each line that names a way back: the control is there, by that exact name, where the line
    /// sends the user (#1561). The tray menu is not built in tests, so its label is the constant
    /// the tray builds it from.
    #[test]
    fn every_way_back_named_in_text_exists() {
        use crate::access_view::{LIMITS_STOP, LIMITS_STOP_QUIT};
        let running = [row_of("m.one", "One", false)];
        let (row_menu, _) = pressed(&running, false, &["More actions for One"]);
        let tray = [(crate::tray::QUIT_LABEL.to_string(), false)];
        assert_eq!(crate::tray::QUIT_LABEL, "Quit Hideout");
        assert!(LIMITS_STOP.contains(&format!("on the {TITLE} page")));
        for (line, control, there) in [
            (LIMITS_STOP, TURN_OFF, &row_menu[..]),
            (LIMITS_STOP_QUIT, crate::tray::QUIT_LABEL, &tray[..]),
        ] {
            assert!(line.contains(control), "{line}");
            assert_eq!(named(there, control), Some(false), "{line}: {there:?}");
        }
        // Where that line shows, the app may not be running yet: the same menu item is there.
        for (state, restart) in [
            ("starting", None),
            ("waiting", None),
            ("restarting", Some((5, 1))),
        ] {
            let app = Installed {
                id: "m.one".into(),
                name: "One".into(),
                version: "1.0.0".into(),
                enabled: true,
                dev: false,
                dev_folder: None,
                adopted: false,
            };
            let fact = |k: &str| (k == "module.m.one.state").then(|| Value::from(state));
            let rows = [row(&app, &fact, restart)];
            let (menu, _) = pressed(&rows, false, &["More actions for One"]);
            assert_eq!(named(&menu, TURN_OFF), Some(false), "{state}: {menu:?}");
        }
        // Off and on again: Turn off in the running row's menu, then Turn on in the off row.
        let off = Installed {
            id: "m.one".into(),
            name: "One".into(),
            version: "1.0.0".into(),
            enabled: false,
            adopted: false,
            dev: false,
            dev_folder: None,
        };
        let (off_row, _) = pressed(&[row(&off, &|_| None, None)], false, &[]);
        assert_eq!(named(&off_row, words::TURN_ON), Some(false), "{off_row:?}");
        for line in [
            words::PIPE_UNREACHED.to_string(),
            words::turned_off_unreached("One"),
        ] {
            assert!(
                line.contains(TURN_OFF) && line.contains(words::TURN_ON),
                "{line}"
            );
            assert!(line.contains(&format!("{TITLE} page")), "{line}");
        }
        let no_switch = words::pipe_no_switch_revoke(&["ui.window"], false);
        assert!(no_switch.contains(TURN_OFF), "{no_switch}");
        assert!(no_switch.contains(&format!("{TITLE} page")), "{no_switch}");
        assert_eq!(named(&row_menu, TURN_OFF), Some(false), "{row_menu:?}");
        // A permission turn-off that couldn't be saved says to turn it off again; that Turn off
        // stays where it was (permission_actions.rs).
        for line in [
            words::not_saved_keeps_read(Some("One")),
            words::not_saved_live_stream(true, Some("One")),
        ] {
            assert!(line.to_lowercase().contains("turn it off again"), "{line}");
        }
        // Saved secrets under a running app Hideout can't identify: off and on again, from
        // the row.
        for line in [
            words::allowed_secrets_later(Some("One")),
            words::PIPE_SECRETS_LATER.to_string(),
        ] {
            assert!(line.contains(MORE), "{line}");
            assert!(
                line.contains(TURN_OFF) && line.contains(words::TURN_ON),
                "{line}"
            );
            assert!(line.contains(&format!("{TITLE} page")), "{line}");
        }
        // An app removed and added again while it ran: quit from the tray, by its label.
        let older = hideout_router::SECRETS_OLDER_CONNECTION.to_lowercase();
        assert!(
            older.contains(&crate::tray::QUIT_LABEL.to_lowercase()),
            "{older}"
        );
        // A whole app's unsaved Off (#1553): both lines name Turn off, the row's main button.
        for why in [words::OffUnsaved::Busy, words::OffUnsaved::Unsaved] {
            let line = words::off_unsaved_line(why, r"C:\Hideout");
            assert!(line.contains(TURN_OFF), "{line}");
            let mut r = unsaved_row(why.id(), false);
            off_unsaved_words(&mut r, r"C:\Hideout");
            assert_eq!(r.primary.as_ref().unwrap().label, TURN_OFF);
            let (nodes, _) = pressed(&[r], false, &[]);
            assert!(named(&nodes, &line).is_some(), "{nodes:?}");
            assert_eq!(named(&nodes, TURN_OFF), Some(false), "{nodes:?}");
        }
    }

    /// The row of an app that is on in the file, off in the policy, with `module.<id>.off` set;
    /// `others` adds the withdrawn, earlier-copy and changed facts, which would otherwise win.
    fn unsaved_row(why: &str, others: bool) -> Row {
        let app = Installed {
            id: "m.one".into(),
            name: "One".into(),
            version: "1.0.0".into(),
            enabled: true,
            dev: false,
            dev_folder: None,
            adopted: true,
        };
        let fact = |k: &str| -> Option<Value> {
            match k.strip_prefix("module.m.one.")? {
                "state" => Some(Value::from("off")),
                "off" => Some(Value::from(why)),
                "revoked" if others => Some(serde_json::json!({"version": "1.0.0"})),
                "earlier" if others => Some(Value::from("checking")),
                _ => None,
            }
        };
        row_changed(&app, &[], &fact, None, others)
    }

    /// #1553: an app whose Off isn't saved is stopped, never Off: Turn off saves it, Start again
    /// is in the menu, and the branch wins over withdrawn, changed and earlier-copy facts.
    #[test]
    fn an_unsaved_off_row_is_stopped_never_off() {
        let more = "More actions for One";
        for (why, id) in [
            (words::OffUnsaved::Busy, "busy"),
            (words::OffUnsaved::Unsaved, "unsaved"),
        ] {
            for others in [false, true] {
                let mut r = unsaved_row(id, others);
                assert_eq!(r.state, words::STOPPED_OFF_UNSAVED);
                assert!(r.stopped && !r.off && !r.can_turn_off);
                off_unsaved_words(&mut r, r"C:\Hideout");
                let line = words::off_unsaved_line(why, r"C:\Hideout");
                assert_eq!(r.turn_on_note.as_deref(), Some(line.as_str()));
                let rows = [r];
                let (menu, _) = pressed(&rows, false, &[more]);
                for name in [TURN_OFF, START_AGAIN_ON, REMOVE_MENU] {
                    assert_eq!(named(&menu, name), Some(false), "{name}: {menu:?}");
                }
                assert_eq!(named(&menu, words::TURN_ON), None, "{menu:?}");
                assert_eq!(named(&menu, "Off"), None, "{menu:?}");
                let (_, click) = pressed(&rows, false, &[TURN_OFF]);
                assert_eq!(click, Some(Click::Primary("m.one".into(), Does::TurnOff)));
                let (_, click) = pressed(&rows, false, &[more, START_AGAIN_ON]);
                let on = Click::Primary("m.one".into(), Does::StartAgainOn);
                assert_eq!(click, Some(on));
                let (locked, click) = pressed(&rows, true, &[more]);
                assert_eq!(named(&locked, START_AGAIN_ON), Some(true), "{locked:?}");
                assert_eq!(click, None);
                // The line is a polite live region whose label is its text.
                let ctx = egui::Context::default();
                ctx.enable_accesskit();
                let t = crate::theme::tokens(false);
                let out = ctx.run(egui::RawInput::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        page_ui(ui, &t, &rows, None);
                    });
                });
                let nodes = out.platform_output.accesskit_update.unwrap().nodes;
                assert!(nodes.iter().any(|(_, n)| n.label() == Some(line.as_str())
                    && n.live() == Some(egui::accesskit::Live::Polite)));
            }
        }
        // Running again: On, and no line.
        let app = Installed {
            id: "m.one".into(),
            name: "One".into(),
            version: "1.0.0".into(),
            enabled: true,
            dev: false,
            dev_folder: None,
            adopted: false,
        };
        let fact = |k: &str| match k {
            "module.m.one.state" => Some(Value::from("running")),
            "module.m.one.off" => Some(Value::from("busy")),
            _ => None,
        };
        let mut r = row(&app, &fact, None);
        off_unsaved_words(&mut r, r"C:\Hideout");
        assert_eq!((r.state.as_str(), r.turn_on_note), ("On", None));
    }

    /// The confirm shows only under the row that was asked about, says plainly what happens
    /// (never an id), and drawing a page clicks nothing.
    #[test]
    fn the_confirm_says_what_happens_and_only_shows_when_asked() {
        let rows = [row_of("m.one", "One", true), row_of("m.two", "Two", false)];
        let (l, c) = labels_of(&rows, None);
        assert_eq!(c, None);
        let (adopted, own) = (remove_detail(true, None), remove_detail(false, None));
        for s in [adopted, own, REMOVE, CANCEL] {
            assert!(!l.iter().any(|x| x == s), "{s} shown unasked: {l:?}");
        }
        assert!(l.iter().any(|x| x == "More actions for One"), "{l:?}");

        let (l, c) = labels_of(&rows, Some("m.one"));
        assert_eq!(c, None, "the confirm never clicks itself");
        assert!(l.iter().any(|x| x == adopted), "{l:?}");
        assert!(!l.iter().any(|x| x == own), "{l:?}");
        assert!(l.iter().any(|x| x == &remove_question("One")), "{l:?}");
        assert!(l.iter().any(|x| x == REMOVE) && l.iter().any(|x| x == CANCEL));

        let (l, _) = labels_of(&rows, Some("m.two"));
        assert!(l.iter().any(|x| x == own), "{l:?}");
        assert!(!l.iter().any(|x| x == adopted), "{l:?}");

        for s in [adopted, own, REMOVE_MENU, &remove_question("x")] {
            for never in words::NEVER_SHOWN {
                assert!(!s.to_lowercase().contains(&never.to_lowercase()), "{s}");
            }
        }
    }

    #[test]
    fn the_page_copy_says_app_never_module() {
        // Same rule as the words.rs guard: one noun, "app", in what the user reads.
        let all = [
            remove_question("Art"),
            TURN_OFF.to_string(),
            REMOVE_MENU.to_string(),
            remove_detail(true, Some(true)).to_string(),
            remove_detail(false, Some(true)).to_string(),
            remove_detail(true, Some(false)).to_string(),
            remove_detail(false, Some(false)).to_string(),
            remove_detail(true, None).to_string(),
            remove_detail(false, None).to_string(),
            REMOVING.to_string(),
            remove_failed("Art"),
            remove_list_not_read("Art", "C:\\h"),
            remove_settings_not_read("Art", "C:\\h"),
            leftover_line(&card("Art", false, false, LeftoverState::Shown)),
            leftover_line(&card("Art", true, false, LeftoverState::Again)),
            leftover_line(&card("Art", false, true, LeftoverState::Again)),
            leftover_line(&card("Art", false, false, LeftoverState::Done)),
            leftover_line(&unread_card("Art")),
            leftover_line(&secrets_card("Art")),
            leftover_line(&busy_card("Art", LeftoverState::Shown)),
            leftover_line(&busy_card("Art", LeftoverState::Again)),
            FINISH_REMOVING.to_string(),
            turn_on_failed(Some("Art"), "x"),
            EMPTY_HEADING.to_string(),
            EMPTY_BODY.to_string(),
            MORE.to_string(),
            crate::settings_view::PRIVACY_LINE.to_string(),
            TITLE.to_string(),
        ];
        for line in &all {
            assert!(
                !line.to_lowercase().contains("module"),
                "module in {line:?}"
            );
        }
        assert_eq!(EMPTY_HEADING, "No apps yet");
    }

    fn card(name: &str, adopted: bool, settings_unread: bool, state: LeftoverState) -> Leftover {
        Leftover {
            name: name.into(),
            adopted,
            folder: "C:\\h".into(),
            settings_unread,
            list_unread: false,
            secrets_kept: false,
            busy: false,
            data_kept: false,
            data_why: DataWhy::default(),
            choice: DataChoice::Keep,
            state,
        }
    }

    /// The card after a try that found Hideout busy.
    fn busy_card(name: &str, state: LeftoverState) -> Leftover {
        Leftover {
            busy: true,
            ..card(name, false, false, state)
        }
    }

    /// The card after a Finish removing that could not read the list.
    fn unread_card(name: &str) -> Leftover {
        Leftover {
            list_unread: true,
            ..card(name, false, false, LeftoverState::Again)
        }
    }

    /// The card after a Finish removing that could not delete the secrets.
    fn secrets_card(name: &str) -> Leftover {
        Leftover {
            secrets_kept: true,
            ..card(name, false, false, LeftoverState::Again)
        }
    }

    /// What must hold: the confirm names secrets only as far as the answer goes, and an unknown
    /// answer never claims there are none.
    #[test]
    fn the_confirm_words_follow_what_is_known_about_saved_secrets() {
        let own =
            "Hideout forgets its permissions, stops it and deletes the copy Hideout installed.";
        let adopted = "Hideout forgets its permissions and stops it.";
        let own_rest = "Its settings stay. You can add it again later.";
        let adopted_rest = "Its own settings and files stay. You can add it again later.";
        for (stored, secrets) in [
            (
                Some(true),
                "Hideout also deletes the secrets saved for it. ",
            ),
            (Some(false), ""),
            (None, "Hideout also deletes any secrets saved for it. "),
        ] {
            assert_eq!(
                remove_detail(true, stored),
                format!("{adopted} {secrets}{adopted_rest}")
            );
            assert_eq!(
                remove_detail(false, stored),
                format!("{own} {secrets}{own_rest}")
            );
        }
    }

    #[test]
    fn an_answer_counts_only_for_the_confirm_that_still_shows() {
        let mut a = RemoveAsk::default();
        a.set_stored("art", Some(true));
        assert_eq!(a.stored(), None, "nothing was asked");
        a.ask("art");
        a.set_stored("beat", Some(false));
        assert_eq!(a.stored(), None, "another app's answer");
        a.set_stored("art", Some(false));
        assert_eq!(a.stored(), Some(false));
        a.ask("beat");
        assert_eq!(a.stored(), None, "a new ask starts unknown");
        a.cancel();
        a.set_stored("beat", Some(true));
        assert_eq!(a.stored(), None, "the confirm was cancelled");
        a.ask("art");
        a.set_stored("art", Some(true));
        assert!(a.confirm("art"));
        assert_eq!(a.stored(), None);
    }

    #[test]
    fn each_failure_says_its_own_words() {
        assert_eq!(
            remove_list_not_read("Art", "C:\\h"),
            "Couldn't remove Art. Hideout couldn't read its list of apps. Try again, or install the latest Hideout. If it still happens, you can start a new list, but you'll lose what the old one held: you'll have to add every app again, allow what it asks for and enter its secrets again, and Hideout will forget which versions it has already seen, so it could accept an older one again. To start a new list, choose Quit Hideout in the tray menu. Then move inventory.json out of C:\\h. Then open Hideout and add your apps."
        );
        assert_eq!(
            remove_settings_not_read("Art", "C:\\h"),
            "Couldn't remove Art. Hideout couldn't read its settings file. Close any program that has hideout.toml in C:\\h open, and undo any change you made to it. If that doesn't help, move it out of that folder, which resets Hideout's own settings, such as which apps are on. Then choose Try again."
        );
        let installed = "Close any program or folder window using its files, or Hideout's settings file (hideout.toml in C:\\h). If that file is read-only, turn that off. Then choose Finish removing.";
        let adopted = "Close any program that has hideout.toml in C:\\h open. If the file is read-only, turn that off. Then choose Finish removing.";
        let unread = "Close any program that has hideout.toml in C:\\h open, and undo any change you made to it. If that doesn't help, move it out of that folder, which resets Hideout's own settings, such as which apps are on. Then choose Finish removing.";
        for (is_adopted, settings_unread, first, steps) in [
            (false, false, "couldn't finish cleaning up", installed),
            (true, false, "couldn't update its settings file", adopted),
            (false, true, "couldn't read its settings file", unread),
            (true, true, "couldn't read its settings file", unread),
        ] {
            let shown = card("Art", is_adopted, settings_unread, LeftoverState::Shown);
            assert_eq!(
                leftover_line(&shown),
                format!("Art was removed, but Hideout {first}. {steps}")
            );
            let again = card("Art", is_adopted, settings_unread, LeftoverState::Again);
            assert_eq!(
                leftover_line(&again),
                format!("Hideout still couldn't finish cleaning up after Art. {steps} You can also choose Close: Art stays removed and some leftovers stay on this PC.")
            );
        }
        assert_eq!(
            leftover_line(&card("Art", false, false, LeftoverState::Done)),
            "Finished removing Art."
        );
    }

    fn gone(settings_unread: bool) -> RemoveFailure {
        RemoveFailure::Gone {
            folder: "C:\\h".into(),
            settings_unread,
        }
    }

    /// What must hold: the data pick starts at Keep, survives a failed Remove's Try again,
    /// goes with Cancel, and the card of a data-kept failure remembers it.
    #[test]
    fn the_data_pick_starts_at_keep_and_follows_the_retry_rules() {
        let mut a = RemoveAsk::default();
        a.ask("art");
        assert_eq!(a.choice(), DataChoice::Keep);
        a.set_choice(DataChoice::Delete);
        a.cancel();
        assert_eq!(a.choice(), DataChoice::Keep, "Cancel forgets it");
        a.ask("art");
        assert_eq!(a.choice(), DataChoice::Keep);
        a.set_choice(DataChoice::Delete);
        assert!(a.confirm("art"));
        assert_eq!(a.confirmed_choice("art"), DataChoice::Delete);
        a.failed("art", Some(("Art".into(), false)), RemoveFailure::Kept);
        a.ask("art");
        assert_eq!(a.choice(), DataChoice::Delete, "Try again keeps the pick");
        a.cancel();
        a.ask("art");
        assert_eq!(a.choice(), DataChoice::Keep, "a new question after Cancel");
        a.set_choice(DataChoice::Delete);
        a.ask("other");
        assert_eq!(a.choice(), DataChoice::Keep, "another app starts at Keep");
    }

    /// What one frame of the confirm shows: the accessibility nodes, the focused node, the
    /// visible text and the click that came out.
    struct Shown {
        nodes: Vec<(egui::accesskit::NodeId, egui::accesskit::Node)>,
        focus: egui::accesskit::NodeId,
        visible: Vec<String>,
        click: Option<Click>,
    }

    fn visible_text(shape: &egui::epaint::Shape, out: &mut Vec<String>) {
        match shape {
            egui::epaint::Shape::Text(t) => out.push(t.galley.text().to_string()),
            egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| visible_text(s, out)),
            _ => {}
        }
    }

    impl Shown {
        fn node(&self, role: egui::accesskit::Role, label: &str) -> Option<&egui::accesskit::Node> {
            self.nodes
                .iter()
                .map(|(_, n)| n)
                .find(|n| n.role() == role && n.label() == Some(label))
        }
        fn id_of(&self, label: &str) -> egui::accesskit::NodeId {
            self.nodes
                .iter()
                .find(|(_, n)| n.label() == Some(label))
                .unwrap_or_else(|| panic!("nothing named {label}"))
                .0
        }
        fn focused(&self) -> Option<&str> {
            self.nodes
                .iter()
                .find(|(id, _)| *id == self.focus)
                .and_then(|(_, n)| n.label())
        }
        fn sees(&self, text: &str) -> bool {
            self.visible.iter().any(|v| v == text)
        }
        fn radios(&self) -> Vec<&str> {
            let mut r: Vec<_> = self
                .nodes
                .iter()
                .map(|(_, n)| n)
                .filter(|n| n.role() == egui::accesskit::Role::RadioButton)
                .map(|n| (n.bounds().map_or(0.0, |b| b.y0), n.label().unwrap_or("")))
                .collect();
            r.sort_by(|a, b| a.0.total_cmp(&b.0));
            r.into_iter().map(|(_, l)| l).collect()
        }
        fn picked(&self, label: &str) -> Option<bool> {
            self.node(egui::accesskit::Role::RadioButton, label)
                .map(|n| n.toggled() == Some(egui::accesskit::Toggled::True))
        }
    }

    /// The confirm of "Two" (an app Hideout installed), frame after frame in one context.
    struct Confirm {
        ctx: egui::Context,
        rows: Vec<Row>,
    }

    impl Confirm {
        fn new(adopted: bool) -> Self {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            Confirm {
                ctx,
                rows: vec![row_of("m.two", "Two", adopted)],
            }
        }
        fn frame(
            &self,
            choice: DataChoice,
            no_choice: Option<DataRule>,
            events: Vec<egui::Event>,
        ) -> Shown {
            let t = crate::theme::tokens(false);
            let mut click = None;
            let raw = egui::RawInput {
                events,
                ..Default::default()
            };
            let out = self.ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let top = Top {
                        remove: Some("m.two"),
                        choice,
                        no_choice,
                        can_remove: true,
                        ..Top::default()
                    };
                    click = page_ui_with(ui, &t, &self.rows, top);
                });
            });
            let mut visible = Vec::new();
            for s in &out.shapes {
                visible_text(&s.shape, &mut visible);
            }
            let update = out.platform_output.accesskit_update.unwrap();
            Shown {
                nodes: update.nodes,
                focus: update.focus,
                visible,
                click,
            }
        }
        /// Two frames, so the first frame's focus request has landed.
        fn settled(&self, choice: DataChoice, no_choice: Option<DataRule>) -> Shown {
            self.frame(choice, no_choice, Vec::new());
            self.frame(choice, no_choice, Vec::new())
        }
    }

    fn key(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
        [true, false]
            .map(|pressed| egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            })
            .into()
    }

    fn click_node(id: egui::accesskit::NodeId) -> Vec<egui::Event> {
        vec![egui::Event::AccessKitActionRequest(
            egui::accesskit::ActionRequest {
                action: egui::accesskit::Action::Click,
                target: id,
                data: None,
            },
        )]
    }

    /// Acceptance 1 and 9 of #1972: an app with an `ask` policy shows the group label, Keep my
    /// data (picked) and Delete my data too with their lines, in that order, Remove then Cancel,
    /// Cancel holding the focus; each radio's accessible name is exactly its visible text.
    #[test]
    fn the_confirm_asks_keep_or_delete_with_names_equal_to_the_visible_text() {
        for adopted in [false, true] {
            let c = Confirm::new(adopted);
            let f = c.settled(DataChoice::Keep, None);
            assert_eq!(f.radios(), [KEEP_DATA, DELETE_DATA]);
            assert_eq!(f.picked(KEEP_DATA), Some(true), "Keep is selected");
            assert_eq!(f.picked(DELETE_DATA), Some(false));
            for said in [KEEP_DATA, DELETE_DATA, REMOVE, CANCEL] {
                assert!(f.sees(said), "{said} is not visible text: {:?}", f.visible);
            }
            let group = data_question("Two");
            assert!(f.sees(&group));
            let node = f.node(egui::accesskit::Role::RadioGroup, &group);
            assert!(node.is_some(), "the radios have their group's name");
            assert!(f.sees(&keep_detail("Two")));
            assert!(f.sees(&delete_detail(adopted, "Two")));
            assert!(f.node(egui::accesskit::Role::Button, REMOVE).is_some());
            assert!(f.node(egui::accesskit::Role::Button, CANCEL).is_some());
            assert_eq!(f.focused(), Some(CANCEL), "the safe button has the focus");
            // The order on screen: Keep above Delete above the buttons, Remove before Cancel.
            let y = |label| {
                let n = f.nodes.iter().map(|(_, n)| n);
                n.filter(|n| n.label() == Some(label))
                    .find_map(|n| n.bounds())
                    .unwrap_or_else(|| panic!("no bounds for {label}"))
            };
            assert!(y(KEEP_DATA).y0 < y(DELETE_DATA).y0);
            assert!(y(DELETE_DATA).y1 <= y(REMOVE).y0);
            assert!(y(REMOVE).x0 < y(CANCEL).x0);
        }
    }

    /// The button says what the click does: Delete picked reads "Remove and delete data", and
    /// that is its accessible name too. Drawing never clicks.
    #[test]
    fn the_button_reads_remove_and_delete_data_while_delete_is_picked() {
        let c = Confirm::new(false);
        let keep = c.settled(DataChoice::Keep, None);
        assert!(keep.node(egui::accesskit::Role::Button, REMOVE).is_some());
        assert!(!keep.sees(REMOVE_AND_DELETE));
        assert_eq!(keep.click, None);
        let del = c.settled(DataChoice::Delete, None);
        assert_eq!(del.picked(DELETE_DATA), Some(true));
        assert_eq!(del.picked(KEEP_DATA), Some(false));
        assert!(del.sees(REMOVE_AND_DELETE));
        assert!(del
            .node(egui::accesskit::Role::Button, REMOVE_AND_DELETE)
            .is_some());
        assert!(!del.sees(REMOVE) && del.node(egui::accesskit::Role::Button, REMOVE).is_none());
        assert_eq!(del.click, None);
        assert_eq!(remove_button(DataChoice::Keep), "Remove");
        assert_eq!(remove_button(DataChoice::Delete), "Remove and delete data");
    }

    /// A click on a radio is only a pick (nothing is removed); picking what is picked says
    /// nothing; only the Remove button removes.
    #[test]
    fn a_radio_click_only_picks() {
        let c = Confirm::new(false);
        let f = c.settled(DataChoice::Keep, None);
        let del = c.frame(DataChoice::Keep, None, click_node(f.id_of(DELETE_DATA)));
        assert_eq!(del.click, Some(Click::PickData(DataChoice::Delete)));
        let again = c.frame(DataChoice::Keep, None, click_node(f.id_of(KEEP_DATA)));
        assert_eq!(again.click, None, "Keep is already picked");
        let f = c.settled(DataChoice::Delete, None);
        let back = c.frame(DataChoice::Delete, None, click_node(f.id_of(KEEP_DATA)));
        assert_eq!(back.click, Some(Click::PickData(DataChoice::Keep)));
        let go = c.frame(
            DataChoice::Delete,
            None,
            click_node(f.id_of(REMOVE_AND_DELETE)),
        );
        assert_eq!(go.click, Some(Click::Remove("m.two".into())));
    }

    /// Policy `keep`, or a rule that can't be read: no radios, no way to pick Delete, one plain
    /// line saying why; the button is Remove even if a Delete pick was left over.
    #[test]
    fn an_app_with_no_choice_shows_why_instead_of_the_radios() {
        let c = Confirm::new(false);
        for (rule, line) in [
            (DataRule::Keeps, data_always_kept("Two")),
            (DataRule::CantRead, data_cant_read("Two")),
        ] {
            for left_over in [DataChoice::Keep, DataChoice::Delete] {
                let f = c.settled(left_over, Some(rule));
                assert!(f.radios().is_empty(), "{:?}", f.visible);
                for gone in [KEEP_DATA, DELETE_DATA, REMOVE_AND_DELETE] {
                    assert!(!f.sees(gone), "{gone} shown for {rule:?}");
                }
                assert!(!f.sees(&data_question("Two")));
                assert!(f.sees(&line), "{rule:?}: {:?}", f.visible);
                assert!(f.node(egui::accesskit::Role::Button, REMOVE).is_some());
            }
        }
        assert!(data_always_kept("Two").contains("stays on this PC"));
        assert_eq!(
            data_cant_read("Two"),
            "Hideout can't read what Two says about its data, so its data stays on this PC. If you add Two again, it can use it again."
        );
    }

    /// Keyboard: Tab order is Keep, Delete, Remove, Cancel (Cancel first); the arrows move the
    /// pick and the focus inside the group; Enter on a radio removes nothing; Escape cancels.
    #[test]
    fn the_keyboard_reaches_the_radios_and_escape_cancels() {
        use egui::{Key, Modifiers};
        let c = Confirm::new(false);
        c.settled(DataChoice::Keep, None);
        // Shift+Tab from Cancel: Remove, then Delete, then Keep.
        c.frame(DataChoice::Keep, None, key(Key::Tab, Modifiers::SHIFT));
        let f = c.frame(DataChoice::Keep, None, Vec::new());
        assert_eq!(f.focused(), Some(REMOVE));
        c.frame(DataChoice::Keep, None, key(Key::Tab, Modifiers::SHIFT));
        let f = c.frame(DataChoice::Keep, None, Vec::new());
        assert_eq!(f.focused(), Some(DELETE_DATA));
        // An arrow keeps the focus in the group and picks the other radio.
        let up = c.frame(DataChoice::Keep, None, key(Key::ArrowUp, Modifiers::NONE));
        assert_eq!(up.click, None, "Keep is already picked");
        let f = c.frame(DataChoice::Keep, None, Vec::new());
        assert_eq!(
            f.focused(),
            Some(KEEP_DATA),
            "the arrow moved the focus inside the group"
        );
        let down = c.frame(DataChoice::Keep, None, key(Key::ArrowDown, Modifiers::NONE));
        assert_eq!(down.click, Some(Click::PickData(DataChoice::Delete)));
        let f = c.frame(DataChoice::Delete, None, Vec::new());
        assert_eq!(f.focused(), Some(DELETE_DATA));
        // Enter on a radio is at most a pick, never the Remove.
        let enter = c.frame(DataChoice::Delete, None, key(Key::Enter, Modifiers::NONE));
        assert!(
            !matches!(enter.click, Some(Click::Remove(_))),
            "{:?}",
            enter.click
        );
        // Escape cancels from anywhere in the confirm.
        let esc = c.frame(DataChoice::Delete, None, key(Key::Escape, Modifiers::NONE));
        assert_eq!(esc.click, Some(Click::CancelRemove));
    }

    /// The radios sit inside their named group in the accessibility tree, and the group is named
    /// once: the visible label above them has no node of its own that a reader would say again.
    #[test]
    fn the_radios_are_children_of_their_named_group() {
        let c = Confirm::new(false);
        let f = c.settled(DataChoice::Keep, None);
        let group = data_question("Two");
        let (gid, g) = f
            .nodes
            .iter()
            .find(|(_, n)| n.role() == egui::accesskit::Role::RadioGroup)
            .expect("a radio group");
        assert_eq!(g.label(), Some(group.as_str()));
        for label in [KEEP_DATA, DELETE_DATA] {
            let radio = f.id_of(label);
            assert!(g.children().contains(&radio), "{label} is not in the group");
        }
        let _ = gid;
        let said: Vec<_> = f
            .nodes
            .iter()
            .filter(|(_, n)| n.label() == Some(group.as_str()) && !n.is_hidden())
            .collect();
        assert_eq!(said.len(), 1, "the group's name is read once");
    }

    /// Tab goes Keep, Delete, Remove, Cancel and then round to Keep; Shift+Tab goes back.
    /// Cancel holds the focus first. (Paths in the cards are exempt from the banned words.)
    #[test]
    fn tab_walks_keep_delete_remove_cancel_and_back() {
        use egui::{Key, Modifiers};
        let c = Confirm::new(false);
        let mut f = c.settled(DataChoice::Keep, None);
        assert_eq!(f.focused(), Some(CANCEL));
        // The row's own buttons come before the confirm; only the confirm's controls count.
        let mut forward: Vec<String> = Vec::new();
        for _ in 0..8 {
            c.frame(DataChoice::Keep, None, key(Key::Tab, Modifiers::NONE));
            f = c.frame(DataChoice::Keep, None, Vec::new());
            let at = f.focused().unwrap_or("").to_string();
            let ours = [KEEP_DATA, DELETE_DATA, REMOVE, CANCEL].contains(&at.as_str());
            if ours && forward.last() != Some(&at) {
                forward.push(at);
            }
        }
        assert_eq!(
            forward[..4],
            [KEEP_DATA, DELETE_DATA, REMOVE, CANCEL],
            "{forward:?}"
        );
        let c = Confirm::new(false);
        c.settled(DataChoice::Keep, None);
        let mut back = Vec::new();
        for _ in 0..3 {
            c.frame(DataChoice::Keep, None, key(Key::Tab, Modifiers::SHIFT));
            f = c.frame(DataChoice::Keep, None, Vec::new());
            back.push(f.focused().unwrap_or("").to_string());
        }
        assert_eq!(back, [REMOVE, DELETE_DATA, KEEP_DATA]);
    }

    /// After Escape the confirm is gone and the focus is not left on a control that vanished
    /// (the radios hold an arrow-key lock while focused).
    #[test]
    fn the_focus_is_not_stuck_on_a_radio_after_cancel() {
        use egui::{Key, Modifiers};
        let c = Confirm::new(false);
        c.settled(DataChoice::Keep, None);
        for _ in 0..2 {
            c.frame(DataChoice::Keep, None, key(Key::Tab, Modifiers::SHIFT));
        }
        let on_radio = c.frame(DataChoice::Keep, None, Vec::new());
        assert_eq!(on_radio.focused(), Some(DELETE_DATA));
        let esc = c.frame(DataChoice::Keep, None, key(Key::Escape, Modifiers::NONE));
        assert_eq!(esc.click, Some(Click::CancelRemove));
        // The page answers Cancel: the confirm is no longer asked for.
        let t = crate::theme::tokens(false);
        let rows = [row_of("m.two", "Two", false)];
        let mut after = None;
        for _ in 0..2 {
            let out = c.ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let top = Top {
                        can_remove: true,
                        ..Top::default()
                    };
                    let _ = page_ui_with(ui, &t, &rows, top);
                });
            });
            after = out.platform_output.accesskit_update;
        }
        let update = after.unwrap();
        let focused = update
            .nodes
            .iter()
            .find(|(id, _)| *id == update.focus)
            .and_then(|(_, n)| n.label());
        for gone in [KEEP_DATA, DELETE_DATA, REMOVE, CANCEL] {
            assert_ne!(
                focused,
                Some(gone),
                "the focus is on a control that is gone"
            );
        }
        // Arrow keys now move nothing and are not swallowed by a stale lock.
        assert!(update
            .nodes
            .iter()
            .all(|(_, n)| n.role() != egui::accesskit::Role::RadioButton));
    }

    /// The pick lives in [`RemoveAsk`]: Keep by default and for every new question, Delete only
    /// by `set_choice`, kept for Try again, cleared by Cancel; an app that keeps its data
    /// ignores a pick, so nothing but Keep is ever confirmed for it.
    #[test]
    fn the_pick_defaults_to_keep_and_follows_try_again_and_cancel() {
        let mut a = RemoveAsk::default();
        assert_eq!(a.choice(), DataChoice::Keep);
        a.ask("art");
        assert_eq!(a.choice(), DataChoice::Keep);
        assert!(a.confirm("art"));
        assert_eq!(a.confirmed_choice("art"), DataChoice::Keep, "no pick, Keep");
        a.ask("art");
        a.set_choice(DataChoice::Delete);
        assert!(a.confirm("art"));
        assert_eq!(a.confirmed_choice("art"), DataChoice::Delete);
        // Failed, then Try again: the same pick; Cancel then ask: Keep.
        a.capture("art", "Art", false);
        a.failed("art", None, RemoveFailure::Kept);
        a.ask("art");
        assert_eq!(
            a.choice(),
            DataChoice::Delete,
            "a retry keeps the last pick"
        );
        a.cancel();
        a.ask("art");
        assert_eq!(a.choice(), DataChoice::Keep, "Cancel forgot it");
        assert_eq!(a.confirmed_choice("art"), DataChoice::Keep);
        // An app with no choice (its maker keeps the data, or its rule can't be read).
        a.set_choice(DataChoice::Delete);
        for rule in [DataRule::Keeps, DataRule::CantRead] {
            a.ask("art");
            a.set_rule("other", rule);
            assert_eq!(a.rule(), DataRule::Asks, "only the app asked about");
            a.set_rule("art", rule);
            assert_eq!(a.rule(), rule);
            assert_eq!(a.choice(), DataChoice::Keep);
            a.set_choice(DataChoice::Delete);
            assert_eq!(a.choice(), DataChoice::Keep, "no pick for such an app");
            a.confirm("art");
            assert_eq!(a.confirmed_choice("art"), DataChoice::Keep);
        }
        a.ask("art");
        assert_eq!(a.rule(), DataRule::Asks, "a new question asks again");
    }

    /// A Delete is forgotten once its Remove is over: a card that finished or was closed, and a
    /// row that left the list. Only a failed state (Try again) brings a pick back; an app listed
    /// again, or a row that was Removing, starts at Keep.
    #[test]
    fn a_finished_removes_pick_never_comes_back() {
        let fresh = || {
            let mut a = RemoveAsk::default();
            a.ask("art");
            a.set_choice(DataChoice::Delete);
            a.confirm("art");
            a.capture("art", "Art", false);
            a
        };
        // The Remove worked: the row goes with the list, then the app is added and asked again.
        let mut a = fresh();
        a.set("art", Removal::Removing);
        a.retain_listed(|_| false);
        a.ask("art");
        assert_eq!(a.choice(), DataChoice::Keep);
        assert_eq!(a.confirmed_choice("art"), DataChoice::Keep);
        // Still Removing when asked again (not a failed state): Keep.
        let mut a = fresh();
        a.set("art", Removal::Removing);
        a.ask("art");
        assert_eq!(a.choice(), DataChoice::Keep, "Removing is not a retry");
        // A failed state is a retry, through a list that still has the row.
        for failed in [
            Removal::Failed,
            Removal::ListNotRead("C:\\h".into()),
            Removal::SettingsNotRead("C:\\h".into()),
        ] {
            let mut a = fresh();
            a.set("art", failed);
            a.retain_listed(|_| true);
            a.ask("art");
            assert_eq!(a.choice(), DataChoice::Delete);
        }
        // A card: finishing it, or closing it, forgets the pick.
        for finish in [true, false] {
            let mut a = fresh();
            a.failed(
                "art",
                None,
                RemoveFailure::Gone {
                    folder: "C:\\h".into(),
                    settings_unread: false,
                },
            );
            assert_eq!(a.leftovers()["art"].choice, DataChoice::Delete);
            if finish {
                a.finished("art", Ok(()));
            } else {
                a.close_leftover("art");
            }
            assert_eq!(a.confirmed_choice("art"), DataChoice::Keep);
            a.ask("art");
            assert_eq!(a.choice(), DataChoice::Keep);
        }
    }

    fn data_card(why: DataWhy, state: LeftoverState) -> Leftover {
        Leftover {
            data_kept: true,
            data_why: why,
            choice: DataChoice::Delete,
            ..card("Art", false, false, state)
        }
    }

    /// The card for data that stays: a file in use (first and again), a restarted Hideout and a
    /// linked data folder, each saying what to do next; the last two offer no Finish removing.
    #[test]
    fn the_data_kept_card_says_why_and_what_to_do() {
        let use_first = data_card(DataWhy::InUse, LeftoverState::Shown);
        assert_eq!(
            leftover_line(&use_first),
            "Art was removed, but Hideout couldn't delete all of its data because a file is in use. Close any program or folder window using Art's files, then choose Finish removing."
        );
        let use_again = data_card(DataWhy::InUse, LeftoverState::Again);
        assert_eq!(
            leftover_line(&use_again),
            "Hideout still couldn't delete all of Art's data because a file is in use. Close any program or folder window using it, then choose Finish removing. You can also choose Close: Art stays removed and some of its data stays on this PC."
        );
        let restarted = data_card(DataWhy::NotChecked, LeftoverState::Shown);
        let line = leftover_line(&restarted);
        assert_eq!(
            line,
            "Art was removed, but Hideout couldn't check that it may delete its data, so it kept it. To delete it, add Art again, then remove it and pick Delete my data too. Or choose Close to leave the data on this PC."
        );
        assert_eq!(
            leftover_line(&data_card(DataWhy::NotChecked, LeftoverState::Again)),
            line
        );
        let link = data_card(
            DataWhy::Link("C:\\h\\modules\\m.a".into()),
            LeftoverState::Shown,
        );
        assert_eq!(
            leftover_line(&link),
            "Art was removed. Hideout didn't delete its data, because one of its folders points to another place. If you want the data gone, delete the folder C:\\h\\modules\\m.a yourself. That also deletes Art's settings. Leave the folders next to it alone: they belong to other apps. Or choose Close."
        );
        let shared = data_card(DataWhy::SharedLink, LeftoverState::Shown);
        assert_eq!(
            leftover_line(&shared),
            "Art was removed. Hideout didn't delete Art's data because a folder it keeps its apps in points somewhere else. Leave the folders around it alone: they belong to other apps. Choose Close to continue."
        );
        assert!(
            !leftover_line(&shared).contains("C:\\"),
            "no folder to delete is named"
        );
        // A data card of the Done state is the plain success line.
        assert_eq!(
            leftover_line(&data_card(DataWhy::InUse, LeftoverState::Done)),
            "Finished removing Art."
        );

        let buttons = |l: Leftover| {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let t = crate::theme::tokens(false);
            let cards: Leftovers = [("m.a".to_string(), l)].into();
            let mut labels = Vec::new();
            for _ in 0..2 {
                let out = ctx.run(egui::RawInput::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let top = Top {
                            leftovers: Some(&cards),
                            can_remove: true,
                            ..Top::default()
                        };
                        let _ = page_ui_with(ui, &t, &[], top);
                    });
                });
                let update = out.platform_output.accesskit_update.unwrap();
                let focus = update
                    .nodes
                    .iter()
                    .find(|(id, _)| *id == update.focus)
                    .and_then(|(_, n)| n.label().map(String::from));
                labels = update
                    .nodes
                    .iter()
                    .filter(|(_, n)| n.role() == egui::accesskit::Role::Button)
                    .filter_map(|(_, n)| n.label().map(String::from))
                    .collect::<Vec<_>>();
                labels.push(format!("focus:{}", focus.unwrap_or_default()));
            }
            labels
        };
        for retry in [use_first, use_again] {
            let b = buttons(retry);
            assert!(b.contains(&FINISH_REMOVING.to_string()) && b.contains(&CLOSE.to_string()));
            assert!(b.contains(&format!("focus:{FINISH_REMOVING}")), "{b:?}");
        }
        for stuck in [restarted, link, shared] {
            let b = buttons(stuck);
            assert!(
                !b.contains(&FINISH_REMOVING.to_string()),
                "nothing to retry: {b:?}"
            );
            assert!(b.contains(&CLOSE.to_string()));
            assert!(b.contains(&format!("focus:{CLOSE}")), "{b:?}");
        }
    }

    /// A data failure carries why to the card, on the Remove and on a later Finish removing.
    #[test]
    fn a_data_failure_gives_its_reason_to_the_card() {
        let kept = |why| RemoveFailure::DataKept {
            folder: "C:\\h".into(),
            why,
        };
        let mut a = RemoveAsk::default();
        a.capture("art", "Art", false);
        a.failed("art", None, kept(DataWhy::Link("C:\\h\\app-data".into())));
        assert_eq!(
            a.leftovers()["art"].data_why,
            DataWhy::Link("C:\\h\\app-data".into())
        );
        a.finished("art", Err(kept(DataWhy::NotChecked)));
        assert_eq!(a.leftovers()["art"].data_why, DataWhy::NotChecked);
        a.finished("art", Err(kept(DataWhy::InUse)));
        assert_eq!(a.leftovers()["art"].data_why, DataWhy::InUse);
        assert!(DataWhy::InUse.can_retry());
        assert!(!DataWhy::NotChecked.can_retry() && !DataWhy::SharedLink.can_retry());
        assert!(!DataWhy::Link("x".into()).can_retry());
    }

    /// Every new string keeps to the app's words (never module, plugin, hash, grant, provider,
    /// runner, vendor, token, SDK, ACP, LM Studio, VRAM) and each refusal ends in a next step.
    #[test]
    fn the_new_copy_uses_no_internal_words_and_every_refusal_has_a_next_step() {
        let banned = [
            "module",
            "plugin",
            "hash",
            "grant",
            "provider",
            "runner",
            "vendor",
            "token",
            "sdk",
            "acp",
            "lm studio",
            "vram",
        ];
        let mut all = vec![
            KEEP_DATA.to_string(),
            DELETE_DATA.to_string(),
            REMOVE_AND_DELETE.to_string(),
            NOT_CHECKED.to_string(),
            data_cant_read("Art"),
        ];
        for name in ["Art", "Foxglove"] {
            all.push(data_question(name));
            all.push(keep_detail(name));
            all.push(delete_detail(true, name));
            all.push(delete_detail(false, name));
            all.push(data_always_kept(name));
        }
        let whys = [
            DataWhy::InUse,
            DataWhy::NotChecked,
            DataWhy::SharedLink,
            DataWhy::Link("C:\\h\\modules\\m.a".into()),
        ];
        let mut refusals = Vec::new();
        for why in whys {
            for state in [LeftoverState::Shown, LeftoverState::Again] {
                refusals.push(leftover_line(&data_card(why.clone(), state)));
            }
        }
        for line in refusals.iter().chain(&all) {
            // A folder's path is the user's own and is exempt.
            let low = line
                .to_lowercase()
                .replace(&r"C:\h\modules\m.a".to_lowercase(), "");
            for word in banned {
                assert!(!low.contains(word), "{line:?} says {word:?}");
            }
        }
        for line in &refusals {
            assert!(
                line.to_lowercase().contains("choose "),
                "no next step in {line:?}"
            );
        }
        assert!(all[0..3].iter().all(|s| s.len() < 40));
        assert!(delete_detail(true, "Art").ends_with("This can't be undone."));
        assert!(delete_detail(false, "Art").ends_with("This can't be undone."));
    }

    /// What must hold: a data-kept failure leaves a card that says only the data is left and
    /// carries the pick; Finish removing keeps that until another reason replaces it.
    #[test]
    fn a_data_kept_failure_leaves_a_card_with_the_pick() {
        let kept = || RemoveFailure::DataKept {
            folder: "C:\\h".into(),
            why: DataWhy::InUse,
        };
        let mut a = RemoveAsk::default();
        a.ask("art");
        a.set_choice(DataChoice::Delete);
        a.confirm("art");
        a.capture("art", "Art", false);
        a.failed("art", None, kept());
        let l = &a.leftovers()["art"];
        assert!((l.data_kept, l.choice) == (true, DataChoice::Delete));
        assert!(!l.busy && !l.secrets_kept && !l.list_unread && !l.settings_unread);
        assert_eq!(a.state("art"), Some(Removal::Removing));
        a.finished("art", Err(kept()));
        assert!(a.leftovers()["art"].data_kept);
        assert_eq!(a.leftovers()["art"].state, LeftoverState::Again);
        a.finished("art", Err(RemoveFailure::SecretsKept));
        assert!(!a.leftovers()["art"].data_kept);
        a.finished("art", Err(kept()));
        a.finished("art", Ok(()));
        assert_eq!(a.leftovers()["art"].state, LeftoverState::Done);
    }

    /// What must hold: a card whose last try found Hideout busy gives that reason, the same
    /// for an adopted and an installed app, and a later different outcome takes it back.
    #[test]
    fn a_busy_hideout_is_the_reason_the_card_gives() {
        let busy = || RemoveFailure::Busy {
            folder: "C:\\h".into(),
        };
        let first = "Art was removed, but Hideout was busy and couldn't finish cleaning up. Choose Finish removing in a moment.";
        let again = "Hideout still couldn't finish cleaning up after Art, because Hideout was busy. Choose Finish removing in a moment. You can also choose Close: some leftovers may stay on this PC.";
        for adopted in [true, false] {
            let mut a = RemoveAsk::default();
            a.capture("art", "Art", adopted);
            a.failed("art", None, busy());
            assert_eq!(a.leftovers()["art"].adopted, adopted);
            assert_eq!(leftover_line(&a.leftovers()["art"]), first);
            assert_eq!(a.state("art"), Some(Removal::Removing));
            a.finished("art", Err(busy()));
            assert_eq!(leftover_line(&a.leftovers()["art"]), again);
            for other in [
                gone(false),
                gone(true),
                RemoveFailure::SecretsKept,
                RemoveFailure::ListNotRead {
                    folder: "C:\\h".into(),
                },
            ] {
                a.finished("art", Err(other));
                assert!(!leftover_line(&a.leftovers()["art"]).contains("busy"));
                a.finished("art", Err(busy()));
                assert_eq!(leftover_line(&a.leftovers()["art"]), again);
                assert_eq!(a.state("art"), Some(Removal::Removing), "the card stays");
            }
            // A first failure of another cause, then a busy Finish removing.
            a.failed("art", None, gone(false));
            assert!(!leftover_line(&a.leftovers()["art"]).contains("busy"));
            a.finished("art", Err(busy()));
            assert_eq!(leftover_line(&a.leftovers()["art"]), again);
            a.finished("art", Ok(()));
            assert_eq!(
                leftover_line(&a.leftovers()["art"]),
                "Finished removing Art."
            );
        }
    }

    #[test]
    fn a_removed_apps_card_stays_until_it_is_finished_closed_or_listed_again() {
        let mut a = RemoveAsk::default();
        a.capture("art", "Art", false);
        a.failed("art", Some(("Other".into(), true)), gone(false));
        assert_eq!(
            a.leftovers()["art"],
            card("Art", false, false, LeftoverState::Shown),
            "the name and kind from the confirm"
        );
        assert_eq!(a.state("art"), Some(Removal::Removing));
        a.retain_listed(|_| false);
        assert!(a.leftovers().contains_key("art"), "the row went");
        assert_eq!(a.state("art"), Some(Removal::Removing), "a stale row");
        // A list read before the removal says nothing new about the saved list.
        a.listed_again("art", &gone(false));
        a.listed_again(
            "art",
            &RemoveFailure::ListNotRead {
                folder: "C:\\h".into(),
            },
        );
        assert!(a.leftovers().contains_key("art"));
        a.finished("art", Err(gone(true)));
        assert_eq!(
            a.leftovers()["art"],
            card("Art", false, true, LeftoverState::Again)
        );
        let unread = || RemoveFailure::ListNotRead {
            folder: "C:\\h".into(),
        };
        let unread_line = "Hideout still couldn't finish cleaning up after Art, because it couldn't read its list of apps. Close any program that has inventory.json in C:\\h open, and undo any change you made to it. Then choose Finish removing. You can also choose Close: some leftovers may stay on this PC.";
        let secrets_line = "Hideout still couldn't finish cleaning up after Art, because it couldn't delete the secrets saved for it. Choose Finish removing to try again. You can also choose Close: Art stays removed and its saved secrets may stay on this PC.";
        let own_line = |settings_unread| {
            leftover_line(&card("Art", false, settings_unread, LeftoverState::Again))
        };
        // Each outcome says its own line, and a later different one takes it back.
        for (outcome, line) in [
            (unread(), unread_line.to_string()),
            (gone(true), own_line(true)),
            (RemoveFailure::SecretsKept, secrets_line.to_string()),
            (unread(), unread_line.to_string()),
            (RemoveFailure::SecretsKept, secrets_line.to_string()),
            (gone(false), own_line(false)),
        ] {
            a.finished("art", Err(outcome));
            assert_eq!(leftover_line(&a.leftovers()["art"]), line);
            assert_eq!(a.state("art"), Some(Removal::Removing), "the card stays");
        }
        a.finished("art", Ok(()));
        assert_eq!(a.leftovers()["art"].state, LeftoverState::Done);
        a.ask("beat");
        assert!(a.leftovers().is_empty(), "the success line goes");

        for now in [
            RemoveFailure::Kept,
            RemoveFailure::SettingsNotRead {
                folder: "C:\\h".into(),
            },
        ] {
            a.failed("art", None, gone(false));
            a.listed_again("art", &now);
            assert!(a.leftovers().is_empty());
            assert_eq!(a.state("art"), None);
            a.failed("art", None, gone(false));
            a.finished("art", Err(now));
            assert!(a.leftovers().is_empty());
            assert_eq!(a.state("art"), None);
        }
        // Nothing known about the app: it counts as adopted, so no file is deleted for it.
        let mut a = RemoveAsk::default();
        a.failed("m.x", None, gone(false));
        assert!(a.leftovers()["m.x"].adopted);
        a.close_leftover("m.x");
        assert!(a.leftovers().is_empty());
    }

    /// One frame of the page with `leftovers`: the accessibility nodes' labels, the focused
    /// node's label and the click.
    fn card_frame(
        ctx: &egui::Context,
        leftovers: &Leftovers,
        remove: Option<&str>,
        raw: egui::RawInput,
    ) -> (Vec<String>, Option<String>, Option<Click>) {
        let t = crate::theme::tokens(false);
        let rows: Vec<Row> = remove
            .map(|id| row_of(id, "Two", false))
            .into_iter()
            .collect();
        let mut clicked = None;
        let out = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let top = Top {
                    remove,
                    leftovers: Some(leftovers),
                    can_remove: true,
                    ..Top::default()
                };
                clicked = page_ui_with(ui, &t, &rows, top);
            });
        });
        let update = out.platform_output.accesskit_update.unwrap();
        let text = |n: &egui::accesskit::Node| n.label().or(n.value()).map(String::from);
        let focused = update
            .nodes
            .iter()
            .find(|(id, _)| *id == update.focus)
            .and_then(|(_, n)| text(n));
        let labels = update.nodes.iter().filter_map(|(_, n)| text(n)).collect();
        (labels, focused, clicked)
    }

    fn escape() -> egui::RawInput {
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        raw
    }

    /// An app's own button opened Apps (v1.31): the row's Open holds the focus, not Turn off,
    /// and Enter only opens.
    #[test]
    fn a_way_in_from_an_app_focuses_open_and_enter_acts_on_nothing() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = crate::theme::tokens(false);
        // A running app whose file changed: its main button is Turn off.
        let rows = [
            row_of("m.one", "One", false),
            row_changed(&changed_app(true), &[], &|_: &str| None, None, true),
        ];
        assert_eq!(
            rows[1].primary.as_ref().map(|p| p.does),
            Some(Does::TurnOff)
        );
        ctx.data_mut(|d| d.insert_temp(focus_open_id(), "vulpes".to_string()));
        let frame = |raw: egui::RawInput| {
            let mut clicked = None;
            let out = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    clicked = page_ui_with(ui, &t, &rows, Top::default());
                });
            });
            let update = out.platform_output.accesskit_update.unwrap();
            let focused = update
                .nodes
                .iter()
                .find(|(id, _)| *id == update.focus)
                .and_then(|(_, n)| n.label().map(String::from));
            (focused, clicked)
        };
        frame(Default::default());
        let (focused, clicked) = frame(Default::default());
        assert_eq!(focused.as_deref(), Some(OPEN));
        assert_eq!(clicked, None);
        let mut enter = egui::RawInput::default();
        enter.events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        assert_eq!(frame(enter).1, Some(Click::Open("vulpes".into())));
    }

    #[test]
    fn a_new_card_leaves_the_focus_with_a_confirm_dialog_menu_or_text_field() {
        #[derive(Clone, Copy, Debug)]
        enum Holder {
            Nothing,
            Confirm,
            Dialog,
            Menu,
            TextField,
        }
        let cards = Leftovers::from([(
            "art".to_string(),
            card("Art", false, false, LeftoverState::Shown),
        )]);
        for holder in [
            Holder::Nothing,
            Holder::Confirm,
            Holder::Dialog,
            Holder::Menu,
            Holder::TextField,
        ] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let t = crate::theme::tokens(false);
            let rows = [row_of("m.two", "Two", false)];
            let mut typed = String::new();
            // The label of the focused node after a frame with `leftovers`; `held`: the
            // holder is there.
            let mut frame = |leftovers: Option<&Leftovers>, held: bool| {
                let out = ctx.run(egui::RawInput::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        if held && matches!(holder, Holder::Menu) {
                            let menu = egui::Id::new("a menu");
                            egui::Popup::open_id(ctx, menu);
                            egui::Popup::new(
                                menu,
                                ctx.clone(),
                                egui::pos2(0.0, 0.0),
                                ui.layer_id(),
                            )
                            .open_memory(None)
                            .show(|ui| ui.label("item"));
                        }
                        let top = Top {
                            remove: (held && matches!(holder, Holder::Confirm)).then_some("m.two"),
                            leftovers,
                            can_remove: true,
                            ..Top::default()
                        };
                        page_ui_with_head(ui, &t, &rows, top, &mut |ui| {
                            if matches!(holder, Holder::TextField) {
                                let field = ui.text_edit_singleline(&mut typed);
                                if leftovers.is_none() {
                                    field.request_focus();
                                }
                            }
                        });
                    });
                    if held && matches!(holder, Holder::Dialog) {
                        egui::Modal::new(egui::Id::new("a dialog")).show(ctx, |ui| {
                            ui.label("dialog");
                        });
                    }
                });
                let update = out.platform_output.accesskit_update.unwrap();
                update
                    .nodes
                    .iter()
                    .find(|(id, _)| *id == update.focus)
                    .and_then(|(_, n)| n.label().map(String::from))
            };
            frame(None, true);
            frame(None, true);
            frame(Some(&cards), true);
            let after = frame(Some(&cards), true);
            let takes = matches!(holder, Holder::Nothing);
            assert_eq!(
                after.as_deref() == Some(FINISH_REMOVING),
                takes,
                "{holder:?}: {after:?}"
            );
            // Nor once the holder has gone.
            frame(Some(&cards), false);
            let later = frame(Some(&cards), false);
            assert_eq!(
                later.as_deref() == Some(FINISH_REMOVING),
                takes,
                "{holder:?} gone: {later:?}"
            );
        }
    }

    #[test]
    fn the_card_shows_without_rows_takes_the_focus_once_and_closes_on_escape() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let shown = card("Art", false, false, LeftoverState::Shown);
        let line = leftover_line(&shown);
        let cards = Leftovers::from([("art".to_string(), shown)]);
        let quiet = egui::RawInput::default;
        card_frame(&ctx, &cards, None, quiet());
        let (l, focused, click) = card_frame(&ctx, &cards, None, quiet());
        assert_eq!(click, None, "the card never clicks itself");
        for s in [line.as_str(), FINISH_REMOVING, CLOSE, EMPTY_HEADING] {
            assert!(l.iter().any(|x| x == s), "{s}: {l:?}");
        }
        assert_eq!(focused.as_deref(), Some(FINISH_REMOVING));
        // A confirm for another app takes Escape; the window's close button leaves the card.
        let (_, _, click) = card_frame(&ctx, &cards, Some("m.two"), escape());
        assert_eq!(click, Some(Click::CancelRemove));
        let mut close = quiet();
        close
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        assert_eq!(card_frame(&ctx, &cards, None, close).2, None);
        assert_eq!(
            card_frame(&ctx, &cards, None, escape()).2,
            Some(Click::DismissLeftover("art".into()))
        );
        // Done: the success line alone, and Escape has nothing to close.
        let done = card("Art", false, false, LeftoverState::Done);
        let cards = Leftovers::from([("art".to_string(), done)]);
        card_frame(&ctx, &cards, None, quiet());
        let (l, _, click) = card_frame(&ctx, &cards, None, escape());
        assert_eq!(click, None);
        assert!(l.iter().any(|x| x == "Finished removing Art."), "{l:?}");
        assert!(
            !l.iter().any(|x| x == FINISH_REMOVING || x == CLOSE),
            "{l:?}"
        );
    }

    /// `pairs` as `module.m.art.<k>` string facts, with `module.m.art.held` when `held`.
    fn held_facts(pairs: &[(&str, &str)], held: bool) -> impl Fn(&str) -> Option<Value> {
        let mut f: Vec<(String, Value)> = pairs
            .iter()
            .map(|(k, v)| (format!("module.m.art.{k}"), json!(v)))
            .collect();
        f.push(("hub.safe_mode".into(), json!(true)));
        if held {
            f.push(("module.m.art.held".into(), json!(true)));
        }
        move |k| f.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
    }

    /// #1517: every row whose button would start nothing has the line instead; without the held
    /// fact the row is today's.
    #[test]
    fn a_held_row_has_the_line_instead_of_a_button_that_starts() {
        let art = m("m.art", true);
        let stopped = |step| vec![("state", "crash-stopped"), ("recovery", step)];
        let failed = |why| vec![("state", "install-failed"), ("failed", why)];
        let mut back = stopped("go-back");
        back.push(("previous", "0.4.0"));
        let mut missing = failed("missing");
        missing.push(("reason", "Art isn't installed on this PC"));
        let mut version = failed("version");
        version.push(("reason", "Art says another version"));
        let cases = [
            (vec![("state", "quarantined")], Held::Start),
            (stopped("start-again"), Held::Start),
            (stopped("defaults"), Held::Start),
            (back, Held::Back),
            (vec![("state", "crash-looped")], Held::Start),
            (missing, Held::Start),
            (version, Held::Start),
            (failed("launch"), Held::Start),
            (failed("apply"), Held::Start),
            (failed("unsaved"), Held::Start),
        ];
        for (pairs, line) in cases {
            let today = row(&art, &held_facts(&pairs, false), None);
            assert!(today.primary.is_some(), "{pairs:?}");
            assert_eq!(today.held, None, "{pairs:?}");
            let r = row(&art, &held_facts(&pairs, true), None);
            assert_eq!(r.primary, None, "{pairs:?}");
            assert_eq!(r.held, Some(line), "{pairs:?}");
            assert!(r.stopped, "{pairs:?}");
        }
        // The short words, which don't ask for a button that isn't there. Still announced.
        for (why, state) in [
            ("apply", words::stopped_to_apply_row_held()),
            ("unsaved", words::stopped_unsaved_row_held()),
        ] {
            let today = row(&art, &held_facts(&failed(why), false), None);
            let r = row(&art, &held_facts(&failed(why), true), None);
            assert_eq!(r.state, state);
            assert_ne!(today.state, state);
            assert_eq!(r.label, words::row_label("Art", &state));
            assert_eq!(r.restarted_said, today.restarted_said);
            assert!(r.restarted_said.is_some());
        }
        assert_eq!(Held::Start.line(false), words::HELD_START);
        assert_eq!(Held::Start.line(true), words::HELD_START_SEARCH);
        assert_eq!(Held::Back.line(false), words::HELD_BACK);
        assert_eq!(Held::Back.line(true), words::HELD_BACK_SEARCH);
    }

    /// #1517: buttons that still work on a held app stay, with no line.
    #[test]
    fn a_held_row_keeps_the_buttons_that_still_work() {
        let on = m("m.art", true);
        let off = m("m.art", false);
        let mut last = vec![("state", "crash-stopped"), ("recovery", "last")];
        last.push(("previous", "0.4.0"));
        // Go back with nothing kept is the last step, Turn off.
        let none_kept = vec![("state", "crash-stopped"), ("recovery", "go-back")];
        let cases = [
            (&on, last, Does::TurnOff),
            (&on, none_kept, Does::TurnOff),
            (
                &on,
                vec![("state", "install-failed"), ("failed", "ok")],
                Does::TurnOn,
            ),
            (&on, vec![("state", "update-waiting")], Does::Review),
            (&on, vec![("state", "needs-hub")], Does::UpdateHub),
            (&on, vec![("state", "revoked")], Does::CheckUpdates),
            (&off, vec![], Does::TurnOn),
        ];
        for (app, pairs, does) in cases {
            let r = row(app, &held_facts(&pairs, true), None);
            assert_eq!(r.primary.as_ref().map(|p| p.does), Some(does), "{pairs:?}");
            assert_eq!(r.held, None, "{pairs:?}");
        }
        let mut changed = on.clone();
        changed.adopted = true;
        let facts = held_facts(&[("state", "install-failed"), ("failed", "ok")], true);
        let r = row_changed(&changed, &[], &facts, None, true);
        assert_eq!(
            r.primary.map(|p| p.does),
            Some(Does::UpdateInHideout),
            "Update in Hideout stays"
        );
        assert_eq!(r.held, None);
        // Held and waiting for no button: the safe-mode row as before.
        let r = row(&on, &held_facts(&[], true), None);
        assert_eq!(r.state, "On \u{b7} not started in safe mode");
        assert_eq!((r.primary, r.held), (None, None));
    }

    /// #1517: the line is drawn under the row as plain text, names Stop finding only while a
    /// search locks the rows, and no button that starts is in the tree.
    #[test]
    fn a_held_row_draws_the_line_and_names_stop_finding_during_a_search() {
        let t = crate::theme::tokens(false);
        let facts = held_facts(&[("state", "crash-stopped")], true);
        let rows = [row(&m("m.art", true), &facts, None)];
        for (locked, line) in [(false, words::HELD_START), (true, words::HELD_START_SEARCH)] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let out = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let top = Top {
                        locked,
                        can_remove: true,
                        ..Top::default()
                    };
                    page_ui_with(ui, &t, &rows, top);
                });
            });
            let nodes = out.platform_output.accesskit_update.unwrap().nodes;
            let said: Vec<_> = nodes
                .iter()
                .filter_map(|(_, n)| n.label().or(n.value()))
                .collect();
            assert!(said.contains(&line), "{said:?}");
            assert!(said.contains(&OPEN), "{said:?}");
            assert!(!said.contains(&words::START_AGAIN), "{said:?}");
            let note = nodes
                .iter()
                .map(|(_, n)| n)
                .find(|n| n.label().or(n.value()) == Some(line))
                .unwrap();
            assert_eq!(note.live(), None, "not a live region");
        }
    }
}
