// SPDX-License-Identifier: MIT
//! AppContainer isolation for modules (contract §7.7, #983), end to end and window-free: a lab
//! hub with `[supervisor] appcontainer = true` starts a real module (`hideout-ac-probe`, which
//! connects with the SDK's `connect_env`) and the test checks that
//! - it says `module.ready` on the router pipe (the pipe admits its container),
//! - its token says `TokenIsAppContainer`, with the capability its manifest's `device.hid:`
//!   permission maps to,
//! - it can't read a file of the user's outside its folder.
//!
//! The same hub without the setting starts it outside a container. The module's job and its
//! AppContainer profile are removed at the end.
#![cfg(windows)]
// It turns on lab mode, developer mode or unsigned sideload from the environment, which only a
// build with `lab-switches` reads: the installed build (no feature) has no such test.
#![cfg(feature = "lab-switches")]

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

mod common;

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use hideout_registry::Registry;
use hideout_router::server::{folder_suffix, Hub};
use hideout_router::{Out, Router, Settings};
use hideout_supervisor::instances::Instances;
use hideout_supervisor::sandbox;
use hideout_supervisor::win::{Caps, Job, Process};

const NOW: &str = "2026-11-10T00:00:00Z";

/// A lab hub folder with the probe installed (developer mode) and enabled; `contain` sets the
/// hub's AppContainer setting. Returns the hub folder and the file outside the module's folder.
fn lab_home(id: &str, contain: bool) -> (PathBuf, PathBuf) {
    std::env::set_var("HIDEOUT_DEV_UNSIGNED", "1");
    let base =
        crate::scratch::temp_dir().join(format!("hideout-ac-{}-{contain}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let folder = base.join("src");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::copy(
        env!("CARGO_BIN_EXE_hideout-ac-probe"),
        folder.join("probe.exe"),
    )
    .unwrap();
    let outside = base.join("outside.txt");
    std::fs::write(&outside, "the user's").unwrap();
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{id}\"\nname = \"AppContainer probe\"\nversion = \"0.1.0\"\n\
             kind = \"service\"\nfamily = \"third-party\"\nhub = \"1.0\"\n\
             visibility = \"private\"\npermissions = [\"device.hid:keyboard\"]\n\
             run = [\"probe.exe\", \"{id}\", '{}']\n",
            outside.display()
        ),
    )
    .unwrap();
    let home = base.join("home");
    let mut reg = Registry::open(&home, true).unwrap();
    reg.install(&folder, NOW, &|_, _| Ok(())).unwrap();
    // The plan reads granted permissions: approve its device.hid as the dialog would.
    let list = reg.permission_list(id).unwrap();
    let all: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
    reg.approve_listed(id, list.code(), &all, &[], NOW, "dialog", false)
        .unwrap();
    reg.set_enabled(id, true).unwrap();
    if contain {
        let toml = home.join("hideout.toml");
        let mut text = std::fs::read_to_string(&toml).unwrap_or_default();
        text.push_str("\n[supervisor]\nappcontainer = true\n");
        std::fs::write(&toml, text).unwrap();
    }
    (home, outside)
}

/// Module ids name machine-wide objects (the AppContainer profile and its SID, the job), so
/// gates running at once in other processes or worktrees must not share one (#1207).
fn uid(base: &str) -> String {
    format!("{base}-{}", std::process::id())
}

/// Waits for `module.ready` from `id` (the stop event); 30 s only as the fallback.
fn ready(rx: &Receiver<Out>, id: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(30);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(Out::Ready(m)) if m == id => return true,
            Ok(Out::Refused(m)) if m == id => panic!("the hub refused its own module"),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    false
}

struct Run {
    home: PathBuf,
    hub: Hub,
    sup: common::Reaped,
    rx: Receiver<Out>,
}

fn start(id: &str, contain: bool) -> Run {
    let (home, _) = lab_home(id, contain);
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.load_registry(&Registry::open(&home, true).unwrap());
    let (events, rx) = mpsc::channel();
    let hub = Hub::new(router, events);
    hub.set_folder_suffix(&folder_suffix(&home));
    hub.serve_pipe(&hub.router_pipe()).unwrap();
    let sup = common::start(&home, hub.clone());
    Run { home, hub, sup, rx }
}

