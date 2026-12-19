// SPDX-License-Identifier: MIT
//! Hideout's module registry (H2.2, #933), written from `docs/hideout-contract.md` v1.1.
//!
//! - [`trust`]: the Hideout root chain, user anchors and catalogs (§12, §13.6)
//! - [`inventory`]: `inventory.json`, grants and `seen` (§7.3, §6.4)
//! - [`hub_config`]: `hideout.toml`, enabled state, sources and anchors (§7.3, §13.4)
//! - [`Registry`]: installs into versioned folders (§7.2), enables, and checks the catalog and
//!   every file before each launch (§12.5, §12.6); tracks what runs.
//! - [`catalogs`]: accepted catalogs saved per source and loaded at open; fetching a source
//!   once (§2.3, §12.4, §13.4, #1049).
//! - [`lab`]: lab mode, the first-party modules of `<config>\lab-modules\` in a lab hub only
//!   (#1001, docs/hideout-lab.md).
//!
//! A signature proves where files came from and never grants a permission (§6.5): installing
//! puts a module's permissions in `pending_permissions`, and only [`Registry::approve_listed`] grants.
//! Nothing here starts a process or opens a window.

pub mod app_data;
pub mod app_switches;
pub mod catalogs;
pub mod dev_folder;
pub mod drive;
pub mod hub_config;
/// The installed ids for the hub's change watch (#1012.4).
pub mod installed;
pub mod inventory;
pub mod keyboard;
pub mod lab;
pub mod launch_button;
pub mod one_run;
pub mod permission;
pub mod sync_root;
pub mod tools;
pub mod trust;

#[cfg(test)]
#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use foxglove_plugin_trust::hash_dir;
use hideout_contract::config::Anchor;
use hideout_contract::module::{read_dir, Context, Module, Visibility};
use hideout_contract::{Error, ErrorId, Version};

use hub_config::HubConfig;
use inventory::{Installed, Inventory, ADOPTED, LAB, SIDELOAD};
use lab::LabMode;
use trust::{verify_catalog, verify_root, Accepted, Signer, TrustSet, ROOT_ANCHOR};

/// The folder under a module version that holds its own data, never hashed (§7.3).
pub const DATA_DIR: &str = "data";
/// At most this many versions of a module are kept (§7.2).
pub const MAX_VERSIONS: usize = 2;

/// Whether unsigned sideload (§12.6) is on in this process's environment: `HIDEOUT_DEV_UNSIGNED=1`
/// or the legacy `FOXGLOVE_DEV_UNSIGNED_PLUGINS=1`. This gates only installing and launching a
/// module that is in no catalog; it never turns on the dev-folder path ([`dev_folders_from_env`]).
/// Without the `lab-switches` feature (the installed build) the environment is not read: off.
#[cfg(feature = "lab-switches")]
pub fn dev_unsigned_from_env() -> bool {
    ["HIDEOUT_DEV_UNSIGNED", "FOXGLOVE_DEV_UNSIGNED_PLUGINS"]
        .iter()
        .any(|v| std::env::var(v).is_ok_and(|s| s == "1"))
}

/// [`dev_unsigned_from_env`] in a build without `lab-switches`: always off.
#[cfg(not(feature = "lab-switches"))]
pub fn dev_unsigned_from_env() -> bool {
    false
}

/// Whether the dev-folder path (running a module from a dev folder, the dev chip) is on in this
/// process's environment: `HIDEOUT_DEV_MODE=1` and nothing else (the user's own switch,
/// [`HubConfig::dev_on`], turns the path on too). `HIDEOUT_DEV_UNSIGNED` and the
/// legacy Foxglove variable never turn it on. Anything but exactly `1` is off (fail closed).
/// Without the `lab-switches` feature (the installed build) the environment is not read: off.
#[cfg(feature = "lab-switches")]
pub fn dev_folders_from_env() -> bool {
    std::env::var("HIDEOUT_DEV_MODE").is_ok_and(|s| s == "1")
}

/// [`dev_folders_from_env`] in a build without `lab-switches`: always off.
#[cfg(not(feature = "lab-switches"))]
pub fn dev_folders_from_env() -> bool {
    false
}

/// Why [`secrets_addition`] can't say which addition of an app the hub holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoAddition {
    /// The saved list of apps holds no such app.
    NotListed,
    /// The saved list of apps could not be read (the reason, for the log).
    ListNotRead(String),
}

impl std::fmt::Display for NoAddition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoAddition::NotListed => f.write_str("not in the list of apps"),
            NoAddition::ListNotRead(why) => write!(f, "the list of apps can't be read: {why}"),
        }
    }
}

/// Which addition of app `id` the hub folder `home` holds right now ([`Installed::addition`]),
/// for the names of its saved secrets. `Ok(None)`: an app added before additions were
/// recorded, or a lab module. An error means no saved secret may be read or written for `id`.
/// It reads the saved file only and writes nothing.
pub fn secrets_addition(home: &Path, id: &str) -> Result<Option<String>, NoAddition> {
    let inventory = Inventory::load(&home.join("inventory.json"))
        .map_err(|e| NoAddition::ListNotRead(e.to_string()))?;
    match inventory.modules.get(id).filter(|m| m.source != LAB) {
        Some(m) => Ok(m.addition.clone()),
        // A lab module is in memory only: its folder is what adds it.
        None if lab::lab_mode_from_env(home) == LabMode::On
            && LabMode::modules_dir(home).join(id).is_dir() =>
        {
            Ok(None)
        }
        None => Err(NoAddition::NotListed),
    }
}

/// Whether the saved list of apps of the hub folder `home` holds `id`, read from
/// `inventory.json` alone. None: it can't be read, or is in a format this hub doesn't know. A
/// missing file is an empty list. It writes nothing.
pub fn listed_now(home: &Path, id: &str) -> Option<bool> {
    let saved = Inventory::load(&home.join("inventory.json")).ok()?;
    (saved.format == inventory::FORMAT).then(|| saved.modules.contains_key(id))
}

/// Which app a record lists, as an add or a go-back decides from it: when it differs at the
/// save, another writer listed something else meanwhile and nothing is saved.
#[derive(PartialEq)]
struct ListedAs {
    version: String,
    source: String,
    addition: Option<String>,
}

/// [`ListedAs`] of `record`; none for no record, and for a lab entry.
fn listed_as(record: Option<&Installed>) -> Option<ListedAs> {
    record.filter(|o| o.source != LAB).map(|o| ListedAs {
        version: o.version.clone(),
        source: o.source.clone(),
        addition: o.addition.clone(),
    })
}

/// A value no earlier addition of any app had: the clock and this process under an OS-seeded
/// hash.
fn new_addition() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::BuildHasher;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let n = RandomState::new().hash_one((now, std::process::id()));
    format!("{n:016x}")
}

/// How the caller sets the values saved earlier under an app's id aside, to names no app is
/// handed: the id, and the addition whose values stay. The registry asks before the list of
/// apps or an app's file names a different app under the id, and registers nothing when it
/// fails. The registry holds no secret store: the router's `set_aside_secrets` does it.
pub type SetAside<'a> = &'a dyn Fn(&str, &str) -> Result<(), String>;

/// The two developer switches, kept apart on purpose: neither implies the other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DevFlags {
    /// Unsigned sideload: a module in no catalog may install and run (§12.6).
    pub unsigned: bool,
    /// Dev folders: a module run from a folder the user marked vouches for itself (dev_folder).
    pub folders: bool,
}

impl DevFlags {
    /// Both switches off.
    pub const OFF: DevFlags = DevFlags {
        unsigned: false,
        folders: false,
    };

    /// What this process's environment says: what the hub and the supervisor use.
    pub fn from_env() -> DevFlags {
        DevFlags {
            unsigned: dev_unsigned_from_env(),
            folders: dev_folders_from_env(),
        }
    }

    /// Both switches set to `on`. For tests; production reads [`DevFlags::from_env`].
    pub fn both(on: bool) -> DevFlags {
        DevFlags {
            unsigned: on,
            folders: on,
        }
    }
}

/// The catalog entry an installed copy is judged by ([`Registry::own_entry`]).
#[derive(Debug)]
pub enum Own<'a> {
    /// An adopted, sideload or lab app: no catalog entry applies, whatever one may list.
    NoCatalog,
    /// The entry in the app's own source and anchor with exactly the installed files.
    Vouched(&'a trust::Entry),
    /// A catalog app with no such entry now, or a revoked one: `why` is the refusal.
    Missing { why: Error },
}

/// The previous version kept of an app ([`Registry::kept_previous`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kept {
    /// Can be gone back to.
    Usable(String),
    /// The app's own source no longer lists it, or was removed from `hideout.toml`.
    Unlisted(String),
    /// Its source is configured but no list of it is loaded
    /// ([`Registry::list_not_loaded`]): nothing can be said about the version now.
    Unchecked(String),
    /// Not offered for another reason: not a catalog app, revoked, or its folder is gone.
    Unusable(String),
}

/// Why a registry step failed: a §15 check, or the file system.
#[derive(Debug)]
pub enum Failure {
    Check(Error),
    Io(io::Error),
    NotInstalled(String),
    Disabled(String),
    /// The step would overwrite or remove the version that runs (§7.2).
    Running(String),
    /// A catalog source couldn't be read: not configured, offline, no root key (#1049).
    Source(String),
    /// Secrets saved earlier under this id couldn't be set aside ([`SetAside`]), so the app
    /// was not registered.
    SecretsNotSetAside(String),
    /// Secrets saved earlier under this id were set aside, but the list of apps couldn't be
    /// saved then, so the app was not registered.
    SecretsAsideNotSaved(String),
}

impl Failure {
    /// The §15 id, when the failure is a contract check.
    pub fn id(&self) -> Option<&'static str> {
        match self {
            Failure::Check(e) => Some(e.id()),
            _ => None,
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Failure::Check(e) => write!(f, "{e}"),
            Failure::Io(e) => write!(f, "{e}"),
            Failure::NotInstalled(id) => write!(f, "{id} is not installed"),
            Failure::Disabled(id) => write!(f, "{id} is off"),
            Failure::Running(id) => write!(f, "{id} is running"),
            Failure::Source(why) => write!(f, "{why}"),
            Failure::SecretsNotSetAside(id) => write!(
                f,
                "{id}: secrets saved earlier were not set aside, so it was not registered"
            ),
            Failure::SecretsAsideNotSaved(id) => write!(
                f,
                "{id}: secrets saved earlier were set aside, but the list of apps was not \
                 saved, so it was not registered"
            ),
        }
    }
}

impl std::error::Error for Failure {}

impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        Failure::Check(e)
    }
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Failure::Io(e)
    }
}

/// A module's state as the registry sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    NotInstalled,
    Off,
    Enabled,
    Running,
}

/// What a launch may start, after the checks passed.
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub id: String,
    pub version: String,
    pub dir: PathBuf,
    pub run: Option<Vec<String>>,
    pub granted: Vec<String>,
    /// `[activation] on` (§4.6), default `["enable"]`.
    pub activation: Vec<String>,
    /// A legacy `transport = "stdio"` plugin, bridged by the hub (§8.2).
    pub stdio: bool,
}

/// A running version that an accepted catalog revoked (§12.4): the hub stops it, ends the
/// leases it holds with reason `"revoked"` and publishes `module.<id>.revoked` (§7.8, v1.6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revoked {
    pub id: String,
    pub version: String,
    /// The catalog's `reason`, as the publisher wrote it (may be empty).
    pub reason: String,
}

