// SPDX-License-Identifier: MIT
//! The starts of a `[[launch]]` entry (§4.11): the registry's check of the declared program
//! with that file held open ([`hold_declared`]), then one of two ways to run it, neither with
//! any of the values the hub hands its modules.
//!
//! - Apart from the hub ([`spawn_apart`], a `launch` button): no job the hub is in, no
//!   inherited handle. The hub neither stops nor restarts what starts this way.
//! - Kept by the hub ([`spawn_hosted`], a `hosted` entry, v1.37): in a job of its own that ends
//!   with the hub, inheriting nothing but the pipe its output goes to.

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::time::{Duration, Instant};

use hideout_registry::launch_button::{DeclaredLaunch, LaunchRefused};
use hideout_registry::Registry;
use windows_sys::Win32::Foundation::{
    SetHandleInformation, ERROR_ACCESS_DENIED, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
    JobObjectAssociateCompletionPortInformation, JobObjectBasicAccountingInformation,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject, JOBOBJECT_ASSOCIATE_COMPLETION_PORT,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess,
    InitializeProcThreadAttributeList, ResumeThread, UpdateProcThreadAttribute,
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
    EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESHOWWINDOW, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    STARTUPINFOW,
};
use windows_sys::Win32::System::IO::{CreateIoCompletionPort, GetQueuedCompletionStatus};

use crate::pin::Pin;
use crate::sandbox::{anonymous_pipe, command_line, env_block_of};
use crate::win::{Handle, Process, SPAWN};

// The lines the app shows for a press that started nothing. At most 64 bytes, each saying what
// to do next.
pub(crate) const OFF: &str = "The app is off. Turn it on, then try again.";
pub(crate) const GONE: &str = "The app was removed. Add it again to use this.";
pub(crate) const WITHDRAWN: &str = "This version was withdrawn. Update the app, then try again.";
pub(crate) const NO_ENTRY: &str = "Update the app, then try again.";
const NEEDS_REVIEW: &str = "Review the app in Hideout's Apps page, then try again.";
const ONE_RUN: &str = "Hideout can't start this one. Start it yourself.";
const UNREADABLE: &str = "Its program couldn't be read. Try again.";
const MISSING: &str = "Its program is missing. Install the app again.";
pub(crate) const HELD: &str = "Windows won't let it run on its own. Start it yourself.";
pub(crate) const FAILED: &str = "It didn't start. Try again.";

/// The values the hub hands a module it supervises (§7.5): not for a program started apart.
#[cfg(test)]
const HANDED: [&str; 4] = [
    "HIDEOUT_PIPE",
    "HIDEOUT_TOKEN",
    "HIDEOUT_INSTANCE",
    "HIDEOUT_HUB_PID",
];

/// No variable whose name starts with this reaches a program a `[[launch]]` entry starts: not
/// the values in [`HANDED`], and not the hub's own switches and folders either.
const HUB_PREFIX: &str = "HIDEOUT_";

fn line(e: LaunchRefused) -> &'static str {
    match e {
        LaunchRefused::Gone => GONE,
        LaunchRefused::Off => OFF,
        LaunchRefused::Withdrawn => WITHDRAWN,
        LaunchRefused::NoEntry => NO_ENTRY,
        LaunchRefused::NeedsReview => NEEDS_REVIEW,
        LaunchRefused::OneRun | LaunchRefused::NotAdded => ONE_RUN,
        LaunchRefused::Unreadable => UNREADABLE,
    }
}

