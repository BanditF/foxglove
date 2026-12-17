//! The in-app install of the pinned picture and video maker (G4f, plan `g4-plan.md` 5.1): the
//! same steps as `tools\comfyui-install.ps1`, driven by the same pin (`runtimes/comfyui.toml`) and
//! the same lock, with the user's yes for each download. This is the engine: no page, no window,
//! no clock and no poll. The Engines lines and words come in the next PR.
//!
//! The steps ([`Step::ALL`]; a test fails when this list, the script's `$InstallSteps` or the
//! pinned `uv` words differ):
//! `root` (the folder is acceptable, [`root`]) -> `archive` (the download core and its card,
//! [`fetch`]) -> `verify` (the pinned SHA-256 and size, read again through the handle that is then
//! unpacked) -> `unpack` ([`unpack`]) -> `swap` (the new folder takes its name, never over one)
//! -> `python` (uv finds one, none is downloaded) -> `venv` -> `lock` (the shipped lock, checked
//! against the pin's hash, written for uv) -> `requirements` (`uv pip install`, offline first;
//! the network only after a yes, [`WheelsYes`]) -> `beside` -> `record` -> `check`
//! ([`install::check`]). Then the model files, one request each through the download core.
//!
//! What must hold (a reviewer's list is in the PR body):
//! - **Never changes access lists.** The install folder is judged by [`root::judge`] from a
//!   read-only look at every folder from the drive root down; a refusal says what to do.
//! - **No yes, no byte; no yes, no network for uv.** Downloads are the core's and the card's;
//!   the online `uv pip install` runs only with a [`WheelsYes`] made by the control the user
//!   pressed ([`WheelsAsk::on_control`]), bound to the lock, the hosts and the index.
//! - **Resumable.** A partial download resumes by the core's rules. A half-finished earlier run
//!   (the app unpacked, no record) carries on from the environment; an installed copy is only
//!   checked.
//! - **Gaming.** No step starts while `hub.gaming` holds ([`Failure::Gaming`]), and an unpack stops
//!   between entries.
//! - Tests use fakes for the network, uv and the folder inspection; no test downloads or starts
//!   a process.

pub mod fetch;
pub mod files;
pub mod python;
pub mod root;
pub mod unpack;
pub mod uv;

use std::ffi::OsString;
use std::fs;
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use self::fetch::{Fetch, Fetched};
use self::root::{Chain, Roots};
use self::uv::{Call, Runner};
use super::install::{self, hex, Fs, Verdict};
use super::pin::{Download, Lock, Pin};
use crate::download::disk::{is_reparse, Disk};
use crate::download::{Destination, Request};
use crate::gaming::Cause;

/// One step of the install, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Root,
    Archive,
    Verify,
    Unpack,
    Swap,
    Python,
    Venv,
    Lock,
    Requirements,
    Beside,
    Record,
    Check,
}

impl Step {
    /// Every step, in order. The script's `$InstallSteps` is this list.
    pub const ALL: [Step; 12] = [
        Step::Root,
        Step::Archive,
        Step::Verify,
        Step::Unpack,
        Step::Swap,
        Step::Python,
        Step::Venv,
        Step::Lock,
        Step::Requirements,
        Step::Beside,
        Step::Record,
        Step::Check,
    ];

    /// The step's id, the same word in the script.
    pub fn id(self) -> &'static str {
        match self {
            Step::Root => "root",
            Step::Archive => "archive",
            Step::Verify => "verify",
            Step::Unpack => "unpack",
            Step::Swap => "swap",
            Step::Python => "python",
            Step::Venv => "venv",
            Step::Lock => "lock",
            Step::Requirements => "requirements",
            Step::Beside => "beside",
            Step::Record => "record",
            Step::Check => "check",
        }
    }
}

/// What the disk says about this pin's copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Nothing of this pin.
    Fresh,
    /// The app folder is unpacked (it has `main.py`) and there is no record: an earlier run stopped
    /// before the end. It carries on from the environment.
    Unpacked,
    /// A record of this pin is there.
    Installed,
}

/// The steps a state needs, in order.
pub fn plan(state: State) -> Vec<Step> {
    match state {
        State::Fresh => Step::ALL.to_vec(),
        State::Unpacked => std::iter::once(Step::Root)
            .chain(Step::ALL[5..].iter().copied())
            .collect(),
        State::Installed => vec![Step::Root, Step::Check],
    }
}