pub struct Registry {
    /// A test's step for the next save ([`Registry::at_next_save`]).
    #[cfg(feature = "test-probes")]
    next_save: Option<Box<dyn FnOnce() + Send>>,
    /// A test's step for the end of the next hold ([`Registry::at_next_release`]).
    #[cfg(feature = "test-probes")]
    next_release: Option<Box<dyn FnOnce() + Send>>,
    home: PathBuf,
    /// How long a save waits for a held `hideout.toml` before it is refused as busy
    /// ([`Registry::with_hub_wait`]).
    hub_wait: std::time::Duration,
    pub inventory: Inventory,
    pub hub: HubConfig,
    pub trust: TrustSet,
    /// id to the running version.
    running: BTreeMap<String, String>,
    /// Unsigned sideload is on (`HIDEOUT_DEV_UNSIGNED`): gates sideload install and launch only.
    pub dev_unsigned: bool,
    /// The dev-folder path is on, as read at open (`[dev] on` in `hideout.toml`, or
    /// `HIDEOUT_DEV_MODE`): gates dev folders only, never sideload. Ask
    /// [`Registry::dev_folders_on`], which also sees a switch turned off since.
    pub dev_folders: bool,
    /// The process turned the dev-folder path on itself ([`DevFlags::folders`]), whatever the
    /// file says.
    dev_forced: bool,
    /// The disk and cloud-sync questions the dev-folder checks ask (the system's, unless a test
    /// sets fakes with `Registry::with_dev_probes`, behind the `test-probes` feature).
    pub(crate) probes: dev_folder::DevProbes,
    /// The Windows folder, as the system reports it ([`one_run::system_windows_folder`]): an
    /// app whose program is inside it gets a one-run OK (#1452). A test sets another with
    /// `Registry::set_windows_folder`, behind the `test-probes` feature.
    pub(crate) windows_folder: Option<String>,
    /// The app whose start this registry counted as the one its one-run OK is for
    /// ([`Registry::keep_followed`]). Held in memory only, never read from a file: a start is
    /// the counted one only for the registry that wrote the count down.
    pub(crate) counted_start: Option<String>,
    /// The API a legacy `plugin.toml` is checked against (§4.10): the Foxglove plugin API
    /// (`foxglove_plugin_api::API_VERSION`, what `plugin-host` serves), not the hub's version.
    pub legacy_api: Version,
    /// Lab mode (#1001): the modules of `<home>\lab-modules\` are loaded, in memory only.
    pub lab: bool,
    /// One line per lab module folder: loaded, or why not. For the hub's log.
    pub lab_report: Vec<String>,
    /// Lab mode only: `lab-withdrawn.json`, the lab's stand-in for a catalog revocation of a
    /// lab module (#1026, [`lab::LAB_WITHDRAWN_FILE`]).
    lab_withdrawn: BTreeMap<String, lab::LabWithdrawn>,
    /// The Hideout root's public key root-anchored catalogs verify against (§12.2):
    /// [`trust::PINNED_ROOT_KEY`] unless a test sets another.
    pub root_key: Option<String>,
    /// The accepted `root.json` and its signature, stored with each root-anchored catalog.
    root_file: Option<(String, String)>,
    /// One line per source whose stored catalog was read at open: loaded, or why not. For the
    /// hub's log (#1049).
    pub catalog_report: Vec<String>,
    /// Per source: the sequence and accepted time of the catalog this registry verified and
    /// uses (loaded at open or accepted since). Copy diagnostics reads only this (#1049).
    accepted_info: BTreeMap<String, catalogs::CatalogInfo>,
}

/// An adopted module's program: its absolute `run[0]`.
pub(crate) fn adopted_exe(m: &Module) -> Result<PathBuf, Failure> {
    match m.run.as_ref().and_then(|r| r.first()) {
        Some(r) => Ok(PathBuf::from(r)),
        None => Err(Error::new(ErrorId::ManifestRun, "run is required").into()),
    }
}

pub(crate) fn not_found(exe: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("{} was not found", exe.display()),
    )
}

/// Whether `path` is `base` or below it (case-insensitive, either slash).
fn under(path: &Path, base: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    let (p, b) = (norm(path), norm(base));
    p == b || p.starts_with(&format!("{b}\\"))
}

/// The canonical folder a sideload comes from (verbatim prefix stripped, links resolved); none
/// when it cannot be resolved, which fails closed: the next sideload install re-asks.
fn canonical_folder(folder: &Path) -> Option<String> {
    keyboard::canonical_path(folder).ok()
}

/// An entry's carried grants after an origin change (trust model F1/F2): everything granted goes
/// back to the user's choice (`last_choice`, asked again as pending), the binding and the
/// follow-folder keep are dropped and the keyboard grant is void. Only narrows.
fn void_carried(o: &mut Installed, now: &str) {
    let old = std::mem::take(&mut o.granted);
    if !old.is_empty() {
        o.last_choice = old;
    }
    o.bound = None;
    o.one_run = None;
    if let Some(k) = o
        .keyboard
        .as_mut()
        .filter(|k| k.state == keyboard::GrantState::On)
    {
        k.state = keyboard::GrantState::Void;
        k.sha256.clear();
        k.reason = Some(keyboard::VoidReason::Other);
        k.at = now.into();
    }
}

fn hash_files(dir: &Path) -> io::Result<BTreeMap<String, String>> {
    // The app's own folders (data, settings*, in any letter case) are never part of the signed
    // files, so what Remove keeps and an install carries over does not fail the launch check.
    let mut skip = vec![DATA_DIR.to_string()];
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if is_kept_dir(&e) {
                skip.push(e.file_name().to_string_lossy().into_owned());
            }
        }
    }
    let skip: Vec<&str> = skip.iter().map(String::as_str).collect();
    hash_dir(dir, &skip)
}

/// Copies an archive's folder into `to`. The app's own folders (data, settings*) are never
/// taken from an archive: only the installer's own carry creates them, so nothing unsigned
/// there can become an app's config.
fn copy_payload(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        if is_kept_dir(&entry) {
            continue;
        }
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            hideout_acl::copy_flushed(&entry.path(), &target)?;
        }
    }
    Ok(())
}

/// A top-level entry with a kept name that is a folder or a link (a file of that name is
/// ordinary payload and is hashed).
fn is_kept_dir(e: &std::fs::DirEntry) -> bool {
    is_kept(&e.file_name()) && e.file_type().is_ok_and(|t| t.is_dir() || t.is_symlink())
}

fn copy_dir(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            hideout_acl::copy_flushed(&entry.path(), &target)?;
        }
    }
    Ok(())
}

impl Registry {
    /// Opens the registry in `home` (it holds `inventory.json`, `hideout.toml` and `modules\`)
    /// and loads each source's stored catalog ([`Registry::load_catalogs`], #1049).
    ///
    /// `dev_mode` sets both developer switches at once ([`DevFlags::both`]); it is for tests.
    /// The hub and the supervisor use [`Registry::open_from_env`] or [`Registry::open_with`].
    pub fn open(home: &Path, dev_mode: bool) -> Result<Registry, Failure> {
        Registry::open_with(home, DevFlags::both(dev_mode))
    }

    /// [`Registry::open`] with each developer switch given on its own.
    pub fn open_with(home: &Path, dev: DevFlags) -> Result<Registry, Failure> {
        let mut reg = Registry::open_bare(home, dev)?;
        // Dev mode off ends every dev-folder enrolment (trust model §4: leaving dev mode is a
        // full re-ask), and so does a folder that is no longer listed (a hand edit of
        // hideout.toml is the only way to remove one today). Turning it back on or re-listing
        // the folder then carries nothing until a new Allow. Fail closed: the identity is gone
        // in memory even if the write fails (logged), and an unreadable list ends them all.
        let ended = if !reg.dev_folders {
            reg.end_dev_enrolments(|_| true)
        } else {
            let listed = reg.dev_folders();
            reg.end_dev_enrolments(|enrolled| {
                !listed.iter().any(|f| keyboard::same_path(f, enrolled))
            })
        };
        if let Err(e) = ended {
            log::warn!("could not save the end of a dev-folder enrolment: {e:?}");
        }
        reg.load_catalogs(&foxglove_plugin_trust::now_utc());
        Ok(reg)
    }

    /// [`Registry::open_from_env`] for a caller that only reads what is installed (an app's
    /// manifest, whether it is a lab app): no stored catalogs are loaded and no dev-folder
    /// enrolment is ended, so nothing is written and it is cheap enough for a click.
    pub fn open_to_read_from_env(home: &Path) -> Result<Registry, Failure> {
        let mut reg = Registry::open_bare(home, DevFlags::from_env())?;
        if lab::lab_mode_from_env(home) == LabMode::On {
            reg.load_lab();
        }
        Ok(reg)
    }

    /// [`Registry::open`] without the stored catalogs (a lab hub reads no trust).
    fn open_bare(home: &Path, dev: DevFlags) -> Result<Registry, Failure> {
        let mut inventory = Inventory::load(&home.join("inventory.json"))?;
        // A lab entry is never on disk; one written there by hand is not a lab module.
        inventory.modules.retain(|_, m| m.source != LAB);
        let hub = HubConfig::load(&home.join("hideout.toml"))??;
        let dev_on = hub.dev_on();
        let mut reg = Registry {
            #[cfg(feature = "test-probes")]
            next_save: None,
            #[cfg(feature = "test-probes")]
            next_release: None,
            home: home.to_path_buf(),
            inventory,
            hub,
            trust: TrustSet::default(),
            running: BTreeMap::new(),
            dev_unsigned: dev.unsigned,
            dev_folders: dev.folders || dev_on,
            dev_forced: dev.folders,
            probes: dev_folder::DevProbes::default(),
            hub_wait: hideout_acl::HUB_FILE_WAIT,
            windows_folder: one_run::system_windows_folder(),
            counted_start: None,
            legacy_api: foxglove_plugin_api::API_VERSION,
            lab: false,
            lab_report: Vec::new(),
            lab_withdrawn: BTreeMap::new(),
            root_key: trust::PINNED_ROOT_KEY.map(String::from),
            root_file: None,
            catalog_report: Vec::new(),
            accepted_info: BTreeMap::new(),
        };
        // #1465, once: a folder step recorded before the rule carried the held items and the
        // keyboard to changed bytes; they wait for the user's OK again. Fail closed: they are
        // gone in memory even if the write fails (the next open tries again).
        match reg.reask_old_folder_steps(&foxglove_plugin_trust::now_utc()) {
            Ok(ids) => {
                for id in ids {
                    log::info!("{id}: changed under a kept OK before; the held items ask again");
                }
            }
            Err(e) => log::warn!("could not save the one-time ask for kept changes: {e:?}"),
        }
        Ok(reg)
    }

    /// Asks the dev-folder checks of `probes` instead of the system (tests only: a registry with
    /// fakes would let an unsafe place through, so no shipped code calls this).
    #[cfg(feature = "test-probes")]
    pub fn with_dev_probes(mut self, probes: dev_folder::DevProbes) -> Registry {
        self.probes = probes;
        self
    }

    /// Takes `folder` for the Windows folder instead of the system's (tests only: the one-run
    /// rule for a program "inside Windows" is then tried on a folder a test owns).
    #[cfg(feature = "test-probes")]
    pub fn set_windows_folder(&mut self, folder: Option<&str>) {
        self.windows_folder = folder.map(String::from);
    }

    /// [`Registry::with_dev_probes`] on a registry already open (tests only).
    #[cfg(feature = "test-probes")]
    pub fn set_dev_probes(&mut self, probes: dev_folder::DevProbes) {
        self.probes = probes;
    }

    /// Runs `step` once, after a writer has checked what it read and before it saves (tests
    /// only: where another writer's change lands). Allow, the update attestation and adding or
    /// removing a dev folder take it.
    #[cfg(feature = "test-probes")]
    pub fn at_next_save(&mut self, step: impl FnOnce() + Send + 'static) {
        self.next_save = Some(Box::new(step));
    }

    /// Runs `step` once, when the next change to the list has been written and everything done
    /// under the same hold is done, just before the list is released (tests only).
    #[cfg(feature = "test-probes")]
    pub fn at_next_release(&mut self, step: impl FnOnce() + Send + 'static) {
        self.next_release = Some(Box::new(step));
    }

    /// Between a writer's checks and its save; nothing happens here outside a test.
    pub(crate) fn before_save(&mut self) {
        #[cfg(feature = "test-probes")]
        if let Some(step) = self.next_save.take() {
            step();
        }
    }

    /// [`Registry::open`] with developer mode and lab mode from this process's environment: what
    /// the hub and the supervisor use. In lab mode the lab modules are loaded
    /// ([`Registry::load_lab`]); a refused lab mode loads none.
    pub fn open_from_env(home: &Path) -> Result<Registry, Failure> {
        let lab = lab::lab_mode_from_env(home) == LabMode::On;
        // A lab hub reads no trust (docs/hideout-lab.md), so no stored catalog either.
        let mut reg = if lab {
            Registry::open_bare(home, DevFlags::from_env())?
        } else {
            Registry::open_with(home, DevFlags::from_env())?
        };
        if lab {
            reg.load_lab();
        }
        Ok(reg)
    }

