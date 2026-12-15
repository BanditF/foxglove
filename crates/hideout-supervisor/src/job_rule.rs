// SPDX-License-Identifier: MIT
//! The rule for a program the hub starts apart from itself (a local service, §8.13; a
//! `[[launch]]` button, §4.11): it must not end just because the hub ends.
//!
//! The question is not "is the new program in a job" (on Windows 11 every start context is:
//! Explorer's shortcut job, Task Scheduler's job, an agent's shell job). It is: *can a job it
//! stays in end it together with the hub?* A job ends its processes when its last handle closes
//! only if it has `KILL_ON_JOB_CLOSE`, and it closes with the hub only if nothing else keeps the
//! job open: that is, only if every process in it is the hub, a program the hub started
//! (directly or through its children), or the new program itself.
//!
//! So the hub refuses a start only when the job the new program stays in
//! - has `KILL_ON_JOB_CLOSE`, and
//! - holds no process outside the hub's own process tree.
//!
//! Everything else is allowed: no job; a job with no kill-on-close (it can't end the program);
//! a kill-on-close job that another program's process also holds (it outlives the hub). A job
//! that can't be read is refused, as before. [`judge`] is the rule over plain facts, so a test
//! gives it a fake job table; [`real_judge`] reads the facts from Windows.

use std::collections::HashSet;
use std::io;

use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, HANDLE, INVALID_HANDLE_VALUE};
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
/// start: " in the hub's reason, which the app shows). They name the limit that was found.
pub const ENDS_WITH_HUB: &str = "This would end with Hideout: its job closes all its programs when it ends (kill-on-close), and only Hideout's own programs are in it. Start Hideout from its own shortcut, then try again.";

