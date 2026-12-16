// SPDX-License-Identifier: MIT
//! AppContainer isolation for module processes (contract §7.7), with the public Win32 API:
//! `CreateAppContainerProfile` per module, its capability SIDs from the manifest
//! ([`crate::contain::plan`]), and `SECURITY_CAPABILITIES` in the process attributes. The
//! pattern is Foxglove's plugin host's (`crates/plugin-host/src/sandbox.rs`, #215), for a
//! module that talks over the router pipe instead of stdio.
//!
//! - The container may read and run its version folder, and write its `settings\` and
//!   `data\` (granted to its SID, inherited inside). Nothing else of the user's.
//! - The router pipe admits its SID ([`hideout_router::server::Hub::allow_pipe_client`]).
//! - The process inherits only NUL for stdin and stdout (a stdio module: two anonymous pipes,
//!   [`Container::spawn_stdio`]) and its log for stderr; it starts suspended, goes into its Job
//!   Object, and only then runs ([`Spawned::resume`]).

use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows_sys::Win32::Foundation::{
    GetLastError, LocalFree, SetHandleInformation, ERROR_SUCCESS, HANDLE, HANDLE_FLAG_INHERIT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW,
    EXPLICIT_ACCESS_W, GRANT_ACCESS, NO_MULTIPLE_TRUSTEE, SE_FILE_OBJECT, TRUSTEE_IS_SID,
    TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows_sys::Win32::Security::{
    DeriveCapabilitySidsFromName, FreeSid, GetTokenInformation, TokenAppContainerSid,
    TokenCapabilities, TokenIsAppContainer, ACL, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    PSID, SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES, SUB_CONTAINERS_AND_OBJECTS_INHERIT,
    TOKEN_APPCONTAINER_INFORMATION, TOKEN_GROUPS, TOKEN_INFORMATION_CLASS, TOKEN_QUERY,
};
use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, InitializeProcThreadAttributeList,
    OpenProcessToken, ResumeThread, TerminateProcess, UpdateProcThreadAttribute, CREATE_NO_WINDOW,
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

use crate::win::{Handle, Job, Process};

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_EXECUTE: u32 = 0x2000_0000;
const DELETE: u32 = 0x0001_0000;
/// `SE_GROUP_ENABLED`: a capability the token holds.
const SE_GROUP_ENABLED: u32 = 0x4;

/// The name and description Windows shows for a profile (Task Manager, Settings). Only used
/// when the profile is created: an existing profile (ALREADY_EXISTS, then looked up by its
/// unchanged `profile_name`) keeps the display name it was created with, so SIDs and ACLs
/// stay as they were.
const PROFILE_DISPLAY: &str = "Hideout app";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn wide_path(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// The longest profile name the API takes.
const PROFILE_MAX: usize = 64;

/// The profile name for module `id`: `hideout.<id>` when the id keeps the id grammar (§4.3)
/// and that fits in 64 characters; else `hideout.<first 38>._<16 hex of the id's SHA-256>`. No
/// id label starts with `_`, so a plain name never has `._` and never equals a hashed one: two
/// ids never share a profile (and its SID), a crafted one included (#1089 review).
pub fn profile_name(id: &str) -> String {
    let plain = format!("hideout.{id}");
    if hideout_contract::module::id_grammar_ok(id) && plain.len() <= PROFILE_MAX {
        return plain;
    }
    use sha2::{Digest, Sha256};
    let hash: String = Sha256::digest(id.as_bytes())[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let head: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || ".-_".contains(*c))
        .take(38)
        .collect();
    format!("hideout.{head}._{hash}")
}

/// The SID of module `id`'s profile, if Windows derives one (it does for any name, made or
/// not), for taking it off the router pipe when the module is removed.
pub fn profile_sid(id: &str) -> Option<String> {
    let name = wide(&profile_name(id));
    let mut sid: PSID = std::ptr::null_mut();
    // SAFETY: a NUL-terminated name; the SID is freed once below.
    unsafe {
        if DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) < 0 {
            return None;
        }
        let s = sid_string(sid).ok();
        FreeSid(sid);
        s
    }
}

/// Removes module `id`'s profile (and its `%LOCALAPPDATA%\Packages` folder), for remove.
pub fn delete_profile(id: &str) {
    let name = wide(&profile_name(id));
    // SAFETY: a NUL-terminated name.
    unsafe { DeleteAppContainerProfile(name.as_ptr()) };
}

unsafe fn sid_string(sid: PSID) -> io::Result<String> {
    let mut s: *mut u16 = std::ptr::null_mut();
    if ConvertSidToStringSidW(sid, &mut s) == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut n = 0;
    while *s.add(n) != 0 {
        n += 1;
    }
    let out = String::from_utf16_lossy(std::slice::from_raw_parts(s, n));
    LocalFree(s.cast());
    Ok(out)
}

/// The SID of the AppContainer capability `name` (`humaninterfacedevice`, `internetClient`).
fn capability_sid(name: &str) -> io::Result<PSID> {
    let w = wide(name);
    let (mut groups, mut ngroups): (*mut PSID, u32) = (std::ptr::null_mut(), 0);
    let (mut sids, mut nsids): (*mut PSID, u32) = (std::ptr::null_mut(), 0);
    // SAFETY: out-pointers valid; the arrays and each SID are LocalAlloc'd and freed below.
    unsafe {
        if DeriveCapabilitySidsFromName(
            w.as_ptr(),
            &mut groups,
            &mut ngroups,
            &mut sids,
            &mut nsids,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        for i in 0..ngroups as usize {
            LocalFree(*groups.add(i));
        }
        LocalFree(groups.cast());
        let first = (nsids > 0).then(|| *sids);
        for i in 1..nsids as usize {
            LocalFree(*sids.add(i));
        }
        LocalFree(sids.cast());
        first.ok_or_else(|| io::Error::other(format!("no SID for the capability {name}")))
    }
}

/// The SID string of the capability `name`, as a token lists it.
pub fn capability_sid_string(name: &str) -> io::Result<String> {
    let sid = capability_sid(name)?;
    // SAFETY: a SID from DeriveCapabilitySidsFromName, freed once.
    unsafe {
        let s = sid_string(sid);
        LocalFree(sid);
        s
    }
}

/// A module's AppContainer: its SID and its capabilities' SIDs.
pub struct Container {
    sid: PSID,
    caps: Vec<PSID>,
    /// `S-1-15-2-…`, for the router pipe's ACL and the log.
    pub sid_string: String,
}

// SAFETY: the SIDs are owned, read-only buffers.
unsafe impl Send for Container {}
unsafe impl Sync for Container {}

impl Drop for Container {
    fn drop(&mut self) {
        // SAFETY: each SID freed once, with the call that matches its allocation.
        unsafe {
            FreeSid(self.sid);
            for c in &self.caps {
                LocalFree(*c);
            }
        }
    }
}

impl Container {
    /// Module `id`'s profile (made on first use, looked up after) with `capabilities`.
    pub fn for_module(id: &str, capabilities: &[&str]) -> io::Result<Container> {
        let name = wide(&profile_name(id));
        let display = wide(PROFILE_DISPLAY);
        let mut sid: PSID = std::ptr::null_mut();
        // SAFETY: NUL-terminated strings; no capabilities on the profile itself.
        let hr = unsafe {
            CreateAppContainerProfile(
                name.as_ptr(),
                display.as_ptr(),
                display.as_ptr(),
                std::ptr::null(),
                0,
                &mut sid,
            )
        };
        // HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS): made by an earlier start, so look it up.
        // Any other failure is a real one (access denied, no profile service) and is said.
        const ALREADY_EXISTS: i32 = 0x8007_00B7_u32 as i32;
        if hr == ALREADY_EXISTS {
            // SAFETY: as above.
            let hr = unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) };
            if hr < 0 {
                return Err(io::Error::other(format!(
                    "AppContainer profile lookup: HRESULT {hr:#x}"
                )));
            }
        } else if hr < 0 {
            return Err(io::Error::other(format!(
                "AppContainer profile: HRESULT {hr:#x}"
            )));
        }
        // SAFETY: a valid SID; freed here when it can't be read, else by `Container`'s drop.
        let sid_string = match unsafe { sid_string(sid) } {
            Ok(s) => s,
            Err(e) => {
                unsafe { FreeSid(sid) };
                return Err(e);
            }
        };
        let mut c = Container {
            sid,
            caps: Vec::new(),
            sid_string,
        };
        for name in capabilities {
            c.caps.push(capability_sid(name)?);
        }
        Ok(c)
    }

    /// Lets the container read and run what is in `dir` (`write`: also change and delete it),
    /// inherited by everything inside.
    pub fn grant(&self, dir: &Path, write: bool) -> io::Result<()> {
        let rights = if write {
            GENERIC_READ | GENERIC_WRITE | GENERIC_EXECUTE | DELETE
        } else {
            GENERIC_READ | GENERIC_EXECUTE
        };
        let path = wide_path(dir);
        // SAFETY: the DACL read is merged with one ACE and written back; buffers freed once.
        unsafe {
            let mut old: *mut ACL = std::ptr::null_mut();
            let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            let e = GetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut old,
                std::ptr::null_mut(),
                &mut sd,
            );
            if e != ERROR_SUCCESS {
                return Err(io::Error::from_raw_os_error(e as i32));
            }
            let access = EXPLICIT_ACCESS_W {
                grfAccessPermissions: rights,
                grfAccessMode: GRANT_ACCESS,
                grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
                Trustee: TRUSTEE_W {
                    pMultipleTrustee: std::ptr::null_mut(),
                    MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                    ptstrName: self.sid as *mut u16,
                },
            };
            let mut new: *mut ACL = std::ptr::null_mut();
            let e = SetEntriesInAclW(1, &access, old, &mut new);
            LocalFree(sd);
            if e != ERROR_SUCCESS {
                return Err(io::Error::from_raw_os_error(e as i32));
            }
            let e = SetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                new,
                std::ptr::null(),
            );
            LocalFree(new as _);
            if e != ERROR_SUCCESS {
                return Err(io::Error::from_raw_os_error(e as i32));
            }
        }
        Ok(())
    }

    /// Starts `exe args` from `cwd` in this container and in `job`, suspended. Its environment
    /// is the hub's values for the names in [`CONTAINED_ENV`], with `env` added on top (and
    /// overriding them). `stderr` is the module's log (NUL without).
    /// stdin and stdout are NUL: the module talks over the router pipe.
    pub fn spawn(
        &self,
        job: &Job,
        exe: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(&str, String)],
        stderr: Option<File>,
    ) -> io::Result<Spawned> {
        // Declared first, so it is released last: no other spawn of the supervisor (plain or
        // stdio, `Job::spawn_with`) runs while the child's handles are inheritable, and they are
        // closed before it is released (#1089 review).
        let _spawning = crate::win::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        let null_in = File::open("NUL")?;
        let null_out = std::fs::OpenOptions::new().write(true).open("NUL")?;
        self.start(
            job,
            exe,
            args,
            cwd,
            env,
            [null_in, null_out, log_or_nul(stderr)?],
        )
    }

    /// [`Container::spawn`] for a stdio module (§8.2's bridge, contract §7.7 v1.10, #1092): its
    /// stdin and stdout are two anonymous pipes made here. Returns the child and the hub's
    /// ends: the writer to its stdin and the reader of its stdout, for the router. The pipes
    /// have no name, so nothing else can open them; the child gets its two ends and its log
    /// only, through the handle list, while no other start of the supervisor runs; the hub's
    /// ends are never inheritable.
    pub fn spawn_stdio(
        &self,
        job: &Job,
        exe: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(&str, String)],
        stderr: Option<File>,
    ) -> io::Result<(Spawned, File, File)> {
        let _spawning = crate::win::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        let (child_in, to_child) = anonymous_pipe()?;
        let (from_child, child_out) = anonymous_pipe()?;
        let spawned = self.start(
            job,
            exe,
            args,
            cwd,
            env,
            [child_in, child_out, log_or_nul(stderr)?],
        )?;
        Ok((spawned, to_child, from_child))
    }

    /// Starts the child with `std` as its stdin, stdout and stderr, which are made inheritable
    /// for the start only and are its whole handle list. The caller holds `SPAWN`; the three
    /// are closed when this returns.
    fn start(
        &self,
        job: &Job,
        exe: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(&str, String)],
        std: [File; 3],
    ) -> io::Result<Spawned> {
        let inherit: [HANDLE; 3] = [
            std[0].as_raw_handle() as HANDLE,
            std[1].as_raw_handle() as HANDLE,
            std[2].as_raw_handle() as HANDLE,
        ];
        for h in inherit {
            // SAFETY: open handles owned by the Files above.
            if unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        let mut cmdline = wide(&command_line(exe, args));
        let mut block = env_block(env);
        let cwd = wide_path(cwd);
        let mut caps: Vec<SID_AND_ATTRIBUTES> = self
            .caps
            .iter()
            .map(|c| SID_AND_ATTRIBUTES {
                Sid: *c,
                Attributes: SE_GROUP_ENABLED,
            })
            .collect();
        let security = SECURITY_CAPABILITIES {
            AppContainerSid: self.sid,
            Capabilities: if caps.is_empty() {
                std::ptr::null_mut()
            } else {
                caps.as_mut_ptr()
            },
            CapabilityCount: caps.len() as u32,
            Reserved: 0,
        };
        // SAFETY: the attribute list lives in `buf` until it is deleted below; every pointer
        // it holds (`security`, `inherit`) outlives CreateProcessW.
        unsafe {
            let mut size = 0usize;
            InitializeProcThreadAttributeList(std::ptr::null_mut(), 2, 0, &mut size);
            let mut buf = vec![0u64; size.div_ceil(8)];
            let attrs = buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
            if InitializeProcThreadAttributeList(attrs, 2, 0, &mut size) == 0 {
                return Err(io::Error::last_os_error());
            }
            let ok = UpdateProcThreadAttribute(
                attrs,
                0,
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                &security as *const _ as *const _,
                std::mem::size_of::<SECURITY_CAPABILITIES>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            ) != 0
                && UpdateProcThreadAttribute(
                    attrs,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    inherit.as_ptr() as *const _,
                    std::mem::size_of_val(&inherit),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                ) != 0;
            if !ok {
                let e = io::Error::last_os_error();
                DeleteProcThreadAttributeList(attrs);
                return Err(e);
            }
            let mut si: STARTUPINFOEXW = std::mem::zeroed();
            si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            si.StartupInfo.hStdInput = inherit[0];
            si.StartupInfo.hStdOutput = inherit[1];
            si.StartupInfo.hStdError = inherit[2];
            si.lpAttributeList = attrs;
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            let created = CreateProcessW(
                std::ptr::null(),
                cmdline.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT
                    | CREATE_SUSPENDED
                    | CREATE_NO_WINDOW
                    | CREATE_UNICODE_ENVIRONMENT,
                block.as_mut_ptr().cast(),
                cwd.as_ptr(),
                &si.StartupInfo,
                &mut pi,
            );
            let err = GetLastError();
            DeleteProcThreadAttributeList(attrs);
            if created == 0 {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            let thread = Handle(pi.hThread);
            let process = Process::from_raw(pi.hProcess);
            // Into the job before its first instruction (no breakaway, its caps).
            if AssignProcessToJobObject(job.raw(), pi.hProcess) == 0 {
                let e = io::Error::last_os_error();
                TerminateProcess(pi.hProcess, 1);
                return Err(e);
            }
            job.hand_at_start(pi.hProcess);
            Ok(Spawned {
                process,
                pid: pi.dwProcessId,
                thread,
            })
        }
    }
}

/// The module's log, or NUL without one.
fn log_or_nul(log: Option<File>) -> io::Result<File> {
    match log {
        Some(f) => Ok(f),
        None => std::fs::OpenOptions::new().write(true).open("NUL"),
    }
}

/// An anonymous pipe, (read end, write end), neither end inheritable: whoever starts a child
/// makes its end so only for the start. Synchronous, as a child's stdio expects.
pub(crate) fn anonymous_pipe() -> io::Result<(File, File)> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::System::Pipes::CreatePipe;
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: 0,
    };
    let (mut read, mut write): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: out-pointers valid; each handle is owned by one File from here on.
    unsafe {
        if CreatePipe(&mut read, &mut write, &sa, 0) == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((
            File::from_raw_handle(read as _),
            File::from_raw_handle(write as _),
        ))
    }
}

