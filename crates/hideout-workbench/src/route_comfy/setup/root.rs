//! Where the pinned copy may be put, and whether that place is safe (G4f; the same rules as
//! `tools\comfyui-install.ps1`: `Assert-RootOk`, `Assert-Confined`, `Get-ChainProblems`,
//! `Get-MoveText`).
//!
//! The Workbench never changes a folder's access list. It only reads it, and refuses with a plain
//! next step when the place is not one it can trust:
//!
//! - [`Roots::confined`]: the pin's folders must be exactly the two this install may use
//!   ([`ROOT`] and [`MODELS`]), absolute, outside AppData; a pin edited to point elsewhere is
//!   refused before anything is read or written. Tests use [`Roots::scratch`], which works only
//!   when `FOXGLOVE_TEST_MODE` is set (the script's own default-deny).
//! - [`judge`]: a pure function over what was read about every folder from the drive root down to
//!   the install folder. It refuses a junction or link, a folder owned by another account, a folder
//!   above the install folder that another account can delete, rename or re-permission (Windows
//!   renames a locked folder through its parent, so locking the leaf alone does not keep a planted
//!   program out), and an install folder whose own access list is not closed to everyone else.
//! - [`Chain`]: how the facts are read. [`RealChain`] is a read-only inspection (owner, access
//!   list, link attribute); tests use a fake. Nothing here writes, and a reading that can't be made
//!   is a refusal, never a pass.

use std::path::{Path, PathBuf};

use crate::route_comfy::pin::{Pin, MODELS, ROOT};

/// Delete, DeleteChild, ChangePermissions, TakeOwnership, GenericAll: what another account must not
/// hold on a folder above the install folder (the script's `$HazardMask`).
pub const HAZARD_MASK: u32 = 0x10000 | 0x40 | 0x40000 | 0x80000 | 0x1000_0000;

/// The accounts that may hold rights on the path: the user, SYSTEM, Administrators and
/// TrustedInstaller (the script's `Get-TrustedSids`).
pub const SID_SYSTEM: &str = "S-1-5-18";
pub const SID_ADMINS: &str = "S-1-5-32-544";
pub const SID_TRUSTED_INSTALLER: &str =
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

/// The folders this install works in. Made only by [`Roots::confined`] or [`Roots::scratch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roots {
    root: PathBuf,
    models: PathBuf,
}

/// Why a folder is refused. `diag` is for the log; [`Refusal::next_step`] says what to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The pin names a folder this install may not use (or it is not a plain absolute folder).
    NotAllowed(&'static str),
    /// A folder on the way is a junction, a link or owned by another account.
    Hard(Vec<String>),
    /// Another account can delete, rename or re-permission a folder above the install folder.
    Above(Vec<String>),
    /// The install folder's access list lets other accounts write to it.
    NotLocked,
    /// The folders could not be read, so nothing is assumed.
    Unreadable,
    /// A program this install would run (uv, or the Python it makes the environment from), or a
    /// folder it sits in, can be changed by another account.
    Tool(Vec<String>),
    /// Something already inside the install folder is a link, is owned by another account, or
    /// lets another account change it: nothing there is trusted.
    Inside(Vec<String>),
}

impl Refusal {
    /// A log line: names the problem folders, never anything from the user.
    pub fn diag(&self) -> String {
        match self {
            Refusal::NotAllowed(what) => format!("install folder refused: {what}"),
            Refusal::Hard(v) => format!("install folder refused: {}", v.join("; ")),
            Refusal::Above(v) => format!("install folder refused: {}", v.join("; ")),
            Refusal::NotLocked => "install folder refused: other accounts can write to it".into(),
            Refusal::Unreadable => "install folder refused: its access lists can't be read".into(),
            Refusal::Tool(v) => format!("a program refused: {}", v.join("; ")),
            Refusal::Inside(v) => format!("install folder refused: {}", v.join("; ")),
        }
    }

    /// What to do next, in plain words (the script's `Get-MoveText` and `Q-D0` line, without the
    /// words the user doesn't know). Nothing was changed.
    pub fn next_step(&self) -> &'static str {
        match self {
            Refusal::NotAllowed(_) => "Restore the shipped settings for the picture and video maker, then press Set up again.",
            Refusal::Hard(_) | Refusal::Above(_) => "Move the install folder somewhere only you and Windows can change (a folder inside your own user folder), or have an administrator remove other accounts' rights to delete or rename the folders above it. Then press Set up again.",
            Refusal::NotLocked => "The install folder has to be closed to other accounts first. That is a change to this PC's security that needs your own yes. Ask for it, then press Set up again.",
            Refusal::Unreadable => "Close other programs that may be using the folder, then press Set up again.",
            Refusal::Tool(_) => "A program that setting up has to run (or the folder it is in) can be changed by other accounts on this PC, so it isn't used. Install uv and Python for all users in a folder only you, Windows and administrators can change, then press Set up again.",
            Refusal::Inside(_) => "Something already in the install folder isn't yours alone: it is a link, or other accounts can change it. Nothing was touched. Remove the folder's contents yourself, or have an administrator fix who can change them, then press Set up again.",
        }
    }
}

