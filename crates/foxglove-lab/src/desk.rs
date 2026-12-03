//! The real desktop, one lab run at a time (docs/hideout-lab.md "Three lanes"): the named mutex
//! the lab scripts take too. scripts/lab/realdesk.py says the rules: a blocking wait with a
//! timeout, an abandoned mutex is the next one's, a run that had to wait asks
//! scripts/ops/game-check.ps1 again, and a process the holder started works in its turn.
use anyhow::{bail, ensure, Result};
use std::time::Duration;
use windows::{
    core::HSTRING,
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::Threading::{
            CreateEventW, CreateMutexW, OpenEventW, ReleaseMutex, WaitForSingleObject,
            SYNCHRONIZATION_SYNCHRONIZE,
        },
    },
};

const NAME: &str = r"Local\Foxglove.Lab.RealDesk";
/// The ids of the lab processes above this one; each keeps `<mutex>.Holder.<id>` while it holds.
const HELD: &str = "FOXGLOVE_LAB_REALDESK_HELD";
const OBJECT_0: u32 = 0;
const ABANDONED: u32 = 0x80;
const TIMEOUT: u32 = 0x102;

/// This process's turn on the desk; nothing to give back where its parent holds it.
pub struct Desk(Option<(HANDLE, Option<HANDLE>)>);

impl Drop for Desk {
    fn drop(&mut self) {
        if let Some((mutex, holder)) = self.0.take() {
            unsafe {
                if let Some(h) = holder {
                    let _ = CloseHandle(h);
                }
                let _ = ReleaseMutex(mutex);
                let _ = CloseHandle(mutex);
            }
        }
    }
}

/// Takes the real desktop, waiting up to `wait`. Take and drop it on one thread.
pub fn real_desktop(wait: Duration) -> Result<Desk> {
    let chain = std::env::var(HELD).unwrap_or_default();
    let desk = take(NAME, &chain, wait, game_check)?;
    if desk.0.is_some() {
        // What this process starts works in its turn.
        let me = std::process::id().to_string();
        let mut ids: Vec<&str> = chain
            .split(',')
            .filter(|p| !p.is_empty() && *p != me)
            .collect();
        ids.push(&me);
        std::env::set_var(HELD, ids.join(","));
    }
    Ok(desk)
}

/// A process in `chain` holds `mutex`.
fn handed(mutex: &str, chain: &str) -> bool {
    chain
        .split(',')
        .filter(|p| p.parse::<u32>().is_ok_and(|p| p != std::process::id()))
        .any(|p| unsafe {
            let name = HSTRING::from(format!("{mutex}.Holder.{p}"));
            OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, &name)
                .map(|h| {
                    let _ = CloseHandle(h);
                })
                .is_ok()
        })
}

fn take(name: &str, chain: &str, wait: Duration, check: fn() -> Result<()>) -> Result<Desk> {
    unsafe {
        let mutex = CreateMutexW(None, false, &HSTRING::from(name))?;
        let mut status = WaitForSingleObject(mutex, 0).0;
        let waited = status == TIMEOUT;
        if waited {
            if handed(name, chain) {
                let _ = CloseHandle(mutex);
                return Ok(Desk(None));
            }
            eprintln!("waiting for the real desktop: another lab run is using it...");
            let ms = wait.as_millis().min(u128::from(u32::MAX - 1)) as u32;
            status = WaitForSingleObject(mutex, ms).0;
        }
        if status != OBJECT_0 && status != ABANDONED {
            let _ = CloseHandle(mutex);
            bail!("BLOCKED: another lab run is using the real desktop; try again when it finishes");
        }
        let holder = HSTRING::from(format!("{name}.Holder.{}", std::process::id()));
        let desk = Desk(Some((mutex, CreateEventW(None, true, false, &holder).ok())));
        if waited {
            check()?;
        }
        Ok(desk)
    }
}

/// scripts/ops/game-check.ps1 of the tree this tool was built from: exit 0 no game, 3 a game. A
/// check that cannot run is no yes.
fn game_check() -> Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../scripts/ops/game-check.ps1"
    );
    let status = std::process::Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(script)
        .arg("-Quiet")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()?;
    ensure!(
        status.code() != Some(3),
        "BLOCKED: a game is running (asked again after waiting for the real desktop)"
    );
    ensure!(
        status.success(),
        "BLOCKED: the game check failed after waiting for the real desktop ({status})"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// A name of this test's own: never the lab's mutex.
    fn name(tag: &str) -> String {
        format!("{NAME}.test{}.{tag}", std::process::id())
    }

    fn no_check() -> Result<()> {
        panic!("no second check without a wait")
    }

    fn game() -> Result<()> {
        bail!("a game is running")
    }

    /// Another thread holds `name` until the sender is dropped.
    fn held(name: &str) -> (mpsc::Sender<()>, std::thread::JoinHandle<()>) {
        let (release, released) = mpsc::channel::<()>();
        let (ready, is_ready) = mpsc::channel();
        let name = name.to_string();
        let t = std::thread::spawn(move || {
            let desk = take(&name, "", Duration::ZERO, no_check).unwrap();
            ready.send(()).unwrap();
            let _ = released.recv();
            drop(desk);
        });
        is_ready.recv().unwrap();
        (release, t)
    }

    #[test]
    fn a_taken_desk_is_waited_for_and_a_game_refuses_after_the_wait() {
        let n = name("wait");
        let (release, t) = held(&n);
        assert!(take(&n, "", Duration::from_millis(50), no_check).is_err());
        let let_go = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(release);
        });
        let refused = take(&n, "", Duration::from_secs(30), game);
        assert!(refused.is_err_and(|e| e.to_string().contains("a game")));
        let_go.join().unwrap();
        t.join().unwrap();
        assert!(take(&n, "", Duration::ZERO, no_check).is_ok());
    }

    #[test]
    fn a_holder_that_ended_without_giving_it_back_leaves_it_to_the_next() {
        let n = name("abandoned");
        // The mutex outlives the thread that takes it and never releases it.
        let keep = unsafe { CreateMutexW(None, false, &HSTRING::from(n.as_str())) }.unwrap();
        let taken = n.clone();
        std::thread::spawn(move || {
            std::mem::forget(take(&taken, "", Duration::ZERO, no_check).unwrap());
        })
        .join()
        .unwrap();
        assert!(take(&n, "", Duration::from_secs(5), || Ok(())).is_ok());
        let _ = unsafe { CloseHandle(keep) };
    }

    #[test]
    fn a_process_the_holder_started_works_in_its_turn() {
        let n = name("handed");
        let (release, t) = held(&n);
        let parent = 4_000_000_001_u32;
        let event = HSTRING::from(format!("{n}.Holder.{parent}"));
        let e = unsafe { CreateEventW(None, true, false, &event) }.unwrap();
        let chain = format!("12,{parent}");
        let n2 = n.clone();
        // On this thread, while the other holds the mutex.
        assert!(take(&n2, &chain, Duration::ZERO, no_check).is_ok_and(|d| d.0.is_none()));
        assert!(take(&n2, "12", Duration::ZERO, no_check).is_err());
        let _ = unsafe { CloseHandle(e) };
        drop(release);
        t.join().unwrap();
    }
}
