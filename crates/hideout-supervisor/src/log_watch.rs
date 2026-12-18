// SPDX-License-Identifier: MIT
//! Rolls the modules' own logs (`logs\<id>.log`) that are over their cap, on the file system's
//! notice (#1830).
//!
//! A module's stderr stays the plain file handle it always was, opened for append (a stdio
//! module's is a pipe instead, [`crate::stderr_cap`]), so it works the same for a module the hub started and for one a later hub adopts. What is new is
//! one thread for the hub's life that blocks on a directory change notification for the `logs`
//! folder (size and last-write changes) and, when a `*.log` name is reported, looks at the
//! module logs there and rolls any over the cap with [`crate::host::roll_in_place`]. Nothing
//! here polls, and nothing runs while no log changes. The folder is watched, not handles, so
//! an adopted module's log is covered too.
//!
//! Limits, stated plainly. Windows does not report a log's growth on each write: the change
//! is reported when the file is flushed or its last handle closes (measured here: a handle that
//! keeps appending without a flush gets no notice for as long as a test could wait). So this
//! rolls a log at the hub's start (which covers adopted modules), when a module's last handle
//! to it closes (exit, restart), and when a module flushes; it does NOT stop one module run
//! from growing a log past the cap between those points. Bytes appended between the copy and
//! the emptying of a roll are lost. Two hubs overlapping while one quits may both roll: the
//! worst case is a duplicated note line or a few lost lines.
//!
//! A flood of notices cannot spin it: scans are at least [`Pace::min_gap`] apart (the wait is on
//! the quit event, so a stop is never held up), names other than `*.log` (a roll's own temp
//! file, `.1`) are ignored, and a file whose roll failed is not tried again for
//! [`Pace::backoff`] (checked when the next notice comes; no timer).

use std::collections::BTreeMap;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_OPERATION_ABORTED, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject, INFINITE,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

/// How a roll is done: `(log, cap)`; whether it rolled.
type Roller = Box<dyn FnMut(&Path, u64) -> io::Result<bool> + Send>;

/// The watcher's pacing.
#[derive(Clone, Copy)]
pub struct Pace {
    /// The least time between two scans.
    pub min_gap: Duration,
    /// How long a file whose roll failed is left alone.
    pub backoff: Duration,
}

impl Default for Pace {
    fn default() -> Pace {
        Pace {
            min_gap: Duration::from_millis(250),
            backoff: Duration::from_secs(30),
        }
    }
}

/// A raw handle lent to the watcher thread; it does not close it.
struct H(usize);

impl H {
    fn get(&self) -> HANDLE {
        self.0 as HANDLE
    }
}

/// The watcher of a hub's `logs` folder. Dropping it stops the thread, waits for it, and closes
/// the handles.
pub struct LogWatch {
    quit: usize,
    thread: Option<JoinHandle<()>>,
    done: Arc<AtomicBool>,
}

impl LogWatch {
    /// Starts watching `dir` (made when missing) for logs over `cap`. Logs already over it are
    /// rolled first (a module adopted from the last hub may have grown one). `Err` when the
    /// folder or the events can't be had; the supervisor then runs with the start-time cap only.
    pub fn start(dir: &Path, cap: u64) -> io::Result<LogWatch> {
        Self::start_with(
            dir,
            cap,
            Pace::default(),
            Box::new(crate::host::roll_in_place),
        )
    }

    /// [`LogWatch::start`] with its pacing and the roll given (a test counts the attempts).
    pub fn start_with(dir: &Path, cap: u64, pace: Pace, roller: Roller) -> io::Result<LogWatch> {
        Self::start_probed(
            dir,
            cap,
            pace,
            roller,
            #[cfg(test)]
            None,
        )
    }

