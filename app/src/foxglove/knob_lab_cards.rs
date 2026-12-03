//! A lab-only way to raise a knob card without touching the PC's volume (#1655).
//!
//! Real cards come only from a real change of the master volume or an app's, which a lab run
//! must never make (`lab_run`). So a lab build can be told a folder, `FOXGLOVE_LAB_CARDS=<dir>`:
//! each file made in it, named after a card kind, raises that card once, as the knob would
//! (same window, same time, same gate: an exclusive full-screen game, a paused Foxglove or an
//! away PC still show nothing). The folder is watched by the folder's own change event
//! (`screens_watch::entries`), never polled. Deleting the file lets the same name raise it again.
//!
//! Only with all three: a lab build (the `lab-hooks` feature, never released), a lab run
//! (`lab_run::lab_run`) and the lab's window switch (`FOXGLOVE_LAB_REAL_WINDOWS`). Any other run
//! never reads the variable and starts no watch.
//!
//! File names: `app`, `master`, `outside`, `hidden`, `resetask`, `tab` (any extension, any case).
//! The file's text, if any, is the card's words: a number at its end is the level (0 to 100) and
//! what comes before is the app's name. Empty: "Lab app" and no level.

#[cfg(any(test, feature = "lab-hooks"))]
use std::time::Duration;

#[cfg(any(test, feature = "lab-hooks"))]
use super::knob_popup::{self, Card};

/// The variable naming the folder.
#[cfg(feature = "lab-hooks")]
pub const CARDS: &str = "FOXGLOVE_LAB_CARDS";

/// The folder to watch, or none: asked only by a lab build, in a lab run, with windows allowed.
#[cfg(any(test, feature = "lab-hooks"))]
fn folder_if_allowed(
    lab_build: bool,
    lab_run: bool,
    windows_asked: bool,
    dir: Option<&std::ffi::OsStr>,
) -> Option<std::path::PathBuf> {
    let dir = dir.filter(|d| !d.is_empty())?;
    (lab_build && lab_run && windows_asked).then(|| std::path::PathBuf::from(dir))
}

/// The card a file name and its text stand for, and how long it stays.
#[cfg(any(test, feature = "lab-hooks"))]
fn card_for(file_name: &str, text: &str) -> Option<(Card, Duration)> {
    let stem = file_name
        .rsplit_once('.')
        .map_or(file_name, |(stem, _)| stem)
        .to_ascii_lowercase();
    let text = text.trim();
    let (name, level) = match text.rsplit_once(char::is_whitespace) {
        Some((rest, last)) => match last.parse::<u8>() {
            Ok(n) if n <= 100 => (rest.trim(), Some(n)),
            _ => (text, None),
        },
        None => match text.parse::<u8>() {
            Ok(n) if n <= 100 => ("", Some(n)),
            _ => (text, None),
        },
    };
    let name = if name.is_empty() { "Lab app" } else { name }.to_string();
    Some(match stem.as_str() {
        "app" => (
            Card::App {
                name,
                place: Some((1, 3)),
                level,
                muted: false,
            },
            knob_popup::CLICK,
        ),
        "master" => (
            Card::Master {
                level,
                note: "",
                muted: false,
            },
            knob_popup::MASTER,
        ),
        "outside" => (
            Card::Outside {
                level,
                muted: false,
                first: false,
            },
            knob_popup::MASTER,
        ),
        "hidden" => (
            Card::Hidden {
                name,
                note: "knob: master".to_string(),
            },
            knob_popup::STOPPED,
        ),
        "resetask" => (Card::ResetAsk { level }, knob_popup::RESET_ASK),
        "tab" => (Card::MasterTab, knob_popup::TAB),
        _ => return None,
    })
}

/// Raises every card whose file is new (or changed) since the last look at `dir`; forgets the
/// files that are gone.
#[cfg(feature = "lab-hooks")]
fn raise_new(
    dir: &std::path::Path,
    seen: &mut std::collections::HashSet<(String, u64, Option<std::time::SystemTime>)>,
) {
    let mut now = std::collections::HashSet::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let key = (name.clone(), meta.len(), meta.modified().ok());
        let fresh = !seen.contains(&key);
        now.insert(key);
        if !fresh {
            continue;
        }
        let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
        if let Some((card, time)) = card_for(&name, &text) {
            eprintln!("Foxglove: lab card asked: {name}");
            knob_popup::show(card, time);
        }
    }
    *seen = now;
}