/// The user's yes to fetch the locked parts from the network (the online `uv pip install`).
///
/// ```compile_fail
/// // Only the control the user pressed makes a yes.
/// let _ = hideout_workbench::route_comfy::setup::WheelsYes { key: [0; 32] };
/// ```
#[derive(Debug, PartialEq, Eq)]
pub struct WheelsYes {
    key: [u8; 32],
}

/// The question for the online part of the environment step: how many parts, from where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WheelsAsk {
    /// How many locked parts the lock lists.
    pub parts: usize,
    /// Where they may come from.
    pub hosts: Vec<String>,
    key: [u8; 32],
}

/// The id of the control whose press is the yes.
pub const WHEELS_YES_ID: &str = "wb-setup-wheels-yes";

impl WheelsAsk {
    /// The question the environment step asks for this pin and lock. Public so the block's tests
    /// can hold one; a yes still comes only from [`WheelsAsk::on_control`] with the control's own id.
    /// Production code makes an ask only from a run that needed it and never calls this.
    #[doc(hidden)]
    pub fn for_pin(pin: &Pin, lock: &Lock) -> WheelsAsk {
        WheelsAsk {
            parts: lock.parts.len(),
            hosts: pin.wheel_hosts.clone(),
            key: wheels_key(pin),
        }
    }

    /// The yes, only for a press of this question's own control.
    pub fn on_control(&self, id: &str) -> Option<WheelsYes> {
        (id == WHEELS_YES_ID).then_some(WheelsYes { key: self.key })
    }
}

/// A digest of everything the yes is for: the lock's own hash, the hosts, the extra index, the
/// commit.
fn wheels_key(pin: &Pin) -> [u8; 32] {
    let mut h = Sha256::new();
    let mut put = |s: &str| {
        h.update((s.len() as u64).to_le_bytes());
        h.update(s.as_bytes());
    };
    put("hideout-setup-wheels-1");
    put(&pin.lock_sha256);
    put(&pin.torch_index);
    put(&pin.commit);
    for x in &pin.wheel_hosts {
        put(x);
    }
    h.finalize().into()
}

/// What the run is asked to do.
#[derive(Debug, Default)]
pub struct Asked {
    /// Ids of the pinned model files to get after the maker is set up, in any order (the pin's
    /// order is used).
    pub models: Vec<String>,
    /// The yes to the online environment step, after [`Failure::NeedsWheels`].
    pub wheels: Option<WheelsYes>,
}

/// What the install says as it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Step `n` of `of` (of the steps this run needs) begins.
    Step { n: usize, of: usize, step: Step },
    /// A step this run doesn't need.
    Skipped(Step),
    /// Model file `n` of `of` begins.
    Model { n: usize, of: usize, id: String },
}

/// What a finished run did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    /// The maker was set up in this run (false: it already was).
    pub set_up: bool,
    /// Each model file asked for, with the path it is at.
    pub models: Vec<(String, PathBuf)>,
}

/// A program the install runs and judges first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    Uv,
    Python,
}

/// Which download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    Archive,
    Model(String),
}

