//! What the hub told this module about the sign-in hand-over (sign-in hand-over slice 2).
//!
//! The hub publishes the read-only fact `module.foxglove.starts_at_sign_in`: true while Hideout's
//! Start with Windows switch is on. Foxglove remembers it, and the hub's exe path, in its own
//! `[signin]` settings section so the next sign-in can decide, before any hub is up, whether
//! Hideout is the one that starts it. Nothing here starts, stops or writes anything outside that
//! section; it only remembers. The store is written on change only.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const STORE_OWNER: &str = "core";
const SECTION: &str = "signin";

/// The `[signin]` section of the settings store.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SigninSettings {
    /// Hideout starts Foxglove at sign-in, as the hub last said.
    pub hideout_starts_me: bool,
    /// The hub's exe, recorded with the fact; `None` whenever the flag is off.
    pub hideout_exe: Option<PathBuf>,
}

/// A local, absolute path to an `.exe` that exists: never a network (`\\server\...`) or
/// `\\?\` path, so a later sign-in never waits on, or runs, something off this PC.
pub fn usable_exe(p: &Path, exists: impl Fn(&Path) -> bool) -> bool {
    let s = p.to_string_lossy();
    let b = s.as_bytes();
    let drive =
        b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
    drive && s.to_ascii_lowercase().ends_with(".exe") && exists(p)
}

/// What to remember after the hub said `fact`: `Some(new)` only when it differs from `prev`.
/// True with a usable hub exe sets both; false, or true without a usable exe, clears both.
pub fn learn(
    prev: &SigninSettings,
    fact: bool,
    hub_exe: Option<&Path>,
    exists: impl Fn(&Path) -> bool,
) -> Option<SigninSettings> {
    let next = match hub_exe.filter(|p| fact && usable_exe(p, &exists)) {
        Some(exe) => SigninSettings {
            hideout_starts_me: true,
            hideout_exe: Some(exe.to_path_buf()),
        },
        None => SigninSettings::default(),
    };
    (next != *prev).then_some(next)
}

/// The log line for a changed value.
pub fn line(on: bool) -> String {
    format!(
        "Hideout starts Foxglove at sign-in: {} (remembered for the next sign-in)",
        if on { "yes" } else { "no" }
    )
}

/// Applies the hub's fact to `section`: writes and logs only on change. Returns whether it did.
pub fn apply(
    section: &super::store::Section,
    fact: bool,
    hub_exe: Option<&Path>,
    exists: impl Fn(&Path) -> bool,
    log: impl FnOnce(&str),
) -> bool {
    let prev = section.try_load::<SigninSettings>().unwrap_or_default();
    let Some(next) = learn(&prev, fact, hub_exe, exists) else {
        return false;
    };
    if let Err(e) = section.save(&next) {
        eprintln!("Foxglove: sign-in hand-over: couldn't remember what the hub said: {e}");
        return false;
    }
    remember_hosted(next.hideout_starts_me);
    log(&line(next.hideout_starts_me));
    true
}

/// The label of the switch when Hideout starts Foxglove (UX plan, Hideout gap 8).
pub const LABEL_PLAIN: &str = "Start with Windows";
pub const LABEL_BACKUP: &str = "Start on its own if Hideout does not";
/// The status line above the switch while Hideout starts Foxglove.
pub const STATUS_HOSTED: &str = "Hideout starts Foxglove when you sign in.";
pub const UNDER_BACKUP_ON: &str =
    "If Hideout does not start, Foxglove starts about 30 seconds later.";
pub const UNDER_BACKUP_OFF: &str =
    "No backup: if Hideout does not start, open Foxglove from the Start menu.";
pub const UNDER_NEITHER: &str =
    "Foxglove does not start when you sign in. Turn this on, or open it from the Start menu.";
/// Shown when writing Windows' startup list failed; the OS error goes to the log.
pub const CHANGE_FAILED: &str =
    "Could not change Windows' startup list. Try again, or use Windows Settings > Apps > Startup.";
/// The switch's hover text.
pub const HOVER_PLAIN: &str = "Start Foxglove when you sign in to Windows. The same switch as Foxglove's in Windows Settings › Apps › Startup and Task Manager's Startup apps.";
pub const HOVER_BACKUP: &str =
    "Foxglove's own entry in Windows Settings > Apps > Startup. Hideout's entry is separate.";