/// Starts the watch when a lab build, a lab run and the window switch all say so; otherwise does
/// nothing.
#[cfg(feature = "lab-hooks")]
pub fn start() {
    let asked = std::env::var_os(CARDS);
    let Some(dir) = folder_if_allowed(
        crate::foxglove::build_mark::LAB_BUILD,
        super::lab_run::lab_run(),
        super::lab_run::windows(),
        asked.as_deref(),
    ) else {
        return;
    };
    if std::fs::create_dir_all(&dir).is_err() {
        eprintln!("Foxglove: lab cards: {} can't be made", dir.display());
        return;
    }
    let seen = std::sync::Mutex::new(std::collections::HashSet::new());
    let watched = dir.clone();
    let wake: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(move || {
        raise_new(
            &watched,
            &mut seen.lock().unwrap_or_else(|e| e.into_inner()),
        );
    });
    // Files already there are raised once, then the folder's change event does the rest.
    wake();
    match super::screens_watch::entries(&dir, true, wake) {
        // Kept for the life of the process.
        Some(watch) => {
            std::mem::forget(watch);
            eprintln!("Foxglove: lab cards: watching {}", dir.display());
        }
        None => eprintln!("Foxglove: lab cards: {} can't be watched", dir.display()),
    }
}

/// Every other build: nothing.
#[cfg(not(feature = "lab-hooks"))]
pub fn start() {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn each_card_kind_has_its_file_name() {
        let kind = |n: &str| card_for(n, "").map(|(c, _)| c);
        assert!(matches!(kind("app"), Some(Card::App { .. })));
        assert!(matches!(kind("master"), Some(Card::Master { .. })));
        assert!(matches!(kind("outside"), Some(Card::Outside { .. })));
        assert!(matches!(kind("hidden"), Some(Card::Hidden { .. })));
        assert!(matches!(kind("resetask"), Some(Card::ResetAsk { .. })));
        assert!(matches!(kind("tab"), Some(Card::MasterTab)));
    }

    #[test]
    fn extension_and_case_do_not_matter_and_other_names_raise_nothing() {
        assert!(card_for("Master.TXT", "").is_some());
        assert!(card_for("tab.card", "").is_some());
        assert!(card_for("readme.txt", "").is_none());
        assert!(card_for("apps", "").is_none());
        assert!(card_for("", "").is_none());
    }

    #[test]
    fn the_text_is_the_name_and_a_level_at_its_end() {
        let app = |t: &str| match card_for("app", t).unwrap().0 {
            Card::App { name, level, .. } => (name, level),
            _ => unreachable!(),
        };
        assert_eq!(app(""), ("Lab app".to_string(), None));
        assert_eq!(app("42"), ("Lab app".to_string(), Some(42)));
        assert_eq!(app("Discord 70\n"), ("Discord".to_string(), Some(70)));
        assert_eq!(app("Cool Game 5"), ("Cool Game".to_string(), Some(5)));
        assert_eq!(app("Game 101"), ("Game 101".to_string(), None));
        match card_for("master", "30").unwrap().0 {
            Card::Master { level, .. } => assert_eq!(level, Some(30)),
            _ => unreachable!(),
        }
    }

    #[test]
    fn each_card_stays_as_long_as_the_knobs_own() {
        let time = |n: &str| card_for(n, "").unwrap().1;
        assert_eq!(time("app"), knob_popup::CLICK);
        assert_eq!(time("master"), knob_popup::MASTER);
        assert_eq!(time("hidden"), knob_popup::STOPPED);
        assert_eq!(time("resetask"), knob_popup::RESET_ASK);
        assert_eq!(time("tab"), knob_popup::TAB);
    }

    #[test]
    fn only_a_lab_build_in_a_lab_run_with_windows_reads_the_folder() {
        let dir = Some(OsStr::new("C:\\cards"));
        assert!(folder_if_allowed(true, true, true, dir).is_some());
        for (build, run, windows) in [
            (false, true, true),
            (true, false, true),
            (true, true, false),
            (false, false, false),
        ] {
            assert!(folder_if_allowed(build, run, windows, dir).is_none());
        }
        assert!(folder_if_allowed(true, true, true, None).is_none());
        assert!(folder_if_allowed(true, true, true, Some(OsStr::new(""))).is_none());
    }

    /// The seam: the watch is started from `main`, only in the lab-hooks build, and only after
    /// the lab run and the window switch are asked; the shipped build's `start` is empty.
    #[test]
    fn the_hook_is_gated_and_started_from_main() {
        let src = include_str!("knob_lab_cards.rs").replace("\r\n", "\n");
        let lab = src.split("pub fn start() {").nth(1).unwrap();
        let body = lab.split("\n}\n").next().unwrap();
        for need in [
            "build_mark::LAB_BUILD",
            "lab_run::lab_run()",
            "lab_run::windows()",
        ] {
            assert!(body.contains(need), "start asks {need}");
        }
        assert!(
            src.contains("#[cfg(not(feature = \"lab-hooks\"))]\npub fn start() {}"),
            "another build's start is empty"
        );
        let code = src.split("#[cfg(test)]").next().unwrap();
        assert!(
            !code.contains("loop {") && !code.contains("sleep("),
            "no polling"
        );
        let main = include_str!("../main.rs");
        assert!(main.contains("foxglove::knob_lab_cards::start();"));
    }
}
