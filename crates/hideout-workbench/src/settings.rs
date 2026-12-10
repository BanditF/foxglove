//! The app's own settings file, `<data>\workbench.toml` (A3 S6). The user (or On-call) may
//! write it by hand; the Workbench page's "Long conversations" section (C4a) writes it too, only
//! through [`save`]. `engine_install` is read once at start; the context and search settings at
//! every engine start (`context.rs`, `search.rs`).
//!
//! ```toml
//! # Where Claude Agent is installed: a folder holding exactly its pinned files.
//! engine_install = 'C:\path\to\claude-agent-acp\0.115.1\x64'
//! ```
//!
//! With no setting, the engine is looked for in the hub's runtime folder for the pinned runtime
//! module (`hideout.claude-agent` 0.115.1, `crates/hideout-acp/engines/claude-agent-acp/module.toml`):
//! `<hub folder>\modules\hideout.claude-agent\0.115.1`. Until the hub installs runtimes that
//! folder doesn't exist, so Send says Claude isn't installed, with the next step. Once the hub
//! installs runtimes, its `module.toml` at the top of that folder would fail the engine's verify:
//! BanditF/foxglove#1770 tracks what must hold then.

use std::path::{Path, PathBuf};

use hideout_acp::EngineSpec;

/// The settings file's name, in the app's data folder.
pub const FILE: &str = "workbench.toml";

/// How much of the settings file could not be read (C4a): the page says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Damage {
    /// Nothing wrong (or no file).
    #[default]
    None,
    /// A setting is wrong; it reads as its default and the rest is used.
    Fields,
    /// The file isn't text, doesn't parse, is too big or isn't a plain file: all defaults.
    File,
}

impl Damage {
    /// The worse of two.
    pub fn worst(self, other: Damage) -> Damage {
        match (self, other) {
            (Damage::File, _) | (_, Damage::File) => Damage::File,
            (Damage::Fields, _) | (_, Damage::Fields) => Damage::Fields,
            _ => Damage::None,
        }
    }
}

/// A save that did not happen. The page says [`crate::long::SAVE_FAILED`], or the locked-file
/// words when `locked`; this text is for the log (never a value of a setting).
#[derive(Debug, PartialEq, Eq)]
pub struct SaveError {
    pub what: String,
    /// The file is read-only, or open in another program (permission denied, a sharing or lock
    /// violation): clearing that is the next step, not freeing drive space.
    pub locked: bool,
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.what)
    }
}

/// What a save did besides writing.
#[derive(Debug, PartialEq, Eq)]
pub enum Saved {
    /// The file was written.
    Written,
    /// The old file could not be read, so it was set aside here (never deleted) and a new one
    /// was written.
    SetAside(PathBuf),
}

/// The first line of a file the page writes.
const HEADER: &str = "# Written by the Workbench page (Long conversations). Other settings are kept; comments are not.\n";

/// Changes `<data>\workbench.toml` and writes it back (C4a), never losing the rest:
/// - `edit` changes only the keys of one setting; every other key (`engine_install`,
///   `compact_pct`, `search_command`, a future one) stays as it was. Keys of the settings the app
///   knows that hold a wrong value are dropped, so the file is clean after a save.
/// - A file that is definitely damaged (not text, not TOML, over the cap, not a plain file) is
///   never written over: it is renamed to `workbench.toml.unreadable-<time>` first
///   ([`Saved::SetAside`]), then a new file is written from the defaults plus the change. If the
///   new file can't be written the old one is put back. A file that merely can't be read just now
///   (a lock, a permission) is left alone and the save is an error: it may be fine.
/// - The previous file's bytes are kept as `workbench.toml.bak` (one copy, overwritten).
/// - The new text goes to a temporary file of this process's own and replaces the file in one
///   move ([`crate::store::replace_file`], tried again for a moment when the file is held); a
///   target that can't be replaced (read-only, no space) leaves the file as it was and is an
///   error.
pub fn save(
    data: &Path,
    engine: &str,
    edit: impl FnOnce(&mut toml::Table),
) -> Result<Saved, SaveError> {
    save_with(data, engine, edit, crate::store::replace_file)
}

