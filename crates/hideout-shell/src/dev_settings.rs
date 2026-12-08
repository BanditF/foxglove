// SPDX-License-Identifier: MIT
//! R5 of the 0-click rebuild plan: the words and the shapes of **Settings > Developer** (the
//! dev folders list, **Add a folder...**, **Remove**, the restart switch, and, only while dev
//! folders are off, the **Use dev folders** switch and the dev-off line; they are on by default
//! since slice 8b). The
//! drawing is `settings_view`'s; the hub binary owns the [`DevControl`] that reads and writes the
//! registry. This crate holds no registry code: the control hands over plain [`DevView`]s.
//!
//! Fails closed by shape: [`DevClick::Add`] carries no path. The control opens the folder
//! picker itself and sends what it chose through the registry's own checks, so nothing in the
//! page can name a folder that skipped them.

// ---- The words (user-visible; UX review needed) --------------------------------------------

pub const HEADING: &str = "Developer";
/// The switch that turns dev folders on and off (its accessible name too).
pub const USE_SWITCH: &str = "Use dev folders";
pub const USE_SUB: &str = "Apps you allow from your dev folders keep what you allowed when you \
rebuild them, and Hideout restarts them with the new build. Use it for folders of your own \
projects.";
/// The section's line while dev folders are on (the default, slice 8b): there is no switch then.
pub const INTRO: &str = "Apps you allow from your dev folders keep what you allowed when you \
rebuild them, and Hideout restarts them with the new build. Add folders of your own projects.";
pub const TURNED_ON: &str = "Dev folders are on. Add the folder your projects are in.";
/// Since slice 8b the switch only turns dev folders on, so the page never says this; the save
/// path keeps it for a turn off that may come back.
pub const TURNED_OFF: &str =
    "Dev folders are off. Apps from them ask for your OK at their next build.";
/// What a screen reader hears once when the switch's saved state changes.
pub const SAID_ON: &str = "Dev folders on";
pub const SAID_OFF: &str = "Dev folders off";
/// Under a switch that is on and greyed: a build with lab switches, started that way.
pub const FROM_ENV: &str = "On for this Hideout because it was started with HIDEOUT_DEV_MODE=1.";
/// The switch's save refused because the settings file was held (#1553): it stays as saved.
pub const USE_BUSY: &str =
    "Hideout was busy, so Use dev folders stayed as it was. Try again in a moment.";
pub const FOLDERS_HEADING: &str = "Dev folders";
pub const EMPTY: &str = "No dev folders yet.";
pub const ADD: &str = "Add a folder\u{2026}";
pub const NO_APPS: &str = "No apps from here yet";
pub const RESTART_SWITCH: &str = "Restart apps after a rebuild";
pub const RESTART_SUB: &str = "When off, the new build starts the next time you start the app.";
/// Above the listed paths while the switch is off.
pub const MODE_OFF: &str =
    "Dev folders are off, so they do nothing. Apps from them ask for your OK at their next build.";
/// An Add that arrived after the switch went off.
pub const ADD_MODE_OFF: &str =
    "Dev folders are off, so the folder wasn't added. Turn on Use dev folders, then add it again.";

pub const ADDED: &str = "Added. Apps you allow from here keep what you allowed over rebuilds.";
pub const ALREADY: &str = "That folder is already on the list.";
pub const REMOVED: &str = "Removed.";
/// A save that ended with no answer (its thread stopped): it may or may not have been written,
/// so nothing is claimed beyond "not finished".
pub const UNFINISHED: &str =
    "Hideout couldn't finish saving that. Check what this page shows, then try again.";
pub const FAILED: &str = "Hideout couldn't save that. Nothing changed. Try again.";

/// Shown at a control whose save waits for a held settings file (its accessible name too).
pub const SAVING: &str = "Saving\u{2026}";

/// An Add refused because a list was being saved (#1553): the folder is not listed.
pub const ADD_BUSY: &str =
    "Hideout was busy, so the folder wasn't added. Add it again in a moment.";

/// The restart switch refused the same way: it stays where it was saved. The line shows apart
/// from the switch, so it names it.
pub const RESTART_BUSY: &str =
    "Hideout was busy, so Restart apps after a rebuild stayed as it was. Try again in a moment.";

