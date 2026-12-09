//! The app's own settings file, `<data>\workbench.toml` (A3 S6). It is data the user (or
//! On-call) writes; the app only reads it, once at start.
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
    let text = std::fs::read_to_string(data.join(FILE)).ok()?;
    let table: toml::Table = toml::from_str(&text).ok()?;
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

    #[test]
    fn another_engine_version_has_no_runtime_folder() {
        let mut spec = hideout_acp::claude_agent();
        spec.version = "0.116.0".into();
        assert_eq!(runtime_folder(Some(Path::new("C:\\h")), &spec), None);
    }
}
