//! The local API's named pipe on Windows: `\\.\pipe\foxglove-<user>`.
//!
//! - Only the current user (and SYSTEM) can open it: the pipe's DACL grants the owner, nobody
//!   else, and remote clients are rejected.
//! - The first instance is created with FILE_FLAG_FIRST_PIPE_INSTANCE, so if another process
//!   already squats on the name, [`listen`] fails instead of serving next to it.
//! - Overlapped I/O, so one connection reads and writes at the same time (events go out while
//!   a read is pending). Nothing polls: a waiting listener or reader sleeps in the kernel.

use std::io::{self, BufReader, Read, Write};
use std::sync::Arc;

use hideout_tool_id::{PeerLookup, SystemLookup};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_BROKEN_PIPE, ERROR_IO_PENDING,
    ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES,
    PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::CreateEventW;
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

/// The pipe's name for the current user. `FOXGLOVE_PIPE` may name a lab copy's own pipe, the
/// default name plus a folder suffix (`foxglove-<user>.<hex>`, G2): anything else is ignored, so
/// the variable can't point a copy at another program's pipe or at the plain default.
pub fn name() -> String {
    pick(std::env::var("FOXGLOVE_PIPE").ok().as_deref())
}

fn default_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    let user: String = user
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    format!(r"\\.\pipe\foxglove-{user}")
}

fn pick(asked: Option<&str>) -> String {
    let default = default_name();
    match asked {
        Some(a) => match a.strip_prefix(&format!("{default}.")) {
            Some(rest) if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric()) => {
                a.to_string()
            }
            _ => default,
        },
        None => default,
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

struct Handle(HANDLE);
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// An owner-only security descriptor: Owner Rights and SYSTEM get full access, nobody else.
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    fn owner_only() -> io::Result<Descriptor> {
        let sddl = wide("D:P(A;;GA;;;OW)(A;;GA;;;SY)");
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut sd,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Descriptor(sd))
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

fn create(name: &[u16], first: bool, sd: &Descriptor) -> io::Result<Handle> {
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: 0,
    };
    let flags = PIPE_ACCESS_DUPLEX
        | FILE_FLAG_OVERLAPPED
        | if first {
            FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            0
        };
    let h = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            flags,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            64 * 1024,
            64 * 1024,
            0,
            &sa,
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(Handle(h))
}

/// One overlapped operation, waited for on its own event.
fn overlapped(h: &Handle, op: impl FnOnce(*mut OVERLAPPED) -> i32) -> io::Result<u32> {
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    let event = Handle(event);
    let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
    ov.hEvent = event.0;
    if op(&mut ov) == 0 {
        let err = unsafe { GetLastError() };
        if err != ERROR_IO_PENDING {
            return Err(io::Error::from_raw_os_error(err as i32));
        }
    }
    let mut n = 0u32;
    if unsafe { GetOverlappedResult(h.0, &ov, &mut n, 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(n)
}

#[derive(Clone)]
struct Conn(Arc<Handle>);

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = buf.len().min(u32::MAX as usize) as u32;
        match overlapped(&self.0, |ov| unsafe {
            ReadFile(self.0 .0, buf.as_mut_ptr(), len, std::ptr::null_mut(), ov)
        }) {
            Ok(n) => Ok(n as usize),
            Err(e) if e.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) => Ok(0),
            Err(e) => Err(e),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let len = buf.len().min(u32::MAX as usize) as u32;
        overlapped(&self.0, |ov| unsafe {
            WriteFile(self.0 .0, buf.as_ptr(), len, std::ptr::null_mut(), ov)
        })
        .map(|n| n as usize)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Serves the pipe forever: each client gets its own thread running [`crate::serve`] with a
/// fresh [`crate::Context`] from `context`. Returns only on a setup error (for example, another
/// process already owns the name).
///
/// `own_name_only` (#1528): a lab or test run serves only a name of its own
/// (`FOXGLOVE_PIPE`, which the lab's start gives every run), never the user's. Without one it
/// serves nothing and answers [`NOT_OWN_NAME`], before any pipe is made.
pub fn listen(
    own_name_only: bool,
    context: impl Fn() -> crate::Context + Send + Sync + 'static,
) -> io::Result<()> {
    let name = name();
    if !may_serve(own_name_only, &name, &default_name()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            NOT_OWN_NAME,
        ));
    }
    listen_on(&name, context)
}

