//! What the Engines block reads from this PC before it says anything (G4f part 2; plan section
//! 1.2, "the precheck"): the setup's judgements without downloading or running anything. It is
//! pure inspection through seams, so it reads nothing the tests didn't give it, and it fails
//! closed: a reading that can't be made is a refusal, never a pass.
//!
//! - [`probe`]: the install folder ([`Roots::confined`], [`root::judge`], [`root::judge_inside`]),
//!   then, where setting up is still to do, uv ([`uv::find`], [`root::judge_tool`]) and the Pythons
//!   the registry names ([`python::candidates`] with `judge_tool` and `judge_inside`), then what
//!   the disk says about this pin's copy ([`Install::read`]). The uv version is not read (that
//!   would run uv), so a uv that is too old shows only in a run.
//! - The lines of Which folders are built from the facts the reading returned, never from the
//!   refusal's log text.
//! - It runs off the page's thread, on the block's first draw and on a press, never on a timer.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::words::{cant_of, Cant, Cx, Folder, Problem};
use crate::download::disk::Disk;
use crate::generate::files::{self, Opener};
use crate::library::{self, Sizes};
use crate::route_comfy::install::{self, Fs, Install, Verdict};
use crate::route_comfy::pin::{Download, Pin, VideoModel};
use crate::route_comfy::setup::python::{self, Registry};
use crate::route_comfy::setup::root::{self, Chain, Fact, Refusal, Roots, HAZARD_MASK, WRITE_MASK};
use crate::route_comfy::setup::{found_py_major_minor, uv, CACHE_DIR};

/// What the pre-check asks of the environment.
pub type Env = Arc<dyn Fn(&str) -> Option<OsString> + Send + Sync>;

/// Everything the block reads, behind seams.
#[derive(Clone)]
pub struct Seams {
    pub chain: Arc<dyn Chain + Send + Sync>,
    pub fs: Arc<dyn Fs + Send + Sync>,
    pub registry: Arc<dyn Registry + Send + Sync>,
    pub env: Env,
    /// Whether a plain file (no link) is at the path.
    pub is_file: Arc<dyn Fn(&Path) -> bool + Send + Sync>,
    /// Whether anything is at the path: a file, or a folder with something in it.
    pub something: Arc<dyn Fn(&Path) -> bool + Send + Sync>,
    pub disk: Arc<dyn Disk>,
    pub sizes: Arc<dyn Sizes>,
    pub opener: Arc<dyn Opener>,
}

impl Seams {
    /// This PC.
    pub fn real() -> Seams {
        Seams {
            chain: Arc::new(root::RealChain),
            fs: Arc::new(install::RealFs),
            registry: Arc::new(python::RealRegistry),
            env: Arc::new(|n| std::env::var_os(n)),
            is_file: Arc::new(|p| {
                std::fs::symlink_metadata(p)
                    .is_ok_and(|m| m.is_file() && !crate::download::disk::is_reparse(&m))
            }),
            something: Arc::new(|p| match std::fs::symlink_metadata(p) {
                Ok(m) if m.is_dir() && !crate::download::disk::is_reparse(&m) => {
                    std::fs::read_dir(p).is_ok_and(|mut d| d.next().is_some())
                }
                Ok(_) => true,
                Err(_) => false,
            }),
            disk: Arc::new(crate::download::disk::RealDisk),
            sizes: Arc::new(library::RealSizes),
            opener: Arc::new(files::Shell),
        }
    }
}

/// What the disk says about this pin's copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disked {
    /// Nothing of it.
    Nothing,
    /// An earlier run left something (a partial download, the app folder, the cache).
    Unfinished,
    /// A record of this pin is there, and it reads.
    Recorded,
    /// A copy is there and it doesn't match.
    Changed,
}

/// The video model Set up would ask for, and what of it is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelNote {
    pub id: String,
    pub title: String,
    /// Ids of the files not all here (the pin's order).
    pub missing: Vec<String>,
    /// The bytes still to get; `None` when a missing file has no size.
    pub to_get: Option<u64>,
}

impl ModelNote {
    pub fn all_here(&self) -> bool {
        self.missing.is_empty()
    }
}

/// What the pre-check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Why it can't be set up here, with the folders to list.
    pub cant: Option<(Cant, Vec<Folder>)>,
    /// What the disk says (not read when `cant`).
    pub disk: Disked,
    /// Free bytes on the install folder's drive (`None`: not known).
    pub free: Option<u64>,
    pub model: Option<ModelNote>,
    pub cx: Cx,
}

fn shown(p: &str) -> String {
    crate::service::shown(p, 200)
}