/// The words of a refused start when Windows would not say what limits the job has.
pub const UNREADABLE_JOB: &str = "Windows would not say what limits its job has, so this might end with Hideout. Start Hideout from its own shortcut, then try again.";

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
            // An empty list is not a proof of anything: not "all ours".
            let ours = !job.pids.is_empty() && job.pids.iter().all(|&p| in_tree(p));
            let head = format!(
                "job limits {:#x} ({}), {} processes, all in Hideout's own tree: {}",
                job.flags,
                if kill {
                    "kill-on-close: closes all its programs when it ends"
                } else {
                    "no kill-on-close: can't end its programs"
                },
                job.pids.len(),
                yes(ours)
            );
            if kill && ours {
                (
                    Verdict::Refuse(ENDS_WITH_HUB),
                    format!("{head}: refused, it would end with Hideout"),
                )
            } else if !kill {
                (
                    Verdict::Run,
                    format!("{head}: allowed, the job can't end it"),
                )
            } else {
                (
                    Verdict::Run,
                    format!("{head}: allowed, other programs keep the job open past Hideout"),
                )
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

/// [`judge`] over what Windows says of the made (suspended) `child` of this process.
pub(crate) fn real_judge(child: HANDLE, broke_away: bool) -> Decision {
    // SAFETY: a process handle the caller holds.
    let child_pid = unsafe { GetProcessId(child) };
    let (placement, tree) = real_placement(child, child_pid);
    judge(&placement, &|p| tree.contains(&p), broke_away)
}

/// The placement of `child`, and the hub's process tree (empty unless a kill-on-close job
/// made the question matter).
fn real_placement(child: HANDLE, child_pid: u32) -> (Placement, HashSet<u32>) {
    let mut inside = 0;
    // SAFETY: a process handle with query rights; null asks for any job.
    if unsafe { IsProcessInJob(child, std::ptr::null_mut(), &mut inside) } == 0 {
        return (Placement::Unreadable, HashSet::new());
    }
    if inside == 0 {
        return (Placement::Free, HashSet::new());
    }
    let Some(job) = own_job() else {
        return (Placement::Unreadable, HashSet::new());
    };
    if !job.pids.contains(&child_pid) {
        return (Placement::OtherJob, HashSet::new());
    }
    if job.flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE == 0 {
        return (Placement::HubJob(job), HashSet::new());
    }
    match own_tree(child_pid) {
        Some(tree) => (Placement::HubJob(job), tree),
        None => (Placement::Unreadable, HashSet::new()),
    }
}

/// The limit flags and processes of the job this process is in (the null handle names it).
fn own_job() -> Option<JobFacts> {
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
    if ok == 0 {
        return None;
    }
    Some(JobFacts {
        flags: info.BasicLimitInformation.LimitFlags,
        pids: own_job_pids()?,
    })
}

fn own_job_pids() -> Option<Vec<u32>> {
    // The two counts before the list, in words.
    const HEAD: usize = std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList)
        / std::mem::size_of::<usize>();
    let mut room = 256;
    loop {
        let mut buf = vec![0usize; HEAD + room];
        // SAFETY: an aligned buffer of the size given, for the info class; null is this
        // process's job.
        let ok = unsafe {
            QueryInformationJobObject(
                std::ptr::null_mut(),
                JobObjectBasicProcessIdList,
                buf.as_mut_ptr().cast(),
                std::mem::size_of_val(buf.as_slice()) as u32,
                std::ptr::null_mut(),
            )
        };
        if ok != 0 {
            // SAFETY: Windows filled the head of the buffer.
            let list = unsafe { &*buf.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() };
            let n = list.NumberOfProcessIdsInList as usize;
            if n > room {
                return None;
            }
            return Some(buf[HEAD..HEAD + n].iter().map(|&p| p as u32).collect());
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(ERROR_MORE_DATA as i32) || room >= 1 << 16 {
            return None;
        }
        room *= 4;
    }
}

/// This process, every process below it (by parent pid, at one look at the process list) and
/// `child_pid`. `None` when the list can't be read. A pid reused since its parent ended can
/// only add a process to the tree, which makes a refusal likelier, never an allowance.
fn own_tree(child_pid: u32) -> Option<HashSet<u32>> {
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
    while more {
        parents.push((e.th32ProcessID, e.th32ParentProcessID));
        // SAFETY: as above.
        more = unsafe { Process32NextW(snap.0, &mut e) } != 0;
    }
    if parents.is_empty() {
        return None;
    }
    Some(tree_of(std::process::id(), child_pid, &parents))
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
        assert!(d.said.contains("no job"), "{}", d.said);
    }

    #[test]
    fn a_kill_on_close_job_of_only_our_tree_is_refused() {
        let d = judge(&job(KILL, &[10, 11, 12]), &ours, false);
        assert_eq!(d.verdict, Verdict::Refuse(ENDS_WITH_HUB));
        assert_eq!(
            d.said,
            "job limits 0x2000 (kill-on-close: closes all its programs when it ends), 3 processes, all in Hideout's own tree: yes: refused, it would end with Hideout"
        );
    }

    #[test]
    fn a_kill_on_close_job_with_other_processes_runs() {
        // Another program's process holds the job open, so it outlives the hub.
        for flags in [KILL, 0x1800 | KILL, 0x800 | KILL] {
            let d = judge(&job(flags, &[10, 12, 50]), &ours, false);
            assert_eq!(d.verdict, Verdict::Run, "{flags:#x}");
            assert!(d.said.contains("kill-on-close: closes all"), "{}", d.said);
            assert!(
                d.said
                    .ends_with("tree: no: allowed, other programs keep the job open past Hideout"),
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
            assert!(
                d.said.contains("no kill-on-close: can't end its programs"),
                "{}",
                d.said
            );
            assert!(
                d.said.ends_with("tree: yes: allowed, the job can't end it"),
                "{}",
                d.said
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

    #[test]
    fn the_words_say_what_to_do_next() {
        for w in [ENDS_WITH_HUB, UNREADABLE_JOB] {
            assert!(w.contains("Start Hideout from its own shortcut"), "{w}");
            assert!(w.ends_with("try again."), "{w}");
        }
        assert!(ENDS_WITH_HUB.contains("(kill-on-close)"));
        assert!(ENDS_WITH_HUB.contains("only Hideout's own programs are in it"));
        assert!(UNREADABLE_JOB.starts_with("Windows would not say what limits its job has"));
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
