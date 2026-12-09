//! One Job Object per engine process (plan §2.3): kill on close, its own memory cap, no CPU
//! cap and no UI limits (so it nests inside the module's job, which keeps its own). The engine
//! starts suspended, with no console window and at below-normal priority, is put in the job,
//! then resumed: it and every child it starts are inside before its first instruction.
//! Dropping the [`EngineJob`] (or [`EngineJob::kill`]) ends every process in it.

use std::io;
use std::process::{Child, Command};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Sets CREATE_NO_WINDOW on a command (for the rare command this crate builds and never
/// starts through [`EngineJob::spawn`]).
pub fn no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

#[cfg(windows)]
pub use win::{priority_class, wait_exit, EngineJob};

/// `BELOW_NORMAL_PRIORITY_CLASS`, for tests that read a process's class back.
pub const BELOW_NORMAL: u32 = 0x4000;

#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows_sys::Win32::System::JobObjects::JobObjectBasicAccountingInformation;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOB_OBJECT_LIMIT_PRIORITY_CLASS,
    };
    use windows_sys::Win32::System::Threading::{
        GetPriorityClass, OpenThread, ResumeThread, WaitForSingleObject,
        BELOW_NORMAL_PRIORITY_CLASS, CREATE_SUSPENDED, THREAD_SUSPEND_RESUME,
    };

    struct Handle(HANDLE);
    // SAFETY: kernel handles may be used from any thread.
    unsafe impl Send for Handle {}
    unsafe impl Sync for Handle {}
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: owned, closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    fn check(h: HANDLE) -> io::Result<Handle> {
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            Ok(Handle(h))
        }
    }

    /// The job of one engine.
    pub struct EngineJob {
        handle: Handle,
    }

    impl EngineJob {
        /// An unnamed job that ends its processes when its last handle closes. `memory_mib` 0
        /// sets no memory cap of its own.
        pub fn create(memory_mib: u64) -> io::Result<EngineJob> {
            // SAFETY: no attributes, no name.
            let job = EngineJob {
                handle: check(unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) })?,
            };
            let mut ext = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            // No BREAKAWAY_OK: children stay in the job. The priority limit holds every process
            // in it (grandchildren too) at below normal, whatever they ask for.
            ext.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PRIORITY_CLASS;
            ext.BasicLimitInformation.PriorityClass = BELOW_NORMAL_PRIORITY_CLASS;
            if memory_mib > 0 {
                ext.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
                ext.JobMemoryLimit = (memory_mib as usize).saturating_mul(1 << 20);
            }
            // SAFETY: the struct and its size match the info class.
            let ok = unsafe {
                SetInformationJobObject(
                    job.handle.0,
                    JobObjectExtendedLimitInformation,
                    &ext as *const _ as *const _,
                    std::mem::size_of_val(&ext) as u32,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        /// The memory cap read back from Windows, in bytes (0 = none).
        pub fn memory_cap(&self) -> io::Result<u64> {
            let mut ext = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            // SAFETY: the struct and its size match the info class.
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
            Ok(
                if ext.BasicLimitInformation.LimitFlags & JOB_OBJECT_LIMIT_JOB_MEMORY != 0 {
                    ext.JobMemoryLimit as u64
                } else {
                    0
                },
            )
        }

        /// How many processes run in the job now.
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

        /// Starts `command` suspended, hidden, below normal priority; puts it in the job; lets
        /// it run.
        pub fn spawn(&self, mut command: Command) -> io::Result<Child> {
            command
                .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
            let mut child = command.spawn()?;
            // SAFETY: the child's process handle is valid while `child` lives.
            let ok = unsafe { AssignProcessToJobObject(self.handle.0, child.as_raw_handle() as _) };
            if ok == 0 {
                let e = io::Error::last_os_error();
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
            if let Err(e) = resume(child.id()) {
                self.kill();
                let _ = child.wait();
                return Err(e);
            }
            Ok(child)
        }

        /// After [`EngineJob::kill`]: waits up to `ms` for the job to hold no process (the
        /// kill ends each process on its own time, and a grandchild can still hold files when
        /// the engine itself is gone). A bounded look every 25 ms, only during a stop; true once
        /// none is left.
        pub fn empty_within(&self, ms: u32) -> bool {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(u64::from(ms));
            loop {
                match self.active_processes() {
                    Ok(0) => return true,
                    Ok(_) => {}
                    Err(e) => {
                        log::warn!("acp: an engine's job can't be read: {e}");
                        return false;
                    }
                }
                if std::time::Instant::now() >= end {
                    return false;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }

        /// Ends every process in the job.
        pub fn kill(&self) {
            // SAFETY: an owned job handle.
            if unsafe { TerminateJobObject(self.handle.0, 1) } == 0 {
                log::warn!(
                    "acp: ending an engine's job failed: {}",
                    io::Error::last_os_error()
                );
            }
        }
    }

    /// Waits up to `ms` for `child` to end; true when it has.
    pub fn wait_exit(child: &Child, ms: u32) -> bool {
        // SAFETY: the child's process handle is valid while `child` lives.
        unsafe { WaitForSingleObject(child.as_raw_handle() as _, ms) == WAIT_OBJECT_0 }
    }

    /// The child's priority class (`BELOW_NORMAL_PRIORITY_CLASS` inside an engine job).
    pub fn priority_class(child: &Child) -> u32 {
        // SAFETY: the child's process handle is valid while `child` lives.
        unsafe { GetPriorityClass(child.as_raw_handle() as _) }
    }

    /// Resumes the threads of a process started suspended (only its first thread exists).
    fn resume(pid: u32) -> io::Result<()> {
        // SAFETY: a snapshot handle, checked and owned.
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
                // SAFETY: a thread handle, checked and closed by `Handle`.
                if let Ok(t) =
                    check(unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, te.th32ThreadID) })
                {
                    // SAFETY: a valid thread handle with THREAD_SUSPEND_RESUME.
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
}
