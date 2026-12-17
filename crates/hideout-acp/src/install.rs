//! The pinned install, checked and held (security review M2, S4).
//!
//! [`EngineSpec::verify`] opens every pinned file with read sharing only (no write, no delete),
//! hashes it through that handle, and refuses any other file in the install folder (a planted
//! DLL beside the program would load first). The [`VerifiedInstall`] it returns keeps those
//! handles open: while it lives, no pinned file can be written, replaced or renamed, and the
//! folders above them can't be renamed either. [`crate::Engine::start`] verifies by itself,
//! spawns the program from the held path, and keeps the install until the engine ends, so the
//! bytes that start are the bytes that were checked.
//!
//! Residual: a new file can still be created in the folder after the check (Windows offers no
//! share mode against that on a directory); the folder is the On-call-placed runtime folder,
//! writable only by the user, the same rights the engine runs with.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::engine::{hex, inside, EngineProblem, EngineSpec};

/// An install whose pinned files matched their digests and are held open against change.
/// Not `Clone`: one per engine start, dropped when the engine ends.
#[derive(Debug)]
pub struct VerifiedInstall {
    root: PathBuf,
    program: PathBuf,
    /// The pinned files, open with read sharing only.
    _held: Vec<File>,
}

impl VerifiedInstall {
    /// The program's absolute path, inside the held install.
    pub fn program(&self) -> &Path {
        &self.program
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

/// Opens `path` for reading, sharing read only: nobody may write, delete or rename it (or a
/// folder above it) while the handle is open. Reparse points are not followed.
fn open_held(path: &Path) -> std::io::Result<File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x1;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        o.share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    o.open(path)
}

fn sha256_of(f: &mut File) -> std::io::Result<String> {
    f.seek(SeekFrom::Start(0))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

fn norm(rel: &str) -> String {
    rel.replace('\\', "/").to_ascii_lowercase()
}

/// Every file under `dir` (recursively), as `/`-separated lowercase paths relative to `root`.
/// A link or junction anywhere is an error: the install is plain files and folders.
fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), EngineProblem> {
    let rd = std::fs::read_dir(dir).map_err(|_| EngineProblem::NotInstalled)?;
    for e in rd {
        let e = e.map_err(|_| EngineProblem::NotInstalled)?;
        let path = e.path();
        let rel = path
            .strip_prefix(root)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let meta = std::fs::symlink_metadata(&path).map_err(|_| EngineProblem::NotInstalled)?;
        if meta.file_type().is_symlink() || is_reparse(&meta) {
            return Err(EngineProblem::Damaged { path: rel });
        }
        if meta.is_dir() {
            walk(root, &path, out)?;
        } else {
            out.push(norm(&rel));
        }
    }
    Ok(())
}

#[cfg(windows)]
fn is_reparse(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse(_: &std::fs::Metadata) -> bool {
    false
}

impl EngineSpec {
    /// Checks the install at `install` (an absolute folder) against the pins and holds it:
    /// - no file list recorded: [`EngineProblem::NotPinned`];
    /// - the program unpinned, or `install` relative: [`EngineProblem::Spec`];
    /// - the program missing: [`EngineProblem::NotInstalled`];
    /// - a pinned file missing or different, or any file that has no pin:
    ///   [`EngineProblem::Damaged`].
    pub fn verify(&self, install: &Path) -> Result<VerifiedInstall, EngineProblem> {
        self.check()?;
        if !install.is_absolute() {
            return Err(EngineProblem::Spec(
                "the install folder must be an absolute path".into(),
            ));
        }
        if self.files.is_empty() {
            return Err(EngineProblem::NotPinned);
        }
        if !self
            .files
            .iter()
            .any(|f| norm(&f.path) == norm(&self.program))
        {
            return Err(EngineProblem::Spec("the program has no pin".into()));
        }
        let program = inside(install, &self.program)?;
        if !program.is_file() {
            return Err(EngineProblem::NotInstalled);
        }
        let mut held = Vec::with_capacity(self.files.len());
        for f in &self.files {
            let damaged = || EngineProblem::Damaged {
                path: f.path.clone(),
            };
            // Access denied is not a changed file: the page's next step differs.
            let mut file = open_held(&inside(install, &f.path)?).map_err(|e| {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    EngineProblem::Denied {
                        path: f.path.clone(),
                    }
                } else {
                    damaged()
                }
            })?;
            match sha256_of(&mut file) {
                Ok(d) if d == f.sha256 => held.push(file),
                _ => return Err(damaged()),
            }
        }
        let pinned: Vec<String> = self.files.iter().map(|f| norm(&f.path)).collect();
        let mut found = Vec::new();
        walk(install, install, &mut found)?;
        if let Some(extra) = found.into_iter().find(|p| !pinned.contains(p)) {
            return Err(EngineProblem::Damaged { path: extra });
        }
        Ok(VerifiedInstall {
            root: install.to_path_buf(),
            program,
            _held: held,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::FilePin;

    const D: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    fn spec(files: Vec<FilePin>) -> EngineSpec {
        let mut s = crate::engine::tests_support::spec();
        s.files = files;
        s
    }

    fn pin(path: &str, sha: &str) -> FilePin {
        FilePin {
            path: path.into(),
            sha256: sha.into(),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        // Next to the test binary, inside the target folder.
        let exe = std::env::current_exe().unwrap();
        let dir = exe
            .parent()
            .unwrap()
            .join(format!("hideout-acp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        dir
    }

    fn digest(p: &Path) -> String {
        sha256_of(&mut File::open(p).unwrap()).unwrap()
    }

    #[test]
    fn verify_needs_pins_program_and_matching_bytes() {
        let dir = scratch("verify");
        assert_eq!(
            spec(vec![]).verify(&dir).unwrap_err(),
            EngineProblem::NotPinned
        );
        assert!(matches!(
            spec(vec![pin("bin/agent.exe", D)]).verify(Path::new("relative")),
            Err(EngineProblem::Spec(_))
        ));
        assert_eq!(
            spec(vec![pin("bin/agent.exe", D)])
                .verify(&dir)
                .unwrap_err(),
            EngineProblem::NotInstalled
        );
        std::fs::write(dir.join("bin/agent.exe"), b"engine").unwrap();
        assert!(matches!(
            spec(vec![pin("bin/agent.exe", D)]).verify(&dir),
            Err(EngineProblem::Damaged { .. })
        ));
        let real = digest(&dir.join("bin/agent.exe"));
        let ok = spec(vec![pin("bin/agent.exe", &real)])
            .verify(&dir)
            .unwrap();
        assert_eq!(ok.program(), dir.join("bin").join("agent.exe"));
        drop(ok);
        assert!(matches!(
            spec(vec![pin("bin/agent.exe", &real), pin("bin/other.dll", D)]).verify(&dir),
            Err(EngineProblem::Damaged { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unpinned_file_in_the_install_is_refused() {
        let dir = scratch("planted");
        std::fs::write(dir.join("bin/agent.exe"), b"engine").unwrap();
        let real = digest(&dir.join("bin/agent.exe"));
        std::fs::write(dir.join("bin/version.dll"), b"planted").unwrap();
        assert_eq!(
            spec(vec![pin("bin/agent.exe", &real)])
                .verify(&dir)
                .unwrap_err(),
            EngineProblem::Damaged {
                path: "bin/version.dll".into()
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn held_files_cannot_be_written_or_deleted_while_the_install_lives() {
        let dir = scratch("held");
        let exe = dir.join("bin/agent.exe");
        std::fs::write(&exe, b"engine").unwrap();
        let held = spec(vec![pin("bin/agent.exe", &digest(&exe))])
            .verify(&dir)
            .unwrap();
        assert!(std::fs::OpenOptions::new().write(true).open(&exe).is_err());
        assert!(std::fs::remove_file(&exe).is_err());
        assert!(std::fs::rename(dir.join("bin"), dir.join("moved")).is_err());
        drop(held);
        assert!(std::fs::OpenOptions::new().write(true).open(&exe).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
