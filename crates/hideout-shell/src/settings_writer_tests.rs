// SPDX-License-Identifier: MIT
//! The settings writer against a held file. Window-free, in temp folders.

use super::*;
use crate::prefs::ThemeChoice;
use hideout_acl::hold_hub_file;
use std::sync::atomic::AtomicUsize;
use std::thread::JoinHandle;

fn temp(name: &str) -> PathBuf {
    let dir = crate::scratch::temp_dir().join(format!(
        "hideout-settings-writer-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("hideout.toml")
}

/// The settings file held by another writer until [`Holder::release`].
struct Holder(Sender<()>, JoinHandle<()>);

impl Holder {
    fn new(path: &Path) -> Holder {
        let (held, is_held) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let path = path.to_path_buf();
        let t = std::thread::spawn(move || {
            hold_hub_file(&path, HUB_FILE_WAIT, |_| {
                held.send(()).unwrap();
                let _ = released.recv();
                Ok::<_, io::Error>((None, ()))
            })
            .unwrap();
        });
        is_held.recv().unwrap();
        Holder(release, t)
    }

    fn release(self) {
        self.0.send(()).unwrap();
        self.1.join().unwrap();
    }
}

/// Only ends a test that would otherwise hang; no passing test comes near it.
const STUCK: Duration = Duration::from_secs(60);

const WRITER: &str = "hideout-prefs-writer";

/// The waits for the held file at `path`: each thread the system queues is reported by name and
/// held there, its wait not yet timed, until it is let go.
struct Queued(Receiver<(String, Sender<()>)>);

impl Queued {
    fn watch(path: &Path) -> Queued {
        let (queued, who) = mpsc::channel();
        let queued = Mutex::new(queued);
        hideout_acl::hub_file_probes::on_queued(path, move || {
            let name = std::thread::current().name().unwrap_or("").to_string();
            let (go, gone) = mpsc::channel();
            let _ = locked(&queued).send((name, go));
            let _ = gone.recv_timeout(STUCK);
        });
        Queued(who)
    }

    /// Blocks until a thread waits for the file: its name, and what lets it go on.
    fn next(&self) -> (String, Sender<()>) {
        self.0.recv_timeout(STUCK).expect("no save waited")
    }
}

/// A writer with its own count of unfinished saves, and a counter for its repaints.
fn writer() -> (PrefsWriter, Receiver<()>, Arc<AtomicUsize>) {
    let w = PrefsWriter {
        unfinished: Arc::default(),
        ..PrefsWriter::default()
    };
    let (woke, wakes) = mpsc::channel();
    let count = Arc::new(AtomicUsize::new(0));
    let counted = count.clone();
    w.set_waker(Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        let _ = woke.send(());
    }));
    (w, wakes, count)
}

fn with_key(key: &str) -> Prefs {
    let mut p = Prefs {
        theme: ThemeChoice::Dark,
        ..Prefs::default()
    };
    p.keys.insert("a.b/toggle".into(), key.into());
    p
}

fn saved_key(path: &Path) -> Option<String> {
    Prefs::load(path).0.keys.get("a.b/toggle").cloned()
}

#[test]
fn a_free_file_is_written_at_once_with_no_thread_or_repaint() {
    let path = temp("free");
    let (w, _wakes, count) = writer();
    assert_eq!(w.save(&with_key("A"), &path).unwrap(), Saved::Done);
    assert_eq!(saved_key(&path).as_deref(), Some("A"));
    assert!(locked(&w.thread).is_none());
    assert_eq!(count.load(Ordering::SeqCst), 0);
}

#[test]
fn a_held_file_is_pending_at_once_then_answered_busy_once_with_one_repaint() {
    let path = temp("busy");
    let (w, wakes, count) = writer();
    let holder = Holder::new(&path);
    let queued = Queued::watch(&path);
    assert_eq!(w.save(&with_key("A"), &path).unwrap(), Saved::Pending);
    // The one wait is the writer thread's: the save above was answered without one.
    let (who, go) = queued.next();
    assert_eq!(who, WRITER);
    assert!(w.answers().is_empty());
    go.send(()).unwrap();
    wakes.recv().unwrap();
    let answers = w.answers();
    assert_eq!(answers.len(), 1);
    let e = answers[0].as_ref().unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::WouldBlock, "{e}");
    assert!(w.unfinished.wait(HUB_FILE_WAIT));
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert!(w.answers().is_empty());
    assert!(!path.exists(), "nothing was written");
    holder.release();
}

#[test]
fn queued_saves_write_only_the_last_snapshot() {
    let path = temp("merge");
    let (w, wakes, count) = writer();
    let holder = Holder::new(&path);
    for key in ["A", "B", "C"] {
        assert_eq!(w.save(&with_key(key), &path).unwrap(), Saved::Pending);
    }
    holder.release();
    wakes.recv().unwrap();
    assert!(w.unfinished.wait(HUB_FILE_WAIT));
    let answers = w.answers();
    assert_eq!(answers.len(), 1);
    assert!(answers[0].is_ok(), "{answers:?}");
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(saved_key(&path).as_deref(), Some("C"));
}

#[test]
fn a_save_made_here_is_never_replaced_by_one_still_waiting() {
    let path = temp("inline");
    let (w, _wakes, count) = writer();
    let holder = Holder::new(&path);
    let queued = Queued::watch(&path);
    assert_eq!(w.save(&with_key("old"), &path).unwrap(), Saved::Pending);
    let (who, old) = queued.next();
    assert_eq!(who, WRITER);
    std::thread::scope(|s| {
        // The file is let go: the writer thread's queued wait is granted it.
        holder.release();
        // Quit's save, asked for while the older one has the file: it queues behind it.
        let quit = std::thread::Builder::new()
            .name("quit".into())
            .spawn_scoped(s, || w.save_now(&with_key("new"), &path))
            .unwrap();
        let (who, new) = queued.next();
        assert_eq!(who, "quit");
        old.send(()).unwrap();
        // The older save ends while the newer one is still held back: it wrote nothing.
        assert!(w.unfinished.wait(STUCK));
        assert!(!path.exists(), "the older snapshot was written");
        new.send(()).unwrap();
        quit.join().unwrap().unwrap();
    });
    assert_eq!(
        count.load(Ordering::SeqCst),
        0,
        "a superseded save answers nothing"
    );
    assert_eq!(saved_key(&path).as_deref(), Some("new"));
}

#[test]
fn a_file_that_cant_be_parsed_is_an_error_at_once_and_stays() {
    let path = temp("unparsed");
    std::fs::write(&path, "theme = [").unwrap();
    let (w, _wakes, _count) = writer();
    let e = w.save(&with_key("A"), &path).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{e}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "theme = [");
}

#[test]
fn waiting_for_unfinished_saves_ends_with_the_last_one_or_the_limit() {
    let all: Arc<Unfinished> = Arc::default();
    assert!(all.wait(Duration::ZERO));
    let one = all.begin();
    assert!(!all.wait(Duration::from_millis(1)));
    std::thread::scope(|s| {
        let waiting = s.spawn(|| all.wait(Duration::from_secs(60)));
        drop(one);
        assert!(waiting.join().unwrap());
    });
}