    /// Lab mode (#1001, docs/hideout-lab.md): every `<home>\lab-modules\<id>\` whose manifest's
    /// id is its folder name joins the inventory in memory only, as source `lab`: its files
    /// hashed now and checked again before its launch, its permissions granted as for a
    /// sideload (never-list items left out, §6.6), enabled unless `hideout.toml` says
    /// otherwise. An id the inventory already holds keeps its installed version. Trust (the
    /// root, catalogs, anchors, `seen`) is not read or written.
    pub fn load_lab(&mut self) {
        self.lab = true;
        match lab::load_withdrawn(&self.home) {
            Ok(w) => {
                for (id, e) in &w {
                    self.lab_report.push(format!(
                        "{id}: {} reads as withdrawn (lab-withdrawn.json)",
                        e.version
                    ));
                }
                self.lab_withdrawn = w;
            }
            Err(e) => self
                .lab_report
                .push(format!("lab-withdrawn.json not read: {e}")),
        }
        let base = LabMode::modules_dir(&self.home);
        let mut dirs: Vec<PathBuf> = match std::fs::read_dir(&base) {
            Ok(rd) => rd
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect(),
            Err(e) => {
                self.lab_report.push(format!(
                    "{}: not read ({e}); no lab modules",
                    base.display()
                ));
                return;
            }
        };
        dirs.sort();
        for dir in dirs {
            let line = match self.load_lab_one(&dir) {
                Ok((id, None)) => format!("{id}: loaded from {}", dir.display()),
                Ok((id, Some(hub))) => format!(
                    "{id}: listed from {}, needs hub {hub} (this hub serves {}); not started",
                    dir.display(),
                    hideout_contract::HUB_VERSION
                ),
                Err(why) => format!("{}: not loaded: {why}", dir.display()),
            };
            self.lab_report.push(line);
        }
    }

    /// One lab folder: its id, and the hub it needs when that is newer than this one (listed
    /// from its [`Head`](hideout_contract::module::Head) only, §7.8 needs-hub, #1096).
    fn load_lab_one(
        &mut self,
        dir: &Path,
    ) -> Result<(String, Option<hideout_contract::Version>), String> {
        let m = match self.read_manifest(dir) {
            Ok(m) => m,
            Err(Failure::Check(e)) if e.id == ErrorId::ManifestHub => {
                return self.load_lab_needs_hub(dir, e);
            }
            Err(e) => return Err(e.to_string()),
        };
        let folder = dir.file_name().unwrap_or_default().to_string_lossy();
        if folder != m.id.as_str() {
            return Err(format!("the folder must be named {}", m.id));
        }
        if self
            .inventory
            .modules
            .get(&m.id)
            .is_some_and(|i| i.source != LAB)
        {
            return Err(format!("{} is installed; the installed one runs", m.id));
        }
        let files = hash_files(dir).map_err(|e| e.to_string())?;
        // A lab folder gets what it asks for, except secret references: those are never
        // recorded allowed (#1586).
        let (refs, wanted): (Vec<_>, Vec<_>) = m
            .permissions
            .iter()
            .cloned()
            .partition(|c| permission::secret_ref(&c.to_string()));
        let mut refs: Vec<String> = refs.iter().map(ToString::to_string).collect();
        refs.sort();
        refs.dedup();
        self.inventory.modules.insert(
            m.id.clone(),
            Installed {
                version: m.version.clone(),
                kind: m.kind,
                family: m.family,
                visibility: m.visibility,
                source: LAB.into(),
                anchor: None,
                channel: "lab".into(),
                sideload_folder: None,
                installed: String::new(),
                files,
                footprint: Vec::new(),
                previous: None,
                granted: Vec::new(),
                pending_permissions: Vec::new(),
                declined_permissions: refs,
                last_choice: Vec::new(),
                bound: None,
                one_run: None,
                keyboard: None,
                identity: None,
                addition: None,
            },
        );
        self.inventory.grant(&m.id, &wanted);
        if self.hub.enabled_set(&m.id).is_none() {
            // In memory: a lab module runs unless the lab's hideout.toml turns it off.
            self.hub.set_enabled(&m.id, true);
        }
        Ok((m.id, None))
    }

    /// A lab folder whose manifest asks for a newer hub (§7.8 needs-hub, #1096): only its head
    /// (id, name, version, hub) is read, and it joins the inventory as a lab module with no
    /// grants, so the Modules page lists it and the supervisor reads it as needs-hub and never
    /// starts it. Anything else wrong with the file (an older major, a bad id) stays `why`.
    fn load_lab_needs_hub(
        &mut self,
        dir: &Path,
        why: Error,
    ) -> Result<(String, Option<hideout_contract::Version>), String> {
        let head = match hideout_contract::module::read_head(dir) {
            Ok(Ok(h)) if h.needs_newer_hub() => h,
            _ => return Err(why.to_string()),
        };
        let folder = dir.file_name().unwrap_or_default().to_string_lossy();
        if folder != head.id.as_str() {
            return Err(format!("the folder must be named {}", head.id));
        }
        if self
            .inventory
            .modules
            .get(&head.id)
            .is_some_and(|i| i.source != LAB)
        {
            return Err(format!("{} is installed; the installed one runs", head.id));
        }
        let files = hash_files(dir).map_err(|e| e.to_string())?;
        self.inventory.modules.insert(
            head.id.clone(),
            Installed {
                version: head.version.clone(),
                // Placeholders: the rest of the file isn't read. Nothing is granted and it
                // never runs, so neither its kind nor its family decides anything.
                kind: hideout_contract::module::Kind::Service,
                family: hideout_contract::module::Family::ThirdParty,
                visibility: Visibility::Public,
                source: LAB.into(),
                anchor: None,
                channel: "lab".into(),
                sideload_folder: None,
                installed: String::new(),
                files,
                footprint: Vec::new(),
                previous: None,
                granted: Vec::new(),
                pending_permissions: Vec::new(),
                declined_permissions: Vec::new(),
                last_choice: Vec::new(),
                bound: None,
                one_run: None,
                keyboard: None,
                identity: None,
                addition: None,
            },
        );
        if self.hub.enabled_set(&head.id).is_none() {
            self.hub.set_enabled(&head.id, true);
        }
        Ok((head.id, Some(head.hub)))
    }

    /// Whether `id` is a lab module (source `lab`).
    pub fn is_lab(&self, id: &str) -> bool {
        self.inventory
            .modules
            .get(id)
            .is_some_and(|m| m.source == LAB)
    }

    pub fn module_dir(&self, id: &str, version: &str) -> PathBuf {
        if self.is_lab(id) {
            return LabMode::modules_dir(&self.home).join(id);
        }
        self.home.join("modules").join(id).join(version)
    }

    /// How this registry changes the list of apps (#1553): under `inventory.lock`, the file is
    /// read as it is now, `f` applies this writer's own change to it and nothing else, and it is
    /// written back; then it is what this registry holds (lab entries and `seen` kept). A copy
    /// held from before is never written over the file, so what another writer saved meanwhile,
    /// a permission turned off included, stays. When `f` refuses, or the file can't be written,
    /// nothing changes. `f` must not call another writer: the lock is not re-entrant.
    fn change_inventory<T>(
        &mut self,
        f: impl FnOnce(&mut Inventory) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        self.change_inventory_then(f, |_| ())
    }

    /// [`Registry::change_inventory`] with a step for once the file is written: `then` runs
    /// with the list still held. It calls no writer of the list.
    fn change_inventory_then<T>(
        &mut self,
        f: impl FnOnce(&mut Inventory) -> Result<T, Failure>,
        then: impl FnOnce(&T),
    ) -> Result<T, Failure> {
        hideout_acl::create_private_dir_all(&self.home)?;
        let lab = self.lab_entries();
        let mut seen = BTreeMap::new();
        self.join_seen(&mut seen);
        #[cfg(feature = "test-probes")]
        let release = self.next_release.take();
        let (disk, out) = Inventory::try_update_then(
            &self.home.join("inventory.json"),
            |inv| {
                inv.modules.retain(|_, m| m.source != LAB);
                // In memory only (never written); a saved record under the same id stands.
                for (id, m) in lab {
                    inv.modules.entry(id).or_insert(m);
                }
                for (anchor, s) in &seen {
                    inv.seen.entry(anchor.clone()).or_default().merge(s);
                }
                f(inv)
            },
            |out| {
                then(out);
                #[cfg(feature = "test-probes")]
                if let Some(step) = release {
                    step();
                }
            },
        )?;
        self.inventory = disk;
        Ok(out)
    }

    /// Applies `f` to `hideout.toml` as it is on disk now and saves that: only the change is
    /// written. A lab module's "on unless the file says otherwise" lives in memory only
    /// ([`Registry::load_lab`]); writing the whole held table would save it as a choice (#1076),
    /// and would write back over what another writer saved. The config held here takes the
    /// change only once it is saved: after an error it says what it said before (#1553).
    fn change_hub(&mut self, f: impl Fn(&mut HubConfig)) -> Result<(), Failure> {
        self.change_hub_file(|disk| {
            f(disk);
            Ok((true, ()))
        })?;
        f(&mut self.hub);
        Ok(())
    }

    /// Waits `wait` for a held `hideout.toml` instead of the usual 2 s (zero: try once), so a
    /// window's save can be refused as busy at once and made again off its thread (#1553).
    pub fn with_hub_wait(mut self, wait: std::time::Duration) -> Registry {
        self.hub_wait = wait;
        self
    }

    /// Holds `hideout.toml.lock` ([`hideout_acl::hold_hub_file`]) while `change` gets the file
    /// as it is then, and saves what `change` left if it answers `true`. A lock held elsewhere
    /// for the whole wait is [`io::ErrorKind::WouldBlock`]; a file that can't be read or parsed
    /// is refused. The config held here is not touched. `change` takes no other lock and calls
    /// no other writer.
    fn change_hub_file<T>(
        &self,
        change: impl FnOnce(&mut HubConfig) -> Result<(bool, T), Failure>,
    ) -> Result<T, Failure> {
        hideout_acl::hold_hub_file(
            &self.home.join("hideout.toml"),
            self.hub_wait,
            |text| -> Result<(Option<String>, T), Failure> {
                let mut disk = match text {
                    Some(text) => HubConfig::parse(text)?,
                    None => HubConfig::default(),
                };
                let (save, out) = change(&mut disk)?;
                let next = if save { Some(disk.text()?) } else { None };
                Ok((next, out))
            },
        )
    }

    /// Verifies `root.json` against the pinned key, stores the raised `seen`, and only then uses
    /// it (§12.4: if `seen` can't be stored the root is not used). Also checks `hideout.toml`'s
    /// sources and anchors against the root's scopes.
    pub fn accept_root(
        &mut self,
        json: &[u8],
        signature: &str,
        pinned_key: &str,
        now: &str,
    ) -> Result<(), Failure> {
        self.reload_inventory()?;
        let root = verify_root(
            json,
            signature,
            pinned_key,
            now,
            self.inventory.seen.get(ROOT_ANCHOR),
        )?;
        self.hub.validate(&root.scopes())?;
        // Stored beside every root-anchored catalog, so it must be text before it is used.
        let text = std::str::from_utf8(json)
            .map_err(|_| Error::new(ErrorId::ManifestSyntax, "root.json: not UTF-8"))?;
        let mut next = self
            .inventory
            .seen
            .get(ROOT_ANCHOR)
            .cloned()
            .unwrap_or_default();
        next.record_root(&root);
        // The other root-anchored sources' saved catalogs move to this root (checked against
        // it, saved with it) before `seen` is raised, so no saved file keeps a root that the
        // raised `seen` refuses at the next open. One that doesn't verify under it is dropped.
        let kept = self.rebase_root_catalogs(&root, text, signature, &next, now);
        self.raise_seen(|seen| {
            seen.entry(ROOT_ANCHOR.into())
                .or_default()
                .record_root(&root)
        })?;
        let dropped: Vec<String> = self
            .trust
            .catalogs
            .iter()
            .filter(|a| a.anchor == ROOT_ANCHOR && !kept.iter().any(|k| k.source == a.source))
            .map(|a| a.source.clone())
            .collect();
        for s in &dropped {
            self.accepted_info.remove(s);
        }
        self.trust.catalogs.retain(|a| a.anchor != ROOT_ANCHOR);
        self.trust.catalogs.extend(kept);
        self.trust.root = Some(root);
        self.root_file = Some((text.to_string(), signature.to_string()));
        Ok(())
    }