/// What the Start with Windows row says: (status line above, switch label, line under).
/// The label is also the switch's accessible name.
pub fn row_copy(
    hosted: bool,
    switch_on: bool,
) -> (Option<&'static str>, &'static str, Option<&'static str>) {
    match (hosted, switch_on) {
        (false, true) => (None, LABEL_PLAIN, None),
        (false, false) => (None, LABEL_PLAIN, Some(UNDER_NEITHER)),
        (true, true) => (Some(STATUS_HOSTED), LABEL_BACKUP, Some(UNDER_BACKUP_ON)),
        (true, false) => (Some(STATUS_HOSTED), LABEL_BACKUP, Some(UNDER_BACKUP_OFF)),
    }
}

/// Remembered `hideout_starts_me`: 0 = not read yet, 1 = no, 2 = yes.
static HOSTED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn remember_hosted(on: bool) {
    HOSTED.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}

/// Whether Hideout starts Foxglove at sign-in, as remembered in `[signin]`.
pub fn hosted() -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    if HOSTED.load(Relaxed) == 0 {
        let s = super::store::section(STORE_OWNER, SECTION)
            .try_load::<SigninSettings>()
            .unwrap_or_default();
        remember_hosted(s.hideout_starts_me);
    }
    HOSTED.load(Relaxed) == 2
}

/// Forgets the flag and the exe (the recorded Hideout is gone). Written only when it was set.
pub fn forget() {
    forget_in(&super::store::section(STORE_OWNER, SECTION));
}

fn forget_in(section: &super::store::Section) {
    if section.try_load::<SigninSettings>().unwrap_or_default() != SigninSettings::default() {
        if let Err(e) = section.save(&SigninSettings::default()) {
            eprintln!("Foxglove: sign-in hand-over: couldn't forget the hub: {e}");
        }
    }
    remember_hosted(false);
}

/// The Settings window got the focus: if the recorded Hideout exe is gone (uninstalled, moved),
/// forget it now, as the next sign-in would. Writes only when something was recorded. True when
/// it forgot.
pub fn forget_if_gone(section: &super::store::Section, exists: impl Fn(&Path) -> bool) -> bool {
    let s = section.try_load::<SigninSettings>().unwrap_or_default();
    let gone = s.hideout_starts_me
        && !s
            .hideout_exe
            .as_deref()
            .is_some_and(|p| usable_exe(p, &exists));
    if gone {
        forget_in(section);
    }
    gone
}

/// [`forget_if_gone`] on the real store and file system.
pub fn forget_if_gone_now() {
    if forget_if_gone(&super::store::section(STORE_OWNER, SECTION), |p| {
        p.try_exists().unwrap_or(false)
    }) {
        super::app_log::line("Hideout is no longer installed; Foxglove starts on its own again");
    }
}

