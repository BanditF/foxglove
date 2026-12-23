// SPDX-License-Identifier: MIT
//! The rule for a program the hub starts apart from itself (a local service, §8.13; a
//! `[[launch]]` button, §4.11): it should not end just because the hub ends.
//!
//! The question is not "is the new program in a job" (on Windows 11 every start context is:
//! Explorer's shortcut job, Task Scheduler's job, an agent's shell job). It is: *would the hub's
//! own job end it together with the hub?* A job ends its processes when its last handle closes
//! only if it has `KILL_ON_JOB_CLOSE`; the handle closes with the hub only if nothing else
//! keeps the job open. The hub cannot see the handles, so it judges by who is in the job: only
//! if every process in it is the hub, a program the hub started (directly or through its
//! children) or the new program itself.
//!
//! So the hub refuses a start only when the hub's own job (the one the new program stays in)
//! - has `KILL_ON_JOB_CLOSE`, and
//! - holds no process outside the hub's own process tree.
//!
//! Everything else is allowed: no job; a job with no kill-on-close (closing it can't end the
//! program, though whoever holds its handle can still end it with `TerminateJobObject`); a
//! kill-on-close job that another program's process also holds (it outlives the hub). A job
//! that can't be read is refused. This is a heuristic about the hub's own job, not a guarantee:
//! - Jobs above the hub's own (an outer job after a breakaway, an agent's job chain) are not
//!   read (the decision line says "outer jobs not read").
//! - A program the hub started whose parent has since ended is not in the tree by parent pid,
//!   so it counts as an outsider and the job may be allowed when it would end with the hub.
//!   This was left as a documented limit: tracking every program the hub starts by pid and
//!   creation time is a larger change for an availability-only gain.
//! - The holder of the job handle need not be in the job (its creator); a job that is all ours
//!   may then outlive the hub and is refused anyway (the safe direction).
//!
//! [`judge`] is the rule over plain facts, so a test gives it a fake job table;
//! [`real_judge`] reads the facts from Windows.

use std::collections::HashSet;
use std::io;

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_MORE_DATA, ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::JobObjects::{
    IsProcessInJob, JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, JOBOBJECT_BASIC_PROCESS_ID_LIST,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::GetProcessId;

use crate::win::Handle;

/// The words of a refused start that would end with Hideout (they follow "<program> didn't
/// start: " in the hub's reason, which the user sees: no "job" or "kill-on-close" in them; the
/// limit found is named in the hub log's decision line).
pub const ENDS_WITH_HUB: &str = "Windows would close this program when Hideout closes, because of the group Hideout was started in. Start Hideout from its Start menu shortcut, then try again.";

/// The words of a refused start when Windows would not say what limits the group has.
pub const UNREADABLE_JOB: &str = "Windows would not say whether it would end when Hideout ends, because it would not say how Hideout was started. Start Hideout from its Start menu shortcut, then try again.";

/// The error of a start the rule refused (kind `PermissionDenied`, the words as its text).
#[derive(Debug)]
pub struct JobRefusal(pub &'static str);

impl std::fmt::Display for JobRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for JobRefusal {}

/// Whether `e` is a refusal by the rule (and not, say, access denied on the program's file).
pub fn is_job_refusal(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|inner| inner.is::<JobRefusal>())
}

/// What a job is: its limit flags and the pids of its processes (nested jobs included).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobFacts {
    pub flags: u32,
    pub pids: Vec<u32>,
}

/// Where the new program stands after it was made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Placement {
    /// In no job.
    Free,
    /// In the job the hub itself runs in, which could be read.
    HubJob(JobFacts),
    /// In a job that is not the hub's own (an outer job after a breakaway): it can't be read.
    OtherJob,
    /// Windows would not say.
    Unreadable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Run,
    /// End it; the words are the user's.
    Refuse(&'static str),
    /// It left the hub's job for one that can't be read: end it and make it again without
    /// breakaway, so it stays in the hub's own job, which can be read.
    RetryPlain,
}

/// A verdict and the line the hub log keeps of it (no path, no secret).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub verdict: Verdict,
    pub said: String,
}