/// Why a run stopped. Nothing is user text: the words are the next PR's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// `hub.gaming` holds.
    Gaming(Cause),
    /// The install folder is not acceptable.
    Folder(root::Refusal),
    /// A program this install would run (or the folder it is in) is refused: which one, and why.
    /// The words need to say which program to fix, so it is not a [`Failure::Folder`].
    Program { which: Program, why: root::Refusal },
    /// A pinned value is not one this install may use.
    Pin(&'static str),
    /// Another version is here, or the record is damaged.
    NeedsRepair(String),
    /// A folder is there that this install won't touch or replace.
    Odd(&'static str),
    /// The run stopped short of the end for a reason that carrying on may mend (the record can't
    /// be written; the new environment names no interpreter). The reason is for the log.
    Unfinished(&'static str),
    /// Not enough room (bytes needed, bytes free).
    NoRoom { need: u64, free: u64 },
    /// A download did not end in the file.
    Fetch { what: What, why: Fetched },
    /// The archive on the disk is not the pinned one.
    Mismatch,
    /// The unpack stopped.
    Unpack(unpack::Error),
    /// uv is not on this PC.
    NoUv,
    /// uv is older than the pin's minimum.
    UvOld { found: (u64, u64, u64) },
    /// No Python of the pinned version, and none is downloaded.
    NoPython,
    /// A uv call failed (`tail` is for the log only).
    Uv { step: Step, tail: String },
    /// A uv call ran out of time.
    UvTimeout { step: Step },
    /// The offline environment step lacked parts: ask the user, then run again with the yes.
    NeedsWheels(WheelsAsk),
    /// The lock handed in is not the one the pin names.
    LockDiffers,
    /// The start check found something wrong after the install (`first` is for the log).
    CheckFailed { first: String },
    /// The disk refused something else.
    Disk(std::io::ErrorKind),
}

impl From<files::Odd> for Failure {
    fn from(o: files::Odd) -> Failure {
        match o {
            files::Odd::Link => {
                Failure::Odd("a link or junction is in a folder this install would use")
            }
            files::Odd::Taken => {
                Failure::Odd("a folder this install needs to make is already there")
            }
            files::Odd::Disk(k) => Failure::Disk(k),
            files::Odd::Record => {
                Failure::Unfinished("the record of what was installed can't be written")
            }
            files::Odd::NoInterpreter => {
                Failure::Unfinished("the environment names no interpreter")
            }
        }
    }
}

/// The install: what it reads, where it writes and what it uses.
pub struct Setup<'a> {
    pub pin: &'a Pin,
    pub roots: &'a Roots,
    /// The shipped lock's text.
    pub lock_text: &'a str,
    /// The app's data folder (downloads of the archive land under it).
    pub data_dir: &'a Path,
    pub chain: &'a dyn Chain,
    pub fetch: &'a mut dyn Fetch,
    pub uv: &'a dyn Runner,
    pub fs: &'a dyn Fs,
    pub disk: &'a dyn Disk,
    /// The environment (for uv's place).
    pub env: &'a dyn Fn(&str) -> Option<OsString>,
    /// Where Python is installed, read from the registry (nothing is run to find it).
    pub registry: &'a dyn python::Registry,
    /// `hub.gaming`: the cause while it holds.
    pub gaming: &'a dyn Fn() -> Option<Cause>,
    pub limits: unpack::Limits,
    /// The time as text, for the record.
    pub now: &'a dyn Fn() -> String,
    /// One line for the log: ids and error classes only, never an address or a path.
    pub log: &'a dyn Fn(&str),
}

/// The folder for the maker's work while it installs: the lock for uv.
const LOCK_DIR: &str = "_lock";
/// uv's cache, inside the judged install folder (`UV_CACHE_DIR`): what `--offline` finds there was
/// put there by this install, not by another account.
pub const CACHE_DIR: &str = "_uv-cache";
/// uv's own Python folder (`UV_PYTHON_INSTALL_DIR`), always empty: no interpreter comes from it.
pub const PYTHON_DIR: &str = "_uv-python";
/// Room the archive step wants on the install folder's drive (the script's `Assert-Space 6GB`) and
/// the margin beyond it.
pub const ARCHIVE_ROOM: u64 = 6 << 30;
pub const ROOM_MARGIN: u64 = 1 << 30;

impl Setup<'_> {
    /// Runs the install to its end or its first stop.
    pub fn run(&mut self, asked: Asked, emit: &mut dyn FnMut(Event)) -> Result<Done, Failure> {
        self.refuse_if_gaming()?;
        self.pin_ok()?;
        // The folder is judged before anything in it is read, so a folder another account can change is
        // never trusted for its record either. (The step runs again in its place, and says so.)
        self.judge_root()?;
        let state = self.state()?;
        let steps = plan(state);
        let of = steps.len();
        let mut n = 0usize;
        let mut wheels = asked.wheels;
        let mut env = EnvState::default();
        for step in Step::ALL {
            if !steps.contains(&step) {
                emit(Event::Skipped(step));
                continue;
            }
            self.refuse_if_gaming()?;
            n += 1;
            emit(Event::Step { n, of, step });
            (self.log)(&format!("setup: {}", step.id()));
            self.step(step, &mut env, &mut wheels)?;
        }
        let models = self.models(&asked.models, emit)?;
        Ok(Done {
            set_up: state != State::Installed,
            models,
        })
    }

    /// The folder, then what is already in it: nothing there is trusted unless it is a plain file
    /// or folder owned by this user, SYSTEM or Administrators that no other account can change.
    fn judge_root(&self) -> Result<(), Failure> {
        let root = self.roots.root();
        root::judge(self.chain.facts(root).as_deref()).map_err(Failure::Folder)?;
        root::judge_inside(self.chain.subtree(root).as_deref()).map_err(Failure::Folder)
    }

    /// A program this install runs, judged as the folder is: the file and every folder above it.
    fn judge_program(&self, which: Program, p: &Path) -> Result<(), Failure> {
        root::judge_tool(self.chain.facts(p).as_deref())
            .map_err(|why| Failure::Program { which, why })
    }

    fn cache_dir(&self) -> PathBuf {
        self.roots.root().join(CACHE_DIR)
    }

    fn refuse_if_gaming(&self) -> Result<(), Failure> {
        match (self.gaming)() {
            Some(c) => Err(Failure::Gaming(c)),
            None => Ok(()),
        }
    }

    fn dir(&self) -> PathBuf {
        self.pin.dir()
    }

    fn app(&self) -> PathBuf {
        self.dir().join("app")
    }

    /// The pinned values this install relies on, checked again here (the pin was read strictly,
    /// but the install is the one place that writes).
    fn pin_ok(&self) -> Result<(), Failure> {
        let p = self.pin;
        if p.root != self.roots.root() || p.image_models != self.roots.models() {
            return Err(Failure::Pin("the pin's folders are not the ones confirmed"));
        }
        if p.folder.len() != 12 || !p.commit.starts_with(&p.folder) {
            return Err(Failure::Pin("the pin's folder is not its commit's"));
        }
        if p.archive_file != format!("{}.zip", p.commit)
            || !p.archive.ends_with(&format!("/{}", p.archive_file))
        {
            return Err(Failure::Pin("the archive is not this commit's zip"));
        }
        if !crate::download::request::file_name_ok(&p.lock, 64) {
            return Err(Failure::Pin("the lock's name is odd"));
        }
        let lock = Lock::parse(self.lock_text).map_err(|_| Failure::LockDiffers)?;
        if lock.body_sha256 != p.lock_sha256 {
            return Err(Failure::LockDiffers);
        }
        Ok(())
    }

    /// What the disk says (the script's lines 422 to 426).
    fn state(&self) -> Result<State, Failure> {
        match install::Install::read(self.fs, self.pin) {
            Ok(_) => return Ok(State::Installed),
            Err(Verdict::NotInstalled) => {}
            Err(Verdict::NeedsRepair { first }) => return Err(Failure::NeedsRepair(first)),
            Err(Verdict::Ok) => {}
        }
        let app = self.app();
        match fs::symlink_metadata(&app) {
            Ok(m) if is_reparse(&m) || !m.is_dir() => {
                Err(Failure::Odd("the app folder is not a plain folder"))
            }
            Ok(_) => {
                let main = app.join("main.py");
                match fs::symlink_metadata(&main) {
                    Ok(m) if m.is_file() && !is_reparse(&m) => {
                        // An app folder with no record is not adopted: nothing proves what is in it
                        // (the archive that made it is gone). It is this install's own fixed name,
                        // so it is removed (never through a link) and unpacked again.
                        files::remove_tree(&app)?;
                        Ok(State::Fresh)
                    }
                    _ => Err(Failure::Odd(
                        "the app folder is there with no record and no program in it",
                    )),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::Fresh),
            Err(e) => Err(Failure::Disk(e.kind())),
        }
    }

    fn step(
        &mut self,
        step: Step,
        env: &mut EnvState,
        wheels: &mut Option<WheelsYes>,
    ) -> Result<(), Failure> {
        match step {
            Step::Root => self.judge_root(),
            Step::Archive => self.archive(env),
            Step::Verify => self.verify(env),
            Step::Unpack => self.unpack(env),
            Step::Swap => self.swap(),
            Step::Python => self.python(env),
            Step::Venv => self.venv(env),
            Step::Lock => self.lock(),
            Step::Requirements => self.requirements(env, wheels),
            Step::Beside => files::write_beside(self.pin).map_err(Failure::from),
            Step::Record => {
                let v = env
                    .version
                    .map_or_else(|| "unknown".to_string(), |(a, b, c)| format!("{a}.{b}.{c}"));
                files::write_record(self.pin, &v, &(self.now)(), env.found.as_deref())
                    .map_err(Failure::from)?;
                self.drop_archive();
                Ok(())
            }
            Step::Check => match install::check(self.fs, self.pin, false) {
                Verdict::Ok => Ok(()),
                Verdict::NotInstalled => Err(Failure::CheckFailed {
                    first: "no record".into(),
                }),
                Verdict::NeedsRepair { first } => Err(Failure::CheckFailed { first }),
            },
        }
    }

    // ---- the archive ----

    fn archive_request(&self) -> Request {
        archive_request(self.pin)
    }

    fn archive(&mut self, env: &mut EnvState) -> Result<(), Failure> {
        if self.dir().join("_kept").exists() {
            return Err(Failure::Odd("an earlier swap did not finish"));
        }
        let need = ARCHIVE_ROOM + ROOM_MARGIN;
        if let Some(free) = self.disk.free(self.roots.root()) {
            if free < need {
                return Err(Failure::NoRoom { need, free });
            }
        }
        let req = self.archive_request();
        let to = Destination::under(self.data_dir)
            .map_err(|_| Failure::Pin("the app's data folder is not a plain folder"))?;
        match self.fetch.fetch(&req, &to, &req.id) {
            Fetched::Here(path) => {
                env.zip = Some(path);
                Ok(())
            }
            why => Err(Failure::Fetch {
                what: What::Archive,
                why,
            }),
        }
    }

    /// Opens the archive once (nobody else may write to it or delete it while it is open), reads
    /// it through the pinned SHA-256 and size, and keeps that same open file for the unpack.
    fn verify(&mut self, env: &mut EnvState) -> Result<(), Failure> {
        let path = env.zip.clone().ok_or(Failure::Odd("no archive"))?;
        let mut o = fs::OpenOptions::new();
        o.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Readers only (FILE_SHARE_READ), and a link is opened as itself and refused below.
            o.share_mode(1).custom_flags(0x0020_0000);
        }
        let mut f = o.open(&path).map_err(|e| Failure::Disk(e.kind()))?;
        let m = f.metadata().map_err(|e| Failure::Disk(e.kind()))?;
        if !m.is_file() || is_plain_handle_refused(&path) {
            return Err(Failure::Mismatch);
        }
        let mut h = Sha256::new();
        let n = std::io::copy(&mut f, &mut h).map_err(|e| Failure::Disk(e.kind()))?;
        let size_ok = self.pin.archive_bytes == 0 || self.pin.archive_bytes == n;
        if !size_ok || hex(&h.finalize()) != self.pin.archive_sha256 {
            // It changed after the core checked it: the file is not kept.
            drop(f);
            let _ = fs::remove_file(&path);
            return Err(Failure::Mismatch);
        }
        f.seek(SeekFrom::Start(0))
            .map_err(|e| Failure::Disk(e.kind()))?;
        env.opened = Some(f);
        Ok(())
    }

    fn unpack(&mut self, env: &mut EnvState) -> Result<(), Failure> {
        let f = env.opened.take().ok_or(Failure::Odd("no archive"))?;
        let dir = self.dir();
        fs::create_dir_all(&dir).map_err(|e| Failure::Disk(e.kind()))?;
        let m = fs::symlink_metadata(&dir).map_err(|e| Failure::Disk(e.kind()))?;
        if !m.is_dir() || is_reparse(&m) {
            return Err(Failure::Odd("the install folder is not a plain folder"));
        }
        let new = dir.join("app.new");
        files::remove_tree(&new)?;
        let stop = || (self.gaming)().is_some();
        let r = unpack::extract(f, &new, &self.limits, &stop);
        match r {
            Ok(rep) => {
                (self.log)(&format!(
                    "setup: unpacked {} files, {} left out",
                    rep.files, rep.skipped
                ));
                Ok(())
            }
            Err(e) => {
                let _ = files::remove_tree(&new);
                match (e, (self.gaming)()) {
                    (unpack::Error::Stopped, Some(c)) => Err(Failure::Gaming(c)),
                    (e, _) => Err(Failure::Unpack(e)),
                }
            }
        }
    }

    fn swap(&mut self) -> Result<(), Failure> {
        let dir = self.dir();
        if dir.join("_kept").exists() {
            return Err(Failure::Odd("an earlier swap did not finish"));
        }
        files::move_new(&dir.join("app.new"), &self.app())?;
        // The downloaded archive is kept until the record is written (plan M2): a run that stops
        // at the online parts starts again from the root, and finds the archive already on this PC
        // instead of asking for it a second time.
        Ok(())
    }

    /// The downloaded archive is done with (the record is written).
    fn drop_archive(&self) {
        if let Ok(to) = Destination::under(self.data_dir) {
            let req = self.archive_request();
            if let Ok(p) = to.file_for(&req) {
                let _ = fs::remove_file(p);
            }
        }
    }

    // ---- the environment ----

    fn find_uv(&self, env: &mut EnvState) -> Result<PathBuf, Failure> {
        if let Some(p) = &env.uv {
            return Ok(p.clone());
        }
        let is_file =
            |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && !is_reparse(&m));
        let found = uv::find(self.env, &is_file).ok_or(Failure::NoUv)?;
        self.judge_program(Program::Uv, &found)?;
        env.uv = Some(found.clone());
        Ok(found)
    }

    fn call(&self, env: &mut EnvState, step: Step, args: Vec<String>) -> Result<uv::Ran, Failure> {
        let exe = self.find_uv(env)?;
        // Judged again before every start, so the guarantee is local to the start itself.
        self.judge_program(Program::Uv, &exe)?;
        if let Some(py) = env.found.clone() {
            self.judge_program(Program::Python, &py)?;
            if let Some(dll) = self.dll_of(&py) {
                self.judge_program(Program::Python, &dll)?;
            }
        }
        let call = Call {
            args,
            cwd: self.roots.root().to_path_buf(),
            cache: self.cache_dir(),
            pythons: self.roots.root().join(PYTHON_DIR),
        };
        let ran = self
            .uv
            .run(&exe, &call, uv::CALL_LIMIT)
            .map_err(|_| Failure::Uv {
                step,
                tail: "did not start".into(),
            })?;
        if ran.code.is_none() {
            return Err(Failure::UvTimeout { step });
        }
        Ok(ran)
    }

    fn venv_python(&self) -> PathBuf {
        self.app().join(".venv").join("Scripts").join("python.exe")
    }

    fn python(&mut self, env: &mut EnvState) -> Result<(), Failure> {
        let v = self.call(env, Step::Python, uv::args_version())?;
        let found = uv::parse_version(&v.out).ok_or(Failure::Uv {
            step: Step::Python,
            tail: "version not understood".into(),
        })?;
        if !uv::at_least(found, &self.pin.uv_min) {
            return Err(Failure::UvOld { found });
        }
        env.version = Some(found);
        // The interpreter is chosen from the registry's entries, none of them run, and each is
        // judged (file, library, whole folder, every folder above) before uv is told its path.
        let mut refused = None;
        for text in python::candidates(self.registry, &self.pin.python) {
            let Some(py) = uv::python_path(&text) else {
                continue;
            };
            match self.judge_interpreter(&py) {
                Ok(()) => {
                    env.found = Some(py);
                    return Ok(());
                }
                Err(e) => refused = Some(e),
            }
        }
        Err(refused.unwrap_or(Failure::NoPython))
    }

    /// `python3xx.dll` beside the interpreter, for the pinned `3.xx`.
    fn dll_of(&self, py: &Path) -> Option<PathBuf> {
        let (a, b) = found_py_major_minor(&self.pin.python);
        py.parent().map(|d| d.join(format!("python{a}{b}.dll")))
    }

    /// An interpreter: the file, its library, and everything in its folder (the standard library
    /// loads at every start), judged like the install folder is.
    fn judge_interpreter(&self, py: &Path) -> Result<(), Failure> {
        self.judge_program(Program::Python, py)?;
        let dll = self.dll_of(py).ok_or(Failure::NoPython)?;
        self.judge_program(Program::Python, &dll)?;
        let dir = py.parent().ok_or(Failure::NoPython)?;
        root::judge_inside(self.chain.subtree(dir).as_deref()).map_err(|why| Failure::Program {
            which: Program::Python,
            why,
        })
    }

    fn venv(&mut self, env: &mut EnvState) -> Result<(), Failure> {
        let found = env.found.clone().ok_or(Failure::NoPython)?;
        // An environment this run did not make is never used: it is removed (never through a link)
        // and made again.
        files::remove_tree(&self.app().join(".venv"))?;
        let args = uv::args_venv(&found, &self.app().join(".venv"))
            .ok_or(Failure::Pin("a path is not text"))?;
        let r = self.call(env, Step::Venv, args)?;
        if r.code != Some(0) {
            return Err(Failure::Uv {
                step: Step::Venv,
                tail: uv::last_lines(&format!("{}\n{}", r.err, r.out), 8),
            });
        }
        Ok(())
    }

    fn lock_path(&self) -> PathBuf {
        self.roots.root().join(LOCK_DIR).join(&self.pin.lock)
    }

    /// Writes the shipped lock for uv to read, and reads it back through the pin's hash.
    fn lock(&mut self) -> Result<(), Failure> {
        let dir = self.roots.root().join(LOCK_DIR);
        files::remove_tree(&dir)?;
        fs::create_dir_all(&dir).map_err(|e| Failure::Disk(e.kind()))?;
        fs::write(self.lock_path(), self.lock_text).map_err(|e| Failure::Disk(e.kind()))?;
        self.lock_checked().map(|_| ())
    }

    /// The lock file as it is now, which must be the pin's.
    fn lock_checked(&self) -> Result<Lock, Failure> {
        let text = fs::read_to_string(self.lock_path()).map_err(|e| Failure::Disk(e.kind()))?;
        let lock = Lock::parse(&text).map_err(|_| Failure::LockDiffers)?;
        if lock.body_sha256 == self.pin.lock_sha256 {
            Ok(lock)
        } else {
            Err(Failure::LockDiffers)
        }
    }

    fn requirements(
        &mut self,
        env: &mut EnvState,
        wheels: &mut Option<WheelsYes>,
    ) -> Result<(), Failure> {
        // Read again right before uv reads it: the file was hashed a step ago.
        let lock = self.lock_checked()?;
        let online = match wheels.take() {
            Some(y) if y.key == wheels_key(self.pin) => true,
            Some(_) => return Err(Failure::Pin("the yes is not for this lock")),
            None => false,
        };
        let py = self.venv_python();
        let args = uv::args_pip(self.pin, &py, &self.lock_path(), online)
            .ok_or(Failure::Pin("a path is not text"))?;
        let r = self.call(env, Step::Requirements, args)?;
        if r.code != Some(0) {
            if !online {
                // The cache lacks parts: nothing else changed. The yes is asked, then this runs again.
                return Err(Failure::NeedsWheels(WheelsAsk::for_pin(self.pin, &lock)));
            }
            return Err(Failure::Uv {
                step: Step::Requirements,
                tail: uv::last_lines(&format!("{}\n{}", r.err, r.out), 8),
            });
        }
        files::remove_tree(&self.roots.root().join(LOCK_DIR))?;
        Ok(())
    }

    // ---- the model files ----

    /// Each pinned model file asked for, in the pin's order, through the core and its card.
    fn models(
        &mut self,
        ids: &[String],
        emit: &mut dyn FnMut(Event),
    ) -> Result<Vec<(String, PathBuf)>, Failure> {
        let pin = self.pin;
        let mut wanted: Vec<&Download> = Vec::new();
        for id in ids {
            if !pin.downloads.iter().any(|d| &d.id == id) {
                return Err(Failure::Pin("a model file is not one the pin lists"));
            }
        }
        for d in &pin.downloads {
            if ids.contains(&d.id) {
                if d.gated {
                    return Err(Failure::Pin("a model file wants a sign-in"));
                }
                if !self.pin.model_folders.contains(&d.folder) {
                    return Err(Failure::Pin("a model file is not in a model folder"));
                }
                wanted.push(d);
            }
        }
        let to = Destination::at(self.roots.models())
            .map_err(|_| Failure::Pin("the model folder is not a plain folder"))?;
        let mut out: Vec<(String, PathBuf)> = Vec::new();
        for (key, title, files) in model_groups(pin, &wanted) {
            self.refuse_if_gaming()?;
            for d in &files {
                (self.log)(&format!("setup: model {}", d.id));
            }
            let reqs: Vec<Request> = files
                .iter()
                .map(|d| Request::from_pin(self.pin, d))
                .collect();
            // One card and one yes for the files of a model (plan M1).
            let mut on_file = |n: usize, of: usize, id: &str| {
                emit(Event::Model {
                    n,
                    of,
                    id: id.to_string(),
                });
            };
            match self
                .fetch
                .fetch_many(&title, &reqs, &to, &key, &mut on_file)
            {
                Ok(paths) => {
                    for (d, p) in files.iter().zip(paths) {
                        out.push((d.id.clone(), p));
                    }
                }
                Err(why) => {
                    return Err(Failure::Fetch {
                        what: What::Model(files.first().map_or_else(String::new, |d| d.id.clone())),
                        why,
                    })
                }
            }
        }
        // The pin's order, whatever the order of the groups.
        out.sort_by_key(|(id, _)| {
            self.pin
                .downloads
                .iter()
                .position(|d| &d.id == id)
                .unwrap_or(usize::MAX)
        });
        Ok(out)
    }
}