/// The hub said `fact` (its exe is `hub_exe` while its process is alive).
pub fn on_fact(fact: bool, hub_exe: Option<PathBuf>) {
    apply(
        &super::store::section(STORE_OWNER, SECTION),
        fact,
        hub_exe.as_deref(),
        |p| p.try_exists().unwrap_or(false),
        super::app_log::line,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const HUB: &str = r"C:\Users\x\AppData\Local\Hideout\hideout.exe";
    fn yes(_: &Path) -> bool {
        true
    }
    fn on() -> SigninSettings {
        SigninSettings {
            hideout_starts_me: true,
            hideout_exe: Some(HUB.into()),
        }
    }

    #[test]
    fn true_with_a_usable_exe_remembers_both() {
        let got = learn(&SigninSettings::default(), true, Some(Path::new(HUB)), yes);
        assert_eq!(got, Some(on()));
    }

    #[test]
    fn false_or_a_bad_exe_clears_both() {
        assert_eq!(
            learn(&on(), false, Some(Path::new(HUB)), yes),
            Some(SigninSettings::default())
        );
        for bad in [
            None,
            Some(r"\\server\share\hideout.exe"),
            Some(r"\\?\C:\Hideout\hideout.exe"),
            Some(r"hideout.exe"),
            Some(r"C:\Hideout\hideout.dll"),
        ] {
            assert_eq!(
                learn(&on(), true, bad.map(Path::new), yes),
                Some(SigninSettings::default()),
                "{bad:?}"
            );
        }
        // A missing file is not usable.
        assert_eq!(
            learn(&on(), true, Some(Path::new(HUB)), |_| false),
            Some(SigninSettings::default())
        );
    }

    #[test]
    fn the_same_value_changes_nothing() {
        assert_eq!(learn(&on(), true, Some(Path::new(HUB)), yes), None);
        assert_eq!(learn(&SigninSettings::default(), false, None, yes), None);
        assert_eq!(
            learn(&SigninSettings::default(), true, Some(Path::new("x")), yes),
            None
        );
    }

    #[test]
    fn the_row_says_who_starts_foxglove() {
        assert_eq!(row_copy(false, true), (None, "Start with Windows", None));
        assert_eq!(
            row_copy(false, false),
            (
                None,
                "Start with Windows",
                Some("Foxglove does not start when you sign in. Turn this on, or open it from the Start menu.")
            )
        );
        assert_eq!(
            row_copy(true, true),
            (
                Some("Hideout starts Foxglove when you sign in."),
                "Start on its own if Hideout does not",
                Some("If Hideout does not start, Foxglove starts about 30 seconds later.")
            )
        );
        assert_eq!(
            row_copy(true, false),
            (
                Some("Hideout starts Foxglove when you sign in."),
                "Start on its own if Hideout does not",
                Some("No backup: if Hideout does not start, open Foxglove from the Start menu.")
            )
        );
        assert_eq!(
            CHANGE_FAILED,
            "Could not change Windows' startup list. Try again, or use Windows Settings > Apps > Startup."
        );
    }

    #[test]
    fn the_copy_says_app_not_internals() {
        let mut all = vec![CHANGE_FAILED, HOVER_PLAIN, HOVER_BACKUP, STATUS_HOSTED];
        for (h, on) in [(false, true), (false, false), (true, true), (true, false)] {
            let (s, l, u) = row_copy(h, on);
            all.extend(s);
            all.push(l);
            all.extend(u);
        }
        for text in all {
            for bad in ["module", "hash", "grant", "flag", "fact"] {
                assert!(!text.to_lowercase().contains(bad), "{text}: {bad}");
            }
        }
    }

    #[test]
    fn a_gone_hideout_is_forgotten_on_focus_and_a_present_one_writes_nothing() {
        let section = crate::foxglove::store::test_section("signin_gone");
        section.save(&on()).unwrap();
        remember_hosted(true);
        assert!(!forget_if_gone(&section, yes), "exe present");
        assert_eq!(section.try_load::<SigninSettings>(), Some(on()));
        assert!(hosted());
        assert!(forget_if_gone(&section, |_| false), "exe gone");
        assert_eq!(
            section.try_load::<SigninSettings>(),
            Some(SigninSettings::default())
        );
        assert!(!hosted(), "the row reads as A or B now");
        assert!(
            !forget_if_gone(&section, |_| false),
            "nothing left to forget"
        );
    }

    #[test]
    fn the_log_line_is_exact() {
        assert_eq!(
            line(true),
            "Hideout starts Foxglove at sign-in: yes (remembered for the next sign-in)"
        );
        assert_eq!(
            line(false),
            "Hideout starts Foxglove at sign-in: no (remembered for the next sign-in)"
        );
    }

    #[test]
    fn the_store_is_written_and_logged_on_change_only() {
        let section = crate::foxglove::store::test_section("signin");
        let lines = RefCell::new(Vec::new());
        let hub = Some(Path::new(HUB));
        let run = |fact| {
            apply(&section, fact, hub, yes, |l| {
                lines.borrow_mut().push(l.to_string())
            })
        };
        assert!(run(true));
        assert_eq!(section.try_load::<SigninSettings>(), Some(on()));
        assert!(!run(true), "same value, no write");
        assert!(run(false));
        assert_eq!(
            section.try_load::<SigninSettings>(),
            Some(SigninSettings::default())
        );
        assert!(!run(false));
        assert_eq!(lines.borrow().len(), 2, "{:?}", lines.borrow());
        assert!(lines.borrow()[0].contains(": yes ("));
        assert!(lines.borrow()[1].contains(": no ("));
    }
}
