// SPDX-License-Identifier: MIT
//! The in-run cap on a stdio module's log (#1830): its stderr is a pipe, and a thread per start
//! appends what comes out to `logs\<id>.log`, moving the file to `.log.1` before it would pass
//! the cap. The names are those [`crate::host::open_module_log`] and [`crate::log_watch`] use.
//!
//! Only for stdio modules (contract §7.9): a hub restart ends them, their pipes being gone
//! already. Every other module runs on when the hub goes and is taken back, so it keeps the
//! file itself as its stderr. A pipe to a hub that is gone would make its next write fail (a
//! Rust `eprintln!` then panics), and nothing would write its log any more.
//!
//! The thread is never joined: it ends when the last write end closes, which a process the
//! module started can put off for as long as it lives. A write that fails drops those bytes
//! and the pipe is still read, so the module is never blocked. What a module writes after the
//! hub has quit is not kept.
//!
//! A follower that doesn't share delete (`Get-Content -Wait`, many readers) blocks the move to
//! `.1`: the file is then copied over `.1` and emptied in place.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

/// Windows' `ERROR_SHARING_VIOLATION`.
const HELD: i32 = 32;

/// One write at a time per log: two starts of a module can have a drain each for a while.
/// Modules don't wait on each other.
static WRITING: Mutex<BTreeMap<PathBuf, Arc<Mutex<()>>>> = Mutex::new(BTreeMap::new());

fn lock_of(path: &Path) -> Arc<Mutex<()>> {
    let mut locks = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    locks.entry(path.to_path_buf()).or_default().clone()
}

/// A started drain. The receiver disconnects when its thread has read the end of the pipe
/// (the tests wait on it; nothing else does).
pub(crate) struct Drain {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) done: Receiver<()>,
}

