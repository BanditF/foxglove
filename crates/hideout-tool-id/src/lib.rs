// SPDX-License-Identifier: MIT
//! Which program an outside tool is (S1, contract §6.4): the image file of the process that
//! opened the connection and that file's SHA-256. The name the tool gives itself is display
//! text and is never part of this. The process handle is opened when the connection is
//! accepted ([`PeerLookup::open`]) and the answer is read from that handle, so a pid reused
//! later cannot change who the connection was. The file that is hashed is shown to be the file
//! the process image was mapped from; otherwise there is no identity.

#[cfg(test)]
#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::path::{Path, PathBuf};

use hideout_contract::permission::tool_runs_scripts;
use sha2::{Digest, Sha256};

/// The program behind a connection: its canonical image path and the SHA-256 of that file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ToolId {
    pub image_path: String,
    pub image_sha256: String,
}

impl ToolId {
    /// Whether the hub may remember what this program was allowed: not a script runner.
    pub fn remembered(&self) -> bool {
        Path::new(&self.image_path)
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| !tool_runs_scripts(n))
    }
}

/// Opens a handle on a connecting process, at connect time.
pub trait PeerLookup: Send + Sync {
    fn open(&self, pid: u32) -> Box<dyn PeerHold>;
}

/// What was opened at connect time. Reads the identity from that one handle; `None` is the
/// valid "unknown" state (no handle, no image, a program file that cannot be shown to be the
/// one running, no hash).
pub trait PeerHold: Send {
    fn identity(&mut self) -> Option<ToolId>;

    /// The peer's token facts read from this same handle (integrity, AppContainer), when the
    /// hold can: the transport's admission check and the identity then name one process
    /// handle, and a pid reused in between cannot change who was checked. `None`: not
    /// available here.
    #[cfg(windows)]
    fn token(&self) -> Option<std::io::Result<hideout_acl::Peer>> {
        None
    }
}

/// The system lookup: a Windows process handle; unknown anywhere else.
pub struct SystemLookup;

impl PeerLookup for SystemLookup {
    fn open(&self, pid: u32) -> Box<dyn PeerHold> {
        Box::new(SystemHold(
            foxglove_plugin::owner::PeerProcess::open_for_proof(pid),
        ))
    }
}

struct SystemHold(Option<foxglove_plugin::owner::PeerProcess>);

impl PeerHold for SystemHold {
    fn identity(&mut self) -> Option<ToolId> {
        let proc = self.0.as_ref()?;
        let named = canonical(&proc.image()?)?;
        // The reported path is the one the process was started as, and the file there now may be
        // another one. So the file is opened and the system is asked, on the handle taken at
        // connect, whether the process image was mapped from it. That one file handle serves the
        // answer, the path and the hash; the process is asked again for its image while it is
        // open.
        let mut file = proc.program_file(&named)?;
        let held = plain_local(&final_path(&file)?.to_string_lossy())?;
        if !held.eq_ignore_ascii_case(&named.to_string_lossy()) {
            return None;
        }
        let hash = hash_bounded(&mut file, HASH_MAX_BYTES, HASH_MAX_TIME)?;
        let again = canonical(&proc.image()?)?;
        if !again.to_string_lossy().eq_ignore_ascii_case(&held) {
            return None;
        }
        Some(ToolId {
            image_path: held,
            image_sha256: hash,
        })
    }

    #[cfg(windows)]
    fn token(&self) -> Option<std::io::Result<hideout_acl::Peer>> {
        self.0.as_ref().map(|p| p.peer())
    }
}

/// The largest program file the hub will read to tell a program: a bigger one is not told.
pub const HASH_MAX_BYTES: u64 = 512 * 1024 * 1024;
/// The longest the hub spends reading one program file.
pub const HASH_MAX_TIME: std::time::Duration = std::time::Duration::from_secs(10);

/// The canonical path without the `\\?\` prefix; `None` for a network path.
fn canonical(p: &Path) -> Option<PathBuf> {
    let c = std::fs::canonicalize(p).ok()?;
    plain_local(&c.to_string_lossy()).map(PathBuf::from)
}

/// A canonical path as plain text: the `\\?\` prefix dropped. `None` for a network path, in
/// either spelling (`\\?\UNC\server\share` or `\\server\share`).
fn plain_local(s: &str) -> Option<String> {
    // `\\?\UNC\h\s` comes out as `\\h\s`, which is no drive path, so a share is refused below.
    let plain = hideout_contract::path::strip_verbatim(s);
    // Only `<letter>:\`: a device path, a volume GUID or a share is no program the hub names.
    let b = plain.as_bytes();
    let local = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    local.then_some(plain)
}

/// The path the open handle names (the file itself, not what was asked for).
#[cfg(windows)]
fn final_path(f: &std::fs::File) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
    let mut buf = vec![0u16; 1024];
    // SAFETY: a valid file handle and a buffer of the length given.
    let n = unsafe {
        GetFinalPathNameByHandleW(
            f.as_raw_handle() as _,
            buf.as_mut_ptr(),
            buf.len() as u32,
            0,
        )
    } as usize;
    (n != 0 && n <= buf.len()).then(|| PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])))
}