/// Why a checked entry is not held for a start.
#[derive(Debug)]
pub(crate) enum NotHeld {
    /// One of the lines above.
    Refused(&'static str),
    /// The file is a newer build than the one the running app was started from.
    NewBuild,
}

/// The check every start of the entry `launch` of the app `id` passes, as `reg` has the app
/// now: the registry allows the entry, and its program, opened so that it can't change, is the
/// file the user allowed. The caller starts it while it holds the [`Pin`]. `running`: the hash
/// the app's running copy was started from, for a start that must not run ahead of it.
pub(crate) fn hold_declared(
    reg: &Registry,
    id: &str,
    launch: &str,
    running: Option<&str>,
) -> Result<(DeclaredLaunch, Pin), NotHeld> {
    let refused = |e| NotHeld::Refused(line(e));
    let d = reg.declared_launch(id, launch).map_err(refused)?;
    if matches!(d.program.try_exists(), Ok(false)) {
        return Err(NotHeld::Refused(MISSING));
    }
    let pin = Pin::open(&d.program).map_err(|e| {
        log::warn!("supervisor: {id}: {launch}: program not held: {e}");
        NotHeld::Refused(UNREADABLE)
    })?;
    reg.check_launch_file(&d, &pin.path, &pin.sha256)
        .map_err(refused)?;
    // Only a dev folder's app gets this far with other bytes than its running copy's.
    if running.is_some_and(|sha| !sha.eq_ignore_ascii_case(&pin.sha256)) {
        return Err(NotHeld::NewBuild);
    }
    Ok((d, pin))
}

/// Checks the entry `launch` of the app `id` in the hub folder `home` and, when it passes, hands
/// `start` the checked program and the entry's arguments, with the file held until `start`
/// returns. `off`: the user turned the app off (saved or not yet). `Err` is the line the app
/// shows.
pub fn start_declared(
    home: &Path,
    id: &str,
    launch: &str,
    off: bool,
    start: &dyn Fn(&Path, &[String]) -> io::Result<()>,
) -> Result<(), String> {
    let refused = |line: &str| {
        log::info!("supervisor: {id}: {launch} not started: {line}");
        line.to_string()
    };
    if off {
        return Err(refused(OFF));
    }
    let reg = Registry::open_from_env(home).map_err(|e| {
        log::warn!("supervisor: {id}: app list not read: {e}");
        refused(FAILED)
    })?;
    let (d, pin) = hold_declared(&reg, id, launch, None).map_err(|e| match e {
        NotHeld::Refused(l) => refused(l),
        NotHeld::NewBuild => refused(crate::words::HOST_NEW_BUILD_SHORT),
    })?;
    let started = start(Path::new(&pin.path), &d.args);
    drop(pin);
    started.map_err(|e| {
        log::warn!("supervisor: {id}: {launch} not started: {e}");
        let apart = e.kind() == io::ErrorKind::PermissionDenied;
        refused(if apart { HELD } else { FAILED })
    })
}

/// The hub's environment without any `HIDEOUT_` value ([`HUB_PREFIX`], [`HANDED`] among them),
/// sorted as a Unicode block must be.
fn apart_env(hub: impl IntoIterator<Item = (OsString, OsString)>) -> Vec<(String, String)> {
    let mut vars: Vec<(String, String)> = hub
        .into_iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .filter(|(k, _)| {
            !k.get(..HUB_PREFIX.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(HUB_PREFIX))
        })
        .collect();
    vars.sort_by_key(|(k, _)| k.to_uppercase());
    vars
}

/// The environment a `[[launch]]` entry starts with: the hub's, through [`apart_env`].
fn start_env() -> Vec<(String, String)> {
    apart_env(std::env::vars_os())
}

/// `s` as a NUL-ended wide string; one with a NUL inside is refused.
fn wide_z(s: &std::ffi::OsStr) -> io::Result<Vec<u16>> {
    let mut w: Vec<u16> = s.encode_wide().collect();
    if w.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a NUL"));
    }
    w.push(0);
    Ok(w)
}

fn start_failed() -> io::Error {
    let e = io::Error::last_os_error();
    if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
        io::Error::new(io::ErrorKind::PermissionDenied, e)
    } else {
        e
    }
}

