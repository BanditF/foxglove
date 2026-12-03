// SPDX-License-Identifier: MIT
//! Shared by the tests that start real modules (a windowless `ping.exe` or the test hub's own
//! helper): a supervisor that ends what it started when it goes out of scope, panic or not.
//!
//! Why: Rust's `Command` lets a child inherit the parent's inheritable handles, and under
//! `cargo nextest` (process per test) those include the pipes nextest reads the test's output
//! from. A module still running when the test ends keeps them open, and nextest reports the
//! test as `LEAK` (a `FAIL + LEAK` if an assertion failed before the test's own cleanup).
//! `cargo test` shares one pipe set for the whole binary, so it never showed.
#![allow(dead_code)]

use std::ops::Deref;
use std::path::{Path, PathBuf};

use hideout_router::server::Hub;
use hideout_supervisor::driver::Supervisor;
use hideout_supervisor::instances::Instances;
use hideout_supervisor::win::{Job, Process};

/// A [`Supervisor`] that, when dropped, goes and then kills every job recorded under its home
/// folder (of instances and listed ones) and waits for the instances to end. Derefs to the
/// supervisor.
pub struct Reaped {
    /// `None` only while it drops.
    sup: Option<Supervisor>,
    home: PathBuf,
    reap: bool,
}

/// [`Supervisor::start_beside`] with the reaping guard.
pub fn start_beside(home: &Path, hub: Hub, copy_open: &dyn Fn(&str) -> bool) -> Reaped {
    Reaped {
        sup: Some(Supervisor::start_beside(home, hub, Some(copy_open))),
        home: home.to_path_buf(),
        reap: true,
    }
}

/// [`Supervisor::start`] with the reaping guard.
pub fn start(home: &Path, hub: Hub) -> Reaped {
    Reaped {
        sup: Some(Supervisor::start(home, hub)),
        home: home.to_path_buf(),
        reap: true,
    }
}

impl Reaped {
    /// The supervisor goes the way a dying hub does: its handles close, what it started runs
    /// on, for the next one to take.
    pub fn hub_dies(mut self) {
        self.reap = false;
    }
}

impl Deref for Reaped {
    type Target = Supervisor;
    fn deref(&self) -> &Supervisor {
        self.sup.as_ref().expect("there until it drops")
    }
}

impl Drop for Reaped {
    fn drop(&mut self) {
        let Some(sup) = self.sup.take().filter(|_| self.reap) else {
            return;
        };
        let records = Instances::load(&self.home);
        // Handles first (by the supervisor's live pids, never a stale recorded one, and the
        // jobs by name while it holds them), then the supervisor goes, then they are ended and
        // waited for: nothing of the test's modules outlives the test.
        let live: Vec<Process> = records
            .modules
            .keys()
            .filter_map(|id| sup.pid(id))
            .filter_map(|pid| Process::open(pid).ok())
            .collect();
        let listed = records.jobs.iter().map(|l| &l.job);
        let names = records.modules.values().map(|r| &r.job).chain(listed);
        let jobs: Vec<Job> = names.filter_map(|name| Job::open(name).ok()).collect();
        // The supervisor goes before anything ends, so the threads that wait on its modules
        // find it gone and write nothing into the home folder, which the test removes next
        // (#1540).
        drop(sup);
        for job in &jobs {
            job.kill(1);
        }
        for p in &live {
            p.kill(1);
            let _ = p.wait();
        }
    }
}