/// A process started suspended in its container and job.
pub struct Spawned {
    pub process: Process,
    pub pid: u32,
    thread: Handle,
}

impl Spawned {
    /// Lets it run.
    pub fn resume(self) -> io::Result<(Process, u32)> {
        // SAFETY: the primary thread's handle from CreateProcessW.
        if unsafe { ResumeThread(self.thread.0) } == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        Ok((self.process, self.pid))
    }
}

/// One argument quoted as `CommandLineToArgvW` reads it back.
fn quote(arg: &str, out: &mut String) {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                out.push('"');
                slashes = 0;
                continue;
            }
            _ => {}
        }
        if c != '\\' {
            out.extend(std::iter::repeat_n('\\', slashes));
            slashes = 0;
            out.push(c);
        }
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
}

pub(crate) fn command_line(exe: &Path, args: &[String]) -> String {
    let mut s = String::new();
    quote(&exe.to_string_lossy(), &mut s);
    for a in args {
        s.push(' ');
        quote(a, &mut s);
    }
    s
}

/// The names a contained module gets from the hub's environment (#1466), matched without regard
/// to case. Everything else the hub has stays with the hub: a module's environment is this list
/// plus what the supervisor hands it (`HIDEOUT_PIPE` and the rest, §7.5).
const CONTAINED_ENV: &[&str] = &[
    // Where Windows is, and how a program is found and started.
    "SystemRoot",
    "windir",
    "SystemDrive",
    "ComSpec",
    "PATHEXT",
    "PATH",
    // Where temporary files go.
    "TEMP",
    "TMP",
    // The machine, for a runtime that sizes itself by it.
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "OS",
    // The system's program and data folders.
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "CommonProgramFiles(x86)",
    "CommonProgramW6432",
    "PUBLIC",
    "ALLUSERSPROFILE",
    // Who is signed in and where their folders are, for the system's folder lookups.
    "USERPROFILE",
    "LOCALAPPDATA",
    "APPDATA",
    "USERNAME",
    "USERDOMAIN",
    "COMPUTERNAME",
    "HOMEDRIVE",
    "HOMEPATH",
];

