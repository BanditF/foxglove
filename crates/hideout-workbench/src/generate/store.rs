//! The job store of pictures and videos (G5a, plan H4): `<data>\generate\jobs.json`, the index
//! the list and the gallery read, and `<data>\generate\jobs\<id>.json`, one record per job with
//! what its page recaps (what was asked for and what it was made with). Only the read side and
//! the removal of a job are used by the app in G5a: nothing writes a job yet but the tests and
//! renders, which write fixtures.
//!
//! Read like the conversation store ([`crate::store`]): a size cap before anything is parsed, a
//! version, one bad entry dropped alone (its record is left alone), a file that isn't an index at
//! all set aside as `.bad` (our own file only, never one we didn't write), and every write a
//! temporary file moved over the real one with [`crate::store::replace_file`]. Every text in a
//! record is untrusted: it is written out as one line and cut when read.
//!
//! A job's files are named by the index (`file`, `poster`: names, never paths) and live in the
//! outputs folder; the app reaches them only through [`crate::pictures`]'s checks.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use hideout_acp::visible;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::words::Cause;

/// The index's file name.
pub const INDEX: &str = "jobs.json";
/// The folder of per-job records, beside the index.
pub const RECORDS: &str = "jobs";
/// The folder of thumbnails, beside the index.
pub const THUMBS: &str = "thumbs";
/// The index's version.
pub const VERSION: u32 = 1;
/// A file larger than this is not read: the index of 500 jobs is about 150 KiB.
pub const MAX_BYTES: u64 = 2 * 1024 * 1024;
/// The most jobs the app keeps in view.
pub const MAX_JOBS: usize = 500;
/// The longest title, in characters (a list row's, and a page's heading).
pub const TITLE: usize = 60;
/// The longest description, in characters.
pub const DESCRIPTION: usize = 2_000;
/// The longest word of a setting or a name.
const WORD: usize = 80;

/// Whether `id` names a job: `g-` and 16 lowercase hex digits (also a valid child row id).
pub fn id_ok(id: &str) -> bool {
    id.strip_prefix("g-")
        .is_some_and(|h| h.len() == 16 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// A file name the index may carry: one name, no folder, no stream, no device, not hidden.
pub fn file_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && !name.ends_with(['.', ' '])
        && !name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control)
}

/// What a job makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Picture,
    Video,
}

/// Where a job is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// In line, or paused for gaming or a game reservation.
    Waiting,
    /// Being made.
    Making,
    /// Needs the user's choice (G5b's time-rule card).
    NeedsGo,
    Failed(Cause),
    Done,
    /// Stopped while it was being made.
    Stopped,
    /// Stopped, but only by closing the maker: it didn't answer the stop (G5b).
    StuckStop,
    /// Cancelled while it waited.
    Cancelled,
}

/// A job's index entry: what the list and the gallery need.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub id: String,
    pub kind: Kind,
    pub state: State,
    /// The description's first line, cut to [`TITLE`] characters.
    pub title: String,
    /// When it was made (milliseconds since 1970), for the order.
    pub at: u64,
    /// A finished job whose page was opened since.
    pub opened: bool,
    pub width: u32,
    pub height: u32,
    /// A video's length in seconds.
    pub seconds: Option<u32>,
    pub sound: bool,
    /// The result's file name in the outputs folder.
    pub file: Option<String>,
    /// A video's poster frame: a still beside it.
    pub poster: Option<String>,
    /// How long it took, in seconds.
    pub took: Option<u64>,
}

/// A job's record: what its page recaps (plan §4.3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detail {
    pub description: String,
    /// The settings as the user read them: each a kind's own title ("Square", "Best, slower").
    pub kind: String,
    pub shape: String,
    pub length: Option<String>,
    pub quality: String,
    pub style: Option<String>,
    pub model: String,
    pub seed: u64,
    /// When it was made, as a line of words ("2026-12-14 14:02").
    pub made: String,
    // ---- G5b: what a run again needs (the job owns its model and its values) ----
    /// The video model's entry id, copied at Make it.
    pub model_id: String,
    /// The option ids of the picks (titles are above).
    pub shape_id: String,
    pub length_id: String,
    pub quality_id: String,
    pub style_id: String,
    /// `WxHxFRAMESxSTEPS`, for the time table.
    pub size_key: String,
    /// The name its files get (a plain name; never built from the description).
    pub stem: String,
}