    fn user_anchor(&self, id: &str) -> Result<Anchor, Error> {
        self.hub
            .config
            .trust
            .anchors
            .iter()
            .find(|a| a.id == id && a.kind == "user")
            .cloned()
            .ok_or_else(|| Error::new(ErrorId::ConfigUnknownAnchor, format!("no anchor {id}")))
    }

    /// Verifies a catalog from `source` against its anchor (§12.4, §13.6), saves it under
    /// `catalogs\<source>\` (with its sequence and `now` as the accepted time, #1049), stores
    /// `seen`, then adds it to the trust set. If either can't be written it is not used.
    pub fn accept_catalog(
        &mut self,
        json: &[u8],
        signature: &str,
        anchor: &str,
        source: &str,
        visibility: Visibility,
        now: &str,
    ) -> Result<(), Failure> {
        // `seen` as saved now, not as read at open: another writer may have raised it.
        self.reload_inventory()?;
        let seen = self.inventory.seen.get(anchor).cloned();
        let catalog = if anchor == ROOT_ANCHOR {
            let root = self.trust.root.as_ref().ok_or_else(|| {
                Error::new(ErrorId::TrustSignature, "no verified root to check against")
            })?;
            verify_catalog(
                json,
                signature,
                Signer::Root(root),
                source,
                now,
                seen.as_ref(),
            )?
        } else {
            let a = self.user_anchor(anchor)?;
            let signer = Signer::User {
                key: &a.key,
                scope: &a.scope,
            };
            verify_catalog(json, signature, signer, source, now, seen.as_ref())?
        };
        self.store_catalog(json, signature, anchor, source, &catalog, now)?;
        self.raise_seen(|seen| {
            seen.entry(anchor.into())
                .or_default()
                .record_catalog(source, &catalog)
        })?;
        self.accepted_info.insert(
            source.into(),
            catalogs::CatalogInfo {
                sequence: catalog.sequence,
                accepted: now.into(),
            },
        );
        self.trust
            .catalogs
            .retain(|a| !(a.anchor == anchor && a.source == source));
        self.trust.catalogs.push(Accepted {
            anchor: anchor.into(),
            source: source.into(),
            visibility,
            catalog,
        });
        Ok(())
    }

    /// The lab entries this registry holds in memory only (never on disk).
    fn lab_entries(&self) -> Vec<(String, Installed)> {
        self.inventory
            .modules
            .iter()
            .filter(|(_, m)| m.source == LAB)
            .map(|(k, m)| (k.clone(), m.clone()))
            .collect()
    }

    /// `seen` held here joined into `into` (each anchor at the higher of the two).
    fn join_seen(&self, into: &mut BTreeMap<String, trust::SeenAnchor>) {
        for (anchor, s) in &self.inventory.seen {
            into.entry(anchor.clone()).or_default().merge(s);
        }
    }

    /// Reads `inventory.json` again (lab entries kept): what another writer saved since open,
    /// with `seen` at the higher of the file's and this registry's.
    fn reload_inventory(&mut self) -> io::Result<()> {
        let lab = self.lab_entries();
        let mut disk = Inventory::load(&self.home.join("inventory.json"))?;
        disk.modules.retain(|_, m| m.source != LAB);
        disk.modules.extend(lab);
        self.join_seen(&mut disk.seen);
        self.inventory = disk;
        Ok(())
    }

    /// Raises `seen` in the file under `inventory.lock` (read, change, write), then holds the
    /// file's inventory: nothing another writer saved is written over, and `seen` never drops.
    fn raise_seen(
        &mut self,
        f: impl FnOnce(&mut BTreeMap<String, trust::SeenAnchor>),
    ) -> io::Result<()> {
        hideout_acl::create_private_dir_all(&self.home)?;
        let lab = self.lab_entries();
        let mut held = BTreeMap::new();
        self.join_seen(&mut held);
        let mut disk = Inventory::update(&self.home.join("inventory.json"), |inv| {
            for (anchor, s) in &held {
                inv.seen.entry(anchor.clone()).or_default().merge(s);
            }
            f(&mut inv.seen)
        })?;
        disk.modules.extend(lab);
        self.inventory = disk;
        Ok(())
    }

    /// The `local.service:<id>` permissions of `m` whose start or stop commands, programs and
    /// arguments, or `stop_with_app` (v1.44: it changes what the hub runs, and when), differ from those of the installed version's manifest (an entry it didn't
    /// have counts as changed only if it was granted, which it can't be). Nothing when no version is installed or its
    /// manifest can't be read.
    fn changed_local_services(&self, m: &Module) -> Vec<String> {
        let Some(installed) = self.inventory.modules.get(&m.id) else {
            return Vec::new();
        };
        let Ok(held) = self.read_manifest(&self.module_dir(&m.id, &installed.version)) else {
            return Vec::new();
        };
        m.local_services
            .iter()
            .filter(|s| {
                held.local_services
                    .iter()
                    .find(|h| h.id == s.id)
                    .is_none_or(|h| {
                        (&h.start, &h.stop, h.stop_with_app) != (&s.start, &s.stop, s.stop_with_app)
                    })
            })
            .map(|s| format!("local.service:{}", s.id))
            .collect()
    }

    fn read_manifest(&self, dir: &Path) -> Result<Module, Failure> {
        let (_, m) = read_dir(dir, &Context::default(), self.legacy_api)?;
        Ok(m?)
    }

    /// Where an install of `m` comes from: an accepted catalog entry whose files `found` must
    /// match exactly, or a developer-mode sideload (§12.5, §12.6).
    fn provenance(
        &self,
        m: &Module,
        found: &BTreeMap<String, String>,
    ) -> Result<(String, Option<String>, String), Failure> {
        match self.trust.installable(&m.id, &m.version) {
            Ok((accepted, entry)) => {
                entry.check_manifest(m)?;
                entry.check_source(accepted.visibility)?;
                trust::check_files(found, &entry.files)?;
                Ok((
                    accepted.source.clone(),
                    Some(accepted.anchor.clone()),
                    entry.channel.clone(),
                ))
            }
            Err(e) if e.id == ErrorId::TrustUnknownArchive => {
                self.sideload_ok(m)?;
                Ok((SIDELOAD.into(), None, "dev".into()))
            }
            Err(e) => Err(e.into()),
        }
    }

    /// A module outside every catalog: developer mode on, and an id outside every first-party
    /// scope (§12.6).
    fn sideload_ok(&self, m: &Module) -> Result<(), Error> {
        if !self.dev_unsigned {
            return Err(Error::new(
                ErrorId::InstallDevModeRequired,
                format!("{} is in no catalog and developer mode is off", m.id),
            ));
        }
        let in_root = self.trust.root.as_ref().is_some_and(|r| r.covers(&m.id));
        if in_root || m.family.first_party() {
            return Err(Error::new(
                ErrorId::TrustSideloadScope,
                format!("{} is a first-party id", m.id),
            ));
        }
        Ok(())
    }

    /// Installs the module folder `folder` into `modules\<id>\<version>\` (§7.2). The running
    /// version is never overwritten; the previous one is kept for rollback, older ones removed.
    /// Grants carry over; permissions not yet granted wait in `pending_permissions`.
    /// Unless the record there is the same app, the values saved earlier under the id are set
    /// aside first (`set_aside`); when that fails nothing is installed.
    pub fn install(
        &mut self,
        folder: &Path,
        now: &str,
        set_aside: SetAside,
    ) -> Result<Installed, Failure> {
        let m = self.read_manifest(folder)?;
        let found = hash_files(folder)?;
        let (source, anchor, channel) = self.provenance(&m, &found)?;
        if self.running.get(&m.id) == Some(&m.version) {
            return Err(Failure::Running(m.id));
        }
        // (v1.39, #1765 review) A grant of `local.service:<id>` was given for the programs that
        // entry ran: an update that changes them asks again.
        let changed_services = self.changed_local_services(&m);
        let dir = self.module_dir(&m.id, &m.version);
        let partial = sibling(&dir, "partial");
        let old_copy = sibling(&dir, "old");
        let modules = self.home.join("modules");
        if !self.is_lab(&m.id) {
            own_base_ok(&modules, &modules.join(&m.id))?;
        }
        // Leftovers of an interrupted install are never wiped while they hold the app's data:
        // the original comes back if the swap died half way, and what a leftover holds is
        // carried into the live folder first (a failure stops the install, nothing is deleted).
        if !dir.exists() && !is_link(&dir) && old_copy.is_dir() {
            std::fs::rename(&old_copy, &dir)?;
        }
        retire(&old_copy, &dir, true)?;
        if !dir.is_dir() && holds_kept(&partial) && partial.is_dir() {
            // Nothing live to carry into yet: set it aside, the prune after the swap carries it.
            let mut n = 0;
            let mut orphan = sibling(&dir, "orphan");
            while std::fs::symlink_metadata(&orphan).is_ok() {
                n += 1;
                orphan = sibling(&dir, &format!("orphan{n}"));
            }
            std::fs::rename(&partial, &orphan)?;
        }
        retire(&partial, &dir, true)?;
        if let Ok(rd) = std::fs::read_dir(&dir) {
            // A crash inside a carry leaves its temp copy: never part of the app.
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().ends_with(".carry-tmp") {
                    remove_entry(&e.path())?;
                }
            }
        }
        copy_payload(folder, &partial)?;
        let copied = hash_files(&partial)?;
        if copied != found {
            let _ = std::fs::remove_dir_all(&partial);
            return Err(Error::new(ErrorId::TrustFiles, "the folder changed while copying").into());
        }
        // The record as the file has it now.
        if let Err(e) = self.reload_inventory() {
            let _ = std::fs::remove_dir_all(&partial);
            return Err(e.into());
        }
        // A lab entry's grants never carry over into a real install (docs/hideout-lab.md).
        let old = self
            .inventory
            .modules
            .get(&m.id)
            .filter(|o| o.source != LAB);
        let sideload_folder = if source == SIDELOAD {
            canonical_folder(folder)
        } else {
            None
        };
        // The same app as the record's: only then do its saved secrets stay its own (#1496).
        let same_app = old.is_none_or(|o| {
            o.same_origin(
                &source,
                anchor.as_deref(),
                m.kind,
                sideload_folder.as_deref(),
            )
        });
        // Kept over an update or repair; new for an app that was not added, and for one from
        // another origin than the record's.
        let (addition, fresh) = match old.as_ref().filter(|_| same_app) {
            Some(o) => (o.addition.clone(), None),
            None => {
                let a = new_addition();
                (Some(a.clone()), Some(a))
            }
        };
        let mut checked = listed_as(old);
        // Done while the list and the app's file still name what was there.
        if let Some(keep) = &fresh {
            match self.set_earlier_secrets_aside(&m.id, keep, checked.as_ref(), set_aside) {
                Ok(()) => {
                    if let Some(c) = checked.as_mut() {
                        c.addition = Some(keep.clone());
                    }
                }
                Err(e) => {
                    // It holds only the new copy: the app's data is not carried into it yet.
                    let _ = std::fs::remove_dir_all(&partial);
                    return Err(e);
                }
            }
        }
        if is_link(&dir) {
            // Not the hub's own folder: only the link goes, nothing behind it is read.
            unlink(&dir)?;
        }
        if dir.exists() {
            // The app's data and settings are COPIED into the new tree (the originals stay
            // until the swap has succeeded), over anything the archive ships under those names.
            copy_kept(&dir, &partial)?;
            std::fs::rename(&dir, &old_copy)?;
            if let Err(e) = std::fs::rename(&partial, &dir) {
                let _ = std::fs::rename(&old_copy, &dir);
                return Err(e.into());
            }
            // Fully redundant now; if it cannot go, the next install retires it.
            let _ = std::fs::remove_dir_all(&old_copy);
        } else {
            std::fs::rename(&partial, &dir)?;
        }

