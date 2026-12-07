// SPDX-License-Identifier: MIT
//! The start behind a `launch` button (§4.11): only the checked program starts, and what starts
//! is apart from this process. Real windowless processes (a copy of `ping.exe`, never run here,
//! and the crate's own probe, ended by its handle).
#![cfg(windows)]

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use hideout_registry::keyboard::canonical_path;
use hideout_registry::launch_button::LaunchRefused;
use hideout_registry::Registry;
use hideout_supervisor::launch_button::{spawn_apart, start_declared};
use windows_sys::Win32::Foundation::{
    GetLastError, SetHandleInformation, ERROR_BROKEN_PIPE, HANDLE, HANDLE_FLAG_INHERIT,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
};
use windows_sys::Win32::System::Pipes::PeekNamedPipe;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

const NOW: &str = "2026-11-18T10:00:00Z";
const ID: &str = "example.an-app";
const OFF: &str = "The app is off. Turn it on, then try again.";

fn base(tag: &str) -> PathBuf {
    let b = crate::scratch::temp_dir().join(format!("hideout-button-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&b);
    std::fs::create_dir_all(&b).unwrap();
    b
}

/// An adopted app whose `run[0]` is a copy of `ping.exe` under `base`, with a `web-ui` entry.
/// `allow`: the user's Allow is given. Returns the hub folder and the program.
fn app(base: &Path, allow: bool) -> (PathBuf, PathBuf) {
    let windir = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let exe = base.join("install").join("app.exe");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::copy(Path::new(&windir).join("System32").join("PING.EXE"), &exe).unwrap();
    let folder = base.join("manifest");
    std::fs::create_dir_all(&folder).unwrap();
    let run = exe.display().to_string().replace('\\', "/");
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"An app\"\nversion = \"0.1.0\"\nkind = \"adopted\"\n\
             family = \"third-party\"\nhub = \"1.6\"\nrun = ['{run}', '-n', '60', '127.0.0.1']\n\
             api = {{ foxglove = \"1.0\" }}\npermissions = [\"hub.notify\"]\n\
             [[launch]]\nid = \"web-ui\"\nrun = ['{run}', '--web']\n"
        ),
    )
    .unwrap();
    let home = base.join("home");
    let mut reg = Registry::open(&home, false).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    if allow {
        let list = reg.permission_list(ID).unwrap();
        let all: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
        reg.approve_listed(ID, list.code(), &all, &[], NOW, "dialog", false)
            .unwrap();
    }
    reg.set_enabled(ID, true).unwrap();
    (home, exe)
}

/// What [`start_declared`] answers, and what it asked to start.
fn press(home: &Path, launch: &str, off: bool) -> (Result<(), String>, Vec<(PathBuf, String)>) {
    let asked = Mutex::new(Vec::new());
    let answer = start_declared(home, ID, launch, off, &|exe, args| {
        asked
            .lock()
            .unwrap()
            .push((exe.to_path_buf(), args.join(" ")));
        Ok(())
    });
    (answer, asked.into_inner().unwrap())
}

