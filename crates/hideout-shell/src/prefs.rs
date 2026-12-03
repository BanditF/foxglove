// SPDX-License-Identifier: MIT
//! `hideout.toml`, the hub's own preferences (contract §7.3). The shell owns `theme`,
//! `[window]`, `[tray]`, `[keys]`, `[windows]` and `[column]`; every other key (modules,
//! sources, trust, privacy, safe mode, written by later parts of the hub) is kept as it was
//! when the file is saved.

use crate::placement::SavedRect;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    /// Follow Windows' app mode (light or dark), live.
    #[default]
    System,
    Light,
    Dark,
}

/// The main window's placement, one entry per monitor (§2.5).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPrefs {
    /// The monitor the window was last on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_monitor: Option<String>,
    /// Keyed by monitor (see `placement::Monitor::key`).
    pub monitors: BTreeMap<String, SavedRect>,
}

/// The tray panel's tile layout (Edit tiles, the ··· menu), tiles named `<module>/<panel>`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrayPrefs {
    /// The user's tile order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<String>,
    /// Tiles the user hid.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<String>,
    /// Tiles the user showed although their app wasn't seen yet.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shown: Vec<String>,
}

impl TrayPrefs {
    pub fn is_empty(&self) -> bool {
        self.order.is_empty() && self.hidden.is_empty() && self.shown.is_empty()
    }
}

/// `[column]`: the list column beside the rail (§5.10). Entries are `<module>/<panel>`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColumnPrefs {
    /// Entries whose column the user hid.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub hidden: BTreeSet<String>,
    /// Entries whose app has sent a list: after a restart the column waits for it.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub lists: BTreeSet<String>,
    /// Folded groups, `<module>/<panel>/<group>`.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub folded: BTreeSet<String>,
    /// The tab each entry showed last, by panel id.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub last: BTreeMap<String, String>,
}

impl ColumnPrefs {
    pub fn is_empty(&self) -> bool {
        self.hidden.is_empty()
            && self.lists.is_empty()
            && self.folded.is_empty()
            && self.last.is_empty()
    }
}

/// Every top-level key the shell writes: its own fields, and the table it keeps in
/// [`Prefs::rest`] itself (`popout::store`). Every other key is another writer's.
const SHELL_KEYS: &[&str] = &["theme", "window", "tray", "keys", "windows", "column"];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub theme: ThemeChoice,
    pub window: WindowPrefs,
    /// `[tray]`: the tray panel's tile layout.
    #[serde(skip_serializing_if = "TrayPrefs::is_empty")]
    pub tray: TrayPrefs,
    /// `[keys]`: bound keys (Set key, #991), `"<module>/<action>" = "Ctrl+Alt+M"`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub keys: BTreeMap<String, String>,
    /// `[column]`: what the list column remembers.
    #[serde(skip_serializing_if = "ColumnPrefs::is_empty")]
    pub column: ColumnPrefs,
    /// Keys the shell doesn't own, kept verbatim.
    #[serde(flatten)]
    pub rest: toml::Table,
}

impl Prefs {
    /// Parses `text`, or says why it can't (see `load`).
    pub fn parse(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }

    /// Reads `path`: missing gives the defaults; unreadable or invalid gives the defaults and
    /// `Err` with the reason, so the hub can log it. See [`Prefs::save`] for what a later
    /// save does with such a file.
    pub fn load(path: &Path) -> (Self, Option<String>) {
        match std::fs::read_to_string(path) {
            Ok(text) => match Self::parse(&text) {
                Ok(p) => (p, None),
                Err(e) => (Self::default(), Some(format!("{}: {e}", path.display()))),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => (Self::default(), None),
            Err(e) => (Self::default(), Some(format!("{}: {e}", path.display()))),
        }
    }

    pub fn to_toml(&self) -> String {
        toml::to_string(self).unwrap_or_default()
    }

    /// Writes under the file's lock (`hideout_acl::hold_hub_file`, #1553), replacing the file
    /// whole. The shell's own keys are written as held here, whatever the file has for them,
    /// so one value the shell can't read doesn't stop its saves. Every other key is written
    /// as the file has it under the lock, never as it was at load: the supervisor writes
    /// `[modules]` and `safe_mode` while the window is open (#1029), and a placement save
    /// must not put back what it changed. With no file there are no other keys to write.
    ///
    /// Another writer holding the file for the whole wait gives `WouldBlock`; a file that is
    /// there and can't be read, or isn't TOML, is refused. Either way the file is as it was,
    /// and `self` keeps the shell's tables for the next save.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        self.save_after_read(path, || ())
    }

    /// [`Prefs::save`], running `after_read` between reading the file and replacing it, while
    /// the lock is held (tests).
    #[doc(hidden)]
    pub fn save_after_read(&self, path: &Path, after_read: impl FnOnce()) -> io::Result<()> {
        let wait = hideout_acl::HUB_FILE_WAIT;
        let wanted = || {
            after_read();
            true
        };
        self.save_if(path, wait, wanted).map(|_| ())
    }