/// Whether `process` is in any job. One that can't be asked counts as in one.
pub(crate) fn in_a_job(process: HANDLE) -> bool {
    let mut inside = 0;
    // SAFETY: a process handle with query rights (or the current process); null asks for any job.
    let asked = unsafe { IsProcessInJob(process, std::ptr::null_mut(), &mut inside) };
    asked == 0 || inside != 0
}

/// [`spawn_apart`] that lets the new process run only once it is in no job at all (the hub's
/// local services, contract §8.13).
pub fn spawn_out_of_jobs(exe: &Path, args: &[String]) -> io::Result<Process> {
    spawn_apart(exe, args, &in_a_job)
}

/// Starts `exe` apart from this process: out of its job, no inherited handle, no window, the
/// folder of `exe` as its working folder, and [`apart_env`] as its environment. It is made
/// suspended and runs only if `held` (asked of the new process) says nothing still holds it;
/// otherwise it is ended and the error is `PermissionDenied`.
pub fn spawn_apart(
    exe: &Path,
    args: &[String],
    held: &dyn Fn(HANDLE) -> bool,
) -> io::Result<Process> {
    let app = wide_z(exe.as_os_str())?;
    let mut line = wide_z(command_line(exe, args).as_ref())?;
    let dir = exe
        .parent()
        .map(|d| wide_z(d.as_os_str()))
        .transpose()?
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no folder"))?;
    let env = env_block_of(&start_env());
    let mut flags = CREATE_NO_WINDOW | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT;
    // SAFETY: the current process.
    if in_a_job(unsafe { GetCurrentProcess() }) {
        flags |= CREATE_BREAKAWAY_FROM_JOB;
    }
    // SAFETY: plain data; zero is a valid value of both.
    let (mut si, mut pi): (STARTUPINFOW, PROCESS_INFORMATION) =
        unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    // A window the program makes for itself starts hidden (SW_HIDE is 0).
    si.dwFlags = STARTF_USESHOWWINDOW;
    si.wShowWindow = 0;
    // SAFETY: NUL-ended strings and a double-NUL-ended block that outlive the call; no handle
    // is inherited.
    let made = unsafe {
        CreateProcessW(
            app.as_ptr(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            flags,
            env.as_ptr().cast(),
            dir.as_ptr(),
            &si,
            &mut pi,
        )
    };
    if made == 0 {
        return Err(start_failed());
    }
    let process = Process::from_raw(pi.hProcess);
    let thread = Handle(pi.hThread);
    if held(pi.hProcess) {
        process.kill(1);
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "it would stay in a job",
        ));
    }
    // SAFETY: the new process's first thread, still suspended.
    if unsafe { ResumeThread(thread.0) } == u32::MAX {
        let e = io::Error::last_os_error();
        process.kill(1);
        return Err(e);
    }
    Ok(process)
}

/// A program the hub keeps: its first process, and the job that holds it and everything it
/// starts. The job ends them all when its last handle closes, so also when the hub ends,
/// however it ends.
pub(crate) struct HostedChild {
    process: Process,
    job: Handle,
    /// Told when the job runs out of processes.
    port: Handle,
}

impl HostedChild {
    pub(crate) fn pid(&self) -> u32 {
        self.process.pid()
    }

    /// Blocks until the first process ends; its exit code.
    pub(crate) fn wait(&self) -> io::Result<u32> {
        self.process.wait().map(|code| code as u32)
    }

    /// Ends every process in the job.
    pub(crate) fn kill(&self) {
        // SAFETY: an owned job handle.
        if unsafe { TerminateJobObject(self.job.0, 1) } == 0 {
            let e = io::Error::last_os_error();
            log::warn!("supervisor: ending a program's job failed: {e}");
        }
    }

