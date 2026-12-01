// SPDX-License-Identifier: MIT
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, ERROR_SUCCESS, HANDLE};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    GetNamedSecurityInfoW, GetSecurityInfo, SetNamedSecurityInfoW, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    GetAce, GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetTokenInformation,
    TokenUser, ACCESS_ALLOWED_ACE, ACL, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SE_DACL_PROTECTED, TOKEN_QUERY,
    TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const INHERITED_ACE: u8 = 0x10;
const INHERIT_ONLY_ACE: u8 = 0x08;
/// SYSTEM and the built-in Administrators group.
const SYSTEM_SID: &str = "S-1-5-18";
const ADMINS_SID: &str = "S-1-5-32-544";

/// UTF-16 with a trailing NUL.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn wide_path(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// The current user's SID as a string (`S-1-5-21-...`), from the process token.
pub fn current_user_sid() -> io::Result<String> {
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0u32;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
        // u64 backing keeps the TOKEN_USER aligned.
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len);
        let result = if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            let user = &*(buf.as_ptr() as *const TOKEN_USER);
            sid_string(user.User.Sid)
        };
        CloseHandle(token);
        result
    }
}

unsafe fn sid_string(sid: *mut core::ffi::c_void) -> io::Result<String> {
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

/// A self-relative security descriptor, freed on drop.
pub struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    fn from_sddl(sddl: &str) -> io::Result<Descriptor> {
        let sddl = wide(sddl);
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

    /// Full access for the current user's SID only (protected, so nothing is inherited): pipes.
    pub fn current_user_only() -> io::Result<Descriptor> {
        Self::from_sddl(&format!("D:P(A;;GA;;;{})", current_user_sid()?))
    }

    /// Full access for the current user, SYSTEM and Administrators; protected, and inherited by
    /// files and folders created inside: the hub's config folder.
    pub fn private_tree() -> io::Result<Descriptor> {
        let me = current_user_sid()?;
        Self::from_sddl(&format!(
            "D:PAI(A;OICI;FA;;;{me})(A;OICI;FA;;;{SYSTEM_SID})(A;OICI;FA;;;{ADMINS_SID})"
        ))
    }

    /// [`Descriptor::current_user_only`] plus, for each AppContainer SID in `guests`, the
    /// client rights of [`PIPE_CLIENT_ACCESS`], and a Low mandatory label (no write up) so a
    /// Low-integrity AppContainer process may open it (contract §7.7). No guests: the current
    /// user only, with a Medium label (Windows' default floor, written out). A guest that isn't
    /// an AppContainer SID is refused.
    pub fn current_user_and(guests: &[String]) -> io::Result<Descriptor> {
        let mut sddl = format!("D:P(A;;GA;;;{})", current_user_sid()?);
        for g in guests {
            if !is_app_container_sid(g) {
                return Err(io::Error::other(format!("{g} is not an AppContainer SID")));
            }
            sddl.push_str(&format!("(A;;0x{PIPE_CLIENT_ACCESS:x};;;{g})"));
        }
        // With no guests, Windows' Medium floor, stated: applied to a pipe that had guests, it
        // takes the Low label off again.
        sddl.push_str(if guests.is_empty() {
            "S:(ML;;NW;;;ME)"
        } else {
            "S:(ML;;NW;;;LW)"
        });
        Self::from_sddl(&sddl)
    }

    /// A module's job (contract §7.9, #1516): the current user and SYSTEM alone, protected,
    /// under a mandatory label at the creator's level (Medium, or High when elevated) that lets
    /// nothing below it read, write or execute. A contained or Low-integrity process gets no
    /// right on the job, whatever it asks for on a handle it holds.
    pub fn job() -> io::Result<Descriptor> {
        let level = if own_peer()?.integrity >= HIGH_RID {
            "HI"
        } else {
            "ME"
        };
        Self::from_sddl(&format!(
            "D:P(A;;GA;;;{})(A;;GA;;;{SYSTEM_SID})S:(ML;;NWNRNX;;;{level})",
            current_user_sid()?
        ))
    }

    /// The pointer for `SECURITY_ATTRIBUTES::lpSecurityDescriptor`.
    pub fn as_ptr(&self) -> PSECURITY_DESCRIPTOR {
        self.0
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

/// What an AppContainer client gets on the router pipe: `FILE_GENERIC_READ`, and of
/// `FILE_GENERIC_WRITE` all but `FILE_APPEND_DATA`, which on a pipe is
/// `FILE_CREATE_PIPE_INSTANCE`: a contained module may connect, never serve an instance of the
/// hub's pipe to other modules. A client opens with exactly this (the SDK's `open_pipe`); one
/// asking `GENERIC_WRITE` is refused.
pub const PIPE_CLIENT_ACCESS: u32 = 0x0012_019B;

/// `S-1-15-2-…`: an AppContainer's SID (digits and dashes only, so it is safe in SDDL).
pub fn is_app_container_sid(s: &str) -> bool {
    s.strip_prefix("S-1-15-2-")
        .is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_digit() || c == '-'))
}

/// Sets the DACL and the mandatory label of the kernel object `handle` (opened with
/// `WRITE_DAC` and `WRITE_OWNER`, as a server pipe instance can be) to `sd`'s.
pub fn apply_to_handle(handle: std::os::windows::io::RawHandle, sd: &Descriptor) -> io::Result<()> {
    use windows_sys::Win32::Security::Authorization::{SetSecurityInfo, SE_KERNEL_OBJECT};
    use windows_sys::Win32::Security::{GetSecurityDescriptorSacl, LABEL_SECURITY_INFORMATION};
    unsafe {
        let (mut present, mut defaulted) = (0, 0);
        let mut dacl: *mut ACL = std::ptr::null_mut();
        if GetSecurityDescriptorDacl(sd.as_ptr(), &mut present, &mut dacl, &mut defaulted) == 0 {
            return Err(io::Error::last_os_error());
        }
        let (mut sacl_present, mut sacl_defaulted) = (0, 0);
        let mut sacl: *mut ACL = std::ptr::null_mut();
        if GetSecurityDescriptorSacl(
            sd.as_ptr(),
            &mut sacl_present,
            &mut sacl,
            &mut sacl_defaulted,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut what = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
        if sacl_present != 0 {
            what |= LABEL_SECURITY_INFORMATION;
        }
        let rc = SetSecurityInfo(
            handle as HANDLE,
            SE_KERNEL_OBJECT,
            what,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            dacl,
            if sacl_present != 0 {
                sacl
            } else {
                std::ptr::null_mut()
            },
        );
        if rc != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }
    }
    Ok(())
}

/// What the router knows of a pipe peer's process (contract §2.3, §7.7): its integrity level
/// (the RID: 0x1000 Low, 0x2000 Medium, 0x3000 High) and, in an AppContainer, its SID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub integrity: u32,
    pub app_container: Option<String>,
}

