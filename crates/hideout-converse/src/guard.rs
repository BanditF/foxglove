//! The unknown-outcome guard (#2117) as inert layer data (#2123 L4).
//!
//! When a step was running as Hideout closed and may not have finished, the next attempt at the
//! same target needs a fresh approval, even under "Always allow" (Brandon, 12/21). The legacy
//! Workbench keeps that state in transcript lines (`guard`, `guard_clear`, `unasked`). On the
//! conversation layer it is a list of append-only facts in the conversation's store.
//!
//! Everything here is data and a pure fold over it. A record names a step; it never holds
//! something to run, and nothing in this module starts a process, opens a connection or writes
//! a file (a test reads this source to keep it so). Reading the records back after a restart
//! therefore cannot repeat a step: "replay runs nothing" (design section 11).
//!
//! Rules the fold keeps (they match the legacy page's):
//! - A guard is **open** from its `Open` record until a `Clear` for the same key. Nothing clears
//!   it by time, by a restart, or by being read.
//! - A guard stops a reply **at most once**: its `StoppedGuard` record is permanent.
//! - A step announced pending never stops; its next update decides. A step that failed was
//!   refused before it was asked and never stops. A step that is running or has completed with no
//!   card for it stops, once.

use crate::graph::NodeId;

/// Why a guard was cleared (the legacy `guard_clear` reasons).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClearWhy {
    /// A card for the same target was answered (any answer).
    Answered,
    /// A check found the change there.
    Done,
    /// A check found the change was never made.
    NotDone,
    /// The user dismissed it.
    Dismissed,
}

impl ClearWhy {
    pub fn as_str(self) -> &'static str {
        match self {
            ClearWhy::Answered => "answered",
            ClearWhy::Done => "done",
            ClearWhy::NotDone => "not_done",
            ClearWhy::Dismissed => "dismissed",
        }
    }

    pub fn parse(s: &str) -> Option<ClearWhy> {
        Some(match s {
            "answered" => ClearWhy::Answered,
            "done" => ClearWhy::Done,
            "not_done" => ClearWhy::NotDone,
            "dismissed" => ClearWhy::Dismissed,
            _ => return None,
        })
    }
}

/// One fact about a guard. Appended, never changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    /// A step that may not have finished: asked about again before it may be done once more.
    /// `key` is the step's id; `class` (file, move, delete, command, other), `target` and
    /// `detail` are opaque text kept to show "operation, target, arguments" on the fresh card.
    /// `turn` is the node of the turn it ran in, when there is one.
    Open {
        key: String,
        turn: Option<NodeId>,
        class: String,
        target: String,
        detail: String,
    },
    /// The guard `key` no longer asks again.
    Clear { key: String, why: ClearWhy },
    /// Hideout stopped the reply because step `tool` started without asking.
    Unasked { tool: String },
    /// Guard `key` has used its one stop.
    StoppedGuard { key: String },
    /// A message went out in Manual in place of the user's Mode `back` (with the engine's `name`
    /// for it). Kept for the record; the layer has no Mode to give back, so nothing applies it.
    ModeBack {
        back: Option<String>,
        name: Option<String>,
    },
}

impl Record {
    pub fn kind(&self) -> &'static str {
        match self {
            Record::Open { .. } => "open",
            Record::Clear { .. } => "clear",
            Record::Unasked { .. } => "unasked",
            Record::StoppedGuard { .. } => "stopped_guard",
            Record::ModeBack { .. } => "mode_back",
        }
    }
}

/// An open guard, as the fresh-approval card needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenGuard {
    pub key: String,
    pub turn: Option<NodeId>,
    pub class: String,
    pub target: String,
    pub detail: String,
}

/// What a step's update means for a guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepSeen {
    /// Announced, not started: its card or next update decides.
    Pending,
    InProgress,
    Completed,
    /// Refused or failed before it was asked: it changed nothing.
    Failed,
}

/// What the backstop does about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Stop the reply (once for this guard).
    Stop,
    /// Say nothing yet; the next update decides.
    Wait,
    /// Nothing to do.
    Ignore,
}

/// Why a record was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// A record needs a key.
    NoKey,
    /// The key was never opened.
    NotOpened(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::NoKey => write!(f, "guard record has no key"),
            Refused::NotOpened(k) => write!(f, "no guard {k:?} was opened"),
        }
    }
}

