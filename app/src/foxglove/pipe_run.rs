//! What an outside tool is granted on the app's own pipe (#1449), decided in one place
//! ([`grant`]) by one of two rules: the normal rule and the lab rule.
//!
//! The lab rule exists only in a lab build (the `lab-hooks` feature, never released) and is
//! used only in a lab run. A build without the feature has no lab rule: it grants a lab run
//! what it grants a normal run, and says so at start. A lab run is a test convenience, not a
//! protection: anyone who can start a lab build can have a lab run.
//!
//! What must hold for a lab run:
//!
//! - It comes only from how this process was started: the lab's launch marker
//!   (`FOXGLOVE_APP_OK=1`, [`super::away::LAB_ENV`], which labkit's `App` runs every test app
//!   under) together with a `FOXGLOVE_CONFIG_DIR` outside the user's Foxglove settings folder
//!   ([`in_settings_tree`]) and not on a network drive ([`on_network`]). It is read once at
//!   start. Nothing a pipe client sends (its name, its `initialize`, any call) is looked at, so
//!   a client can't turn it on.
//! - It is off by default: a normal install has neither variable, and the marker alone (or on
//!   a folder in the user's settings) is refused and said in the log.
//! - It is said once in the log at start, without a path, a name or a secret.
//!
//! What must hold for the lab rule:
//!
//! - It grants what an outside tool may have for free
//!   (`hideout_contract::capability::tool_class` says `Free`) and the permissions in
//!   `LAB_PERMISSIONS`, nothing else. The list is what the lab scripts (`scripts/lab`, which
//!   connect as outside tools) ask for; `scripts/test_lab_permissions.py` holds the two
//!   together.
//! - It never grants a sensitive permission (`Permission::sensitive`) or `secrets`.
//!
//! The normal rule goes by the class of each permission
//! (`hideout_contract::capability::tool_class`):
//!
//! - a free permission is given;
//! - an ask permission is given only when the user allowed it to that app file in Settings
//!   ([`super::outside_apps`]);
//! - a never permission (key events, raw HID, any network, files, `secrets`, writes to a
//!   device's own facts, `apps.watch` and the app facts) is never given, whatever any list
//!   says.

use std::ffi::{OsStr, OsString};
use std::path::{Component, Path};

use foxglove_plugin_api::hideout::capability::{tool_class, Capability, ToolClass};
use foxglove_plugin_api::permission::Permission;

/// Which rule the pipe's approver follows in this run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipeRun {
    /// Every run but a lab run: the user's install.
    Normal,
    /// A lab run (see the module's words): a test app on its own settings folder.
    Lab,
}

/// What the start-up variables say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decided {
    /// No lab marker: a normal run, nothing to say.
    Normal,
    /// The marker and an own settings folder.
    Lab,
    /// The marker without what a lab run needs: a normal run, and the reason for the log.
    Refused(&'static str),
}

impl Decided {
    pub fn run(self) -> PipeRun {
        match self {
            Decided::Lab => PipeRun::Lab,
            Decided::Normal | Decided::Refused(_) => PipeRun::Normal,
        }
    }
}

/// `dir` is part of the user's Foxglove settings: the real settings folder `real`, the folder
/// that holds it (the settings tree), or anything inside either. Compared name by name,
/// ignoring case, after [`comparable`]. A folder that can't be compared counts as part of it:
/// what must hold is that only a folder known to be elsewhere is taken as a test's own.
pub fn in_settings_tree(dir: &Path, real: &Path) -> bool {
    let Some(dir) = comparable(dir) else {
        return true;
    };
    [Some(real), real.parent()]
        .into_iter()
        .flatten()
        .filter(|root| !root.as_os_str().is_empty())
        .any(|root| comparable(root).is_none_or(|root| dir.starts_with(&root)))
}