/// Medium integrity: a plain process of the signed-in user.
pub const MEDIUM_RID: u32 = 0x2000;
/// High integrity: an elevated process.
const HIGH_RID: u32 = 0x3000;

/// Reads process `pid`'s token: integrity level and AppContainer SID.
pub fn peer(pid: u32) -> io::Result<Peer> {
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return Err(io::Error::last_os_error());
        }
        let out = peer_of_process(p);
        CloseHandle(p);
        out
    }
}

/// [`peer`] for a process handle the caller already holds (opened with at least
/// `PROCESS_QUERY_LIMITED_INFORMATION`), so one handle can serve every check on a process and
/// the pid cannot be reused between them. The handle stays the caller's.
/// # Safety
/// `process` must be a valid process handle.
pub unsafe fn peer_of_process(process: HANDLE) -> io::Result<Peer> {
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        token_peer(token)
    }
}

/// [`peer`] for this process.
pub fn own_peer() -> io::Result<Peer> {
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        token_peer(token)
    }
}

/// Where this process makes named pipes and every other process opens them (contract §8.4,
/// v1.10, #1092): `None` outside an AppContainer (`\\.\pipe\` as ever); in one, its own
/// namespace, which it writes as `\\.\pipe\LOCAL\` and others reach as
/// `\\.\pipe\Sessions\<n>\AppContainerNamedObjects\<its SID>\` (this returns that path after
/// `\\.\pipe\`, without the trailing backslash). An AppContainer may make no pipe elsewhere.
pub fn own_pipe_namespace() -> io::Result<Option<String>> {
    use windows_sys::Win32::Security::Isolation::GetAppContainerNamedObjectPath;
    if own_peer()?.app_container.is_none() {
        return Ok(None);
    }
    let mut buf = vec![0u16; 512];
    let mut len = 0u32;
    // SAFETY: a buffer of the length given; null token and SID mean this process's own.
    let ok = unsafe {
        GetAppContainerNamedObjectPath(
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            buf.len() as u32,
            buf.as_mut_ptr(),
            &mut len,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let path = String::from_utf16_lossy(&buf[..n])
        .trim_matches('\\')
        .to_string();
    // Windows answers relative to this session (`AppContainerNamedObjects\<SID>`); other
    // processes reach it under `Sessions\<n>\`.
    if path.starts_with(r"Sessions\") {
        return Ok(Some(path));
    }
    Ok(Some(format!(r"Sessions\{}\{path}", own_session()?)))
}

/// This process's session id, from its token.
pub fn own_session() -> io::Result<u32> {
    use windows_sys::Win32::Security::TokenSessionId;
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut session = 0u32;
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenSessionId,
            (&mut session as *mut u32).cast(),
            4,
            &mut len,
        );
        let e = io::Error::last_os_error();
        CloseHandle(token);
        if ok == 0 {
            return Err(e);
        }
        Ok(session)
    }
}

