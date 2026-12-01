// SPDX-License-Identifier: MIT
//! `run\instances.json` (§7.9): the instances the hub started, so a restarted hub can take them
//! back. One record per module; written on every launch and end. Beside them, the jobs of ended
//! instances that still hold processes ([`Listed`], #1516).
//!
//! A record names one process by its pid and start time, and the exe it runs by path and
//! SHA-256: a restarted hub takes back only a process that matches all of them (#986).
//!
//! What must hold (#1534):
//! - A process is **positively identified** only when its pid, its recorded start time and its
//!   recorded program path all match. Only such a process is ever ended or taken back.
//! - A process that could neither be taken back nor ended keeps its record, marked, until it is
//!   seen gone or the PC restarts. Nothing starts a second copy meanwhile.
//! - A question that fails never reads as an answer: [`RunMode`] says so, and what a page shows
//!   for it is never "limited".
//! - While a file that couldn't be read leaves apps unaccounted for (until the PC restarts), no
//!   app reads as limited or as not running, whatever was recorded since.
//! - A file that couldn't be read is never written over before a copy of it is kept aside.
//! - An entry about a job that can't be understood costs only itself: the rest is read, and a
//!   starting hub copies the file aside as it was, where it can (#1588).

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub instance: u64,
    pub pid: u32,
    /// The process's start time (FILETIME, 100 ns since 1601). With `pid` it names one process;
    /// a pid Windows gave to another process has another start time. Absent in records written
    /// before #986.
    #[serde(default)]
    pub started: Option<u64>,
    /// The launch token (`HIDEOUT_TOKEN`), reused when it reconnects (§7.9).
    pub token: String,
    pub exe: PathBuf,
    /// SHA-256 of `exe` at launch, lowercase hex.
    pub sha256: String,
    /// The Job Object's name; empty when the instance was taken back without one. A restarted
    /// hub uses the job it opens by this name only when this record's process runs in it
    /// (#1516).
    #[serde(default)]
    pub job: String,
    /// The program path the process was started from, as Windows names it at device level
    /// (`\Device\…`): it stays the same when the file is renamed under the running process.
    /// Absent in older records, which are compared by `exe`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Set when a hub could neither take this process back nor end it: it may still run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier: Option<Earlier>,
    /// The app version the process was started as: a hub that takes it back judges its
    /// withdrawal by this (§7.9). Absent in older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl Record {
    /// Marks the record as left behind at `now` (FILETIME). The first time is the one kept.
    pub fn leave(&mut self, why: Left, now: u64) {
        let at = self.earlier.map_or(now, |e| e.at);
        self.earlier = Some(Earlier { why, at });
    }
}

/// A Job Object an ended instance left with processes in it, still listed for its app (§7.9,
/// #1516). A restarted hub lists it again only when one of `members` still runs in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    pub id: String,
    pub job: String,
    pub members: Vec<Member>,
}

/// One process of a [`Listed`] job: pid and start time, as in [`Record`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub pid: u32,
    pub started: u64,
}

/// A process given a handle on a job ([`Instances::handed`]): the process, as in [`Member`], and
/// the handle's value in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handed {
    pub pid: u32,
    pub started: u64,
    pub handle: u64,
}

/// A copy from before that is still on record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Earlier {
    pub why: Left,
    /// When it was first left behind (FILETIME): dates a record that has no start time.
    pub at: u64,
}

/// Why a copy was neither taken back nor ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Left {
    /// A question about the process failed: a later check may answer it.
    Unchecked,
    /// The record has no start time, or the running program's path differs or can't be read:
    /// Hideout never ends it, and checking again won't help while it runs.
    Unidentified,
    /// It is the recorded process, and ending it didn't work.
    NotEnded,
}

impl Left {
    /// As `module.<id>.earlier` says it.
    pub fn id(self) -> &'static str {
        match self {
            Left::Unchecked => "unchecked",
            Left::Unidentified => "unidentified",
            Left::NotEnded => "not-ended",
        }
    }

    /// The reason a fact's `id` names.
    pub fn from_id(id: &str) -> Option<Left> {
        [Left::Unchecked, Left::Unidentified, Left::NotEnded]
            .into_iter()
            .find(|why| why.id() == id)
    }
}

/// How often a hub tries to read the file at its start before it counts as unreadable.
const READ_TRIES: u32 = 4;

/// Hub folders whose file couldn't be read at a hub's start and hasn't been written since: until
/// then it counts as unreadable, and nothing is written over it before a copy is kept aside.
static UNKEPT: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn unkept(home: &Path) -> bool {
    UNKEPT.lock().unwrap().contains(home)
}