/// What [`listen`] answers to a lab or test run that has no name of its own.
pub const NOT_OWN_NAME: &str = "a lab or test run serves only its own name";

/// The name this run may serve or ask: [`name`], or `None` for a lab or test run
/// (`own_name_only`) that was given no name of its own, which leaves the user's name alone.
pub fn own_name(own_name_only: bool) -> Option<String> {
    let name = name();
    may_serve(own_name_only, &name, &default_name()).then_some(name)
}

/// Whether a run may serve `name`: every run but a lab or test run (`own_name_only`) may serve
/// the user's own name (`default`).
pub fn may_serve(own_name_only: bool, name: &str, default: &str) -> bool {
    !own_name_only || !name.eq_ignore_ascii_case(default)
}

fn listen_on(
    name: &str,
    context: impl Fn() -> crate::Context + Send + Sync + 'static,
) -> io::Result<()> {
    let name = wide(name);
    let sd = Descriptor::owner_only()?;
    let context = Arc::new(context);
    let mut first = true;
    loop {
        let pipe = create(&name, first, &sd)?;
        first = false;
        let connected = overlapped(&pipe, |ov| unsafe { ConnectNamedPipe(pipe.0, ov) });
        match connected {
            Ok(_) => {}
            // A client that connected between create and ConnectNamedPipe.
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32) => {}
            Err(_) => continue,
        }
        let mut pid = 0u32;
        // SAFETY: a connected pipe instance owned by `pipe`.
        let known = unsafe { GetNamedPipeClientProcessId(pipe.0, &mut pid) } != 0;
        // The client's process is opened now, as the connection is accepted: what is read about
        // it later is read through this handle.
        let hold = known.then(|| SystemLookup.open(pid));
        let conn = Conn(Arc::new(pipe));
        let ctx = context();
        let _ = std::thread::Builder::new()
            .name("plugin-host-client".into())
            .spawn(move || {
                crate::set_peer_pid(known.then_some(pid));
                crate::set_peer_hold(hold);
                crate::set_closer(Some(closer_for(&conn.0)));
                let _ = crate::serve(BufReader::new(conn.clone()), conn, ctx);
            });
    }
}

/// Ends one connection: the client is disconnected and the pending read and write fail. Holds
/// the pipe weakly, so a [`crate::Closer`] kept by the app doesn't keep the pipe open.
fn closer_for(pipe: &Arc<Handle>) -> crate::Closer {
    let pipe = Arc::downgrade(pipe);
    crate::Closer::new(move || {
        if let Some(h) = pipe.upgrade() {
            // SAFETY: the pipe handle stays open while `h` is held.
            unsafe {
                DisconnectNamedPipe(h.0);
                CancelIoEx(h.0, std::ptr::null());
            }
        }
    })
}

/// Opens the pipe as a client (foxglove-cli, tests). Plain synchronous I/O is enough for
/// request-then-response use.
pub fn connect() -> io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(name())
}

#[cfg(test)]
mod tests {
    /// A lab or test run never serves the user's own name (#1528); a normal run is unchanged.
    #[test]
    fn a_lab_run_serves_only_a_name_of_its_own() {
        let d = super::default_name();
        assert!(super::may_serve(false, &d, &d));
        assert!(!super::may_serve(true, &d, &d));
        assert!(!super::may_serve(true, &d.to_uppercase(), &d));
        let own = format!("{d}.0123abcd");
        assert_eq!(super::pick(Some(&own)), own);
        assert!(super::may_serve(true, &own, &d));
        // Asked before any pipe is made.
        let src = include_str!("pipe.rs");
        let body = &src[src.find("pub fn listen(").unwrap()..];
        assert!(body.find("may_serve(own_name_only").unwrap() < body.find("listen_on(").unwrap());
    }