/// Reads an open token (closed here): integrity level and AppContainer SID.
unsafe fn token_peer(token: HANDLE) -> io::Result<Peer> {
    use windows_sys::Win32::Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, TokenAppContainerSid, TokenIntegrityLevel,
        TokenIsAppContainer, TOKEN_APPCONTAINER_INFORMATION, TOKEN_INFORMATION_CLASS,
        TOKEN_MANDATORY_LABEL,
    };
    unsafe {
        let info = |class: TOKEN_INFORMATION_CLASS| -> io::Result<Vec<u64>> {
            let mut len = 0u32;
            GetTokenInformation(token, class, std::ptr::null_mut(), 0, &mut len);
            let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
            if GetTokenInformation(token, class, buf.as_mut_ptr().cast(), len, &mut len) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(buf)
        };
        let out = (|| {
            let label = info(TokenIntegrityLevel)?;
            let sid = (*(label.as_ptr() as *const TOKEN_MANDATORY_LABEL))
                .Label
                .Sid;
            let n = *GetSidSubAuthorityCount(sid);
            let integrity = *GetSidSubAuthority(sid, n.saturating_sub(1) as u32);
            let app_container = if info(TokenIsAppContainer)?[0] as u32 != 0 {
                let a = info(TokenAppContainerSid)?;
                let a = &*(a.as_ptr() as *const TOKEN_APPCONTAINER_INFORMATION);
                Some(sid_string(a.TokenAppContainer)?)
            } else {
                None
            };
            Ok(Peer {
                integrity,
                app_container,
            })
        })();
        CloseHandle(token);
        out
    }
}