/// What an import did: records added, repeats that changed nothing, records that could not apply.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Imported {
    pub added: usize,
    pub repeats: usize,
    pub skipped: usize,
}

/// The records of one conversation, in the order they were appended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GuardLog {
    records: Vec<Record>,
}

impl GuardLog {
    pub fn new() -> GuardLog {
        GuardLog::default()
    }

    pub fn records(&self) -> &[Record] {
        &self.records
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Position of the first `Open` for `key`. The fold is by position (the store's `seq`
    /// order): a record only counts for a guard when it comes after that guard's `Open`.
    fn first_open(&self, key: &str) -> Option<usize> {
        self.records
            .iter()
            .position(|r| matches!(r, Record::Open { key: k, .. } if k == key))
    }

    fn opened(&self, key: &str) -> bool {
        self.first_open(key).is_some()
    }

    fn cleared(&self, key: &str) -> bool {
        self.cleared_why(key).is_some()
    }

    /// Whether `r` would change anything: a repeat of what is already recorded does not
    /// (`Ok(false)`), so recording is idempotent. Refused: no key, or a clear or stop for a guard
    /// that was never opened.
    pub fn check(&self, r: &Record) -> Result<bool, Refused> {
        match r {
            Record::Open { key, .. } => {
                if key.is_empty() {
                    return Err(Refused::NoKey);
                }
                Ok(!self.opened(key))
            }
            Record::Clear { key, .. } => {
                if key.is_empty() {
                    return Err(Refused::NoKey);
                }
                if !self.opened(key) {
                    return Err(Refused::NotOpened(key.clone()));
                }
                Ok(!self.cleared(key))
            }
            Record::StoppedGuard { key } => {
                if key.is_empty() {
                    return Err(Refused::NoKey);
                }
                if !self.opened(key) {
                    return Err(Refused::NotOpened(key.clone()));
                }
                Ok(!self.is_stopped(key))
            }
            Record::Unasked { tool } => {
                if tool.is_empty() {
                    return Err(Refused::NoKey);
                }
                Ok(!self.unasked_tools().any(|t| t == tool))
            }
            // The same payload as the latest one changes nothing (so a re-import is a no-op).
            Record::ModeBack { back, name } => Ok(self.mode_back() != Some((back, name))),
        }
    }

    /// Append `r` in memory. `Ok(false)`: a repeat, nothing added.
    pub fn push(&mut self, r: Record) -> Result<bool, Refused> {
        if !self.check(&r)? {
            return Ok(false);
        }
        self.records.push(r);
        Ok(true)
    }

    /// Add `records` in order, the way an importer sends them: a repeat changes nothing, and a
    /// record that can't apply (a clear or stop for a guard never opened, no key) is skipped and
    /// counted, never aborting the rest. Returns what was added and the counts.
    pub fn import(&mut self, records: Vec<Record>) -> (Vec<Record>, Imported) {
        let mut added = Vec::new();
        let mut n = Imported::default();
        for r in records {
            match self.push(r.clone()) {
                Ok(true) => added.push(r),
                Ok(false) => n.repeats += 1,
                Err(_) => n.skipped += 1,
            }
        }
        n.added = added.len();
        (added, n)
    }

    /// Rebuild from stored rows, as written: they are facts already, so nothing is dropped or
    /// reordered. (A clear for a key never opened closes nothing: `is_open` needs both.)
    pub fn from_stored(records: Vec<Record>) -> GuardLog {
        GuardLog { records }
    }

    /// The guards that are open now, oldest first.
    pub fn open(&self) -> Vec<OpenGuard> {
        let mut out: Vec<OpenGuard> = Vec::new();
        for (at, r) in self.records.iter().enumerate() {
            if let Record::Open {
                key,
                turn,
                class,
                target,
                detail,
            } = r
            {
                if self.first_open(key) == Some(at) && !self.cleared(key) {
                    out.push(OpenGuard {
                        key: key.clone(),
                        turn: *turn,
                        class: class.clone(),
                        target: target.clone(),
                        detail: detail.clone(),
                    });
                }
            }
        }
        out
    }

    pub fn is_open(&self, key: &str) -> bool {
        self.opened(key) && !self.cleared(key)
    }

    /// Why guard `key` was cleared, when it was: by a `Clear` that comes after its `Open`.
    pub fn cleared_why(&self, key: &str) -> Option<ClearWhy> {
        let from = self.first_open(key)?;
        self.records[from..].iter().find_map(|r| match r {
            Record::Clear { key: k, why } if k == key => Some(*why),
            _ => None,
        })
    }

    /// Whether guard `key` has used its one stop (a `StoppedGuard` after its `Open`).
    pub fn is_stopped(&self, key: &str) -> bool {
        self.first_open(key).is_some_and(|from| {
            self.records[from..]
                .iter()
                .any(|r| matches!(r, Record::StoppedGuard { key: k } if k == key))
        })
    }

    /// The steps Hideout stopped a reply for.
    pub fn unasked_tools(&self) -> impl Iterator<Item = &String> {
        self.records.iter().filter_map(|r| match r {
            Record::Unasked { tool } => Some(tool),
            _ => None,
        })
    }

    /// The last Mode to give back that was recorded, as (back, name).
    pub fn mode_back(&self) -> Option<(&Option<String>, &Option<String>)> {
        self.records.iter().rev().find_map(|r| match r {
            Record::ModeBack { back, name } => Some((back, name)),
            _ => None,
        })
    }

    /// What the backstop does when step `seen` is on guard `key`'s target. `card`: the reply
    /// holds a card for that step or target, so the card path decides, not the backstop.
    /// Pure: it reports, it does not stop anything.
    pub fn verdict(&self, key: &str, seen: StepSeen, card: bool) -> Verdict {
        if card || !self.is_open(key) || self.is_stopped(key) {
            return Verdict::Ignore;
        }
        match seen {
            StepSeen::Pending => Verdict::Wait,
            StepSeen::Failed => Verdict::Ignore,
            StepSeen::InProgress | StepSeen::Completed => Verdict::Stop,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(key: &str) -> Record {
        Record::Open {
            key: key.into(),
            turn: Some(1),
            class: "file".into(),
            target: "src\\a.txt".into(),
            detail: "write 12 bytes".into(),
        }
    }

    #[test]
    fn a_guard_stays_open_until_cleared_and_never_by_being_read() {
        let mut g = GuardLog::new();
        assert!(g.push(open("t1")).unwrap());
        for _ in 0..3 {
            assert_eq!(g.open().len(), 1);
            assert!(g.is_open("t1"));
        }
        assert!(g
            .push(Record::Clear {
                key: "t1".into(),
                why: ClearWhy::Answered
            })
            .unwrap());
        assert!(!g.is_open("t1"));
        assert_eq!(g.cleared_why("t1"), Some(ClearWhy::Answered));
        // A cleared guard is not reopened by a later Open for the same step.
        assert!(!g.push(open("t1")).unwrap());
        assert!(g.open().is_empty());
    }

    #[test]
    fn repeats_change_nothing_and_orphans_are_refused() {
        let mut g = GuardLog::new();
        assert!(g.push(open("t1")).unwrap());
        assert!(!g.push(open("t1")).unwrap());
        assert_eq!(
            g.push(Record::Clear {
                key: "zz".into(),
                why: ClearWhy::Done
            }),
            Err(Refused::NotOpened("zz".into()))
        );
        assert_eq!(
            g.push(Record::StoppedGuard { key: "zz".into() }),
            Err(Refused::NotOpened("zz".into()))
        );
        assert_eq!(
            g.push(Record::Clear {
                key: String::new(),
                why: ClearWhy::Done
            }),
            Err(Refused::NoKey)
        );
        assert_eq!(g.len(), 1);
    }

    #[test]
    fn a_guard_stops_a_reply_at_most_once_and_failed_never_stops() {
        let mut g = GuardLog::new();
        g.push(open("t1")).unwrap();
        // Pending waits for its next update; failed changed nothing; a card decides itself.
        assert_eq!(g.verdict("t1", StepSeen::Pending, false), Verdict::Wait);
        assert_eq!(g.verdict("t1", StepSeen::Failed, false), Verdict::Ignore);
        assert_eq!(g.verdict("t1", StepSeen::InProgress, true), Verdict::Ignore);
        // Running, or already completed with no card: stop.
        assert_eq!(g.verdict("t1", StepSeen::InProgress, false), Verdict::Stop);
        assert_eq!(g.verdict("t1", StepSeen::Completed, false), Verdict::Stop);
        // A guard that is not open, or not known, never stops.
        assert_eq!(
            g.verdict("nope", StepSeen::Completed, false),
            Verdict::Ignore
        );
        g.push(Record::Unasked { tool: "t9".into() }).unwrap();
        g.push(Record::StoppedGuard { key: "t1".into() }).unwrap();
        // Spent: the guard stays open, but it never stops a second time.
        assert!(g.is_open("t1"));
        assert_eq!(g.verdict("t1", StepSeen::Completed, false), Verdict::Ignore);
        assert_eq!(g.unasked_tools().collect::<Vec<_>>(), ["t9"]);
    }

    #[test]
    fn mode_back_keeps_the_last_one_and_is_only_data() {
        let mut g = GuardLog::new();
        assert!(g.mode_back().is_none());
        g.push(Record::ModeBack {
            back: Some("acceptEdits".into()),
            name: Some("Accept edits".into()),
        })
        .unwrap();
        g.push(Record::ModeBack {
            back: None,
            name: None,
        })
        .unwrap();
        assert_eq!(g.mode_back(), Some((&None, &None)));
    }

    #[test]
    fn clear_reasons_round_trip() {
        for w in [
            ClearWhy::Answered,
            ClearWhy::Done,
            ClearWhy::NotDone,
            ClearWhy::Dismissed,
        ] {
            assert_eq!(ClearWhy::parse(w.as_str()), Some(w));
        }
        assert_eq!(ClearWhy::parse("later"), None);
    }

    /// The module that holds the guard state has no way to run a step: its `use` lines are an
    /// allowlist (one crate-local type), and the only `std::` path it names is `std::fmt`.
    #[test]
    fn this_module_has_no_way_to_run_anything() {
        let src = include_str!("guard.rs");
        let body = src.split("#[cfg(test)]").next().unwrap();
        let allowed = ["use crate::graph::NodeId;"];
        for line in body.lines().map(str::trim) {
            if line.starts_with("//") {
                continue;
            }
            if line.starts_with("use ") || line.starts_with("pub use ") || line.contains(" use ") {
                assert!(allowed.contains(&line), "unlisted import: {line}");
            }
        }
        for at in body.match_indices("std::").map(|(i, _)| i) {
            let rest = &body[at..];
            let line_start = body[..at].rfind('\n').map_or(0, |n| n + 1);
            if body[line_start..at].trim_start().starts_with("//") {
                continue;
            }
            assert!(rest.starts_with("std::fmt::"), "std path: {}", &rest[..20]);
        }
        for banned in [
            "unsafe",
            "extern ",
            "include",
            "macro_rules",
            "rusqlite",
            "crate::store",
            "core::",
            "#[path",
        ] {
            let code: String = body
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(!code.contains(banned), "guard.rs uses {banned}");
        }
    }

    #[test]
    fn the_fold_is_by_position_a_clear_before_its_open_closes_nothing() {
        let g = GuardLog::from_stored(vec![
            Record::Clear {
                key: "t1".into(),
                why: ClearWhy::Done,
            },
            Record::StoppedGuard { key: "t1".into() },
            open("t1"),
        ]);
        assert!(g.is_open("t1"));
        assert!(!g.is_stopped("t1"));
        assert_eq!(g.cleared_why("t1"), None);
        assert_eq!(g.open().len(), 1);
    }

    #[test]
    fn mode_back_with_the_latest_payload_is_a_no_op() {
        let mut g = GuardLog::new();
        let m = |b: Option<&str>| Record::ModeBack {
            back: b.map(Into::into),
            name: None,
        };
        assert!(g.push(m(Some("a"))).unwrap());
        assert!(!g.push(m(Some("a"))).unwrap());
        // A later `mode` line in the legacy file cancels the back: an importer sends None.
        assert!(g.push(m(None)).unwrap());
        assert!(!g.push(m(None)).unwrap());
        assert!(g.push(m(Some("a"))).unwrap());
        assert_eq!(g.len(), 3);
    }
}