/// The files asked for, grouped by the video model that lists them (the model's title is the
/// card's, its id the card's key); a file no model lists is a group of its own.
fn model_groups<'p>(
    pin: &'p Pin,
    wanted: &[&'p Download],
) -> Vec<(String, String, Vec<&'p Download>)> {
    let mut left: Vec<&Download> = wanted.to_vec();
    let mut groups = Vec::new();
    let mut models: Vec<_> = pin.video_models.iter().collect();
    models.sort_by_key(|m| m.rank);
    for m in models {
        let mine: Vec<&Download> = left
            .iter()
            .copied()
            .filter(|d| m.files.contains(&d.id))
            .collect();
        if mine.is_empty() {
            continue;
        }
        left.retain(|d| !mine.iter().any(|x| x.id == d.id));
        groups.push((format!("model-{}", m.id), m.title.clone(), mine));
    }
    for d in left {
        groups.push((d.id.clone(), d.title.clone(), vec![d]));
    }
    groups
}

/// The archive's request: the pin's own address, size and SHA-256 (the card and the pre-check
/// both read where its partial file would be from it).
pub fn archive_request(p: &Pin) -> Request {
    Request {
        id: "comfyui-archive".into(),
        title: "the picture and video maker".into(),
        repo: archive_repo(&p.archive).unwrap_or_else(|| "unknown/unknown".into()),
        revision: p.commit.clone(),
        file: p.archive_file.clone(),
        folder: "comfyui".into(),
        url: p.archive.clone(),
        hosts: p.archive_hosts.clone(),
        bytes: (p.archive_bytes > 0).then_some(p.archive_bytes),
        sha256: p.archive_sha256.clone(),
        licence: format!("{}: open source.", p.licence),
    }
}

/// What the steps hand to each other within one run.
#[derive(Default)]
struct EnvState {
    zip: Option<PathBuf>,
    opened: Option<fs::File>,
    uv: Option<PathBuf>,
    version: Option<(u64, u64, u64)>,
    found: Option<PathBuf>,
}

/// `(3, 12)` from a pinned Python request such as `3.12` or `3.12.4` (digits only, else `(0, 0)`).
pub fn found_py_major_minor(req: &str) -> (u64, u64) {
    let mut it = req.split('.').map(|x| x.parse::<u64>().ok());
    match (it.next().flatten(), it.next().flatten()) {
        (Some(a), Some(b)) => (a, b),
        _ => (0, 0),
    }
}

/// `owner/name` of a GitHub archive address (`https://github.com/<owner>/<name>/archive/<commit>.zip`).
fn archive_repo(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let mut it = rest.split('/');
    let _host = it.next()?;
    let owner = it.next()?;
    let name = it.next()?;
    Some(format!("{owner}/{name}"))
}

/// Whether the path now names a link (the open used the link-refusing flag; this looks again).
fn is_plain_handle_refused(path: &Path) -> bool {
    fs::symlink_metadata(path).map_or(true, |m| is_reparse(&m) || !m.is_file())
}
