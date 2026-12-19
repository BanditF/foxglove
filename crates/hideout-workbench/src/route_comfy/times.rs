//! How long jobs took on this PC (plan G4d, `g4-plan.md` 4.3, `video-model-swap.md` 2.4):
//! `generation-times.json` in the Workbench's data, and [`estimate`].
//!
//! - Keyed by **subject** (a video model's entry id; a picture's template id) and then by the size
//!   key `WxHxFRAMESxSTEPS`. Two models with the same size key never share a history.
//! - The last [`KEEP`] runs of each, each `{queue_s, load_s, run_s, cold}`. `load_s` is None when the
//!   job never said when its model finished loading: a missing reading is not 0.
//! - Read strictly and capped: a file that is too big, has an unknown field, a newer version, too many
//!   subjects or sizes reads as empty (the next job writes a fresh one). Written whole, through the
//!   store's own replace, only for a job that finished.
//! - [`estimate`] says a number only from this PC's own runs (the median of those with the same
//!   `cold`), else the entry's own table row, else None. None is "not known", never "quick".

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::pin::VideoModel;

/// The file's name in the Workbench's data folder.
pub const FILE: &str = "generation-times.json";
/// The most runs kept per subject and size.
pub const KEEP: usize = 20;
const MAX_BYTES: u64 = 512 * 1024;
const MAX_SUBJECTS: usize = 64;
const MAX_SIZES: usize = 64;
const VERSION: u32 = 1;
/// The most seconds any field of a run may hold (7 days); more reads as a damaged file.
const MAX_S: u64 = 7 * 24 * 3600;

/// One finished job's times, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    /// In line before it began.
    pub queue_s: u64,
    /// Loading the model, when it was seen.
    pub load_s: Option<u64>,
    /// Making it.
    pub run_s: u64,
    /// The service had to be started for it.
    pub cold: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Doc {
    version: u32,
    #[serde(default)]
    subjects: BTreeMap<String, BTreeMap<String, Vec<Run>>>,
}

/// The history, as read.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Times {
    subjects: BTreeMap<String, BTreeMap<String, Vec<Run>>>,
}

fn sane(r: &Run) -> bool {
    r.queue_s <= MAX_S && r.run_s <= MAX_S && r.load_s.is_none_or(|l| l <= MAX_S)
}

/// A size key: `WxHxFRAMESxSTEPS` (four whole numbers).
pub fn size_key_ok(k: &str) -> bool {
    let parts: Vec<&str> = k.split('x').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            (1..=6).contains(&p.len())
                && p.bytes().all(|b| b.is_ascii_digit())
                && !p.starts_with('0')
        })
}

/// A subject: an entry or template id.
pub fn subject_ok(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl Times {
    /// Reads `dir`'s file; anything not right reads as empty.
    pub fn read(dir: &Path) -> Times {
        use std::io::Read;
        let Ok(f) = std::fs::File::open(dir.join(FILE)) else {
            return Times::default();
        };
        let mut bytes = Vec::new();
        if f.take(MAX_BYTES + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > MAX_BYTES
        {
            return Times::default();
        }
        match serde_json::from_slice::<Doc>(&bytes) {
            Ok(d) if d.version == VERSION && d.subjects.len() <= MAX_SUBJECTS => {
                let ok = d.subjects.iter().all(|(s, sizes)| {
                    subject_ok(s)
                        && sizes.len() <= MAX_SIZES
                        && sizes.iter().all(|(k, runs)| {
                            size_key_ok(k) && runs.len() <= KEEP && runs.iter().all(sane)
                        })
                });
                if ok {
                    Times {
                        subjects: d.subjects,
                    }
                } else {
                    Times::default()
                }
            }
            _ => Times::default(),
        }
    }

    /// Adds one run (the oldest beyond [`KEEP`] go). A subject or size that is not well formed,
    /// or one more than the caps allow, is not recorded.
    pub fn add(&mut self, subject: &str, size: &str, run: Run) -> bool {
        // A run in which nothing ran (a cached graph) says nothing about how long it takes.
        if !subject_ok(subject) || !size_key_ok(size) || !sane(&run) || run.run_s == 0 {
            return false;
        }
        if !self.subjects.contains_key(subject) && self.subjects.len() >= MAX_SUBJECTS {
            return false;
        }
        let sizes = self.subjects.entry(subject.to_string()).or_default();
        if !sizes.contains_key(size) && sizes.len() >= MAX_SIZES {
            return false;
        }
        let runs = sizes.entry(size.to_string()).or_default();
        runs.push(run);
        if runs.len() > KEEP {
            runs.remove(0);
        }
        true
    }

    /// The runs of `subject` at `size`, oldest first.
    pub fn runs(&self, subject: &str, size: &str) -> &[Run] {
        self.subjects
            .get(subject)
            .and_then(|s| s.get(size))
            .map_or(&[], Vec::as_slice)
    }

    /// Writes the file into `dir` (made if missing) through the store's replace.
    pub fn write(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let doc = Doc {
            version: VERSION,
            subjects: self.subjects.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&doc).map_err(std::io::Error::other)?;
        let tmp = dir.join(format!("{FILE}.new"));
        hideout_acl::write_temp_then(
            &tmp,
            |f| std::io::Write::write_all(f, &bytes),
            |tmp| crate::store::replace_file(tmp, &dir.join(FILE)),
        )
    }
}

/// How long `size` takes with video model `entry`, in seconds, when it is known: the median of this
/// PC's own runs of the same kind (`cold`: the service had to start), else the entry's own row
/// for that size, else None.
pub fn estimate(times: &Times, entry: &VideoModel, size: &str, cold: bool) -> Option<u64> {
    let mut mine: Vec<u64> = times
        .runs(&entry.id, size)
        .iter()
        .filter(|r| r.cold == cold)
        .map(|r| r.load_s.unwrap_or(0).saturating_add(r.run_s))
        .filter(|s| *s > 0)
        .collect();
    if !mine.is_empty() {
        mine.sort_unstable();
        let n = mine.len();
        return Some(if n % 2 == 1 {
            mine[n / 2]
        } else {
            mine[n / 2 - 1].saturating_add(mine[n / 2]).div_ceil(2)
        });
    }
    entry.estimate.iter().find(|e| e.size == size).map(|e| {
        if cold {
            e.cold_seconds
        } else {
            e.seconds
        }
    })
}
