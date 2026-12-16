//! Sharing the graphics card (plan G3a): what each app that loads a model says about its own
//! use of the card, and the arithmetic over those statements.
//!
//! - [`ledger`]: the resident file format, a strict capped reader of the folder, and the writer
//!   of this app's own file (and no other).
//! - [`budget`]: pure functions: does a model fit, and whose idle model could give room.
//! - [`Arbiter`]: the shipped data (`runtimes/arbiter.toml`): the folder, the margin, the order,
//!   the waits and the caps.
//!
//! Nothing here reads another app's file for a decision yet, and no existing path changes: the
//! Workbench only writes its own file. The module's API uses no Workbench types (plain structs
//! and the route's `Machine` for process facts), so it can move to a crate of its own when a
//! second program links it.

pub mod budget;
pub mod ledger;

use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

/// The shipped data (`runtimes/arbiter.toml`).
pub const ARBITER_TOML: &str = include_str!("../../../runtimes/arbiter.toml");

/// The limits of one reader of the folder; also what [`ledger::Own`] keeps its file within.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    /// The most bytes of one file.
    pub file_max_bytes: u64,
    /// The most entries one file lists.
    pub entries_max: usize,
    /// The most files read in the folder.
    pub files_max: usize,
}

impl Default for Caps {
    fn default() -> Caps {
        Caps {
            file_max_bytes: 16_384,
            entries_max: 16,
            files_max: 64,
        }
    }
}

/// The arbiter's data, read and checked.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arbiter {
    gpu_dir: PathBuf,
    gpu_lock: PathBuf,
    reservation: PathBuf,
    /// Graphics memory (MiB) that must stay free after a load.
    pub margin_mib: u64,
    /// Main memory (MiB) that must stay free when part of a model sits in it.
    pub ram_reserve_mib: u64,
    /// Who gives room first.
    pub evict_order: Vec<String>,
    /// Seconds a request for room waits for an answer.
    pub handoff_wait_s: u64,
    /// Seconds a message waits for a busy model of ours.
    pub busy_wait_s: u64,
    file_max_bytes: u64,
    entries_max: usize,
    files_max: usize,
}

/// Why the data was refused (words for the log, never for a page).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Arbiter {
    /// The shipped data.
    pub fn shipped() -> Arbiter {
        Arbiter::parse(ARBITER_TOML).expect("the shipped arbiter data is valid")
    }

    /// Reads and checks the data. What must hold: the folder is an absolute path that is not under
    /// AppData; the evict classes are 1 to 16 lower-case letters, each listed once; the margin and
    /// the reserve are under 1 TiB; the waits are 1 to 3600 seconds; the caps are in range (a file
    /// 256 B to 1 MiB, 1 to 64 entries, 1 to 256 files).
    pub fn parse(text: &str) -> Result<Arbiter, Refused> {
        let a: Arbiter = toml::from_str(text).map_err(|e| Refused(e.message().to_string()))?;
        a.check()
    }

    /// The same data with another folder (a test's or a lab run's scratch folder), checked the
    /// same way.
    pub fn with_dir(mut self, dir: PathBuf) -> Result<Arbiter, Refused> {
        self.gpu_dir = dir;
        self.check()
    }

    fn check(self) -> Result<Arbiter, Refused> {
        let bad = |m: &str| Err(Refused(m.to_string()));
        check_path("gpu_dir", &self.gpu_dir)?;
        check_path("gpu_lock", &self.gpu_lock)?;
        check_path("reservation", &self.reservation)?;
        let class =
            |c: &str| (1..=16).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_lowercase());
        if self.evict_order.is_empty() || !self.evict_order.iter().all(|c| class(c)) {
            return bad("evict_order lists classes of 1 to 16 lower-case letters");
        }
        let mut seen = std::collections::BTreeSet::new();
        if !self.evict_order.iter().all(|c| seen.insert(c)) {
            return bad("evict_order lists each class once");
        }
        const TIB_MIB: u64 = 1024 * 1024;
        if self.margin_mib >= TIB_MIB || self.ram_reserve_mib >= TIB_MIB {
            return bad("margin_mib and ram_reserve_mib are under 1 TiB");
        }
        let secs = |s: u64| (1..=3600).contains(&s);
        if !secs(self.handoff_wait_s) || !secs(self.busy_wait_s) {
            return bad("the waits are 1 to 3600 seconds");
        }
        if !(256..=1_048_576).contains(&self.file_max_bytes)
            || !(1..=64).contains(&self.entries_max)
            || !(1..=256).contains(&self.files_max)
        {
            return bad("the caps are out of range");
        }
        Ok(self)
    }

    /// The folder the resident files are kept in. The one place that says it: every reader and
    /// writer asks here.
    pub fn gpu_dir(&self) -> &Path {
        &self.gpu_dir
    }

    /// Thicket's GPU lock file. The one place that says it: the route's spec (and so its machine)
    /// asks here, and `tools\local-common.ps1` reads the same key.
    pub fn gpu_lock(&self) -> &Path {
        &self.gpu_lock
    }

    /// Thicket's gaming reservation file.
    pub fn reservation(&self) -> &Path {
        &self.reservation
    }

    /// The caps as one value.
    pub fn caps(&self) -> Caps {
        Caps {
            file_max_bytes: self.file_max_bytes,
            entries_max: self.entries_max,
            files_max: self.files_max,
        }
    }
}

