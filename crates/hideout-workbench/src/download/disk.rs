//! The disk, as a small trait (G4e): free space on a volume and the partial file, so tests can
//! fake a full disk and an unknown reading.
//!
//! The partial file is opened **once per run**, for reading and writing, with no write or delete
//! sharing, so no other process (or second run of the same request) can write to it while its
//! bytes are checked and appended, and the link-refusing, link-count-checking open is the check
//! itself (not a look beforehand). The finished file is moved to its name through that same
//! handle, and never over an existing file.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// A partial file, open and held by one run.
pub trait Part: Read + Write + Seek + Send {
    /// Its length now.
    fn size(&self) -> io::Result<u64>;
    /// Cuts it to `n` bytes (0 to start over).
    fn set_len(&mut self, n: u64) -> io::Result<()>;
    /// Flushes to the disk.
    fn finish(&mut self) -> io::Result<()>;
    /// Moves this very file to `to`, failing with `AlreadyExists` if anything is there.
    fn rename_no_replace(&mut self, to: &Path) -> io::Result<()>;
}

/// The disk.
pub trait Disk: Send + Sync {
    /// Bytes free for this user on the volume of `dir`; `None` when it can't be read.
    fn free(&self, dir: &Path) -> Option<u64>;
    /// Opens (or makes) the partial file for this run alone. Refused (`PermissionDenied`) when it
    /// is a link, a folder or has another hard link; a file another run holds is a sharing
    /// violation ([`is_busy`]).
    fn open_part(&self, path: &Path) -> io::Result<Box<dyn Part>>;
}

/// Whether an open failed because another run holds the file.
pub fn is_busy(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(32 | 33))
}

/// The real disk.
pub struct RealDisk;

struct RealPart {
    file: File,
    path: PathBuf,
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

impl Read for RealPart {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.file.read(b)
    }
}

impl Write for RealPart {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.file.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Seek for RealPart {
    fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
        self.file.seek(p)
    }
}

impl Part for RealPart {
    fn size(&self) -> io::Result<u64> {
        self.file.metadata().map(|m| m.len())
    }

    fn set_len(&mut self, n: u64) -> io::Result<()> {
        self.file.set_len(n)?;
        self.file.seek(SeekFrom::Start(n)).map(|_| ())
    }

    fn finish(&mut self) -> io::Result<()> {
        self.file.flush()?;
        self.file.sync_all()
    }

    #[cfg(windows)]
    fn rename_no_replace(&mut self, to: &Path) -> io::Result<()> {
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            FileRenameInfo, SetFileInformationByHandle, FILE_RENAME_INFO,
        };
        let name: Vec<u16> = to.as_os_str().encode_wide().collect();
        let head = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
        let bytes = head + name.len() * 2 + 2;
        // 8-byte aligned, zeroed: ReplaceIfExists is false, there is no root folder.
        let mut buf = vec![0u64; bytes.div_ceil(8)];
        let base = buf.as_mut_ptr().cast::<u8>();
        // SAFETY: `buf` holds `bytes` zeroed bytes, aligned for FILE_RENAME_INFO; the writes stay
        // inside it (the name and its NUL end at `head + name.len() * 2 + 2`).
        unsafe {
            let info = base.cast::<FILE_RENAME_INFO>();
            (*info).FileNameLength = u32::try_from(name.len() * 2)
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
            std::ptr::copy_nonoverlapping(name.as_ptr(), base.add(head).cast::<u16>(), name.len());
            let ok = SetFileInformationByHandle(
                self.file.as_raw_handle(),
                FileRenameInfo,
                base.cast(),
                u32::try_from(bytes).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?,
            );
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        self.path = to.to_path_buf();
        Ok(())
    }

    #[cfg(not(windows))]
    fn rename_no_replace(&mut self, to: &Path) -> io::Result<()> {
        std::fs::hard_link(&self.path, to)?;
        std::fs::remove_file(&self.path)?;
        self.path = to.to_path_buf();
        Ok(())
    }
}

impl Disk for RealDisk {
    fn free(&self, dir: &Path) -> Option<u64> {
        free_space(dir)
    }

    fn open_part(&self, path: &Path) -> io::Result<Box<dyn Part>> {
        let mut o = OpenOptions::new();
        o.read(true).write(true).create(true).truncate(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // GENERIC_READ | GENERIC_WRITE | DELETE (the handle renames its own file); readers
            // only (FILE_SHARE_READ): nobody else may write to it or delete it meanwhile; a link
            // is opened as the link (FILE_FLAG_OPEN_REPARSE_POINT) and then refused.
            o.access_mode(0x8000_0000 | 0x4000_0000 | 0x0001_0000)
                .share_mode(1)
                .custom_flags(0x0020_0000);
        }
        let file = o.open(path)?;
        check_plain(&file)?;
        Ok(Box::new(RealPart {
            file,
            path: path.to_path_buf(),
        }))
    }
}

/// Refuses an open handle that is not a plain file with one name: a link, a folder or a file
/// with another hard link (writing to it would change that other name too).
#[cfg(windows)]
fn check_plain(f: &File) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    // SAFETY: a zeroed plain-data struct; the handle is valid for the call.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.dwFileAttributes & (0x400 | 0x10) != 0 || info.nNumberOfLinks != 1 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "not a plain file",
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
fn check_plain(f: &File) -> io::Result<()> {
    let m = f.metadata()?;
    if m.is_file() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "not a plain file",
        ))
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