/// A Remove refused because a list was being saved (#1553): nothing changed.
pub const REMOVE_BUSY: &str = "Hideout was busy, so this folder is still on the list and its apps keep what you allowed. Remove it again in a moment.";

/// The folder is off the list but the clean-up behind it failed: "Nothing changed" would be untrue.
pub const REMOVED_NOT_TIDY: &str =
    "Hideout removed the folder but couldn't finish tidying up. It will finish next time it starts.";

// The Remove confirm (DF1): one click to ask, one to remove. Cancel is the default.
pub const REMOVE_BUTTON: &str = "Remove\u{2026}";
pub const CONFIRM_TITLE: &str = "Remove this dev folder?";
pub const CONFIRM_CANCEL: &str = "Cancel";
pub const CONFIRM_OK: &str = "Remove folder";
pub const CONFIRM_NO_APPS: &str = "No apps from here. Nothing else changes.";

/// The button's accessible name: "Remove dev folder C:\Dev\app".
pub fn remove_name(path: &str) -> String {
    format!("Remove dev folder {path}")
}

// App lines (DF2): one line per app in a folder, "{name} \u{b7} {state}", the state in words.
pub const REVIEW: &str = "Review\u{2026}";
pub const SET_UP: &str = "Set up\u{2026}";

/// What one app in a dev folder is doing, as a person would say it. Never colour alone: each
/// state is its own words. A state Hideout could not read is never [`AppState::Running`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppState {
    /// Kept over rebuilds and running.
    Running,
    /// Kept over rebuilds, off or idle (and any state that is not known).
    Off,
    /// Kept, starting or restarting.
    Restarting,
    /// Kept, stopped after crashes or could not start.
    Stopped,
    /// Kept, stopped with its Off not saved (#1553).
    OffUnsaved,
    /// Its OK is void or it asks for more.
    NeedsOk,
    /// Inside the folder and allowed, but its rebuilds are not kept yet.
    NotKept,
    /// Inside the folder and never allowed.
    NotAllowed,
    /// On a row Hideout ignores: shown from what was stored.
    Ignored,
}

/// What the link beside an app line does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppAction {
    Review,
    SetUp,
}

impl AppState {
    pub fn words(self) -> &'static str {
        match self {
            AppState::Running => "Running",
            AppState::Off => "Off",
            AppState::Restarting => "Restarting\u{2026}",
            AppState::Stopped => "Stopped",
            AppState::OffUnsaved => hideout_supervisor::words::STOPPED_OFF_UNSAVED,
            AppState::NeedsOk => "Needs your OK",
            AppState::NotKept => "Not kept over rebuilds yet",
            AppState::NotAllowed => "Not allowed yet",
            AppState::Ignored => "Not kept while Hideout ignores this folder",
        }
    }

    pub fn action(self) -> Option<AppAction> {
        match self {
            AppState::NeedsOk | AppState::NotKept => Some(AppAction::Review),
            AppState::NotAllowed => Some(AppAction::SetUp),
            _ => None,
        }
    }

    /// Its rebuilds are kept (so Remove makes it ask again).
    pub fn kept(self) -> bool {
        matches!(
            self,
            AppState::Running
                | AppState::Off
                | AppState::Restarting
                | AppState::Stopped
                | AppState::OffUnsaved
                | AppState::Ignored
        )
    }
}

impl AppAction {
    pub fn label(self) -> &'static str {
        match self {
            AppAction::Review => REVIEW,
            AppAction::SetUp => SET_UP,
        }
    }
}

/// One app inside a dev folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevApp {
    /// The hub's id for it (what a click hands back; never shown).
    pub id: String,
    pub name: String,
    pub state: AppState,
}

impl DevApp {
    /// The visible line: "Vulpes \u{b7} Needs your OK".
    pub fn line(&self) -> String {
        format!("{} \u{b7} {}", self.name, self.state.words())
    }

    /// The screen reader's one label: "Vulpes, needs your OK".
    pub fn label(&self) -> String {
        let w = self.state.words().trim_end_matches('\u{2026}');
        let mut ch = w.chars();
        let low: String = ch
            .next()
            .map(|f| f.to_lowercase().chain(ch).collect())
            .unwrap_or_default();
        format!("{}, {low}", self.name)
    }