impl Job {
    /// Whether the job is a finished result with a file.
    pub fn is_result(&self) -> bool {
        self.state == State::Done && self.file.is_some()
    }

    /// Whether the job still waits or is being made: Delete stops it.
    pub fn is_live(&self) -> bool {
        matches!(self.state, State::Waiting | State::Making | State::NeedsGo)
    }
}

/// What the job store says a video model is wanted for, the stronger one when both hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Busy {
    /// A job of it is being made.
    Making,
    /// A job of it waits: in line, or for the user's choice.
    Waiting,
}

// ---- the wire shape (private): what the files say ----

#[derive(Serialize, Deserialize)]
struct Wire {
    id: String,
    kind: Kind,
    state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cause: Option<WireCause>,
    title: String,
    #[serde(default)]
    at: u64,
    #[serde(default)]
    opened: bool,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seconds: Option<u32>,
    #[serde(default)]
    sound: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    poster: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    took: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct WireCause {
    why: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    need_mib: u64,
    #[serde(default)]
    free_mib: u64,
    #[serde(default)]
    faster: bool,
    /// A drive or a folder.
    #[serde(default)]
    place: String,
    /// A file of a model (G5b).
    #[serde(default)]
    file: String,
    /// Another model that is all here (G5b).
    #[serde(default)]
    other: String,
    #[serde(default)]
    limit_s: u64,
    #[serde(default)]
    video: bool,
}

#[derive(Serialize, Deserialize)]
struct WireDetail {
    #[serde(default)]
    description: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    shape: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    length: Option<String>,
    #[serde(default)]
    quality: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    style: Option<String>,
    #[serde(default)]
    model: String,
    #[serde(default)]
    seed: u64,
    #[serde(default)]
    made: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    model_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    shape_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    length_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    quality_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    style_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    size_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    stem: String,
}

/// A text from a file: one line of plain text, cut to `max` characters.
fn line(s: &str, max: usize) -> String {
    crate::service::shown(s, max)
}

fn state_of(w: &Wire) -> Option<State> {
    Some(match w.state.as_str() {
        "waiting" => State::Waiting,
        "making" => State::Making,
        "needs_go" => State::NeedsGo,
        "done" => State::Done,
        "stopped" => State::Stopped,
        "stuck" => State::StuckStop,
        "cancelled" => State::Cancelled,
        "failed" => {
            let c = w.cause.as_ref()?;
            let (model, place) = (line(&c.model, WORD), line(&c.place, 200));
            let (file, other) = (line(&c.file, 200), line(&c.other, WORD));
            State::Failed(match c.why.as_str() {
                "memory" => Cause::Memory { faster: c.faster },
                "no_room" => Cause::NoRoom {
                    model,
                    need_mib: c.need_mib,
                    free_mib: c.free_mib,
                },
                "crashed" => Cause::Crashed,
                "closed" => Cause::Closed,
                "drive_full" => Cause::DriveFull { drive: place },
                "not_saved" => Cause::NotSaved { folder: place },
                "model_gone" => Cause::ModelGone { model },
                "not_set_up" => Cause::NotSetUp,
                "age" => Cause::Age,
                "not_allowed" => Cause::NotAllowed,
                "port_taken" => Cause::PortTaken,
                "start_failed" => Cause::StartFailed,
                "hub_refused" => Cause::HubRefused,
                "gpu_busy" => Cause::GpuBusy,
                "template" => Cause::Template { video: c.video },
                "no_stream" => Cause::NoStream,
                "model_file" => Cause::ModelFile { model, file },
                "model_gone_other" => Cause::ModelGoneOther { model, other },
                "model_unlisted" => Cause::ModelUnlisted { model },
                "too_long" => Cause::TooLong { limit_s: c.limit_s },
                "interrupted" => Cause::Interrupted,
                "refused_output" => Cause::RefusedOutput,
                "failed_other" => Cause::Other,
                "closed_waiting" => Cause::ClosedWaiting,
                _ => return None,
            })
        }
        _ => return None,
    })
}

fn cause_wire(c: &Cause) -> WireCause {
    let blank = WireCause {
        why: String::new(),
        model: String::new(),
        need_mib: 0,
        free_mib: 0,
        faster: false,
        place: String::new(),
        file: String::new(),
        other: String::new(),
        limit_s: 0,
        video: false,
    };
    match c {
        Cause::Memory { faster } => WireCause {
            why: "memory".into(),
            faster: *faster,
            ..blank
        },
        Cause::NoRoom {
            model,
            need_mib,
            free_mib,
        } => WireCause {
            why: "no_room".into(),
            model: model.clone(),
            need_mib: *need_mib,
            free_mib: *free_mib,
            ..blank
        },
        Cause::Crashed => WireCause {
            why: "crashed".into(),
            ..blank
        },
        Cause::Closed => WireCause {
            why: "closed".into(),
            ..blank
        },
        Cause::DriveFull { drive } => WireCause {
            why: "drive_full".into(),
            place: drive.clone(),
            ..blank
        },
        Cause::NotSaved { folder } => WireCause {
            why: "not_saved".into(),
            place: folder.clone(),
            ..blank
        },
        Cause::ModelGone { model } => WireCause {
            why: "model_gone".into(),
            model: model.clone(),
            ..blank
        },
        Cause::NotSetUp => WireCause {
            why: "not_set_up".into(),
            ..blank
        },
        Cause::Age => WireCause {
            why: "age".into(),
            ..blank
        },
        Cause::NotAllowed => WireCause {
            why: "not_allowed".into(),
            ..blank
        },
        Cause::PortTaken => WireCause {
            why: "port_taken".into(),
            ..blank
        },
        Cause::StartFailed => WireCause {
            why: "start_failed".into(),
            ..blank
        },
        Cause::HubRefused => WireCause {
            why: "hub_refused".into(),
            ..blank
        },
        Cause::GpuBusy => WireCause {
            why: "gpu_busy".into(),
            ..blank
        },
        Cause::Template { video } => WireCause {
            why: "template".into(),
            video: *video,
            ..blank
        },
        Cause::NoStream => WireCause {
            why: "no_stream".into(),
            ..blank
        },
        Cause::ModelFile { model, file } => WireCause {
            why: "model_file".into(),
            model: model.clone(),
            file: file.clone(),
            ..blank
        },
        Cause::ModelGoneOther { model, other } => WireCause {
            why: "model_gone_other".into(),
            model: model.clone(),
            other: other.clone(),
            ..blank
        },
        Cause::ModelUnlisted { model } => WireCause {
            why: "model_unlisted".into(),
            model: model.clone(),
            ..blank
        },
        Cause::TooLong { limit_s } => WireCause {
            why: "too_long".into(),
            limit_s: *limit_s,
            ..blank
        },
        Cause::Interrupted => WireCause {
            why: "interrupted".into(),
            ..blank
        },
        Cause::RefusedOutput => WireCause {
            why: "refused_output".into(),
            ..blank
        },
        Cause::Other => WireCause {
            why: "failed_other".into(),
            ..blank
        },
        Cause::ClosedWaiting => WireCause {
            why: "closed_waiting".into(),
            ..blank
        },
    }
}

fn state_word(s: &State) -> &'static str {
    match s {
        State::Waiting => "waiting",
        State::Making => "making",
        State::NeedsGo => "needs_go",
        State::Failed(_) => "failed",
        State::Done => "done",
        State::Stopped => "stopped",
        State::StuckStop => "stuck",
        State::Cancelled => "cancelled",
    }
}