/// What was read about one folder on the way (the script's `Get-ChainFacts` row).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    pub path: String,
    pub exists: bool,
    pub reparse: bool,
    pub owner: String,
    pub owner_trusted: bool,
    /// Accounts that are not trusted and the rights they hold ON this folder (not inherit-only).
    pub others: Vec<Other>,
    /// Only read for the last folder: its access list is protected from inheritance and names only
    /// trusted accounts.
    pub locked: bool,
}

/// An account that is not trusted, and its rights on one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Other {
    pub name: String,
    pub mask: u32,
}

/// How the facts are read.
pub trait Chain {
    /// One fact for each folder from the drive root down to `root`, the root last; `None` when it
    /// can't be read.
    fn facts(&self, root: &Path) -> Option<Vec<Fact>>;

    /// One fact for each file and folder under `root` (not `root` itself), never entering a link
    /// (a link is a fact with `reparse`); `None` when it can't be read or there are too many.
    /// A fake with nothing in it is `Some(vec![])`.
    fn subtree(&self, _root: &Path) -> Option<Vec<Fact>> {
        Some(Vec::new())
    }
}

/// What another account must not hold on a program or the folder it is in: write data / add file,
/// append / add folder, write extended attributes, delete child, delete, change permissions, take
/// ownership, generic write, generic all.
pub const WRITE_MASK: u32 =
    0x2 | 0x4 | 0x10 | 0x40 | 0x10000 | 0x40000 | 0x80000 | 0x4000_0000 | 0x1000_0000;

/// The problems of a path to a program (the last fact is the file): a link or a foreign owner
/// anywhere; another account able to delete, rename or re-permission any folder above; another
/// account able to write the file or the folder it sits in (where its libraries are).
pub fn tool_problems(facts: &[Fact]) -> Vec<String> {
    let mut out = problems(facts);
    let mut all = std::mem::take(&mut out.hard);
    all.append(&mut out.above);
    let n = facts.len();
    for (i, f) in facts.iter().enumerate() {
        if !f.exists {
            all.push(format!("{} is not there", f.path));
            continue;
        }
        // The file itself and the folder it sits in.
        if i + 2 >= n {
            for o in &f.others {
                if o.mask & WRITE_MASK != 0 {
                    all.push(format!("{} lets {} change it", f.path, o.name));
                }
            }
        }
    }
    all
}

/// Judges a program's path: `Ok` only when it was read and nothing is wrong ([`tool_problems`]).
pub fn judge_tool(facts: Option<&[Fact]>) -> Result<(), Refusal> {
    let Some(facts) = facts.filter(|f| !f.is_empty()) else {
        return Err(Refusal::Unreadable);
    };
    let p = tool_problems(facts);
    if p.is_empty() {
        Ok(())
    } else {
        Err(Refusal::Tool(p))
    }
}

/// Judges what is already inside the install folder: nothing may be a link, owned by another
/// account, or open to another account's writes (an account holding any allow entry that is not
/// inherit-only). A reading that failed is a refusal.
pub fn judge_inside(facts: Option<&[Fact]>) -> Result<(), Refusal> {
    let Some(facts) = facts else {
        return Err(Refusal::Unreadable);
    };
    let mut bad = Vec::new();
    for f in facts {
        if f.reparse {
            bad.push(format!("{} is a junction or link", f.path));
        } else if !f.owner_trusted {
            bad.push(format!("{} is owned by {}", f.path, f.owner));
        } else if let Some(o) = f.others.iter().find(|o| o.mask & WRITE_MASK != 0) {
            bad.push(format!("{} lets {} change it", f.path, o.name));
        }
        if bad.len() >= 8 {
            break;
        }
    }
    if bad.is_empty() {
        Ok(())
    } else {
        Err(Refusal::Inside(bad))
    }
}

