// SPDX-License-Identifier: MIT
//! A test module for tests/appcontainer.rs, never shipped, never windowed. It writes what it
//! saw on stderr (its log).
//!
//! - `hideout-ac-probe <module id> [<file outside its folder> | -] [--exit]`: connects to
//!   `HIDEOUT_PIPE` the way every module does (the SDK's `connect_env`), says `initialize` and
//!   `module.ready`, and says whether it could read the file, one outside its folder. Then it
//!   waits for the hub to end its job (60 s at most), or with `--exit` exits 0 at once. It
//!   exits 3 when the pipe can't be opened.
//! - `--provide <module id>`: the same, offering the channel `c` (#1092): each `channel.create`
//!   is served with the SDK's `serve_create`, and the consumer gets one frame, `from <id>`.
//! - `--consume <module id> <provider>/<channel>`: the same, then `channel.open` on the
//!   provider's channel, `connect_to` with the grant's pid, and one frame read: it says
//!   `probe: channel frame: <text>` and exits 0, or says why and exits 5.
//! - `--stdio <file outside its folder>`: a bridged plugin (the Foxglove SDK's
//!   `Plugin::connect` over stdin and stdout, §8.2): says whether it could read the file and
//!   write `data\probe.txt`, then waits for the hub (60 s at most).
//! - `--report <file>`: writes to the file the names of the `HIDEOUT_*` variables it was
//!   given, then a `done` line, and waits to be ended (60 s at most).
//! - `--job-rights`: for each handle it holds on a job, asks for a duplicate with each right and
//!   says refused, or what the new handle grants. Nothing is done to a job. Then it exits 0.
//! - `--hosted <file> <what> [<code>]`, a program a page keeps (tests/host.rs): says
//!   `hello from the probe` on its output and `and on its error output` on its error output
//!   (after its report, for `report`), then by `what`:
//!   - `report`: writes to the file the names of the `HIDEOUT_*` variables it was given, the
//!     handles it holds that a child of it would inherit, its output handle, what reading its
//!     input gave, and its working folder, then a `done` line; then waits to be ended (60 s at
//!     most).
//!   - `exit`: exits with `code` at once.
//!   - `wait`: waits to be ended (60 s at most).
//!   - `child`: starts a copy of itself, without a window, that says its pid and waits (60 s at
//!     most); says `child <pid>`, then waits to be ended (60 s at most).
//!   - `burst`: writes 2 MiB of lines, then exits 0.

use std::time::Duration;

use foxglove_plugin::channel::{self, ChannelConn};
use foxglove_plugin::hideout::{
    connect_env, ChannelCreate, Handler, InitializeModule, ModuleRegister, RpcError,
};
use serde_json::{json, Value};

/// The channel `--provide` offers.
const CHANNEL: &str = "c";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    match arg(1).as_str() {
        "--provide" => module(&arg(2), Mode::Provide),
        "--consume" => module(&arg(2), Mode::Consume(arg(3))),
        "--stdio" => stdio(&arg(2)),
        "--report" => report(&arg(2)),
        #[cfg(windows)]
        "--job-rights" => job_rights::report(),
        #[cfg(windows)]
        "--hosted" => hosted(&arg(2), &arg(3), &arg(4)),
        #[cfg(windows)]
        "--hosted-child" => {
            println!("{}", std::process::id());
            std::thread::sleep(Duration::from_secs(60));
        }
        _ => {
            if let Some(p) = args.get(2).filter(|p| *p != "-") {
                outside(p);
            }
            let exit = args.iter().any(|a| a == "--exit");
            module(&arg(1), if exit { Mode::Exit } else { Mode::Wait });
        }
    }
}

fn report(file: &str) {
    let mut out: String = std::env::vars_os()
        .map(|(k, _)| k.to_string_lossy().to_uppercase())
        .filter(|k| k.starts_with("HIDEOUT_"))
        .map(|k| k + "\n")
        .collect();
    out.push_str("done\n");
    let part = format!("{file}.part");
    if std::fs::write(&part, out).is_ok() {
        let _ = std::fs::rename(&part, file);
    }
    std::thread::sleep(Duration::from_secs(60));
}