/// Checks a path the data names (`what` is its key): absolute, a plain path on a drive (no `..`,
/// no short 8.3 name, no network prefix), and not under AppData. The same rules for the folder, the
/// lock and the reservation, and for an older route file that still names the last two.
pub(crate) fn check_path(what: &str, p: &Path) -> Result<(), Refused> {
    let bad = |m: &str| Err(Refused(format!("{what} {m}")));
    if !p.is_absolute() {
        return bad("must be an absolute path");
    }
    if odd_path(p) {
        return bad("must be a plain path on a drive: no .. and no short (8.3) names");
    }
    if under_appdata(p) {
        return bad("must not be under AppData (packaged apps get a private copy)");
    }
    Ok(())
}

/// Whether `p` reaches its folder in a way that hides where it is: a `..` part, a short (8.3)
/// name (`APPDAT~1` could be AppData), or a network (UNC) prefix.
fn odd_path(p: &Path) -> bool {
    p.components().any(|c| match c {
        Component::ParentDir => true,
        Component::Normal(n) => n.to_string_lossy().contains('~'),
        Component::Prefix(x) => !matches!(
            x.kind(),
            std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
        ),
        _ => false,
    })
}

/// Whether any part of `p` is a folder called AppData.
fn under_appdata(p: &Path) -> bool {
    p.components().any(|c| match c {
        Component::Normal(n) => n.to_string_lossy().eq_ignore_ascii_case("appdata"),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The folder's line of the shipped data, whatever it says (the source never spells it).
    const DIR_LINE: &str = "<the gpu_dir line>";

    fn edit(from: &str, to: &str) -> String {
        if from == DIR_LINE {
            let line = ARBITER_TOML
                .lines()
                .find(|l| l.starts_with("gpu_dir"))
                .unwrap();
            return ARBITER_TOML.replacen(line, to, 1);
        }
        assert!(ARBITER_TOML.contains(from), "{from}");
        ARBITER_TOML.replacen(from, to, 1)
    }

    #[test]
    fn the_shipped_data_reads_and_says_what_the_plan_says() {
        let a = Arbiter::shipped();
        assert_eq!(a.margin_mib, 2048);
        assert_eq!(a.evict_order, ["generator", "catcher", "reasoner", "other"]);
        assert_eq!(a.caps(), Caps::default());
        assert_eq!((a.handoff_wait_s, a.busy_wait_s), (30, 120));
    }

    #[test]
    fn damaged_data_is_refused_with_a_reason() {
        for (from, to) in [
            (DIR_LINE, "gpu_dir = 'gpu'"),
            (DIR_LINE, r"gpu_dir = 'C:\Users\me\AppData\Local\x'"),
            (
                r#"["generator", "catcher", "reasoner", "other"]"#,
                r#"["a", "a"]"#,
            ),
            (
                r#"["generator", "catcher", "reasoner", "other"]"#,
                r#"["Big"]"#,
            ),
            (r#"["generator", "catcher", "reasoner", "other"]"#, "[]"),
            ("handoff_wait_s = 30", "handoff_wait_s = 0"),
            ("files_max = 64", "files_max = 100000"),
            ("margin_mib = 2048", "margin_mib = -1"),
            ("margin_mib = 2048", "margin_mib = 2048\nmystery = 1"),
        ] {
            assert!(Arbiter::parse(&edit(from, to)).is_err(), "{to}");
        }
    }

    #[test]
    fn a_folder_that_hides_where_it_is_is_refused() {
        let a = Arbiter::shipped();
        for bad in [
            r"C:\AI\..\Users\x\gpu",
            r"C:\Users\x\APPDAT~1\Local\gpu",
            r"\\server\share\gpu",
        ] {
            assert!(a.clone().with_dir(PathBuf::from(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_lock_and_reservation_files_come_from_the_data_and_are_checked_like_the_folder() {
        let a = Arbiter::shipped();
        assert!(a.gpu_lock().to_string_lossy().ends_with(".lock"));
        assert!(a.reservation().is_absolute());
        let line = |key: &str| {
            ARBITER_TOML
                .lines()
                .find(|l| l.starts_with(key))
                .unwrap()
                .to_string()
        };
        for key in ["gpu_lock", "reservation"] {
            for bad in [
                "relative.lock",
                r"C:\AI\..\Users\x\a.lock",
                r"C:\Users\x\APPDAT~1\a.lock",
                r"\\server\share\a.lock",
                r"C:\Users\me\AppData\Local\a.lock",
            ] {
                let text = ARBITER_TOML.replacen(&line(key), &format!("{key} = '{bad}'"), 1);
                let e = Arbiter::parse(&text).unwrap_err();
                assert!(e.0.contains(key), "{key} {bad}: {e}");
            }
            // A line that is missing is refused too: the data is the one source.
            assert!(Arbiter::parse(&ARBITER_TOML.replacen(&line(key), "", 1)).is_err());
        }
    }

    #[test]
    fn a_scratch_folder_is_checked_like_the_shipped_one() {
        let a = Arbiter::shipped();
        assert!(a.clone().with_dir(PathBuf::from("relative")).is_err());
        let ok = if cfg!(windows) {
            r"C:\scratch\gpu"
        } else {
            "/scratch/gpu"
        };
        assert_eq!(
            a.with_dir(PathBuf::from(ok)).unwrap().gpu_dir(),
            Path::new(ok)
        );
    }
}