/// A contained module's environment: `hub`'s values for the names in [`CONTAINED_ENV`], then
/// `add`, which wins over a value of the same name. Sorted by name without regard to case, as
/// a Unicode environment block must be. Windows' per-drive entries (names starting with `=`)
/// are not on the list, so they are not passed.
///
/// Each name appears once: of hub names that differ only by case the first is kept, and so is
/// the first of two `add` entries. A pair that could not be one entry of the block is left
/// out: an empty name, a name holding `=` or NUL, or a value holding NUL.
fn contained_env(
    hub: impl IntoIterator<Item = (String, String)>,
    add: &[(&str, String)],
) -> Vec<(String, String)> {
    fn fits(k: &str, v: &str) -> bool {
        !k.is_empty() && !k.contains(['=', '\0']) && !v.contains('\0')
    }
    let mut vars: Vec<(String, String)> = Vec::new();
    let added = add.iter().map(|(k, v)| (k.to_string(), v.clone()));
    let kept = hub
        .into_iter()
        .filter(|(k, _)| CONTAINED_ENV.iter().any(|n| n.eq_ignore_ascii_case(k)));
    for (k, v) in added.chain(kept) {
        if fits(&k, &v) && !vars.iter().any(|(have, _)| have.eq_ignore_ascii_case(&k)) {
            vars.push((k, v));
        }
    }
    vars.sort_by_key(|(k, _)| k.to_uppercase());
    vars
}