/// [`save`] with the replace step given (tests make it fail).
pub fn save_with(
    data: &Path,
    engine: &str,
    edit: impl FnOnce(&mut toml::Table),
    replace: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<Saved, SaveError> {
    let fail = |what: &str, e: &std::io::Error| SaveError {
        what: format!("{what} ({})", e.kind()),
        locked: crate::context::IoFault::of(e).locked(),
    };
    std::fs::create_dir_all(data).map_err(|e| fail("no data folder", &e))?;
    let file = data.join(FILE);
    let mut old: Option<Vec<u8>> = None;
    let (mut table, damaged) = match crate::context::read_capped(&file) {
        Ok(None) => (toml::Table::new(), false),
        Ok(Some(bytes)) => {
            let parsed = std::str::from_utf8(&bytes)
                .ok()
                .and_then(|t| toml::from_str::<toml::Table>(t).ok());
            old = Some(bytes);
            match parsed {
                Some(t) => (t, false),
                None => (toml::Table::new(), true),
            }
        }
        // The OS refused the read: the file may be fine, so it stays where it is.
        Err(e) if e.io.is_some() => {
            let fault = e.io.expect("an I/O fault");
            return Err(SaveError {
                what: e.to_string(),
                locked: fault.locked(),
            });
        }
        Err(_) => (toml::Table::new(), true),
    };
    // One copy of the file as it was, to take comments or an older layout back from.
    if let (Some(bytes), false) = (&old, damaged) {
        let _ = std::fs::write(data.join(format!("{FILE}.bak")), bytes);
    }
    let aside = if damaged {
        let to = unused_name(data);
        std::fs::rename(&file, &to).map_err(|e| fail("couldn't set the old file aside", &e))?;
        Some(to)
    } else {
        None
    };
    edit(&mut table);
    clean(&mut table, engine);
    let text = format!(
        "{HEADER}{}",
        toml::to_string(&table).map_err(|e| SaveError {
            what: format!("couldn't write the file ({e})"),
            locked: false,
        })?
    );
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = data.join(format!("{FILE}.{}-{n}.tmp", std::process::id()));
    let written = write_synced(&tmp, text.as_bytes())
        .and_then(|()| crate::search::replace_retrying(&replace, &tmp, &file));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        if let Some(to) = &aside {
            // The old file is back where it was, so nothing is lost and nothing is half done.
            if let Err(back) = std::fs::rename(to, &file) {
                log::warn!(
                    "workbench: the old settings file stays as {} ({})",
                    to.display(),
                    back.kind()
                );
            }
        }
        return Err(fail("couldn't write the file", &e));
    }
    Ok(match aside {
        Some(to) => Saved::SetAside(to),
        None => Saved::Written,
    })
}

/// Writes `bytes` to a new file at `to` (never through a link, never over a file) and flushes it,
/// so a power loss can't leave an empty settings file after the move.
pub(crate) fn write_synced(to: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// `workbench.toml.unreadable-<ms>` in `data`, a name nothing has.
fn unused_name(data: &Path) -> PathBuf {
    let ms = crate::store::now_ms();
    (0u32..)
        .map(|n| {
            let tail = if n == 0 {
                String::new()
            } else {
                format!("-{n}")
            };
            data.join(format!("{FILE}.unreadable-{ms}{tail}"))
        })
        .find(|p| std::fs::symlink_metadata(p).is_err())
        .expect("a free name")
}

/// Drops the known settings that hold a wrong value, so they take their defaults and the line
/// about them goes. Nothing else is touched.
fn clean(table: &mut toml::Table, engine: &str) {
    // The context record: a wrong field goes; a `context` or record that isn't a table goes.
    let wrong_context = match table.get_mut("context") {
        None => false,
        Some(toml::Value::Table(context)) => {
            let wrong = match context.get_mut(engine) {
                None => false,
                Some(toml::Value::Table(record)) => {
                    for k in crate::context::bad_fields(record) {
                        record.remove(k);
                    }
                    false
                }
                Some(_) => true,
            };
            if wrong {
                context.remove(engine);
            }
            false
        }
        Some(_) => true,
    };
    if wrong_context {
        table.remove("context");
    }
    let (_, bad) = crate::search::SearchSettings::from_table(table);
    for k in bad {
        // A list with a wrong entry keeps its folders.
        if k == "project_search_off" {
            if let Some(toml::Value::Array(a)) = table.get_mut(k) {
                a.retain(toml::Value::is_str);
                continue;
            }
        }
        table.remove(k);
    }
}

/// The record `[context.<engine>]` in `table`, made if missing.
pub fn context_record<'a>(table: &'a mut toml::Table, engine: &str) -> &'a mut toml::Table {
    let context = table
        .entry("context")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    if !context.is_table() {
        *context = toml::Value::Table(toml::Table::new());
    }
    let toml::Value::Table(context) = context else {
        unreachable!("a table")
    };
    let record = context
        .entry(engine)
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    if !record.is_table() {
        *record = toml::Value::Table(toml::Table::new());
    }
    let toml::Value::Table(record) = record else {
        unreachable!("a table")
    };
    record
}