fn to_wire(j: &Job) -> Wire {
    Wire {
        id: j.id.clone(),
        kind: j.kind,
        state: state_word(&j.state).into(),
        cause: match &j.state {
            State::Failed(c) => Some(cause_wire(c)),
            _ => None,
        },
        title: j.title.clone(),
        at: j.at,
        opened: j.opened,
        width: j.width,
        height: j.height,
        seconds: j.seconds,
        sound: j.sound,
        file: j.file.clone(),
        poster: j.poster.clone(),
        took: j.took,
    }
}

fn from_wire(w: Wire) -> Option<Job> {
    if !id_ok(&w.id) {
        return None;
    }
    let state = state_of(&w)?;
    let title = line(&w.title, TITLE);
    let name = |n: Option<String>| n.filter(|n| file_name_ok(n));
    Some(Job {
        id: w.id,
        kind: w.kind,
        state,
        title,
        at: w.at,
        opened: w.opened,
        width: w.width,
        height: w.height,
        seconds: w.seconds,
        sound: w.sound,
        file: name(w.file),
        poster: name(w.poster),
        took: w.took,
    })
}

/// What reading the index found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Opened {
    /// Entries that couldn't be used and were left out.
    pub dropped: usize,
    /// Where an index that is no index was set aside.
    pub set_aside: Option<PathBuf>,
    /// An index of a newer version: left alone, never written.
    pub newer: bool,
}