#[test]
fn only_the_allowed_program_starts_with_the_declared_arguments() {
    let b = base("allowed");
    let (home, exe) = app(&b, true);
    let (answer, asked) = press(&home, "web-ui", false);
    assert_eq!(answer, Ok(()));
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].1, "--web");
    assert!(asked[0].0.ends_with("app.exe"), "{:?}", asked[0].0);
    // An entry the app doesn't declare, and an app that is off.
    for (launch, off) in [("other", false), ("web-ui", true)] {
        let (answer, asked) = press(&home, launch, off);
        assert!(answer.is_err() && asked.is_empty(), "{launch} {off}");
    }
    // Turned off and saved.
    Registry::open(&home, false)
        .unwrap()
        .set_enabled(ID, false)
        .unwrap();
    let (answer, asked) = press(&home, "web-ui", false);
    assert_eq!(answer, Err(OFF.to_string()));
    assert!(asked.is_empty());
    Registry::open(&home, false)
        .unwrap()
        .set_enabled(ID, true)
        .unwrap();
    // The check of the held file stands on its own: the allowed path with other bytes than the
    // allowed ones is refused.
    let reg = Registry::open(&home, false).unwrap();
    let d = reg.declared_launch(ID, "web-ui").unwrap();
    let path = canonical_path(&exe).unwrap();
    assert_eq!(
        reg.check_launch_file(&d, &path, &"0".repeat(64)),
        Err(LaunchRefused::NeedsReview)
    );
    // Other bytes in the allowed file.
    let mut bytes = std::fs::read(&exe).unwrap();
    bytes.extend_from_slice(b"changed since the Allow");
    std::fs::write(&exe, bytes).unwrap();
    let (answer, asked) = press(&home, "web-ui", false);
    assert!(answer.is_err() && asked.is_empty());
    // The program is gone.
    std::fs::remove_file(&exe).unwrap();
    let (answer, asked) = press(&home, "web-ui", false);
    assert!(answer.is_err() && asked.is_empty());
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn an_app_the_user_has_not_allowed_starts_nothing() {
    let b = base("unallowed");
    let (home, _) = app(&b, false);
    let (answer, asked) = press(&home, "web-ui", false);
    assert!(answer.is_err() && asked.is_empty(), "{answer:?}");
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn an_app_that_was_not_added_starts_nothing() {
    // A sideloaded app (developer mode) that is installed, on and unchanged, whatever its
    // manifest says about a launch.
    std::env::set_var("HIDEOUT_DEV_UNSIGNED", "1");
    let b = base("sideload");
    let windir = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let folder = b.join("src");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::copy(
        Path::new(&windir).join("System32").join("PING.EXE"),
        folder.join("app.exe"),
    )
    .unwrap();
    let manifest = [
        format!("id = \"{ID}\""),
        "name = \"An app\"".to_string(),
        "version = \"0.1.0\"".to_string(),
        "kind = \"service\"".to_string(),
        "family = \"third-party\"".to_string(),
        "hub = \"1.0\"".to_string(),
        "visibility = \"private\"".to_string(),
        "run = [\"app.exe\", \"-n\", \"60\", \"127.0.0.1\"]".to_string(),
    ]
    .join("\n");
    std::fs::write(folder.join("module.toml"), manifest).unwrap();
    let home = b.join("home");
    let mut reg = Registry::open(&home, true).unwrap();
    reg.install(&folder, NOW, &|_, _| Ok(())).unwrap();
    reg.set_enabled(ID, true).unwrap();
    let (answer, asked) = press(&home, "web-ui", false);
    assert_eq!(
        answer,
        Err("Hideout can't start this one. Start it yourself.".to_string())
    );
    assert!(asked.is_empty());
    let _ = std::fs::remove_dir_all(&b);
}

/// This process in a job of its own that lets a child leave it, once. Returns the job.
fn own_job() -> HANDLE {
    // SAFETY: an unnamed job, kept for the life of this test process; the limit struct is
    // sized as asked.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        assert!(!job.is_null());
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        assert_ne!(
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&limits) as u32,
            ),
            0
        );
        assert_ne!(AssignProcessToJobObject(job, GetCurrentProcess()), 0);
        job
    }
}

#[test]
fn a_started_program_is_out_of_the_job_with_no_handle_and_no_handed_value() {
    let b = base("apart");
    let probe = Path::new(env!("CARGO_BIN_EXE_hideout-ac-probe"));
    let report = b.join("report.txt");
    let args = vec!["--report".to_string(), report.display().to_string()];
    let job = own_job();
    // Only this test in this binary reads or sets these.
    for name in ["HIDEOUT_TOKEN", "HIDEOUT_PIPE", "HIDEOUT_REPORT_KEPT"] {
        std::env::set_var(name, "test-value");
    }
    // A pipe whose write end could be inherited.
    let (reader, writer) = std::io::pipe().unwrap();
    // SAFETY: a handle this test owns.
    let inheritable = unsafe {
        SetHandleInformation(
            writer.as_raw_handle() as HANDLE,
            HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
        )
    };
    assert_ne!(inheritable, 0);

    // Something still holds it: it is ended, and said so.
    let refused = spawn_apart(probe, &args, &|_| true).err().unwrap();
    assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied);

    let child = spawn_apart(probe, &args, &|p| {
        let mut inside = 0;
        // SAFETY: the new process and this test's job.
        let asked = unsafe { IsProcessInJob(p, job, &mut inside) };
        asked == 0 || inside != 0
    })
    .expect("started out of this test's job");
    drop(writer);
    // With no copy of the write end in the child, the pipe is now broken.
    // SAFETY: the read end this test owns; nothing is read.
    let (peeked, error) = unsafe {
        let ok = PeekNamedPipe(
            reader.as_raw_handle() as HANDLE,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        (ok, GetLastError())
    };
    let until = Instant::now() + Duration::from_secs(30);
    while !report.exists() && Instant::now() < until && child.running() {
        std::thread::sleep(Duration::from_millis(20));
    }
    let said = std::fs::read_to_string(&report);
    child.kill(0);
    let _ = child.wait();
    assert_eq!((peeked, error), (0, ERROR_BROKEN_PIPE), "inherited");
    let said = said.expect("the probe reported");
    let names: Vec<&str> = said.lines().collect();
    // No `HIDEOUT_` value at all: the handed ones nor any other.
    assert!(names.contains(&"done"), "{names:?}");
    assert!(
        !names.iter().any(|n| n.starts_with("HIDEOUT_")),
        "{names:?}"
    );
    let _ = std::fs::remove_dir_all(&b);
}
