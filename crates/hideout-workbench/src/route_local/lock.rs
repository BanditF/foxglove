//! Thicket's GPU lock (Arete `src/thicket_ai/lock.py`), taken from Rust: an exclusive OS lock on
//! byte 0 of the lock file (what `msvcrt.locking` takes there), and the holder record beside it
//! (`<file>.holder`: `{"pid", "purpose", "since"}`, for words only). The OS drops the lock when
//! the holder ends, a crash included, so it is never left stuck.
//!
//! The wait is one overlapped lock request and one wait on its event with the time limit, then
//! a cancel: no polling and no sleep.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// The lock, held until dropped.
pub struct GpuFileLock {
    #[cfg(windows)]
    file: std::fs::File,
    #[allow(dead_code)]
    path: PathBuf,
}

/// The holder record's path: the lock file's name plus `.holder`, beside it.
pub fn holder_path(lock: &Path) -> PathBuf {
    let mut name = lock.file_name().unwrap_or_default().to_os_string();
    name.push(".holder");
    lock.with_file_name(name)
}

/// Writes the holder record. Informational: a failure changes nothing.
fn write_holder(lock: &Path, purpose: &str) {
    let info = serde_json::json!({
        "pid": std::process::id(),
        "purpose": purpose,
        "since": now_local(),
    });
    let _ = std::fs::write(holder_path(lock), info.to_string());
}

/// This PC's time to the second, as Thicket writes it (`2026-12-08T14:05:09`).
fn now_local() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::GetLocalTime;
        // SAFETY: plain out value.
        let t = unsafe {
            let mut t = std::mem::zeroed();
            GetLocalTime(&mut t);
            t
        };
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
        )
    }
    #[cfg(not(windows))]
    {
        let s = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!("{s}")
    }
}

/// Takes the lock at `path` for `purpose`, waiting at most `wait`. `waiting` is called once
/// when someone else holds it at the first ask. None when it stayed held, or the file can't
/// be opened.
pub fn acquire(
    path: &Path,
    purpose: &str,
    wait: Duration,
    waiting: &mut dyn FnMut(),
) -> Option<GpuFileLock> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).ok()?;
    }
    // Byte 0 must exist, as lock.py makes it: a plain handle writes it, the locking handle
    // below is overlapped.
    {
        let mut f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .ok()?;
        if f.metadata().ok()?.len() == 0 {
            use std::io::Write;
            f.write_all(&[0]).ok()?;
        }
    }
    let held = imp::lock(path, wait, waiting)?;
    write_holder(path, purpose);
    Some(held)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_IO_PENDING, HANDLE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, UnlockFileEx, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE,
        LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

    /// An OVERLAPPED at offset 0 with `event`.
    fn at_zero(event: HANDLE) -> OVERLAPPED {
        // SAFETY: plain data; zero is valid.
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = event;
        ov
    }

    pub(super) fn lock(
        path: &Path,
        wait: Duration,
        waiting: &mut dyn FnMut(),
    ) -> Option<GpuFileLock> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .open(path)
            .ok()?;
        let h = file.as_raw_handle() as HANDLE;
        // SAFETY: a manual-reset event, closed below on every path.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if event.is_null() {
            return None;
        }
        let got = (|| {
            let mut ov = at_zero(event);
            // SAFETY: a valid handle and an OVERLAPPED that outlives the request.
            let now = unsafe {
                LockFileEx(
                    h,
                    LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                    0,
                    1,
                    0,
                    &mut ov,
                )
            };
            if now != 0 {
                return true;
            }
            waiting();
            let mut ov = at_zero(event);
            // SAFETY: as above; the request is finished (done, or cancelled and waited for)
            // before `ov` goes out of scope.
            unsafe {
                if LockFileEx(h, LOCKFILE_EXCLUSIVE_LOCK, 0, 1, 0, &mut ov) != 0 {
                    return true;
                }
                if GetLastError() != ERROR_IO_PENDING {
                    return false;
                }
                let ms = wait.as_millis().min(u32::MAX as u128 - 1) as u32;
                let mut n = 0u32;
                if WaitForSingleObject(event, ms) == WAIT_OBJECT_0 {
                    return GetOverlappedResult(h, &ov, &mut n, 0) != 0;
                }
                CancelIoEx(h, &ov);
                // Cancelled, or granted just before the cancel: either way it is finished now.
                GetOverlappedResult(h, &ov, &mut n, 1) != 0
            }
        })();
        // SAFETY: our own event.
        unsafe { CloseHandle(event) };
        got.then(|| GpuFileLock {
            file,
            path: path.to_path_buf(),
        })
    }

    impl Drop for GpuFileLock {
        fn drop(&mut self) {
            let h = self.file.as_raw_handle() as HANDLE;
            let mut ov = at_zero(std::ptr::null_mut());
            // SAFETY: the handle that holds the lock; the unlock completes at once.
            unsafe { UnlockFileEx(h, 0, 1, 0, &mut ov) };
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub(super) fn lock(path: &Path, _: Duration, _: &mut dyn FnMut()) -> Option<GpuFileLock> {
        Some(GpuFileLock {
            path: path.to_path_buf(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        // Beside the test program, in the build's target folder: never %TEMP%.
        let exe = std::env::current_exe().unwrap();
        let d = exe.parent().unwrap().join("scratch").join(name);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_holder_is_beside_the_lock() {
        assert_eq!(
            holder_path(Path::new(r"C:\AI\config\arete-gpu.lock")),
            PathBuf::from(r"C:\AI\config\arete-gpu.lock.holder")
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_held_lock_is_waited_for_until_its_limit_then_taken_once_free() {
        let dir = scratch("gpu-lock");
        let path = dir.join("arete-gpu.lock");
        let first = acquire(&path, "first", Duration::from_secs(1), &mut || {}).unwrap();
        let holder: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(holder_path(&path)).unwrap()).unwrap();
        assert_eq!(holder["purpose"], "first");
        assert_eq!(holder["pid"], std::process::id());
        assert!(holder["since"].as_str().unwrap().contains('T'));
        let mut told = 0;
        let t = std::time::Instant::now();
        let second = acquire(&path, "second", Duration::from_millis(200), &mut || {
            told += 1
        });
        assert!(second.is_none(), "still held");
        assert_eq!(told, 1, "said once that it waits");
        assert!(t.elapsed() >= Duration::from_millis(150), "it waited");
        drop(first);
        // Byte 0 is there (and can't be read while locked).
        assert_eq!(std::fs::read(&path).unwrap(), [0], "byte 0 made");
        let again = acquire(&path, "third", Duration::from_secs(1), &mut || told += 1);
        assert!(again.is_some(), "free again");
        assert_eq!(told, 1, "no wait when free");
    }
}