    /// The link's accessible name: "Review Vulpes" / "Set up Vulpes".
    pub fn action_name(&self) -> Option<String> {
        self.state.action().map(|a| match a {
            AppAction::Review => format!("Review {}", self.name),
            AppAction::SetUp => format!("Set up {}", self.name),
        })
    }
}

/// The names of the apps whose rebuilds are kept: who asks again when the folder is removed.
pub fn kept_names(apps: &[DevApp]) -> Vec<String> {
    apps.iter()
        .filter(|a| a.state.kept())
        .map(|a| a.name.clone())
        .collect()
}

fn join_and(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// The note after adding a folder that has apps already allowed in it: points to Review... and
/// grants nothing.
pub fn added_line(names: &[String]) -> String {
    match names {
        [] => ADDED.to_string(),
        [one] => format!(
            "Added. {one} is in this folder. Review it once so its rebuilds keep what you allowed."
        ),
        many => format!(
            "Added. {} are in this folder. Review each once so their rebuilds keep what you allowed.",
            join_and(many)
        ),
    }
}

/// The confirm's second line: the apps stay as they are (a running copy is not stopped) and
/// their next build asks again.
pub fn confirm_body(apps: &[String]) -> String {
    let (who, stays, its) = match apps {
        [] => return CONFIRM_NO_APPS.to_string(),
        [one] => (one.clone(), "stays", "Its"),
        [init @ .., last] if init.len() == 1 => {
            (format!("{} and {last}", init[0]), "stay", "Their")
        }
        [init @ .., last] => (format!("{} and {last}", init.join(", ")), "stay", "Their"),
    };
    let run = if apps.len() == 1 {
        "a copy that is running keeps running"
    } else {
        "copies that are running keep running"
    };
    format!(
        "{who} {stays} as {} now, and {run}. {its} next build asks for your OK again.",
        if apps.len() == 1 { "it is" } else { "they are" }
    )
}

/// The line after a removal: names the apps that will ask again.
pub fn removed_line(apps: &[String]) -> String {
    match apps {
        [] => REMOVED.to_string(),
        [one] => format!("Removed. The next rebuild of {one} asks for your OK again."),
        [init @ .., last] => format!(
            "Removed. The next rebuild of {} and {last} asks for your OK again.",
            init.join(", ")
        ),
    }
}

/// Why a folder is not a dev folder: shown when adding is refused and on a listed folder that
/// has stopped qualifying.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Not a folder that exists.
    Missing,
    /// A USB, SD or other plug-in drive.
    PlugIn,
    /// A virtual disk, or a drive Hideout can't tell the kind of.
    VirtualDrive,
    /// A network share or mapped drive.
    NetworkDrive,
    /// Syncs with the cloud (OneDrive and others).
    Cloud,
    /// Hideout couldn't tell whether it syncs with the cloud.
    CloudUnknown,
    /// The folder's name isn't valid text (refusal only).
    NameUnreadable,
    /// A whole drive.
    Drive,
    /// The whole profile folder.
    Profile,
    /// AppData, Temp or Downloads.
    DropZone,
    /// A system or shared folder.
    System,
    /// Hideout could not tell who can change the folder.
    WhoUnknown,
    /// Other accounts can change files in it.
    FolderOpen,
    /// Other accounts can change a folder above it.
    ParentOpen,
}