/// The pinned engine's runtime module, as committed beside its engine spec.
pub const RUNTIME_MANIFEST: &str =
    include_str!("../../hideout-acp/engines/claude-agent-acp/module.toml");

/// The runtime module's `id` and `version` (the folder the hub installs it to).
pub fn runtime() -> (String, String) {
    let t: toml::Table = toml::from_str(RUNTIME_MANIFEST).expect("the committed runtime manifest");
    let get = |k: &str| {
        t.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    (get("id"), get("version"))
}

/// The hub's runtime folder for `spec`: `<hub>\modules\<runtime id>\<version>`. `None` when
/// the hub's folder isn't known, or the runtime module pins another version than the spec.
pub fn runtime_folder(hub: Option<&Path>, spec: &EngineSpec) -> Option<PathBuf> {
    let (id, version) = runtime();
    if id.is_empty() || version != spec.version {
        return None;
    }
    Some(hub?.join("modules").join(id).join(version))
}

/// `engine_install` from `<data>\workbench.toml`, when it is set and not blank.
pub fn engine_install_setting(data: &Path) -> Option<PathBuf> {
    // The same capped reader as every other reader of the file, so a file one of them refuses
    // is refused by all and the page says so.
    let bytes = crate::context::read_capped(&data.join(FILE)).ok()??;
    let table: toml::Table = toml::from_str(std::str::from_utf8(&bytes).ok()?).ok()?;
    table
        .get("engine_install")?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Where the engine is installed: the setting, else the hub's runtime folder.
pub fn engine_install(data: &Path, hub: Option<&Path>, spec: &EngineSpec) -> Option<PathBuf> {
    engine_install_setting(data).or_else(|| runtime_folder(hub, spec))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let dir = exe
            .parent()
            .unwrap()
            .join(format!("wb-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_runtime_module_pins_the_engine_specs_version() {
        let spec = hideout_acp::claude_agent();
        assert_eq!(
            runtime(),
            ("hideout.claude-agent".to_string(), spec.version.clone())
        );
        assert_eq!(spec.version, "0.115.1");
    }

    #[test]
    fn the_setting_wins_and_the_hubs_runtime_folder_is_the_default() {
        let spec = hideout_acp::claude_agent();
        let data = scratch("default");
        let hub = PathBuf::from("C:\\scratch\\hub");
        assert_eq!(
            engine_install(&data, Some(&hub), &spec),
            Some(PathBuf::from(
                "C:\\scratch\\hub\\modules\\hideout.claude-agent\\0.115.1"
            ))
        );
        assert_eq!(engine_install(&data, None, &spec), None);
        std::fs::write(data.join(FILE), "engine_install = '  '\n").unwrap();
        assert_eq!(engine_install(&data, None, &spec), None, "blank is unset");
        std::fs::write(
            data.join(FILE),
            "engine_install = 'C:\\third-party\\claude-agent-acp\\0.115.1\\x64'\n",
        )
        .unwrap();
        assert_eq!(
            engine_install(&data, Some(&hub), &spec),
            Some(PathBuf::from(
                "C:\\third-party\\claude-agent-acp\\0.115.1\\x64"
            ))
        );
        std::fs::write(data.join(FILE), "engine_install = [").unwrap();
        assert_eq!(
            engine_install(&data, Some(&hub), &spec),
            runtime_folder(Some(&hub), &spec),
            "a broken file reads as no setting"
        );
        let _ = std::fs::remove_dir_all(&data);
    }

    fn read(data: &Path) -> toml::Table {
        toml::from_str(&std::fs::read_to_string(data.join(FILE)).unwrap()).unwrap()
    }

    fn names(data: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(data)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    const CLAUDE: &str = "claude-agent";

    #[test]
    fn a_save_with_no_file_makes_one_and_leaves_no_temporary_file() {
        let data = scratch("save-new").join("not yet made");
        let saved = save(&data, CLAUDE, |t| {
            t.insert("project_search".into(), false.into());
        });
        assert_eq!(saved, Ok(Saved::Written));
        let t = read(&data);
        assert_eq!(t["project_search"].as_bool(), Some(false));
        assert_eq!(names(&data), [FILE], "no .tmp is left");
        let text = std::fs::read_to_string(data.join(FILE)).unwrap();
        assert!(
            text.starts_with("# Written by the Workbench page"),
            "{text}"
        );
        let _ = std::fs::remove_dir_all(data.parent().unwrap());
    }

    #[test]
    fn a_save_changes_its_own_key_and_keeps_every_other() {
        let data = scratch("save-keeps");
        std::fs::write(
            data.join(FILE),
            "engine_install = 'C:\\e'\nsearch_command = 'C:\\t\\thicket.exe'\n\
             search_run_limit_s = 60\nfuture_key = [1, 2]\nproject_search_off = ['C:\\Games']\n\
             [context.claude-agent]\ncompact_pct = 70\nsubagent_model = 'm'\nmax_subagents = 2\n\
             [context.other]\nauto_compact = false\n[memory]\n'a/b' = 'long'\n",
        )
        .unwrap();
        let saved = save(&data, CLAUDE, |t| {
            context_record(t, CLAUDE).insert("auto_compact".into(), false.into());
        });
        assert_eq!(saved, Ok(Saved::Written));
        let t = read(&data);
        assert_eq!(t["engine_install"].as_str(), Some("C:\\e"));
        assert_eq!(t["search_command"].as_str(), Some("C:\\t\\thicket.exe"));
        assert_eq!(t["search_run_limit_s"].as_integer(), Some(60));
        assert_eq!(t["future_key"].as_array().map(Vec::len), Some(2));
        assert_eq!(t["project_search_off"][0].as_str(), Some("C:\\Games"));
        let mine = t["context"][CLAUDE].as_table().unwrap();
        assert_eq!(mine["auto_compact"].as_bool(), Some(false));
        assert_eq!(mine["compact_pct"].as_integer(), Some(70));
        assert_eq!(mine["subagent_model"].as_str(), Some("m"));
        assert_eq!(mine["max_subagents"].as_integer(), Some(2));
        assert_eq!(t["context"]["other"]["auto_compact"].as_bool(), Some(false));
        assert_eq!(t["memory"]["a/b"].as_str(), Some("long"));
        assert_eq!(names(&data), [FILE, "workbench.toml.bak"]);
        // The .bak is the file as it was, comments and layout included.
        let bak = std::fs::read_to_string(data.join("workbench.toml.bak")).unwrap();
        assert!(bak.contains("compact_pct = 70") && !bak.contains("Written by the Workbench"));
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn a_broken_file_is_set_aside_whole_and_a_new_one_is_written() {
        let data = scratch("save-aside");
        let broken: &[u8] = b"engine_install = [\n";
        for (name, bytes) in [
            ("toml", broken.to_vec()),
            ("not text", vec![0xff, 0xfe, 0x00, b'x']),
            ("too big", vec![b'#'; 70 * 1024]),
        ] {
            std::fs::write(data.join(FILE), &bytes).unwrap();
            let saved = save(&data, CLAUDE, |t| {
                t.insert("project_search".into(), true.into());
            })
            .unwrap_or_else(|e| panic!("{name}: {e}"));
            let Saved::SetAside(to) = saved else {
                panic!("{name}: not set aside");
            };
            assert_eq!(std::fs::read(&to).unwrap(), bytes, "{name}: kept as it was");
            assert!(
                to.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("workbench.toml.unreadable-"),
                "{to:?}"
            );
            let t = read(&data);
            assert_eq!(t.len(), 1, "{name}: only the change: {t:?}");
            assert_eq!(t["project_search"].as_bool(), Some(true));
        }
        let aside = names(&data)
            .into_iter()
            .filter(|n| n.contains("unreadable"))
            .count();
        assert_eq!(aside, 3, "each broken file kept, none deleted");
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn a_file_that_cannot_be_replaced_is_refused_and_left_as_it_was() {
        let data = scratch("save-readonly");
        let text = "engine_install = 'C:\\e'\n";
        std::fs::write(data.join(FILE), text).unwrap();
        let writable = std::fs::metadata(data.join(FILE)).unwrap().permissions();
        let mut locked = writable.clone();
        locked.set_readonly(true);
        std::fs::set_permissions(data.join(FILE), locked).unwrap();
        let saved = save(&data, CLAUDE, |t| {
            t.insert("project_search".into(), false.into());
        });
        assert!(saved.is_err(), "{saved:?}");
        assert_eq!(std::fs::read_to_string(data.join(FILE)).unwrap(), text);
        assert_eq!(
            names(&data),
            [FILE, "workbench.toml.bak"],
            "no .tmp is left behind"
        );
        std::fs::set_permissions(data.join(FILE), writable).unwrap();
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn a_set_aside_that_cannot_write_the_new_file_puts_the_old_one_back() {
        let data = scratch("save-putback");
        std::fs::write(data.join(FILE), b"x = [").unwrap();
        let saved = save_with(
            &data,
            CLAUDE,
            |t| {
                t.insert("project_search".into(), false.into());
            },
            |_, _| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
        );
        let e = saved.unwrap_err();
        assert!(e.locked, "permission denied is a locked file: {e}");
        assert_eq!(std::fs::read(data.join(FILE)).unwrap(), b"x = [");
        assert!(!names(&data).iter().any(|n| n.contains("unreadable")));
        assert!(!names(&data).iter().any(|n| n.ends_with(".tmp")));
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn a_replace_that_fails_a_moment_is_tried_again_and_other_failures_are_not_locked() {
        let data = scratch("save-retry");
        let tries = std::cell::Cell::new(0);
        let saved = save_with(
            &data,
            CLAUDE,
            |t| {
                t.insert("project_search".into(), false.into());
            },
            |from, to| {
                tries.set(tries.get() + 1);
                if tries.get() < 4 {
                    return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
                }
                crate::store::replace_file(from, to)
            },
        );
        assert_eq!(saved, Ok(Saved::Written));
        assert_eq!(tries.get(), 4);
        assert_eq!(read(&data)["project_search"].as_bool(), Some(false));
        let other = save_with(
            &data,
            CLAUDE,
            |_| {},
            |_, _| Err(std::io::Error::other("full")),
        )
        .unwrap_err();
        assert!(!other.locked);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[cfg(windows)]
    #[test]
    fn a_file_another_program_holds_open_is_left_alone_not_set_aside() {
        use std::os::windows::fs::OpenOptionsExt;
        let data = scratch("save-held");
        let text = "engine_install = 'C:\\e'\n";
        std::fs::write(data.join(FILE), text).unwrap();
        // Exclusive: no sharing, as an editor or antivirus scan may hold it.
        let _held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(data.join(FILE))
            .unwrap();
        let saved = save(&data, CLAUDE, |t| {
            t.insert("project_search".into(), false.into());
        });
        let e = saved.unwrap_err();
        assert!(e.locked, "{e}");
        assert!(!names(&data).iter().any(|n| n.contains("unreadable")));
        drop(_held);
        assert_eq!(std::fs::read_to_string(data.join(FILE)).unwrap(), text);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn a_valid_file_over_the_cap_is_read_by_nobody_and_set_aside_whole_with_its_keys() {
        let data = scratch("save-big");
        let mut big = String::from("engine_install = 'C:\\e'\n");
        big.push_str(&"# note\n".repeat(12_000));
        assert!(big.len() as u64 > crate::context::FILE_CAP);
        std::fs::write(data.join(FILE), &big).unwrap();
        // Every reader refuses it alike, so the page says so before any press.
        assert_eq!(engine_install_setting(&data), None);
        assert_eq!(crate::long::Long::read(&data, CLAUDE).damage, Damage::File);
        let Ok(Saved::SetAside(to)) = save(&data, CLAUDE, |t| {
            t.insert("project_search".into(), false.into());
        }) else {
            panic!("not set aside");
        };
        assert_eq!(std::fs::read_to_string(to).unwrap(), big, "kept whole");
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn two_saves_use_their_own_temporary_names() {
        let data = scratch("save-tmp");
        let seen = std::cell::RefCell::new(Vec::new());
        for _ in 0..2 {
            save_with(
                &data,
                CLAUDE,
                |_| {},
                |from, to| {
                    seen.borrow_mut().push(from.to_path_buf());
                    crate::store::replace_file(from, to)
                },
            )
            .unwrap();
        }
        let seen = seen.into_inner();
        assert_ne!(seen[0], seen[1]);
        assert!(seen[0]
            .to_string_lossy()
            .contains(&std::process::id().to_string()));
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn a_save_drops_the_known_settings_that_were_wrong_and_nothing_else() {
        let data = scratch("save-clean");
        std::fs::write(
            data.join(FILE),
            "project_search = 'yes'\nsearch_max_files = 'many'\nsearch_max_text_mb = 0\n\
             project_search_off = ['C:\\A', 3]\nsearch_command = 4\nengine_install = 'C:\\e'\n\
             [context.claude-agent]\nauto_compact = 'no'\ncompact_pct = 5\nmax_subagents = 2\n",
        )
        .unwrap();
        let saved = save(&data, CLAUDE, |t| {
            t.insert("search_max_files".into(), 50_000.into());
        });
        assert_eq!(saved, Ok(Saved::Written));
        let t = read(&data);
        for gone in ["project_search", "search_max_text_mb", "search_command"] {
            assert!(!t.contains_key(gone), "{gone} stays wrong: {t:?}");
        }
        assert_eq!(t["search_max_files"].as_integer(), Some(50_000));
        assert_eq!(t["project_search_off"].as_array().map(Vec::len), Some(1));
        assert_eq!(t["engine_install"].as_str(), Some("C:\\e"));
        let mine = t["context"][CLAUDE].as_table().unwrap();
        assert!(!mine.contains_key("auto_compact") && !mine.contains_key("compact_pct"));
        assert_eq!(mine["max_subagents"].as_integer(), Some(2));
        // What was written reads back with nothing wrong.
        assert_eq!(crate::long::Long::read(&data, CLAUDE).damage, Damage::None);
        // A `context` that isn't a table is replaced by the change.
        std::fs::write(data.join(FILE), "context = 3\n").unwrap();
        let _ = save(&data, CLAUDE, |t| {
            context_record(t, CLAUDE).insert("auto_compact".into(), false.into());
        })
        .unwrap();
        assert_eq!(
            read(&data)["context"][CLAUDE]["auto_compact"].as_bool(),
            Some(false)
        );
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn damage_is_the_worse_of_two() {
        use Damage::*;
        assert_eq!(None.worst(Fields), Fields);
        assert_eq!(Fields.worst(File), File);
        assert_eq!(File.worst(None), File);
        assert_eq!(None.worst(None), None);
    }

    #[test]
    fn another_engine_version_has_no_runtime_folder() {
        let mut spec = hideout_acp::claude_agent();
        spec.version = "0.116.0".into();
        assert_eq!(runtime_folder(Some(Path::new("C:\\h")), &spec), None);
    }
}