    /// Whether `process` is in the job.
    pub(crate) fn holds(&self, process: HANDLE) -> io::Result<bool> {
        let mut inside = 0;
        // SAFETY: an owned job handle and a process handle the caller holds.
        if unsafe { IsProcessInJob(process, self.job.0, &mut inside) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(inside != 0)
    }

    /// How many processes run in the job; `None` when Windows won't say.
    pub(crate) fn active(&self) -> Option<u32> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: the struct and its size match the info class; an owned job handle.
        let ok = unsafe {
            QueryInformationJobObject(
                self.job.0,
                JobObjectBasicAccountingInformation,
                &mut info as *mut _ as *mut _,
                std::mem::size_of_val(&info) as u32,
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(info.ActiveProcesses)
    }

    /// Waits, on the job's notices, at most `within` for it to run no process; whether it
    /// does. One caller at a time.
    pub(crate) fn wait_empty(&self, within: Duration) -> bool {
        let until = Instant::now() + within;
        loop {
            if self.active() == Some(0) {
                return true;
            }
            let left = until.saturating_duration_since(Instant::now());
            let (mut message, mut key) = (0u32, 0usize);
            let mut about = std::ptr::null_mut();
            let ms = u32::try_from(left.as_millis()).unwrap_or(u32::MAX - 1);
            // SAFETY: an owned port; the out-pointers are valid.
            let got = unsafe {
                GetQueuedCompletionStatus(self.port.0, &mut message, &mut key, &mut about, ms)
            };
            if got == 0 || left.is_zero() {
                return self.active() == Some(0);
            }
        }
    }
}

/// A [`HostedChild`] that has not run an instruction yet. Dropped, it is ended with its job.
pub(crate) struct Waiting {
    child: HostedChild,
    thread: Handle,
    /// What the program writes, to its output and its error output alike.
    output: File,
}

impl Waiting {
    /// Lets it run.
    pub(crate) fn run(self) -> io::Result<(HostedChild, File)> {
        // SAFETY: the new process's first thread, still suspended.
        if unsafe { ResumeThread(self.thread.0) } == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        Ok((self.child, self.output))
    }
}

fn owned(h: HANDLE) -> io::Result<Handle> {
    if h.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(Handle(h))
}

/// A job of its own, without a name, that ends its processes when closed and lets none out,
/// and the port it tells of them.
fn kept_job() -> io::Result<(Handle, Handle)> {
    // SAFETY: no attributes (so the handle is not inheritable) and no name.
    let job = owned(unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) })?;
    // SAFETY: a new port, bound to no file.
    let port =
        owned(unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1) })?;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    // No breakaway flag: children stay in the job.
    limits.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    let to = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
        CompletionKey: std::ptr::null_mut(),
        CompletionPort: port.0,
    };
    // SAFETY: each struct and its size match the info class; an owned job handle.
    let ok = unsafe {
        SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            &limits as *const _ as *const _,
            std::mem::size_of_val(&limits) as u32,
        ) != 0
            && SetInformationJobObject(
                job.0,
                JobObjectAssociateCompletionPortInformation,
                &to as *const _ as *const _,
                std::mem::size_of_val(&to) as u32,
            ) != 0
    };
    if !ok {
        return Err(io::Error::last_os_error());
    }
    Ok((job, port))
}