/// The job store: the index in memory, and where it lives.
#[derive(Debug)]
pub struct Store {
    dir: PathBuf,
    jobs: Vec<Job>,
    opened: Opened,
    writable: bool,
    /// Records of jobs kept in memory only (a surface that keeps no record, plan section 7).
    memory: HashMap<String, Detail>,
}

impl Store {
    /// Reads `<dir>\jobs.json` (`dir` is `<data>\generate`). A missing file is no jobs; nothing
    /// is created. `writable`: whether the app may write (the conversation store's word).
    pub fn open(dir: &Path, writable: bool) -> Store {
        let mut store = Store {
            dir: dir.to_path_buf(),
            jobs: Vec::new(),
            opened: Opened::default(),
            writable,
            memory: HashMap::new(),
        };
        let path = dir.join(INDEX);
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => return store,
        };
        if !meta.is_file() || meta.len() > MAX_BYTES {
            store.set_aside(&path);
            return store;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            return store;
        };
        let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
            store.set_aside(&path);
            return store;
        };
        let Some(version) = v.get("version").and_then(Value::as_u64) else {
            store.set_aside(&path);
            return store;
        };
        if version > u64::from(VERSION) {
            store.opened.newer = true;
            store.writable = false;
            return store;
        }
        let Some(list) = v.get("jobs").and_then(Value::as_array) else {
            store.set_aside(&path);
            return store;
        };
        let mut seen = std::collections::HashSet::new();
        for raw in list {
            match serde_json::from_value::<Wire>(raw.clone())
                .ok()
                .and_then(from_wire)
            {
                Some(job) if seen.insert(job.id.clone()) && store.jobs.len() < MAX_JOBS => {
                    store.jobs.push(job)
                }
                _ => store.opened.dropped += 1,
            }
        }
        // Newest first; the id breaks a tie so that the order never wobbles.
        store
            .jobs
            .sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.id.cmp(&b.id)));
        store
    }

    /// An index that isn't one is moved aside as `jobs.json.bad` (ours, and only ours).
    fn set_aside(&mut self, path: &Path) {
        if !self.writable {
            return;
        }
        let bad = self.dir.join(format!("{INDEX}.bad"));
        match std::fs::rename(path, &bad) {
            Ok(()) => self.opened.set_aside = Some(bad),
            Err(e) => log::warn!("workbench: couldn't set {} aside: {e}", path.display()),
        }
    }

    pub fn jobs(&self) -> &[Job] {
        &self.jobs
    }

    pub fn get(&self, id: &str) -> Option<&Job> {
        self.jobs.iter().find(|j| j.id == id)
    }

    pub fn opened(&self) -> &Opened {
        &self.opened
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn writable(&self) -> bool {
        self.writable
    }

    /// The record of job `id`: what the page recaps. Missing or unreadable: the default, empty.
    pub fn detail(&self, id: &str) -> Detail {
        if !id_ok(id) {
            return Detail::default();
        }
        if let Some(d) = self.memory.get(id) {
            return d.clone();
        }
        let path = self.dir.join(RECORDS).join(format!("{id}.json"));
        let read = || -> Option<WireDetail> {
            let meta = std::fs::symlink_metadata(&path).ok()?;
            if !meta.is_file() || meta.len() > MAX_BYTES {
                return None;
            }
            serde_json::from_slice(&std::fs::read(&path).ok()?).ok()
        };
        let Some(w) = read() else {
            return Detail::default();
        };
        let some = |s: Option<String>| s.map(|s| line(&s, WORD)).filter(|s| !s.is_empty());
        Detail {
            // The description is plain text: its newlines are kept (it is shown as text), its
            // control and direction characters are not.
            description: visible::block(
                &w.description,
                visible::Block {
                    lines: 60,
                    line: 400,
                    chars: DESCRIPTION,
                },
            ),
            kind: line(&w.kind, WORD),
            shape: line(&w.shape, WORD),
            length: some(w.length),
            quality: line(&w.quality, WORD),
            style: some(w.style),
            model: line(&w.model, WORD),
            seed: w.seed,
            made: line(&w.made, WORD),
            model_id: line(&w.model_id, WORD),
            shape_id: line(&w.shape_id, WORD),
            length_id: line(&w.length_id, WORD),
            quality_id: line(&w.quality_id, WORD),
            style_id: line(&w.style_id, WORD),
            size_key: line(&w.size_key, WORD),
            stem: line(&w.stem, WORD),
        }
    }

    /// Per video model id: whether a job in the store is being made with it or waits for it.
    /// Read only. A job whose record names no model holds nothing.
    pub fn busy_models(&self) -> HashMap<String, Busy> {
        let mut busy = HashMap::new();
        for job in &self.jobs {
            let now = match job.state {
                State::Making => Busy::Making,
                State::Waiting | State::NeedsGo => Busy::Waiting,
                _ => continue,
            };
            let model = self.detail(&job.id).model_id;
            if model.is_empty() {
                continue;
            }
            let held = busy.entry(model).or_insert(now);
            if now == Busy::Making {
                *held = now;
            }
        }
        busy
    }

    /// Writes the index (`.tmp`, flushed, moved over the real one). Never on a store that is
    /// read only or newer than this app.
    pub fn save(&self) -> io::Result<()> {
        if !self.writable {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "this store is read only",
            ));
        }
        std::fs::create_dir_all(&self.dir)?;
        let doc = serde_json::json!({
            "version": VERSION,
            "jobs": self.jobs.iter().map(to_wire).collect::<Vec<_>>(),
        });
        let mut bytes = serde_json::to_vec_pretty(&doc).map_err(io::Error::other)?;
        bytes.push(b'\n');
        let tmp = self.dir.join(format!("{INDEX}.tmp"));
        hideout_acl::write_temp_then(
            &tmp,
            |f| std::io::Write::write_all(f, &bytes),
            |tmp| crate::store::replace_file(tmp, &self.dir.join(INDEX)),
        )
    }

    /// Marks a finished job as opened. True when something changed.
    pub fn mark_opened(&mut self, id: &str) -> bool {
        match self.jobs.iter_mut().find(|j| j.id == id) {
            Some(j) if !j.opened => {
                j.opened = true;
                true
            }
            _ => false,
        }
    }

    /// Adds `job` (fixtures, and G5b's job client): newest first. Not written until [`save`].
    ///
    /// [`save`]: Store::save
    pub fn put(&mut self, job: Job, detail: Option<&Detail>) -> io::Result<()> {
        // A store the app may not write to keeps no record: nothing is written, nothing waits.
        if !self.writable {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the list is read-only",
            ));
        }
        if let Some(d) = detail {
            self.write_detail(&job.id, d)?;
        }
        let before = self.jobs.clone();
        self.jobs.retain(|j| j.id != job.id);
        let id = job.id.clone();
        self.jobs.push(job);
        self.jobs
            .sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.id.cmp(&b.id)));
        if let Err(e) = self.save() {
            // Not on the list, so not on disk either: a refused start leaves no record.
            self.jobs = before;
            if detail.is_some() && !self.jobs.iter().any(|j| j.id == id) {
                let _ = std::fs::remove_file(self.record_path(&id));
            }
            return Err(e);
        }
        Ok(())
    }

    fn write_detail(&self, id: &str, d: &Detail) -> io::Result<()> {
        if !id_ok(id) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a job id"));
        }
        let folder = self.dir.join(RECORDS);
        std::fs::create_dir_all(&folder)?;
        let wire = WireDetail {
            description: d.description.clone(),
            kind: d.kind.clone(),
            shape: d.shape.clone(),
            length: d.length.clone(),
            quality: d.quality.clone(),
            style: d.style.clone(),
            model: d.model.clone(),
            seed: d.seed,
            made: d.made.clone(),
            model_id: d.model_id.clone(),
            shape_id: d.shape_id.clone(),
            length_id: d.length_id.clone(),
            quality_id: d.quality_id.clone(),
            style_id: d.style_id.clone(),
            size_key: d.size_key.clone(),
            stem: d.stem.clone(),
        };
        let tmp = folder.join(format!("{id}.json.tmp"));
        let bytes = serde_json::to_vec_pretty(&wire).map_err(io::Error::other)?;
        hideout_acl::write_temp_then(
            &tmp,
            |f| std::io::Write::write_all(f, &bytes),
            |tmp| crate::store::replace_file(tmp, &folder.join(format!("{id}.json"))),
        )
    }

    /// Adds `job` and its record **in memory only**: nothing is written (a surface that keeps no
    /// record). It is gone when the app closes.
    pub fn put_in_memory(&mut self, job: Job, detail: &Detail) {
        self.memory.insert(job.id.clone(), detail.clone());
        self.jobs.retain(|j| j.id != job.id);
        self.jobs.push(job);
        self.jobs
            .sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.id.cmp(&b.id)));
    }

    /// Changes job `id` in place (its state, its file). Not written until [`Store::save`]. True
    /// when the job is there.
    pub fn update(&mut self, id: &str, f: impl FnOnce(&mut Job)) -> bool {
        match self.jobs.iter_mut().find(|j| j.id == id) {
            Some(j) => {
                f(j);
                true
            }
            None => false,
        }
    }

    /// Writes a changed record of job `id`, or keeps it in memory when the job is.
    pub fn set_detail(&mut self, id: &str, d: &Detail) -> io::Result<()> {
        if self.memory.contains_key(id) {
            self.memory.insert(id.to_string(), d.clone());
            return Ok(());
        }
        if !self.writable {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the list is read-only",
            ));
        }
        self.write_detail(id, d)
    }

    /// Takes job `id` off the index and writes it (the record and the thumbnails are the
    /// caller's to remove, after this holds). Err: nothing changed.
    pub fn remove(&mut self, id: &str) -> io::Result<()> {
        let Some(at) = self.jobs.iter().position(|j| j.id == id) else {
            return Ok(());
        };
        let job = self.jobs.remove(at);
        if self.memory.remove(id).is_some() {
            return Ok(());
        }
        match self.save() {
            Ok(()) => Ok(()),
            Err(e) => {
                self.jobs.insert(at, job);
                Err(e)
            }
        }
    }

    /// The per-job record's path (to remove it).
    pub fn record_path(&self, id: &str) -> PathBuf {
        self.dir.join(RECORDS).join(format!("{id}.json"))
    }

    /// The folder of thumbnails.
    pub fn thumbs_dir(&self) -> PathBuf {
        self.dir.join(THUMBS)
    }
}