impl Problem {
    pub fn line(self) -> &'static str {
        match self {
            Problem::Missing => {
                "Hideout can't find that folder. Check that it still exists, or choose another."
            }
            Problem::PlugIn => {
                "Folders on a USB or other plug-in drive can't be dev folders. Choose one on this PC's own drive."
            }
            Problem::VirtualDrive => {
                "Folders on a virtual or unknown drive can't be dev folders. Choose one on this PC's own drive."
            }
            Problem::NetworkDrive => {
                "Network folders can't be dev folders. Choose one on this PC's own drive."
            }
            Problem::Cloud => {
                "Folders that sync with the cloud can't be dev folders. Choose one that stays on this PC."
            }
            Problem::CloudUnknown => {
                "Hideout couldn't check whether that folder syncs with the cloud. Try again."
            }
            Problem::NameUnreadable => {
                "Hideout can't read that folder's name. Rename it or choose another."
            }
            Problem::Drive => "A whole drive can't be a dev folder. Choose a folder inside it.",
            Problem::Profile => {
                "Your whole profile folder can't be a dev folder. Choose a project folder inside it."
            }
            Problem::DropZone => {
                "Folders in AppData, Temp or Downloads can't be dev folders. Choose a project folder outside them."
            }
            Problem::System => {
                "System and shared folders can't be dev folders. Choose a project folder of your own."
            }
            Problem::WhoUnknown => "Hideout couldn't check who can change that folder. Try again.",
            Problem::FolderOpen => {
                "Other accounts on this PC can change files in that folder. Choose one only you can change."
            }
            Problem::ParentOpen => {
                "Other accounts on this PC can change a folder above it. Choose another folder."
            }
        }
    }

    /// The same problem on a folder already listed: says what Hideout does about it, not what
    /// to choose.
    pub fn row_line(self) -> &'static str {
        match self {
            Problem::Missing => "Hideout can't find this folder, so it ignores it.",
            Problem::PlugIn => "This folder is on a plug-in drive, so Hideout ignores it.",
            Problem::VirtualDrive => {
                "This folder is on a virtual or unknown drive, so Hideout ignores it."
            }
            Problem::NetworkDrive => "This folder is on a network drive, so Hideout ignores it.",
            Problem::Cloud => "This folder syncs with the cloud, so Hideout ignores it.",
            Problem::CloudUnknown => {
                "Hideout couldn't check whether this folder syncs with the cloud, so Hideout ignores it for now."
            }
            Problem::NameUnreadable => "Hideout can't read this folder's name, so it ignores it.",
            Problem::Drive | Problem::Profile | Problem::DropZone | Problem::System => {
                "This folder can't be a dev folder any more, so Hideout ignores it."
            }
            Problem::WhoUnknown => {
                "Hideout couldn't check who can change this folder, so it ignores it for now."
            }
            Problem::FolderOpen => {
                "Other accounts on this PC can change files in this folder, so Hideout ignores it."
            }
            Problem::ParentOpen => {
                "Other accounts on this PC can change a folder above this one, so Hideout ignores it."
            }
        }
    }
}

// ---- What the page draws -------------------------------------------------------------------

/// One listed folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevRow {
    pub path: String,
    /// The apps inside it.
    pub apps: Vec<DevApp>,
    /// Set when the folder no longer qualifies (its apps are not carried).
    pub problem: Option<Problem>,
    /// Another listed folder that holds this one ("Also inside {parent}.").
    pub also_inside: Option<String>,
}

/// The note when a picked folder sits inside one that is already a dev folder.
pub fn inside_line(parent: &str) -> String {
    format!("That folder is inside {parent}, which is already a dev folder.")
}

/// The muted line on a row whose folder is held by another listed folder.
pub fn also_inside_line(parent: &str) -> String {
    format!("Also inside {parent}.")
}

/// The line after an action: a refusal in the problem colour, news in the plain one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub text: String,
    pub error: bool,
}