/// `vars` as a UTF-16 environment block: `name=value` and a NUL for each, then one more NUL.
/// A block with no entries is two NULs.
pub(crate) fn env_block_of(vars: &[(String, String)]) -> Vec<u16> {
    let mut block = Vec::new();
    for (k, v) in vars {
        block.extend(format!("{k}={v}").encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

/// [`contained_env`] of the hub's own environment, as a UTF-16 block that ends with two NULs.
fn env_block(add: &[(&str, String)]) -> Vec<u16> {
    let hub = std::env::vars_os().map(|(k, v)| {
        (
            k.to_string_lossy().into_owned(),
            v.to_string_lossy().into_owned(),
        )
    });
    env_block_of(&contained_env(hub, add))
}

fn token_info(p: &Process, class: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<u64>> {
    // SAFETY: a process handle with query rights; the buffer is sized by the first call.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(p.raw(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = Handle(token);
        let mut len = 0u32;
        GetTokenInformation(token.0, class, std::ptr::null_mut(), 0, &mut len);
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        if GetTokenInformation(token.0, class, buf.as_mut_ptr().cast(), len, &mut len) == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(buf)
    }
}

/// Whether `p` runs in an AppContainer (its token's `TokenIsAppContainer`).
pub fn is_app_container(p: &Process) -> io::Result<bool> {
    Ok(token_info(p, TokenIsAppContainer)?[0] as u32 != 0)
}

/// The AppContainer SID `p` runs in, `None` outside one (a process taken back after a hub
/// restart keeps its container, and the new router pipe must let it in again).
pub fn container_sid(p: &Process) -> io::Result<Option<String>> {
    if !is_app_container(p)? {
        return Ok(None);
    }
    let buf = token_info(p, TokenAppContainerSid)?;
    // SAFETY: the buffer holds a TOKEN_APPCONTAINER_INFORMATION whose SID points inside it.
    unsafe {
        let info = &*(buf.as_ptr() as *const TOKEN_APPCONTAINER_INFORMATION);
        sid_string(info.TokenAppContainer).map(Some)
    }
}

/// The capability SIDs in `p`'s token.
pub fn capabilities(p: &Process) -> io::Result<Vec<String>> {
    let buf = token_info(p, TokenCapabilities)?;
    // SAFETY: the buffer holds a TOKEN_GROUPS of GroupCount entries.
    unsafe {
        let g = &*(buf.as_ptr() as *const TOKEN_GROUPS);
        let first = g.Groups.as_ptr();
        (0..g.GroupCount as usize)
            .map(|i| sid_string((*first.add(i)).Sid))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_profile_display_name_says_app_and_the_moniker_is_unchanged() {
        // Window-free: no profile is created here.
        assert_eq!(PROFILE_DISPLAY, "Hideout app");
        assert!(!PROFILE_DISPLAY.to_lowercase().contains("module"));
        // The moniker identifies existing profiles and their ACLs; it must not move.
        assert_eq!(profile_name("foxglove"), "hideout.foxglove");
    }

    #[test]
    fn names_and_command_lines() {
        assert_eq!(
            profile_name("foxglove.example-art"),
            "hideout.foxglove.example-art"
        );
        // Long ids that share their first 56 characters get two profiles (#1089 review).
        let a = format!("{}.a", "x".repeat(60));
        let b = format!("{}.b", "x".repeat(60));
        let (pa, pb) = (profile_name(&a), profile_name(&b));
        assert_ne!(pa, pb);
        assert!(pa.len() <= 64 && pb.len() <= 64, "{pa} {pb}");
        assert_eq!(pa, profile_name(&a), "the same id, the same profile");
        assert_eq!(profile_name("a.b"), "hideout.a.b");
        // A crafted 56-character id spelling a victim's hashed name in full is a plain name
        // that can't equal it: hashed names have `._`, which no id can (#1089 re-check).
        let victim = format!("v.{}", "y".repeat(70));
        let hashed = profile_name(&victim);
        assert_eq!(hashed.len(), 64);
        assert!(hashed.contains("._"), "{hashed}");
        let crafted = hashed.strip_prefix("hideout.").unwrap();
        assert!(
            !hideout_contract::module::id_grammar_ok(crafted),
            "{crafted}"
        );
        assert_ne!(profile_name(crafted), hashed);
        // And the old form's spelling (no underscore) is a valid id, plain, and differs.
        let old_form = crafted.replace("._", ".");
        assert!(hideout_contract::module::id_grammar_ok(&old_form));
        assert_eq!(profile_name(&old_form), format!("hideout.{old_form}"));
        assert_ne!(profile_name(&old_form), hashed);
        let c = command_line(
            Path::new(r"C:\a b\m.exe"),
            &["/c".into(), "say \"hi\"".into(), r"C:\x\".into(), "".into()],
        );
        assert_eq!(c, r#""C:\a b\m.exe" /c "say \"hi\"" C:\x\ """#);
    }

    #[test]
    fn the_environment_block_overrides_and_ends_twice() {
        let b = env_block(&[("HIDEOUT_PIPE", r"\\.\pipe\x".into())]);
        let s = String::from_utf16_lossy(&b);
        assert!(s.ends_with("\0\0"));
        assert_eq!(s.matches("HIDEOUT_PIPE=").count(), 1);
    }

    fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn contained_env_passes_each_name_once() {
        let hub = pairs(&[("Path", "first"), ("PATH", "second"), ("path", "third")]);
        assert_eq!(contained_env(hub, &[]), pairs(&[("Path", "first")]));
        assert_eq!(
            contained_env(vec![], &[("A", "1".into()), ("a", "2".into())]),
            pairs(&[("A", "1")])
        );
    }

    #[test]
    fn contained_env_leaves_out_a_pair_that_is_not_one_entry() {
        let hub = pairs(&[("TEMP", "a\0HIDEOUT_TOKEN=x"), ("USERNAME", "u")]);
        let add = [
            ("A=B", "1".to_string()),
            ("C\0D", "1".to_string()),
            ("", "1".to_string()),
            ("E", "1\0F=2".to_string()),
            ("G", "ok=fine".to_string()),
        ];
        assert_eq!(
            contained_env(hub, &add),
            pairs(&[("G", "ok=fine"), ("USERNAME", "u")])
        );
    }

    #[test]
    fn an_environment_block_ends_with_two_nuls() {
        assert_eq!(env_block_of(&[]), vec![0, 0]);
        let block = env_block_of(&pairs(&[("A", "1"), ("B", "")]));
        let want: Vec<u16> = "A=1\0B=\0\0".encode_utf16().collect();
        assert_eq!(block, want);
    }

    #[test]
    fn contained_env_keeps_only_listed_names() {
        let hub = pairs(&[
            ("SystemRoot", "w"),
            ("MY_API_KEY", "x"),
            ("CARGO_HOME", "x"),
            ("FOXGLOVE_APP_OK", "1"),
            ("=C:", "d"),
            ("=ExitCode", "00000000"),
        ]);
        assert_eq!(contained_env(hub, &[]), pairs(&[("SystemRoot", "w")]));
    }

    #[test]
    fn contained_env_matches_listed_names_in_any_case() {
        let hub = pairs(&[
            ("systemroot", "a"),
            ("Path", "b"),
            ("programfiles(X86)", "c"),
        ]);
        assert_eq!(
            contained_env(hub, &[]),
            pairs(&[
                ("Path", "b"),
                ("programfiles(X86)", "c"),
                ("systemroot", "a")
            ])
        );
    }

    #[test]
    fn contained_env_add_wins_over_the_hub() {
        let hub = pairs(&[("Temp", "hub"), ("USERNAME", "u")]);
        assert_eq!(
            contained_env(hub, &[("TEMP", "mine".into())]),
            pairs(&[("TEMP", "mine"), ("USERNAME", "u")])
        );
    }

    #[test]
    fn contained_env_takes_hideout_names_from_add_only() {
        let hub = pairs(&[
            ("HIDEOUT_TOKEN", "hub"),
            ("HIDEOUT_HOME", "hub"),
            ("HIDEOUT_DATA_ROOT", "hub"),
        ]);
        assert!(contained_env(hub.clone(), &[]).is_empty());
        assert_eq!(
            contained_env(hub.clone(), &[("HIDEOUT_TOKEN", "new".into())]),
            pairs(&[("HIDEOUT_TOKEN", "new")])
        );
        // The data root (contract v1.48) is the hub's `add` value, never the hub's own.
        assert_eq!(
            contained_env(hub, &[("HIDEOUT_DATA_ROOT", r"C:\h\app-data\x".into())]),
            pairs(&[("HIDEOUT_DATA_ROOT", r"C:\h\app-data\x")])
        );
    }

    #[test]
    fn contained_env_of_an_empty_hub_is_add_sorted() {
        let add = [
            ("HIDEOUT_PIPE", "p".to_string()),
            ("hideout_instance", "1".to_string()),
        ];
        assert_eq!(
            contained_env(Vec::new(), &add),
            pairs(&[("hideout_instance", "1"), ("HIDEOUT_PIPE", "p")])
        );
    }

    #[test]
    fn the_environment_block_has_no_unlisted_hub_name() {
        let b = env_block(&[("HIDEOUT_INSTANCE", "1".into())]);
        let s = String::from_utf16_lossy(&b);
        for entry in s.trim_end_matches('\0').split('\0') {
            let name = entry.split('=').next().unwrap();
            assert!(
                name == "HIDEOUT_INSTANCE"
                    || CONTAINED_ENV.iter().any(|n| n.eq_ignore_ascii_case(name)),
                "{name}"
            );
        }
    }
}
