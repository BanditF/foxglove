//! Foxglove registers itself for Hideout (hideout gap 2).
//!
//! The MSI is the only install that Hideout's fallback list (`products.json`) can find. A
//! Foxglove run from a folder (the app-main build) is in neither place, so Hideout's **Found on
//! this PC** card never offered it and **Add an app...** found no `module.toml` in its folder.
//! At start, a Foxglove run from its own `foxglove.exe` therefore does what an installer can:
//! it writes the app's `module.toml` beside the exe and sets the default value of
//! `HKCU\Software\Hideout\Modules\foxglove` to that folder, the self-registration Hideout reads
//! first (`discover.rs`). Nothing is added to Hideout, granted or started: the user sees
//! Foxglove on Hideout's Found card and chooses **Add**.
//!
//! No new words: the card shows the name and version from the manifest
//! ([`super::hub_link::manifest`]), the same text the MSI path renders. Anything this step skips
//! goes to the log, not the user, because the app still runs exactly as before.
//!
//! One run at start; nothing polls. The registry and the files are the [`Registry`] and
//! [`Files`] traits, so every test runs in memory and never touches the real registry.

use std::io;
use std::path::{Path, PathBuf};

/// Where Hideout looks for self-registered apps (below `HKCU`), for this app.
pub const KEY: &str = r"Software\Hideout\Modules\foxglove";
/// The MSI's install record: its `App` value is the install folder (`app/wix/main.wxs`).
pub const MSI_KEY: &str = r"Software\Foxglove\Installer";
const MSI_VALUE: &str = "App";
/// The file the manifest is written to.
pub const MANIFEST_FILE: &str = "module.toml";
/// The program this step registers. A kept copy (`foxglove-<hash>.exe`) is never registered.
const PROGRAM: &str = "foxglove.exe";

/// The current user's registry strings. `name` empty is the key's default value.
pub trait Registry {
    fn get(&self, key: &str, name: &str) -> io::Result<Option<String>>;
    fn set(&self, key: &str, name: &str, value: &str) -> io::Result<()>;
}

/// The files this step reads and writes.
pub trait Files {
    fn read(&self, path: &Path) -> Option<String>;
    fn write(&self, path: &Path, text: &str) -> io::Result<()>;
    fn is_file(&self, path: &Path) -> bool;
}

/// What the step did.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The manifest and the registration were written (either or both changed).
    Registered,
    /// Both were already as this build wants them.
    Unchanged,
    /// Nothing written, and why.
    Skipped(&'static str),
    /// Another Foxglove, still there, is registered; it was left alone (its folder).
    KeptOther(String),
}

fn same(a: &str, b: &str) -> bool {
    let bare = |s: &str| {
        s.trim()
            .trim_matches('"')
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
    };
    bare(a) == bare(b)
}

/// Writes the manifest beside `exe` and the registration for its folder, when this is a build
/// that should. `dev` from [`super::autostart::dev_build`]. The manifest goes first, so the
/// registration never names a folder without one.
pub fn register(
    exe: &Path,
    dev: Option<&'static str>,
    reg: &dyn Registry,
    files: &dyn Files,
) -> io::Result<Outcome> {
    if let Some(why) = dev {
        return Ok(Outcome::Skipped(why));
    }
    let named = exe.file_name().and_then(|n| n.to_str());
    if !named.is_some_and(|n| n.eq_ignore_ascii_case(PROGRAM)) {
        return Ok(Outcome::Skipped("not the main foxglove.exe"));
    }
    let (Some(folder), Some(exe_text)) = (exe.parent(), exe.to_str()) else {
        return Ok(Outcome::Skipped("the program's path is not plain text"));
    };
    let folder_text = folder.to_string_lossy().into_owned();
    // The MSI install: Hideout already finds it through the installer's record.
    if let Some(app) = reg.get(MSI_KEY, MSI_VALUE)? {
        if same(&app, &folder_text) {
            return Ok(Outcome::Skipped(
                "an installed copy; Hideout finds it already",
            ));
        }
    }
    // Another Foxglove, still on disk, holds the registration: not taken over.
    if let Some(held) = reg.get(KEY, "")? {
        if !same(&held, &folder_text) && files.is_file(&PathBuf::from(&held).join(PROGRAM)) {
            return Ok(Outcome::KeptOther(held));
        }
    }
    let manifest_path = folder.join(MANIFEST_FILE);
    let text = super::hub_link::manifest(exe_text);
    let mut changed = false;
    if files.read(&manifest_path).as_deref() != Some(text.as_str()) {
        files.write(&manifest_path, &text)?;
        changed = true;
    }
    if !reg.get(KEY, "")?.is_some_and(|h| same(&h, &folder_text)) {
        reg.set(KEY, "", &folder_text)?;
        changed = true;
    }
    Ok(if changed {
        Outcome::Registered
    } else {
        Outcome::Unchanged
    })
}

/// The log line for what happened.
pub fn describe(result: &io::Result<Outcome>) -> String {
    match result {
        Ok(Outcome::Registered) => {
            "Foxglove: Hideout: registered this folder; Hideout's Found card offers Foxglove".into()
        }
        Ok(Outcome::Unchanged) => "Foxglove: Hideout: already registered".into(),
        Ok(Outcome::Skipped(why)) => format!("Foxglove: Hideout: not registered ({why})"),
        Ok(Outcome::KeptOther(at)) => {
            format!("Foxglove: Hideout: another Foxglove in {at} is registered; left alone")
        }
        Err(e) => format!("Foxglove: Hideout: couldn't register: {e}"),
    }
}

#[cfg(windows)]
mod real {
    use super::{Files, Registry};
    use std::io;
    use std::path::Path;
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    pub struct Hkcu;

    impl Registry for Hkcu {
        fn get(&self, key: &str, name: &str) -> io::Result<Option<String>> {
            let Some(k) = not_found(RegKey::predef(HKEY_CURRENT_USER).open_subkey(key))? else {
                return Ok(None);
            };
            not_found(k.get_value::<String, _>(name))
        }
        fn set(&self, key: &str, name: &str, value: &str) -> io::Result<()> {
            let (k, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(key)?;
            k.set_value(name, &value)
        }
    }

    fn not_found<T>(r: io::Result<T>) -> io::Result<Option<T>> {
        match r {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub struct Disk;

    impl Files for Disk {
        fn read(&self, path: &Path) -> Option<String> {
            std::fs::read_to_string(path).ok()
        }
        /// Written beside, then renamed over, so Hideout never reads half a file.
        fn write(&self, path: &Path, text: &str) -> io::Result<()> {
            let tmp = path.with_extension("toml.tmp");
            std::fs::write(&tmp, text)?;
            std::fs::rename(&tmp, path)
        }
        fn is_file(&self, path: &Path) -> bool {
            path.is_file()
        }
    }
}

/// At app start, once. Not in a test run, a lab build or with an isolated config folder: the
/// user's registry and folder are never written from those.
pub fn start() {
    #[cfg(windows)]
    {
        if super::autostart::isolated() {
            eprintln!("Foxglove: Hideout: not registered (a test or lab run)");
            return;
        }
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let dev = super::autostart::dev_build(&exe, cfg!(debug_assertions));
        let result = register(&exe, dev, &real::Hkcu, &real::Disk);
        eprintln!("{}", describe(&result));
    }
}

#[cfg(test)]
mod tests;
