// SPDX-License-Identifier: MIT
//! Rolls the modules' own logs (`logs\<id>.log`) that are over their cap, on the file system's notice (#1830).
//!
//! The module's stderr stays the plain file handle it always was (opened for append), so it
//! works the same for a module the hub started and for one a later hub adopts. What is new is
//! one thread for the hub's life that blocks on a directory change notification for the `logs`
//! folder (size and last-write changes) and, when told, looks at the module logs there and rolls any over
//! the cap with [`crate::host::roll_in_place`]. Nothing here polls, and nothing runs while no
//! log changes. The folder is watched, not handles, so an adopted module's log is covered too.
//!
//! Limits, stated plainly. Windows does not report a log's growth on each write: the change
//! is reported when the file is flushed or its last handle closes (measured here: a handle that
//! keeps appending without a flush gets no notice for as long as a test could wait). So this
//! rolls a log at the hub's start (which covers adopted modules), when a module's last handle
//! to it closes (exit, restart), and when a module flushes; it does NOT stop one module run
//! from growing a log past the cap between those points. Bytes appended between the copy and
//! the emptying of a roll are lost. A failed roll leaves the file as it was and is tried again
//! on the next notification (one log line per file until it works).

use std::collections::BTreeSet;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_OPERATION_ABORTED, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, INFINITE,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

/// A raw handle moved to the watcher thread, which closes it.
struct H(usize);

impl H {
    fn get(&self) -> HANDLE {
        self.0 as HANDLE
    }
}

/// The watcher of a hub's `logs` folder. Dropping it stops the thread and waits for it.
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
        std::fs::create_dir_all(dir)?;
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: plain calls with valid arguments; each handle made here is closed exactly once,
        // by the thread (or below, when the thread can't start).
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
                watch(&path, cap, &f, &i, &q);
                // SAFETY: the thread owns these three handles.
                unsafe {
                    CloseHandle(f.get());
                    CloseHandle(i.get());
                    CloseHandle(q.get());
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
                // The closure (and its handles) were dropped unrun: close them here.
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
        // SAFETY: the event stays open until the thread, joined below, closes it.
        unsafe { SetEvent(self.quit as HANDLE) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Rolls every `*.log` in `dir` over `cap`. Files that fail are logged once until they work.
fn scan(dir: &Path, cap: u64, failing: &mut BTreeSet<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let path = e.path();
        if path.extension().and_then(|x| x.to_str()) != Some("log") {
            continue;
        }
        if !e.metadata().is_ok_and(|m| m.is_file() && m.len() > cap) {
            continue;
        }
        match crate::host::roll_in_place(&path, cap) {
            Ok(_) => {
                failing.remove(&path);
            }
            Err(err) => {
                if failing.insert(path.clone()) {
                    log::warn!("supervisor: {}: not rolled: {err}", path.display());
                }
            }
        }
    }
}

fn watch(dir: &Path, cap: u64, folder: &H, io_ev: &H, quit: &H) {
    let mut failing = BTreeSet::new();
    // DWORD-aligned, as the call needs; the contents are not read: any change means "look".
    let mut buf = [0u32; 1024];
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
            // Looked at after the request is pending: a change during the look is not lost.
            scan(dir, cap, &mut failing);
            let hs = [io_ev.get(), quit.get()];
            let r = WaitForMultipleObjects(2, hs.as_ptr(), 0, INFINITE);
            let mut n = 0u32;
            if r != WAIT_OBJECT_0 {
                // Quit (or a failed wait): cancel and wait out the request.
                CancelIoEx(folder.get(), &ov);
                GetOverlappedResult(folder.get(), &ov, &mut n, 1);
                return;
            }
            if GetOverlappedResult(folder.get(), &ov, &mut n, 0) == 0
                && GetLastError() == ERROR_OPERATION_ABORTED
            {
                return;
            }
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
        until("rolled at start", || len(&path) <= cap);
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
