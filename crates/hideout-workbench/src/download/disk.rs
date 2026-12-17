//! The disk, as a small trait (G4e): free space on a volume and the partial file's writer, so
//! tests can fake a full disk and an unknown reading. Everything else the downloader does to
//! files goes through the repo's own helpers (`hideout_acl` for atomic writes and replaces).

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

/// A partial file being written.
pub trait Part: Write + Send {
    /// Flushes to the disk.
    fn finish(&mut self) -> io::Result<()>;
}

/// The disk.
pub trait Disk: Send + Sync {
    /// Bytes free for this user on the volume of `dir`; `None` when it can't be read.
    fn free(&self, dir: &Path) -> Option<u64>;
    /// Opens a partial file: from the start (`append` false: emptied) or at its end. A link or
    /// anything but a plain file at `path` is refused.
    fn open_part(&self, path: &Path, append: bool) -> io::Result<Box<dyn Part>>;
}

/// The real disk.
pub struct RealDisk;

struct RealPart(File);

impl Write for RealPart {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Part for RealPart {
    fn finish(&mut self) -> io::Result<()> {
        self.0.flush()?;
        self.0.sync_all()
    }
}

/// Whether `m` is a link or junction.
pub fn is_reparse(m: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}

impl Disk for RealDisk {
    fn free(&self, dir: &Path) -> Option<u64> {
        free_space(dir)
    }

    fn open_part(&self, path: &Path, append: bool) -> io::Result<Box<dyn Part>> {
        match std::fs::symlink_metadata(path) {
            Ok(m) if !m.is_file() || is_reparse(&m) => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "not a plain file",
                ))
            }
            Ok(_) | Err(_) => {}
        }
        let mut o = OpenOptions::new();
        o.create(true).write(true);
        if append {
            o.append(true);
        } else {
            o.truncate(true);
        }
        Ok(Box::new(RealPart(o.open(path)?)))
    }
}

#[cfg(windows)]
fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    // The nearest folder that exists: the downloads folder is made later.
    let mut d = Some(dir);
    while let Some(p) = d {
        if p.is_dir() {
            break;
        }
        d = p.parent();
    }
    let wide: Vec<u16> = d?.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    // SAFETY: `wide` is NUL-terminated and outlives the call; the other two outputs are null.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

#[cfg(not(windows))]
fn free_space(_dir: &Path) -> Option<u64> {
    None
}
