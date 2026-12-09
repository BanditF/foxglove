// SPDX-License-Identifier: MIT
//! `hideout.toml` (spec §7.3), the hub's own state: `[modules.<id>] enabled` and
//! `start_with_hideout`, `[[sources]]` and `[[trust.anchors]]` (§13.4, §13.6). Tables this crate
//! doesn't use are kept as they are. `[ribbon] added` (v1.37) is no longer read: every app is on
//! the one ribbon (slice 8b, #1700); a removed app's id is still taken out of it.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use hideout_contract::config::Config;
use hideout_contract::module::launch_id_ok;
use hideout_contract::{Error, ErrorId};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HubConfig {
    /// The whole file, so a write keeps every table.
    table: toml::Table,
    pub config: Config,
}

impl HubConfig {
    pub fn parse(text: &str) -> Result<HubConfig, Error> {
        let table: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| Error::new(ErrorId::ManifestSyntax, e.to_string()))?;
        let config = Config::parse(text)?;
        Ok(HubConfig { table, config })
    }

    /// Reads `path`; a missing file is an empty config.
    pub fn load(path: &Path) -> io::Result<Result<HubConfig, Error>> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(HubConfig::parse(&text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Ok(HubConfig::default())),
            Err(e) => Err(e),
        }
    }

    /// Checks sources and anchors against the root's family scopes (the `config.*` errors and
    /// `trust.scope-overlap`).
    pub fn validate(&self, root_scopes: &BTreeMap<String, Vec<String>>) -> Result<(), Error> {
        self.config.validate(root_scopes)
    }

    /// `[modules.<id>] enabled` when the file says it, else `None`.
    pub fn enabled_set(&self, id: &str) -> Option<bool> {
        self.table
            .get("modules")
            .and_then(|m| m.get(id))
            .and_then(|m| m.get("enabled"))
            .and_then(|e| e.as_bool())
    }

    pub fn enabled(&self, id: &str) -> bool {
        self.table
            .get("modules")
            .and_then(|m| m.get(id))
            .and_then(|m| m.get("enabled"))
            .and_then(|e| e.as_bool())
            .unwrap_or(false)
    }

    pub fn set_enabled(&mut self, id: &str, on: bool) {
        let modules = self
            .table
            .entry("modules")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        if let toml::Value::Table(modules) = modules {
            let m = modules
                .entry(id)
                .or_insert_with(|| toml::Value::Table(toml::Table::new()));
            if let toml::Value::Table(m) = m {
                m.insert("enabled".into(), toml::Value::Boolean(on));
            }
        }
    }

    /// `[modules.<id>] keyboard = "declined"`: the user answered **Not now** to the legacy
    /// grant's ask (#1155-B). A hub preference, never a grant; it only stops the ask coming
    /// back by itself.
    pub fn keyboard_declined(&self, id: &str) -> bool {
        self.table
            .get("modules")
            .and_then(|m| m.get(id))
            .and_then(|m| m.get("keyboard"))
            .and_then(|v| v.as_str())
            == Some("declined")
    }

    pub fn set_keyboard_declined(&mut self, id: &str, declined: bool) {
        let modules = self
            .table
            .entry("modules")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        if let toml::Value::Table(modules) = modules {
            let m = modules
                .entry(id)
                .or_insert_with(|| toml::Value::Table(toml::Table::new()));
            if let toml::Value::Table(m) = m {
                if declined {
                    m.insert("keyboard".into(), toml::Value::String("declined".into()));
                } else {
                    m.remove("keyboard");
                }
            }
        }
    }

    /// The `safe_mode` flag (§7.10): the hub set it for itself after closing 3 times in 5
    /// minutes; **Start normally** clears it.
    pub fn safe_mode(&self) -> bool {
        self.table
            .get("safe_mode")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }

    /// Sets the flag; off removes the key.
    pub fn set_safe_mode(&mut self, on: bool) {
        if on {
            self.table
                .insert("safe_mode".into(), toml::Value::Boolean(true));
        } else {
            self.table.remove("safe_mode");
        }
    }

    /// `[supervisor] appcontainer` (§7.7, opt-in): start modules whose permissions allow it in
    /// an AppContainer. Off when absent.
    pub fn appcontainer(&self) -> bool {
        self.table
            .get("supervisor")
            .and_then(|s| s.get("appcontainer"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }

    /// `[gaming] on` (contract v1.41): the user's **Gaming mode** from the tray. Off when absent
    /// or `false`, on when `true`. Any other value (a hand edit) reads as **on**: the side that
    /// loads no model. The user's next click rewrites it.
    pub fn gaming_on(&self) -> bool {
        match self.table.get("gaming") {
            None => false,
            Some(toml::Value::Table(g)) => match g.get("on") {
                None => false,
                Some(v) => v.as_bool() != Some(false),
            },
            Some(_) => true,
        }
    }

    /// Sets [`HubConfig::gaming_on`]: off removes the key (and an empty table), on writes
    /// `on = true`. A `gaming` entry that is not a table is replaced: the click is the user's
    /// own word and wins over a hand edit. Only [`crate::Registry::set_gaming_on`] calls it.
    pub fn set_gaming_on(&mut self, on: bool) {
        if !on {
            if let Some(toml::Value::Table(g)) = self.table.get_mut("gaming") {
                g.remove("on");
                if g.is_empty() {
                    self.table.remove("gaming");
                }
            } else {
                self.table.remove("gaming");
            }
            return;
        }
        let mut t = match self.table.remove("gaming") {
            Some(toml::Value::Table(t)) => t,
            _ => toml::Table::new(),
        };
        t.insert("on".into(), toml::Value::Boolean(true));
        self.table.insert("gaming".into(), toml::Value::Table(t));
    }

    /// `[dev] on`: dev folders, **on by default** (slice 8b, #1700: a development-phase rule for
    /// this PC's one user). Absent, or exactly `true`, is on; exactly `false` turns them off (a
    /// line written by hand, or by [`crate::Registry::set_dev_on`]); any other value, or a `dev`
    /// that is not a table, is off (fail closed). It turns on the dev-folder path and nothing
    /// else: each app still needs the user's Allow.
    pub fn dev_on(&self) -> bool {
        match self.table.get("dev") {
            None => true,
            Some(toml::Value::Table(dev)) => match dev.get("on") {
                None => true,
                Some(v) => v.as_bool() == Some(true),
            },
            Some(_) => false,
        }
    }

    /// Sets [`HubConfig::dev_on`]: on (the default) removes the key, off writes `on = false`.
    /// False, with nothing changed, when a hand-written `dev` is not a table. Only
    /// [`crate::Registry::set_dev_on`] calls it.
    pub fn set_dev_on(&mut self, on: bool) -> bool {
        let dev = self
            .table
            .entry("dev")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        let toml::Value::Table(t) = dev else {
            return false;
        };
        if on {
            t.remove("on");
            if t.is_empty() {
                self.table.remove("dev");
            }
        } else {
            t.insert("on".into(), toml::Value::Boolean(false));
        }
        true
    }

    /// `[dev] folders`: the dev folders the user marked (trust model, dev mode). Canonical paths
    /// as written by [`crate::Registry::add_dev_folder`]; a hand-edited non-string entry is
    /// ignored. Whether they count is decided by dev mode, never by this list.
    pub fn dev_folders(&self) -> Vec<String> {
        self.table
            .get("dev")
            .and_then(|d| d.get("folders"))
            .and_then(|f| f.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Replaces the dev folder list; an empty list removes the table's key.
    pub fn set_dev_folders(&mut self, folders: &[String]) {
        let dev = self
            .table
            .entry("dev")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        if let toml::Value::Table(dev) = dev {
            if folders.is_empty() {
                dev.remove("folders");
            } else {
                dev.insert(
                    "folders".into(),
                    toml::Value::Array(
                        folders
                            .iter()
                            .map(|f| toml::Value::String(f.clone()))
                            .collect(),
                    ),
                );
            }
        }
    }

    /// `[dev] restart_after_rebuild`: Hideout restarts an app by itself after a rebuild. On
    /// unless the file says `false`.
    pub fn restart_after_rebuild(&self) -> bool {
        self.table
            .get("dev")
            .and_then(|d| d.get("restart_after_rebuild"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true)
    }

    /// Sets it; on (the default) removes the key.
    pub fn set_restart_after_rebuild(&mut self, on: bool) {
        let dev = self
            .table
            .entry("dev")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        if let toml::Value::Table(dev) = dev {
            if on {
                dev.remove("restart_after_rebuild");
            } else {
                dev.insert("restart_after_rebuild".into(), toml::Value::Boolean(false));
            }
        }
    }

    /// `[modules.<id>] start_with_hideout`: the `[[launch]]` entries of `id` the user set to
    /// start when Hideout starts. A list that is anything but entry ids reads as empty. It is a
    /// wish only: every start is checked like any other.
    pub fn start_with_hideout(&self, id: &str) -> Vec<String> {
        id_list(
            self.table
                .get("modules")
                .and_then(|m| m.get(id))
                .and_then(|m| m.get("start_with_hideout")),
            launch_id_ok,
        )
    }

    /// Sets or clears `entry` in [`HubConfig::start_with_hideout`]. `false`, with nothing
    /// changed, when `modules` or `modules.<id>` is not a table. Only
    /// [`crate::Registry::set_start_with_hideout`] calls it, for the user's own click.
    pub fn set_start_with_hideout(&mut self, id: &str, entry: &str, on: bool) -> bool {
        let mut list = self.start_with_hideout(id);
        list.retain(|x| x != entry);
        if on {
            list.push(entry.into());
        }
        // Off never makes a table.
        if !on && self.table.get("modules").and_then(|m| m.get(id)).is_none() {
            return self.table.get("modules").is_none_or(|m| m.is_table());
        }
        let modules = self
            .table
            .entry("modules")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        let toml::Value::Table(modules) = modules else {
            return false;
        };
        let m = modules
            .entry(id)
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        let toml::Value::Table(m) = m else {
            return false;
        };
        put_list(m, "start_with_hideout", list);
        true
    }

    /// Takes `entries` out of [`HubConfig::start_with_hideout`] of `id`, and nothing else. `false`,
    /// with nothing changed, when `modules` or `modules.<id>` is not a table. Only a registration
    /// that makes the saved names stale calls it ([`crate::Registry::register_adopted`]).
    pub fn drop_start_wishes(&mut self, id: &str, entries: &[String]) -> bool {
        let Some(modules) = self.table.get_mut("modules") else {
            return true;
        };
        let toml::Value::Table(modules) = modules else {
            return false;
        };
        let Some(m) = modules.get_mut(id) else {
            return true;
        };
        let toml::Value::Table(m) = m else {
            return false;
        };
        let mut list: Vec<String> = m
            .get("start_with_hideout")
            .and_then(toml::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        list.retain(|x| !entries.contains(x));
        put_list(m, "start_with_hideout", list);
        true
    }

    /// Drops what the file keeps about a removed app: its table, and its id in the old
    /// `[ribbon] added` list (not read any more, but not left naming an app that is gone).
    pub fn forget(&mut self, id: &str) {
        if let Some(toml::Value::Table(modules)) = self.table.get_mut("modules") {
            modules.remove(id);
        }
        if let Some(toml::Value::Table(ribbon)) = self.table.get_mut("ribbon") {
            if let Some(toml::Value::Array(added)) = ribbon.get_mut("added") {
                added.retain(|v| v.as_str() != Some(id));
                if added.is_empty() {
                    ribbon.remove("added");
                }
            }
        }
    }

    /// The file's text.
    pub(crate) fn text(&self) -> io::Result<String> {
        toml::to_string_pretty(&self.table).map_err(io::Error::other)
    }

    /// Replaces the whole file, under its lock ([`hideout_acl::hold_hub_file`]). A file there
    /// that can't be read or parsed is refused. The hub saves a change to the file as it is on
    /// disk, never a config it held from before.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let next = self.text()?;
        hideout_acl::hold_hub_file(
            path,
            hideout_acl::HUB_FILE_WAIT,
            |now| -> io::Result<(Option<String>, ())> {
                if let Some(now) = now {
                    HubConfig::parse(now)
                        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
                }
                Ok((Some(next), ()))
            },
        )
    }
}

/// A list of ids: every item a string `ok` accepts, repeats counted once. Anything else, or no
/// list, is empty.
fn id_list(v: Option<&toml::Value>, ok: fn(&str) -> bool) -> Vec<String> {
    let Some(items) = v.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for item in items {
        match item.as_str() {
            Some(s) if ok(s) => {
                if !out.iter().any(|x| x == s) {
                    out.push(s.into());
                }
            }
            _ => return Vec::new(),
        }
    }
    out
}

/// An empty list removes the key.
fn put_list(t: &mut toml::Table, key: &str, list: Vec<String>) {
    if list.is_empty() {
        t.remove(key);
    } else {
        t.insert(
            key.into(),
            toml::Value::Array(list.into_iter().map(toml::Value::String).collect()),
        );
    }
}

#[cfg(test)]
mod safe_mode_tests {
    use super::*;

    #[test]
    fn safe_mode_is_a_flag_that_clears_and_keeps_the_rest() {
        let mut c = HubConfig::parse("safe_mode = true\ntheme = \"dark\"\n").unwrap();
        assert!(c.safe_mode());
        c.set_safe_mode(false);
        assert!(!c.safe_mode());
        let text = toml::to_string_pretty(&c.table).unwrap();
        assert!(
            !text.contains("safe_mode") && text.contains("dark"),
            "{text}"
        );
        assert!(!HubConfig::default().safe_mode());
    }
}

#[cfg(test)]
mod gaming_tests {
    use super::*;

    /// `[gaming] on` (v1.41): off unless the file says `true`; a value that isn't a bool counts
    /// as on, the side that loads no model.
    #[test]
    fn gaming_on_reads_absent_false_true_and_anything_else() {
        assert!(!HubConfig::default().gaming_on());
        for (text, want) in [
            ("", false),
            ("[gaming]\n", false),
            ("[gaming]\non = false\n", false),
            ("[gaming]\non = true\n", true),
            ("[gaming]\non = \"yes\"\n", true),
            ("[gaming]\non = 1\n", true),
            ("gaming = 3\n", true),
        ] {
            let c = HubConfig::parse(text).unwrap();
            assert_eq!(c.gaming_on(), want, "{text:?}");
        }
    }

    /// The click's write keeps every other table, removes the key when it turns off and replaces
    /// a `gaming` that is not a table.
    #[test]
    fn set_gaming_on_round_trips_and_keeps_the_rest() {
        let mut c = HubConfig::parse("theme = \"dark\"\n[dev]\non = false\n").unwrap();
        c.set_gaming_on(true);
        let text = c.text().unwrap();
        let back = HubConfig::parse(&text).unwrap();
        assert!(back.gaming_on() && !back.dev_on(), "{text}");
        assert!(text.contains("dark"), "{text}");
        let mut c = back;
        c.set_gaming_on(false);
        let text = c.text().unwrap();
        assert!(!text.contains("gaming") && text.contains("dark"), "{text}");
        assert!(!HubConfig::parse(&text).unwrap().gaming_on());
        // A hand edit that is not a table: the click wins.
        let mut c = HubConfig::parse("gaming = 3\n").unwrap();
        assert!(c.gaming_on());
        c.set_gaming_on(false);
        assert!(!c.gaming_on());
        assert!(!c.text().unwrap().contains("gaming"));
    }
}