        // Everything carried over comes from the record as it is at the save, so a permission
        // turned off while this ran stays off.
        let previous = self.change_inventory(|inv| {
            let record = inv.modules.get(&m.id).filter(|o| o.source != LAB);
            if listed_as(record) != checked {
                return Err(inventory::busy().into());
            }
            let mut old = record.cloned();
            let previous = old
                .as_ref()
                .map(|o| o.version.clone())
                .filter(|v| *v != m.version)
                .or_else(|| old.as_ref().and_then(|o| o.previous.clone()));
            // Grants follow the origin, not the id (trust model F1/F2): a changed source,
            // anchor, kind or sideload folder voids what was carried, so the user is asked
            // again.
            if let Some(o) = old.as_mut() {
                if !o.same_origin(
                    &source,
                    anchor.as_deref(),
                    m.kind,
                    sideload_folder.as_deref(),
                ) {
                    void_carried(o, now);
                }
                o.granted.retain(|g| !changed_services.contains(g));
            }
            let entry = Installed {
                version: m.version.clone(),
                kind: m.kind,
                family: m.family,
                visibility: m.visibility,
                source,
                anchor,
                channel,
                sideload_folder,
                installed: now.into(),
                files: found,
                footprint: old
                    .as_ref()
                    .map(|o| o.footprint.clone())
                    .unwrap_or_default(),
                previous: previous.clone(),
                granted: old.as_ref().map(|o| o.granted.clone()).unwrap_or_default(),
                pending_permissions: Vec::new(),
                declined_permissions: old
                    .as_ref()
                    .map(|o| o.declined_permissions.clone())
                    .unwrap_or_default(),
                last_choice: old
                    .as_ref()
                    .map(|o| o.last_choice.clone())
                    .unwrap_or_default(),
                bound: old.as_ref().and_then(|o| o.bound.clone()),
                one_run: None,
                // The grant is for the adopted legacy module only; a catalog install never
                // has one.
                keyboard: None,
                identity: None,
                addition,
            };
            inv.modules.insert(m.id.clone(), entry);
            inv.ask(&m.id, &m.permissions);
            Ok(previous)
        })?;
        // The install itself is done: a prune that stops (it deletes nothing it could not carry)
        // is logged and retried by the next install, not reported as a failed install.
        if let Err(e) = self.prune(&m.id, &m.version, previous.as_deref()) {
            log::warn!("registry: {}: old folders kept: {e}", m.id);
        }
        Ok(self.inventory.modules[&m.id].clone())
    }

    /// Registers the `adopted` module whose `module.toml` is in `folder` (§3, §7.4): an install
    /// the hub did not make, run from the absolute `run[0]` outside the hub's `modules\`. Only
    /// the manifest is copied into the hub's own record (`modules\<id>\<version>\`); nothing at
    /// the external path is read beyond its existence, written or hashed. Registering again
    /// updates the version and keeps the grants. An id held by another kind of install is refused.
    /// Unless the record there runs the same app, the values saved earlier under the id are set
    /// aside first (`set_aside`); when that fails the app is not registered.
    pub fn register_adopted(
        &mut self,
        folder: &Path,
        now: &str,
        set_aside: SetAside,
    ) -> Result<Installed, Failure> {
        let m = self.read_manifest(folder)?;
        if m.kind != hideout_contract::module::Kind::Adopted {
            return Err(Error::new(
                ErrorId::ManifestKind,
                format!("{} is not kind = \"adopted\"", m.id),
            )
            .into());
        }
        let exe = adopted_exe(&m)?;
        if under(&exe, &self.home.join("modules")) {
            return Err(Error::new(
                ErrorId::ManifestRun,
                format!("run {} is inside the hub's modules folder", exe.display()),
            )
            .into());
        }
        if !exe.is_file() {
            return Err(not_found(&exe).into());
        }
        // The record as the file has it now.
        self.reload_inventory()?;
        let old = self.inventory.modules.get(&m.id).cloned();
        if old.as_ref().is_some_and(|o| o.source != ADOPTED) {
            return Err(Failure::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} is installed, not adopted", m.id),
            )));
        }
        if self.running.contains_key(&m.id) {
            return Err(Failure::Running(m.id));
        }
        // The app's earlier id, when this one is its new name and holds no record yet.
        let from = self.renamed_from(&m.id, old.is_some());
        if let Some(f) = &from {
            if self.running.contains_key(f) {
                return Err(Failure::Running(f.clone()));
            }
            // Before the record moves, so an error here leaves the earlier app as it was and
            // adding again retries: its saved settings go into the new folder (nothing there is
            // replaced; a different copy of the same name lands beside it) and it is turned on
            // like the earlier one.
            let target = self.module_dir(&m.id, &m.version);
            self.carry_before_move(f, &m.id, &target)?;
        }
        // Read first: once values are set aside, only a write may still stop this.
        let text = std::fs::read(folder.join("module.toml"))?;
        // Asked before the record's copy of the file is replaced.
        let same_app = old.as_ref().is_some_and(|o| {
            o.same_origin(ADOPTED, None, m.kind, None) && self.same_program(&m, &exe, o)
        });
        // Kept when the same program is registered again (an update, a repair, a go-back);
        // new for an app that was not added, and for another program or other arguments.
        let (addition, fresh) = match old.as_ref().filter(|_| same_app) {
            Some(o) => (o.addition.clone(), None),
            None => {
                let a = new_addition();
                (Some(a.clone()), Some(a))
            }
        };
        // A saved Start with Hideout is for the program and arguments the user saw: an app added
        // afresh starts with none, and an entry that changed loses its name (§7.3).
        let stale: Vec<String> = {
            let wished = self.starts_with_hideout(&m.id);
            if fresh.is_some() {
                wished
            } else {
                let before = self.manifest(&m.id);
                wished
                    .into_iter()
                    .filter(|e| {
                        let was = before
                            .as_ref()
                            .and_then(|b| b.launches.iter().find(|l| &l.id == e));
                        let now = m.launches.iter().find(|l| &l.id == e);
                        !matches!((was, now), (Some(w), Some(n)) if n.hosted && w.run == n.run)
                    })
                    .collect()
            }
        };
        self.drop_stale_start_wishes(&m.id, &stale)?;
        let mut checked = listed_as(old.as_ref());
        // Done before the record's copy of the file is replaced: should anything after this
        // stop, the record that stays no longer reads the earlier app's secrets, whatever its
        // copy then names (#1496).
        if let Some(keep) = &fresh {
            self.set_earlier_secrets_aside(&m.id, keep, checked.as_ref(), set_aside)?;
            if let Some(c) = checked.as_mut() {
                c.addition = Some(keep.clone());
            }
        }
        let dir = self.module_dir(&m.id, &m.version);
        let base = self.home.join("modules").join(&m.id);
        // What an Allow must have been given for, for a dev-folder enrolment to stay: this
        // program's place (as an Allow names it) and these arguments.
        let place = keyboard::place_of(&exe)
            .map(|p| p.path)
            .unwrap_or_else(|_| exe.to_string_lossy().into_owned());
        let args: Vec<String> = m.run.iter().flatten().skip(1).cloned().collect();
        let allowed_for = |b: &inventory::Bound| {
            !b.void
                && !b.exe_sha256.is_empty()
                && keyboard::same_path(&b.exe_path, &place)
                && b.run_args == args
        };
        // Everything carried over comes from the record as it is at the save, so a permission
        // turned off while this ran stays off.
        self.change_inventory_then(
            |inv| {
                let record = inv.modules.get(&m.id);
                // A lab entry that joined meanwhile is no record of this app's.
                if listed_as(record) != checked || record.is_some_and(|o| o.source != ADOPTED) {
                    return Err(inventory::busy().into());
                }
                let mut old = record.cloned();
                // Under its new name an app keeps what its earlier id held (the Allow, what was
                // declined, the keyboard grant): moved, never made. The program check still
                // reads the file the Allow was for.
                let moved_from = match (record, &from) {
                    (None, Some(f)) => inv.modules.get(f).filter(|o| o.source == ADOPTED).cloned(),
                    _ => None,
                };
                if let (None, Some(o)) = (&old, &moved_from) {
                    old = Some(o.clone());
                }
                if let Some(o) = old.as_mut() {
                    if !o.same_origin(ADOPTED, None, m.kind, None) {
                        void_carried(o, now);
                    }
                }
                std::fs::create_dir_all(&dir)?;
                std::fs::write(dir.join("module.toml"), text)?;
                let replaced = record
                    .filter(|o| o.version != m.version)
                    .map(|o| base.join(&o.version));
                let entry = Installed {
                    version: m.version.clone(),
                    kind: m.kind,
                    family: m.family,
                    visibility: m.visibility,
                    source: ADOPTED.into(),
                    anchor: None,
                    channel: "adopted".into(),
                    sideload_folder: None,
                    installed: old
                        .as_ref()
                        .map_or_else(|| now.into(), |o| o.installed.clone()),
                    files: BTreeMap::new(),
                    footprint: Vec::new(),
                    previous: None,
                    granted: old.as_ref().map(|o| o.granted.clone()).unwrap_or_default(),
                    pending_permissions: Vec::new(),
                    declined_permissions: old
                        .as_ref()
                        .map(|o| o.declined_permissions.clone())
                        .unwrap_or_default(),
                    last_choice: old
                        .as_ref()
                        .map(|o| o.last_choice.clone())
                        .unwrap_or_default(),
                    bound: old.as_ref().and_then(|o| o.bound.clone()),
                    one_run: old.as_ref().and_then(|o| o.one_run.clone()),
                    // Registering again keeps the user's grant as it is: it is checked against
                    // the program's path and hash at every launch, never carried by the id.
                    keyboard: old.as_ref().and_then(|o| o.keyboard.clone()),
                    // The same app registered again from a new app file (Update in Hideout,
                    // #1700) stays enrolled in its dev folder only while its Allow holds for
                    // exactly what the new file runs: a live binding, the same program path
                    // and the same arguments. Another program, even in the same dev folder,
                    // other arguments, a renamed app or a voided Allow start over and ask.
                    identity: old
                        .as_ref()
                        .filter(|o| {
                            moved_from.is_none() && o.bound.as_ref().is_some_and(allowed_for)
                        })
                        .and_then(|o| o.identity.clone()),
                    addition,
                };
                inv.modules.insert(m.id.clone(), entry);
                inv.ask(&m.id, &m.permissions);
                if moved_from.is_some() {
                    if let Some(f) = &from {
                        inv.modules.remove(f);
                        log::info!("registry: {f}: its record moved to {}", m.id);
                    }
                }
                Ok(replaced)
            },
            // The record of the version it replaced goes once the saved list no longer names
            // it, and before another writer can add that version again; its data folder, if
            // any, stays.
            |replaced: &Option<PathBuf>| {
                if let Some(prev) = replaced {
                    let _ = std::fs::remove_file(prev.join("module.toml"));
                    let _ = std::fs::remove_dir(prev);
                }
            },
        )?;
        if let Some(f) = from.filter(|f| !self.inventory.modules.contains_key(f)) {
            // The earlier id's turned-on flag goes with its record: adding it again later asks
            // as a new app does.
            if let Err(e) = self.change_hub_file(|disk| {
                disk.set_enabled(&f, false);
                Ok((true, ()))
            }) {
                log::warn!("registry: {f}: its turned-on flag was not cleared: {e}");
            }
            self.hub.set_enabled(&f, false);
        }
        Ok(self.inventory.modules[&m.id].clone())
    }

    /// The earlier id of an app registered under `id` that has no record yet (`has_record`
    /// false), when the hub's list still holds that earlier id as an adopted app (see
    /// [`hideout_contract::module::earlier_id`]).
    fn renamed_from(&self, id: &str, has_record: bool) -> Option<String> {
        let f = hideout_contract::module::earlier_id(id).filter(|_| !has_record)?;
        self.inventory
            .modules
            .get(f)
            .is_some_and(|o| o.source == ADOPTED)
            .then(|| f.to_string())
    }

    /// Before an app's record moves from `from` to `id`: its turned-on state follows (in the
    /// hub's file, so it holds before the record exists), and its newest saved `settings*` and
    /// `data` folders are copied into `dir`. Existing entries of the new app are never
    /// replaced ([`carry_copy`]); the earlier copies stay. Safe to run again. Secrets saved
    /// under the earlier app's addition are not carried: the new app starts a fresh one.
    fn carry_before_move(&mut self, from: &str, id: &str, dir: &Path) -> Result<(), Failure> {
        if let Some(v) = self.inventory.modules.get(from).map(|o| o.version.clone()) {
            let old = self.module_dir(from, &v);
            if old.is_dir() {
                std::fs::create_dir_all(dir)?;
                carry_copy(&old, dir, true)?;
            }
        }
        if self.hub.enabled(from) && !self.hub.enabled(id) {
            self.change_hub_file(|disk| {
                disk.set_enabled(id, true);
                Ok((true, ()))
            })?;
            self.hub.set_enabled(id, true);
        }
        Ok(())
    }

    /// Before the list or an app's file names a different app under `id`: the values saved
    /// earlier are set aside, the record that is there (`checked`, if any) is saved with the
    /// new addition `keep`, and they are set aside once more, for a value saved in between. A
    /// failure of the first pass leaves the list as it was; a failure of that save (the record
    /// having changed since `checked` included) has its own answer
    /// ([`Failure::SecretsAsideNotSaved`]), as values may have moved by then. The list is not
    /// held while values are set aside.
    fn set_earlier_secrets_aside(
        &mut self,
        id: &str,
        keep: &str,
        checked: Option<&ListedAs>,
        set_aside: SetAside,
    ) -> Result<(), Failure> {
        let pass = || {
            set_aside(id, keep).map_err(|e| {
                log::warn!("registry: {id}: secrets saved earlier were not set aside: {e}");
                Failure::SecretsNotSetAside(id.into())
            })
        };
        pass()?;
        if checked.is_some() {
            self.change_inventory(|inv| {
                let record = inv.modules.get_mut(id);
                if listed_as(record.as_deref()).as_ref() != checked {
                    return Err(inventory::busy().into());
                }
                if let Some(o) = record {
                    o.addition = Some(keep.into());
                }
                Ok(())
            })
            .map_err(|e| {
                log::warn!(
                    "registry: {id}: secrets saved earlier were set aside, but the list of apps \
                     was not saved: {e}"
                );
                Failure::SecretsAsideNotSaved(id.into())
            })?;
        }
        pass()
    }

    /// Whether `new`, whose program is `exe`, runs what the still-added record `old` runs, for
    /// its saved secrets (#1496): the same program path and the same `run[1..]`. New bytes at
    /// that path are an update; a rebuild elsewhere in an enrolled dev folder counts too. What
    /// `old` runs is read from its copy of the file, else from its binding; with neither it is
    /// not known to be the same.
    fn same_program(&self, new: &Module, exe: &Path, old: &Installed) -> bool {
        // The app's path as an Allow names it (a link below its install folder is not followed).
        let canonical = |p: &Path| {
            keyboard::place_of(p)
                .map(|p| p.path)
                .unwrap_or_else(|_| p.to_string_lossy().into_owned())
        };
        let recorded = self.manifest(&new.id).and_then(|m| {
            let run = m.run?;
            let (program, args) = run.split_first()?;
            Some((program.clone(), args.to_vec()))
        });
        let bound = || {
            old.bound
                .as_ref()
                .filter(|b| !b.exe_path.is_empty())
                .map(|b| (b.exe_path.clone(), b.run_args.clone()))
        };
        let Some((program, args)) = recorded.or_else(bound) else {
            return false;
        };
        if new.run.as_ref().and_then(|r| r.get(1..)) != Some(args.as_slice()) {
            return false;
        }
        let path = canonical(exe);
        keyboard::same_path(&canonical(Path::new(&program)), &path)
            || old
                .bound
                .as_ref()
                .is_some_and(|b| self.dev_enrolment(&new.id, old, b, &path).is_some())
    }

    /// The shallow check of an `adopted` module (§7.4): `run[0]` exists. A missing path is
    /// `Failure::Io(NotFound)`, never a panic; no file is hashed. A module that isn't adopted
    /// is `Failure::NotInstalled` here.
    pub fn verify_adopted(&self, id: &str) -> Result<(), Failure> {
        let m = self
            .inventory
            .modules
            .get(id)
            .filter(|m| m.source == ADOPTED)
            .ok_or_else(|| Failure::NotInstalled(id.into()))?;
        let manifest = self.read_manifest(&self.module_dir(id, &m.version))?;
        let exe = adopted_exe(&manifest)?;
        if exe.is_file() {
            Ok(())
        } else {
            Err(not_found(&exe).into())
        }
    }

    /// Removes version folders of `id` other than `keep` and `previous` (and the running one).
    /// A folder that holds the app's `data`/`settings*` is only deleted after those were copied
    /// into the live `keep` folder (a name already there keeps; the other lands beside it as
    /// `<name>.from-<folder>`); any failure stops here and deletes nothing more.
    fn prune(&self, id: &str, keep: &str, previous: Option<&str>) -> io::Result<()> {
        let modules = self.home.join("modules");
        let base = modules.join(id);
        own_base_ok(&modules, &base)?;
        // After an update the old settings are not the new version's: they only take the plain
        // name when the module had no previous version (added again after Remove).
        let plain_ok = previous.is_none();
        let live = base.join(keep);
        let running = self.running.get(id).map(String::as_str);
        let mut stale = Vec::new();
        for entry in std::fs::read_dir(&base)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if name != keep && Some(name.as_str()) != previous && Some(name.as_str()) != running {
                stale.push(name);
            }
        }
        // Newest first, so on a collision the newest settings take the plain name.
        stale.sort_by_key(|n| std::cmp::Reverse(version_key(n)));
        for name in stale {
            let path = base.join(&name);
            if is_link(&path) {
                unlink(&path)?;
            } else if path.is_dir() {
                retire(&path, &live, plain_ok)?;
            } else {
                std::fs::remove_file(&path)?;
            }
        }
        Ok(())
    }

    /// [`Registry::manifest`] with why it couldn't be read: a manifest whose `hub` this hub
    /// doesn't serve fails with `manifest.hub` (the supervisor's `needs-hub`, §7.8).
    pub fn manifest_checked(&self, id: &str) -> Result<Module, Failure> {
        let m = self
            .inventory
            .modules
            .get(id)
            .ok_or_else(|| Failure::NotInstalled(id.into()))?;
        self.read_manifest(&self.module_dir(id, &m.version))
    }

    /// The installed manifest of `id` (its current version), without the file check.
    pub fn manifest(&self, id: &str) -> Option<Module> {
        let m = self.inventory.modules.get(id)?;
        self.read_manifest(&self.module_dir(id, &m.version)).ok()
    }

    /// The head (id, name, version, hub) of `id`'s installed manifest when it asks for a newer
    /// hub than this one serves (§7.8 needs-hub, #1096): what the Modules page, the tray and
    /// the supervisor name it by. `None` for a manifest this hub reads, or one broken otherwise.
    pub fn manifest_head(&self, id: &str) -> Option<hideout_contract::module::Head> {
        let m = self.inventory.modules.get(id)?;
        let dir = self.module_dir(id, &m.version);
        match self.read_manifest(&dir) {
            Err(Failure::Check(e)) if e.id == ErrorId::ManifestHub => {
                hideout_contract::module::read_head(&dir)
                    .ok()?
                    .ok()
                    .filter(|h| h.needs_newer_hub() && h.id == id)
            }
            _ => None,
        }
    }

    /// `id`'s name for people: its manifest's `name`, the head's for one that needs a newer
    /// hub, else the id.
    pub fn module_name(&self, id: &str) -> String {
        self.manifest(id)
            .map(|m| m.name)
            .or_else(|| self.manifest_head(id).map(|h| h.name))
            .unwrap_or_else(|| id.to_string())
    }

    /// Automatic rollback (§7.8): the previous version becomes the current one and the one that
    /// crashed becomes `previous`. Only a catalog module whose previous folder is still there;
    /// the launch check runs again before it starts. Returns the version it went back to.
    pub fn roll_back(&mut self, id: &str) -> Result<String, Failure> {
        self.reload_inventory()?;
        let m = self
            .inventory
            .modules
            .get(id)
            .ok_or_else(|| Failure::NotInstalled(id.into()))?;
        let Some(prev) = m.previous.clone() else {
            return Err(Failure::NotInstalled(format!(
                "{id} has no previous version"
            )));
        };
        if m.source == SIDELOAD || !self.home.join("modules").join(id).join(&prev).is_dir() {
            return Err(Failure::NotInstalled(format!("{id} {prev}")));
        }
        // Only a catalog app has a kept copy its catalog can vouch for.
        if m.source == LAB || m.source == ADOPTED {
            return Err(Failure::NotInstalled(format!("{id} {prev}")));
        }
        let checked = listed_as(Some(m));
        // §7.4: a revoked version is never gone back to.
        if self.trust.revocation(id, &prev).is_some() {
            return Err(Error::new(
                ErrorId::TrustRevoked,
                format!("{id}@{prev} is revoked; not gone back to"),
            )
            .into());
        }
        // The kept copy is gone back to only while the app's own source lists it, and its
        // files are recorded with it, so that entry vouches for it from here on.
        let files = hash_files(&self.home.join("modules").join(id).join(&prev))?;
        if self.vouching(id, m, &prev, &files).is_none() {
            let why = if self.list_not_loaded(id) {
                format!("{id}: its source's list isn't loaded to check {prev}")
            } else {
                format!("{id}: its source no longer lists {prev}")
            };
            return Err(Error::new(ErrorId::TrustUnknownArchive, why).into());
        }
        self.change_inventory(|inv| {
            let m = inv.modules.get_mut(id);
            // Only the versions that were checked.
            if listed_as(m.as_deref()) != checked {
                return Err(inventory::busy().into());
            }
            let m = m.ok_or_else(|| Failure::NotInstalled(id.into()))?;
            if m.previous.as_ref() != Some(&prev) {
                return Err(inventory::busy().into());
            }
            m.previous = Some(std::mem::replace(&mut m.version, prev.clone()));
            m.files = files;
            Ok(())
        })?;
        Ok(prev)
    }

    /// Drops the previous version once the new one ran cleanly for a day (§7.2).
    pub fn drop_previous(&mut self, id: &str) -> Result<(), Failure> {
        let base = self.home.join("modules").join(id);
        let running = self.running.get(id).cloned();
        self.change_inventory(|inv| {
            let m = inv
                .modules
                .get_mut(id)
                .ok_or_else(|| Failure::NotInstalled(id.into()))?;
            if let Some(prev) = m.previous.take() {
                if running.as_ref() == Some(&prev) {
                    return Err(Failure::Running(id.into()));
                }
                // With the list held, so the folder is still the one the record names.
                let dir = base.join(prev);
                if dir.exists() {
                    std::fs::remove_dir_all(dir)?;
                }
            }
            Ok(())
        })
    }

    /// Sets or clears `hideout.toml`'s `safe_mode` flag (§7.10) and saves the file.
    pub fn set_safe_mode(&mut self, on: bool) -> Result<(), Failure> {
        self.change_hub(|h| h.set_safe_mode(on))
    }

    /// Saves `[gaming] on` in `hideout.toml` (contract v1.41): the user's **Gaming mode**. Only
    /// the handler of the user's click on the tray's Gaming mode calls it.
    pub fn set_gaming_on(&mut self, on: bool) -> Result<(), Failure> {
        self.change_hub(|h| h.set_gaming_on(on))
    }

    /// Saves `[modules.<id>] enabled` in `hideout.toml`, a lab module's too (in a registry
    /// opened in lab mode, [`Registry::open_from_env`]). Whether `id` is still listed is read
    /// again with the settings file held, so a [`Registry::remove`] meanwhile leaves no entry
    /// behind (#1561).
    pub fn set_enabled(&mut self, id: &str, on: bool) -> Result<(), Failure> {
        let Some(held) = self.inventory.modules.get(id) else {
            return Err(Failure::NotInstalled(id.into()));
        };
        // A lab module is listed in memory only.
        let lab = held.source == LAB;
        let list = self.home.join("inventory.json");
        self.change_hub_file(|disk| {
            if !lab && !Inventory::load(&list)?.modules.contains_key(id) {
                return Err(Failure::NotInstalled(id.into()));
            }
            disk.set_enabled(id, on);
            Ok((true, ()))
        })?;
        self.hub.set_enabled(id, on);
        Ok(())
    }

    /// Removes a module that isn't running: its inventory entry and hub table, and the hub's own
    /// install payload under `modules\<id>`. The app's `data` and `settings*` folders in each
    /// version folder stay (also an archive's own `data` folder), and a later install carries
    /// them into the new copy. The entry goes first; if deleting the payload then fails, the
    /// error is returned and the leftover is cleaned by the next install.
    pub fn remove(&mut self, id: &str) -> Result<(), Failure> {
        self.remove_if(id, |_| true).map(drop)
    }

    /// [`Registry::remove`], only if `meant` says the record the list holds now is the one to
    /// remove; asked while the list is held. `false`: it isn't, and nothing was removed.
    pub fn remove_if(
        &mut self,
        id: &str,
        meant: impl FnOnce(&Installed) -> bool,
    ) -> Result<bool, Failure> {
        if self.running.contains_key(id) {
            return Err(Failure::Running(id.into()));
        }
        let modules = self.home.join("modules");
        let dir = modules.join(id);
        let gone = self.change_inventory(|inv| {
            let Some(record) = inv.modules.get(id) else {
                return Err(Failure::NotInstalled(id.into()));
            };
            if !meant(record) {
                return Ok(None);
            }
            let gone = inv.modules.remove(id);
            // Only ever the hub's own `modules\<id>`: an id outside the inventory's charset
            // never reaches a delete (the entry is still forgotten).
            if let Some(gone) = gone
                .as_ref()
                .filter(|g| plain_id(id) && g.source == ADOPTED)
            {
                // Unregister only: the external install is never touched, and what the hub kept
                // for the module (settings, data) stays; only the manifest record goes (the
                // supervisor's Remove deletes its stored secrets). The version comes from a
                // manifest, so it is checked before it is joined; nothing is reached through a
                // link.
                if plain_version(&gone.version) && !is_link(&dir) {
                    let version = dir.join(&gone.version);
                    if !is_link(&version) {
                        let _ = std::fs::remove_file(version.join("module.toml"));
                        let _ = std::fs::remove_dir(&version);
                    }
                    let _ = std::fs::remove_dir(&dir);
                }
            }
            Ok(gone)
        })?;
        let Some(gone) = gone else {
            return Ok(false);
        };
        self.change_hub(|h| h.forget(id))?;
        if plain_id(id) && gone.source != ADOPTED {
            remove_own_dir(&modules, &dir)?;
        }
        Ok(true)
    }

    /// The rest of a [`Registry::remove`] that failed after the app's record went: its hub
    /// table is forgotten and, for a copy the hub installed (not `adopted`), `modules\<id>` is
    /// deleted as Remove deletes it. An adopted app's files are never deleted here (with no
    /// record, the hub can't tell its own leftover there from anything else), so its copy of
    /// the manifest may stay. Refused while the app is listed, running, or the list is in a
    /// format this hub doesn't know. Running it again changes nothing.
    pub fn finish_removal(&mut self, id: &str, adopted: bool) -> Result<(), Failure> {
        if self.running.contains_key(id) {
            return Err(Failure::Running(id.into()));
        }
        let refused = if self.inventory.format != inventory::FORMAT {
            Some("the list of apps is in a format this hub doesn't know".to_string())
        } else if self.inventory.modules.contains_key(id) {
            Some(format!("{id} is still in the list of apps"))
        } else {
            None
        };
        if let Some(why) = refused {
            return Err(Failure::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                why,
            )));
        }
        self.change_hub(|h| h.forget(id))?;
        if !adopted && plain_id(id) {
            let modules = self.home.join("modules");
            remove_own_dir(&modules, &modules.join(id))?;
        }
        Ok(())
    }

    /// The entry that vouches for the copy `version` of `m` with these `files`, in the catalog
    /// of the source and anchor `m` was installed from.
    fn vouching(
        &self,
        id: &str,
        m: &Installed,
        version: &str,
        files: &BTreeMap<String, String>,
    ) -> Option<&trust::Entry> {
        let anchor = m.anchor.as_deref()?;
        self.trust
            .installed_entry(&m.source, anchor, id, version, files)
    }

    /// Whether the catalog app `id` can't be judged now: its source is still in
    /// `hideout.toml`, but no verified catalog of that source under the app's anchor is loaded
    /// (expired, not verified or not fetched yet). `false` once one is loaded, and when the
    /// source was removed. Such an app is refused all the same; only what is said differs.
    pub fn list_not_loaded(&self, id: &str) -> bool {
        let Some(m) = self.inventory.modules.get(id) else {
            return false;
        };
        if m.source == ADOPTED || m.source == SIDELOAD || m.source == LAB {
            return false;
        }
        let Some(anchor) = m.anchor.as_deref() else {
            return false;
        };
        let loaded = self.trust.catalogs.iter();
        let loaded = loaded
            .filter(|a| a.source == m.source)
            .any(|a| a.anchor == anchor);
        self.source(&m.source).is_some() && !loaded
    }

    /// The catalog entry the installed copy of `id` is judged by: its own, or none. Every
    /// decision about an installed app that reads a catalog entry takes it from here.
    pub fn own_entry(&self, id: &str) -> Own<'_> {
        let missing = |why: String| Own::Missing {
            why: Error::new(ErrorId::TrustUnknownArchive, why),
        };
        let Some(m) = self.inventory.modules.get(id) else {
            return missing(format!("{id} is not installed"));
        };
        if m.source == ADOPTED || m.source == SIDELOAD || m.source == LAB {
            return Own::NoCatalog;
        }
        if let Some(r) = self.trust.revocation(id, &m.version) {
            return Own::Missing {
                why: Error::new(
                    ErrorId::TrustRevoked,
                    format!("{id}@{} is revoked: {}", m.version, r.reason),
                ),
            };
        }
        match self.vouching(id, m, &m.version, &m.files) {
            Some(e) => Own::Vouched(e),
            None => missing(format!(
                "{id}: its source no longer lists {} as it was installed",
                m.version
            )),
        }
    }

    /// The check before every launch (§12.5, §12.6): installed and enabled; a catalog module's
    /// own entry ([`Registry::own_entry`]) and its folder exactly the signed files; a sideload
    /// only in developer mode, against the inventory's hashes. Starts nothing.
    pub fn pre_launch(&self, id: &str) -> Result<Launch, Failure> {
        let m = self
            .inventory
            .modules
            .get(id)
            .ok_or_else(|| Failure::NotInstalled(id.into()))?;
        if !self.hub.enabled(id) {
            return Err(Failure::Disabled(id.into()));
        }
        let dir = self.module_dir(id, &m.version);
        if m.source == ADOPTED {
            // Path and version only (§7.4): no hashes; the version is checked at `initialize`.
            self.verify_adopted(id)?;
            // A grant bound to another app file is void (#1178): not launched.
            if let Some(why) = self.binding_void(id) {
                return Err(Error::new(
                    ErrorId::TrustMismatch,
                    format!(
                        "{id}: its app file is new or was moved since you allowed it ({why:?})"
                    ),
                )
                .into());
            }
            let manifest = self.read_manifest(&dir)?;
            return Ok(Launch {
                id: id.into(),
                version: m.version.clone(),
                dir,
                run: manifest.run,
                granted: m.granted.clone(),
                activation: if manifest.activation_on.is_empty() {
                    vec!["enable".into()]
                } else {
                    manifest.activation_on
                },
                stdio: manifest.transport == hideout_contract::module::Transport::Stdio,
            });
        }
        let found = hash_files(&dir)?;
        if m.source == LAB {
            // Only a lab hub loads one; its files must be what was loaded (docs/hideout-lab.md).
            if !self.lab {
                return Err(Error::new(
                    ErrorId::InstallDevModeRequired,
                    format!("{id} is a lab module and lab mode is off"),
                )
                .into());
            }
            trust::check_files(&found, &m.files)?;
        } else if m.source == SIDELOAD {
            if !self.dev_unsigned {
                return Err(Error::new(
                    ErrorId::InstallDevModeRequired,
                    format!("{id} is a sideload and developer mode is off"),
                )
                .into());
            }
            trust::check_files(&found, &m.files)?;
        } else {
            match self.own_entry(id) {
                Own::Vouched(entry) => trust::check_files(&found, &entry.files)?,
                Own::Missing { why } => return Err(why.into()),
                // Not reached: those sources are handled above.
                Own::NoCatalog => return Err(Failure::NotInstalled(id.into())),
            }
        }
        let manifest = self.read_manifest(&dir)?;
        Ok(Launch {
            id: id.into(),
            version: m.version.clone(),
            dir,
            run: manifest.run,
            granted: m.granted.clone(),
            activation: if manifest.activation_on.is_empty() {
                vec!["enable".into()]
            } else {
                manifest.activation_on
            },
            stdio: manifest.transport == hideout_contract::module::Transport::Stdio,
        })
    }

    /// S7 (F4) for a hub-installed module (catalog, sideload, lab): the file the launcher holds
    /// open (`pin_path`, canonical, with its `sha256` read through that handle) must be the
    /// signed/recorded file of `run[0]`. `None` when it is (or for an adopted module, which the
    /// binding check covers); `Some(why)` when the entry is missing or the hash differs, so the
    /// launch fails closed. A program outside the module's own folder has no entry to compare
    /// and is not covered (residual).
    pub fn pinned_files_void(&self, id: &str, pin_path: &str, sha256: &str) -> Option<String> {
        let m = self.inventory.modules.get(id)?;
        if m.source == ADOPTED {
            return None;
        }
        let dir = crate::keyboard::canonical_path(&self.module_dir(id, &m.version)).ok()?;
        let norm = |p: &str| p.replace('/', "\\").to_lowercase();
        let (p, d) = (norm(pin_path), norm(&dir));
        let rel = p.strip_prefix(&format!("{}\\", d.trim_end_matches('\\')))?;
        let expected = if m.source == LAB || m.source == SIDELOAD {
            m.files.clone()
        } else {
            match self.own_entry(id) {
                Own::Vouched(entry) => entry.files.clone(),
                Own::Missing { why } => return Some(format!("{why:?}")),
                // Not reached: those sources are handled above.
                Own::NoCatalog => return Some(format!("{id} has no catalog entry")),
            }
        };
        let want = expected
            .iter()
            .find(|(k, _)| k.replace('/', "\\").to_lowercase() == rel)
            .map(|(_, v)| v);
        match want {
            Some(h) if h.eq_ignore_ascii_case(sha256) => None,
            Some(_) => Some(format!("{rel} is not the file that was checked")),
            None => Some(format!("{rel} is not in the file list")),
        }
    }

    /// The hub started `launch` (after [`Registry::pre_launch`]).
    pub fn mark_running(&mut self, launch: &Launch) {
        self.running
            .insert(launch.id.clone(), launch.version.clone());
    }

    pub fn mark_stopped(&mut self, id: &str) {
        self.running.remove(id);
    }

    pub fn state(&self, id: &str) -> State {
        if !self.inventory.modules.contains_key(id) {
            State::NotInstalled
        } else if self.running.contains_key(id) {
            State::Running
        } else if self.hub.enabled(id) {
            State::Enabled
        } else {
            State::Off
        }
    }

    /// The revocation of `id@version` (§12.4), if an accepted catalog of its source revoked it
    /// (a yank is not one). Sideloads have no catalog and are never revoked; a lab module only
    /// through the lab's `lab-withdrawn.json` (lab mode, #1026).
    fn revocation_at(&self, id: &str, version: &str) -> Option<Revoked> {
        let m = self.inventory.modules.get(id)?;
        if m.source == LAB {
            return self
                .lab_withdrawn
                .get(id)
                .filter(|w| self.lab && w.version == version)
                .map(|w| Revoked {
                    id: id.into(),
                    version: version.into(),
                    reason: w.reason.clone(),
                });
        }
        if m.source == SIDELOAD || m.source == ADOPTED {
            return None;
        }
        self.trust.revocation(id, version).map(|r| Revoked {
            id: id.into(),
            version: version.into(),
            reason: r.reason.clone(),
        })
    }

    /// Whether what withdraws `id` can be read now: its source's verified catalog is loaded (a
    /// lab module's `lab-withdrawn.json` and a sideload always can). When it can't (offline
    /// with the stored catalog expired, corrupt or unread), a withdrawal shown stays (#1049).
    pub fn withdrawals_known(&self, id: &str) -> bool {
        match self.inventory.modules.get(id) {
            None => true,
            Some(m) if m.source == LAB || m.source == SIDELOAD || m.source == ADOPTED => true,
            Some(m) => self.catalog_loaded(&m.source),
        }
    }

    /// Whether `version` of `id`, installed or only running, is withdrawn: `None` while that
    /// can't be told (no version, or the source's withdrawals can't be read), `Some(None)`
    /// when it is not. Sideloads and adopted modules are never withdrawn.
    pub fn version_withdrawal(&self, id: &str, version: Option<&str>) -> Option<Option<Revoked>> {
        let source = self.inventory.modules.get(id).map(|m| m.source.as_str());
        if source.is_some_and(|s| s == SIDELOAD || s == ADOPTED) {
            return Some(None);
        }
        let version = version?;
        match self.revocation_at(id, version) {
            Some(r) => Some(Some(r)),
            None => self.withdrawals_known(id).then_some(None),
        }
    }

    /// The revocation of `id`'s installed version, running or not (#1026): the supervisor
    /// stops it and won't start it (state `revoked`, §7.8 v1.9).
    pub fn revocation_of(&self, id: &str) -> Option<Revoked> {
        let v = &self.inventory.modules.get(id)?.version;
        self.revocation_at(id, v)
    }

    /// The version "Go back to <version>" offers on a card (#1026, §7.8):
    /// [`Registry::kept_previous`] when it can be used.
    pub fn go_back_version(&self, id: &str) -> Option<String> {
        match self.kept_previous(id) {
            Some(Kept::Usable(v)) => Some(v),
            _ => None,
        }
    }

    /// The previous version kept of `id` and whether it can be gone back to: a catalog app
    /// whose kept folder is there, isn't revoked (a yanked one still runs, §12.4) and is
    /// listed by the app's own source. Reads the folder: call it at an event.
    pub fn kept_previous(&self, id: &str) -> Option<Kept> {
        let m = self.inventory.modules.get(id)?;
        let prev = m.previous.clone()?;
        if m.source == SIDELOAD || m.source == LAB || m.source == ADOPTED {
            return Some(Kept::Unusable(prev));
        }
        let dir = self.home.join("modules").join(id).join(&prev);
        if !dir.is_dir() || self.revocation_at(id, &prev).is_some() {
            return Some(Kept::Unusable(prev));
        }
        // A folder that can't be read now says nothing about what the source lists.
        let Ok(files) = hash_files(&dir) else {
            return Some(Kept::Unusable(prev));
        };
        Some(match self.vouching(id, m, &prev, &files) {
            Some(_) => Kept::Usable(prev),
            None if self.list_not_loaded(id) => Kept::Unchecked(prev),
            None => Kept::Unlisted(prev),
        })
    }

    /// Running modules whose version a newly accepted catalog revoked: the hub stops them.
    pub fn revoked_running(&self) -> Vec<String> {
        self.revoked().into_iter().map(|r| r.id).collect()
    }

    /// [`Registry::revoked_running`] with the version and the catalog's reason, for the hub's
    /// `lease.closed {reason: "revoked"}` and the `module.<id>.revoked` fact (v1.6). Sideloads
    /// and lab modules have no catalog and are never revoked.
    pub fn revoked(&self) -> Vec<Revoked> {
        self.running
            .iter()
            .filter_map(|(id, v)| self.revocation_at(id, v))
            .collect()
    }
}