fn yes(b: bool) -> &'static str {
    if b {
        "yes"
    } else {
        "no"
    }
}

/// The rule. `in_tree` says whether a pid is the hub, a program it started (through any depth)
/// or the new program; `broke_away` whether the new program was made with breakaway.
pub fn judge(placement: &Placement, in_tree: &dyn Fn(u32) -> bool, broke_away: bool) -> Decision {
    let (verdict, said) = match placement {
        Placement::Free => (Verdict::Run, "in no job: allowed".to_string()),
        Placement::HubJob(job) => {
            let kill = job.flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE != 0;
            if !kill {
                (
                    Verdict::Run,
                    format!(
                        "job limits {:#x} (no kill-on-close: closing it can't end its \
                         programs), {} processes, outer jobs not read: allowed",
                        job.flags,
                        job.pids.len()
                    ),
                )
            } else {
                // An empty list is not a proof of anything: not "all ours".
                let ours = !job.pids.is_empty() && job.pids.iter().all(|&p| in_tree(p));
                let head = format!(
                    "job limits {:#x} (kill-on-close: closes all its programs when it ends), \
                     {} processes, all in Hideout's own tree: {}, outer jobs not read",
                    job.flags,
                    job.pids.len(),
                    yes(ours)
                );
                if ours {
                    (
                        Verdict::Refuse(ENDS_WITH_HUB),
                        format!("{head}: refused, it would end with Hideout"),
                    )
                } else {
                    (
                        Verdict::Run,
                        format!("{head}: allowed, other programs keep the job open past Hideout"),
                    )
                }
            }
        }
        Placement::OtherJob if broke_away => (
            Verdict::RetryPlain,
            "left Hideout's job for another job that can't be read: trying again without \
             breakaway"
                .to_string(),
        ),
        Placement::OtherJob => (
            Verdict::Refuse(UNREADABLE_JOB),
            "Windows would not say what limits its job has (an outer job): refused".to_string(),
        ),
        Placement::Unreadable => (
            Verdict::Refuse(UNREADABLE_JOB),
            "Windows would not say what limits its job has: refused".to_string(),
        ),
    };
    Decision { verdict, said }
}

/// What one look at the process list says: the hub's tree, and every pid it listed.
#[derive(Default)]
struct Tree {
    tree: HashSet<u32>,
    listed: HashSet<u32>,
}

impl Tree {
    /// Whether a job member counts as the hub's own. A pid the list never had (a process that
    /// ended, or began, between the list and the job's pids) is not an outsider: only a listed
    /// process outside the tree is.
    fn counts_as_ours(&self, pid: u32) -> bool {
        self.tree.contains(&pid) || !self.listed.contains(&pid)
    }
}

/// [`judge`] over what Windows says of the made (suspended) `child` of this process.
pub(crate) fn real_judge(child: HANDLE, broke_away: bool) -> Decision {
    // SAFETY: a process handle the caller holds.
    let child_pid = unsafe { GetProcessId(child) };
    let (placement, tree) = real_placement(child, child_pid);
    judge(&placement, &|p| tree.counts_as_ours(p), broke_away)
}

/// The placement of `child`, and the hub's process tree (empty unless a kill-on-close job made
/// the question matter). The process list is taken before the job's pids, so a process that
/// ends in between is unlisted, never counted as an outsider.
fn real_placement(child: HANDLE, child_pid: u32) -> (Placement, Tree) {
    let mut inside = 0;
    // SAFETY: a process handle with query rights; null asks for any job.
    if unsafe { IsProcessInJob(child, std::ptr::null_mut(), &mut inside) } == 0 {
        return (Placement::Unreadable, Tree::default());
    }
    if inside == 0 {
        return (Placement::Free, Tree::default());
    }
    let Some(flags) = own_flags() else {
        return (Placement::Unreadable, Tree::default());
    };
    let tree = if flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE != 0 {
        match own_tree(child_pid) {
            Some(t) => t,
            None => return (Placement::Unreadable, Tree::default()),
        }
    } else {
        Tree::default()
    };
    let Some(pids) = own_job_pids() else {
        return (Placement::Unreadable, Tree::default());
    };
    if !pids.contains(&child_pid) {
        return (Placement::OtherJob, Tree::default());
    }
    (Placement::HubJob(JobFacts { flags, pids }), tree)
}