#[cfg(not(windows))]
fn final_path(_: &std::fs::File) -> Option<PathBuf> {
    None
}

/// The SHA-256 of what `f` holds, read from where it is. `None` when the file is longer than
/// `max_bytes` or reading it takes longer than `max_time`: a program whose file is too big or
/// too slow to read is not told (it may only read).
fn hash_bounded(
    f: &mut std::fs::File,
    max_bytes: u64,
    max_time: std::time::Duration,
) -> Option<String> {
    use std::io::Read;
    if f.metadata().ok()?.len() > max_bytes {
        return None;
    }
    let start = std::time::Instant::now();
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > max_bytes || start.elapsed() > max_time {
            return None;
        }
        h.update(&buf[..n]);
    }
    Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(path: &str) -> ToolId {
        ToolId {
            image_path: path.into(),
            image_sha256: "00".into(),
        }
    }

    #[test]
    fn runners_are_not_remembered_by_file_name() {
        for p in [
            r"C:\Python\python.exe",
            r"C:\x\PowerShell.EXE",
            r"C:\x\node.exe",
            r"C:\Windows\System32\cmd.exe",
        ] {
            assert!(!id(p).remembered(), "{p}");
        }
        assert!(id(r"C:\Tools\mytool.exe").remembered());
    }

    /// A network image has no identity, and a local one loses the `\\?\` prefix.
    #[test]
    fn a_network_image_has_no_identity() {
        assert_eq!(plain_local(r"\\?\UNC\server\share\tool.exe"), None);
        assert_eq!(plain_local(r"\\server\share\tool.exe"), None);
        assert_eq!(
            plain_local(r"\\?\C:\Tools\tool.exe").as_deref(),
            Some(r"C:\Tools\tool.exe")
        );
        assert_eq!(
            plain_local(r"C:\Tools\tool.exe").as_deref(),
            Some(r"C:\Tools\tool.exe")
        );
        assert_eq!(plain_local(r"\\?\unc\server\share\tool.exe"), None);
        assert_eq!(plain_local(r"\\?\Unc\server\share\tool.exe"), None);
        // Only `<letter>:\` is a local program file.
        for p in [
            r"\\?\Volume{0000-1111}\tool.exe",
            r"\\.\pipe\x",
            r"\\?\GLOBALROOT\Device\x\tool.exe",
            r"C:tool.exe",
            r"1:\tool.exe",
            r"tool.exe",
            r"C:",
            "",
        ] {
            assert_eq!(plain_local(p), None, "{p}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_system_lookup_names_this_test_process() {
        let own = canonical(&std::env::current_exe().unwrap()).unwrap();
        assert!(!own.to_string_lossy().starts_with(r"\\"), "{own:?}");
        let mut hold = SystemLookup.open(std::process::id());
        let me = hold.identity().expect("own identity");
        let exe = canonical(&std::env::current_exe().unwrap()).unwrap();
        assert_eq!(me.image_path, exe.to_string_lossy());
        let mut f = std::fs::File::open(&exe).unwrap();
        assert_eq!(
            me.image_sha256,
            hash_bounded(&mut f, HASH_MAX_BYTES, HASH_MAX_TIME).unwrap()
        );
        assert_eq!(me.image_sha256.len(), 64);
    }

    /// The child half of the running-program tests: waits until it is ended (at most 60 s).
    #[cfg(windows)]
    #[test]
    #[ignore = "run as a child process by the running-program tests"]
    fn waits_to_be_ended() {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }

    /// A temp folder holding `app\subject.exe`, a copy of this test binary, and the processes
    /// started from it, with no window. All of it goes away on drop.
    #[cfg(windows)]
    struct Subject {
        root: PathBuf,
        child: Option<std::process::Child>,
    }

    #[cfg(windows)]
    impl Subject {
        fn new(tag: &str) -> Subject {
            let root = crate::scratch::temp_dir()
                .join(format!("hideout-tool-{tag}-{}", std::process::id()));
            std::fs::create_dir_all(root.join("app")).unwrap();
            let root = canonical(&root).unwrap();
            let s = Subject { root, child: None };
            s.new_file(r"app\subject.exe");
            s
        }

        fn at(&self, name: &str) -> PathBuf {
            self.root.join(name)
        }

        /// A new file at `name`: its own copy of this test binary.
        fn new_file(&self, name: &str) {
            std::fs::copy(std::env::current_exe().unwrap(), self.at(name)).unwrap();
        }

        /// Starts the program at `name` and takes the hold the hub would take.
        fn start(&mut self, name: &str) -> Box<dyn PeerHold> {
            use std::os::windows::process::CommandExt;
            let child = std::process::Command::new(self.at(name))
                .args(["--ignored", "--exact", "tests::waits_to_be_ended"])
                // The real %TEMP%: a working folder, nothing made.
                .current_dir(std::env::temp_dir())
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
                .spawn()
                .unwrap();
            let hold = SystemLookup.open(child.id());
            self.child = Some(child);
            hold
        }

        fn running(&mut self) -> bool {
            self.child
                .as_mut()
                .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
        }

        /// The identity a program running the file at `name` has.
        fn identity_of(&self, name: &str) -> ToolId {
            let mut f = std::fs::File::open(self.at(name)).unwrap();
            ToolId {
                image_path: self.at(name).to_string_lossy().into_owned(),
                image_sha256: hash_bounded(&mut f, HASH_MAX_BYTES, HASH_MAX_TIME).unwrap(),
            }
        }
    }

    #[cfg(windows)]
    impl Drop for Subject {
        fn drop(&mut self) {
            if let Some(mut c) = self.child.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            // A junction is removed as itself, before the folder it points into.
            let _ = std::fs::remove_dir(self.at("via"));
            retried(|| std::fs::remove_dir_all(&self.root)).ok();
        }
    }

    /// A file operation that another reader of a fresh file (a scanner) may refuse briefly.
    #[cfg(windows)]
    fn retried(mut op: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
        for _ in 0..100 {
            if op().is_ok() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        op()
    }

    #[cfg(windows)]
    #[test]
    fn a_running_program_is_named_by_its_own_file() {
        let mut s = Subject::new("plain");
        let mut hold = s.start(r"app\subject.exe");
        assert_eq!(hold.identity(), Some(s.identity_of(r"app\subject.exe")));
    }

    /// What is hashed must be the running file: when another file is where the program was
    /// started from, folder and all, there is no identity.
    #[cfg(windows)]
    #[test]
    fn another_file_in_the_launch_folder_gives_no_identity() {
        let mut s = Subject::new("folder");
        let mut hold = s.start(r"app\subject.exe");
        assert!(hold.identity().is_some());
        retried(|| std::fs::rename(s.at("app"), s.at("moved"))).unwrap();
        std::fs::create_dir(s.at("app")).unwrap();
        s.new_file(r"app\subject.exe");
        assert_eq!(hold.identity(), None);
        assert!(s.running());
    }

    /// The same for a program started through a hard link whose name now holds another file.
    #[cfg(windows)]
    #[test]
    fn another_file_under_the_launch_link_gives_no_identity() {
        let mut s = Subject::new("link");
        std::fs::hard_link(s.at(r"app\subject.exe"), s.at(r"app\link.exe")).unwrap();
        let mut hold = s.start(r"app\link.exe");
        assert_eq!(hold.identity(), Some(s.identity_of(r"app\link.exe")));
        retried(|| std::fs::remove_file(s.at(r"app\link.exe"))).unwrap();
        s.new_file(r"app\link.exe");
        assert_eq!(hold.identity(), None);
        assert!(s.running());
    }

    #[cfg(windows)]
    #[test]
    fn a_renamed_hard_link_still_names_the_program() {
        let mut s = Subject::new("renamed");
        std::fs::hard_link(s.at(r"app\subject.exe"), s.at(r"app\link.exe")).unwrap();
        let mut hold = s.start(r"app\link.exe");
        retried(|| std::fs::rename(s.at(r"app\link.exe"), s.at(r"app\renamed.exe"))).unwrap();
        assert_eq!(hold.identity(), Some(s.identity_of(r"app\renamed.exe")));
    }

    #[cfg(windows)]
    #[test]
    fn a_program_started_through_a_junction_is_named_where_its_file_is() {
        use std::os::windows::process::CommandExt;
        let mut s = Subject::new("junction");
        // `mklink /J link target` needs no admin rights.
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(s.at("via"))
            .arg(s.at("app"))
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let mut hold = s.start(r"via\subject.exe");
        assert_eq!(hold.identity(), Some(s.identity_of(r"app\subject.exe")));
    }

    /// A file over the size cap, or one that takes longer than the time bound, is not hashed.
    #[test]
    fn hashing_is_bounded_in_size_and_time() {
        let p = crate::scratch::temp_dir().join(format!("hideout-hash-{}.bin", std::process::id()));
        std::fs::write(&p, vec![7u8; 200_000]).unwrap();
        let big = std::time::Duration::from_secs(60);
        let mut f = std::fs::File::open(&p).unwrap();
        assert_eq!(hash_bounded(&mut f, 199_999, big), None);
        let mut f = std::fs::File::open(&p).unwrap();
        assert_eq!(hash_bounded(&mut f, 200_000, big).unwrap().len(), 64);
        let mut f = std::fs::File::open(&p).unwrap();
        assert_eq!(
            hash_bounded(&mut f, 200_000, std::time::Duration::ZERO),
            None
        );
        let _ = std::fs::remove_file(&p);
    }
}