impl Roots {
    /// The pin's two folders, which must be exactly the ones this install may use.
    pub fn confined(pin: &Pin) -> Result<Roots, Refusal> {
        let root = pin.root.clone();
        let models = pin.image_models.clone();
        plain_dir(&root, "the install folder")?;
        plain_dir(&models, "the model folder")?;
        if !same(&root, ROOT) {
            return Err(Refusal::NotAllowed(
                "the install folder is not the one this app works in",
            ));
        }
        if !same(&models, MODELS) {
            return Err(Refusal::NotAllowed(
                "the model folder is not the one this app works in",
            ));
        }
        Ok(Roots { root, models })
    }

    /// Folders for a test: any plain absolute folders, only when `FOXGLOVE_TEST_MODE` is set (the
    /// script's own rule; the shipped app never sets it).
    pub fn scratch(pin: &Pin) -> Result<Roots, Refusal> {
        if !test_mode(std::env::var_os("FOXGLOVE_TEST_MODE").as_deref()) {
            return Err(Refusal::NotAllowed(
                "a test folder is used outside test mode",
            ));
        }
        plain_dir(&pin.root, "the install folder")?;
        plain_dir(&pin.image_models, "the model folder")?;
        Ok(Roots {
            root: pin.root.clone(),
            models: pin.image_models.clone(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn models(&self) -> &Path {
        &self.models
    }
}

/// Test mode is any non-empty `FOXGLOVE_TEST_MODE` (the script's default-deny: empty or missing is off).
pub fn test_mode(var: Option<&std::ffi::OsStr>) -> bool {
    var.is_some_and(|v| !v.is_empty())
}

fn same(p: &Path, want: &str) -> bool {
    p.to_string_lossy()
        .trim_end_matches('\\')
        .eq_ignore_ascii_case(want)
}

/// The script's `Assert-RootOk`: an absolute folder on a drive, no `/`, `%`, `..`, doubled `\` or
/// AppData.
pub fn plain_dir(p: &Path, what: &'static str) -> Result<(), Refusal> {
    let s = p.to_string_lossy();
    let b = s.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    let low = s.to_ascii_lowercase();
    let bad = !drive
        || s.contains(['/', '%'])
        || s.contains("..")
        || low.contains("\\appdata\\")
        || low.ends_with("\\appdata")
        || low[2..].contains("\\\\")
        || s.chars().any(char::is_control);
    if bad {
        return Err(Refusal::NotAllowed(match what {
            "the model folder" => "the model folder is not an absolute folder outside AppData",
            _ => "the install folder is not an absolute folder outside AppData",
        }));
    }
    Ok(())
}

/// What is wrong along the path (the script's `Get-ChainProblems`): `hard` can't be fixed by
/// this app, `above` is a folder above the root that another account can delete or re-permission.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Problems {
    pub hard: Vec<String>,
    pub above: Vec<String>,
}

/// Pure: the problems in `facts` (root last).
pub fn problems(facts: &[Fact]) -> Problems {
    let mut out = Problems::default();
    let n = facts.len();
    for (i, f) in facts.iter().enumerate() {
        if !f.exists {
            continue;
        }
        if f.reparse {
            out.hard.push(format!("{} is a junction or link", f.path));
        }
        if !f.owner_trusted {
            out.hard.push(format!(
                "{} is owned by {}, not by this user, SYSTEM or Administrators",
                f.path, f.owner
            ));
        }
        if i + 1 < n {
            for o in &f.others {
                if o.mask & HAZARD_MASK != 0 {
                    out.above.push(format!(
                        "{} lets {} delete, rename or re-permission it",
                        f.path, o.name
                    ));
                }
            }
        }
    }
    out
}

/// The whole judgement: `Ok` only when the facts were read, nothing is wrong along the path, and
/// the install folder itself is closed to other accounts. A folder that does not exist yet is
/// judged by its nearest folder above (its own lock is then the next step's).
pub fn judge(facts: Option<&[Fact]>) -> Result<(), Refusal> {
    let Some(facts) = facts else {
        return Err(Refusal::Unreadable);
    };
    if facts.is_empty() {
        return Err(Refusal::Unreadable);
    }
    let p = problems(facts);
    if !p.hard.is_empty() {
        return Err(Refusal::Hard(p.hard));
    }
    if !p.above.is_empty() {
        return Err(Refusal::Above(p.above));
    }
    match facts.last() {
        Some(f) if f.exists && f.locked => Ok(()),
        _ => Err(Refusal::NotLocked),
    }
}

/// Every folder from the drive root down to `path`, as `C:\`, `C:\AI`, ... (the script's `Get-ChainPaths`).
pub fn chain_paths(path: &Path) -> Vec<PathBuf> {
    let full: PathBuf = path.components().collect();
    let mut out = Vec::new();
    let mut acc = PathBuf::new();
    for c in full.components() {
        acc.push(c);
        // The prefix alone (`C:`) is not a folder; the root dir completes it (`C:\`).
        if matches!(c, std::path::Component::Prefix(_)) {
            continue;
        }
        out.push(acc.clone());
    }
    out
}

/// The real, read-only inspection.
pub struct RealChain;

#[cfg(windows)]
impl Chain for RealChain {
    fn facts(&self, root: &Path) -> Option<Vec<Fact>> {
        win::facts(root)
    }

    fn subtree(&self, root: &Path) -> Option<Vec<Fact>> {
        win::subtree(root)
    }
}

#[cfg(not(windows))]
impl Chain for RealChain {
    fn facts(&self, _root: &Path) -> Option<Vec<Fact>> {
        None
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        AclSizeInformation, GetAce, GetAclInformation, GetSecurityDescriptorControl,
        GetTokenInformation, TokenUser, ACL, ACL_SIZE_INFORMATION, DACL_SECURITY_INFORMATION,
        OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    const INHERIT_ONLY_ACE: u8 = 0x08;
    const SE_DACL_PROTECTED: u16 = 0x1000;
    const GENERIC_ALL: u32 = 0x1000_0000;

    /// An ACE header followed by the mask and the SID (`ACCESS_ALLOWED_ACE`).
    #[repr(C)]
    struct AllowedAce {
        ace_type: u8,
        flags: u8,
        size: u16,
        mask: u32,
        sid_start: u32,
    }

    fn sid_text(sid: *mut core::ffi::c_void) -> Option<String> {
        let mut p: *mut u16 = std::ptr::null_mut();
        // SAFETY: `sid` is a valid SID inside a descriptor that outlives the call; `p` receives a
        // LocalAlloc'd string that is freed below.
        if unsafe { ConvertSidToStringSidW(sid, &mut p) } == 0 || p.is_null() {
            return None;
        }
        let mut n = 0;
        // SAFETY: NUL-terminated by the API.
        while unsafe { *p.add(n) } != 0 {
            n += 1;
        }
        // SAFETY: `n` units were just read.
        let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) });
        // SAFETY: allocated by the call above.
        unsafe { LocalFree(p.cast()) };
        Some(s)
    }

    fn my_sid() -> Option<String> {
        let mut tok: HANDLE = std::ptr::null_mut();
        // SAFETY: the current process's own token, read only.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) } == 0 {
            return None;
        }
        let mut need = 0u32;
        // SAFETY: asks for the size first.
        unsafe { GetTokenInformation(tok, TokenUser, std::ptr::null_mut(), 0, &mut need) };
        let mut buf = vec![0u8; need.max(64) as usize];
        // SAFETY: `buf` is `need` bytes.
        let ok = unsafe {
            GetTokenInformation(
                tok,
                TokenUser,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut need,
            )
        };
        // SAFETY: closes the token opened above.
        unsafe { CloseHandle(tok) };
        if ok == 0 {
            return None;
        }
        // SAFETY: the buffer holds a TOKEN_USER the call filled.
        let user = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
        sid_text(user.User.Sid)
    }