/// `path` as a list of names to compare: made absolute, its longest existing part resolved
/// (links, junctions, short names) with the rest put back, without the `\\?\` prefix, in lower
/// case. None when it can't be made absolute, or still holds a `..` after that.
fn comparable(path: &Path) -> Option<Vec<String>> {
    let absolute = std::path::absolute(path).ok()?;
    let resolved = absolute
        .ancestors()
        .find_map(|part| {
            let found = std::fs::canonicalize(part).ok()?;
            Some(found.join(absolute.strip_prefix(part).ok()?))
        })
        .unwrap_or(absolute);
    let text = resolved.to_string_lossy().to_lowercase();
    let plain = match text.strip_prefix(r"\\?\unc\") {
        Some(share) => format!(r"\\{share}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(&text).to_string(),
    };
    Path::new(&plain)
        .components()
        .map(|c| match c {
            Component::ParentDir => None,
            other => Some(other.as_os_str().to_string_lossy().into_owned()),
        })
        .collect()
}

/// `dir` is on a network drive, in any spelling: a share's path, or a mapped drive or link that
/// leads to one. Such a folder can't be compared with the user's own, so what must hold (#1449)
/// is that it makes no lab run for the pipe or the auto-install hook. A share's path is
/// refused by its spelling, without asking the network.
pub fn on_network(dir: &Path) -> bool {
    // Anything that starts like a share or a device path, but a long-form drive letter.
    let shared = |p: &Path| {
        let text = p.to_string_lossy().replace('/', r"\");
        if text.starts_with(r"\??\") {
            return true;
        }
        text.strip_prefix(r"\\").is_some_and(|rest| {
            let drive = rest.strip_prefix(r"?\").map(str::as_bytes);
            !drive.is_some_and(|d| d.len() >= 2 && d[0].is_ascii_alphabetic() && d[1] == b':')
        })
    };
    if shared(dir) {
        return true;
    }
    let Ok(absolute) = std::path::absolute(dir) else {
        return false;
    };
    shared(&absolute)
        || absolute
            .ancestors()
            .find_map(|part| std::fs::canonicalize(part).ok())
            .is_some_and(|found| shared(&found))
}

/// Why a folder in the user's own settings makes no lab run.
const IN_SETTINGS: &str = "FOXGLOVE_CONFIG_DIR is in your Foxglove settings folder";

/// Why a folder on a network drive makes no lab run.
const ON_NETWORK: &str = "FOXGLOVE_CONFIG_DIR is on a network drive";

/// The run, given the lab marker, `FOXGLOVE_CONFIG_DIR` and the user's real settings folder.
/// Anything short of all three reading as a lab run is a normal run.
pub fn decide(marker: Option<&OsStr>, config_dir: Option<&Path>, real: Option<&Path>) -> Decided {
    if marker != Some(OsStr::new("1")) {
        return Decided::Normal;
    }
    let Some(dir) = config_dir.filter(|d| !d.as_os_str().is_empty()) else {
        return Decided::Refused("FOXGLOVE_CONFIG_DIR isn't set");
    };
    let Some(real) = real else {
        return Decided::Refused("the real settings folder isn't known");
    };
    // Before any comparison, which would ask the network about the folder.
    if on_network(dir) {
        return Decided::Refused(ON_NETWORK);
    }
    if in_settings_tree(dir, real) {
        return Decided::Refused(IN_SETTINGS);
    }
    Decided::Lab
}

/// [`decide`] from this process's own environment, said once in the log. Called once, when the
/// pipe starts; the answer is kept for the run.
pub fn at_start() -> PipeRun {
    let marker: Option<OsString> = std::env::var_os(super::away::LAB_ENV);
    let config_dir = std::env::var_os("FOXGLOVE_CONFIG_DIR").map(std::path::PathBuf::from);
    let real =
        directories::ProjectDirs::from("", "", "Foxglove").map(|d| d.config_dir().to_path_buf());
    let decided = decide(marker.as_deref(), config_dir.as_deref(), real.as_deref());
    if let Some(line) = start_line(decided) {
        eprintln!("{line}");
    }
    decided.run()
}

/// What a lab run's start line says this build's pipe does with it.
#[cfg(feature = "lab-hooks")]
const LAB_RULE: &str =
    "this lab build grants outside tools the free permissions and the lab list without asking";

/// See the `lab-hooks` variant: every other build's words.
#[cfg(not(feature = "lab-hooks"))]
const LAB_RULE: &str = "this build has no lab rule, so outside tools get the normal rule";

/// The log line of a run, if it has one. No path, no client name, nothing secret.
pub fn start_line(decided: Decided) -> Option<String> {
    let lab = super::away::LAB_ENV;
    match decided {
        Decided::Normal => None,
        Decided::Lab => Some(format!(
            "Foxglove API: lab run ({lab}=1 and its own settings folder): {LAB_RULE}"
        )),
        Decided::Refused(why) => Some(format!(
            "Foxglove API: {lab}=1 is set but this isn't a lab run ({why}); outside tools get the normal rule"
        )),
    }
}

/// The class of a permission for an app outside Foxglove.
pub fn class(p: &Permission) -> ToolClass {
    tool_class(&Capability::Kept(p.clone()), None)
}

/// What an app that asked for `asked` is granted in `run`, where `allowed` is what the user
/// allowed to its file ([`super::outside_apps`]; the lab rule doesn't look at it). The one place
/// that decides it.
pub fn grant(run: PipeRun, asked: &[Permission], allowed: &[Permission]) -> Vec<Permission> {
    asked
        .iter()
        .filter(|p| match run {
            PipeRun::Normal => normal_allows(p, allowed),
            #[cfg(feature = "lab-hooks")]
            PipeRun::Lab => lab_allows(p),
            // No lab rule in this build.
            #[cfg(not(feature = "lab-hooks"))]
            PipeRun::Lab => normal_allows(p, allowed),
        })
        .cloned()
        .collect()
}

/// The normal rule (see the module's words).
fn normal_allows(p: &Permission, allowed: &[Permission]) -> bool {
    match class(p) {
        ToolClass::Free => true,
        ToolClass::Ask => allowed.contains(p),
        ToolClass::Never => false,
    }
}

/// What the lab scripts ask for beyond the free permissions, as the contract spells them. Each
/// entry is granted as written: nothing wider or narrower comes with it. A lab case that needs
/// more adds it here and in `scripts/lab/labkit.py` (`LAB_PERMISSIONS`).
#[cfg(feature = "lab-hooks")]
const LAB_PERMISSIONS: &[&str] = &[
    "devices.read",
    "facts.read:*",
    "facts.read:mic.*",
    "audio.inputs.read",
    "audio.inputs.mute",
    "lighting.write",
    "art.write",
    "app.windows",
];

/// The lab rule: what the lab scripts need to drive a test app that nobody answers for. The
/// free permissions and [`LAB_PERMISSIONS`], never a sensitive one.
#[cfg(feature = "lab-hooks")]
fn lab_allows(p: &Permission) -> bool {
    !p.sensitive()
        && (class(p) == ToolClass::Free
            || LAB_PERMISSIONS.contains(&String::from(p.clone()).as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn perms(texts: &[&str]) -> Vec<Permission> {
        texts
            .iter()
            .map(|t| Permission::try_from(t.to_string()).unwrap_or_else(|e| panic!("{t}: {e}")))
            .collect()
    }

    fn texts(granted: &[Permission]) -> Vec<String> {
        granted.iter().cloned().map(String::from).collect()
    }

    /// One of every kind of permission a tool can ask for.
    const EVERY: &[&str] = &[
        "facts.read:*",
        "facts.read:mic.*",
        "facts.write:media.*",
        "devices.read",
        "lighting.write",
        "behaviors.invoke",
        "screens.write",
        "art.write",
        "key.events",
        "hid.raw",
        "profiles.write",
        "focus.write",
        "net",
        "net.connect:example.com:443",
        "net.listen:udp:127.0.0.1:9000",
        "net.listen:tcp:127.0.0.1:9000",
        "files",
        "audio.inputs.read",
        "audio.inputs.mute",
        "secrets",
        "app.windows",
        "wallpaper.control",
        "apps.watch:example.exe",
        "facts.read:apps.*",
    ];

    const SENSITIVE: &[&str] = &["key.events", "hid.raw", "net"];

    /// The free permissions among [`EVERY`] and a few more: given whatever the user allowed.
    const FREE: &[&str] = &[
        "devices.read",
        "facts.read:keyboard.connected",
        "facts.read:keyboard.lighting.*",
        "facts.read:volume.*",
        "facts.read:mic.state",
    ];

    /// What is never given, whatever a list says.
    const NEVER: &[&str] = &[
        "key.events",
        "hid.raw",
        "net",
        "net.connect:example.com:443",
        "net.listen:udp:127.0.0.1:9000",
        "net.listen:tcp:127.0.0.1:9000",
        "files",
        "secrets",
        "apps.watch:example.exe",
        "facts.read:apps.*",
    ];

    /// The normal rule over every kind of permission (#1449): a free one is given, an ask one
    /// only when the user allowed that very permission, a never one not even then. The order
    /// asked is kept.
    #[test]
    fn a_normal_run_gives_the_free_ones_the_allowed_asks_and_never_the_rest() {
        let mut asked = perms(EVERY);
        for p in perms(FREE) {
            if !asked.contains(&p) {
                asked.push(p);
            }
        }
        let free: Vec<String> = texts(&asked)
            .into_iter()
            .filter(|t| FREE.contains(&t.as_str()))
            .collect();
        // Nothing allowed: the free ones alone.
        assert_eq!(texts(&grant(PipeRun::Normal, &asked, &[])), free);
        // Everything "allowed", never ones included: all but the never ones.
        let want: Vec<String> = texts(&asked)
            .into_iter()
            .filter(|t| !NEVER.contains(&t.as_str()))
            .collect();
        assert_eq!(texts(&grant(PipeRun::Normal, &asked, &asked)), want);
        // Each ask one is given by its own permission and by no other.
        for p in &asked {
            let text = String::from(p.clone());
            let ask = !FREE.contains(&text.as_str()) && !NEVER.contains(&text.as_str());
            assert_eq!(class(p) == ToolClass::Ask, ask, "{text}");
            assert_eq!(
                class(p) == ToolClass::Never,
                NEVER.contains(&text.as_str()),
                "{text}"
            );
            if ask {
                let one = std::slice::from_ref(p);
                assert!(grant(PipeRun::Normal, one, &[]).is_empty(), "{text}");
                assert_eq!(grant(PipeRun::Normal, one, one), one, "{text}");
                let others: Vec<Permission> = asked.iter().filter(|o| *o != p).cloned().collect();
                assert!(grant(PipeRun::Normal, one, &others).is_empty(), "{text}");
            }
        }
        // Allowing what wasn't asked gives nothing more.
        assert!(grant(PipeRun::Normal, &[], &asked).is_empty());
    }

    /// A build without the `lab-hooks` feature (every release) has no lab rule (#1449): whatever
    /// is asked, a lab run is granted what a normal run is, the build mark says `off`, and the
    /// start line says there is no lab rule.
    #[cfg(not(feature = "lab-hooks"))]
    #[test]
    fn a_release_build_has_no_lab_arm() {
        let every = perms(EVERY);
        for p in &every {
            let one = std::slice::from_ref(p);
            for allowed in [&[][..], one] {
                assert_eq!(
                    grant(PipeRun::Lab, one, allowed),
                    grant(PipeRun::Normal, one, allowed),
                    "{}",
                    String::from(p.clone())
                );
            }
        }
        assert_eq!(
            grant(PipeRun::Lab, &every, &[]),
            grant(PipeRun::Normal, &every, &[])
        );
        assert!(crate::foxglove::build_mark::BUILD_MARK.ends_with("lab=off"));
        let line = start_line(Decided::Lab).unwrap();
        assert!(line.contains("this build has no lab rule"), "{line}");
    }

    /// A lab build's lab rule is the free permissions and the list, exactly (#1449): `secrets`,
    /// every sensitive permission and every other one are left out. The build mark says `on`.
    #[cfg(feature = "lab-hooks")]
    #[test]
    fn a_lab_run_grants_the_free_permissions_and_the_list_exactly() {
        // Free ones, and fact patterns that are neither free nor listed.
        let more = [
            "facts.read:keyboard.connected",
            "facts.read:keyboard.lighting.*",
            "facts.read:volume.*",
            "facts.read:mic.state",
            "facts.read:keyboard.*",
            "facts.read:focus.*",
            "facts.read:mic.name",
        ];
        let asked: Vec<&str> = EVERY.iter().chain(&more).copied().collect();
        assert_eq!(
            texts(&grant(PipeRun::Lab, &perms(&asked), &[])),
            [
                "facts.read:*",
                "facts.read:mic.*",
                "devices.read",
                "lighting.write",
                "art.write",
                "audio.inputs.read",
                "audio.inputs.mute",
                "app.windows",
                "facts.read:keyboard.connected",
                "facts.read:keyboard.lighting.*",
                "facts.read:volume.*",
                "facts.read:mic.state",
            ]
        );
        for refused in ["secrets", "behaviors.invoke", "profiles.write"]
            .iter()
            .chain(SENSITIVE)
        {
            // Not even one the user had allowed: the lab rule is its list.
            let one = perms(&[refused]);
            assert!(grant(PipeRun::Lab, &one, &one).is_empty(), "{refused}");
        }
        // Every entry of the list is a permission, and none of them is sensitive.
        assert!(perms(LAB_PERMISSIONS).iter().all(|p| !p.sensitive()));
        assert!(crate::foxglove::build_mark::BUILD_MARK.ends_with("lab=on"));
        let line = start_line(Decided::Lab).unwrap();
        assert!(!line.contains("no lab rule"), "{line}");
    }

    /// A lab build uses the lab rule in a lab run only: nothing set, a settings folder alone,
    /// the marker alone or the marker on the user's own settings all get the normal rule.
    #[cfg(feature = "lab-hooks")]
    #[test]
    fn a_lab_build_outside_a_lab_run_follows_the_normal_rule() {
        let one = Some(OsStr::new("1"));
        let real = Path::new("C:/Users/someone/AppData/Roaming/Foxglove/config");
        let own = Path::new("C:/Temp/foxglove-lab-x");
        let every = perms(EVERY);
        let normal = grant(PipeRun::Normal, &every, &[]);
        for decided in [
            decide(None, None, Some(real)),
            decide(None, Some(own), Some(real)),
            decide(one, None, Some(real)),
            decide(one, Some(real), Some(real)),
            decide(one, Some(Path::new(r"\\server\share\lab")), Some(real)),
        ] {
            assert_eq!(grant(decided.run(), &every, &[]), normal, "{decided:?}");
        }
        // With both, the lab rule: not what the normal rule gives.
        let lab = decide(one, Some(own), Some(real));
        assert_ne!(grant(lab.run(), &every, &[]), normal);
    }

    /// No run grants a sensitive permission, a lab run included, whatever else is asked with it.
    #[test]
    fn no_run_grants_a_sensitive_permission() {
        for run in [PipeRun::Normal, PipeRun::Lab] {
            let sensitive = perms(SENSITIVE);
            assert!(grant(run, &sensitive, &sensitive).is_empty(), "{run:?}");
            let every = perms(EVERY);
            let granted = grant(run, &every, &every);
            assert!(granted.iter().all(|p| !p.sensitive()), "{run:?}");
        }
        // The list above is the whole sensitive set.
        for p in perms(EVERY) {
            let text = String::from(p.clone());
            assert_eq!(p.sensitive(), SENSITIVE.contains(&text.as_str()), "{text}");
        }
    }

    /// A lab run needs the marker as exactly `1` and a settings folder of its own; anything else
    /// is a normal run.
    #[test]
    fn a_lab_run_needs_the_marker_and_its_own_folder() {
        let s = OsStr::new;
        let real = Path::new("C:/Users/someone/AppData/Roaming/Foxglove/config");
        let own = Path::new("C:/Temp/foxglove-lab-x");
        // Off by default: nothing set, or the folder alone (a test run that isn't a lab run).
        assert_eq!(decide(None, None, Some(real)), Decided::Normal);
        assert_eq!(decide(None, Some(own), Some(real)), Decided::Normal);
        for marker in ["", "0", "true", "yes", "11", " 1"] {
            let d = decide(Some(s(marker)), Some(own), Some(real));
            assert_eq!(d, Decided::Normal, "{marker:?}");
        }
        // The marker alone, or on a folder in the user's settings, is refused.
        for dir in [
            None,
            Some(Path::new("")),
            Some(real),
            Some(Path::new(
                "c:/users/someone/appdata/roaming/foxglove/CONFIG",
            )),
            Some(Path::new("C:/Users/someone/AppData/Roaming/Foxglove")),
            Some(Path::new(
                "C:/Users/someone/AppData/Roaming/Foxglove/config/lab",
            )),
        ] {
            let d = decide(Some(s("1")), dir, Some(real));
            assert!(matches!(d, Decided::Refused(_)), "{dir:?}");
            assert_eq!(d.run(), PipeRun::Normal, "{dir:?}");
        }
        assert!(matches!(
            decide(Some(s("1")), Some(own), None),
            Decided::Refused(_)
        ));
        // Both together.
        let d = decide(Some(s("1")), Some(own), Some(real));
        assert_eq!(d, Decided::Lab);
        assert_eq!(d.run(), PipeRun::Lab);
        assert_eq!(Decided::Normal.run(), PipeRun::Normal);
    }

    /// An empty folder of this test's own under the temp folder, removed when dropped.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = crate::scratch::temp_dir()
                .join(format!("foxglove-pipe-run-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("a temp folder");
            Scratch(dir)
        }

        /// A stand-in for the real settings folder, `Foxglove/config`, made on disk if asked.
        fn real(&self, made: bool) -> std::path::PathBuf {
            let real = self.0.join("Foxglove").join("config");
            if made {
                std::fs::create_dir_all(&real).expect("a stand-in settings folder");
            }
            real
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The settings folder, the tree that holds it and everything inside are the user's,
    /// whether or not the folders are there yet, however the path is written.
    #[test]
    fn everything_in_the_settings_tree_is_the_users() {
        for made in [true, false] {
            let scratch = Scratch::new(if made { "made" } else { "missing" });
            let real = scratch.real(made);
            let tree = real.parent().unwrap().to_path_buf();
            let trailing = |p: &Path| {
                let mut s = p.as_os_str().to_os_string();
                s.push(std::path::MAIN_SEPARATOR_STR);
                std::path::PathBuf::from(s)
            };
            let upper = |p: &Path| {
                let below = p.strip_prefix(&scratch.0).unwrap();
                scratch.0.join(below.to_string_lossy().to_uppercase())
            };
            for dir in [
                real.clone(),
                tree.clone(),
                // Inside, one and three deep, and beside the real folder inside the tree.
                real.join("lab"),
                real.join("a").join("b").join("c"),
                tree.join("lab"),
                // Case alone, a trailing separator alone, and both.
                upper(&real),
                upper(&tree),
                trailing(&real),
                trailing(&tree),
                trailing(&upper(&real)),
                trailing(&upper(&tree)),
                // A way round through `..` and `.`.
                tree.join("config").join("..").join("config"),
                real.join(".").join("lab"),
            ] {
                // Off Windows `..` after a folder that isn't there can't be resolved: refused too.
                assert!(in_settings_tree(&dir, &real), "{made} {dir:?}");
            }
        }
    }

    /// A folder beside the tree is somebody else's, names that only start alike included.
    #[test]
    fn a_folder_beside_the_settings_tree_is_not_the_users() {
        let scratch = Scratch::new("beside");
        let real = scratch.real(true);
        std::fs::create_dir_all(scratch.0.join("other")).unwrap();
        for dir in [
            scratch.0.join("lab"),
            scratch.0.join("lab").join("config"),
            scratch.0.join("Foxglove-lab"),
            scratch.0.join("Foxglovex").join("config"),
            scratch.0.join("other").join("..").join("lab"),
            // The folder above the tree isn't in it.
            scratch.0.clone(),
        ] {
            assert!(!in_settings_tree(&dir, &real), "{dir:?}");
        }
    }

    /// A relative path is read from the current folder; one that can't be read at all is refused.
    #[test]
    fn a_relative_or_unreadable_folder_is_compared_or_refused() {
        // Nothing is made: the names alone are compared.
        let name = format!("foxglove-no-such-{}", std::process::id());
        let here = std::env::current_dir().unwrap();
        let real = here.join(&name).join("Foxglove").join("config");
        let relative = Path::new(&name).join("Foxglove");
        assert!(in_settings_tree(&relative, &real));
        assert!(in_settings_tree(&relative.join("config").join("x"), &real));
        assert!(!in_settings_tree(&Path::new(&name).join("lab"), &real));
        assert!(in_settings_tree(Path::new(""), &real));
    }

    /// A junction into the settings tree is the folder it leads to.
    #[cfg(windows)]
    #[test]
    fn a_junction_into_the_settings_tree_is_in_it() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let scratch = Scratch::new("junction");
        let real = scratch.real(true);
        let link = scratch.0.join("elsewhere");
        // `mklink /J` needs no admin rights; cmd reads `/` as a switch, so backslashes only.
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(real.parent().unwrap())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .expect("cmd");
        assert!(made.status.success(), "mklink failed: {made:?}");
        let inside = [link.clone(), link.join("config"), link.join("not-yet")];
        let found: Vec<bool> = inside.iter().map(|d| in_settings_tree(d, &real)).collect();
        // The link first, so removing the scratch folder never follows it.
        std::fs::remove_dir(&link).expect("remove the junction");
        assert_eq!(found, [true, true, true]);
    }

    /// A folder on a network drive makes no lab run (#1449), however the share is written; a
    /// drive letter's long form is no share.
    #[test]
    fn a_folder_on_a_network_drive_is_never_a_lab_run() {
        let real = Path::new("C:/Users/someone/AppData/Roaming/Foxglove/config");
        for dir in [
            r"\\server\share\lab",
            r"\\localhost\C$\Users\someone\AppData\Roaming\Foxglove\config",
            r"\\127.0.0.1\c$\lab",
            "//server/share/lab",
            r"\/server\share",
            r"\\?\UNC\server\share\lab",
            r"\??\UNC\server\share\lab",
            r"\\.\UNC\server\share\lab",
            r"\\?\Volume{00000000-0000-0000-0000-000000000000}\lab",
        ] {
            let dir = Path::new(dir);
            assert!(on_network(dir), "{dir:?}");
            let d = decide(Some(OsStr::new("1")), Some(dir), Some(real));
            assert_eq!(d, Decided::Refused(ON_NETWORK), "{dir:?}");
            assert_eq!(d.run(), PipeRun::Normal);
        }
        for dir in [r"C:\Temp\lab", r"\\?\C:\Temp\lab", "relative/lab"] {
            assert!(!on_network(Path::new(dir)), "{dir:?}");
        }
        // The real %TEMP%: a path to look at, nothing made.
        assert!(!on_network(&std::env::temp_dir()));
    }

    /// A normal run says nothing; a lab run and a refused marker say one line each, and no line
    /// carries a path.
    #[test]
    fn the_start_line_says_a_lab_run_once_and_names_no_path() {
        assert_eq!(start_line(Decided::Normal), None);
        let lab = start_line(Decided::Lab).unwrap();
        assert!(lab.contains("lab run") && lab.contains("FOXGLOVE_APP_OK=1"));
        let refused = start_line(Decided::Refused("FOXGLOVE_CONFIG_DIR isn't set")).unwrap();
        assert!(refused.contains("isn't a lab run") && refused.contains("normal rule"));
        let inside = start_line(Decided::Refused(IN_SETTINGS)).unwrap();
        let shared = start_line(Decided::Refused(ON_NETWORK)).unwrap();
        for line in [lab, refused, inside, shared] {
            assert!(!line.contains('\\') && !line.contains(":/"), "{line}");
            assert_eq!(line.lines().count(), 1);
        }
    }
}