    /// [`LogWatch::start_with`] plus, in tests, a probe that gets one message each time a scan
    /// considers a log over the cap (rolled, failed, or left alone in its back-off).
    fn start_probed(
        dir: &Path,
        cap: u64,
        pace: Pace,
        roller: Roller,
        #[cfg(test)] probe: Option<std::sync::mpsc::Sender<()>>,
    ) -> io::Result<LogWatch> {
        std::fs::create_dir_all(dir)?;
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: plain calls with valid arguments; each handle made here is closed exactly once:
        // `quit` by `Drop` (or below), the other two by the thread's end (or below).
        let (folder, io_ev, quit) = unsafe {
            let folder = CreateFileW(
                wide.as_ptr(),
                FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            );
            if folder == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            let io_ev = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
            let quit = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
            if io_ev.is_null() || quit.is_null() {
                let e = io::Error::last_os_error();
                for h in [folder, io_ev, quit] {
                    if !h.is_null() {
                        CloseHandle(h);
                    }
                }
                return Err(e);
            }
            (folder, io_ev, quit)
        };
        let done = Arc::new(AtomicBool::new(false));
        let (f, i, q) = (H(folder as usize), H(io_ev as usize), H(quit as usize));
        let (path, flag) = (dir.to_path_buf(), done.clone());
        let thread = std::thread::Builder::new()
            .name("module-log-watch".into())
            .spawn(move || {
                watch(
                    &path,
                    cap,
                    pace,
                    roller,
                    &f,
                    &i,
                    &q,
                    #[cfg(test)]
                    probe,
                );
                // SAFETY: the thread owns these two handles; `quit` is the watcher's.
                unsafe {
                    CloseHandle(f.get());
                    CloseHandle(i.get());
                }
                flag.store(true, Ordering::SeqCst);
            });
        match thread {
            Ok(t) => Ok(LogWatch {
                quit: quit as usize,
                thread: Some(t),
                done,
            }),
            Err(e) => {
                // The closure (and what it held) was dropped unrun: close all three here.
                // SAFETY: nothing else holds them.
                unsafe {
                    CloseHandle(folder);
                    CloseHandle(io_ev);
                    CloseHandle(quit);
                }
                Err(e)
            }
        }
    }

    /// Whether the thread has ended.
    pub fn ended(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }
}

impl Drop for LogWatch {
    fn drop(&mut self) {
        // SAFETY: `quit` is closed only here, after the thread (which only waits on it) is joined.
        unsafe { SetEvent(self.quit as HANDLE) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // SAFETY: as above; nothing uses it any more.
        unsafe { CloseHandle(self.quit as HANDLE) };
    }
}

/// Rolls every `*.log` in `dir` over `cap`, skipping links and files in their back-off. A
/// failure is logged once and puts the file in back-off until `now + pace.backoff`.
fn scan(
    dir: &Path,
    cap: u64,
    pace: Pace,
    roll: &mut Roller,
    failing: &mut BTreeMap<PathBuf, Instant>,
    #[cfg(test)] probe: &Option<std::sync::mpsc::Sender<()>>,
) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let path = e.path();
        if !is_log(&path) {
            continue;
        }
        // `DirEntry::metadata` does not follow a link; `roll_in_place` refuses one too.
        if !e.metadata().is_ok_and(|m| m.is_file() && m.len() > cap) || crate::host::is_link(&path)
        {
            failing.remove(&path);
            continue;
        }
        if failing
            .get(&path)
            .is_some_and(|until| Instant::now() < *until)
        {
            #[cfg(test)]
            if let Some(p) = probe {
                let _ = p.send(());
            }
            continue;
        }
        match roll(&path, cap) {
            Ok(_) => {
                failing.remove(&path);
            }
            Err(err) => {
                log::warn!(
                    "supervisor: {}: not rolled (not tried again for {}s): {err}",
                    path.display(),
                    pace.backoff.as_secs()
                );
                failing.insert(path, Instant::now() + pace.backoff);
            }
        }
        #[cfg(test)]
        if let Some(p) = probe {
            let _ = p.send(());
        }
    }
}

/// Whether `p` is named `*.log` (not `.log.1`, not a temp file).
fn is_log(p: &Path) -> bool {
    p.extension()
        .and_then(|x| x.to_str())
        .is_some_and(|x| x.eq_ignore_ascii_case("log"))
}

/// Whether the notification in `buf` (`n` bytes) names a `*.log` file, or can't be read (an
/// overflow comes back empty): then it is a "look".
fn names_a_log(buf: &[u32], n: u32) -> bool {
    if n == 0 {
        return true;
    }
    let bytes: &[u8] = {
        // SAFETY: a u32 slice is valid as bytes for its whole length.
        unsafe { std::slice::from_raw_parts(buf.as_ptr().cast(), std::mem::size_of_val(buf)) }
    };
    let n = (n as usize).min(bytes.len());
    let mut at = 0usize;
    // FILE_NOTIFY_INFORMATION: next offset u32, action u32, name length (bytes) u32, UTF-16 name.
    while at + 12 <= n {
        let u = |o: usize| u32::from_le_bytes(bytes[at + o..at + o + 4].try_into().unwrap());
        let (next, len) = (u(0) as usize, u(8) as usize);
        let end = at + 12 + len;
        if end > n {
            return true;
        }
        let name: Vec<u16> = bytes[at + 12..end]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        if is_log(Path::new(&String::from_utf16_lossy(&name))) {
            return true;
        }
        if next == 0 {
            return false;
        }
        at += next;
    }
    false
}

