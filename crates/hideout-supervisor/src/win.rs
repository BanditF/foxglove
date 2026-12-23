// SPDX-License-Identifier: MIT
//! Windows pieces (§7.7): a named Job Object per instance with memory and CPU caps and no
//! breakaway, starting a process inside it before it runs a single instruction, opening a
//! process again by pid after a hub restart, its image path and start time, and the
//! one-supervisor-per-folder lock.

use std::collections::hash_map::RandomState;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::hash::BuildHasher;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::instances::Handed;
use hideout_contract::module::ResourceLimits;
use windows_sys::Win32::Foundation::{
    CloseHandle, CompareObjectHandles, DuplicateHandle, GetLastError, ERROR_ALREADY_EXISTS,
    ERROR_MORE_DATA, FILETIME, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, Thread32First, Thread32Next,
    PROCESSENTRY32W, TH32CS_SNAPPROCESS, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
    JobObjectAssociateCompletionPortInformation, JobObjectBasicAccountingInformation,
    JobObjectBasicProcessIdList, JobObjectBasicUIRestrictions, JobObjectCpuRateControlInformation,
    JobObjectExtendedLimitInformation, OpenJobObjectW, QueryInformationJobObject,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_ASSOCIATE_COMPLETION_PORT,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_BASIC_PROCESS_ID_LIST,
    JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_CPU_RATE_CONTROL_ENABLE,
    JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
    JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_EXITWINDOWS,
    JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES,
    JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
};
use windows_sys::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, GetTickCount64};
use windows_sys::Win32::System::SystemServices::{
    JOB_OBJECT_MSG_ABNORMAL_EXIT_PROCESS, JOB_OBJECT_MSG_ACTIVE_PROCESS_ZERO,
    JOB_OBJECT_MSG_EXIT_PROCESS, JOB_OBJECT_MSG_NEW_PROCESS,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetExitCodeProcess, GetProcessId, GetProcessTimes,
    OpenProcess, OpenThread, QueryFullProcessImageNameW, ResumeThread, TerminateProcess,
    WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED, INFINITE, PROCESS_DUP_HANDLE,
    PROCESS_NAME_FORMAT, PROCESS_NAME_NATIVE, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    THREAD_SUSPEND_RESUME,
};
use windows_sys::Win32::System::IO::{
    CreateIoCompletionPort, GetQueuedCompletionStatus, PostQueuedCompletionStatus,
};

/// An owned kernel handle.
pub struct Handle(pub(crate) HANDLE);

// SAFETY: kernel handles may be used from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is owned and closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Held around every process start of the supervisor: an AppContainer start makes its three
/// handles inheritable for a moment, and no other start may pick them up meanwhile.
pub(crate) static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Starts `command` under [`SPAWN`]: for every start in the hub process outside the
/// supervisor (the shell opening a folder in Explorer), so it never inherits a contained
/// module's handles (#1089 re-check).
pub fn spawn(command: &mut Command) -> io::Result<Child> {
    let _spawning = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
    command.spawn()
}

/// UI limits of every module job (#1182, contract §6.4): no USER handles (windows, hooks, menus)
/// of processes outside the job, so a module cannot send messages or synthesise input into hub
/// dialogs; no desktop switching or creation; no SystemParametersInfo changes; no global atoms
/// outside its own; no ExitWindowsEx. The clipboard is left open on purpose (Copy diagnostics,
/// paste in a module's own windows); display settings are not restricted either.
pub(crate) const UI_LIMITS: u32 = JOB_OBJECT_UILIMIT_HANDLES
    | JOB_OBJECT_UILIMIT_DESKTOP
    | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
    | JOB_OBJECT_UILIMIT_GLOBALATOMS
    | JOB_OBJECT_UILIMIT_EXITWINDOWS;

/// JOB_OBJECT_ASSIGN_PROCESS | SET_ATTRIBUTES | QUERY | TERMINATE (winnt.h).
const JOB_ACCESS: u32 = 0x1 | 0x2 | 0x4 | 0x8;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn check(h: HANDLE) -> io::Result<Handle> {
    if h.is_null() || h == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(Handle(h))
    }
}

/// The caps each instance's Job Object gets (§7.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    /// All the job's processes together, in bytes.
    pub memory: usize,
    /// Hard CPU cap in 1/100 of a percent of the whole machine (5000 = half).
    pub cpu_rate: u32,
}

/// What a module's `[limits] memory_mb` comes to (§7.7, v1.38 clarification).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryAsk {
    /// No ask: the default holds.
    Default,
    /// Honoured: this many bytes for all its processes.
    Honoured(usize),
    /// Over [`Caps::MEMORY_ASK_MAX`] (the MiB asked): refused, the default holds.
    TooLarge(u32),
    /// Not a size a module can run in (the MiB asked, under the contract's 16): the default
    /// holds.
    Malformed(u32),
}

impl MemoryAsk {
    /// What a `memory_mb` ask comes to against `default` bytes: up to the larger of `default`
    /// and [`Caps::MEMORY_ASK_MAX`] it is honoured, as is any ask under the default.
    pub fn of(memory_mb: Option<u32>, default: usize) -> MemoryAsk {
        let Some(mb) = memory_mb else {
            return MemoryAsk::Default;
        };
        if mb < hideout_contract::module::LIMITS_MEMORY_MB_MIN {
            return MemoryAsk::Malformed(mb);
        }
        let bytes = (mb as usize).saturating_mul(1 << 20);
        if bytes > default.max(Caps::MEMORY_ASK_MAX) {
            MemoryAsk::TooLarge(mb)
        } else {
            MemoryAsk::Honoured(bytes)
        }
    }

    /// The job's memory cap in bytes: the ask when honoured, else `default`.
    pub fn bytes(self, default: usize) -> usize {
        match self {
            MemoryAsk::Honoured(b) => b,
            _ => default,
        }
    }
}

impl Caps {
    /// The hub's default (§7.7, v1.10): what a module with no `[limits]` gets. 4 GiB for all its
    /// processes, half the machine's CPU. CPU is never more than this; memory may ask up to
    /// [`Caps::MEMORY_ASK_MAX`].
    pub const HUB_MAX: Caps = Caps {
        memory: 4 << 30,
        cpu_rate: 5000,
    };

    /// The most job memory an app may ask for in `[limits] memory_mb` (§7.7, v1.38
    /// clarification): 8 GiB. A larger ask is refused and the default holds.
    pub const MEMORY_ASK_MAX: usize = 8 << 30;

    /// A module's caps from its manifest's `[limits]` (§7.7): memory as [`MemoryAsk::of`] has it
    /// (asks up to [`Caps::MEMORY_ASK_MAX`] are honoured, larger or malformed ones keep
    /// `default`'s), CPU clamped to `default`'s; an absent value (or no `[limits]`) is
    /// `default`'s.
    pub fn for_module(limits: Option<&ResourceLimits>, default: Caps) -> Caps {
        let l = limits.copied().unwrap_or_default();
        Caps {
            memory: MemoryAsk::of(l.memory_mb, default.memory).bytes(default.memory),
            cpu_rate: l.cpu_percent.map_or(default.cpu_rate, |c| {
                c.saturating_mul(100).min(default.cpu_rate)
            }),
        }
    }
}

impl Default for Caps {
    fn default() -> Self {
        Caps::HUB_MAX
    }
}

/// The key of the notice [`Watch::quit`] posts.
const QUIT: usize = usize::MAX;

/// One message of a [`Watch`]'s port.
struct Notice {
    /// For a job's notice, one of `JOB_OBJECT_MSG_*`.
    message: u32,
    key: usize,
    /// For a job's notice about one process, its pid.
    #[cfg_attr(not(test), allow(dead_code))]
    pid: usize,
}