    /// [`Prefs::save`] with its own wait, writing only if `wanted` still says so once the file
    /// is held (`settings_writer`: an older snapshot never replaces a newer one). True:
    /// written.
    pub(crate) fn save_if(
        &self,
        path: &Path,
        wait: Duration,
        wanted: impl FnOnce() -> bool,
    ) -> io::Result<bool> {
        hideout_acl::hold_hub_file(path, wait, |text| -> io::Result<(Option<String>, bool)> {
            if !wanted() {
                return Ok((None, false));
            }
            let mut next = match text {
                Some(text) => toml::from_str::<toml::Table>(text)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
                None => toml::Table::new(),
            };
            let mut mine = toml::Table::try_from(self).map_err(io::Error::other)?;
            for key in SHELL_KEYS {
                match mine.remove(*key) {
                    Some(v) => next.insert((*key).into(), v),
                    None => next.remove(*key),
                };
            }
            // Not `to_toml`: text that can't be made must not replace the file with nothing.
            let next = toml::to_string(&next).map_err(io::Error::other)?;
            Ok((Some(next), true))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_follow_the_system_theme() {
        let p = Prefs::parse("").unwrap();
        assert_eq!(p.theme, ThemeChoice::System);
        assert!(p.window.monitors.is_empty());
    }

    #[test]
    fn unknown_keys_survive_a_save() {
        let text = "theme = \"dark\"\nautostart = true\n\n[modules.\"x.y\"]\nenabled = false\n\n[[sources]]\nid = \"main\"\n";
        let mut p = Prefs::parse(text).unwrap();
        assert_eq!(p.theme, ThemeChoice::Dark);
        p.window.last_monitor = Some("m".into());
        p.window.monitors.insert(
            "m".into(),
            SavedRect {
                x: 1,
                y: 2,
                w: 300,
                h: 200,
                scale: 1.5,
            },
        );
        let back = Prefs::parse(&p.to_toml()).unwrap();
        assert_eq!(back, p);
        assert_eq!(back.rest["autostart"].as_bool(), Some(true));
        assert!(back.rest["modules"]["x.y"]["enabled"].as_bool() == Some(false));
        assert_eq!(back.rest["sources"].as_array().map(|a| a.len()), Some(1));
    }

    /// A placement save keeps what the supervisor wrote after the shell loaded the file
    /// (Start normally's cleared `safe_mode`, a module turned off).
    #[test]
    fn a_save_keeps_keys_written_since_the_load() {
        let dir =
            crate::scratch::temp_dir().join(format!("hideout-prefs-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hideout.toml");
        std::fs::write(&path, "safe_mode = true\ntheme = \"dark\"\n").unwrap();
        let (mut p, err) = Prefs::load(&path);
        assert!(err.is_none());
        let now = "theme = \"dark\"\n[modules.\"x.y\"]\nenabled = false\n";
        std::fs::write(&path, now).unwrap();
        p.window.last_monitor = Some("m".into());
        p.save(&path).unwrap();
        let back = Prefs::load(&path).0;
        assert!(!back.rest.contains_key("safe_mode"), "safe mode came back");
        assert_eq!(
            back.rest["modules"]["x.y"]["enabled"].as_bool(),
            Some(false)
        );
        assert_eq!(back.window.last_monitor.as_deref(), Some("m"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_tray_layout_round_trips_and_an_empty_one_writes_nothing() {
        let p = Prefs::default();
        assert!(!p.to_toml().contains("[tray]"));
        let mut p = Prefs::parse(
            "theme = \"dark\"
other = 1
",
        )
        .unwrap();
        p.tray.order = vec!["b.x/tile".into(), "a.x/tile".into()];
        p.tray.hidden = vec!["c.x/tile".into()];
        let text = p.to_toml();
        assert!(text.contains("[tray]"), "{text}");
        let back = Prefs::parse(&text).unwrap();
        assert_eq!(back.tray, p.tray);
        assert_eq!(back.rest["other"].as_integer(), Some(1));
    }

    #[test]
    fn bound_keys_round_trip_and_none_writes_nothing() {
        let mut p = Prefs::default();
        assert!(!p.to_toml().contains("[keys]"));
        p.keys.insert("m.a/toggle".into(), "Ctrl+Alt+M".into());
        let text = p.to_toml();
        assert!(text.contains("[keys]"), "{text}");
        assert_eq!(Prefs::parse(&text).unwrap().keys, p.keys);
    }

    #[test]
    fn the_column_choices_round_trip_and_none_writes_nothing() {
        let mut p = Prefs::default();
        assert!(!p.to_toml().contains("[column"));
        p.column.hidden.insert("m.a/chat".into());
        p.column.lists.insert("m.a/chat".into());
        p.column.folded.insert("m.a/chat/old".into());
        p.column.last.insert("m.a/chat".into(), "chat.c1".into());
        let text = p.to_toml();
        assert!(text.contains("[column"), "{text}");
        assert_eq!(Prefs::parse(&text).unwrap().column, p.column);
    }

    #[test]
    fn a_bad_file_gives_defaults_and_the_reason() {
        let dir = crate::scratch::temp_dir().join(format!("hideout-prefs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("hideout.toml");
        std::fs::write(&f, "theme = [").unwrap();
        let (p, err) = Prefs::load(&f);
        assert_eq!(p, Prefs::default());
        assert!(err.is_some());
        std::fs::remove_file(&f).unwrap();
        let (p, err) = Prefs::load(&f);
        assert_eq!((p, err), (Prefs::default(), None));
        let p = Prefs {
            theme: ThemeChoice::Light,
            ..Default::default()
        };
        p.save(&f).unwrap();
        assert_eq!(Prefs::load(&f).0.theme, ThemeChoice::Light);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