/// Cancels the pending request and waits for it to end.
///
/// # Safety
/// `ov` is the request made on `folder`, still alive.
unsafe fn cancel(folder: &H, ov: &OVERLAPPED) {
    let mut n = 0u32;
    CancelIoEx(folder.get(), ov);
    GetOverlappedResult(folder.get(), ov, &mut n, 1);
}

#[allow(clippy::too_many_arguments)]
fn watch(
    dir: &Path,
    cap: u64,
    pace: Pace,
    mut roll: Roller,
    folder: &H,
    io_ev: &H,
    quit: &H,
    #[cfg(test)] probe: Option<std::sync::mpsc::Sender<()>>,
) {
    let mut failing = BTreeMap::new();
    // DWORD-aligned, as the call needs.
    let mut buf = [0u32; 1024];
    let mut look = true;
    loop {
        // SAFETY: `ov` and `buf` outlive the request: every path out of this block waits for
        // the request to finish or be cancelled first.
        unsafe {
            let mut ov: OVERLAPPED = std::mem::zeroed();
            ov.hEvent = io_ev.get();
            ResetEvent(io_ev.get());
            let ok = ReadDirectoryChangesW(
                folder.get(),
                buf.as_mut_ptr().cast(),
                std::mem::size_of_val(&buf) as u32,
                0,
                FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE,
                std::ptr::null_mut(),
                &mut ov,
                None,
            );
            if ok == 0 {
                log::warn!(
                    "supervisor: logs folder not watched: {}",
                    io::Error::last_os_error()
                );
                return;
            }
            let mut n = 0u32;
            // Looked at after the request is pending: a change during the look is not lost.
            if look {
                scan(
                    dir,
                    cap,
                    pace,
                    &mut roll,
                    &mut failing,
                    #[cfg(test)]
                    &probe,
                );
            }
            // At least `min_gap` between looks, waiting on quit so a stop is not held up.
            if WaitForSingleObject(quit.get(), pace.min_gap.as_millis() as u32) == WAIT_OBJECT_0 {
                cancel(folder, &ov);
                return;
            }
            let hs = [io_ev.get(), quit.get()];
            let r = WaitForMultipleObjects(2, hs.as_ptr(), 0, INFINITE);
            if r != WAIT_OBJECT_0 {
                // Quit (or a failed wait): cancel and wait out the request.
                cancel(folder, &ov);
                return;
            }
            if GetOverlappedResult(folder.get(), &ov, &mut n, 0) == 0 {
                if GetLastError() == ERROR_OPERATION_ABORTED {
                    return;
                }
                n = 0;
            }
            look = names_a_log(&buf, n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch;
    use std::io::Write;
    use std::time::{Duration, Instant};

    fn until(what: &str, mut f: impl FnMut() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(20), "timed out: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn len(p: &Path) -> u64 {
        std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
    }

    #[test]
    fn a_flushing_writer_is_held_to_the_cap_and_its_handle_keeps_appending() {
        let dir = scratch::Scratch::new("hideout-logwatch", "chatty");
        let logs = dir.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let path = logs.join("m.log");
        let cap = 20_000u64;
        let watch = LogWatch::start(&logs, cap).unwrap();
        // The module's handle, as the supervisor opens it for a start.
        let mut module = crate::host::open_module_log(&path, cap).unwrap();
        let mut n = 0u32;
        let t = Instant::now();
        // A fake endless writer; it commits now and then, which is when Windows tells the watcher.
        while t.elapsed() < Duration::from_secs(10) && !path.with_file_name("m.log.1").exists() {
            n += 1;
            module
                .write_all(
                    format!(
                        "{n:07} {}
",
                        "y".repeat(72)
                    )
                    .as_bytes(),
                )
                .unwrap();
            if n.is_multiple_of(100) {
                module.sync_all().unwrap();
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(
            path.with_file_name("m.log.1").exists(),
            "never rolled after {n} lines"
        );
        // The roll is done once the live file starts with its note.
        until("the roll is done", || {
            std::fs::read_to_string(&path).is_ok_and(|t| t.starts_with("[hideout: log passed"))
        });
        // The same handle goes on appending after the roll, into the live file.
        module
            .write_all(
                b"after the roll
",
            )
            .unwrap();
        module.sync_all().unwrap();
        until("the line is in the live file", || {
            std::fs::read_to_string(&path).is_ok_and(|t| {
                t.ends_with(
                    "after the roll
",
                )
            })
        });
        assert!(len(&path) < cap);
        assert!(len(&path.with_file_name("m.log.1")) <= cap / 2);
        drop(watch);
    }

    #[test]
    fn a_log_over_the_cap_is_rolled_when_the_module_lets_go_of_it() {
        let dir = scratch::Scratch::new("hideout-logwatch", "exit");
        let logs = dir.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let path = logs.join("e.log");
        let cap = 10_000u64;
        let watch = LogWatch::start(&logs, cap).unwrap();
        let mut module = crate::host::open_module_log(&path, cap).unwrap();
        module.write_all(&vec![b'e'; 50_000]).unwrap();
        // The module exits: its handle closes.
        drop(module);
        until("rolled at exit", || {
            len(&path) <= cap && path.with_file_name("e.log.1").exists()
        });
        drop(watch);
    }

    #[test]
    fn a_log_opened_before_the_watcher_started_is_covered() {
        let dir = scratch::Scratch::new("hideout-logwatch", "adopted");
        let logs = dir.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let path = logs.join("old.log");
        let cap = 10_000u64;
        // An adopted module: its handle exists, and its log is already over the cap.
        let mut module = crate::host::open_module_log(&path, cap).unwrap();
        module.write_all(&vec![b'a'; 15_000]).unwrap();
        let watch = LogWatch::start(&logs, cap).unwrap();
        until("rolled at start", || {
            std::fs::read(&path).is_ok_and(|b| b.starts_with(b"[hideout: log passed"))
        });
        // It goes on writing through the same handle, over the cap again.
        module.write_all(&vec![b'b'; 12_000]).unwrap();
        module.write_all(b"newest\n").unwrap();
        module.sync_all().unwrap();
        let old = path.with_file_name("old.log.1");
        // The first roll's copy is replaced by the second's, which holds the newest line.
        until("rolled again", || {
            len(&path) < cap
                && std::fs::read(&old).is_ok_and(|b| {
                    b.ends_with(
                        b"newest
",
                    )
                })
        });
        module
            .write_all(
                b"post
",
            )
            .unwrap();
        module.sync_all().unwrap();
        until("the handle still writes", || {
            std::fs::read(&path).is_ok_and(|b| {
                b.ends_with(
                    b"post
",
                )
            })
        });
        drop(watch);
    }

    /// A roll that always fails, counted.
    fn counting(n: Arc<std::sync::atomic::AtomicUsize>, real: bool) -> Roller {
        Box::new(move |p, cap| {
            n.fetch_add(1, Ordering::SeqCst);
            if real {
                crate::host::roll_in_place(p, cap)
            } else {
                Err(io::Error::other("test: always fails"))
            }
        })
    }

    #[test]
    fn a_failing_roll_is_not_retried_in_a_loop() {
        use std::sync::atomic::AtomicUsize;
        let dir = scratch::Scratch::new("hideout-logwatch", "failing");
        let logs = dir.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let path = logs.join("f.log");
        let cap = 1000u64;
        // A folder where `.1` goes: the real roll fails after writing its temp file.
        std::fs::create_dir_all(logs.join("f.log.1")).unwrap();
        std::fs::write(&path, vec![b'f'; 5000]).unwrap();
        let attempts = Arc::new(AtomicUsize::new(0));
        let pace = Pace {
            min_gap: Duration::from_millis(50),
            backoff: Duration::from_secs(30),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let watch =
            LogWatch::start_probed(&logs, cap, pace, counting(attempts.clone(), true), Some(tx))
                .unwrap();
        // The first scan makes the one attempt (the probe fires after it).
        let wait = Duration::from_secs(60);
        rx.recv_timeout(wait).expect("the first scan");
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        // Each flushed write is a notice; wait for the scan it brings, three times over. Every
        // one must find the file in its back-off, so still one attempt (no clock involved).
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        for _ in 0..3 {
            f.write_all(
                b"more
",
            )
            .unwrap();
            f.sync_all().unwrap();
            rx.recv_timeout(wait).expect("a scan after the write");
            assert_eq!(attempts.load(Ordering::SeqCst), 1);
        }
        // No temp files are left in the logs folder, and the live file was not touched.
        let names: Vec<_> = std::fs::read_dir(&logs)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
        assert!(len(&path) >= 5000);
        drop(watch);
    }

    #[test]
    fn a_read_only_earlier_file_does_not_loop_either() {
        use std::sync::atomic::AtomicUsize;
        let dir = scratch::Scratch::new("hideout-logwatch", "readonly");
        let logs = dir.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let path = logs.join("r.log");
        std::fs::write(logs.join("r.log.1"), b"old").unwrap();
        let mut perm = std::fs::metadata(logs.join("r.log.1"))
            .unwrap()
            .permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(logs.join("r.log.1"), perm).unwrap();
        std::fs::write(&path, vec![b'r'; 5000]).unwrap();
        let attempts = Arc::new(AtomicUsize::new(0));
        let pace = Pace {
            min_gap: Duration::from_millis(50),
            backoff: Duration::from_secs(30),
        };
        let watch =
            LogWatch::start_with(&logs, 1000, pace, counting(attempts.clone(), true)).unwrap();
        until("the first attempt", || attempts.load(Ordering::SeqCst) >= 1);
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        for _ in 0..30 {
            f.write_all(b"more\n").unwrap();
            f.sync_all().unwrap();
            std::thread::sleep(Duration::from_millis(30));
        }
        // Whether or not the system lets a read-only file be replaced, attempts stay few.
        assert!(attempts.load(Ordering::SeqCst) <= 2);
        drop(watch);
        let mut perm = std::fs::metadata(logs.join("r.log.1"))
            .unwrap()
            .permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        let _ = std::fs::set_permissions(logs.join("r.log.1"), perm);
    }

    #[test]
    fn scans_are_spaced_by_the_minimum_gap_and_a_name_filter_holds() {
        use std::sync::atomic::AtomicUsize;
        let dir = scratch::Scratch::new("hideout-logwatch", "gap");
        let logs = dir.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let path = logs.join("g.log");
        std::fs::write(&path, vec![b'g'; 5000]).unwrap();
        let attempts = Arc::new(AtomicUsize::new(0));
        let pace = Pace {
            min_gap: Duration::from_millis(300),
            backoff: Duration::ZERO,
        };
        let watch =
            LogWatch::start_with(&logs, 1000, pace, counting(attempts.clone(), false)).unwrap();
        // A module that flushes constantly into a log that always fails to roll and has no
        // back-off: attempts are at most one per gap.
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(1500) {
            f.write_all(b"more\n").unwrap();
            f.sync_all().unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            attempts.load(Ordering::SeqCst) <= 6,
            "{}",
            attempts.load(Ordering::SeqCst)
        );
        // Changes to a name that is not `*.log` ask for no look at all.
        drop(f);
        std::thread::sleep(Duration::from_millis(1000));
        let before = attempts.load(Ordering::SeqCst);
        let mut other = std::fs::File::create(logs.join("g.log.1.tmp")).unwrap();
        for _ in 0..20 {
            other.write_all(&[b'x'; 4096]).unwrap();
            other.sync_all().unwrap();
        }
        std::thread::sleep(Duration::from_millis(800));
        assert_eq!(attempts.load(Ordering::SeqCst), before);
        drop(watch);
    }

    #[test]
    fn a_small_log_is_left_alone_and_the_thread_ends_with_the_watcher() {
        let dir = scratch::Scratch::new("hideout-logwatch", "small");
        let logs = dir.join("logs");
        let watch = LogWatch::start(&logs, crate::host::MODULE_LOG_CAP).unwrap();
        let path = logs.join("s.log");
        let mut module = crate::host::open_module_log(&path, 1 << 20).unwrap();
        module.write_all(b"hello\nworld\n").unwrap();
        drop(module);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello\nworld\n");
        assert!(!path.with_file_name("s.log.1").exists());
        assert!(!watch.ended());
        let done = watch.done.clone();
        drop(watch);
        assert!(done.load(Ordering::SeqCst));
    }
}
