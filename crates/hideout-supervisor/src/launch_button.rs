// SPDX-License-Identifier: MIT
//! The start behind a `launch` button on an app's page (§4.11, v1.29): the registry's check of
//! the declared program with that file held open, then a start apart from the hub: no job the
//! hub is in, no inherited handle, none of the values the hub hands its modules. What starts
//! this way is not supervised: the hub neither stops nor restarts it.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use hideout_registry::launch_button::LaunchRefused;
use hideout_registry::Registry;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, HANDLE};
use windows_sys::Win32::System::JobObjects::IsProcessInJob;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetCurrentProcess, ResumeThread, CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW,
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION, STARTF_USESHOWWINDOW,
    STARTUPINFOW,
};

use crate::pin::Pin;
use crate::sandbox::{command_line, env_block_of};
use crate::win::{Handle, Process};

// The lines the app shows for a press that started nothing. At most 64 bytes, each saying what
// to do next.
const OFF: &str = "The app is off. Turn it on, then try again.";
const GONE: &str = "The app was removed. Add it again to use this.";
const WITHDRAWN: &str = "This version was withdrawn. Update the app, then try again.";
const NO_ENTRY: &str = "Update the app, then try again.";
const NEEDS_REVIEW: &str = "Review the app in Hideout's Apps page, then try again.";
const ONE_RUN: &str = "Hideout can't start this one. Start it yourself.";
const FILES_CHANGED: &str = "Its files changed. Update the app, then try again.";
const UNREADABLE: &str = "Its program couldn't be read. Try again.";
const MISSING: &str = "Its program is missing. Install the app again.";
const HELD: &str = "Windows won't let it run on its own. Start it yourself.";
const FAILED: &str = "It didn't start. Try again.";

/// The values the hub hands a module it supervises (§7.5): not for a program started apart.
const HANDED: [&str; 4] = [
    "HIDEOUT_PIPE",
    "HIDEOUT_TOKEN",
    "HIDEOUT_INSTANCE",
    "HIDEOUT_HUB_PID",
];

fn line(e: LaunchRefused) -> &'static str {
    match e {
        LaunchRefused::Gone => GONE,
        LaunchRefused::Off => OFF,
        LaunchRefused::Withdrawn => WITHDRAWN,
        LaunchRefused::NoEntry => NO_ENTRY,
        LaunchRefused::NeedsReview => NEEDS_REVIEW,
        LaunchRefused::OneRun => ONE_RUN,
        LaunchRefused::FilesChanged => FILES_CHANGED,
        LaunchRefused::Unreadable => UNREADABLE,
    }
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
    let d = reg
        .declared_launch(id, launch)
        .map_err(|e| refused(line(e)))?;
    if matches!(d.program.try_exists(), Ok(false)) {
        return Err(refused(MISSING));
    }
    let pin = Pin::open(&d.program).map_err(|e| {
        log::warn!("supervisor: {id}: {launch}: program not held: {e}");
        refused(UNREADABLE)
    })?;
    reg.check_launch_file(&d, &pin.path, &pin.sha256)
        .map_err(|e| refused(line(e)))?;
    let started = start(Path::new(&pin.path), &d.args);
    drop(pin);
    started.map_err(|e| {
        log::warn!("supervisor: {id}: {launch} not started: {e}");
        let apart = e.kind() == io::ErrorKind::PermissionDenied;
        refused(if apart { HELD } else { FAILED })
    })
}

/// The hub's environment without the values in [`HANDED`], sorted as a Unicode block must be.
fn apart_env(hub: impl IntoIterator<Item = (OsString, OsString)>) -> Vec<(String, String)> {
    let mut vars: Vec<(String, String)> = hub
        .into_iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .filter(|(k, _)| !HANDED.iter().any(|n| n.eq_ignore_ascii_case(k)))
        .collect();
    vars.sort_by_key(|(k, _)| k.to_uppercase());
    vars
}

/// Whether `process` is in any job. One that can't be asked counts as in one.
pub(crate) fn in_a_job(process: HANDLE) -> bool {
    let mut inside = 0;
    // SAFETY: a process handle with query rights (or the current process); null asks for any job.
    let asked = unsafe { IsProcessInJob(process, std::ptr::null_mut(), &mut inside) };
    asked == 0 || inside != 0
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
    let wide = |s: &std::ffi::OsStr| -> io::Result<Vec<u16>> {
        let mut w: Vec<u16> = s.encode_wide().collect();
        if w.contains(&0) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a NUL"));
        }
        w.push(0);
        Ok(w)
    };
    let app = wide(exe.as_os_str())?;
    let mut line = wide(command_line(exe, args).as_ref())?;
    let dir = exe
        .parent()
        .map(|d| wide(d.as_os_str()))
        .transpose()?
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no folder"))?;
    let env = env_block_of(&apart_env(std::env::vars_os()));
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
        let e = io::Error::last_os_error();
        return Err(if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
            io::Error::new(io::ErrorKind::PermissionDenied, e)
        } else {
            e
        });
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
            FILES_CHANGED,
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
        let hub = ["b", "Hideout_Token", "HIDEOUT_PIPE", "a"]
            .map(|k| (OsString::from(k), OsString::from("v")))
            .into_iter()
            .chain(HANDED.map(|k| (OsString::from(k), OsString::from("v"))));
        let names: Vec<String> = apart_env(hub).into_iter().map(|(k, _)| k).collect();
        assert_eq!(names, ["a", "b"]);
    }
}