    struct Read {
        owner: String,
        protected: bool,
        /// (sid, mask, inherit-only) of every Allow entry; `None` for a missing access list (everyone).
        allows: Option<Vec<(String, u32, bool)>>,
    }

    fn read(path: &Path) -> Option<Read> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut owner: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: read-only query of the file's owner and access list; outputs are freed below.
        let err = unsafe {
            GetNamedSecurityInfoW(
                wide.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                std::ptr::null_mut(),
                &mut dacl,
                std::ptr::null_mut(),
                &mut sd,
            )
        };
        if err != 0 || sd.is_null() {
            return None;
        }
        let out = (|| {
            let mut control = 0u16;
            let mut rev = 0u32;
            // SAFETY: `sd` is valid until LocalFree below.
            if unsafe { GetSecurityDescriptorControl(sd, &mut control, &mut rev) } == 0 {
                return None;
            }
            let owner = sid_text(owner)?;
            let allows = if dacl.is_null() {
                None
            } else {
                let mut info = ACL_SIZE_INFORMATION {
                    AceCount: 0,
                    AclBytesInUse: 0,
                    AclBytesFree: 0,
                };
                // SAFETY: `dacl` belongs to `sd`; the struct and its size match the class.
                if unsafe {
                    GetAclInformation(
                        dacl,
                        (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
                        std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
                        AclSizeInformation,
                    )
                } == 0
                {
                    return None;
                }
                let mut v = Vec::new();
                for i in 0..info.AceCount {
                    let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
                    // SAFETY: `i` is below the ACE count.
                    if unsafe { GetAce(dacl, i, &mut ace) } == 0 || ace.is_null() {
                        return None;
                    }
                    // SAFETY: an ACE starts with its header; the Allow type has the mask and SID after.
                    let a = unsafe { &*(ace as *const AllowedAce) };
                    // An allow entry of another kind (object, callback, compound, callback-object)
                    // is read as a foreign entry with every right: refused, never skipped.
                    if matches!(a.ace_type, 4 | 5 | 9 | 11) {
                        v.push((
                            "a conditional allow entry".to_string(),
                            GENERIC_ALL,
                            a.flags & INHERIT_ONLY_ACE != 0,
                        ));
                        continue;
                    }
                    if a.ace_type != ACCESS_ALLOWED_ACE_TYPE {
                        continue;
                    }
                    // SAFETY: the SID starts at `sid_start` inside the same ACE.
                    let sid = sid_text(unsafe {
                        std::ptr::addr_of!((*(ace as *const AllowedAce)).sid_start)
                    } as *mut _)?;
                    v.push((sid, a.mask, a.flags & INHERIT_ONLY_ACE != 0));
                }
                Some(v)
            };
            Some(Read {
                owner,
                protected: control & SE_DACL_PROTECTED != 0,
                allows,
            })
        })();
        // SAFETY: allocated by GetNamedSecurityInfoW.
        unsafe { LocalFree(sd.cast()) };
        out
    }