/// Keeps a copy of the file at `path` beside it, with `extension`: `json.bad` for a file that
/// couldn't be read, `json.partial` for one of which entries were left out, so neither takes
/// the other's place. The file itself stays where it is. No file is nothing to keep.
fn keep_aside(path: &Path, extension: &str) -> io::Result<()> {
    match std::fs::copy(path, path.with_extension(extension)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(io::Error::new(
            e.kind(),
            format!("the file as it was couldn't be kept aside: {e}"),
        )),
        _ => Ok(()),
    }
}

/// One entry about a job, or none, counted in `left_out`, when it can't be understood.
fn entry<T: DeserializeOwned>(value: Value, left_out: &mut usize) -> Option<T> {
    let read = serde_json::from_value(value).ok();
    *left_out += usize::from(read.is_none());
    read
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Instances {
    pub modules: BTreeMap<String, Record>,
    /// When a hub found this file there but could not read it (FILETIME). The apps it named may
    /// still run, until the PC restarts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread: Option<u64>,
    /// The jobs ended instances left with processes in them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<Listed>,
    /// By job name, the processes given a handle on that job, so that no hub gives one of them a
    /// second while it holds the first (#1588).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub handed: BTreeMap<String, Vec<Handed>>,
}

impl Instances {
    pub fn path(home: &Path) -> PathBuf {
        home.join("run").join("instances.json")
    }

    /// The file's records. No file is no records; a file that is there and can't be read or
    /// understood is an error, which is not the same answer. An entry about a job that can't be
    /// understood is left out alone (#1588).
    pub fn read(home: &Path) -> io::Result<Instances> {
        if unkept(home) {
            return Err(io::Error::other("not read when the hub started"));
        }
        Self::read_file(home)
    }

    fn read_file(home: &Path) -> io::Result<Instances> {
        Self::read_entries(home).map(|(all, _)| all)
    }

    /// The file's records, and how many entries about jobs were left out.
    fn read_entries(home: &Path) -> io::Result<(Instances, usize)> {
        match std::fs::read_to_string(Self::path(home)) {
            Ok(text) => Self::parse(&text).map_err(io::Error::from),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((Instances::default(), 0)),
            Err(e) => Err(e),
        }
    }

    /// The parts about jobs are read entry by entry, everything else as one.
    fn parse(text: &str) -> serde_json::Result<(Instances, usize)> {
        let mut file: serde_json::Map<String, Value> = serde_json::from_str(text)?;
        let jobs = file.remove("jobs");
        let handed = file.remove("handed");
        let mut all: Instances = serde_json::from_value(Value::Object(file))?;
        let mut left_out = 0;
        match jobs {
            Some(Value::Array(entries)) => {
                let read = entries.into_iter();
                all.jobs = read.filter_map(|e| entry(e, &mut left_out)).collect();
            }
            Some(_) => left_out += 1,
            None => {}
        }
        match handed {
            Some(Value::Object(entries)) => {
                let read = entries.into_iter();
                all.handed = read
                    .filter_map(|(job, e)| entry(e, &mut left_out).map(|h| (job, h)))
                    .collect();
            }
            Some(_) => left_out += 1,
            None => {}
        }
        Ok((all, left_out))
    }

    /// What a starting hub works from. The read is tried a few times, with `pause` between. A
    /// file that still can't be read answers no records, marked unread at `now`; the next
    /// [`Instances::save`] keeps it aside. The mark lasts until the PC, last started at
    /// `booted`, starts again.
    pub fn read_at_start(
        home: &Path,
        booted: Option<u64>,
        now: u64,
        mut pause: impl FnMut(),
    ) -> Instances {
        let mut read = Self::read_entries(home);
        for _ in 1..READ_TRIES {
            if read.is_ok() {
                break;
            }
            pause();
            read = Self::read_entries(home);
        }
        let mut held = UNKEPT.lock().unwrap();
        match read {
            Ok((mut all, left_out)) => {
                held.remove(home);
                if left_out > 0 {
                    // The next save writes the file without them.
                    let kept = match keep_aside(&Self::path(home), "json.partial") {
                        Ok(()) => String::from("the file as it was is kept aside"),
                        Err(e) => e.to_string(),
                    };
                    log::warn!(
                        "supervisor: {left_out} job entries in run\\instances.json not understood and left out; {kept}"
                    );
                }
                if !all.unread_since(booted) {
                    all.unread = None;
                }
                all
            }
            Err(e) => {
                // What it named may still run, and nothing can look for it: the pages say so
                // until the PC restarts.
                log::warn!(
                    "supervisor: run\\instances.json not read ({e}); apps left running can't be looked for"
                );
                held.insert(home.to_path_buf());
                Instances {
                    unread: Some(now),
                    ..Instances::default()
                }
            }
        }
    }

    /// [`Instances::read`], with none for a file that can't be read.
    pub fn load(home: &Path) -> Instances {
        Self::read(home).unwrap_or_default()
    }

    /// Writes the file atomically (temp file, then rename). A file that couldn't be read at the
    /// hub's start is copied aside first and stays until the new one replaces it; while it can't
    /// be copied, nothing is written.
    pub fn save(&self, home: &Path) -> io::Result<()> {
        let path = Self::path(home);
        let aside = unkept(home);
        if aside {
            keep_aside(&path, "json.bad")?;
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)?;
        if aside {
            UNKEPT.lock().unwrap().remove(home);
        }
        Ok(())
    }

    /// Drops what is written under [`Instances::handed`] for a job that no record and no listed
    /// job names.
    pub(crate) fn prune_handed(&mut self) {
        let (modules, jobs) = (&self.modules, &self.jobs);
        self.handed.retain(|name, handed| {
            !handed.is_empty()
                && (modules.values().any(|r| r.job == *name) || jobs.iter().any(|l| l.job == *name))
        });
    }

    /// Drops `id`'s record when its app leaves the inventory. The record of an earlier copy that
    /// may still run stays. Answers whether one was dropped.
    pub fn forget(&mut self, id: &str) -> bool {
        let ours = self.modules.get(id).is_some_and(|r| r.earlier.is_none());
        ours && self.modules.remove(id).is_some()
    }

    /// Whether apps named by a file that couldn't be read may still run: it was found so since
    /// the PC last started.
    pub fn unread_since(&self, booted: Option<u64>) -> bool {
        self.unread.is_some_and(|at| !older(Some(at), booted))
    }
}

/// How an app runs now, by its record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunMode {
    /// As an ordinary program.
    Ordinary,
    /// Inside Windows' limits.
    Contained,
    /// It runs, or may, and a check failed.
    Unknown,
    /// A copy from before a Hideout restart, neither taken back nor ended, may run.
    Earlier,
    /// Checked: no such process.
    #[default]
    NotRunning,
}