/// Starts `exe` for the hub to keep: suspended, in a new job ([`kept_job`]), with no window,
/// `dir` as its working folder, [`start_env`] as its environment, the read end of a pipe with
/// nothing in it as its input, and the write end of one new pipe as its output and error
/// output. Those two pipe ends are the only handles it inherits.
pub(crate) fn spawn_hosted(exe: &Path, args: &[String], dir: &Path) -> io::Result<Waiting> {
    let app = wide_z(exe.as_os_str())?;
    let mut line = wide_z(command_line(exe, args).as_ref())?;
    let dir = wide_z(dir.as_os_str())?;
    let env = env_block_of(&start_env());
    let (job, port) = kept_job()?;
    // Held until our copy of the write end is closed: no other start of the hub's inherits it.
    let _spawning = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
    let (output, input) = anonymous_pipe()?;
    // Its input: a pipe nobody writes to, so a read of it ends at once. Without one, a program
    // given a console would read the hidden console's input, which never comes.
    let (nothing, unwritten) = anonymous_pipe()?;
    drop(unwritten);
    let inherit: [HANDLE; 2] = [
        input.as_raw_handle() as HANDLE,
        nothing.as_raw_handle() as HANDLE,
    ];
    for h in inherit {
        // SAFETY: an open handle owned by `input` or `nothing`.
        if unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    // SAFETY: the attribute list lives in `buf` until it is deleted below; `inherit`, the
    // strings and the double-NUL-ended block outlive CreateProcessW.
    let (made, pi) = unsafe {
        let mut size = 0usize;
        InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size);
        let mut buf = vec![0u64; size.div_ceil(8)];
        let attrs = buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        if InitializeProcThreadAttributeList(attrs, 1, 0, &mut size) == 0 {
            return Err(io::Error::last_os_error());
        }
        if UpdateProcThreadAttribute(
            attrs,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            inherit.as_ptr() as *const _,
            std::mem::size_of_val(&inherit),
            std::ptr::null_mut(),
            std::ptr::null(),
        ) == 0
        {
            let e = io::Error::last_os_error();
            DeleteProcThreadAttributeList(attrs);
            return Err(e);
        }
        let mut si: STARTUPINFOEXW = std::mem::zeroed();
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        // A window the program makes for itself starts hidden (SW_HIDE is 0).
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW;
        si.StartupInfo.wShowWindow = 0;
        si.StartupInfo.hStdOutput = inherit[0];
        si.StartupInfo.hStdError = inherit[0];
        si.StartupInfo.hStdInput = inherit[1];
        si.lpAttributeList = attrs;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let made = CreateProcessW(
            app.as_ptr(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT
                | CREATE_SUSPENDED
                | CREATE_NO_WINDOW
                | CREATE_UNICODE_ENVIRONMENT,
            env.as_ptr().cast(),
            dir.as_ptr(),
            &si.StartupInfo,
            &mut pi,
        );
        let made = if made == 0 {
            Err(start_failed())
        } else {
            Ok(())
        };
        DeleteProcThreadAttributeList(attrs);
        (made, pi)
    };
    drop(input);
    drop(nothing);
    made?;
    let process = Process::from_raw(pi.hProcess);
    let thread = Handle(pi.hThread);
    // Into the job before its first instruction.
    // SAFETY: an owned job handle and the new process's handle.
    if unsafe { AssignProcessToJobObject(job.0, pi.hProcess) } == 0 {
        let e = io::Error::last_os_error();
        process.kill(1);
        return Err(e);
    }
    Ok(Waiting {
        child: HostedChild { process, job, port },
        thread,
        output,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusal_copy_is_short_and_says_what_to_do() {
        for l in [
            OFF,
            GONE,
            WITHDRAWN,
            NO_ENTRY,
            NEEDS_REVIEW,
            ONE_RUN,
            UNREADABLE,
            MISSING,
            HELD,
            FAILED,
        ] {
            assert!(l.len() <= 64, "{l}: {}", l.len());
            let low = l.to_lowercase();
            for word in ["module", "hash", "grant", "foxglove", "arete", "vulpes"] {
                assert!(!low.contains(word), "{l}: {word}");
            }
            assert!(
                ["try again", "yourself", "install", "add it again"]
                    .iter()
                    .any(|next| low.contains(next)),
                "{l}"
            );
        }
    }

    #[test]
    fn the_handed_values_stay_with_the_hub() {
        let hub = [
            "b",
            "Hideout_Token",
            "HIDEOUT_PIPE",
            "a",
            "HIDEOUT_CONFIG_DIR",
            "HIDEOUT",
        ]
        .map(|k| (OsString::from(k), OsString::from("v")))
        .into_iter()
        .chain(HANDED.map(|k| (OsString::from(k), OsString::from("v"))));
        let names: Vec<String> = apart_env(hub).into_iter().map(|(k, _)| k).collect();
        assert_eq!(names, ["a", "b", "HIDEOUT"]);
    }
}
