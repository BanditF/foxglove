// SPDX-License-Identifier: MIT
//! A test's folder under the build target, removed when it drops, so also when the test fails.
//! For integration tests: `#[path = "../../../tests/support/scratch.rs"] mod scratch;`.

use std::ops::Deref;
use std::path::{Path, PathBuf};

/// Hold it for as long as the folder is used: a temporary is removed at the end of its statement.
#[must_use]
pub struct Scratch(PathBuf);

impl Scratch {
    /// An empty folder `<target tmp>\<group>\<process id>-<name>`.
    pub fn new(group: &str, name: &str) -> Scratch {
        // Not %TEMP%: a dev folder must not be writable by other accounts, and a PC's temp folder
        // often is (sandbox users, services).
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(group)
            .join(format!("{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // `remove_dir_all` takes names as the file system holds them (also ones that are not
        // Unicode) and removes a junction itself, never what it leads to. A failure is only
        // printed: a panic here would hide why the test failed.
        match std::fs::remove_dir_all(&self.0) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                eprintln!("test folder left behind: {}: {e}", self.0.display());
            }
            _ => {}
        }
    }
}
