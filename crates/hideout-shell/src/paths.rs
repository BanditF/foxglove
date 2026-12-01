// SPDX-License-Identifier: MIT
//! Where the hub keeps its files (contract §2.3).
//!
//! `HIDEOUT_CONFIG_DIR`, when set, is the whole hub folder: a lab or test hub runs on its own
//! folder and gets its own single-instance names (see `instance_suffix`). Otherwise
//! `HIDEOUT_HOME` (the contract's test override), otherwise `%LOCALAPPDATA%\Hideout`. The
//! installed build (no `lab-switches` feature) ignores both variables, and it takes the
//! Local AppData folder from Windows (the Known Folder API), not from `LOCALAPPDATA` (#1460).
//! Windows works that folder out from `USERPROFILE`, so only that variable still moves it; the
//! names of saved secrets don't follow ([`HubPaths::secrets_suffix`]).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// `env(k)` as a path, none when unset or empty.
#[cfg(any(feature = "lab-switches", not(windows)))]
fn non_empty(env: &dyn Fn(&str) -> Option<OsString>, k: &str) -> Option<PathBuf> {
    env(k).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The hub folder the environment names: `HIDEOUT_CONFIG_DIR`, else `HIDEOUT_HOME`.
#[cfg(feature = "lab-switches")]
fn home_override(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    non_empty(env, "HIDEOUT_CONFIG_DIR").or_else(|| non_empty(env, "HIDEOUT_HOME"))
}

/// [`home_override`] in a build without `lab-switches` (the installed Hideout): never one.
#[cfg(not(feature = "lab-switches"))]
fn home_override(_env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    None
}

/// The user's Local AppData folder. With `lab-switches` (tests, the lab) and off Windows: the
/// `LOCALAPPDATA` variable.
#[cfg(any(feature = "lab-switches", not(windows)))]
fn local_app_data(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    non_empty(env, "LOCALAPPDATA")
}

/// [`local_app_data`] in the installed build: what Windows says it is, whatever the
/// environment says.
#[cfg(all(windows, not(feature = "lab-switches")))]
fn local_app_data(_env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    known_local_app_data()
}

/// `FOLDERID_LocalAppData` from the Known Folder API. It creates nothing.
#[cfg(windows)]
pub fn known_local_app_data() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    // SAFETY: the returned string is copied, then freed with CoTaskMemFree as documented.
    let dir = unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None).ok()?;
        let dir = p.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(p.0 as *const _));
        dir
    }?;
    (!dir.as_os_str().is_empty()).then_some(dir)
}

/// The profile folder of the user this process runs as, from its token: unlike `USERPROFILE`,
/// not something the starting process sets.
#[cfg(windows)]
fn token_profile() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::TOKEN_QUERY;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::Win32::UI::Shell::GetUserProfileDirectoryW;
    let mut token = HANDLE::default();
    // SAFETY: this process's own token, opened to read and closed below.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.ok()?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` units and `token` is open.
    let asked = unsafe { GetUserProfileDirectoryW(token, Some(PWSTR(buf.as_mut_ptr())), &mut len) };
    // SAFETY: opened above and not used again.
    let _ = unsafe { CloseHandle(token) };
    asked.ok()?;
    let end = buf.iter().position(|&c| c == 0)?;
    (end > 0).then(|| PathBuf::from(OsString::from_wide(&buf[..end])))
}

/// Whether the `USERPROFILE` value `set` leaves the user's folders where Windows has them for
/// the user whose profile folder is `profile`: unset, or naming that folder.
#[cfg(windows)]
fn names_profile(set: Option<&std::ffi::OsStr>, profile: &Path) -> bool {
    use hideout_router::server::folder_key;
    set.is_none_or(|v| !v.is_empty() && folder_key(Path::new(v)) == folder_key(profile))
}

/// The installed hub's folder, the only one whose hub keeps secrets under the installed names
/// (#1496): `Hideout` in the Local AppData folder Windows has for this user. `LOCALAPPDATA` is
/// not read. The Known Folder API follows `USERPROFILE`, so one that doesn't name the user's
/// own profile folder answers nothing, as does a question Windows can't answer.
#[cfg(windows)]
fn installed_folder() -> Option<PathBuf> {
    let set = std::env::var_os("USERPROFILE");
    if !names_profile(set.as_deref(), &token_profile()?) {
        return None;
    }
    known_local_app_data().map(|base| base.join("Hideout"))
}

/// [`HubPaths::secrets_suffix`] of the hub on `root`, with the installed hub's folder
/// `installed`.
fn secrets_suffix_for(root: &Path, installed: Option<&Path>) -> String {
    use hideout_router::server::{folder_key, folder_suffix};
    match installed {
        Some(d) if folder_key(d) == folder_key(root) => String::new(),
        _ => folder_suffix(root),
    }
}

/// The hub's folders, all under one root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubPaths {
    pub root: PathBuf,
    /// True when the root came from `HIDEOUT_CONFIG_DIR` or `HIDEOUT_HOME`, not the default.
    pub overridden: bool,
}