    #[test]
    fn foxglove_pipe_env_takes_only_a_suffixed_own_name() {
        let d = super::default_name();
        assert!(d.starts_with(r"\\.\pipe\foxglove-"));
        assert_eq!(super::pick(None), d);
        let ok = format!("{d}.0123456789abcdef");
        assert_eq!(super::pick(Some(&ok)), ok);
        for bad in [
            d.clone(),
            format!("{d}."),
            r"\\.\pipe\hideout-x.1".to_string(),
            format!("{d}.a\\b"),
        ] {
            assert_eq!(super::pick(Some(&bad)), d, "{bad}");
        }
    }

    use super::*;
    use std::io::BufRead;

    #[test]
    fn serves_a_client_over_the_pipe() {
        let name = format!(r"\\.\pipe\foxglove-test-{}", std::process::id());
        let listen_name = name.clone();
        std::thread::spawn(move || {
            let r = listen_on(&listen_name, || crate::Context {
                facts: foxglove_devices::facts::Facts::default(),
                devices: Arc::new(crate::NoDevices),
                client: crate::Client::Plugin(vec![]),
                app_version: "test".into(),
                limits: crate::Limits::default(),
                denial: None,
            });
            panic!("listen ended: {r:?}");
        });
        let mut client = None;
        for _ in 0..200 {
            if let Ok(c) = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&name)
            {
                client = Some(c);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut client = client.expect("the pipe comes up");
        writeln!(client, r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"api":"1.0","client":{{"name":"t","version":"1"}}}}}}"#).unwrap();
        writeln!(client, r#"{{"jsonrpc":"2.0","id":2,"method":"ping"}}"#).unwrap();
        let mut lines = io::BufReader::new(client).lines();
        let first: serde_json::Value =
            serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(first["result"]["app"], "test");
        let second: serde_json::Value =
            serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(second["id"], 2);
        assert!(
            listen_on(&name, || unreachable!()).is_err(),
            "a squatted name is refused"
        );
    }

    /// The approver is told the app file of the process that connected (this test program), and
    /// can end that connection while the host waits to read from it.
    #[test]
    fn the_approver_gets_the_app_file_and_can_end_the_connection() {
        let name = format!(r"\\.\pipe\foxglove-test-id-{}", std::process::id());
        let listen_name = name.clone();
        let (seen, got) = std::sync::mpsc::channel();
        let seen = std::sync::Mutex::new(seen);
        let approve: crate::Approve = Arc::new(move |_, _| {
            let id = crate::peer_identity();
            let closer = crate::closer();
            seen.lock().unwrap().send((id, closer)).unwrap();
            vec![]
        });
        std::thread::spawn(move || {
            let r = listen_on(&listen_name, move || crate::Context {
                facts: foxglove_devices::facts::Facts::default(),
                devices: Arc::new(crate::NoDevices),
                client: crate::Client::Tool(approve.clone()),
                app_version: "test".into(),
                limits: crate::Limits::default(),
                denial: None,
            });
            panic!("listen ended: {r:?}");
        });
        let mut client = None;
        for _ in 0..200 {
            if let Ok(c) = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&name)
            {
                client = Some(c);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut client = client.expect("the pipe comes up");
        writeln!(client, r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"api":"1.0","client":{{"name":"t","version":"1"}}}}}}"#).unwrap();
        let (id, closer) = got
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("the approver ran");
        let id = id.expect("this program's file is told");
        let own = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
        let own = own.to_string_lossy();
        assert!(
            id.image_path
                .eq_ignore_ascii_case(own.trim_start_matches(r"\\?\")),
            "{} is not {own}",
            id.image_path
        );
        assert_eq!(id.image_sha256.len(), 64);
        let mut lines = io::BufReader::new(client.try_clone().unwrap()).lines();
        assert!(lines.next().unwrap().unwrap().contains("\"id\":1"));
        let closer = closer.expect("a pipe connection can be ended");
        assert!(!closer.ended());
        closer.close();
        // The client's end is over: nothing more is read, and a call is not answered.
        let _ = writeln!(client, r#"{{"jsonrpc":"2.0","id":2,"method":"ping"}}"#);
        assert!(!matches!(lines.next(), Some(Ok(_))));
        for _ in 0..500 {
            if closer.ended() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(closer.ended(), "the host's side ended too");
    }

    /// Opens `name` read/write as this thread, impersonating this process's own token lowered to
    /// low integrity (a browser or other sandboxed process of the same user): the OS error, or
    /// `None` when it opened.
    fn open_at_low_integrity(name: &str) -> Option<u32> {
        use windows_sys::Win32::Foundation::{
            GetLastError, LocalFree, GENERIC_READ, GENERIC_WRITE,
        };
        use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
        use windows_sys::Win32::Security::{
            DuplicateTokenEx, GetLengthSid, RevertToSelf, SecurityImpersonation,
            SetTokenInformation, TokenImpersonation, TokenIntegrityLevel, SID_AND_ATTRIBUTES,
            TOKEN_ADJUST_DEFAULT, TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_MANDATORY_LABEL,
            TOKEN_QUERY,
        };
        use windows_sys::Win32::Storage::FileSystem::{CreateFileW, OPEN_EXISTING};
        use windows_sys::Win32::System::Threading::{
            GetCurrentProcess, OpenProcessToken, SetThreadToken,
        };
        unsafe {
            let mut own: HANDLE = std::ptr::null_mut();
            assert_ne!(
                OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE | TOKEN_QUERY, &mut own),
                0
            );
            let own = Handle(own);
            let mut low: HANDLE = std::ptr::null_mut();
            assert_ne!(
                DuplicateTokenEx(
                    own.0,
                    TOKEN_IMPERSONATE | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT,
                    std::ptr::null(),
                    SecurityImpersonation,
                    TokenImpersonation,
                    &mut low,
                ),
                0
            );
            let low = Handle(low);
            let mut sid = std::ptr::null_mut();
            assert_ne!(
                ConvertStringSidToSidW(wide("S-1-16-4096").as_ptr(), &mut sid),
                0
            );
            let label = TOKEN_MANDATORY_LABEL {
                Label: SID_AND_ATTRIBUTES {
                    Sid: sid,
                    // SE_GROUP_INTEGRITY
                    Attributes: 0x20,
                },
            };
            let set = SetTokenInformation(
                low.0,
                TokenIntegrityLevel,
                &label as *const _ as *const _,
                std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32 + GetLengthSid(sid),
            );
            LocalFree(sid);
            assert_ne!(set, 0, "lowering the token");
            assert_ne!(SetThreadToken(std::ptr::null(), low.0), 0);
            let h = CreateFileW(
                wide(name).as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            );
            let err = GetLastError();
            RevertToSelf();
            if h == INVALID_HANDLE_VALUE {
                Some(err)
            } else {
                drop(Handle(h));
                None
            }
        }
    }

    /// #1142: the pipe admits this user's own processes only, and not their sandboxed ones: a
    /// low-integrity client (a browser tab's process, say) can't open it, so a grant like
    /// `wallpaper.control` never reaches one.
    #[test]
    fn a_low_integrity_process_of_the_same_user_is_refused() {
        let name = format!(r"\\.\pipe\foxglove-test-low-{}", std::process::id());
        let sd = Descriptor::owner_only().unwrap();
        let _a = create(&wide(&name), true, &sd).unwrap();
        let _b = create(&wide(&name), false, &sd).unwrap();
        let err = std::thread::spawn({
            let name = name.clone();
            move || open_at_low_integrity(&name)
        })
        .join()
        .unwrap();
        assert_eq!(
            err,
            Some(windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED),
            "low integrity is refused"
        );
        assert!(
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&name)
                .is_ok(),
            "the same user at its own level opens it"
        );
    }
}
