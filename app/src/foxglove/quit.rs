//! Quitting within a budget (#618). Foxglove hands things back before it exits: the Info screen,
//! a running scene's or cue's lights, the right half's art, a calibrator's or "Find my LEDs"'
//! colours, the live feed and the wallpapers. Several of those wait on another thread with no
//! limit: the scene's control thread is joined (`scene_run::end`), and so is the last "Find my
//! LEDs" worker (`led_map::wait_for_last`). Each of those threads gives the lights back over the
//! devices' own links, one write after another, and the wallpapers get up to 6 s
//! (`wallpaper_sync::QUIT_LIMIT`). In the #669 gate the app took more than 30 s to go after it
//! was asked to (On-call: still alive at 30 s), so the Test lab's 20 s and 2 s waits let the
//! next app start beside it.
//!
//! Now every exit the app chooses ([`hand_back`]: the tray's Quit, Hideout's hand-over, an
//! update's install, a restart, and the overlay window closing, e.g. `taskkill` without /F)
//! runs two chains at once on their own threads and waits for them at most [`BUDGET`]. Windows
//! signing out or shutting down does the same within the shorter [`SESSION_BUDGET`]
//! (`session_end`, #1650), except that no Wallpaper Engine command is run
//! (`wallpaper_sync::session_over`). The chains:
//!  - the keyboard and the lights, in the order they need: the panel, a cue, the scene (while the
//!    art service still runs to put a scene's art back), the art service, a calibrator, "Find my
//!    LEDs";
//!  - the live feed and the wallpapers, which don't touch the keyboard.
//!
//! What hasn't finished by then is left as it is, with a log line, and the process exits.
use super::session_end::Ending;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Once};
use std::time::{Duration, Instant};

/// The most a quit waits for its hand-backs: the process is gone in under 5 s.
pub const BUDGET: Duration = Duration::from_secs(4);

/// The same when Windows ends the session (#1650): Windows waits on the answer, and calls an app
/// that takes about 5 s hung.
pub const SESSION_BUDGET: Duration = Duration::from_millis(2500);

/// The most the quit waits for dark PC lights to be written back (#1610).
const LIGHTS_BACK: Duration = Duration::from_millis(1500);

/// A chain of hand-backs that runs on its own thread.
pub type Chain = (&'static str, Box<dyn FnOnce() + Send>);

/// Runs each chain on its own thread and waits until `deadline` for all of them. Returns the
/// names of those that hadn't finished (their threads end with the process).
pub fn within(deadline: Instant, chains: Vec<Chain>) -> Vec<&'static str> {
    let (tx, rx) = mpsc::channel::<&'static str>();
    let mut open: Vec<&'static str> = Vec::new();
    for (name, chain) in chains {
        let tx = tx.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("quit-{name}"))
            .spawn(move || {
                chain();
                let _ = tx.send(name);
            });
        if spawned.is_ok() {
            open.push(name);
        }
    }
    drop(tx);
    while !open.is_empty() {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(done) => open.retain(|n| *n != done),
            Err(_) => break, // the deadline (or every sender gone, which can't leave one open)
        }
    }
    open
}

/// The app's quit as the tray's Quit does it: everything handed back within [`BUDGET`], then the
/// process ends. The tray menu and Hideout's hand-over request both end here, so a quit asked
/// from outside leaves exactly as a quit from the tray does. The hand-backs are the bounded part
/// (4 s at most); a chain that is stuck is left as it is, and the process still exits.
pub fn quit_app(why: &str) -> ! {
    leave_or_wait();
    quit_with(why, hand_back, || std::process::exit(0))
}

/// Windows is ending the session, or closing Foxglove for its Restart Manager (#1650):
/// [`quit_app`] within [`SESSION_BUDGET`]. A quit already on its way is waited for instead, and
/// so is a hand-back already running. When the session ends, no Wallpaper Engine command is run
/// from here on, by that quit either.
pub fn session_ended(ending: Ending) -> ! {
    if ending == Ending::Session {
        super::wallpaper_sync::session_over();
    }
    leave_or_wait();
    quit_with(
        match ending {
            Ending::Session => "Windows is ending the session",
            Ending::App => "Windows is closing Foxglove",
        },
        |why| hand_back_within(why, SESSION_BUDGET),
        || std::process::exit(0),
    )
}

/// The first way out wins. [`quit_app`], [`session_ended`], a planned exit and the GPU-reset
/// restart ask here: the first goes on and must end the process; a later one (the tray during a
/// hand-over's quit, a reset during an update's install) waits here for that exit (#1646).
pub fn leave_or_wait() {
    static LEAVING: AtomicBool = AtomicBool::new(false);
    if LEAVING.swap(true, Ordering::SeqCst) {
        loop {
            std::thread::park();
        }
    }
}

/// [`quit_app`] with its two steps given (tests pass their own and see the order).
pub fn quit_with<T>(why: &str, hand_back: impl FnOnce(&str), exit: impl FnOnce() -> T) -> T {
    hand_back(why);
    exit()
}