impl HubPaths {
    /// Resolves the root from an environment lookup (`std::env::var_os` in the hub, a map in tests).
    pub fn resolve(env: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<Self> {
        let default = local_app_data(&env).map(|base| base.join("Hideout"));
        if let Some(root) = home_override(&env) {
            // Naming the default folder is the default hub: same pipe and lock names (#1010).
            let overridden = default.as_ref().is_none_or(|d| {
                hideout_router::server::folder_key(d) != hideout_router::server::folder_key(&root)
            });
            return Some(Self { root, overridden });
        }
        default.map(|root| Self {
            root,
            overridden: false,
        })
    }

    /// A hub on `root` as its own folder, with that folder's own instance names. It reads no
    /// environment, so it is the same in every build: tests use it, never [`Self::resolve`] with
    /// a home variable, which a build without `lab-switches` answers with the user's own folder.
    pub fn in_folder(root: &std::path::Path) -> Self {
        Self {
            root: root.to_path_buf(),
            overridden: true,
        }
    }

    /// From the process environment.
    pub fn from_env() -> Option<Self> {
        Self::resolve(|k| std::env::var_os(k))
    }

    /// The hub's own preferences (§7.3).
    pub fn prefs_file(&self) -> PathBuf {
        self.root.join("hideout.toml")
    }

    /// The open tabs, their order, the active one and pop-outs (§5.9), owned by the hub.
    pub fn tabs_file(&self) -> PathBuf {
        self.root.join("tabs.toml")
    }

    /// Hub and module logs (§2.3).
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// Installed modules (§2.3); the registry (H2.2) reads it.
    pub fn modules_dir(&self) -> PathBuf {
        self.root.join("modules")
    }

    /// The suffix in the names of this hub's saved secrets (#1496): empty, the installed hub's
    /// names, only on the installed hub's own folder, else this folder's
    /// ([`hideout_router::server::folder_suffix`]). Unlike [`Self::instance_suffix`] it does
    /// not take the default folder the environment gives: a developer hub started with
    /// `LOCALAPPDATA` redirected has that folder as its default and still its own names.
    pub fn secrets_suffix(&self) -> String {
        #[cfg(windows)]
        let installed = installed_folder();
        // No Windows to ask, and no credential store: the default folder is the installed one.
        #[cfg(not(windows))]
        let installed = (!self.overridden).then(|| self.root.clone());
        secrets_suffix_for(&self.root, installed.as_deref())
    }

    /// The suffix of the hub's named kernel objects and pipes (router, alias, capture, lab
    /// control, lock, jobs; contract §8.2, #1010). Empty for the default folder, so its names
    /// are the old ones; for any other folder a stable hash of its canonical path, so a lab hub
    /// never meets the user's hub. See `hideout_router::server::folder_suffix`.
    pub fn instance_suffix(&self) -> String {
        if self.overridden {
            hideout_router::server::folder_suffix(&self.root)
        } else {
            String::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::path::Path;

    /// #1496: only the installed hub's own folder has the installed names; any other folder,
    /// and every folder when the installed one can't be told, has its own.
    #[test]
    fn the_installed_secret_names_belong_to_the_installed_folder_only() {
        let real = Path::new(r"C:\Users\u\AppData\Local\Hideout");
        let spelled = Path::new("c:/users/U/appdata/local/hideout/");
        let moved = Path::new(r"C:\elsewhere\Local\Hideout");
        assert_eq!(secrets_suffix_for(real, Some(real)), "");
        assert_eq!(secrets_suffix_for(spelled, Some(real)), "");
        let own = secrets_suffix_for(moved, Some(real));
        assert_eq!(own, hideout_router::server::folder_suffix(moved));
        assert_eq!(own.len(), 17);
        assert_eq!(secrets_suffix_for(moved, None), own);
        assert_eq!(secrets_suffix_for(real, None).len(), 17);
    }

    #[cfg(windows)]
    #[test]
    fn only_the_users_own_profile_variable_counts() {
        use std::ffi::OsStr;
        let profile = Path::new(r"C:\Users\u");
        let set = |v: &str| names_profile(Some(OsStr::new(v)), profile);
        assert!(names_profile(None, profile));
        assert!(set(r"C:\Users\u"));
        assert!(set("c:/users/U/"));
        assert!(!set(r"C:\elsewhere"));
        assert!(!set(r"C:\Users\u\sub"));
        assert!(!set(""));
    }

    /// The real questions to Windows (read only): the installed folder's hub keeps the installed
    /// names. It assumes the test runs with the user's own `USERPROFILE`.
    #[cfg(windows)]
    #[test]
    fn the_hub_on_the_installed_folder_keeps_the_installed_secret_names() {
        let root = known_local_app_data().unwrap().join("Hideout");
        assert!(token_profile().unwrap().is_absolute());
        let installed = HubPaths {
            root,
            overridden: false,
        };
        assert_eq!(installed.secrets_suffix(), "");
    }

    /// #1496: a redirected `LOCALAPPDATA` makes another default folder, with its own names.
    #[cfg(all(windows, feature = "lab-switches"))]
    #[test]
    fn a_redirected_local_app_data_never_has_the_installed_secret_names() {
        let moved = crate::scratch::temp_dir().join("hideout-redirected-local");
        let moved = moved.to_str().unwrap().to_string();
        let p = HubPaths::resolve(env(&[("LOCALAPPDATA", &moved)])).unwrap();
        assert!(!p.overridden);
        assert_eq!(
            p.secrets_suffix(),
            hideout_router::server::folder_suffix(&p.root)
        );
        let lab = HubPaths::in_folder(Path::new(&moved));
        assert_eq!(lab.secrets_suffix(), lab.instance_suffix());
    }

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let m: HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), OsString::from(v)))
            .collect();
        move |k| m.get(k).cloned()
    }

    #[cfg(feature = "lab-switches")]
    #[test]
    fn config_dir_wins_then_home_then_local_app_data() {
        let all = [
            ("HIDEOUT_CONFIG_DIR", r"C:\lab\cfg"),
            ("HIDEOUT_HOME", r"C:\home"),
            ("LOCALAPPDATA", r"C:\Users\u\AppData\Local"),
        ];
        assert_eq!(
            HubPaths::resolve(env(&all)).unwrap().root,
            PathBuf::from(r"C:\lab\cfg")
        );
        assert_eq!(
            HubPaths::resolve(env(&all[1..])).unwrap().root,
            PathBuf::from(r"C:\home")
        );
        let d = HubPaths::resolve(env(&all[2..])).unwrap();
        assert_eq!(
            d.root,
            PathBuf::from(r"C:\Users\u\AppData\Local").join("Hideout")
        );
        assert!(!d.overridden);
        assert!(HubPaths::resolve(env(&[])).is_none());
    }

    /// The installed build: no variable moves the hub folder, `LOCALAPPDATA` included (#1460).
    /// It is the folder Windows names (the test only computes the path, it writes nothing).
    #[cfg(all(windows, not(feature = "lab-switches")))]
    #[test]
    fn the_installed_build_ignores_the_home_variables() {
        let real = known_local_app_data().unwrap().join("Hideout");
        assert!(real.is_absolute());
        for vars in [
            &[
                ("HIDEOUT_CONFIG_DIR", r"C:\lab\cfg"),
                ("HIDEOUT_HOME", r"C:\home"),
                ("LOCALAPPDATA", r"C:\elsewhere\Local"),
            ][..],
            &[("LOCALAPPDATA", r"C:\elsewhere\Local")][..],
            &[("LOCALAPPDATA", "")][..],
            &[][..],
        ] {
            let p = HubPaths::resolve(env(vars)).unwrap();
            assert_eq!(p.root, real, "{vars:?}");
            assert_ne!(p.root, PathBuf::from(r"C:\elsewhere\Local").join("Hideout"));
            assert!(!p.overridden);
            assert_eq!(p.instance_suffix(), "");
            assert_eq!(p.secrets_suffix(), "", "{vars:?}");
        }
    }

    #[test]
    fn an_empty_override_is_ignored() {
        let p = HubPaths::resolve(env(&[
            ("HIDEOUT_CONFIG_DIR", ""),
            ("LOCALAPPDATA", r"C:\L"),
        ]))
        .unwrap();
        assert!(!p.overridden);
    }

    #[test]
    fn an_override_naming_the_default_folder_is_the_default_hub() {
        let p = HubPaths::resolve(env(&[
            ("HIDEOUT_CONFIG_DIR", r"c:/l/HIDEOUT/"),
            ("LOCALAPPDATA", r"C:\L"),
        ]))
        .unwrap();
        assert!(!p.overridden);
        assert_eq!(p.instance_suffix(), "");
    }

    #[test]
    fn files_live_under_the_root() {
        let p = HubPaths {
            root: PathBuf::from("r"),
            overridden: true,
        };
        assert_eq!(p.prefs_file(), Path::new("r").join("hideout.toml"));
        assert_eq!(p.logs_dir(), Path::new("r").join("logs"));
        assert_eq!(p.modules_dir(), Path::new("r").join("modules"));
    }

    #[test]
    fn instance_suffix_is_empty_for_the_default_and_stable_per_folder() {
        let def = HubPaths {
            root: PathBuf::from(r"C:\L\Hideout"),
            overridden: false,
        };
        assert_eq!(def.instance_suffix(), "");
        let a = HubPaths {
            root: PathBuf::from(r"C:\Lab\Cfg\"),
            overridden: true,
        };
        let b = HubPaths {
            root: PathBuf::from("c:/lab/cfg"),
            overridden: true,
        };
        let c = HubPaths {
            root: PathBuf::from(r"C:\Lab\Other"),
            overridden: true,
        };
        assert_eq!(a.instance_suffix(), b.instance_suffix());
        assert_ne!(a.instance_suffix(), c.instance_suffix());
        assert_eq!(a.instance_suffix().len(), 17);
    }
}