/// One look at a pid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seen {
    /// No such process.
    Gone,
    /// Windows didn't say whether it runs.
    Unanswered,
    Running(Running),
}

/// What a running process answered; `None` is a question that failed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Running {
    pub started: Option<u64>,
    /// Its program path at device level (see [`Record::image`]).
    pub image: Option<String>,
    /// Its program path as a file path, for records without [`Record::image`].
    pub path: Option<PathBuf>,
    pub contained: Option<bool>,
}

/// The questions about processes, so every answer to them is testable without one.
pub trait Probe {
    /// When this PC last started (FILETIME).
    fn booted(&self) -> Option<u64>;
    fn look(&mut self, pid: u32) -> Seen;
}

/// Whether a record's process is the one running at its pid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    /// Positively identified: pid, start time and program path.
    Yes,
    /// Nothing of the record runs.
    No,
    /// It may.
    Unsure(Left),
}

fn older(at: Option<u64>, booted: Option<u64>) -> bool {
    matches!((at, booted), (Some(at), Some(booted)) if at < booted)
}

fn same_program(record: &Record, running: &Running) -> bool {
    match &record.image {
        Some(image) => running
            .image
            .as_ref()
            .is_some_and(|now| now.to_lowercase() == image.to_lowercase()),
        None => running.path.as_ref().is_some_and(|path| {
            hideout_registry::keyboard::same_path(
                &record.exe.to_string_lossy(),
                &path.to_string_lossy(),
            )
        }),
    }
}

/// Whether `seen`, the process at the record's pid, is the record's.
pub fn identify(record: &Record, seen: &Seen, booted: Option<u64>) -> Match {
    // The same pid and start time is the same process, whatever the clock says now.
    if let Seen::Running(r) = seen {
        if record.started.is_some() && r.started == record.started {
            return if same_program(record, r) {
                Match::Yes
            } else {
                Match::Unsure(Left::Unidentified)
            };
        }
    }
    // A record from before the PC last started names nothing that still runs.
    if older(record.started.or(record.earlier.map(|e| e.at)), booted) {
        return Match::No;
    }
    match seen {
        Seen::Gone => Match::No,
        Seen::Unanswered => Match::Unsure(Left::Unchecked),
        Seen::Running(r) => match (record.started, r.started) {
            // Another start time (the same one was answered above): Windows gave the pid to
            // another process.
            (Some(_), Some(_)) => Match::No,
            (None, _) => Match::Unsure(Left::Unidentified),
            (Some(_), None) => Match::Unsure(Left::Unchecked),
        },
    }
}