/// An id the inventory could have written: `[a-z0-9][a-z0-9._-]*`, no trailing dot (Windows
/// drops it, so `foxglove.` would name the folder `foxglove`), not a device name (`con`, `nul`,
/// `com1`...). No colon, space, separator or `~` either.
fn plain_id(id: &str) -> bool {
    let mut chars = id.chars();
    let first = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let rest = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c));
    let stem = id.split('.').next().unwrap_or(id);
    let device = matches!(stem, "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.as_bytes()[3].is_ascii_digit());
    first && rest && !id.ends_with('.') && !device
}

/// A version as a manifest writes it (semver: digits, letters, `.`, `-`, `+`), never a path.
fn plain_version(v: &str) -> bool {
    !v.is_empty()
        && !v.ends_with('.')
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c))
        && v != "."
        && !v.starts_with("..")
}

/// A symlink or junction (any reparse point), or a path that can't be inspected (treated as
/// one: nothing is followed or deleted through it).
fn is_link(p: &Path) -> bool {
    match std::fs::symlink_metadata(p) {
        Err(e) => e.kind() != io::ErrorKind::NotFound,
        Ok(m) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                m.file_attributes() & 0x400 != 0
            }
            #[cfg(not(windows))]
            {
                m.file_type().is_symlink()
            }
        }
    }
}