/// `--hosted` (see the top of this file).
#[cfg(windows)]
fn hosted(file: &str, what: &str, code: &str) {
    use std::io::Write;
    if what == "report" {
        hosted_report(file);
    }
    println!("hello from the probe");
    eprintln!("and on its error output");
    let _ = std::io::stdout().flush();
    match what {
        "exit" => std::process::exit(code.parse().unwrap_or(0)),
        "child" => {
            use std::os::windows::process::CommandExt;
            let me = std::env::current_exe().expect("own path");
            // CREATE_NO_WINDOW: never a console of its own.
            let started = std::process::Command::new(me)
                .arg("--hosted-child")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .creation_flags(0x0800_0000)
                .spawn();
            match started {
                Ok(mut c) => {
                    use std::io::BufRead;
                    let mut pid = String::new();
                    if let Some(out) = c.stdout.take() {
                        let _ = std::io::BufReader::new(out).read_line(&mut pid);
                    }
                    println!("child {}", pid.trim());
                    let _ = std::io::stdout().flush();
                }
                Err(e) => eprintln!("probe: no child: {e}"),
            }
        }
        "burst" => {
            let line = format!("{}\n", "z".repeat(1023));
            let mut out = std::io::stdout().lock();
            for _ in 0..2048 {
                if out.write_all(line.as_bytes()).is_err() {
                    break;
                }
            }
            let _ = out.flush();
            return;
        }
        _ => {}
    }
    std::thread::sleep(Duration::from_secs(60));
}

/// What `--hosted <file> report` writes.
#[cfg(windows)]
fn hosted_report(file: &str) {
    use std::io::Read;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE_FLAG_INHERIT};
    let mut out: String = std::env::vars_os()
        .map(|(k, _)| k.to_string_lossy().to_uppercase())
        .filter(|k| k.starts_with("HIDEOUT_"))
        .map(|k| format!("env {k}\n"))
        .collect();
    for h in job_rights::held() {
        let mut flags = 0u32;
        // SAFETY: a handle this process holds; a valid out-pointer.
        if unsafe { GetHandleInformation(h, &mut flags) } != 0 && flags & HANDLE_FLAG_INHERIT != 0 {
            out.push_str(&format!("inherits {:#x}\n", h as usize));
        }
    }
    let stdout = std::io::stdout().as_raw_handle();
    out.push_str(&format!("output {:#x}\n", stdout as usize));
    let input = std::io::stdin().as_raw_handle();
    out.push_str(&format!("input-handle {:#x}\n", input as usize));
    let mut input = Vec::new();
    let read = std::io::stdin().take(16).read_to_end(&mut input);
    out.push_str(&format!("input {:?} {}\n", read.is_ok(), input.len()));
    let cwd = std::env::current_dir().unwrap_or_default();
    out.push_str(&format!("cwd {}\n", cwd.display()));
    out.push_str("done\n");
    let part = format!("{file}.part");
    if std::fs::write(&part, out).is_ok() {
        let _ = std::fs::rename(&part, file);
    }
}

enum Mode {
    Wait,
    Exit,
    Provide,
    Consume(String),
}

/// Says whether `path`, outside the module's folder, could be read.
fn outside(path: &str) {
    let what = match std::fs::read(path) {
        Ok(_) => "read".to_string(),
        Err(e) => format!("refused ({:?})", e.kind()),
    };
    eprintln!("probe: outside file: {what}");
}

struct Provider(String);

impl Handler for Provider {
    fn channel_create(&mut self, c: ChannelCreate) -> Result<Value, RpcError> {
        let frame = format!("from {}", self.0);
        let pipe = channel::serve_create(&self.0, &c, move |mut conn: ChannelConn| {
            let _ = channel::write_frame(&mut conn, frame.as_bytes());
            // Until the consumer hangs up.
            let _ = channel::read_frame(&mut conn);
        })
        .map_err(|e| {
            eprintln!("probe: channel.create: {e}");
            RpcError::new(6, e.to_string())
        })?;
        eprintln!("probe: serving {pipe}");
        Ok(json!({ "pipe": pipe }))
    }
}