/// How the app a record names runs now. No record is not running.
pub fn run_mode(record: Option<&Record>, probe: &mut dyn Probe) -> RunMode {
    let Some(record) = record else {
        return RunMode::NotRunning;
    };
    let seen = probe.look(record.pid);
    match identify(record, &seen, probe.booted()) {
        Match::No => RunMode::NotRunning,
        _ if record.earlier.is_some() => RunMode::Earlier,
        Match::Unsure(_) => RunMode::Unknown,
        Match::Yes => match seen {
            Seen::Running(Running {
                contained: Some(false),
                ..
            }) => RunMode::Ordinary,
            Seen::Running(Running {
                contained: Some(true),
                ..
            }) => RunMode::Contained,
            _ => RunMode::Unknown,
        },
    }
}

/// [`run_mode`] for `id` in the file as it was read. A file that can't be read answers nothing.
/// While apps are unread since the PC started, an earlier copy may run that no record names, so
/// no app reads as limited or as not running.
pub fn mode_of(read: &io::Result<Instances>, id: &str, probe: &mut dyn Probe) -> RunMode {
    let Ok(all) = read else {
        return RunMode::Unknown;
    };
    match run_mode(all.modules.get(id), probe) {
        RunMode::Contained | RunMode::NotRunning if all.unread_since(probe.booted()) => {
            RunMode::Unknown
        }
        mode => mode,
    }
}

/// What a hub does with one record's process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TakeBack {
    /// Nothing of it runs: the record goes.
    Drop,
    /// Take it back.
    Adopt,
    /// It is the recorded process: end it.
    End,
    /// Neither take it back nor end it: the record stays, marked.
    Keep(Left),
}

/// The decision for one record. `marked`: it was left behind before. `can_end`: there is a
/// handle on that very process that can end it. `wanted`: the app may run and can reconnect.
pub fn take_back(found: Match, marked: bool, can_end: bool, wanted: bool) -> TakeBack {
    match found {
        Match::No => TakeBack::Drop,
        Match::Unsure(why) => TakeBack::Keep(why),
        Match::Yes if !can_end => TakeBack::Keep(Left::NotEnded),
        Match::Yes if marked || !wanted => TakeBack::End,
        Match::Yes => TakeBack::Adopt,
    }
}

/// What follows [`TakeBack::End`]: `ended` is whether the process was seen to end.
pub fn after_end(ended: bool) -> TakeBack {
    if ended {
        TakeBack::Drop
    } else {
        TakeBack::Keep(Left::NotEnded)
    }
}

/// Asks Windows about `pid`. The handle, when there is one, is on the very process looked at and
/// can end it.
#[cfg(windows)]
pub(crate) fn look(pid: u32) -> (Seen, Option<crate::win::Process>) {
    use crate::win::Process;
    use windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER;

    // What opening a pid that names no process fails with.
    let gone = |e: &io::Error| e.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32);
    let (p, can_end) = match Process::open(pid) {
        Ok(p) => (p, true),
        Err(e) if gone(&e) => return (Seen::Gone, None),
        // No right to end it: still ask what it is.
        Err(_) => match Process::open_to_check(pid) {
            Ok(p) => (p, false),
            Err(e) if gone(&e) => return (Seen::Gone, None),
            Err(_) => return (Seen::Unanswered, None),
        },
    };
    let seen = match p.ended() {
        Some(true) => Seen::Gone,
        None => Seen::Unanswered,
        Some(false) => Seen::Running(Running {
            started: p.started().ok(),
            image: p.native_image().ok(),
            path: p.image().ok(),
            contained: crate::sandbox::is_app_container(&p).ok(),
        }),
    };
    (seen, can_end.then_some(p))
}

/// [`Probe`] on this PC.
#[cfg(windows)]
pub struct Windows;

#[cfg(windows)]
impl Probe for Windows {
    fn booted(&self) -> Option<u64> {
        Some(crate::win::booted())
    }

    fn look(&mut self, pid: u32) -> Seen {
        look(pid).0
    }
}

/// How the app `id` runs now, not how it would start next (#1529). Reads only.
#[cfg(windows)]
pub fn running_as(home: &Path, id: &str) -> RunMode {
    mode_of(&Instances::read(home), id, &mut Windows)
}

#[cfg(not(windows))]
pub fn running_as(_home: &Path, _id: &str) -> RunMode {
    RunMode::NotRunning
}

/// Whether apps left running before a Hideout restart could not even be looked for: the file
/// that names them couldn't be read.
#[cfg(windows)]
pub fn left_unread(home: &Path) -> bool {
    Instances::read(home).map_or(true, |all| all.unread_since(Windows.booted()))
}