fn finish(r: Run, id: &str) -> String {
    let log =
        std::fs::read_to_string(r.home.join("logs").join(format!("{id}.log"))).unwrap_or_default();
    if let Some(rec) = Instances::load(&r.home).modules.get(id) {
        if let Ok(job) = Job::open(&rec.job) {
            job.kill(1);
        }
    }
    drop(r.sup);
    sandbox::delete_profile(id);
    let _ = std::fs::remove_dir_all(r.home.parent().unwrap());
    log
}

#[test]
fn a_contained_module_connects_and_is_in_its_container() {
    let id_on = uid("example.lab.ac-on");
    let r = start(&id_on, true);
    let pid = r.sup.pid(&id_on).expect("the module was not started");
    let p = Process::open(pid).unwrap();
    let inside = sandbox::is_app_container(&p);
    let caps = sandbox::capabilities(&p);
    let own = sandbox::container_sid(&p);
    let hid = sandbox::capability_sid_string("humaninterfacedevice").unwrap();
    let guests = r.hub.pipe_guests();
    let up = ready(&r.rx, &id_on);
    // The probe writes its lines before it is ready; read them once it is.
    let log = finish(r, &id_on);
    assert!(
        up,
        "no module.ready from the contained module; its log: {log:?}"
    );
    assert!(inside.unwrap(), "not in an AppContainer");
    assert_eq!(caps.unwrap(), vec![hid], "its token's capabilities");
    assert!(
        guests.len() == 1 && guests[0].starts_with("S-1-15-2-"),
        "the router pipe's guests: {guests:?}"
    );
    // What a restarted hub reads to let a survivor back in: the same SID.
    assert_eq!(own.unwrap(), Some(guests[0].clone()));
    assert!(
        log.contains("probe: outside file: refused"),
        "it read a file outside its folder: {log:?}"
    );
}

#[test]
fn without_the_setting_it_runs_outside() {
    let id_off = uid("example.lab.ac-off");
    let r = start(&id_off, false);
    let pid = r.sup.pid(&id_off).expect("the module was not started");
    let inside = sandbox::is_app_container(&Process::open(pid).unwrap());
    let up = ready(&r.rx, &id_off);
    let guests = r.hub.pipe_guests();
    let log = finish(r, &id_off);
    assert!(up, "no module.ready; its log: {log:?}");
    assert!(!inside.unwrap(), "in an AppContainer without the setting");
    assert!(guests.is_empty());
    assert!(log.contains("probe: outside file: read"), "{log:?}");
}

