//! Whether a process is alive, and when it started (SD2): the pair that tells a leftover load's
//! old owner from another program that was given its process id later. Read-only: a process is
//! looked at, never ended and never signalled.

use super::Proc;

/// The state of process `pid` on this PC.
#[cfg(windows)]
pub fn state(pid: u32) -> Proc {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    /// Windows' "still running" exit code.
    const STILL_ACTIVE: u32 = 259;
    /// "The parameter is incorrect": what OpenProcess says of an id nothing has.
    const NO_SUCH_PROCESS: u32 = 87;
    if pid == 0 {
        return Proc::Unknown;
    }
    // SAFETY: plain Win32 calls on a handle opened here and closed before returning; the out
    // parameters are locals that live across the calls.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return if GetLastError() == NO_SUCH_PROCESS {
                Proc::Gone
            } else {
                // Access denied and the like: it exists, or can't be told.
                Proc::Unknown
            };
        }
        let mut code = 0u32;
        let alive = GetExitCodeProcess(h, &mut code) != 0;
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        let timed = GetProcessTimes(h, &mut created, &mut exited, &mut kernel, &mut user) != 0;
        CloseHandle(h);
        if !alive || !timed {
            return Proc::Unknown;
        }
        if code != STILL_ACTIVE {
            // A handle to a process that has ended: it is gone.
            return Proc::Gone;
        }
        let started = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
        Proc::Running { started }
    }
}

/// When this PC booted, in seconds since 1970 (G3a: a resident file of another boot is stale).
/// None when it can't be read.
#[cfg(windows)]
pub fn boot_secs() -> Option<u64> {
    // SAFETY: a plain call with no arguments.
    let up_ms = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    now.checked_sub(up_ms / 1000)
}

#[cfg(not(windows))]
pub fn boot_secs() -> Option<u64> {
    None
}

/// Elsewhere nothing is known: no leftover is ever taken over.
#[cfg(not(windows))]
pub fn state(_pid: u32) -> Proc {
    Proc::Unknown
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_running_with_a_start_time() {
        let a = state(std::process::id());
        assert!(
            matches!(a, Proc::Running { started } if started > 0),
            "{a:?}"
        );
        assert_eq!(
            a,
            state(std::process::id()),
            "the start time doesn't change"
        );
    }
}