/// Whether the router pipe admits `peer` (contract §2.3, §7.7): Medium integrity or above (the
/// user's own processes, as before), or an AppContainer the hub let in. A Low-integrity
/// process that isn't one of the hub's containers (a browser's or a PDF reader's sandbox)
/// is refused, though the pipe's Low label lets it open the pipe.
pub fn admits(peer: &Peer, guests: &[String]) -> bool {
    match &peer.app_container {
        Some(sid) => guests.iter().any(|g| g == sid),
        None => peer.integrity >= MEDIUM_RID,
    }
}

/// One ACE of a DACL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ace {
    /// True for an allow ACE, false for a deny (or any other kind).
    pub allow: bool,
    /// The trustee's SID string.
    pub sid: String,
    pub inherited: bool,
    /// True when the ACE applies to children only, not to the object itself.
    pub inherit_only: bool,
    /// The raw ACE type (0 allow, 1 deny; anything else is a callback, object or other kind whose
    /// conditions are not read here).
    pub kind: u8,
    /// The ACE's access mask (file-object rights, plus the generic bits as stored).
    pub mask: u32,
}

/// A DACL as read from a file or folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dacl {
    /// True when the DACL does not inherit from the parent.
    pub protected: bool,
    pub aces: Vec<Ace>,
}

