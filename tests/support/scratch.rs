// SPDX-License-Identifier: MIT
//! Test folders under the build target, removed when their owner ends, so also when the test
//! fails. Nothing a test makes goes into `%TEMP%` (`scripts/test_temp_folders.py` checks it).
//! For integration tests: `#[path = "../../../tests/support/scratch.rs"] mod scratch;`.
//! For unit tests: the same at the crate root, under `#[cfg(test)]` (in `app/src` the path is
//! `../../tests/support/scratch.rs`).
#![allow(dead_code)] // each crate that includes this uses its own part

use std::ops::Deref;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// An empty folder to put a test's files in, in place of `std::env::temp_dir()`: one for each
/// thread (the test runner gives each test its own), removed when that thread ends, also after a
/// panic. So a folder for several threads is asked for on the one that outlives the others.
pub fn temp_dir() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    thread_local! {
        static OWN: Scratch = Scratch::new("t", &NEXT.fetch_add(1, Ordering::Relaxed).to_string());
    }
    OWN.with(|own| own.0.clone())
}

/// One folder for the whole process, for what its threads share (an environment variable). It is
/// not made here, and nothing removes it: it stays in the build target.
pub fn process_dir(name: &str) -> PathBuf {
    target_tmp()
        .join("process")
        .join(format!("{name}-{}", std::process::id()))
}

/// Where review images go when `HIDEOUT_REVIEW_DIR` is not set. They are kept, to be looked at.
pub fn review_dir() -> PathBuf {
    target_tmp().join("review")
}

/// The build target's `tmp` folder.
fn target_tmp() -> PathBuf {
    match option_env!("CARGO_TARGET_TMPDIR") {
        // Rebuilt from its parts: a `CARGO_TARGET_DIR` written with `/` keeps them, and
        // programs such as `cmd` read those as switches.
        Some(dir) => Path::new(dir).components().collect(),
        // Unit tests are built without that variable. Their program is
        // `<target>\<profile>\deps\<name>`.
        None => std::env::current_exe()
            .unwrap()
            .ancestors()
            .nth(3)
            .expect("a test program inside the build target")
            .join("tmp"),
    }
}

/// Hold it for as long as the folder is used: a temporary is removed at the end of its statement.
#[must_use]
pub struct Scratch(PathBuf);

impl Scratch {
    /// An empty folder `<target tmp>\<group>\<process id>-<name>`. `group` and `name` are each
    /// one folder name, so what is removed is always inside `<target tmp>`.
    pub fn new(group: &str, name: &str) -> Scratch {
        for part in [group, name] {
            let mut in_it = Path::new(part).components();
            assert!(
                matches!((in_it.next(), in_it.next()), (Some(Component::Normal(n)), None) if n == part),
                "not one folder name: {part:?}"
            );
        }
        // Not %TEMP%:a dev folder must not be writable by other accounts, and a PC's temp folder
        // often is (sandbox users, services).
        let dir = target_tmp()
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
        // Unicode) and removes a junction itself, never what it leads to. A process that has
        // just ended, or a thread that is about to, may hold a file for a moment longer, so a
        // failure is tried again for a few seconds. What is left then is only printed: a panic
        // here would hide why the test failed.
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            match std::fs::remove_dir_all(&self.0) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    if Instant::now() >= until {
                        eprintln!("test folder left behind: {}: {e}", self.0.display());
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                _ => return,
            }
        }
    }
}