fn module(id: &str, mode: Mode) {
    let (mut s, launch) = match connect_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("probe: connect failed: {e}");
            std::process::exit(3);
        }
    };
    if matches!(mode, Mode::Wait | Mode::Exit) {
        // Said without waiting for answers: the pipe test's hub knows no module.
        let initialized = s.request(
            "initialize",
            json!({"id": id, "version": "0.1.0", "instance": launch.instance,
                   "token": launch.token, "hub": "1.0", "api": {}}),
        );
        // The pipe test's hub knows no module, so it may close the connection as soon as it has
        // read `initialize`: a `module.ready` that then meets the closed pipe (BrokenPipe) is
        // not a failure of getting in. With `--exit`, only `initialize` getting written counts.
        let said = initialized.and_then(|_| match s.notify("module.ready", json!({})) {
            Err(_) if matches!(mode, Mode::Exit) => Ok(()),
            other => other,
        });
        match said {
            Ok(()) if matches!(mode, Mode::Exit) => std::process::exit(0),
            Ok(()) => eprintln!("probe: ready sent"),
            Err(e) => {
                eprintln!("probe: write failed: {e:?}");
                std::process::exit(4);
            }
        }
        std::thread::sleep(Duration::from_secs(60));
        return;
    }
    let mut handler = Provider(id.to_string());
    let init = InitializeModule {
        id: id.into(),
        version: "0.1.0".into(),
        instance: launch.instance.clone(),
        token: launch.token.clone(),
        hub: "1.0".into(),
        api: Default::default(),
    };
    let said = s.call_initialize(&init, &mut handler).map(|_| ());
    let said = said.and_then(|()| match mode {
        Mode::Provide => s
            .call_register(
                &ModuleRegister {
                    channels: vec![CHANNEL.into()],
                    ..Default::default()
                },
                &mut handler,
            )
            .map(|_| ()),
        _ => Ok(()),
    });
    if let Err(e) = said.and_then(|()| s.ready(&launch.instance)) {
        eprintln!("probe: write failed: {e:?}");
        std::process::exit(4);
    }
    match mode {
        Mode::Wait | Mode::Exit => {}
        Mode::Provide => {
            eprintln!("probe: ready sent");
            let _ = s.run(&mut handler);
        }
        Mode::Consume(target) => {
            let (module, chan) = target.split_once('/').unwrap_or((&target, ""));
            let got = s
                .call(
                    "channel.open",
                    json!({"module": module, "channel": chan}),
                    &mut handler,
                )
                .map_err(|e| format!("channel.open: {e:?}"))
                .and_then(|g| {
                    let pid = g["pid"].as_u64().map(|p| p as u32);
                    let pipe = g["pipe"].as_str().unwrap_or_default();
                    eprintln!("probe: granted {pipe} (pid {pid:?})");
                    let mut c = channel::connect_to(pipe, g["nonce"].as_str().unwrap_or(""), pid)
                        .map_err(|e| format!("connect: {e}"))?;
                    channel::read_frame(&mut c)
                        .map_err(|e| format!("read: {e}"))?
                        .ok_or_else(|| "closed before a frame".to_string())
                });
            match got {
                Ok(frame) => {
                    eprintln!("probe: channel frame: {}", String::from_utf8_lossy(&frame));
                    std::process::exit(0);
                }
                Err(e) => {
                    eprintln!("probe: channel failed: {e}");
                    std::process::exit(5);
                }
            }
        }
    }
}

/// A bridged plugin over stdin and stdout.
fn stdio(outside_file: &str) {
    // Both before connecting: once the hub has it ready, its log says them.
    outside(outside_file);
    let data = foxglove_plugin::Plugin::data_dir().join("probe.txt");
    match std::fs::write(&data, "the module's own") {
        Ok(()) => eprintln!("probe: data write: ok"),
        Err(e) => eprintln!("probe: data write: refused ({:?})", e.kind()),
    }
    let plugin = match foxglove_plugin::Plugin::connect("ac-probe", "0.1.0") {
        Ok(p) => p,
        Err(e) => {
            eprintln!("probe: stdio connect failed: {e}");
            std::process::exit(3);
        }
    };
    eprintln!("probe: stdio ready");
    std::thread::sleep(Duration::from_secs(60));
    drop(plugin);
}

#[cfg(windows)]
mod job_rights {
    use std::ffi::c_void;