/// The save still waiting for a held settings file: its control says [`SAVING`] and every
/// saving control is off, at its saved position, until the answer comes (#1553).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Saving {
    /// The Use dev folders switch.
    Folders,
    Add,
    /// The folder being removed.
    Remove(String),
    Restart,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct DevView {
    /// Dev folders are on (the default, slice 8b): the section's line and the list, no switch.
    /// Off (`[dev] on = false`) with no folders listed: the Use dev folders switch and its line
    /// only. Off with folders listed: also [`MODE_OFF`] and the paths, with nothing to act on.
    pub on: bool,
    /// On because this Hideout was started that way (a build with lab switches): the switch
    /// shows on and can't be changed.
    pub from_env: bool,
    pub folders: Vec<DevRow>,
    /// The restart switch.
    pub restart: bool,
    /// The line after an action on the list, beside **Add a folder...**.
    pub note: Option<Note>,
    /// The line after a click on the Use dev folders switch, under it.
    pub switch_note: Option<Note>,
    /// The save still on its way, if any.
    pub saving: Option<Saving>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DevClick {
    /// The Use dev folders switch, to this state.
    Folders(bool),
    /// Add a folder...: no path; the control opens the picker.
    Add,
    /// Remove, by the listed path.
    Remove(String),
    /// The restart switch, to this state.
    Restart(bool),
    /// An app's **Review...**: the hub opens its permission dialog (by the hub's id).
    Review(String),
    /// An app's **Set up...**: the same dialog for an app never allowed.
    SetUp(String),
}

/// What the Settings page holds for this section (object safe, like `StartupControl`).
pub trait DevControl {
    fn view(&mut self) -> DevView;
    fn click(&mut self, c: DevClick);
    /// How to ask for a frame once a save made off the window's thread is answered.
    fn on_answer(&mut self, _wake: crate::settings_writer::Waker) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_is_exact() {
        assert_eq!((HEADING, USE_SWITCH), ("Developer", "Use dev folders"));
        assert_eq!(
            USE_SUB,
            "Apps you allow from your dev folders keep what you allowed when you rebuild them, and Hideout restarts them with the new build. Use it for folders of your own projects."
        );
        assert_eq!(
            TURNED_ON,
            "Dev folders are on. Add the folder your projects are in."
        );
        assert_eq!(
            TURNED_OFF,
            "Dev folders are off. Apps from them ask for your OK at their next build."
        );
        assert_eq!(
            MODE_OFF,
            "Dev folders are off, so they do nothing. Apps from them ask for your OK at their next build."
        );
        assert_eq!(
            INTRO,
            "Apps you allow from your dev folders keep what you allowed when you rebuild them, and Hideout restarts them with the new build. Add folders of your own projects."
        );
        assert_eq!(
            FROM_ENV,
            "On for this Hideout because it was started with HIDEOUT_DEV_MODE=1."
        );
        assert_eq!((SAID_ON, SAID_OFF), ("Dev folders on", "Dev folders off"));
        assert_eq!(
            USE_BUSY,
            "Hideout was busy, so Use dev folders stayed as it was. Try again in a moment."
        );
        assert_eq!(
            ADD_MODE_OFF,
            "Dev folders are off, so the folder wasn't added. Turn on Use dev folders, then add it again."
        );
        assert_eq!(ADD, "Add a folder\u{2026}");
        assert_eq!(remove_name(r"C:\Dev\app"), r"Remove dev folder C:\Dev\app");
        assert_eq!(NO_APPS, "No apps from here yet");
        assert_eq!(removed_line(&[]), "Removed.");
        assert_eq!(
            removed_line(&["Foxglove".into()]),
            "Removed. The next rebuild of Foxglove asks for your OK again."
        );
        assert_eq!(
            removed_line(&["A".into(), "B".into(), "C".into()]),
            "Removed. The next rebuild of A, B and C asks for your OK again."
        );
        assert_eq!(
            RESTART_SUB,
            "When off, the new build starts the next time you start the app."
        );
        assert_eq!(
            Problem::Drive.line(),
            "A whole drive can't be a dev folder. Choose a folder inside it."
        );
    }

    /// A refusal says what to do next: a second sentence that starts with a verb the person
    /// can act on.
    #[test]
    fn every_refusal_says_what_to_do_next() {
        let next = [
            "Choose ",
            "Try again",
            "Check ",
            "Rename ",
            "Turn on ",
            "Add it again",
            "Remove it again",
        ];
        let refusals = [
            FAILED,
            ADD_MODE_OFF,
            USE_BUSY,
            ADD_BUSY,
            RESTART_BUSY,
            REMOVE_BUSY,
        ];
        for l in ALL.iter().map(|p| p.line()).chain(refusals) {
            let last = l.trim_end_matches('.').rsplit(". ").next().unwrap();
            assert!(l.contains(". "), "{l}");
            assert!(
                next.iter().any(|n| format!("{last}.").starts_with(n)),
                "{l}"
            );
        }
        assert_eq!(
            Problem::Missing.line(),
            "Hideout can't find that folder. Check that it still exists, or choose another."
        );
        assert_eq!(
            Problem::DropZone.line(),
            "Folders in AppData, Temp or Downloads can't be dev folders. Choose a project folder outside them."
        );
        assert_eq!(
            Problem::System.line(),
            "System and shared folders can't be dev folders. Choose a project folder of your own."
        );
    }

    #[test]
    fn a_listed_row_says_what_hideout_does_not_what_to_choose() {
        for p in ALL {
            let l = p.row_line();
            assert!(l.ends_with("ignores it.") || l.ends_with("for now."), "{l}");
            assert_ne!(l, p.line());
            assert!(!l.contains("Choose"), "{l}");
        }
    }

    #[test]
    fn the_remove_confirm_says_the_running_copy_stays_and_the_next_build_asks() {
        assert_eq!(CONFIRM_TITLE, "Remove this dev folder?");
        assert_eq!((CONFIRM_CANCEL, CONFIRM_OK), ("Cancel", "Remove folder"));
        assert_eq!(REMOVE_BUTTON, "Remove\u{2026}");
        assert_eq!(
            FAILED,
            "Hideout couldn't save that. Nothing changed. Try again."
        );
        assert_eq!(
            ADD_BUSY,
            "Hideout was busy, so the folder wasn't added. Add it again in a moment."
        );
        assert_eq!(
            RESTART_BUSY,
            "Hideout was busy, so Restart apps after a rebuild stayed as it was. Try again in a moment."
        );
        assert_eq!(
            REMOVE_BUSY,
            "Hideout was busy, so this folder is still on the list and its apps keep what you allowed. Remove it again in a moment."
        );
        assert_eq!(
            confirm_body(&[]),
            "No apps from here. Nothing else changes."
        );
        assert_eq!(
            confirm_body(&["Foxglove".into()]),
            "Foxglove stays as it is now, and a copy that is running keeps running. Its next build asks for your OK again."
        );
        assert_eq!(
            confirm_body(&["A".into(), "B".into()]),
            "A and B stay as they are now, and copies that are running keep running. Their next build asks for your OK again."
        );
        assert_eq!(
            confirm_body(&["A".into(), "B".into(), "C".into()]),
            "A, B and C stay as they are now, and copies that are running keep running. Their next build asks for your OK again."
        );
        // No internal words in anything the dialog or the failure says.
        let mut all = vec![
            CONFIRM_TITLE.to_string(),
            CONFIRM_NO_APPS.to_string(),
            FAILED.to_string(),
            ADD_BUSY.to_string(),
            RESTART_BUSY.to_string(),
            REMOVE_BUSY.to_string(),
            REMOVED_NOT_TIDY.to_string(),
            REMOVED.to_string(),
            MODE_OFF.to_string(),
        ];
        let switch = [
            HEADING,
            USE_SWITCH,
            USE_SUB,
            TURNED_ON,
            TURNED_OFF,
            SAID_ON,
            SAID_OFF,
            FROM_ENV,
            USE_BUSY,
            ADD_MODE_OFF,
            FOLDERS_HEADING,
            EMPTY,
            ADD,
            RESTART_SWITCH,
            RESTART_SUB,
            INTRO,
        ];
        all.extend(switch.map(str::to_string));
        for n in 0..4 {
            let apps: Vec<String> = (0..n).map(|i| format!("App{i}")).collect();
            all.push(confirm_body(&apps));
            all.push(removed_line(&apps));
            all.push(added_line(&apps));
        }
        for l in all {
            let l = l.to_lowercase();
            for bad in [
                "module",
                "provider",
                "runner",
                "hash",
                "enrol",
                "grant",
                "program",
                "sideload",
                "manifest",
                "workspace",
            ] {
                assert!(!l.contains(bad), "{l}");
            }
        }
    }

    fn app(name: &str, state: AppState) -> DevApp {
        DevApp {
            id: name.to_lowercase(),
            name: name.into(),
            state,
        }
    }

    #[test]
    fn each_app_state_has_its_own_words_and_the_right_link() {
        let all = [
            (AppState::Running, "Running", None),
            (AppState::Off, "Off", None),
            (AppState::Restarting, "Restarting\u{2026}", None),
            (AppState::Stopped, "Stopped", None),
            (AppState::OffUnsaved, "Stopped, Off not saved", None),
            (AppState::NeedsOk, "Needs your OK", Some(AppAction::Review)),
            (
                AppState::NotKept,
                "Not kept over rebuilds yet",
                Some(AppAction::Review),
            ),
            (
                AppState::NotAllowed,
                "Not allowed yet",
                Some(AppAction::SetUp),
            ),
            (
                AppState::Ignored,
                "Not kept while Hideout ignores this folder",
                None,
            ),
        ];
        for (s, words, act) in all {
            assert_eq!(s.words(), words);
            assert_eq!(s.action(), act);
            let l = app("Vulpes", s).line();
            assert_eq!(l, format!("Vulpes \u{b7} {words}"));
            // Internal words never reach the user.
            for bad in ["module", "hash", "enrol", "grant", "program", "identity"] {
                assert!(!l.to_lowercase().contains(bad), "{l}");
            }
        }
        assert_eq!((REVIEW, SET_UP), ("Review\u{2026}", "Set up\u{2026}"));
    }

    #[test]
    fn an_app_reads_as_one_label_and_its_link_names_it() {
        assert_eq!(
            app("Foxglove", AppState::Running).label(),
            "Foxglove, running"
        );
        assert_eq!(
            app("Vulpes", AppState::NeedsOk).label(),
            "Vulpes, needs your OK"
        );
        assert_eq!(
            app("Gizmo Keys", AppState::NotKept).label(),
            "Gizmo Keys, not kept over rebuilds yet"
        );
        assert_eq!(app("A", AppState::Restarting).label(), "A, restarting");
        assert_eq!(
            app("Vulpes", AppState::NeedsOk).action_name().as_deref(),
            Some("Review Vulpes")
        );
        assert_eq!(
            app("Gizmo", AppState::NotAllowed).action_name().as_deref(),
            Some("Set up Gizmo")
        );
        assert_eq!(app("Foxglove", AppState::Running).action_name(), None);
    }

    #[test]
    fn only_kept_apps_ask_again_on_remove() {
        let apps = [
            app("A", AppState::Running),
            app("B", AppState::NeedsOk),
            app("C", AppState::NotKept),
            app("D", AppState::NotAllowed),
            app("E", AppState::Ignored),
            app("F", AppState::Off),
        ];
        assert_eq!(kept_names(&apps), vec!["A", "E", "F"]);
    }

    #[test]
    fn the_added_line_points_to_review_and_grants_nothing() {
        assert_eq!(added_line(&[]), ADDED);
        assert_eq!(
            added_line(&["Vulpes".into()]),
            "Added. Vulpes is in this folder. Review it once so its rebuilds keep what you allowed."
        );
        assert_eq!(
            added_line(&["A".into(), "B".into()]),
            "Added. A and B are in this folder. Review each once so their rebuilds keep what you allowed."
        );
        assert_eq!(
            added_line(&["A".into(), "B".into(), "C".into()]),
            "Added. A, B and C are in this folder. Review each once so their rebuilds keep what you allowed."
        );
        for n in 0..4 {
            let names: Vec<String> = (0..n).map(|i| format!("App{i}")).collect();
            let l = added_line(&names).to_lowercase();
            for bad in ["module", "hash", "enrol", "grant", "program"] {
                assert!(!l.contains(bad), "{l}");
            }
        }
    }

    const ALL: [Problem; 14] = [
        Problem::Missing,
        Problem::PlugIn,
        Problem::VirtualDrive,
        Problem::NetworkDrive,
        Problem::Cloud,
        Problem::CloudUnknown,
        Problem::NameUnreadable,
        Problem::Drive,
        Problem::Profile,
        Problem::DropZone,
        Problem::System,
        Problem::WhoUnknown,
        Problem::FolderOpen,
        Problem::ParentOpen,
    ];

    #[test]
    fn every_problem_has_its_own_plain_line() {
        let all = ALL;
        let mut lines: Vec<_> = all.iter().map(|p| p.line()).collect();
        lines.sort();
        lines.dedup();
        assert_eq!(lines.len(), all.len());
        for l in lines {
            assert!(l.ends_with('.'), "{l}");
        }
    }

    #[test]
    fn the_new_refusal_words_are_exact_and_plain() {
        assert_eq!(
            inside_line(r"C:\Dev"),
            r"That folder is inside C:\Dev, which is already a dev folder."
        );
        assert_eq!(also_inside_line(r"C:\Dev"), r"Also inside C:\Dev.");
        let mut all: Vec<String> = ALL
            .iter()
            .flat_map(|p| [p.line().to_string(), p.row_line().to_string()])
            .collect();
        all.push(inside_line("X"));
        all.push(also_inside_line("X"));
        for l in all {
            let l = l.to_lowercase();
            // One noun "app"; no internal words and no vendor names in the words.
            for bad in [
                "module", "hash", "enrol", "grant", "program", "onedrive", "dropbox", "icloud",
                "hresult", "cfapi",
            ] {
                assert!(!l.contains(bad), "{l}");
            }
        }
    }
}