/// The router pipe admits a container's SID only once the hub allows it, on the instance that
/// was already waiting and on every one after; the module talks only to the hub's own pipe
/// server (`HIDEOUT_HUB_PID`, #1089 review); a guest taken off is refused again.
#[test]
fn the_router_pipe_admits_a_container_only_once_allowed() {
    let id = uid("example.lab.ac-pipe");
    let id = id.as_str();
    let base = crate::scratch::temp_dir().join(format!("hideout-ac-pipe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let exe = base.join("probe.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_hideout-ac-probe"), &exe).unwrap();
    let router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    let (events, _rx) = mpsc::channel();
    let hub = Hub::new(router, events);
    hub.set_folder_suffix(&format!(".actest{}", std::process::id()));
    let pipe = hub.router_pipe();
    hub.serve_pipe(&pipe).unwrap();
    let c = sandbox::Container::for_module(id, &[]).unwrap();
    c.grant(&base, false).unwrap();
    let job = Job::create(
        &Job::name_for("test", id, std::process::id() as u64),
        Caps::default(),
    )
    .unwrap();
    let me = std::process::id();
    let start = |hub_pid: u32, exit: bool| {
        let env = [
            ("HIDEOUT_PIPE", pipe.clone()),
            ("HIDEOUT_TOKEN", "t".to_string()),
            ("HIDEOUT_INSTANCE", "1".to_string()),
            ("HIDEOUT_HUB_PID", hub_pid.to_string()),
        ];
        let mut args = vec![id.to_string(), "-".into()];
        if exit {
            args.push("--exit".into());
        }
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(base.join("probe.log"))
            .ok();
        let (p, pid) = c
            .spawn(&job, &exe, &args, &base, &env, log)
            .unwrap()
            .resume()
            .unwrap();
        assert!(sandbox::is_app_container(&p).unwrap());
        (p, pid)
    };
    let run = |hub_pid: u32| start(hub_pid, true).0.wait().unwrap();
    let before = run(me);
    hub.allow_pipe_client(&c.sid_string).unwrap();
    hub.allow_pipe_client(&c.sid_string).unwrap(); // twice: one guest
    let after = [run(me), run(me)];
    // A pipe served by another process than the hub: nothing is sent.
    let elsewhere = run(me + 1);
    let guests = hub.pipe_guests();
    // The router lets the container in while it is a guest, not once it is taken off.
    let (live, pid) = start(me, false);
    let admitted = hub.admit(Some(pid));
    hub.disallow_pipe_client(&c.sid_string).unwrap();
    let after_remove = hub.admit(Some(pid));
    let guests_after = hub.pipe_guests();
    live.kill(1);
    let log = std::fs::read_to_string(base.join("probe.log")).unwrap_or_default();
    job.kill(1);
    drop(c);
    sandbox::delete_profile(id);
    let _ = std::fs::remove_dir_all(&base);
    assert_eq!(
        before, 3,
        "the container opened the pipe before it was allowed"
    );
    assert_eq!(
        after,
        [0, 0],
        "the container couldn't open the pipe once allowed: {log}"
    );
    assert_eq!(
        elsewhere, 3,
        "it talked to a pipe the hub doesn't serve: {log}"
    );
    assert!(log.contains("not the hub's"), "{log}");
    assert_eq!(guests.len(), 1);
    assert!(admitted.is_ok(), "{admitted:?}");
    assert!(
        after_remove.is_err(),
        "a removed module's container is still let in"
    );
    assert!(guests_after.is_empty());
}

/// #1516: the handle a contained app is handed on its job gets it nothing more, whatever rights
/// it asks for on a duplicate. The same probe outside a container (a process of the user, who
/// owns the job) is granted what it asks, so a refusal inside is the container's.
#[test]
fn a_contained_app_can_get_no_right_on_its_job() {
    let id = uid("example.lab.ac-job");
    let id = id.as_str();
    let base = crate::scratch::temp_dir().join(format!("hideout-ac-job-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let exe = base.join("probe.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_hideout-ac-probe"), &exe).unwrap();
    let log = |name: &str| std::fs::File::create(base.join(name)).unwrap();
    let c = sandbox::Container::for_module(id, &[]).unwrap();
    c.grant(&base, false).unwrap();
    let args = ["--job-rights".to_string()];
    let job = |n: u64| Job::create(&Job::name_for("test", id, n), Caps::default()).unwrap();
    let (inside, outside) = (job(1), job(2));
    let (p, _) = c
        .spawn(&inside, &exe, &args, &base, &[], Some(log("inside.log")))
        .unwrap()
        .resume()
        .unwrap();
    let contained = sandbox::is_app_container(&p);
    let inside_code = p.wait();
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(&args).stderr(log("outside.log"));
    let outside_code = outside.spawn(cmd).unwrap().wait();
    let said = |name: &str| std::fs::read_to_string(base.join(name)).unwrap_or_default();
    let (inside_log, outside_log) = (said("inside.log"), said("outside.log"));
    inside.kill(1);
    outside.kill(1);
    drop(c);
    sandbox::delete_profile(id);
    let _ = std::fs::remove_dir_all(&base);
    assert!(contained.unwrap(), "not in an AppContainer");
    assert_eq!(inside_code.unwrap(), 0, "{inside_log}");
    assert!(outside_code.unwrap().success(), "{outside_log}");
    // The one handle the hub hands it, which duplicates as it is, with nothing.
    assert!(inside_log.contains("probe: jobs held: 1"), "{inside_log}");
    let mut asked = 0;
    for line in inside_log
        .lines()
        .filter(|l| l.starts_with("probe: job 0x"))
    {
        if line.contains(" as held: ") {
            assert!(line.ends_with(": granted 0x0"), "{inside_log}");
        } else {
            asked += 1;
            assert!(
                line.contains(": refused (") || line.ends_with(": granted 0x0"),
                "a contained app got a right on its job: {inside_log}"
            );
        }
    }
    assert_eq!(asked, 17, "{inside_log}");
    for right in [
        "QUERY: granted 0x4",
        "TERMINATE: granted 0x8",
        "WRITE_DAC: granted 0x40000",
    ] {
        assert!(outside_log.contains(right), "{outside_log}");
    }
}

/// A process of the user at Low integrity that isn't one of the hub's containers (a browser's
/// or PDF reader's sandbox): while the pipe has guests (and so a Low label) Windows lets it
/// open the pipe, and the router refuses it (#1089 review). The user's own Medium processes
/// are admitted as before.
#[test]
fn a_low_integrity_process_is_refused_by_the_router() {
    let router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    let (events, _rx) = mpsc::channel();
    let hub = Hub::new(router, events);
    hub.set_folder_suffix(&format!(".lowtest{}", std::process::id()));
    hub.serve_pipe(&hub.router_pipe()).unwrap();
    // No guests: the Medium floor holds, but a client the router can't name is refused anyway
    // (#1089 re-check), and the user's own process is admitted.
    assert!(hub.admit(None).is_err());
    assert!(hub.admit(Some(std::process::id())).is_ok());
    hub.allow_pipe_client("S-1-15-2-1-2-3-4-5-6-7").unwrap();
    let (low, low_pid) = low_integrity_process();
    let refused = hub.admit(Some(low_pid));
    let me = hub.admit(Some(std::process::id()));
    let unknown = hub.admit(None);
    low.kill(1);
    assert!(refused.is_err(), "a Low-integrity process was let in");
    assert!(me.is_ok(), "the user's Medium process was refused: {me:?}");
    assert!(unknown.is_err(), "a client of unknown pid was let in");
}

/// `cmd.exe` started suspended with this process's token lowered to Low integrity (no
/// AppContainer): what a browser sandbox looks like to the router.
fn low_integrity_process() -> (Process, u32) {
    use windows_sys::Win32::Foundation::{LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
    use windows_sys::Win32::Security::{
        CreateRestrictedToken, GetLengthSid, SetTokenInformation, TokenIntegrityLevel,
        SID_AND_ATTRIBUTES, TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{
        CreateProcessAsUserW, GetCurrentProcess, OpenProcessToken, CREATE_NO_WINDOW,
        CREATE_SUSPENDED, PROCESS_INFORMATION, STARTUPINFOW,
    };
    const SE_GROUP_INTEGRITY: u32 = 0x20;
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    unsafe {
        let mut tok: HANDLE = std::ptr::null_mut();
        assert_ne!(
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT | TOKEN_ASSIGN_PRIMARY,
                &mut tok,
            ),
            0
        );
        let mut low: HANDLE = std::ptr::null_mut();
        assert_ne!(
            CreateRestrictedToken(
                tok,
                0,
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
                &mut low
            ),
            0,
            "{}",
            std::io::Error::last_os_error()
        );
        let mut sid = std::ptr::null_mut();
        assert_ne!(
            ConvertStringSidToSidW(wide("S-1-16-4096").as_ptr(), &mut sid),
            0
        );
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES {
                Sid: sid,
                Attributes: SE_GROUP_INTEGRITY,
            },
        };
        assert_ne!(
            SetTokenInformation(
                low,
                TokenIntegrityLevel,
                &label as *const _ as *const _,
                (std::mem::size_of::<TOKEN_MANDATORY_LABEL>() + GetLengthSid(sid) as usize) as u32,
            ),
            0,
            "{}",
            std::io::Error::last_os_error()
        );
        LocalFree(sid);
        let mut cmd = wide("cmd.exe /d /c ping -n 30 127.0.0.1");
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        assert_ne!(
            CreateProcessAsUserW(
                low,
                std::ptr::null(),
                cmd.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                CREATE_SUSPENDED | CREATE_NO_WINDOW,
                std::ptr::null(),
                std::ptr::null(),
                &si,
                &mut pi,
            ),
            0,
            "{}",
            std::io::Error::last_os_error()
        );
        windows_sys::Win32::Foundation::CloseHandle(pi.hThread);
        windows_sys::Win32::Foundation::CloseHandle(low);
        windows_sys::Win32::Foundation::CloseHandle(tok);
        let p = Process::open(pi.dwProcessId).unwrap();
        windows_sys::Win32::Foundation::CloseHandle(pi.hProcess);
        (p, pi.dwProcessId)
    }
}