/// Pure: the lines of Which folders for a refusal, from the facts that were read.
pub fn folders_for(cant: &Cant, facts: &[Fact]) -> Vec<Folder> {
    let n = facts.len();
    let mut out = Vec::new();
    for (i, f) in facts.iter().enumerate() {
        let path = shown(&f.path);
        let mut add = |why: Problem| {
            out.push(Folder {
                path: path.clone(),
                why,
            })
        };
        let hard = f.exists && (f.reparse || !f.owner_trusted);
        match cant {
            Cant::Hard => {
                if f.exists && f.reparse {
                    add(Problem::Link);
                }
                if f.exists && !f.owner_trusted {
                    add(Problem::Owner(f.owner.clone()));
                }
            }
            Cant::Above => {
                // Only the folders above the install folder.
                if f.exists && i + 1 < n {
                    for o in f.others.iter().filter(|o| o.mask & HAZARD_MASK != 0) {
                        add(Problem::Rename(o.name.clone()));
                    }
                }
            }
            Cant::NotLocked => {
                if i + 1 == n && f.exists {
                    for o in f.others.iter().filter(|o| o.mask & WRITE_MASK != 0) {
                        add(Problem::ChangeIn(o.name.clone()));
                    }
                }
            }
            Cant::Python | Cant::Uv => {
                if hard {
                    if f.reparse {
                        add(Problem::Link);
                    }
                    if !f.owner_trusted {
                        add(Problem::Owner(f.owner.clone()));
                    }
                }
                if f.exists {
                    if i + 1 < n {
                        for o in f.others.iter().filter(|o| o.mask & HAZARD_MASK != 0) {
                            add(Problem::Rename(o.name.clone()));
                        }
                    }
                    // The file and the folder it sits in.
                    if i + 2 >= n {
                        for o in f.others.iter().filter(|o| o.mask & WRITE_MASK != 0) {
                            add(Problem::Change(o.name.clone()));
                        }
                    }
                }
            }
            Cant::Inside => {
                if f.reparse {
                    add(Problem::Link);
                } else if !f.owner_trusted {
                    add(Problem::Owner(f.owner.clone()));
                } else {
                    for o in f.others.iter().filter(|o| o.mask & WRITE_MASK != 0) {
                        add(Problem::Change(o.name.clone()));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Whether the file's bytes are on this PC (a plain file of the pinned size).
fn here(sizes: &dyn Sizes, pin: &Pin, d: &Download) -> bool {
    library::file_size(sizes, pin, d).is_some_and(|len| len > 0 && (d.bytes == 0 || len == d.bytes))
}

/// The video model Set up asks for: the stored pick when the data lists it, else the lowest rank
/// all here, else the lowest rank (the Models section's rule).
pub fn model_note(pin: &Pin, sizes: &dyn Sizes, pick: Option<&str>) -> Option<ModelNote> {
    let m: &VideoModel = pick
        .and_then(|id| pin.video_model(id))
        .or_else(|| pin.default_video_model(&|d| here(sizes, pin, d)))?;
    let files = m.download_files(pin);
    let missing: Vec<&&Download> = files.iter().filter(|d| !here(sizes, pin, d)).collect();
    let to_get = (!missing.is_empty() && missing.iter().all(|d| d.bytes > 0))
        .then(|| missing.iter().map(|d| d.bytes).sum());
    Some(ModelNote {
        id: m.id.clone(),
        title: m.title.clone(),
        missing: missing.iter().map(|d| d.id.clone()).collect(),
        to_get,
    })
}

/// The words' context for this pin.
pub fn context(pin: &Pin, model: Option<&ModelNote>) -> Cx {
    Cx {
        root: files::shown_path(&pin.root),
        drive: library::drive_of(&pin.root).unwrap_or_default(),
        folder: files::shown_path(&pin.dir()),
        model: model.map(|m| m.title.clone()),
        python: pin.python.clone(),
        uv_min: pin.uv_min.clone(),
    }
}

/// Reads this PC and says whether setting up can start, and what is there already. `data` is the
/// app's data folder (where the archive's partial file would be), `pick` the stored video model.
pub fn probe(pin: &Pin, seams: &Seams, data: &Path, pick: Option<&str>) -> Found {
    let model = model_note(pin, &*seams.sizes, pick);
    let cx = context(pin, model.as_ref());
    let free = free_on(pin, &*seams.disk);
    let found = |cant: Option<(Cant, Vec<Folder>)>, disk: Disked| Found {
        cant,
        disk,
        free,
        model: model.clone(),
        cx: cx.clone(),
    };
    // The folder first: nothing in it is read before it is judged.
    let roots = match Roots::confined(pin) {
        Ok(r) => r,
        Err(r) => return found(Some((cant_of(&r), Vec::new())), Disked::Nothing),
    };
    let facts = seams.chain.facts(roots.root());
    if let Err(r) = root::judge(facts.as_deref()) {
        let cant = cant_of(&r);
        let lines = facts
            .as_deref()
            .map_or_else(Vec::new, |f| folders_for(&cant, f));
        return found(Some((cant, lines)), Disked::Nothing);
    }
    let inside = seams.chain.subtree(roots.root());
    if let Err(r) = root::judge_inside(inside.as_deref()) {
        let cant = cant_of(&r);
        let lines = inside
            .as_deref()
            .map_or_else(Vec::new, |f| folders_for(&cant, f));
        return found(Some((cant, lines)), Disked::Nothing);
    }
    let disk = disk_state(pin, seams, data);
    // Programs matter where setting up is still to do.
    if matches!(disk, Disked::Nothing | Disked::Unfinished) {
        if let Some(cant) = programs(pin, seams) {
            return found(Some(cant), disk);
        }
    }
    found(None, disk)
}

/// Free bytes where the install folder goes: its own drive, asked of the nearest folder that is
/// there (a folder that doesn't exist yet has no free space of its own).
fn free_on(pin: &Pin, disk: &dyn Disk) -> Option<u64> {
    pin.root.ancestors().find_map(|p| disk.free(p))
}

fn disk_state(pin: &Pin, seams: &Seams, data: &Path) -> Disked {
    match Install::read(&*seams.fs, pin) {
        Ok(_) => return Disked::Recorded,
        Err(Verdict::NeedsRepair { .. }) => return Disked::Changed,
        Err(_) => {}
    }
    let part = crate::download::Destination::under(data)
        .ok()
        .and_then(|d| {
            d.part_for(&crate::route_comfy::setup::archive_request(pin))
                .ok()
        });
    let left = [part, Some(pin.dir()), Some(pin.root.join(CACHE_DIR))];
    if left.iter().flatten().any(|p| (seams.something)(p)) {
        Disked::Unfinished
    } else {
        Disked::Nothing
    }
}

/// uv, then the Python the registry names: the first thing that is missing or refused.
fn programs(pin: &Pin, seams: &Seams) -> Option<(Cant, Vec<Folder>)> {
    let is_file = |p: &Path| (seams.is_file)(p);
    let Some(exe) = uv::find(&*seams.env, &is_file) else {
        return Some((Cant::NoUv, Vec::new()));
    };
    if let Err(c) = tool(seams, &exe, Cant::Uv) {
        return Some(c);
    }
    let candidates = python::candidates(&*seams.registry, &pin.python);
    if candidates.is_empty() {
        return Some((Cant::NoPython, Vec::new()));
    }
    let mut refused = None;
    for text in candidates {
        let Some(py) = uv::python_path_with(&text, &is_file) else {
            continue;
        };
        match interpreter(pin, seams, &py) {
            Ok(()) => return None,
            Err(c) => refused = Some(c),
        }
    }
    Some(refused.unwrap_or((Cant::NoPython, Vec::new())))
}

/// A program's file and every folder above it.
fn tool(seams: &Seams, p: &Path, which: Cant) -> Result<(), (Cant, Vec<Folder>)> {
    let facts = seams.chain.facts(p);
    match root::judge_tool(facts.as_deref()) {
        Ok(()) => Ok(()),
        Err(Refusal::Unreadable) => Err((Cant::ProgramUnreadable, Vec::new())),
        Err(_) => {
            let lines = facts
                .as_deref()
                .map_or_else(Vec::new, |f| folders_for(&which, f));
            Err((which, lines))
        }
    }
}

/// An interpreter: the file, its library, and everything in its folder.
fn interpreter(pin: &Pin, seams: &Seams, py: &Path) -> Result<(), (Cant, Vec<Folder>)> {
    tool(seams, py, Cant::Python)?;
    let (a, b) = found_py_major_minor(&pin.python);
    let dir = py
        .parent()
        .ok_or((Cant::NoPython, Vec::new()))?
        .to_path_buf();
    let dll: PathBuf = dir.join(format!("python{a}{b}.dll"));
    tool(seams, &dll, Cant::Python)?;
    let inside = seams.chain.subtree(&dir);
    match root::judge_inside(inside.as_deref()) {
        Ok(()) => Ok(()),
        Err(Refusal::Unreadable) => Err((Cant::ProgramUnreadable, Vec::new())),
        Err(_) => {
            let lines = inside
                .as_deref()
                .map_or_else(Vec::new, |f| folders_for(&Cant::Inside, f));
            Err((Cant::Python, lines))
        }
    }
}
