// SPDX-License-Identifier: MIT
//! One writer at a time for a settings file shared by more than one process (`hideout.toml`,
//! #1553).
//!
//! A writer holds `<file>.lock` beside the file while it reads the file, merges its change and
//! replaces the file, so each writer starts from what the one before it saved. The lock file
//! stays in place; what is held is a lock on it that the system releases when the holder closes
//! it or ends, however it ends. Readers take no lock: the file is replaced whole.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How long a writer waits for another one before it answers busy.
pub const HUB_FILE_WAIT: Duration = Duration::from_secs(2);

/// Tests only: a view of the waits for a held settings file, so a test can prove a save really
/// waited instead of timing it.
#[cfg(feature = "test-probes")]
pub mod probes {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, MutexGuard};

    type Probe = Arc<dyn Fn() + Send + Sync>;

    static QUEUED: Mutex<BTreeMap<PathBuf, Probe>> = Mutex::new(BTreeMap::new());

    fn all() -> MutexGuard<'static, BTreeMap<PathBuf, Probe>> {
        QUEUED.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// From now on `probe` runs on a thread whose wait for `file` the system has queued behind
    /// another holder (never for a try that waits no time). The wait's time starts once `probe`
    /// returns, so a probe that blocks holds the waiter there. It must not panic: the queued
    /// request lives on that thread's stack.
    pub fn on_queued(file: &Path, probe: impl Fn() + Send + Sync + 'static) {
        all().insert(super::beside(file, ".lock"), Arc::new(probe));
    }

    #[cfg(windows)]
    pub(super) fn queued(lock_file: &Path) {
        let probe = all().get(lock_file).cloned();
        if let Some(probe) = probe {
            probe();
        }
    }
}

/// Holds `file`'s lock, reads `file` (`None`: there is none yet), asks `change` for the next
/// text and replaces the file with it. A `change` that returns no text writes nothing.
///
/// - Another holder for all of `wait`: [`io::ErrorKind::WouldBlock`], with the lock file's name
///   in the text, and nothing is read or written.
/// - A file that is there and can't be read is refused. `change` refuses one it can't parse.
/// - On any error the file is as it was.
///
/// `change` runs while the lock is held: it takes no other lock and calls no other writer.
pub fn hold_hub_file<T, E: From<io::Error>>(
    file: &Path,
    wait: Duration,
    change: impl FnOnce(Option<&str>) -> Result<(Option<String>, T), E>,
) -> Result<T, E> {
    let _held = lock(file, wait)?;
    let now = match std::fs::read_to_string(file) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let (next, out) = change(now.as_deref())?;
    if let Some(next) = next {
        replace(file, next.as_bytes())?;
    }
    Ok(out)
}

/// `file`'s name with `suffix` appended, in the same folder.
fn beside(file: &Path, suffix: &str) -> PathBuf {
    let mut name = file.file_name().map(OsString::from).unwrap_or_default();
    name.push(suffix);
    file.with_file_name(name)
}

/// Writes `bytes` to a new file of this writer's own beside `file`, flushes it and renames it
/// over `file`.
fn replace(file: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tmp = beside(
        file,
        &format!(
            ".{}.{}.{nanos}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ),
    );
    let mut options = OpenOptions::new();
    // Only a file that this call creates: never one already there, nor a link's target.
    options.write(true).create_new(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(
        &mut options,
        windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
    );
    let mut out = options.open(&tmp)?;
    let written = out.write_all(bytes).and_then(|()| out.sync_all());
    drop(out);
    let done = written.and_then(|()| std::fs::rename(&tmp, file));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

fn busy(lock_file: &Path) -> io::Error {
    let name = lock_file.file_name().unwrap_or(lock_file.as_os_str());
    io::Error::new(
        io::ErrorKind::WouldBlock,
        format!("{} is held", name.to_string_lossy()),
    )
}

/// The held lock: released on drop.
struct Held(File);

#[cfg(windows)]
fn lock(file: &Path, wait: Duration) -> io::Result<Held> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_OVERLAPPED,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let path = beside(file, ".lock");
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        crate::create_private_dir_all(dir)?;
    }
    let held = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        // No delete sharing: the file a writer holds stays the one the next writer opens.
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OVERLAPPED)
        .open(&path)
        .map_err(|e| {
            if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) {
                busy(&path)
            } else {
                e
            }
        })?;
    let meta = held.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is not an ordinary file", path.display()),
        ));
    }
    wait_for_lock(&held, wait, &path)?;
    Ok(Held(held))
}