/// The write end to give the child as its stderr, and the thread that drains it into `path`.
/// The end is not inheritable: whoever starts the child makes it so for that start only.
pub(crate) fn start(path: PathBuf, cap: u64) -> io::Result<(File, Drain)> {
    let (mut read, write) = crate::sandbox::anonymous_pipe()?;
    let (end, done) = mpsc::channel::<()>();
    let writing = lock_of(&path);
    std::thread::Builder::new()
        .name("module-stderr".into())
        .spawn(move || {
            let _end = end;
            let mut buf = [0u8; 8192];
            loop {
                match read.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let _one = writing.lock().unwrap_or_else(|e| e.into_inner());
                        if let Err(e) = append(&path, cap, &buf[..n]) {
                            log::debug!("supervisor: {}: not written: {e}", path.display());
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        })?;
    Ok((write, Drain { done }))
}

/// Moves `path` to `.1` and leaves `path` empty or gone. Where it can't move, it is copied over
/// `.1` and emptied in place. `Err`, with the log as it was, while someone holds `.1` against
/// writing; emptied with nothing kept only where `.1` can't be a file at all.
fn roll(path: &Path) -> io::Result<()> {
    let earlier = crate::host::earlier(path);
    if std::fs::rename(path, &earlier).is_ok() {
        return Ok(());
    }
    // A link is not written through.
    let link = std::fs::symlink_metadata(&earlier).is_ok() && crate::host::is_link(&earlier);
    if !link {
        let copied =
            File::open(path).and_then(|mut from| io::copy(&mut from, &mut File::create(&earlier)?));
        match copied {
            Err(e) if e.raw_os_error() == Some(HELD) => return Err(e),
            _ => {}
        }
    }
    OpenOptions::new().write(true).truncate(true).open(path)?;
    Ok(())
}

/// Appends `bytes` to `path`, never taking it past `cap`: the file is rolled first
/// ([`roll`]), at a line end where the bytes have one that fits. The file is
/// opened for each call, so a roll or a restart by someone else never leaves this writing to
/// the old file.
fn append(path: &Path, cap: u64, mut bytes: &[u8]) -> io::Result<()> {
    let cap = cap.max(1);
    while !bytes.is_empty() {
        let open = || OpenOptions::new().append(true).create(true).open(path);
        let mut file = open()?;
        let len = file.metadata()?.len();
        let room = usize::try_from(cap.saturating_sub(len)).unwrap_or(usize::MAX);
        let fits = if bytes.len() <= room {
            bytes.len()
        } else {
            match bytes[..room].iter().rposition(|&b| b == b'\n') {
                Some(i) => i + 1,
                // A line longer than a whole file is cut.
                None if len == 0 => room,
                None => 0,
            }
        };
        if fits == 0 {
            drop(file);
            roll(path)?;
            // A file that is still not empty keeps its size: the bytes are dropped.
            if open()?.metadata()?.len() >= len && len > 0 {
                return Err(io::Error::other("the log could not be rolled"));
            }
            continue;
        }
        file.write_all(&bytes[..fits])?;
        bytes = &bytes[fits..];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::{Duration, Instant};

    const CAP: u64 = 4096;
    const WAIT: Duration = Duration::from_secs(60);
    const ROLE: &str = "HIDEOUT_TEST_STDERR_ROLE";

    fn earlier(p: &Path) -> PathBuf {
        crate::host::earlier(p)
    }

    fn me(role: &str) -> Command {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "stderr_cap::tests::fake_child", "--nocapture"])
            .env(ROLE, role)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        c
    }

    fn child(role: &str, stderr: File) -> Child {
        me(role).stderr(Stdio::from(stderr)).spawn().unwrap()
    }

    /// Not a test of its own: the fake child, when [`ROLE`] says so.
    #[test]
    fn fake_child() {
        let Ok(role) = std::env::var(ROLE) else {
            return;
        };
        // `io::stderr` is the real handle: the harness captures the macros only.
        let mut err = io::stderr();
        match role.as_str() {
            "chatty" | "crash" => {
                for n in 0..2000 {
                    writeln!(err, "{n:05} {}", "y".repeat(60)).unwrap();
                }
                writeln!(err, "the last words").unwrap();
                if role == "crash" {
                    // Dies at once, nothing flushed or unwound, with a crash's exit code. Not
                    // `std::process::abort`: that is a fail-fast (0xc0000409) which Windows Error
                    // Reporting records, and may show, on the desktop of whoever runs the gate
                    // (#2093). For the drain it is the same: the pipe end closes as the process goes.
                    if let Ok(me) = crate::win::Process::open_to_end(std::process::id()) {
                        me.kill(0xC000_0409);
                    }
                    std::process::exit(134);
                }
            }
            "parent" => {
                // Left running on purpose: the test ends it by its pid.
                #[allow(clippy::zombie_processes)]
                let g = me("holder").stderr(Stdio::inherit()).spawn().unwrap();
                writeln!(err, "grandchild {}", g.id()).unwrap();
            }
            "holder" => std::thread::sleep(WAIT),
            _ => {}
        }
        std::process::exit(0);
    }

    fn run(tag: &str, role: &str) -> (scratch::Scratch, PathBuf, bool) {
        let dir = scratch::Scratch::new("hideout-stderrcap", tag);
        let path = dir.join("m.log");
        let (write, drain) = start(path.clone(), CAP).unwrap();
        let ok = child(role, write).wait().unwrap().success();
        assert_eq!(
            drain.done.recv_timeout(WAIT),
            Err(RecvTimeoutError::Disconnected)
        );
        (dir, path, ok)
    }

    fn held_to_the_cap(path: &Path) {
        let now = std::fs::read_to_string(path).unwrap();
        let old = std::fs::read_to_string(earlier(path)).unwrap();
        assert!(now.len() as u64 <= CAP, "{}", now.len());
        assert!(old.len() as u64 <= CAP, "{}", old.len());
        assert!(now.ends_with("the last words\n"), "{now}");
        // Rolled at a line end, and nothing between the two files is missing.
        assert!(old.ends_with('\n'));
        let both = old + &now;
        let numbers: Vec<u32> = both
            .lines()
            .filter_map(|l| l.split(' ').next()?.parse().ok())
            .collect();
        assert!(numbers.windows(2).all(|w| w[1] == w[0] + 1), "{numbers:?}");
        assert_eq!(numbers.last(), Some(&1999));
    }

    #[test]
    fn one_run_writing_past_the_cap_is_held_to_it() {
        let (_dir, path, ok) = run("chatty", "chatty");
        assert!(ok);
        held_to_the_cap(&path);
    }

    #[test]
    fn a_crashing_childs_last_lines_are_kept() {
        let (_dir, path, ok) = run("crash", "crash");
        assert!(!ok);
        held_to_the_cap(&path);
    }

    #[test]
    fn a_grandchild_holding_stderr_holds_up_nothing() {
        let dir = scratch::Scratch::new("hideout-stderrcap", "holder");
        let path = dir.join("m.log");
        let (write, drain) = start(path.clone(), CAP).unwrap();
        // The child ends and is waited for while its own child keeps the pipe open.
        assert!(child("parent", write).wait().unwrap().success());
        let t = Instant::now();
        let pid: u32 = loop {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let line = text.split_inclusive('\n').find(|l| l.ends_with('\n'));
            if let Some(p) = line.and_then(|l| l.trim().strip_prefix("grandchild ")) {
                break p.parse().unwrap();
            }
            assert!(t.elapsed() < WAIT, "nothing drained: {text}");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(drain.done.try_recv(), Err(mpsc::TryRecvError::Empty));
        let holder = crate::win::Process::open(pid).unwrap();
        holder.kill(1);
        holder.wait().unwrap();
        assert_eq!(
            drain.done.recv_timeout(WAIT),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn a_log_that_cant_be_written_is_read_all_the_same() {
        let dir = scratch::Scratch::new("hideout-stderrcap", "unwritable");
        // A folder where the log goes.
        let path = dir.join("m.log");
        std::fs::create_dir_all(&path).unwrap();
        let (write, drain) = start(path, CAP).unwrap();
        // Far more than a pipe holds: a child that wasn't drained would never end.
        assert!(child("chatty", write).wait().unwrap().success());
        assert_eq!(
            drain.done.recv_timeout(WAIT),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn a_roll_without_a_free_earlier_slot_empties_and_long_lines_are_cut() {
        let dir = scratch::Scratch::new("hideout-stderrcap", "odd");
        let path = dir.join("m.log");
        std::fs::create_dir_all(earlier(&path).join("blocked")).unwrap();
        append(&path, 10, b"12345678\n").unwrap();
        append(&path, 10, b"abc\n").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"abc\n");
        append(&path, 10, &[b'z'; 25]).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), [b'z'; 5]);
    }

    #[test]
    fn a_follower_that_blocks_the_move_loses_nothing() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = scratch::Scratch::new("hideout-stderrcap", "follower");
        let path = dir.join("m.log");
        append(&path, 10, b"12345678\n").unwrap();
        std::fs::write(earlier(&path), "older\n").unwrap();
        // Read and write shared, delete not.
        let follow = |p: &Path| OpenOptions::new().read(true).share_mode(3).open(p).unwrap();
        let held = (follow(&path), follow(&earlier(&path)));
        append(&path, 10, b"abc\n").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"abc\n");
        assert_eq!(std::fs::read(earlier(&path)).unwrap(), b"12345678\n");
        drop(held);
        // Held against writing too: the log stays as it is.
        let held = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(earlier(&path))
            .unwrap();
        assert!(append(&path, 10, b"defghijk\n").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"abc\n");
        assert_eq!(std::fs::read(earlier(&path)).unwrap(), b"12345678\n");
        drop(held);
    }
}
