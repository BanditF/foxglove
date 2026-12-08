//! Runs the model server's command-line tool: hidden, below normal priority, with only the
//! Windows variables an ordinary program needs (never a key or a variable of Hideout's), ended
//! at its time limit. The wait is one wait on the process with that limit: no polling.
//!
//! It runs in the app's own job: only load and unload, never anything that outlives the app
//! (the shared server is never started from here).

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use super::Ran;

/// Runs `exe` with `args`, ended at `limit`.
pub fn run(exe: &Path, args: &[String], limit: Duration) -> Ran {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_clear();
    for name in hideout_acp::env::WINDOWS_VARS {
        if let Some(v) = std::env::var_os(name) {
            cmd.env(name, v);
        }
    }
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW and below normal; it stays in the app's job.
        cmd.creation_flags(imp::FLAGS);
    }
    imp::run(cmd, limit)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        WaitForSingleObject, BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW,
    };

    /// Hidden and below normal.
    pub(super) const FLAGS: u32 = CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS;

    pub(super) fn run(mut cmd: Command, limit: Duration) -> Ran {
        let Ok(mut child) = cmd.spawn() else {
            return Ran::NotStarted;
        };
        let ms = limit.as_millis().min(u32::MAX as u128 - 1) as u32;
        // SAFETY: the child's own process handle, valid while `child` lives.
        let ended = unsafe { WaitForSingleObject(child.as_raw_handle() as HANDLE, ms) };
        if ended == WAIT_OBJECT_0 {
            return match child.try_wait() {
                Ok(Some(s)) => Ran::Exited(s.code().unwrap_or(-1)),
                _ => Ran::Exited(-1),
            };
        }
        let _ = child.kill();
        let _ = child.wait();
        Ran::TimedOut
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    /// The route runs on Windows only.
    pub(super) fn run(_: Command, _: Duration) -> Ran {
        Ran::NotStarted
    }
}
