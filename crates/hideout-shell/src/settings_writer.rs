// SPDX-License-Identifier: MIT
//! Saves of `hideout.toml` that never make the window wait on a held file (#1553): a save is
//! tried once; a held file hands it to a writer thread that blocks on a channel, waits for the
//! file there and answers with one repaint. Nothing polls.

use crate::prefs::Prefs;
use hideout_acl::HUB_FILE_WAIT;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// Asks for a frame once an answer is ready.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The saves handed to a writer thread and not finished: what ending Hideout waits for.
#[derive(Default)]
pub struct Unfinished {
    count: Mutex<usize>,
    none: Condvar,
}

/// One unfinished save, until dropped.
pub struct InFlight(Arc<Unfinished>);

impl Unfinished {
    /// The one count of this process.
    pub fn process() -> Arc<Unfinished> {
        static ALL: OnceLock<Arc<Unfinished>> = OnceLock::new();
        ALL.get_or_init(Arc::default).clone()
    }

    pub fn begin(self: &Arc<Self>) -> InFlight {
        *locked(&self.count) += 1;
        InFlight(self.clone())
    }

    /// How many saves are unfinished now.
    pub fn count(&self) -> usize {
        *locked(&self.count)
    }

    /// Blocks until no save is unfinished (woken by the last one ending), `limit` at most.
    /// False: some still are.
    pub fn wait(&self, limit: Duration) -> bool {
        let (count, _) = self
            .none
            .wait_timeout_while(locked(&self.count), limit, |n| *n > 0)
            .unwrap_or_else(|e| e.into_inner());
        *count == 0
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut count = locked(&self.0.count);
        *count -= 1;
        if *count == 0 {
            self.0.none.notify_all();
        }
    }
}

/// What a save that didn't fail did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Saved {
    Done,
    /// The file is held: the writer thread has the snapshot and will answer.
    Pending,
}

struct Job {
    number: u64,
    path: PathBuf,
    prefs: Prefs,
    _unfinished: InFlight,
}

/// The queue to the writer thread, and its answers.
struct Thread {
    jobs: Sender<Job>,
    answers: Receiver<io::Result<()>>,
}

/// The shell's preference saves. Each is a whole snapshot of the shell's tables, numbered as it
/// is asked for: only the newest is ever written, so an older one that waited for the file never
/// replaces it. Callers hold the preferences' mutex across a call, so the numbers follow the
/// snapshots.
pub struct PrefsWriter {
    /// The newest snapshot's number.
    asked: Arc<AtomicU64>,
    /// Started by the first save that finds the file held.
    thread: Mutex<Option<Thread>>,
    waker: Arc<Mutex<Option<Waker>>>,
    unfinished: Arc<Unfinished>,
}

impl Default for PrefsWriter {
    fn default() -> Self {
        Self {
            asked: Arc::default(),
            thread: Mutex::default(),
            waker: Arc::default(),
            unfinished: Unfinished::process(),
        }
    }
}

impl PrefsWriter {
    pub fn set_waker(&self, wake: Waker) {
        *locked(&self.waker) = Some(wake);
    }

    fn number(&self) -> u64 {
        self.asked.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Saves without waiting for the file (the UI thread's saves): written now when it is free,
    /// else handed to the writer thread. `Err`: it was not saved and nothing will retry it
    /// before the next save.
    pub fn save(&self, prefs: &Prefs, path: &Path) -> io::Result<Saved> {
        let number = self.number();
        match prefs.save_if(path, Duration::ZERO, || true) {
            Ok(_) => Ok(Saved::Done),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                self.queue(number, prefs, path).map(|()| Saved::Pending)
            }
            Err(e) => Err(e),
        }
    }

    /// Saves here, waiting for the file (quit only, once no window is on screen).
    /// It supersedes whatever the writer thread still has.
    pub fn save_now(&self, prefs: &Prefs, path: &Path) -> io::Result<()> {
        self.number();
        prefs.save_if(path, HUB_FILE_WAIT, || true).map(|_| ())
    }

    /// The writer thread's answers since the last call.
    pub fn answers(&self) -> Vec<io::Result<()>> {
        locked(&self.thread)
            .as_ref()
            .map(|t| t.answers.try_iter().collect())
            .unwrap_or_default()
    }

    fn queue(&self, number: u64, prefs: &Prefs, path: &Path) -> io::Result<()> {
        let mut thread = locked(&self.thread);
        if thread.is_none() {
            let (jobs, queued) = mpsc::channel();
            let (answer, answers) = mpsc::channel();
            let (asked, waker) = (self.asked.clone(), self.waker.clone());
            std::thread::Builder::new()
                .name("hideout-prefs-writer".into())
                .spawn(move || write(queued, answer, &asked, &waker))?;
            *thread = Some(Thread { jobs, answers });
        }
        let job = Job {
            number,
            path: path.to_path_buf(),
            prefs: prefs.clone(),
            _unfinished: self.unfinished.begin(),
        };
        if thread.as_ref().is_some_and(|t| t.jobs.send(job).is_ok()) {
            return Ok(());
        }
        // The thread is gone: the next busy save starts another.
        *thread = None;
        Err(io::Error::other("the settings writer stopped"))
    }
}

/// The writer thread: blocks for a snapshot, takes the last one queued, and writes it unless a
/// newer one has been asked for by then. One answer and one wake per write or refusal.
fn write(
    queued: Receiver<Job>,
    answer: Sender<io::Result<()>>,
    asked: &AtomicU64,
    waker: &Mutex<Option<Waker>>,
) {
    while let Ok(first) = queued.recv() {
        let job = queued.try_iter().last().unwrap_or(first);
        let newest = || asked.load(Ordering::SeqCst) == job.number;
        if !newest() {
            continue;
        }
        let done = match job.prefs.save_if(&job.path, HUB_FILE_WAIT, newest) {
            Ok(false) => continue,
            // Refused, but a newer snapshot is on its way and answers for itself.
            Err(_) if !newest() => continue,
            done => done.map(|_| ()),
        };
        if let Err(e) = &done {
            log::warn!("saving {}: {e}", job.path.display());
        }
        if answer.send(done).is_err() {
            return;
        }
        let wake = locked(waker).clone();
        if let Some(wake) = wake {
            wake();
        }
    }
}

#[cfg(all(test, windows))]
#[path = "settings_writer_tests.rs"]
mod tests;
