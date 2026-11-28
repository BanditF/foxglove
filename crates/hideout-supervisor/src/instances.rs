// SPDX-License-Identifier: MIT
//! `run\instances.json` (§7.9): the instances the hub started, so a restarted hub can take them
//! back. One record per module; written on every launch and end.
//!
//! A record names one process by its pid and start time, and the exe it runs by path and
//! SHA-256: a restarted hub takes back only a process that matches all of them (#986).

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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
    /// The Job Object's name; empty when the instance was taken back without one. Informational:
    /// the name goes with the hub that made the job (see `win::Job`).
    #[serde(default)]
    pub job: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Instances {
    pub modules: BTreeMap<String, Record>,
}

impl Instances {
    pub fn path(home: &Path) -> PathBuf {
        home.join("run").join("instances.json")
    }

    /// The file's records; none when it is missing or unreadable (the hub then starts fresh).
    pub fn load(home: &Path) -> Instances {
        std::fs::read_to_string(Self::path(home))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Writes the file atomically (temp file, then rename).
    pub fn save(&self, home: &Path) -> io::Result<()> {
        let path = Self::path(home);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)
    }
}

/// Whether the process recorded for `id` runs now, as an ordinary program: how an app runs, not
/// how it would start next (#1529). False when nothing says so. Reads only.
#[cfg(windows)]
pub fn runs_ordinary(home: &Path, id: &str) -> bool {
    let Some(record) = Instances::load(home).modules.remove(id) else {
        return false;
    };
    let Ok(p) = crate::win::Process::open(record.pid) else {
        return false;
    };
    // Another start time: Windows gave the pid to another process.
    if !p.running() || record.started.is_some_and(|s| p.started().ok() != Some(s)) {
        return false;
    }
    matches!(crate::sandbox::is_app_container(&p), Ok(false))
}

#[cfg(not(windows))]
pub fn runs_ordinary(_home: &Path, _id: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let dir = std::env::temp_dir().join(format!("hideout-inst-{}", std::process::id()));
        let mut i = Instances::default();
        i.modules.insert(
            "a.b".into(),
            Record {
                instance: 3,
                pid: 42,
                started: Some(133_000_000_000_000_000),
                token: "t".into(),
                exe: "C:/m/a.exe".into(),
                sha256: "00".into(),
                job: "Local\\hideout-job".into(),
            },
        );
        i.save(&dir).unwrap();
        assert_eq!(Instances::load(&dir), i);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(Instances::load(&dir), Instances::default());
    }

    /// #1529: only the very process a record names, running outside a container, counts.
    #[cfg(windows)]
    #[test]
    fn an_app_runs_ordinary_only_when_its_recorded_process_does() {
        let dir = std::env::temp_dir().join(format!("hideout-ordinary-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // This test process stands in for an app: nothing is started.
        let pid = std::process::id();
        let started = crate::win::Process::open(pid).unwrap().started().unwrap();
        let record = |started| Record {
            instance: 1,
            pid,
            started: Some(started),
            token: "t".into(),
            exe: "C:/m/a.exe".into(),
            sha256: "00".into(),
            job: String::new(),
        };
        assert!(!runs_ordinary(&dir, "a.here"));
        let mut i = Instances::default();
        i.modules.insert("a.here".into(), record(started));
        i.modules.insert("a.other".into(), record(started + 1));
        i.save(&dir).unwrap();
        assert!(runs_ordinary(&dir, "a.here"));
        assert!(!runs_ordinary(&dir, "a.other"));
        assert!(!runs_ordinary(&dir, "a.absent"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn records_from_before_start_times_still_load() {
        let old = r#"{"modules":{"a.b":{"instance":1,"pid":2,"token":"t","exe":"C:/a.exe","sha256":"00","job":"j"}}}"#;
        let i: Instances = serde_json::from_str(old).unwrap();
        assert_eq!(i.modules["a.b"].started, None);
    }
}