/// Deletes the hub's own install payload under `dir` (`modules\<id>`) and nothing else: each
/// version's `data` and `settings*` folders are the app's and stay (Remove says "its settings
/// stay"). A link there is only unlinked, the folder's real path must be inside `modules`, and
/// no link inside it is followed (each is unlinked, its target stays). Folders left empty go.
fn remove_own_dir(modules: &Path, dir: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
        Ok(_) => {}
    }
    if is_link(dir) {
        return unlink(dir);
    }
    let (real, root) = (dir.canonicalize()?, modules.canonicalize()?);
    if real.parent() != Some(root.as_path()) {
        return Err(io::Error::other(format!(
            "{} is not inside the modules folder",
            dir.display()
        )));
    }
    for entry in std::fs::read_dir(dir)? {
        let version = entry?.path();
        if is_link(&version) || !std::fs::symlink_metadata(&version)?.is_dir() {
            remove_entry(&version)?;
            continue;
        }
        for item in std::fs::read_dir(&version)? {
            let item = item?;
            if !is_kept(&item.file_name()) {
                remove_entry(&item.path())?;
            }
        }
        // Empty now unless it holds the app's data or settings.
        let _ = std::fs::remove_dir(&version);
    }
    let _ = std::fs::remove_dir(dir);
    Ok(())
}