#[cfg(not(windows))]
pub fn left_unread(_home: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOOT: u64 = 133_000_000_000_000_000;
    const START: u64 = BOOT + 1_000;
    const IMAGE: &str = r"\Device\HarddiskVolume3\m\a.exe";

    fn record() -> Record {
        Record {
            instance: 3,
            pid: 42,
            started: Some(START),
            token: "t".into(),
            exe: "C:/m/a.exe".into(),
            sha256: "00".into(),
            job: "Local\\hideout-job".into(),
            image: Some(IMAGE.into()),
            earlier: None,
            version: None,
        }
    }

    fn running() -> Running {
        Running {
            started: Some(START),
            image: Some(IMAGE.into()),
            path: Some(r"C:\m\a.exe".into()),
            contained: Some(false),
        }
    }

    struct Fake(Seen);

    impl Probe for Fake {
        fn booted(&self) -> Option<u64> {
            Some(BOOT)
        }

        fn look(&mut self, pid: u32) -> Seen {
            assert_eq!(pid, 42, "only the recorded pid is asked about");
            self.0.clone()
        }
    }

    fn mode(record: &Record, seen: Seen) -> RunMode {
        run_mode(Some(record), &mut Fake(seen))
    }

    fn found(record: &Record, seen: Seen) -> Match {
        identify(record, &seen, Some(BOOT))
    }

    /// Every way a look at the recorded pid can come out, with what it means.
    fn looks() -> Vec<(&'static str, Seen, Match, RunMode)> {
        let r = |change: fn(&mut Running)| {
            let mut r = running();
            change(&mut r);
            Seen::Running(r)
        };
        let unchecked = Match::Unsure(Left::Unchecked);
        let unidentified = Match::Unsure(Left::Unidentified);
        vec![
            ("ordinary", r(|_| {}), Match::Yes, RunMode::Ordinary),
            (
                "contained",
                r(|r| r.contained = Some(true)),
                Match::Yes,
                RunMode::Contained,
            ),
            (
                "limits not answered",
                r(|r| r.contained = None),
                Match::Yes,
                RunMode::Unknown,
            ),
            (
                "no such process",
                Seen::Gone,
                Match::No,
                RunMode::NotRunning,
            ),
            (
                "another start time",
                r(|r| r.started = Some(START + 1)),
                Match::No,
                RunMode::NotRunning,
            ),
            (
                "not answered",
                Seen::Unanswered,
                unchecked,
                RunMode::Unknown,
            ),
            (
                "start time not answered",
                r(|r| r.started = None),
                unchecked,
                RunMode::Unknown,
            ),
            (
                "another program path",
                r(|r| r.image = Some(r"\Device\HarddiskVolume3\other\a.exe".into())),
                unidentified,
                RunMode::Unknown,
            ),
            (
                "program path not answered",
                r(|r| r.image = None),
                unidentified,
                RunMode::Unknown,
            ),
        ]
    }

    #[test]
    fn every_look_has_one_answer_and_none_that_failed_reads_as_limited() {
        for (what, seen, matched, runs) in looks() {
            assert_eq!(found(&record(), seen.clone()), matched, "{what}");
            assert_eq!(mode(&record(), seen), runs, "{what}");
        }
        assert_eq!(
            run_mode(None, &mut Fake(Seen::Unanswered)),
            RunMode::NotRunning
        );
    }

    /// The program is compared as it was started: a renamed file is the same process, and a
    /// record without that path is compared by its file path.
    #[test]
    fn the_program_path_is_the_one_it_was_started_from() {
        let mut renamed = running();
        renamed.path = Some(r"C:\m\a.exe.old".into());
        renamed.image = Some(IMAGE.to_uppercase());
        assert_eq!(found(&record(), Seen::Running(renamed.clone())), Match::Yes);
        let mut old = record();
        old.image = None;
        assert_eq!(found(&old, Seen::Running(running())), Match::Yes);
        assert_eq!(
            found(&old, Seen::Running(renamed)),
            Match::Unsure(Left::Unidentified)
        );
        let mut unread = running();
        unread.path = None;
        assert_eq!(
            found(&old, Seen::Running(unread)),
            Match::Unsure(Left::Unidentified)
        );
    }

    #[test]
    fn a_record_without_a_start_time_identifies_nothing() {
        let mut r = record();
        r.started = None;
        assert_eq!(
            found(&r, Seen::Running(running())),
            Match::Unsure(Left::Unidentified)
        );
        assert_eq!(mode(&r, Seen::Running(running())), RunMode::Unknown);
        assert_eq!(found(&r, Seen::Gone), Match::No);
    }

    #[test]
    fn a_record_from_before_the_pc_started_names_nothing_running() {
        let mut old = record();
        old.started = Some(BOOT - 1);
        let mut other = running();
        other.started = Some(START);
        for seen in [Seen::Unanswered, Seen::Running(other)] {
            assert_eq!(found(&old, seen), Match::No);
        }
        // Without a start time, the time it was left behind dates it.
        let mut undated = record();
        undated.started = None;
        assert_eq!(
            found(&undated, Seen::Unanswered),
            Match::Unsure(Left::Unchecked)
        );
        undated.leave(Left::Unchecked, BOOT - 1);
        assert_eq!(found(&undated, Seen::Unanswered), Match::No);
        // The very process, seen running, stands even if the clock was changed since.
        let mut same = running();
        same.started = Some(BOOT - 1);
        assert_eq!(found(&old, Seen::Running(same)), Match::Yes);
    }

    #[test]
    fn a_copy_left_behind_reads_as_earlier_until_seen_gone() {
        let mut r = record();
        r.leave(Left::NotEnded, START);
        for (what, seen, matched, _) in looks() {
            let want = if matched == Match::No {
                RunMode::NotRunning
            } else {
                RunMode::Earlier
            };
            assert_eq!(mode(&r, seen), want, "{what}");
        }
    }

    #[test]
    fn leaving_a_record_again_keeps_when_it_was_first_left() {
        let mut r = record();
        r.leave(Left::Unchecked, START);
        r.leave(Left::NotEnded, START + 5);
        assert_eq!(
            r.earlier,
            Some(Earlier {
                why: Left::NotEnded,
                at: START
            })
        );
    }

    /// Only a positively identified process is ever ended or taken back.
    #[test]
    fn a_process_is_ended_only_when_positively_identified() {
        for (what, seen, matched, _) in looks() {
            for marked in [false, true] {
                for can_end in [false, true] {
                    for wanted in [false, true] {
                        let did = take_back(matched, marked, can_end, wanted);
                        if matches!(did, TakeBack::End | TakeBack::Adopt) {
                            assert_eq!(found(&record(), seen.clone()), Match::Yes, "{what}");
                            assert!(can_end, "{what}");
                        }
                        if did == TakeBack::Adopt {
                            assert!(wanted && !marked, "{what}");
                        }
                        if did == TakeBack::Drop {
                            assert_eq!(matched, Match::No, "{what}");
                        }
                    }
                }
            }
        }
        assert_eq!(take_back(Match::Yes, false, true, true), TakeBack::Adopt);
        assert_eq!(take_back(Match::Yes, false, true, false), TakeBack::End);
        assert_eq!(take_back(Match::Yes, true, true, true), TakeBack::End);
        assert_eq!(
            take_back(Match::Yes, false, false, true),
            TakeBack::Keep(Left::NotEnded)
        );
        let mut undated = record();
        undated.started = None;
        let matched = found(&undated, Seen::Running(running()));
        assert_eq!(
            take_back(matched, false, true, false),
            TakeBack::Keep(Left::Unidentified)
        );
        assert_eq!(after_end(true), TakeBack::Drop);
        assert_eq!(after_end(false), TakeBack::Keep(Left::NotEnded));
    }

    #[test]
    fn an_unreadable_file_is_not_an_empty_one() {
        let broken: io::Result<Instances> = Err(io::Error::from(io::ErrorKind::InvalidData));
        assert_eq!(
            mode_of(&broken, "a.b", &mut Fake(Seen::Gone)),
            RunMode::Unknown
        );
        let none = Ok(Instances::default());
        assert_eq!(
            mode_of(&none, "a.b", &mut Fake(Seen::Gone)),
            RunMode::NotRunning
        );
        let before = Ok(Instances {
            unread: Some(BOOT - 1),
            ..Instances::default()
        });
        assert_eq!(
            mode_of(&before, "a.b", &mut Fake(Seen::Gone)),
            RunMode::NotRunning
        );
    }

    /// Found unreadable since the PC started: a copy no record names may run beside any app, so
    /// none reads as limited or as not running. What says more than that stays.
    #[test]
    fn while_apps_are_unread_none_reads_as_limited_or_not_running() {
        let mut marked = record();
        marked.leave(Left::NotEnded, START);
        for (record, left) in [(record(), false), (marked, true)] {
            for (what, seen, _, _) in looks() {
                let mut all = Instances {
                    unread: Some(START),
                    ..Instances::default()
                };
                all.modules.insert("a.c".into(), record.clone());
                let all = Ok(all);
                let want = match mode(&record, seen.clone()) {
                    RunMode::Ordinary if !left => RunMode::Ordinary,
                    RunMode::Earlier => RunMode::Earlier,
                    _ => RunMode::Unknown,
                };
                let got = mode_of(&all, "a.c", &mut Fake(seen.clone()));
                assert_eq!(got, want, "{what}");
                // An app without a record, too.
                assert_eq!(
                    mode_of(&all, "a.b", &mut Fake(seen)),
                    RunMode::Unknown,
                    "{what}"
                );
            }
        }
    }

    fn folder(name: &str) -> PathBuf {
        let dir =
            crate::scratch::temp_dir().join(format!("hideout-inst-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("run")).unwrap();
        dir
    }

    #[test]
    fn a_file_that_cant_be_read_is_kept_aside_and_stays_said_until_a_restart() {
        let dir = folder("unread");
        let path = Instances::path(&dir);
        std::fs::write(&path, "not json").unwrap();
        let mut pauses = 0;
        let all = Instances::read_at_start(&dir, Some(BOOT), START, || pauses += 1);
        assert_eq!(pauses, READ_TRIES - 1, "tried again before it counts");
        assert!(all.modules.is_empty());
        assert_eq!(all.unread, Some(START));
        // Until it is written, nothing believes the file.
        assert!(Instances::read(&dir).is_err());
        all.save(&dir).unwrap();
        let aside = path.with_extension("json.bad");
        assert_eq!(std::fs::read_to_string(aside).unwrap(), "not json");
        assert_eq!(Instances::read(&dir).unwrap(), all);
        // A later hub, the same PC start: still said. After a restart it is not.
        let again = Instances::read_at_start(&dir, Some(BOOT), START + 5, || {});
        assert_eq!(again.unread, Some(START));
        let restarted = Instances::read_at_start(&dir, Some(START + 1), START + 5, || {});
        assert_eq!(restarted.unread, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_read_that_works_when_tried_again_is_the_answer() {
        let dir = folder("retry");
        let path = Instances::path(&dir);
        std::fs::write(&path, "not json").unwrap();
        let mut good = Instances::default();
        good.modules.insert("a.b".into(), record());
        let text = serde_json::to_string(&good).unwrap();
        let all = Instances::read_at_start(&dir, Some(BOOT), START, || {
            std::fs::write(&path, &text).unwrap();
        });
        assert_eq!(all, good);
        assert_eq!(Instances::read(&dir).unwrap(), good);
        assert!(!path.with_extension("json.bad").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_cant_be_kept_aside_is_never_written_over() {
        let dir = folder("unkept");
        let path = Instances::path(&dir);
        std::fs::write(&path, "not json").unwrap();
        // A folder with something in it where the copy would go: neither move nor copy works.
        let aside = path.with_extension("json.bad");
        std::fs::create_dir_all(aside.join("in the way")).unwrap();
        let all = Instances::read_at_start(&dir, Some(BOOT), START, || {});
        for _ in 0..2 {
            assert!(all.save(&dir).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "not json");
        }
        // Even if it reads again meanwhile, it isn't believed.
        std::fs::write(&path, r#"{"modules":{}}"#).unwrap();
        assert!(Instances::read(&dir).is_err());
        std::fs::write(&path, "not json").unwrap();
        // Once it can be kept, it is, and the records are written.
        std::fs::remove_dir_all(&aside).unwrap();
        all.save(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), "not json");
        assert_eq!(Instances::read(&dir).unwrap(), all);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A write that fails leaves the file that couldn't be read, so the next hub finds it and
    /// still says so.
    #[test]
    fn a_failed_write_leaves_the_unreadable_file_for_the_next_hub() {
        let dir = folder("failed-write");
        let path = Instances::path(&dir);
        std::fs::write(&path, "not json").unwrap();
        let all = Instances::read_at_start(&dir, Some(BOOT), START, || {});
        // A folder where the new file is first written: that write fails.
        let tmp = path.with_extension("json.tmp");
        std::fs::create_dir_all(tmp.join("in the way")).unwrap();
        assert!(all.save(&dir).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not json");
        let aside = path.with_extension("json.bad");
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), "not json");
        let next = Instances::read_at_start(&dir, Some(BOOT), START + 5, || {});
        assert_eq!(next.unread, Some(START + 5));
        // Once the write works, the records replace the file and the copy stays.
        std::fs::remove_dir_all(&tmp).unwrap();
        next.save(&dir).unwrap();
        assert_eq!(Instances::read(&dir).unwrap(), next);
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), "not json");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// #1588: an entry about a job that can't be understood costs that entry only, and a
    /// starting hub keeps the file aside as it was.
    #[test]
    fn a_bad_job_entry_costs_only_itself() {
        let dir = folder("bad-job");
        let path = Instances::path(&dir);
        let mut good = Instances::default();
        good.modules.insert("a.b".into(), record());
        let member = Member {
            pid: 7,
            started: START,
        };
        good.jobs.push(Listed {
            id: "a.b".into(),
            job: record().job,
            members: vec![member],
        });
        let handed = Handed {
            pid: 7,
            started: START,
            handle: 4,
        };
        good.handed.insert(record().job, vec![handed]);
        let mut file = serde_json::to_value(&good).unwrap();
        let jobs = file["jobs"].as_array_mut().unwrap();
        jobs.insert(0, serde_json::json!({ "id": "a.c" }));
        file["handed"]["other"] = serde_json::json!([{ "pid": "7" }]);
        let text = file.to_string();
        std::fs::write(&path, &text).unwrap();
        assert_eq!(Instances::read(&dir).unwrap(), good);
        let aside = path.with_extension("json.partial");
        assert!(!aside.exists(), "only a starting hub copies it");
        // A copy of a file that couldn't be read at all stays as it is.
        let unread = path.with_extension("json.bad");
        std::fs::write(&unread, "earlier").unwrap();
        let all = Instances::read_at_start(&dir, Some(BOOT), START, || panic!("not read"));
        assert_eq!(all, good);
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), text);
        assert_eq!(std::fs::read_to_string(&unread).unwrap(), "earlier");
        // Parts that aren't a list or a table at all: none of those, and the records stand.
        good.jobs.clear();
        good.handed.clear();
        let mut file = serde_json::to_value(&good).unwrap();
        file["jobs"] = serde_json::json!(3);
        file["handed"] = serde_json::json!([]);
        std::fs::write(&path, file.to_string()).unwrap();
        assert_eq!(Instances::read(&dir).unwrap(), good);
        // A record that can't be understood is still a file that can't be read.
        std::fs::write(&path, r#"{"modules":{"a.b":{}},"jobs":[]}"#).unwrap();
        assert!(Instances::read(&dir).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn forgetting_an_app_keeps_an_earlier_copys_record() {
        let mut all = Instances::default();
        all.modules.insert("a.ours".into(), record());
        let mut left = record();
        left.leave(Left::NotEnded, START);
        all.modules.insert("a.left".into(), left.clone());
        assert!(all.forget("a.ours"));
        assert!(!all.forget("a.left"));
        assert!(!all.forget("a.absent"));
        assert_eq!(all.modules, BTreeMap::from([("a.left".to_string(), left)]));
    }

    #[test]
    fn round_trip() {
        let dir = crate::scratch::temp_dir().join(format!("hideout-inst-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(Instances::read(&dir).unwrap(), Instances::default());
        let mut i = Instances {
            unread: Some(START),
            ..Instances::default()
        };
        let mut left = record();
        left.leave(Left::Unidentified, START);
        i.modules.insert("a.b".into(), left);
        i.save(&dir).unwrap();
        assert_eq!(Instances::load(&dir), i);
        std::fs::write(Instances::path(&dir), "{").unwrap();
        assert!(Instances::read(&dir).is_err());
        assert_eq!(Instances::load(&dir), Instances::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1529: only the very process a record names counts.
    #[cfg(windows)]
    #[test]
    fn an_app_runs_ordinary_only_when_its_recorded_process_does() {
        let dir =
            crate::scratch::temp_dir().join(format!("hideout-ordinary-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // This test process stands in for an app: nothing is started.
        let me = crate::win::Process::open(std::process::id()).unwrap();
        let started = me.started().unwrap();
        let here = Record {
            pid: std::process::id(),
            started: Some(started),
            exe: me.image().unwrap(),
            image: Some(me.native_image().unwrap()),
            ..record()
        };
        assert_eq!(running_as(&dir, "a.here"), RunMode::NotRunning);
        let mut i = Instances::default();
        let mut other = here.clone();
        other.started = Some(started + 1);
        let mut by_path = here.clone();
        by_path.image = None;
        i.modules.insert("a.here".into(), here);
        i.modules.insert("a.other".into(), other);
        i.modules.insert("a.path".into(), by_path);
        i.save(&dir).unwrap();
        assert_eq!(running_as(&dir, "a.here"), RunMode::Ordinary);
        assert_eq!(running_as(&dir, "a.path"), RunMode::Ordinary);
        assert_eq!(running_as(&dir, "a.other"), RunMode::NotRunning);
        assert_eq!(running_as(&dir, "a.absent"), RunMode::NotRunning);
        assert!(!left_unread(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn records_from_before_start_times_still_load() {
        let old = r#"{"modules":{"a.b":{"instance":1,"pid":2,"token":"t","exe":"C:/a.exe","sha256":"00","job":"j"}}}"#;
        let i: Instances = serde_json::from_str(old).unwrap();
        assert_eq!(i.modules["a.b"].started, None);
        assert_eq!(i.modules["a.b"].image, None);
        assert_eq!(i.modules["a.b"].earlier, None);
    }
}