    use windows_sys::Win32::Foundation::{
        CloseHandle, DuplicateHandle, GetLastError, DUPLICATE_SAME_ACCESS, HANDLE,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    #[link(name = "ntdll")]
    extern "system" {
        fn NtQueryObject(h: HANDLE, class: u32, info: *mut c_void, len: u32, ret: *mut u32) -> i32;
    }

    /// What is asked for: each job right, the standard and generic ones, and all there is.
    const ASKED: [(&str, u32); 17] = [
        ("ASSIGN_PROCESS", 0x1),
        ("SET_ATTRIBUTES", 0x2),
        ("QUERY", 0x4),
        ("TERMINATE", 0x8),
        ("SET_SECURITY_ATTRIBUTES", 0x10),
        ("IMPERSONATE", 0x20),
        ("DELETE", 0x0001_0000),
        ("READ_CONTROL", 0x0002_0000),
        ("WRITE_DAC", 0x0004_0000),
        ("WRITE_OWNER", 0x0008_0000),
        ("SYNCHRONIZE", 0x0010_0000),
        ("ACCESS_SYSTEM_SECURITY", 0x0100_0000),
        ("MAXIMUM_ALLOWED", 0x0200_0000),
        ("GENERIC_ALL", 0x1000_0000),
        ("GENERIC_EXECUTE", 0x2000_0000),
        ("GENERIC_WRITE", 0x4000_0000),
        ("GENERIC_READ", 0x8000_0000),
    ];

    #[link(name = "ntdll")]
    extern "system" {
        fn NtQueryInformationProcess(
            process: HANDLE,
            class: u32,
            info: *mut c_void,
            len: u32,
            ret: *mut u32,
        ) -> i32;
    }

    /// The handles this process holds, from the kernel's list of them: trying values blindly
    /// ends a contained process (it may not name a handle it doesn't have).
    pub(super) fn held() -> Vec<HANDLE> {
        let mut buf = vec![0usize; 1 << 16];
        // SAFETY: an aligned buffer of the size given, for ProcessHandleInformation.
        let status = unsafe {
            NtQueryInformationProcess(
                GetCurrentProcess(),
                51,
                buf.as_mut_ptr().cast(),
                std::mem::size_of_val(buf.as_slice()) as u32,
                std::ptr::null_mut(),
            )
        };
        assert!(status >= 0, "handles not listed: {status:#x}");
        // The count and a reserved word, then five words each, the handle's value first.
        let entries = buf[2..].as_chunks::<5>().0.iter().take(buf[0]);
        entries.map(|e| e[0] as HANDLE).collect()
    }

    /// Whether `h`, a handle this process holds, is on a job. Needs no right on it.
    fn is_job(h: HANDLE) -> bool {
        // PUBLIC_OBJECT_TYPE_INFORMATION: a UNICODE_STRING first, its text further in the buffer.
        let mut buf = [0u64; 128];
        // SAFETY: an aligned buffer of the size given, for ObjectTypeInformation.
        let status = unsafe {
            NtQueryObject(
                h,
                2,
                buf.as_mut_ptr().cast(),
                std::mem::size_of_val(&buf) as u32,
                std::ptr::null_mut(),
            )
        };
        if status < 0 {
            return false;
        }
        let bytes = (buf[0] & 0xffff) as usize;
        let text = buf[1] as *const u16;
        // SAFETY: the kernel pointed the string at `bytes` bytes inside `buf`.
        let name = unsafe { std::slice::from_raw_parts(text, bytes / 2) };
        name.iter().copied().eq("Job".encode_utf16())
    }

    /// The access `h` grants, as the kernel records it.
    fn granted(h: HANDLE) -> Option<u32> {
        // PUBLIC_OBJECT_BASIC_INFORMATION: 14 words, the second the granted access.
        let mut info = [0u32; 14];
        // SAFETY: a buffer of the size given, for ObjectBasicInformation.
        let status = unsafe {
            NtQueryObject(
                h,
                0,
                info.as_mut_ptr().cast(),
                std::mem::size_of_val(&info) as u32,
                std::ptr::null_mut(),
            )
        };
        (status >= 0).then_some(info[1])
    }

    /// A duplicate of `h` in this process: what it grants, or why there is none.
    fn duplicate(h: HANDLE, access: u32, options: u32) -> String {
        let mut new: HANDLE = std::ptr::null_mut();
        // SAFETY: this process's pseudo handle and a handle of it; a valid out-pointer.
        let ok = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                h,
                GetCurrentProcess(),
                &mut new,
                access,
                0,
                options,
            )
        };
        if ok == 0 {
            // SAFETY: read right after the call that set it.
            return format!("refused ({})", unsafe { GetLastError() });
        }
        let said = match granted(new) {
            Some(a) => format!("granted {a:#x}"),
            None => "granted unknown".to_string(),
        };
        // SAFETY: the handle just made, closed once.
        unsafe { CloseHandle(new) };
        said
    }

    pub fn report() {
        let jobs: Vec<HANDLE> = held().into_iter().filter(|&h| is_job(h)).collect();
        for &h in &jobs {
            let v = h as usize;
            let held = duplicate(h, 0, DUPLICATE_SAME_ACCESS);
            eprintln!("probe: job {v:#x} as held: {held}");
            for (name, access) in ASKED {
                eprintln!("probe: job {v:#x} {name}: {}", duplicate(h, access, 0));
            }
        }
        eprintln!("probe: jobs held: {}", jobs.len());
    }
}