/// The limit flags of the job this process is in (the null handle names it).
fn own_flags() -> Option<u32> {
    // SAFETY: plain data; zero is a valid value.
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the struct and its size match the info class; null is this process's job.
    let ok = unsafe {
        QueryInformationJobObject(
            std::ptr::null_mut(),
            JobObjectExtendedLimitInformation,
            (&mut info as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&info) as u32,
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(info.BasicLimitInformation.LimitFlags)
}

fn own_job_pids() -> Option<Vec<u32>> {
    pid_list(256, &|buf| {
        // SAFETY: an aligned buffer of the size given, for the info class; null is this
        // process's job.
        let ok = unsafe {
            QueryInformationJobObject(
                std::ptr::null_mut(),
                JobObjectBasicProcessIdList,
                buf.as_mut_ptr().cast(),
                std::mem::size_of_val(&*buf) as u32,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    })
}

/// The pids a job's list gives, asking with room for `room` of them and growing it (x4, up to
/// 65,536) while `ask` says there is more data. `ask` fills a buffer with a
/// `JOBOBJECT_BASIC_PROCESS_ID_LIST`. `None` when it can't be read or doesn't fit.
fn pid_list(mut room: usize, ask: &dyn Fn(&mut [usize]) -> io::Result<()>) -> Option<Vec<u32>> {
    // The two counts before the list, in words.
    const HEAD: usize = std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList)
        / std::mem::size_of::<usize>();
    loop {
        let mut buf = vec![0usize; HEAD + room];
        match ask(&mut buf) {
            Ok(()) => {
                // SAFETY: Windows filled the head of the buffer.
                let list = unsafe { &*buf.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() };
                let n = list.NumberOfProcessIdsInList as usize;
                if n > room {
                    return None;
                }
                return Some(buf[HEAD..HEAD + n].iter().map(|&p| p as u32).collect());
            }
            Err(e) if e.raw_os_error() == Some(ERROR_MORE_DATA as i32) && room < 1 << 16 => {
                room *= 4;
            }
            Err(_) => return None,
        }
    }
}

/// This process, every process below it (by parent pid, at one look at the process list) and
/// `child_pid`, and every pid listed. `None` when the list can't be read to its end.
fn own_tree(child_pid: u32) -> Option<Tree> {
    // SAFETY: a snapshot handle checked and closed by `Handle`.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap.is_null() || snap == INVALID_HANDLE_VALUE {
        return None;
    }
    let snap = Handle(snap);
    let mut e = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        // SAFETY: plain data; zero is a valid value.
        ..unsafe { std::mem::zeroed() }
    };
    let mut parents = Vec::new();
    // SAFETY: `e` is sized; the snapshot is valid.
    let mut more = unsafe { Process32FirstW(snap.0, &mut e) } != 0;
    let mut last = if more { 0 } else { unsafe { GetLastError() } };
    while more {
        parents.push((e.th32ProcessID, e.th32ParentProcessID));
        // SAFETY: as above.
        more = unsafe { Process32NextW(snap.0, &mut e) } != 0;
        if !more {
            // SAFETY: the error of the call just made.
            last = unsafe { GetLastError() };
        }
    }
    let parents = whole_list(parents, last)?;
    let listed = parents.iter().map(|&(pid, _)| pid).collect();
    Some(Tree {
        tree: tree_of(std::process::id(), child_pid, &parents),
        listed,
    })
}

/// `rows` if the walk ended where a complete one does (`ERROR_NO_MORE_FILES`) and listed
/// something; any other end (an error cut it short) can't be trusted, and is `None`.
fn whole_list(rows: Vec<(u32, u32)>, ended_with: u32) -> Option<Vec<(u32, u32)>> {
    (ended_with == ERROR_NO_MORE_FILES && !rows.is_empty()).then_some(rows)
}

/// `root`, `extra` and every pid below `root` in `parents` (pid, parent pid).
pub fn tree_of(root: u32, extra: u32, parents: &[(u32, u32)]) -> HashSet<u32> {
    let mut tree: HashSet<u32> = [root, extra].into_iter().collect();
    loop {
        let before = tree.len();
        for &(pid, parent) in parents {
            if tree.contains(&parent) {
                tree.insert(pid);
            }
        }
        if tree.len() == before {
            return tree;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    const KILL: u32 = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    /// The hub is 10, a program it started 11, the new program 12; 50 is someone else's.
    fn ours(p: u32) -> bool {
        (10..=12).contains(&p)
    }
    fn job(flags: u32, pids: &[u32]) -> Placement {
        Placement::HubJob(JobFacts {
            flags,
            pids: pids.to_vec(),
        })
    }

    #[test]
    fn no_job_runs() {
        let d = judge(&Placement::Free, &ours, true);
        assert_eq!(d.verdict, Verdict::Run);
        assert_eq!(d.said, "in no job: allowed");
    }

    #[test]
    fn a_kill_on_close_job_of_only_our_tree_is_refused() {
        let d = judge(&job(KILL, &[10, 11, 12]), &ours, false);
        assert_eq!(d.verdict, Verdict::Refuse(ENDS_WITH_HUB));
        assert_eq!(
            d.said,
            "job limits 0x2000 (kill-on-close: closes all its programs when it ends), 3 \
             processes, all in Hideout's own tree: yes, outer jobs not read: refused, it would \
             end with Hideout"
        );
    }

    #[test]
    fn a_kill_on_close_job_with_other_processes_runs() {
        // Another program's process holds the job open, so it outlives the hub.
        for flags in [KILL, 0x1800 | KILL, 0x800 | KILL] {
            let d = judge(&job(flags, &[10, 12, 50]), &ours, false);
            assert_eq!(d.verdict, Verdict::Run, "{flags:#x}");
            assert!(d.said.contains("(kill-on-close: closes all"), "{}", d.said);
            assert!(
                d.said.ends_with(
                    "tree: no, outer jobs not read: allowed, other programs keep the job open \
                     past Hideout"
                ),
                "{}",
                d.said
            );
        }
    }

    #[test]
    fn a_job_without_kill_on_close_runs_even_when_it_is_only_ours() {
        // Task Scheduler's 0, an agent's 0x800 (breakaway ok), Explorer's 0x1800.
        for flags in [0, 0x800, 0x1800] {
            let d = judge(&job(flags, &[10, 11, 12]), &ours, false);
            assert_eq!(d.verdict, Verdict::Run, "{flags:#x}");
            assert_eq!(
                d.said,
                format!(
                    "job limits {flags:#x} (no kill-on-close: closing it can't end its \
                     programs), 3 processes, outer jobs not read: allowed"
                )
            );
        }
    }

    #[test]
    fn an_empty_job_list_is_no_proof_that_the_job_is_ours() {
        assert_eq!(judge(&job(KILL, &[]), &ours, false).verdict, Verdict::Run);
    }

    #[test]
    fn a_job_that_cannot_be_read_is_refused() {
        let d = judge(&Placement::Unreadable, &ours, true);
        assert_eq!(d.verdict, Verdict::Refuse(UNREADABLE_JOB));
        assert_eq!(
            d.said,
            "Windows would not say what limits its job has: refused"
        );
        // Both outcomes: the same start, with the limits read, is allowed.
        assert_eq!(
            judge(&job(0, &[10, 11, 12]), &ours, true).verdict,
            Verdict::Run
        );
    }

    #[test]
    fn an_outer_job_after_a_breakaway_makes_one_plain_try_and_otherwise_refuses() {
        assert_eq!(
            judge(&Placement::OtherJob, &ours, true).verdict,
            Verdict::RetryPlain
        );
        let d = judge(&Placement::OtherJob, &ours, false);
        assert_eq!(d.verdict, Verdict::Refuse(UNREADABLE_JOB));
        assert_eq!(
            d.said,
            "Windows would not say what limits its job has (an outer job): refused"
        );
    }

    #[test]
    fn the_tree_is_the_hub_what_it_started_and_the_new_program() {
        // 1 is above the hub; 3 and 4 are below 2; 6 below 4; 5 is a sibling.
        let parents = [(2, 1), (3, 2), (4, 2), (5, 1), (6, 4), (9, 8)];
        let t = tree_of(2, 7, &parents);
        let mut got: Vec<u32> = t.into_iter().collect();
        got.sort();
        assert_eq!(got, [2, 3, 4, 6, 7]);
    }

    /// The user's words name no job and no limit; both say what to do next.
    #[test]
    fn the_words_are_plain_and_say_what_to_do_next() {
        for w in [ENDS_WITH_HUB, UNREADABLE_JOB] {
            assert!(
                w.contains("Start Hideout from its Start menu shortcut"),
                "{w}"
            );
            assert!(w.ends_with("try again."), "{w}");
            let low = w.to_lowercase();
            for word in ["job", "kill-on-close", "terminate"] {
                assert!(!low.contains(word), "{w}: {word}");
            }
        }
        assert!(ENDS_WITH_HUB.starts_with("Windows would close this program when Hideout closes"));
        assert!(UNREADABLE_JOB.starts_with("Windows would not say whether it would end"));
    }

    /// #1892: a refusal may be wrong (the rule is a heuristic about the hub's own job; an outer
    /// job after a breakaway is judged only there). So the words may tell the user only what can
    /// change the verdict: start Hideout another way. They must not tell the user to try the
    /// same thing again, close other programs or start the program by hand, which would give
    /// the same answer.
    #[test]
    fn a_refusal_only_asks_for_what_can_change_the_verdict() {
        for w in [ENDS_WITH_HUB, UNREADABLE_JOB] {
            // One sentence says why; the one instruction is the restart, then the retry.
            let (why, ask) = w.split_once(". ").expect("two sentences");
            assert!(!why.is_empty());
            assert_eq!(
                ask,
                "Start Hideout from its Start menu shortcut, then try again."
            );
        }
        // The shape of the false refusal: a start out of an outer job, made plain, lands in
        // the hub's own kill-on-close job of only our tree and is refused.
        let outer = judge(&Placement::OtherJob, &ours, true);
        assert_eq!(outer.verdict, Verdict::RetryPlain);
        let plain = judge(&job(KILL, &[10, 11, 12]), &ours, false);
        assert_eq!(plain.verdict, Verdict::Refuse(ENDS_WITH_HUB));
        // Trying again with Hideout as it is gives the same answer: the words put the restart
        // first, and it is what changes it (a hub started from the shortcut has no such job,
        // or a job that does not end its programs).
        assert_eq!(judge(&job(KILL, &[10, 11, 12]), &ours, false), plain);
        assert_eq!(judge(&Placement::Free, &ours, true).verdict, Verdict::Run);
        assert_eq!(
            judge(&job(0, &[10, 11, 12]), &ours, true).verdict,
            Verdict::Run
        );
    }

    #[test]
    fn a_refusal_is_told_from_an_access_denied_on_the_program() {
        let refusal = io::Error::new(io::ErrorKind::PermissionDenied, JobRefusal(ENDS_WITH_HUB));
        assert!(is_job_refusal(&refusal));
        assert_eq!(refusal.to_string(), ENDS_WITH_HUB);
        let denied = io::Error::from_raw_os_error(5);
        assert_eq!(denied.kind(), io::ErrorKind::PermissionDenied);
        assert!(!is_job_refusal(&denied));
        assert!(!is_job_refusal(&io::Error::new(
            io::ErrorKind::PermissionDenied,
            "make refused"
        )));
    }

    /// S1: a job member the process list never had (it ended or began in between) is not an
    /// outsider; a listed process outside the tree is.
    #[test]
    fn a_member_the_list_never_had_is_not_an_outsider_and_a_listed_stranger_is() {
        let t = Tree {
            tree: [10, 11, 12].into_iter().collect(),
            listed: [1, 10, 11, 12, 50].into_iter().collect(),
        };
        let gone = judge(
            &job(KILL, &[10, 11, 12, 99]),
            &|p| t.counts_as_ours(p),
            false,
        );
        assert_eq!(
            gone.verdict,
            Verdict::Refuse(ENDS_WITH_HUB),
            "{}",
            gone.said
        );
        let stranger = judge(
            &job(KILL, &[10, 11, 12, 50]),
            &|p| t.counts_as_ours(p),
            false,
        );
        assert_eq!(stranger.verdict, Verdict::Run, "{}", stranger.said);
    }

    /// S2, the documented limit: a program of the hub whose parent has ended is listed and not
    /// in the tree by parent pid, so it counts as an outsider and the job is allowed.
    #[test]
    fn an_orphan_of_the_hub_counts_as_an_outsider_the_documented_limit() {
        // 20's parent (19) ended, so no row names 19; 20 is in the job.
        let t = Tree {
            tree: tree_of(10, 12, &[(11, 10), (12, 10), (20, 19)]),
            listed: [10, 11, 12, 20].into_iter().collect(),
        };
        let d = judge(
            &job(KILL, &[10, 11, 12, 20]),
            &|p| t.counts_as_ours(p),
            false,
        );
        assert_eq!(d.verdict, Verdict::Run, "{}", d.said);
    }

    /// S1: a process list cut short by any error other than the end of the list is not used.
    #[test]
    fn a_process_list_that_ended_on_an_error_is_unreadable() {
        let rows = vec![(1, 0), (2, 1)];
        assert_eq!(
            whole_list(rows.clone(), ERROR_NO_MORE_FILES),
            Some(rows.clone())
        );
        assert_eq!(whole_list(rows.clone(), 5), None);
        assert_eq!(whole_list(rows, 0), None);
        assert_eq!(whole_list(Vec::new(), ERROR_NO_MORE_FILES), None);
    }

    /// The fake of a job's pid list: `pids` as Windows gives them, `ERROR_MORE_DATA` when the
    /// buffer is too small.
    fn fake_list(pids: &[u32]) -> impl Fn(&mut [usize]) -> io::Result<()> + '_ {
        const HEAD: usize = std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList)
            / std::mem::size_of::<usize>();
        move |buf| {
            if buf.len() - HEAD < pids.len() {
                return Err(io::Error::from_raw_os_error(ERROR_MORE_DATA as i32));
            }
            // SAFETY: an aligned buffer at least as big as the head.
            let list = unsafe { &mut *buf.as_mut_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() };
            list.NumberOfAssignedProcesses = pids.len() as u32;
            list.NumberOfProcessIdsInList = pids.len() as u32;
            for (i, p) in pids.iter().enumerate() {
                buf[HEAD + i] = *p as usize;
            }
            Ok(())
        }
    }

    /// The list grows until it fits, however many processes the job holds.
    #[test]
    fn the_pid_list_grows_until_it_fits_and_gives_up_past_its_cap() {
        let few: Vec<u32> = (1..=3).collect();
        assert_eq!(pid_list(1, &fake_list(&few)), Some(few.clone()));
        let many: Vec<u32> = (1..=1000).collect();
        assert_eq!(pid_list(1, &fake_list(&many)), Some(many.clone()));
        assert_eq!(pid_list(256, &fake_list(&many)), Some(many.clone()));
        let huge: Vec<u32> = (1..=70_000).collect();
        assert_eq!(pid_list(1, &fake_list(&huge)), None);
        assert_eq!(pid_list(1, &|_| Err(io::Error::from_raw_os_error(5))), None);
    }

    #[test]
    fn this_process_reads_as_its_own_job_says() {
        // SAFETY: the current process.
        let me = unsafe { GetCurrentProcess() };
        let (placement, _) = real_placement(me, std::process::id());
        match placement {
            Placement::Free => {
                assert!(!crate::launch_button::in_a_job(me));
            }
            Placement::HubJob(j) => assert!(j.pids.contains(&std::process::id())),
            other => panic!("{other:?}"),
        }
    }
}