/// Takes the exclusive lock on `file`'s first byte, waiting at most `wait` for it. `file` is
/// open for overlapped use, so the system queues the request and signals the event: nothing
/// polls.
#[cfg(windows)]
fn wait_for_lock(file: &File, wait: Duration, path: &Path) -> io::Result<()> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{
        ERROR_IO_PENDING, ERROR_LOCK_VIOLATION, ERROR_OPERATION_ABORTED, HANDLE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

    // SAFETY: no attributes and no name; a null result is checked before it is owned.
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new handle that nothing else owns.
    let event = unsafe { OwnedHandle::from_raw_handle(event) };
    let handle = file.as_raw_handle() as HANDLE;
    // SAFETY: OVERLAPPED is plain data, and all zero is its empty value (offset 0).
    let mut request: OVERLAPPED = unsafe { std::mem::zeroed() };
    request.hEvent = event.as_raw_handle() as HANDLE;
    let mut flags = LOCKFILE_EXCLUSIVE_LOCK;
    if wait.is_zero() {
        flags |= LOCKFILE_FAIL_IMMEDIATELY;
    }
    let refused = |e: io::Error| match e.raw_os_error().map(|c| c as u32) {
        Some(ERROR_LOCK_VIOLATION | ERROR_OPERATION_ABORTED) => busy(path),
        _ => e,
    };
    // SAFETY: `handle` is open for the call, and `request` and its event live until the request
    // is over (below).
    if unsafe { LockFileEx(handle, flags, 0, 1, 0, &mut request) } != 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    if e.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
        return Err(refused(e));
    }
    #[cfg(feature = "test-probes")]
    if !wait.is_zero() {
        probes::queued(path);
    }
    let ms = u32::try_from(wait.as_millis()).map_or(INFINITE - 1, |ms| ms.min(INFINITE - 1));
    // SAFETY: the event is open.
    if unsafe { WaitForSingleObject(request.hEvent, ms) } != WAIT_OBJECT_0 {
        // Give the request up. It may have been granted meanwhile: the result below says.
        // SAFETY: the request is this handle's own.
        unsafe { CancelIoEx(handle, &request) };
    }
    let mut bytes = 0;
    // Waits until the request is over, so `request` is not in use when it goes.
    // SAFETY: as above.
    if unsafe { GetOverlappedResult(handle, &request, &mut bytes, 1) } != 0 {
        return Ok(());
    }
    Err(refused(io::Error::last_os_error()))
}

#[cfg(windows)]
impl Drop for Held {
    fn drop(&mut self) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{ERROR_IO_PENDING, HANDLE};
        use windows_sys::Win32::Storage::FileSystem::UnlockFileEx;
        use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};

        let handle = self.0.as_raw_handle() as HANDLE;
        // SAFETY: as in `wait_for_lock`.
        let mut request: OVERLAPPED = unsafe { std::mem::zeroed() };
        // Unlocked here rather than left to the close, which may release it later.
        // SAFETY: `handle` is open, and `request` lives until the request is over.
        if unsafe { UnlockFileEx(handle, 0, 1, 0, &mut request) } == 0
            && io::Error::last_os_error().raw_os_error() == Some(ERROR_IO_PENDING as i32)
        {
            let mut bytes = 0;
            // SAFETY: as above.
            unsafe { GetOverlappedResult(handle, &request, &mut bytes, 1) };
        }
    }
}

/// Elsewhere a held lock answers busy at once: waiting for it would mean polling.
#[cfg(not(windows))]
fn lock(file: &Path, _wait: Duration) -> io::Result<Held> {
    let path = beside(file, ".lock");
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        crate::create_private_dir_all(dir)?;
    }
    let held = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    match held.try_lock() {
        Ok(()) => Ok(Held(held)),
        Err(std::fs::TryLockError::WouldBlock) => Err(busy(&path)),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}