/// Opens `path` itself for reading its security (a link or placeholder is not followed).
fn open_no_follow(path: &Path) -> io::Result<HANDLE> {
    let p = wide_path(path);
    // READ_CONTROL = 0x20000.
    let h = unsafe {
        CreateFileW(
            p.as_ptr(),
            0x2_0000,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if h as isize == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(h)
}

/// [`dacl`] of the entry itself: a junction, symlink or placeholder is read, not followed.
pub fn dacl_no_follow(path: &Path) -> io::Result<Dacl> {
    dacl_with(path, true)
}

/// [`owner`] of the entry itself (not followed).
pub fn owner_no_follow(path: &Path) -> io::Result<String> {
    owner_with(path, true)
}

/// Reads the DACL of a file or folder. A missing (null) DACL, which grants everyone, is an error.
pub fn dacl(path: &Path) -> io::Result<Dacl> {
    dacl_with(path, false)
}

fn dacl_with(path: &Path, no_follow: bool) -> io::Result<Dacl> {
    let p = wide_path(path);
    unsafe {
        let mut acl: *mut ACL = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let rc = if no_follow {
            let h = open_no_follow(path)?;
            let rc = GetSecurityInfo(
                h,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut acl,
                std::ptr::null_mut(),
                &mut sd,
            );
            CloseHandle(h);
            rc
        } else {
            GetNamedSecurityInfoW(
                p.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut acl,
                std::ptr::null_mut(),
                &mut sd,
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }
        let out = (|| {
            if acl.is_null() {
                return Err(io::Error::other("null DACL (grants everyone)"));
            }
            let mut control = 0u16;
            let mut rev = 0u32;
            if GetSecurityDescriptorControl(sd, &mut control, &mut rev) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut aces = Vec::new();
            for i in 0..(*acl).AceCount as u32 {
                let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
                if GetAce(acl, i, &mut ace) == 0 {
                    return Err(io::Error::last_os_error());
                }
                let ace = &*(ace as *const ACCESS_ALLOWED_ACE);
                // Allow (0) and deny (1) ACEs share this layout; others carry no plain SID.
                let kind = ace.Header.AceType;
                let sid = if kind <= 1 {
                    sid_string(std::ptr::addr_of!(ace.SidStart) as *mut _)?
                } else {
                    String::from("?")
                };
                aces.push(Ace {
                    allow: kind == 0,
                    sid,
                    inherited: ace.Header.AceFlags & INHERITED_ACE != 0,
                    inherit_only: ace.Header.AceFlags & INHERIT_ONLY_ACE != 0,
                    kind,
                    mask: ace.Mask,
                });
            }
            Ok(Dacl {
                protected: control & SE_DACL_PROTECTED != 0,
                aces,
            })
        })();
        LocalFree(sd.cast());
        out
    }
}

/// The owner of a file or folder, as a SID string.
pub fn owner(path: &Path) -> io::Result<String> {
    owner_with(path, false)
}

fn owner_with(path: &Path, no_follow: bool) -> io::Result<String> {
    let p = wide_path(path);
    unsafe {
        let mut owner: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let rc = if no_follow {
            let h = open_no_follow(path)?;
            let rc = GetSecurityInfo(
                h,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut sd,
            );
            CloseHandle(h);
            rc
        } else {
            GetNamedSecurityInfoW(
                p.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut sd,
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }
        let out = if owner.is_null() {
            Err(io::Error::other("no owner"))
        } else {
            sid_string(owner)
        };
        LocalFree(sd.cast());
        out
    }
}

/// True when the DACL is protected and holds exactly an own allow for each of `sids`.
fn is_exactly(d: &Dacl, sids: &[&str]) -> bool {
    d.protected
        && d.aces.len() == sids.len()
        && d.aces.iter().all(|a| a.allow && !a.inherited)
        && sids.iter().all(|s| d.aces.iter().any(|a| a.sid == *s))
}

/// Makes `dir` private: a protected DACL of the current user, SYSTEM and Administrators, inherited
/// by what it holds (existing children that inherit are updated by Windows). Returns `true` when
/// the folder had to be changed, `false` when it already was private. A folder that does not
/// exist is an error.
pub fn ensure_private_dir(dir: &Path) -> io::Result<bool> {
    let me = current_user_sid()?;
    if let Ok(d) = dacl(dir) {
        if is_exactly(&d, &[&me, SYSTEM_SID, ADMINS_SID]) {
            return Ok(false);
        }
    }
    let sd = Descriptor::private_tree()?;
    let p = wide_path(dir);
    unsafe {
        let mut present = 0;
        let mut defaulted = 0;
        let mut acl: *mut ACL = std::ptr::null_mut();
        if GetSecurityDescriptorDacl(sd.as_ptr(), &mut present, &mut acl, &mut defaulted) == 0 {
            return Err(io::Error::last_os_error());
        }
        let rc = SetNamedSecurityInfoW(
            p.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            acl,
            std::ptr::null_mut(),
        );
        if rc != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }
    }
    Ok(true)
}

/// Like `create_dir_all`, but a folder that did not exist is made private on creation.
/// An existing folder is left alone (the hub fixes its root once, at start, with
/// [`ensure_private_dir`]).
pub fn create_private_dir_all(dir: &Path) -> io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    ensure_private_dir(dir).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        let d =
            crate::scratch::temp_dir().join(format!("hideout-acl-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn assert_private(d: &Dacl) {
        let me = current_user_sid().unwrap();
        assert!(d.protected, "no inherited ACEs from the parent");
        assert_eq!(d.aces.len(), 3, "{:?}", d.aces);
        for sid in [me.as_str(), SYSTEM_SID, ADMINS_SID] {
            assert!(
                d.aces
                    .iter()
                    .any(|a| a.sid == sid && a.allow && !a.inherited),
                "allow for {sid}: {:?}",
                d.aces
            );
        }
        // Never Users (BU), Everyone (WD) or Authenticated Users (AU).
        for sid in ["S-1-5-32-545", "S-1-1-0", "S-1-5-11"] {
            assert!(d.aces.iter().all(|a| a.sid != sid), "{sid} present");
        }
    }

    #[test]
    fn created_dir_is_private_and_children_inherit() {
        let root = temp("new");
        let dir = root.join("a").join("b");
        create_private_dir_all(&dir).unwrap();
        assert_private(&dacl(&dir).unwrap());
        // Files and folders made inside carry the same three ACEs (inherited).
        let f = dir.join("inventory.json");
        std::fs::write(&f, "{}").unwrap();
        let sub = dir.join("logs");
        std::fs::create_dir(&sub).unwrap();
        for p in [&f, &sub] {
            let d = dacl(p).unwrap();
            assert_eq!(d.aces.len(), 3, "{p:?}: {:?}", d.aces);
            assert!(d.aces.iter().all(|a| a.allow && a.inherited));
        }
        assert!(!ensure_private_dir(&dir).unwrap(), "already private");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn existing_dir_with_inherited_aces_is_fixed_once() {
        let dir = temp("old");
        // A plain create_dir_all inherits whatever the temp folder grants.
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("hideout.toml");
        std::fs::write(&f, "").unwrap();
        assert!(!dacl(&dir).unwrap().protected);

        assert!(ensure_private_dir(&dir).unwrap(), "changed");
        assert_private(&dacl(&dir).unwrap());
        // The existing file picked up the new ACEs, none left from the old parent.
        let d = dacl(&f).unwrap();
        assert_eq!(d.aces.len(), 3, "{:?}", d.aces);
        assert!(
            !ensure_private_dir(&dir).unwrap(),
            "second start: nothing to do"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_app_container_sids_are_pipe_guests() {
        assert!(is_app_container_sid("S-1-15-2-1-2-3"));
        for bad in ["S-1-5-18", "S-1-15-2-", "S-1-15-2-1)(A;;GA;;;WD", "WD"] {
            assert!(!is_app_container_sid(bad), "{bad}");
            assert!(Descriptor::current_user_and(&[bad.to_string()]).is_err());
        }
        // No create-instance right for a guest.
        assert_eq!(PIPE_CLIENT_ACCESS & 0x4, 0);
        assert!(Descriptor::current_user_and(&[]).is_ok());
        assert!(Descriptor::current_user_and(&["S-1-15-2-1-2-3".into()]).is_ok());
    }

    /// Sets `sddl`'s DACL (protected) on `path` the way any process of the owner can.
    fn set_dacl(path: &Path, sddl: &str) -> io::Result<()> {
        let sd = Descriptor::from_sddl(sddl)?;
        let mut present = 0;
        let mut defaulted = 0;
        let mut acl: *mut ACL = std::ptr::null_mut();
        let mut w = wide_path(path);
        unsafe {
            if GetSecurityDescriptorDacl(sd.as_ptr(), &mut present, &mut acl, &mut defaulted) == 0 {
                return Err(io::Error::last_os_error());
            }
            let rc = SetNamedSecurityInfoW(
                w.as_mut_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                acl,
                std::ptr::null_mut(),
            );
            if rc != ERROR_SUCCESS {
                return Err(io::Error::from_raw_os_error(rc as i32));
            }
        }
        Ok(())
    }

    /// #1181, the finding in a test: under one user token a DACL cannot keep a module (a job
    /// member running as the user) out of `inventory.json`. A deny or read-only ACE for the
    /// user stops a plain write, but the owner holds WRITE_DAC implicitly, so any process of
    /// the user takes the ACE off and writes. The hub and a module are the same principal here.
    #[test]
    fn same_user_dacl_does_not_keep_the_owner_out() {
        let dir = temp("owner");
        create_private_dir_all(&dir).unwrap();
        let f = dir.join("inventory.json");
        std::fs::write(&f, "{}").unwrap();
        let me = current_user_sid().unwrap();

        // Read-only for the user: a plain write is refused...
        set_dacl(&f, &format!("D:P(A;;FR;;;{me})(D;;FW;;;{me})")).unwrap();
        assert!(
            std::fs::write(&f, "{\"edited\":1}").is_err(),
            "the ACE does bite a plain write"
        );

        // ...and the same user (a module in a job, not in an AppContainer) undoes it.
        set_dacl(&f, &format!("D:P(A;;FA;;;{me})")).unwrap();
        std::fs::write(&f, "{\"edited\":1}").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "{\"edited\":1}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_dir_is_an_error() {
        assert!(ensure_private_dir(&temp("missing")).is_err());
    }
}