impl Notice {
    /// Whether it says that processes started or ended in a job.
    fn is_change(&self) -> bool {
        matches!(
            self.message,
            JOB_OBJECT_MSG_NEW_PROCESS
                | JOB_OBJECT_MSG_EXIT_PROCESS
                | JOB_OBJECT_MSG_ABNORMAL_EXIT_PROCESS
                | JOB_OBJECT_MSG_ACTIVE_PROCESS_ZERO
        )
    }
}

/// Windows' notices of processes starting and ending in the jobs added to it (an I/O completion
/// port): what is written down for a listed job follows what runs in it, and nothing is polled
/// (#1588). Windows does not promise that every notice arrives.
pub(crate) struct Watch(Handle);

impl Watch {
    pub(crate) fn new() -> io::Result<Watch> {
        // SAFETY: a new port, bound to no file.
        let port =
            unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1) };
        check(port).map(Watch)
    }

    /// Watches `job` from now on.
    pub(crate) fn add(&self, job: &Job) -> io::Result<()> {
        let mut to = JOBOBJECT_ASSOCIATE_COMPLETION_PORT::default();
        // A job tells one port, so one an earlier hub or an earlier call set is removed first.
        // With none set this may be refused, which changes nothing.
        let _ = job.associate(&to);
        to.CompletionPort = self.0 .0;
        job.associate(&to)
    }

    /// The next message, waiting at most `millis` for one. `None` when none came, or the port
    /// fails.
    fn next(&self, millis: u32) -> Option<Notice> {
        let (mut message, mut key, mut detail) = (0u32, 0usize, std::ptr::null_mut());
        // SAFETY: an owned port and valid out-pointers. For a job's notice the last one takes
        // a number (a pid), which is never followed.
        let ok = unsafe {
            GetQueuedCompletionStatus(self.0 .0, &mut message, &mut key, &mut detail, millis)
        };
        (ok != 0).then_some(Notice {
            message,
            key,
            pid: detail as usize,
        })
    }

    /// Blocks until processes have started or ended in a watched job, then takes what else
    /// arrives within `gather` of that first notice: however fast processes come and go, it
    /// answers once in that time at most. `false` once [`Watch::quit`] was called, or if the
    /// port fails.
    pub(crate) fn changed(&self, gather: Duration) -> bool {
        // When the gathering ends; set by the first notice of a change.
        let mut until: Option<Instant> = None;
        loop {
            let wait = match until.map(|end| end.saturating_duration_since(Instant::now())) {
                None => INFINITE,
                Some(left) if left.is_zero() => return true,
                Some(left) => u32::try_from(left.as_millis()).map_or(INFINITE - 1, |ms| ms.max(1)),
            };
            let Some(notice) = self.next(wait) else {
                // The time is up, or the port fails.
                return until.is_some();
            };
            if notice.key == QUIT {
                return false;
            }
            if notice.is_change() {
                until.get_or_insert_with(|| Instant::now() + gather);
            }
        }
    }

    /// Makes [`Watch::changed`] answer `false`.
    pub(crate) fn quit(&self) {
        // SAFETY: an owned port; no overlapped structure goes with the notice.
        if unsafe { PostQueuedCompletionStatus(self.0 .0, 0, QUIT, std::ptr::null()) } == 0 {
            let e = io::Error::last_os_error();
            log::warn!("supervisor: job watch not told to end: {e}");
        }
    }
}

/// A named Job Object. Closing the handle does not end the processes (no kill-on-close): a
/// module keeps running for its grace period when the hub goes (§7.9).
///
/// Windows keeps a job's name only while a handle on it is open, so the job's processes are
/// given one with no access ([`Job::hand_to`]): a restarted hub opens the job again, and
/// ending it ends everything in it, what started before the restart too (#1516). A job none of
/// whose processes holds such a handle loses its name with the hub; its processes stay in it
/// with its caps, and can only be nested into a fresh job ([`Job::assign`], #986).
pub struct Job {
    handle: Handle,
    pub name: String,
    /// By (pid, start time), the value in that process of the handle it was given.
    handed: Mutex<BTreeMap<(u32, u64), u64>>,
}

impl Job {
    /// `Local\hideout-job-<user>-<module>-<instance>`.
    pub fn name_for(user: &str, module: &str, instance: u64) -> String {
        format!(r"Local\hideout-job-{user}-{module}-{instance}")
    }

    /// Whether `name` is one [`Job::name_for`] gives a job of `user`'s `module`, of any
    /// instance.
    pub fn is_name_for(user: &str, module: &str, name: &str) -> bool {
        name.strip_prefix(&format!(r"Local\hideout-job-{user}-{module}-"))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    }

    fn new(handle: Handle, name: &str) -> Job {
        Job {
            handle,
            name: name.into(),
            handed: Mutex::default(),
        }
    }