/// The app's own folders in a version folder, which Remove and an update leave alone: `data`,
/// `settings`, the supervisor's `settings.bad-<time>` and `<name>.from-<folder>` (an older copy
/// kept beside a newer one), in any letter case.
fn is_kept(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy().to_lowercase();
    name == DATA_DIR
        || name == "settings"
        || name.starts_with("settings.bad-")
        || name.starts_with("settings.from-")
        || name.starts_with("data.from-")
}

/// `modules\<id>` must be a real folder directly inside `modules` (a missing one is fine).
fn own_base_ok(modules: &Path, base: &Path) -> io::Result<()> {
    if std::fs::symlink_metadata(base).is_err() {
        return Ok(());
    }
    if is_link(base) || base.canonicalize()?.parent() != Some(modules.canonicalize()?.as_path()) {
        return Err(io::Error::other(format!(
            "{} is not inside the modules folder",
            base.display()
        )));
    }
    Ok(())
}

/// `dir` with `.suffix` appended to its name (`0.1.0` -> `0.1.0.partial`; not an extension swap).
fn sibling(dir: &Path, suffix: &str) -> PathBuf {
    let mut n = dir.file_name().unwrap_or_default().to_os_string();
    n.push(".");
    n.push(suffix);
    dir.with_file_name(n)
}

/// Sort key of a version folder name: its numeric parts.
fn version_key(name: &str) -> Vec<u64> {
    name.split(|c: char| !c.is_ascii_digit())
        .filter_map(|p| p.parse().ok())
        .collect()
}

/// Whether the version folder `dir` holds any of the app's kept folders.
fn holds_kept(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().any(|e| is_kept(&e.file_name())))
        .unwrap_or(true)
}

/// Two trees with the same names and bytes; a link anywhere makes them differ.
fn trees_equal(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) else {
        return false;
    };
    if is_link(a) || is_link(b) || ma.is_dir() != mb.is_dir() {
        return false;
    }
    if !ma.is_dir() {
        return match (std::fs::read(a), std::fs::read(b)) {
            (Ok(x), Ok(y)) => x == y,
            _ => false,
        };
    }
    let names = |d: &Path| -> Option<std::collections::BTreeSet<std::ffi::OsString>> {
        Some(
            std::fs::read_dir(d)
                .ok()?
                .flatten()
                .filter(|e| !is_link(&e.path()))
                .map(|e| e.file_name())
                .collect(),
        )
    };
    match (names(a), names(b)) {
        (Some(x), Some(y)) if x == y => x.iter().all(|n| trees_equal(&a.join(n), &b.join(n))),
        _ => false,
    }
}

/// Copies a tree. A link is not the app's data: it is skipped (never followed, never an error,
/// so it cannot wedge an install), and the folder behind it is untouched.
fn copy_tree_strict(from: &Path, to: &Path) -> io::Result<()> {
    if is_link(from) {
        log::warn!("registry: link {} not carried", from.display());
        return Ok(());
    }
    if std::fs::symlink_metadata(from)?.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_tree_strict(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else {
        hideout_acl::copy_flushed(from, to)
    }
}

/// Copies the kept entries of `from` into `to`, replacing a same-named entry there.
fn copy_kept(from: &Path, to: &Path) -> io::Result<()> {
    for item in std::fs::read_dir(from)? {
        let item = item?;
        if !is_kept(&item.file_name()) {
            continue;
        }
        if is_link(&item.path()) {
            log::warn!("registry: link {} not carried", item.path().display());
            continue;
        }
        let target = to.join(item.file_name());
        if std::fs::symlink_metadata(&target).is_ok() {
            remove_entry(&target)?;
        }
        copy_tree_strict(&item.path(), &target)?;
    }
    Ok(())
}

/// Makes sure every kept entry of `from` is in `live` (never replacing one there): the same
/// bytes there already count as carried, different ones send this copy to
/// `<name>.from-<folder name>`. Copied through a temp name, so a crash leaves no half copy.
fn carry_copy(from: &Path, live: &Path, plain_ok: bool) -> io::Result<()> {
    let label = from
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    for item in std::fs::read_dir(from)? {
        let item = item?;
        if !is_kept(&item.file_name()) {
            continue;
        }
        let src = item.path();
        if is_link(&src) {
            log::warn!("registry: link {} not carried", src.display());
            continue;
        }
        let name = item.file_name().to_string_lossy().into_owned();
        let mut dest = live.join(&name);
        let exists = std::fs::symlink_metadata(&dest).is_ok();
        if exists && trees_equal(&src, &dest) {
            continue;
        }
        if exists || !plain_ok {
            dest = live.join(format!("{name}.from-{label}"));
            if std::fs::symlink_metadata(&dest).is_ok() {
                if trees_equal(&src, &dest) {
                    continue;
                }
                return Err(io::Error::other(format!(
                    "{} already exists with other contents",
                    dest.display()
                )));
            }
        }
        let tmp = live.join(format!("{name}.carry-tmp"));
        if std::fs::symlink_metadata(&tmp).is_ok() {
            remove_entry(&tmp)?;
        }
        copy_tree_strict(&src, &tmp)?;
        std::fs::rename(&tmp, &dest)?;
    }
    Ok(())
}

/// Deletes a leftover folder (an old version, `.old`, `.partial`). One that holds the app's
/// data or settings is deleted only after they were carried into `live`; no live folder, or any
/// failure, deletes nothing.
fn retire(stale: &Path, live: &Path, plain_ok: bool) -> io::Result<()> {
    if std::fs::symlink_metadata(stale).is_err() {
        return Ok(());
    }
    if is_link(stale) {
        return unlink(stale);
    }
    if !stale.is_dir() {
        return std::fs::remove_file(stale);
    }
    if holds_kept(stale) {
        if is_link(live) || !live.is_dir() {
            return Err(io::Error::other(format!(
                "{} holds data and there is no folder to carry it to",
                stale.display()
            )));
        }
        carry_copy(stale, live, plain_ok)?;
    }
    std::fs::remove_dir_all(stale)
}

/// Removes one entry: a link is unlinked, a folder removed with its contents, a file deleted.
fn remove_entry(p: &Path) -> io::Result<()> {
    if is_link(p) {
        unlink(p)
    } else if std::fs::symlink_metadata(p)?.is_dir() {
        remove_tree(p)
    } else {
        std::fs::remove_file(p).or_else(|_| {
            let mut perm = std::fs::metadata(p)?.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            std::fs::set_permissions(p, perm)?;
            std::fs::remove_file(p)
        })
    }
}

/// Removes a link itself (a junction or directory link by `remove_dir`, a file link by
/// `remove_file`); never its target.
fn unlink(p: &Path) -> io::Result<()> {
    std::fs::remove_dir(p).or_else(|_| std::fs::remove_file(p))
}

fn remove_tree(dir: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if is_link(&path) {
            unlink(&path)?;
        } else if std::fs::symlink_metadata(&path)?.is_dir() {
            remove_tree(&path)?;
        } else if std::fs::remove_file(&path).is_err() {
            // A read-only file: allow the write, then delete.
            let mut perm = std::fs::metadata(&path)?.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            std::fs::set_permissions(&path, perm)?;
            std::fs::remove_file(&path)?;
        }
    }
    std::fs::remove_dir(dir)
}