/// The app's hand-backs before it exits, within [`BUDGET`]. They run once: a later caller
/// waits for the first run to end, so its exit can't cut that run short (#1646).
pub fn hand_back(why: &str) {
    hand_back_within(why, BUDGET);
}

/// [`hand_back`] with the budget given; the first caller's holds.
fn hand_back_within(why: &str, budget: Duration) {
    static HANDED: Once = Once::new();
    HANDED.call_once(|| hand_back_now(why, budget));
}

/// [`hand_back`]'s one run. Logs how it went.
fn hand_back_now(why: &str, budget: Duration) {
    // A suspend from here on writes no PC light (#1610).
    super::lights_dark::quitting();
    let start = Instant::now();
    let chains: Vec<Chain> = vec![
        (
            "lights",
            Box::new(|| {
                super::screens::stop(); // the Info screen back to the firmware (<= 0.5 s)
                super::notifications::quit(); // a light cue gives the lights back
                super::scenes_ui::quitting(); // no profile starts a scene now
                super::scene_run::quit(); // a scene gives the lights back (or keeps its effect)
                super::art_service::stop();
                super::knob::stop(); // the knob is the volume keys again
                super::hold_lease::stop(); // no lease left for a later app
                super::calibrate_ui::cancel(); // mid-calibration: the colours go back
                super::led_map_ui::quit(); // mid "Find my LEDs": the lights go back
                                           // After the scene and the leases have ended: no PC light stays dark (#1610).
                if !super::pc_lights::hand_back(LIGHTS_BACK) {
                    super::app_log::early("Foxglove: quitting; PC lights may still be dark");
                }
                super::lamp_hold::stop(); // the keyboard's LampArrays to the next controller
            }),
        ),
        (
            "wallpapers",
            Box::new(|| {
                super::live_feed::stop();
                super::wallpaper_sync::quit(); // back to their own clocks
            }),
        ),
    ];
    let open = within(start + budget, chains);
    let ms = start.elapsed().as_millis();
    // Written at once: the process exits right after.
    super::app_log::early(&if open.is_empty() {
        format!("Foxglove: quitting ({why}); handed everything back in {ms} ms")
    } else {
        format!(
            "Foxglove: quitting ({why}); {} not handed back after {ms} ms, left as they are",
            open.join(", ")
        )
    });
    // A test copy's process id goes with a clean exit (#1537).
    super::lab_run::forget_pid();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_chains_finish_and_report_nothing_open() {
        let start = Instant::now();
        let open = within(
            start + Duration::from_secs(2),
            vec![("a", Box::new(|| {})), ("b", Box::new(|| {}))],
        );
        assert!(open.is_empty());
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn a_stuck_chain_is_left_at_the_deadline_while_the_others_finish() {
        let (release, hold) = mpsc::channel::<()>();
        let start = Instant::now();
        let open = within(
            start + Duration::from_millis(300),
            vec![
                // Blocks like an unbounded join on a worker that never ends.
                (
                    "stuck",
                    Box::new(move || {
                        let _ = hold.recv();
                    }),
                ),
                ("quick", Box::new(|| {})),
            ],
        );
        let took = start.elapsed();
        assert_eq!(open, ["stuck"]);
        assert!(
            took >= Duration::from_millis(300) && took < Duration::from_secs(2),
            "{took:?}"
        );
        drop(release);
    }

    #[test]
    fn the_chains_run_at_once_not_one_after_the_other() {
        // Each chain waits at a barrier that only opens when both are inside it, so they finish
        // only if they really overlap. No wall-clock bound: if they ran one after the other the
        // first would wait for a second that never starts, and the deadline would leave it open.
        // The deadline is generous so a loaded machine can't trip it.
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let (b1, b2) = (barrier.clone(), barrier);
        let open = within(
            Instant::now() + Duration::from_secs(30),
            vec![
                (
                    "one",
                    Box::new(move || {
                        b1.wait();
                    }),
                ),
                (
                    "two",
                    Box::new(move || {
                        b2.wait();
                    }),
                ),
            ],
        );
        assert!(open.is_empty(), "chains did not overlap: {open:?}");
    }

    #[test]
    fn a_quit_hands_back_first_and_then_exits() {
        let seen = std::cell::RefCell::new(Vec::new());
        quit_with(
            "Hideout took over",
            |why| seen.borrow_mut().push(format!("hand back: {why}")),
            || seen.borrow_mut().push("exit".to_string()),
        );
        assert_eq!(seen.into_inner(), ["hand back: Hideout took over", "exit"]);
    }

    /// Where the app's own code ends its process: the file, the function, and what that
    /// function must have said before the exit. An empty proof: none is needed, as the comment
    /// says.
    const EXITS: &[(&str, &str, &str)] = &[
        // A bad `--module` launch, before any feature starts.
        ("main.rs", "main", ""),
        // `main` has handed back before it calls this.
        ("foxglove/startup.rs", "finish", ""),
        // Only `planned_exit` calls it, after its hand-back (checked below).
        ("foxglove/hub_link.rs", "end_process", ""),
        (
            "foxglove/hub_link.rs",
            "restart_standalone",
            "quit::hand_back(",
        ),
        ("foxglove/hub_link.rs", "finish", "quit::hand_back("),
        ("foxglove/identity.rs", "relaunch", "quit::hand_back("),
        ("foxglove/gpu_reset.rs", "restart", "quit::hand_back("),
        ("foxglove/quit.rs", "quit_app", "quit_with(why, hand_back,"),
        (
            "foxglove/quit.rs",
            "session_ended",
            "|why| hand_back_within(why, SESSION_BUDGET),",
        ),
    ];

    /// The name a line declares, when it starts a function.
    fn declared(line: &str) -> Option<&str> {
        let mut rest = line.trim_start();
        for word in ["pub(crate) ", "pub(super) ", "pub ", "unsafe "] {
            rest = rest.strip_prefix(word).unwrap_or(rest);
        }
        rest.strip_prefix("fn ")?.split(['(', '<']).next()
    }

    fn sources(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") {
                found.push(path);
            }
        }
    }

    /// #1646: a new way out of the process has to hand back first, or say here why it needn't.
    #[test]
    fn every_exit_the_app_chooses_hands_back_first() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&root, &mut files);
        // Spelled in two parts, so this test doesn't find itself.
        let ways = [
            concat!("process::", "exit("),
            concat!("process::", "abort("),
            concat!("Terminate", "Process("),
        ];
        let mut met = std::collections::BTreeSet::new();
        for path in files {
            let file = path.strip_prefix(&root).unwrap();
            let file = file.to_string_lossy().replace('\\', "/");
            let text = std::fs::read_to_string(&path).unwrap();
            let (mut name, mut body) = ("", String::new());
            for line in text.lines() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                if let Some(next) = declared(line) {
                    name = next;
                    body.clear();
                }
                body.push_str(line);
                body.push('\n');
                if ways.iter().any(|w| line.contains(w)) {
                    let Some((_, _, proof)) = EXITS.iter().find(|e| e.0 == file && e.1 == name)
                    else {
                        panic!("{file}: `{name}` ends the process; hand back first (#1646)");
                    };
                    assert!(
                        body.contains(proof),
                        "{file}: `{name}` exits without `{proof}` before it"
                    );
                    met.insert((file.clone(), name.to_string()));
                }
            }
        }
        assert_eq!(met.len(), EXITS.len(), "an entry matches nothing: {met:?}");
        let hub = include_str!("hub_link.rs").replace("\r\n", "\n");
        let planned = &hub[hub.find("pub fn planned_exit(").unwrap()..];
        let planned = &planned[..planned.find("\n}\n").unwrap()];
        let back = planned.find("quit::hand_back(why)").unwrap();
        assert!(back < planned.find("end_process(").unwrap());
        assert_eq!(hub.matches("end_process(").count(), 2); // declared, and that call
    }

    /// #1646: one way out and one hand-back run. Source checks, as the real ones would hand
    /// this PC's devices back or park the test.
    #[test]
    fn the_exits_share_one_claim_and_one_hand_back() {
        let body = |src: &str, head: &str| {
            let src = src.replace("\r\n", "\n");
            let rest = &src[src.find(head).expect(head)..];
            rest[..rest.find("\n}\n").unwrap()].to_string()
        };
        let quit = include_str!("quit.rs");
        assert!(body(quit, "\nfn hand_back_within(").contains("HANDED.call_once("));
        assert!(body(quit, "\npub fn hand_back(").contains("hand_back_within(why, BUDGET);"));
        assert!(body(quit, "\nfn hand_back_now(").contains("within(start + budget, chains)"));
        for (src, head, then) in [
            (quit, "\npub fn quit_app(", "quit_with("),
            (quit, "\npub fn session_ended(", "quit_with("),
            (
                include_str!("hub_link.rs"),
                "\npub fn planned_exit(",
                "quit::hand_back(",
            ),
        ] {
            let body = body(src, head);
            let claim = body.find("leave_or_wait();").expect(head);
            assert!(claim < body.find(then).unwrap(), "{head}");
        }
        let reset = include_str!("gpu_reset.rs").replace("\r\n", "\n");
        let reset = &reset[reset.find("pub fn restart(history: &str) {").unwrap()..];
        let claim = reset.find("quit::leave_or_wait();").unwrap();
        // After the last early return, so a process that goes on never holds the claim.
        assert!(reset.find("return;").unwrap() < claim);
        assert!(claim < reset.find("quit::hand_back(").unwrap());
    }

    #[test]
    fn the_budget_keeps_the_exit_under_five_seconds() {
        assert!(BUDGET < Duration::from_secs(5));
    }

    /// #1650: shorter than a quit's, and long enough for the lights chain's two bounded waits
    /// (the Info screen's 0.5 s and the PC lights' [`LIGHTS_BACK`]).
    #[test]
    fn the_session_end_budget_is_short_but_covers_the_bounded_waits() {
        assert!(SESSION_BUDGET <= Duration::from_millis(2500));
        assert!(SESSION_BUDGET < BUDGET);
        assert!(SESSION_BUDGET > LIGHTS_BACK + Duration::from_millis(500));
    }
}