    /// The most entries a walk of the install folder reads.
    const SUBTREE_MAX: usize = 400_000;

    pub(super) fn subtree(root: &Path) -> Option<Vec<Fact>> {
        let me = my_sid()?;
        let trusted = [me.as_str(), SID_SYSTEM, SID_ADMINS, SID_TRUSTED_INSTALLER];
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).ok()? {
                let p = e.ok()?.path();
                let m = std::fs::symlink_metadata(&p).ok()?;
                let link = crate::download::disk::is_reparse(&m);
                let fact = one_fact(&p, link, &trusted, false, true)?;
                out.push(fact);
                if out.len() > SUBTREE_MAX {
                    return None;
                }
                if m.is_dir() && !link {
                    stack.push(p);
                }
            }
        }
        Some(out)
    }

    /// The fact for one existing path.
    /// `inherit_only_counts`: an entry that only children inherit is still a right for whatever is
    /// made there later (inside the install folder it counts; on the path above it does not).
    fn one_fact(
        p: &Path,
        reparse: bool,
        trusted: &[&str],
        locked_wanted: bool,
        inherit_only_counts: bool,
    ) -> Option<Fact> {
        let r = read(p)?;
        let mut others = Vec::new();
        let mut closed = true;
        match &r.allows {
            // No access list at all lets everyone in.
            None => {
                closed = false;
                others.push(Other {
                    name: "everyone".into(),
                    mask: GENERIC_ALL,
                });
            }
            Some(allows) => {
                for (sid, mask, inherit_only) in allows {
                    if trusted.contains(&sid.as_str()) {
                        continue;
                    }
                    // Any other account on the install folder opens it, whether or not it is inherit-only.
                    closed = false;
                    if !inherit_only || inherit_only_counts {
                        others.push(Other {
                            name: sid.clone(),
                            mask: *mask,
                        });
                    }
                }
            }
        }
        Some(Fact {
            path: p.display().to_string(),
            exists: true,
            reparse,
            owner_trusted: trusted.contains(&r.owner.as_str()),
            owner: r.owner,
            others,
            locked: locked_wanted && r.protected && closed,
        })
    }

    pub(super) fn facts(root: &Path) -> Option<Vec<Fact>> {
        let me = my_sid()?;
        let trusted = [me.as_str(), SID_SYSTEM, SID_ADMINS, SID_TRUSTED_INSTALLER];
        let paths = chain_paths(root);
        let mut out = Vec::new();
        let last = paths.len().checked_sub(1)?;
        for (i, p) in paths.iter().enumerate() {
            let m = match std::fs::symlink_metadata(p) {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    out.push(Fact {
                        path: p.display().to_string(),
                        exists: false,
                        reparse: false,
                        owner: String::new(),
                        owner_trusted: true,
                        others: Vec::new(),
                        locked: false,
                    });
                    continue;
                }
                Err(_) => return None,
            };
            out.push(one_fact(
                p,
                crate::download::disk::is_reparse(&m),
                &trusted,
                i == last,
                false,
            )?);
        }
        Some(out)
    }
}