    /// While this is held, [`Job::keep_members`] waits.
    pub(crate) fn lock_handed(&self) -> MutexGuard<'_, BTreeMap<(u32, u64), u64>> {
        self.handed.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The processes given a handle on the job, for the records (#1588).
    pub(crate) fn handed(&self) -> Vec<Handed> {
        let all = self.lock_handed();
        let one = |(&(pid, started), &handle): (&(u32, u64), &u64)| Handed {
            pid,
            started,
            handle,
        };
        all.iter().map(one).collect()
    }

    /// Takes over what the records say of that, for a job opened again.
    pub(crate) fn set_handed(&self, before: &[Handed]) {
        let before = before.iter().map(|h| ((h.pid, h.started), h.handle));
        self.lock_handed().extend(before);
    }

    /// A job `create` makes for `user`'s `module`, under the name of `instance`. When that
    /// can't be had (something else holds the name), under one of the same form with a number
    /// nobody can know beforehand, so a taken name doesn't keep an app from starting (#1588).
    pub(crate) fn create_free(
        user: &str,
        module: &str,
        instance: u64,
        create: impl Fn(&str) -> io::Result<Job>,
    ) -> io::Result<Job> {
        const OTHERS: u32 = 3;
        let mut made = create(&Job::name_for(user, module, instance));
        for _ in 0..OTHERS {
            let Err(e) = &made else {
                break;
            };
            log::warn!("supervisor: {module}: job not made ({e}); trying another name");
            // Hashed with keys the system seeded at random.
            let other = RandomState::new().hash_one(instance);
            made = create(&Job::name_for(user, module, other));
        }
        made
    }

    pub fn create(name: &str, caps: Caps) -> io::Result<Job> {
        Self::create_with(name, caps, true)
    }

    /// A job for a process that already runs in another job (the §7.9 take-back, [`Job::assign`]):
    /// Windows refuses to nest such a process into a job that sets UI limits (error 50), so this
    /// one sets none. The old job's UI limits keep holding for the process: nesting only adds.
    pub fn create_nested(name: &str, caps: Caps) -> io::Result<Job> {
        Self::create_with(name, caps, false)
    }

    fn create_with(name: &str, caps: Caps, ui_limits: bool) -> io::Result<Job> {
        let w = wide(name);
        // Its own security, not the token's defaults: it is all that limits what a holder of a
        // handle on the job can ask for ([`Job::hand_to`]).
        let security = hideout_acl::Descriptor::job()?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: security.as_ptr(),
            bInheritHandle: 0,
        };
        // SAFETY: a valid wide string; attributes and a descriptor that outlive the call.
        let h = unsafe { CreateJobObjectW(&attributes, w.as_ptr()) };
        // SAFETY: read right after the call that set it.
        let found = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let job = Job::new(check(h)?, name);
        // A job of that name still held by processes is theirs, never a new instance's.
        if found {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("a job named {name} exists"),
            ));
        }
        job.set_caps(caps)?;
        if ui_limits {
            let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
                UIRestrictionsClass: UI_LIMITS,
            };
            // SAFETY: the struct and its size match the info class.
            let ok = unsafe {
                SetInformationJobObject(
                    job.handle.0,
                    JobObjectBasicUIRestrictions,
                    &ui as *const _ as *const _,
                    std::mem::size_of_val(&ui) as u32,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(job)
    }

    /// Gives the job the memory and CPU caps `caps` (§7.7).
    pub fn set_caps(&self, caps: Caps) -> io::Result<()> {
        let mut ext = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // No JOB_OBJECT_LIMIT_BREAKAWAY_OK / SILENT_BREAKAWAY_OK: children stay in the job.
        ext.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_JOB_MEMORY | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        ext.JobMemoryLimit = caps.memory;
        // SAFETY: the struct and its size match the info class.
        let ok = unsafe {
            SetInformationJobObject(
                self.handle.0,
                JobObjectExtendedLimitInformation,
                &ext as *const _ as *const _,
                std::mem::size_of_val(&ext) as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut cpu = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
            ControlFlags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
            ..Default::default()
        };
        cpu.Anonymous.CpuRate = caps.cpu_rate.clamp(1, 10000);
        // SAFETY: as above.
        let ok = unsafe {
            SetInformationJobObject(
                self.handle.0,
                JobObjectCpuRateControlInformation,
                &cpu as *const _ as *const _,
                std::mem::size_of_val(&cpu) as u32,
            )
        };
        if ok == 0 {
            // A CPU cap can be refused in a nested job (a lab runner's own job): the memory cap
            // and containment still hold.
            let e = io::Error::last_os_error();
            log::warn!("supervisor: CPU cap on {} refused: {e}", self.name);
        }
        Ok(())
    }

    /// The caps the job holds now, read back from Windows: the job memory limit (0 when none)
    /// and the hard CPU rate (0 when none).
    pub fn caps(&self) -> io::Result<Caps> {
        let mut ext = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // SAFETY: the struct and its size match the info class; an owned job handle.
        let ok = unsafe {
            QueryInformationJobObject(
                self.handle.0,
                JobObjectExtendedLimitInformation,
                &mut ext as *mut _ as *mut _,
                std::mem::size_of_val(&ext) as u32,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut cpu = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION::default();
        // SAFETY: as above.
        let ok = unsafe {
            QueryInformationJobObject(
                self.handle.0,
                JobObjectCpuRateControlInformation,
                &mut cpu as *mut _ as *mut _,
                std::mem::size_of_val(&cpu) as u32,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let hard = JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP;
        let memory = if ext.BasicLimitInformation.LimitFlags & JOB_OBJECT_LIMIT_JOB_MEMORY != 0 {
            ext.JobMemoryLimit
        } else {
            0
        };
        // SAFETY: CpuRate is the union member for the hard-cap flags.
        let cpu_rate = if cpu.ControlFlags & hard == hard {
            unsafe { cpu.Anonymous.CpuRate }
        } else {
            0
        };
        Ok(Caps { memory, cpu_rate })
    }

    /// The UI restriction flags the job holds now (`JOB_OBJECT_UILIMIT_*`).
    pub fn ui_limits(&self) -> io::Result<u32> {
        let mut ui = JOBOBJECT_BASIC_UI_RESTRICTIONS::default();
        // SAFETY: the struct and its size match the info class; an owned job handle.
        let ok = unsafe {
            QueryInformationJobObject(
                self.handle.0,
                JobObjectBasicUIRestrictions,
                &mut ui as *mut _ as *mut _,
                std::mem::size_of_val(&ui) as u32,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(ui.UIRestrictionsClass)
    }

    /// How many processes run in the job now (0 once the module and everything it started,
    /// an installer helper included, have ended).
    pub fn active_processes(&self) -> io::Result<u32> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: the struct and its size match the info class.
        let ok = unsafe {
            QueryInformationJobObject(
                self.handle.0,
                JobObjectBasicAccountingInformation,
                &mut info as *mut _ as *mut _,
                std::mem::size_of_val(&info) as u32,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.ActiveProcesses)
    }

    /// Whether process `p` runs inside this job (or a job nested in it).
    pub fn holds(&self, p: &Process) -> io::Result<bool> {
        let mut inside = 0;
        // SAFETY: owned process and job handles.
        let ok = unsafe { IsProcessInJob(p.0 .0, self.handle.0, &mut inside) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(inside != 0)
    }

    /// Whether this hub itself runs inside the job (an app of it started the hub): such a job
    /// is never used or ended. A question that fails counts as yes.
    pub fn holds_this_process(&self) -> bool {
        let mut inside = 0;
        // SAFETY: the pseudo handle of this process and an owned job handle.
        let ok = unsafe { IsProcessInJob(GetCurrentProcess(), self.handle.0, &mut inside) };
        ok == 0 || inside != 0
    }

    /// The pids of the processes in the job and the jobs nested in it.
    fn pids(&self) -> io::Result<Vec<u32>> {
        // The two counts before the list, in words.
        const HEAD: usize = std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList)
            / std::mem::size_of::<usize>();
        let mut room = 64;
        loop {
            let mut buf = vec![0usize; HEAD + room];
            // SAFETY: an aligned buffer of the size given, for the info class.
            let ok = unsafe {
                QueryInformationJobObject(
                    self.handle.0,
                    JobObjectBasicProcessIdList,
                    buf.as_mut_ptr().cast(),
                    std::mem::size_of_val(buf.as_slice()) as u32,
                    std::ptr::null_mut(),
                )
            };
            if ok != 0 {
                // SAFETY: Windows filled the head of the buffer.
                let list = unsafe { &*buf.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() };
                let n = (list.NumberOfProcessIdsInList as usize).min(room);
                return Ok(buf[HEAD..HEAD + n].iter().map(|&p| p as u32).collect());
            }
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(ERROR_MORE_DATA as i32) || room >= 1 << 16 {
                return Err(e);
            }
            room *= 2;
        }
    }

    /// Whether the process with this pid and start time runs in the job now.
    pub fn runs(&self, pid: u32, started: u64) -> bool {
        Process::open_to_check(pid).is_ok_and(|p| {
            p.running()
                && p.started().is_ok_and(|s| s == started)
                && self.holds(&p).unwrap_or(false)
        })
    }

    /// The processes running in the job now, as (pid, start time), each handed the job
    /// ([`Job::hand_to`]) unless it still holds the handle it was given before (#1588). One that
    /// can't be asked is left out. `None` when the job's processes can't be listed (logged).
    pub fn keep_members(&self) -> Option<Vec<(u32, u64)>> {
        let pids = self
            .pids()
            .map_err(|e| log::warn!("supervisor: processes of {} not listed: {e}", self.name))
            .ok()?;
        let mut handed = self.lock_handed();
        // Ones that have left the job are forgotten.
        handed.retain(|(pid, _), _| pids.contains(pid));
        let mut members = Vec::new();
        for pid in pids {
            let Ok(p) = Process::open_to_check(pid) else {
                continue;
            };
            // A pid that has gone to another process since the list was made isn't a member.
            if !(p.running() && self.holds(&p).unwrap_or(false)) {
                continue;
            }
            let Ok(started) = p.started() else {
                continue;
            };
            // `p` stays open, so the pid still names this process.
            let before = handed.get(&(pid, started)).copied();
            match open(pid, PROCESS_DUP_HANDLE).and_then(|d| self.hand_once(d.0, before)) {
                Ok(theirs) => {
                    handed.insert((pid, started), theirs);
                }
                Err(e) => log::debug!("supervisor: {} not handed to pid {pid}: {e}", self.name),
            }
            members.push((pid, started));
        }
        Some(members)
    }

    /// The value in `process` of a handle on the job: `before`, one it was given earlier, while
    /// that is still on this job, else a new one ([`Job::hand_to`]).
    fn hand_once(&self, process: HANDLE, before: Option<u64>) -> io::Result<u64> {
        match before {
            Some(theirs) if self.is_held_as(process, theirs) => Ok(theirs),
            _ => self.hand_to(process).map(|theirs| theirs as u64),
        }
    }

    /// Whether the handle of value `theirs` in `process` is one on this job.
    fn is_held_as(&self, process: HANDLE, theirs: u64) -> bool {
        let mut here: HANDLE = std::ptr::null_mut();
        // SAFETY: a process handle with the right to duplicate and a valid out-pointer; a value
        // that is no handle there is refused. No access: the copy grants nothing.
        let ok = unsafe {
            DuplicateHandle(
                process,
                theirs as usize as HANDLE,
                GetCurrentProcess(),
                &mut here,
                0,
                0,
                0,
            )
        };
        if ok == 0 {
            return false;
        }
        let here = Handle(here);
        // SAFETY: two owned handles.
        unsafe { CompareObjectHandles(here.0, self.handle.0) != 0 }
    }

    /// Gives `process`, one of the job's (a handle with the right to duplicate into it), a
    /// handle on the job. The handle as given allows nothing; what its holder can get by asking
    /// again is limited by the job's security descriptor ([`hideout_acl::Descriptor::job`]),
    /// which gives an AppContainer or Low-integrity process nothing. It is inheritable, so what
    /// the process starts with handle inheritance holds one too. While one is open the job keeps
    /// its name. Answers the handle's value in that process.
    pub(crate) fn hand_to(&self, process: HANDLE) -> io::Result<HANDLE> {
        let mut theirs: HANDLE = std::ptr::null_mut();
        // SAFETY: an owned job handle and a process handle; a valid out-pointer. No access and
        // no `DUPLICATE_SAME_ACCESS`: the new handle grants nothing.
        let ok = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                self.handle.0,
                process,
                &mut theirs,
                0,
                1,
                0,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(theirs)
    }

    /// [`Job::hand_to`] for a process being started, before it runs. A refusal only costs the
    /// job's name after a hub restart: it is logged, and the start goes on.
    pub(crate) fn hand_at_start(&self, process: HANDLE) {
        let theirs = match self.hand_to(process) {
            Ok(theirs) => theirs as u64,
            Err(e) => {
                log::warn!(
                    "supervisor: {} not handed to its process ({e}); after a hub restart a stop \
                     won't reach what it started before",
                    self.name
                );
                return;
            }
        };
        // SAFETY: a process handle with query rights.
        let pid = unsafe { GetProcessId(process) };
        // Without its start time it isn't written down, and is handed the job once more later.
        if let Ok(started) = started_of(process) {
            self.lock_handed().insert((pid, started), theirs);
        }
    }

    /// Opens a job the hub made before it restarted (§7.9).
    pub fn open(name: &str) -> io::Result<Job> {
        let w = wide(name);
        // SAFETY: a valid wide string.
        let handle = check(unsafe { OpenJobObjectW(JOB_ACCESS, 0, w.as_ptr()) })?;
        Ok(Job::new(handle, name))
    }

    /// Puts a running process in this job (§7.9 take-back, when its own job can't be opened). A
    /// process already in a job is nested: this job must be new and empty, and it becomes a
    /// child of the old one, whose caps still hold. Processes the module started before are not
    /// moved.
    pub fn assign(&self, p: &Process) -> io::Result<()> {
        // SAFETY: owned job and process handles; the process has PROCESS_SET_QUOTA.
        if unsafe { AssignProcessToJobObject(self.handle.0, p.0 .0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Sets or, with a null port, removes the completion port the job tells of its processes.
    fn associate(&self, to: &JOBOBJECT_ASSOCIATE_COMPLETION_PORT) -> io::Result<()> {
        // SAFETY: the struct and its size match the info class; an owned job handle.
        let ok = unsafe {
            SetInformationJobObject(
                self.handle.0,
                JobObjectAssociateCompletionPortInformation,
                to as *const _ as *const _,
                std::mem::size_of_val(to) as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// The job's handle, for the AppContainer launch (`crate::sandbox`).
    pub(crate) fn raw(&self) -> HANDLE {
        self.handle.0
    }

    /// Ends every process in the job.
    pub fn kill(&self, code: u32) {
        // SAFETY: an owned job handle.
        if unsafe { TerminateJobObject(self.handle.0, code) } == 0 {
            let e = io::Error::last_os_error();
            log::warn!("supervisor: ending a module's job failed: {e}");
        }
    }

    /// Starts `command` suspended, puts it in this job, then lets it run: the process and every
    /// child it makes are inside before its first instruction.
    pub fn spawn(&self, command: Command) -> io::Result<Child> {
        self.spawn_with(command, |mut c| c.spawn())
    }

    /// [`Job::spawn`] with the spawn step given (the legacy stdio bridge spawns for itself).
    pub fn spawn_with(
        &self,
        mut command: Command,
        spawn: impl FnOnce(Command) -> io::Result<Child>,
    ) -> io::Result<Child> {
        command.creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW);
        let mut child = {
            let _spawning = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
            spawn(command)?
        };
        // SAFETY: the child's process handle is valid while `child` lives.
        let ok = unsafe { AssignProcessToJobObject(self.handle.0, child.as_raw_handle() as _) };
        if ok == 0 {
            let e = io::Error::last_os_error();
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        self.hand_at_start(child.as_raw_handle() as _);
        resume(child.id())?;
        Ok(child)
    }
}

/// A handle on process `pid` with the rights `access`.
fn open(pid: u32, access: u32) -> io::Result<Handle> {
    // SAFETY: plain call; the handle is checked.
    check(unsafe { OpenProcess(access, 0, pid) })
}

/// Resumes every thread of a process started suspended (only its first thread exists).
fn resume(pid: u32) -> io::Result<()> {
    // SAFETY: a snapshot handle checked and owned below.
    let snap = check(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) })?;
    let mut te = THREADENTRY32 {
        dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut resumed = 0;
    // SAFETY: `te` is sized; the snapshot is valid.
    let mut more = unsafe { Thread32First(snap.0, &mut te) } != 0;
    while more {
        if te.th32OwnerProcessID == pid {
            // SAFETY: thread handle checked and closed by `Handle`.
            if let Ok(t) = check(unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, te.th32ThreadID) }) {
                unsafe { ResumeThread(t.0) };
                resumed += 1;
            }
        }
        // SAFETY: as above.
        more = unsafe { Thread32Next(snap.0, &mut te) } != 0;
    }
    if resumed == 0 {
        return Err(io::Error::other(format!("no thread of {pid} to resume")));
    }
    Ok(())
}

/// Whether any process runs the program at `path` right now: one look at the process list, by
/// program path (never by name). A process that can't be asked is not counted. For the update
/// press (gap 7): an app that runs outside Hideout must be closed before it is updated.
pub fn program_runs(path: &std::path::Path) -> bool {
    // SAFETY: a snapshot handle checked and owned below.
    let Ok(snap) = check(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return false;
    };
    let mut e = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    let me = std::process::id();
    let mut found = false;
    // SAFETY: `e` is sized; the snapshot is valid.
    let mut more = unsafe { Process32FirstW(snap.0, &mut e) } != 0;
    while more && !found {
        let pid = e.th32ProcessID;
        if pid != me {
            if let Ok(p) = Process::open_to_check(pid) {
                found = p.running()
                    && p.image().is_ok_and(|img| {
                        hideout_registry::keyboard::same_path(
                            &img.to_string_lossy(),
                            &path.to_string_lossy(),
                        )
                    });
            }
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(snap.0, &mut e) } != 0;
    }
    found
}

/// How many times ending a process that was still running failed in this run.
static FAILED_KILLS: AtomicU64 = AtomicU64::new(0);

/// The count of [`Process::kill`] calls that failed on a process still running.
pub fn failed_kills() -> u64 {
    FAILED_KILLS.load(Ordering::Relaxed)
}

/// A process the hub didn't start in this run (taken back, §7.9), or any pid to inspect.
pub struct Process(Handle);

impl Process {
    /// Takes ownership of a process handle (one `CreateProcessW` returned).
    pub(crate) fn from_raw(h: HANDLE) -> Process {
        Process(Handle(h))
    }

    pub(crate) fn raw(&self) -> HANDLE {
        self.0 .0
    }

    /// Its process id.
    pub fn pid(&self) -> u32 {
        // SAFETY: an owned process handle.
        unsafe { windows_sys::Win32::System::Threading::GetProcessId(self.0 .0) }
    }

    pub fn open(pid: u32) -> io::Result<Process> {
        open(
            pid,
            PROCESS_SYNCHRONIZE
                | PROCESS_QUERY_LIMITED_INFORMATION
                | PROCESS_TERMINATE
                | PROCESS_SET_QUOTA,
        )
        .map(Process)
    }

    /// Opens `pid` with only the rights to read what it is, wait for it and end it (no job
    /// quota right): what ending one recorded process needs.
    pub fn open_to_end(pid: u32) -> io::Result<Process> {
        open(
            pid,
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
        )
        .map(Process)
    }

    /// Like [`Process::open`], with only the rights to ask what it is: it can't be ended.
    pub(crate) fn open_to_check(pid: u32) -> io::Result<Process> {
        open(pid, PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION).map(Process)
    }

    /// Whether it has ended; `None` when Windows doesn't say.
    pub fn ended(&self) -> Option<bool> {
        // SAFETY: a process handle with SYNCHRONIZE.
        match unsafe { WaitForSingleObject(self.0 .0, 0) } {
            WAIT_OBJECT_0 => Some(true),
            WAIT_TIMEOUT => Some(false),
            _ => None,
        }
    }

    /// Waits at most `ms` for it to end; whether it did.
    pub fn ended_within(&self, ms: u32) -> bool {
        // SAFETY: a process handle with SYNCHRONIZE.
        unsafe { WaitForSingleObject(self.0 .0, ms) == WAIT_OBJECT_0 }
    }

    /// When it started: a FILETIME (100 ns since 1601). With the pid, this names one process;
    /// a reused pid has another start time.
    pub fn started(&self) -> io::Result<u64> {
        started_of(self.0 .0)
    }

    /// False once it has ended (a handle can outlive the process).
    pub fn running(&self) -> bool {
        // SAFETY: a process handle with SYNCHRONIZE.
        unsafe { WaitForSingleObject(self.0 .0, 0) == WAIT_TIMEOUT }
    }

    /// Ends this one process (never by name). One that is still running after Windows refused
    /// is counted ([`failed_kills`]) and its line says how many so far, so a program that was
    /// meant to end and did not (a refused start's suspended child) is never silent.
    pub fn kill(&self, code: u32) {
        // SAFETY: a process handle with PROCESS_TERMINATE.
        if unsafe { TerminateProcess(self.0 .0, code) } == 0 {
            let e = io::Error::last_os_error();
            // Ending a process that has already ended fails too: only one still running is
            // worth a line.
            if self.running() {
                let n = FAILED_KILLS.fetch_add(1, Ordering::Relaxed) + 1;
                log::warn!("supervisor: ending a process failed ({n} so far): {e}");
            }
        }
    }

    /// The full path of its exe.
    pub fn image(&self) -> io::Result<PathBuf> {
        image_of(self.0 .0, PROCESS_NAME_WIN32)
            .map(|name| PathBuf::from(OsString::from_wide(&name)))
    }

    /// The program path it was started from, as Windows names it at device level. Renaming the
    /// file under the running process doesn't change it.
    pub fn native_image(&self) -> io::Result<String> {
        native_image_of(self.0 .0)
    }

    /// Blocks until it ends; its exit code.
    pub fn wait(&self) -> io::Result<i64> {
        // SAFETY: a process handle with SYNCHRONIZE.
        if unsafe { WaitForSingleObject(self.0 .0, INFINITE) } != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        let mut code = 0u32;
        // SAFETY: as above, with query rights.
        if unsafe { GetExitCodeProcess(self.0 .0, &mut code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(code as i32 as i64)
    }
}

fn image_of(h: HANDLE, format: PROCESS_NAME_FORMAT) -> io::Result<Vec<u16>> {
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` u16s.
    let ok = unsafe { QueryFullProcessImageNameW(h, format, buf.as_mut_ptr(), &mut len) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    buf.truncate(len as usize);
    Ok(buf)
}

fn native_image_of(h: HANDLE) -> io::Result<String> {
    image_of(h, PROCESS_NAME_NATIVE).map(|name| String::from_utf16_lossy(&name))
}

fn started_of(h: HANDLE) -> io::Result<u64> {
    let mut t = [FILETIME::default(); 4];
    let [c, e, k, u] = &mut t;
    // SAFETY: four valid FILETIME out-pointers.
    if unsafe { GetProcessTimes(h, c, e, k, u) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((u64::from(t[0].dwHighDateTime) << 32) | u64::from(t[0].dwLowDateTime))
}

/// When process `pid` started (a FILETIME), opened with query rights only: with its pid, what
/// tells it apart from a later process given the same pid (the hub's local services).
pub fn started_by_pid(pid: u32) -> io::Result<u64> {
    Process::open_to_check(pid)?.started()
}

/// The start time of a process the hub just started (see [`Process::started`]).
pub fn child_started(child: &Child) -> io::Result<u64> {
    started_of(child.as_raw_handle() as HANDLE)
}

/// The program path of a process the hub just started (see [`Process::native_image`]).
pub fn child_image(child: &Child) -> io::Result<String> {
    native_image_of(child.as_raw_handle() as HANDLE)
}

/// Now, as a FILETIME (100 ns since 1601).
pub fn filetime_now() -> u64 {
    let mut t = FILETIME::default();
    // SAFETY: a valid out-pointer.
    unsafe { GetSystemTimeAsFileTime(&mut t) };
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

/// When this PC last started, as a FILETIME.
pub fn booted() -> u64 {
    // SAFETY: plain call.
    let up_ms = unsafe { GetTickCount64() };
    filetime_now().saturating_sub(up_ms.saturating_mul(10_000))
}

/// Takes the named mutex `name` for the life of the process. `None` when another process holds
/// it: one supervisor per hub folder, so a second hub never starts or takes back modules.
pub fn claim(name: &str) -> io::Result<Option<Handle>> {
    let w = wide(name);
    // SAFETY: a valid wide string; the handle is checked.
    let h = check(unsafe { CreateMutexW(std::ptr::null(), 0, w.as_ptr()) })?;
    // SAFETY: read right after the call that set it.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Ok(None);
    }
    Ok(Some(h))
}

/// The image path of process `pid`.
pub fn image_of_pid(pid: u32) -> io::Result<PathBuf> {
    Process::open(pid)?.image()
}

/// The program path of process `pid`, opened with query rights only (it can't be ended).
pub fn image_of_pid_to_check(pid: u32) -> io::Result<PathBuf> {
    Process::open_to_check(pid)?.image()
}

/// Every process's parent, from one look at the process list: pid to parent pid. A parent pid is
/// only a hint (the parent may have ended and its pid been used again): whoever uses it also
/// checks the parent's start time.
pub fn parent_pids() -> io::Result<std::collections::HashMap<u32, u32>> {
    // SAFETY: a snapshot handle checked and owned below.
    let snap = check(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) })?;
    let mut e = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    let mut out = std::collections::HashMap::new();
    // SAFETY: `e` is sized; the snapshot is valid.
    let mut more = unsafe { Process32FirstW(snap.0, &mut e) } != 0;
    while more {
        out.insert(e.th32ProcessID, e.th32ParentProcessID);
        // SAFETY: as above.
        more = unsafe { Process32NextW(snap.0, &mut e) } != 0;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::io::Read;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::Foundation::{DUPLICATE_CLOSE_SOURCE, DUPLICATE_SAME_ACCESS};
    use windows_sys::Win32::System::Threading::CreateEventW;

    fn job(tag: &str) -> Job {
        let name = Job::name_for("test", tag, std::process::id() as u64);
        Job::create(&name, Caps::default()).unwrap()
    }

    fn mem(memory_mb: Option<u32>) -> Caps {
        Caps::for_module(
            Some(&ResourceLimits {
                memory_mb,
                cpu_percent: None,
            }),
            Caps::HUB_MAX,
        )
    }

    #[test]
    fn the_default_job_memory_stays_4_gib() {
        assert_eq!(Caps::HUB_MAX.memory, 4 << 30);
        assert_eq!(Caps::for_module(None, Caps::HUB_MAX), Caps::HUB_MAX);
        assert_eq!(mem(None), Caps::HUB_MAX);
        assert_eq!(
            MemoryAsk::of(None, Caps::HUB_MAX.memory),
            MemoryAsk::Default
        );
    }

    #[test]
    fn an_ask_of_6_gib_is_honoured_up_to_8() {
        assert_eq!(
            mem(Some(6144)),
            Caps {
                memory: 6 << 30,
                cpu_rate: 5000
            },
            "the CPU cap is unchanged"
        );
        assert_eq!(mem(Some(8192)).memory, Caps::MEMORY_ASK_MAX);
        assert_eq!(
            mem(Some(256)).memory,
            256 << 20,
            "a smaller ask still holds"
        );
    }

    #[test]
    fn an_ask_of_9_gib_is_refused_and_the_default_kept() {
        assert_eq!(
            MemoryAsk::of(Some(9216), Caps::HUB_MAX.memory),
            MemoryAsk::TooLarge(9216)
        );
        assert_eq!(mem(Some(9216)), Caps::HUB_MAX);
        assert_eq!(mem(Some(8193)), Caps::HUB_MAX);
        assert_eq!(mem(Some(1 << 20)), Caps::HUB_MAX);
        // CPU over the default is still clamped, not refused.
        assert_eq!(
            Caps::for_module(
                Some(&ResourceLimits {
                    memory_mb: Some(9216),
                    cpu_percent: Some(100)
                }),
                Caps::HUB_MAX
            ),
            Caps::HUB_MAX
        );
    }

    #[test]
    fn a_malformed_ask_falls_back_to_the_default() {
        for mb in [0, 1, 15] {
            assert_eq!(
                MemoryAsk::of(Some(mb), Caps::HUB_MAX.memory),
                MemoryAsk::Malformed(mb)
            );
            assert_eq!(mem(Some(mb)), Caps::HUB_MAX, "{mb} MiB");
        }
        assert_eq!(mem(Some(u32::MAX)), Caps::HUB_MAX);
    }

    #[test]
    fn a_job_holds_an_honoured_6_gib_ask() {
        let name = Job::name_for("test", "ask6", std::process::id() as u64);
        let caps = mem(Some(6144));
        let j = Job::create(&name, caps).unwrap();
        assert_eq!(j.caps().unwrap(), caps);
    }

    #[test]
    fn spawned_process_runs_in_the_job_and_reports_its_code() {
        let j = job("code");
        let mut cmd = Command::new("cmd");
        cmd.args(["/c", "exit 3"]);
        let mut child = j.spawn(cmd).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(3));
    }

    /// N5: a process that stays running after the hub asked Windows to end it is counted (a
    /// handle without the end right, as a refused child that could not be ended would be).
    #[test]
    fn a_failed_end_of_a_running_process_is_counted_and_one_that_works_is_not() {
        let mut child = long_ping().spawn().unwrap();
        let before = failed_kills();
        let weak = Process::open_to_check(child.id()).unwrap();
        weak.kill(1);
        assert!(weak.running(), "no end right: still running");
        assert_eq!(failed_kills(), before + 1);
        // A process that ends is not a failure, and neither is ending one already ended.
        let strong = Process::open_to_end(child.id()).unwrap();
        strong.kill(1);
        child.wait().unwrap();
        strong.kill(1);
        assert_eq!(failed_kills(), before + 1);
    }

    #[test]
    fn active_processes_counts_the_job_until_it_is_empty() {
        let j = job("active");
        assert_eq!(j.active_processes().unwrap(), 0);
        let mut cmd = long_ping();
        cmd.stdout(std::process::Stdio::piped());
        let mut child = j.spawn(cmd).unwrap();
        // Windows puts the console host of a console program in the job too, some time after
        // the program is resumed (#1921). Once the program has written a byte its console is
        // up, so what is in the job no longer changes.
        let mut said = [0u8; 1];
        child
            .stdout
            .as_mut()
            .unwrap()
            .read_exact(&mut said)
            .unwrap();
        let members = j.pids().unwrap();
        assert!(members.contains(&child.id()), "{members:?}");
        for &pid in members.iter().filter(|&&pid| pid != child.id()) {
            let image = image_of_pid(pid).unwrap();
            assert!(image.ends_with("conhost.exe"), "{image:?}");
        }
        assert_eq!(j.active_processes().unwrap() as usize, members.len());
        // Held before the end, so each one's own end can be waited for, not only the child's.
        let held: Vec<Process> = members
            .iter()
            .map(|&pid| Process::open(pid).unwrap())
            .collect();
        j.kill(1);
        child.wait().unwrap();
        for p in &held {
            p.wait().unwrap();
        }
        assert_eq!(j.active_processes().unwrap(), 0);
    }

    #[test]
    fn kill_ends_the_job_and_reopen_finds_it() {
        let j = job("kill");
        let mut cmd = Command::new("ping");
        cmd.args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null());
        let mut child = j.spawn(cmd).unwrap();
        let p = Process::open(child.id()).unwrap();
        assert!(p
            .image()
            .unwrap()
            .to_string_lossy()
            .to_lowercase()
            .ends_with("ping.exe"));
        let again = Job::open(&j.name).unwrap();
        again.kill(7);
        assert_eq!(p.wait().unwrap(), 7);
        assert_eq!(child.wait().unwrap().code(), Some(7));
    }

    fn long_ping() -> Command {
        let mut cmd = Command::new("ping");
        cmd.args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        cmd
    }

    #[test]
    fn a_job_keeps_its_name_while_a_process_of_it_runs() {
        let old = job("keep");
        let mut child = old.spawn(long_ping()).unwrap();
        let started = child_started(&child).unwrap();
        let name = old.name.clone();
        // The hub goes: the process still holds the job, so it is found again (#1516).
        drop(old);
        let again = Job::open(&name).unwrap();
        assert!(again.runs(child.id(), started));
        assert!(!again.runs(child.id(), started + 1), "another start time");
        assert!(!again.holds_this_process());
        // A name in use is never shared with a new instance.
        assert_eq!(
            Job::create(&name, Caps::default()).err().map(|e| e.kind()),
            Some(io::ErrorKind::AlreadyExists)
        );
        again.kill(6);
        assert_eq!(child.wait().unwrap().code(), Some(6));
        drop(again);
        assert!(Job::open(&name).is_err(), "an empty job kept its name");
    }

    /// #1588: a name something else holds, a job or another kind of object, doesn't keep a
    /// job from being made.
    #[test]
    fn a_taken_name_does_not_keep_a_job_from_being_made() {
        let held = job("taken");
        let pid = std::process::id() as u64;
        let made = |module: &str| {
            Job::create_free("test", module, pid, |n| Job::create(n, Caps::default()))
        };
        let other = made("taken").unwrap();
        assert_ne!(other.name, held.name);
        assert!(Job::is_name_for("test", "taken", &other.name));

        let name = wide(&Job::name_for("test", "taken-event", pid));
        // SAFETY: a valid wide string; the handle is checked and owned.
        let event = check(unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) }).unwrap();
        let other = made("taken-event").unwrap();
        assert!(Job::is_name_for("test", "taken-event", &other.name));
        drop(event);

        // With none to be had, the last refusal is what's said, after a few names.
        let tried = std::cell::RefCell::new(BTreeSet::new());
        let refused = Job::create_free("test", "taken", pid, |n| {
            tried.borrow_mut().insert(n.to_string());
            Err(io::ErrorKind::PermissionDenied.into())
        });
        assert_eq!(
            refused.err().map(|e| e.kind()),
            Some(io::ErrorKind::PermissionDenied)
        );
        assert_eq!(tried.into_inner().len(), 4);
    }

    /// #1588: a process that holds the handle it was given gets no second one, from this hub or
    /// the next; one that closed it gets another.
    #[test]
    fn a_process_is_given_one_handle_on_its_job() {
        let j = job("once");
        let mut child = j.spawn(long_ping()).unwrap();
        // The child's entry; Windows may start others in the job for it.
        let pid = child.id();
        let of = |j: &Job| j.handed().into_iter().find(|h| h.pid == pid);
        let given = of(&j).expect("not written down at its start");
        j.keep_members().unwrap();
        assert_eq!(of(&j), Some(given));
        // The next hub, told what was written.
        let again = Job::open(&j.name).unwrap();
        again.set_handed(&[given]);
        again.keep_members().unwrap();
        assert_eq!(of(&again), Some(given));

        let theirs = open(child.id(), PROCESS_DUP_HANDLE).unwrap();
        // SAFETY: closes, in the child, the handle just checked to be the one it was given.
        let ok = unsafe {
            DuplicateHandle(
                theirs.0,
                given.handle as usize as HANDLE,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
                0,
                DUPLICATE_CLOSE_SOURCE,
            )
        };
        assert_ne!(ok, 0, "{}", io::Error::last_os_error());
        assert!(!again.is_held_as(theirs.0, given.handle));
        again.keep_members().unwrap();
        let now = of(&again).unwrap();
        assert!(again.is_held_as(theirs.0, now.handle), "not given again");

        // A written value that is a handle on something else there isn't taken for this job's.
        let other = job("once-other");
        let wrong = Handed {
            handle: other.hand_to(theirs.0).unwrap() as u64,
            ..now
        };
        again.set_handed(&[wrong]);
        again.keep_members().unwrap();
        let now = of(&again).unwrap().handle;
        assert_ne!(now, wrong.handle);
        assert!(again.is_held_as(theirs.0, now));
        again.kill(1);
        child.wait().unwrap();
    }

    /// Whether `watch` is told within 20 s that the process `pid` started in a job.
    fn told_of(watch: &Watch, pid: u32) -> bool {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let Some(notice) = watch.next(left.as_millis() as u32) else {
                return false;
            };
            if notice.message == JOB_OBJECT_MSG_NEW_PROCESS && notice.pid == pid as usize {
                return true;
            }
        }
    }

    /// #1588: the next hub is told of a job's processes too: a job an earlier watch was set on
    /// takes a later one.
    #[test]
    fn a_job_watched_before_tells_a_later_watch_of_new_processes() {
        let j = job("watched");
        let mut children = Vec::new();
        let mut start = |job: &Job| {
            let child = job.spawn(long_ping()).unwrap();
            let pid = child.id();
            children.push(child);
            pid
        };
        let first = Watch::new().unwrap();
        first.add(&j).unwrap();
        assert!(told_of(&first, start(&j)));
        // The same watch once more, as for a job listed again.
        first.add(&j).unwrap();
        assert!(told_of(&first, start(&j)));
        // Another watch, while the earlier one is still open.
        let again = Job::open(&j.name).unwrap();
        let second = Watch::new().unwrap();
        second.add(&again).unwrap();
        assert!(told_of(&second, start(&again)), "the first is still open");
        // The earlier watches and handles gone, as after a hub restart.
        let name = j.name.clone();
        drop((first, second, j, again));
        let j = Job::open(&name).unwrap();
        let third = Watch::new().unwrap();
        third.add(&j).unwrap();
        assert!(told_of(&third, start(&j)), "the earlier ones are gone");
        j.kill(1);
        for mut child in children {
            child.wait().unwrap();
        }
    }

    /// A notice of a new process, as a job sends one.
    fn post(watch: &Watch) {
        let message = JOB_OBJECT_MSG_NEW_PROCESS;
        // SAFETY: an owned port; no overlapped structure goes with the notice.
        let ok = unsafe { PostQueuedCompletionStatus(watch.0 .0, message, 0, std::ptr::null()) };
        assert_ne!(ok, 0, "{}", io::Error::last_os_error());
    }

    /// #1588: however fast processes come and go, a watch answers once in the gathering time.
    #[test]
    fn notices_are_gathered_for_a_time_and_answered_once() {
        let watch = Watch::new().unwrap();
        let gather = Duration::from_millis(500);
        (0..500).for_each(|_| post(&watch));
        let began = Instant::now();
        assert!(watch.changed(gather));
        assert!(began.elapsed() >= gather / 2, "answered before its time");
        assert!(watch.next(0).is_none(), "not all taken together");
        // Notices that never stop are still answered.
        let done = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                let began = Instant::now();
                while !done.load(Ordering::Relaxed) && began.elapsed() < Duration::from_secs(30) {
                    post(&watch);
                    std::thread::sleep(Duration::from_millis(5));
                }
            });
            let began = Instant::now();
            let changed = watch.changed(gather);
            let took = began.elapsed();
            done.store(true, Ordering::Relaxed);
            assert!(changed);
            assert!(
                took < Duration::from_secs(15),
                "not answered while they went on"
            );
        });
        while watch.next(0).is_some() {}
        post(&watch);
        watch.quit();
        assert!(!watch.changed(Duration::from_secs(60)));
    }

    /// #1516: a name is a module's only with that user and id, and an instance number: an id
    /// that continues another's with `-` is not taken for it.
    #[test]
    fn a_job_name_is_bound_to_its_user_and_module() {
        let name = Job::name_for("u", "a.b", 7);
        assert!(Job::is_name_for("u", "a.b", &name));
        assert!(!Job::is_name_for("v", "a.b", &name));
        assert!(!Job::is_name_for("u", "a", &name));
        assert!(!Job::is_name_for(
            "u",
            "a.b",
            &Job::name_for("u", "a.b-1", 7)
        ));
        for other in [
            "",
            r"Local\hideout-job-u-a.b-",
            r"Local\hideout-job-u-a.b-x",
        ] {
            assert!(!Job::is_name_for("u", "a.b", other), "{other}");
        }
    }

    #[test]
    fn the_handle_a_process_gets_on_its_job_allows_nothing() {
        let j = job("nothing");
        let mut child = j.spawn(long_ping()).unwrap();
        let theirs = open(child.id(), PROCESS_DUP_HANDLE).unwrap();
        let handed = j.hand_to(theirs.0).unwrap();
        // Taken back with the rights it has there.
        let mut back: HANDLE = std::ptr::null_mut();
        // SAFETY: a process handle with the right to duplicate, and the handle just made in it.
        let ok = unsafe {
            DuplicateHandle(
                theirs.0,
                handed,
                GetCurrentProcess(),
                &mut back,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        assert_ne!(ok, 0, "{}", io::Error::last_os_error());
        let weak = Job::new(Handle(back), &j.name);
        assert!(weak.active_processes().is_err(), "it can ask about the job");
        assert!(weak.set_caps(Caps::default()).is_err(), "it can set caps");
        // A job that can't be asked is told apart from an empty one (#1588).
        assert_eq!(weak.keep_members(), None);
        // SAFETY: an owned handle; refused for want of the right to end the job.
        assert_eq!(unsafe { TerminateJobObject(weak.handle.0, 1) }, 0);
        // Not a count: the job may hold the program's console host as well (#1921).
        let p = Process::open(child.id()).unwrap();
        assert!(p.running() && j.holds(&p).unwrap(), "it was ended");
        j.kill(1);
        child.wait().unwrap();
    }

    /// The DACL and mandatory label of `j`, in SDDL.
    fn security(j: &Job) -> String {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Authorization::{
            ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SE_KERNEL_OBJECT,
        };
        use windows_sys::Win32::Security::{DACL_SECURITY_INFORMATION, LABEL_SECURITY_INFORMATION};
        let what = DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION;
        // SAFETY: an owned job handle; the descriptor and its text are read and freed once.
        unsafe {
            let mut sd = std::ptr::null_mut();
            let rc = GetSecurityInfo(
                j.handle.0,
                SE_KERNEL_OBJECT,
                what,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut sd,
            );
            assert_eq!(rc, 0);
            let (mut text, mut len): (*mut u16, u32) = (std::ptr::null_mut(), 0);
            let ok = ConvertSecurityDescriptorToStringSecurityDescriptorW(
                sd, 1, what, &mut text, &mut len,
            );
            assert_ne!(ok, 0, "{}", io::Error::last_os_error());
            let said = std::slice::from_raw_parts(text, len as usize);
            let said = String::from_utf16_lossy(said);
            LocalFree(text.cast());
            LocalFree(sd);
            said.trim_end_matches('\0').to_string()
        }
    }

    /// #1516: both kinds of job carry their own security: two allows, the user's and SYSTEM's,
    /// under a label nothing lower may read, write or execute through.
    #[test]
    fn a_job_has_its_own_security_descriptor() {
        let nested = format!("{}-nested", job("security").name);
        for j in [
            job("security-plain"),
            Job::create_nested(&nested, Caps::default()).unwrap(),
        ] {
            let said = security(&j);
            assert!(said.starts_with("D:P(A;;"), "{said}");
            assert_eq!(said.matches("(A;").count(), 2, "{said}");
            assert!(said.contains(";;;SY)"), "{said}");
            let elevated = hideout_acl::own_peer().unwrap().integrity >= 0x3000;
            let level = if elevated { "HI" } else { "ME" };
            let label = format!("(ML;;NWNRNX;;;{level})");
            assert!(said.ends_with(&label), "{said}");
        }
    }

    #[test]
    fn a_process_outlives_its_job_name_and_nests_into_a_fresh_job() {
        let old = job("nest-old");
        // Assigned only, so the process holds nothing on the job.
        let mut child = spawn(&mut long_ping()).unwrap();
        let p = Process::open(child.id()).unwrap();
        old.assign(&p).unwrap();
        let started = child_started(&child).unwrap();
        let name = old.name.clone();
        // The hub goes: its handle was the only one, so the name goes too (#986).
        drop(old);
        assert!(
            Job::open(&name).is_err(),
            "the job name outlived its last handle"
        );
        assert!(p.running());
        assert_eq!(p.started().unwrap(), started);
        let fresh = Job::create_nested(&format!("{name}-again"), Caps::default()).unwrap();
        fresh.assign(&p).unwrap();
        // What is written down for a job hands it to its processes too.
        assert_eq!(fresh.keep_members(), Some(vec![(child.id(), started)]));
        let name = fresh.name.clone();
        drop(fresh);
        let fresh = Job::open(&name).unwrap();
        fresh.kill(9);
        assert_eq!(p.wait().unwrap(), 9);
        assert!(!p.running());
        assert_eq!(child.wait().unwrap().code(), Some(9));
    }

    #[test]
    fn the_job_holds_its_ui_limits() {
        let j = job("ui");
        let got = j.ui_limits().unwrap();
        assert_eq!(got & UI_LIMITS, UI_LIMITS, "flags read back: {got:#x}");
        // The clipboard stays open: Copy diagnostics must work from a module.
        assert_eq!(got & (0x2 | 0x4), 0, "clipboard flags set: {got:#x}");
    }

    #[test]
    fn one_holder_per_lock_name() {
        let name = format!(r"Local\hideout-test-lock-{}", std::process::id());
        let first = claim(&name).unwrap();
        assert!(first.is_some());
        assert!(claim(&name).unwrap().is_none());
        drop(first);
        assert!(claim(&name).unwrap().is_some());
    }
}

/// A string or number under `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion`.
fn current_version(name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    };
    let key = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let value = wide(name);
    let mut buf = [0u16; 256];
    let mut size = std::mem::size_of_val(&buf) as u32;
    // SAFETY: the key and value names are NUL-terminated; the buffer and its size match.
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ | RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if rc != 0 {
        return None;
    }
    if name == "UBR" {
        return Some((buf[0] as u32 | (buf[1] as u32) << 16).to_string());
    }
    let n = (size as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..n]);
    Some(s.trim_end_matches('\0').to_string())
}

/// `Windows 11 Pro 25H2 (build 26300.1234)` for Copy diagnostics; `None` when the registry
/// can't be read. Windows 11 still names itself "Windows 10" in `ProductName`: from build
/// 22000 it reads 11.
pub fn windows_version() -> Option<String> {
    let build = current_version("CurrentBuildNumber")?;
    let mut product = current_version("ProductName").unwrap_or_else(|| "Windows".into());
    if build.parse::<u32>().is_ok_and(|b| b >= 22000) {
        product = product.replace("Windows 10", "Windows 11");
    }
    let mut out = product;
    if let Some(v) = current_version("DisplayVersion") {
        out.push(' ');
        out.push_str(&v);
    }
    match current_version("UBR") {
        Some(u) => out.push_str(&format!(" (build {build}.{u})")),
        None => out.push_str(&format!(" (build {build})")),
    }
    Some(out)
}

#[cfg(test)]
mod version_tests {
    #[test]
    fn the_windows_line_names_a_build() {
        let v = super::windows_version().expect("registry");
        assert!(v.starts_with("Windows") && v.contains("(build "), "{v}");
    }
}
