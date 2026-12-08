// SPDX-License-Identifier: MIT
//! Dev folders in hideout.toml (`[dev] on`): on by default (slice 8b, #1700), off only for an
//! exact `false`, anything else unclear is off; it turns on the dev-folder path and nothing else,
//! and only the hub's Settings > Developer click writes it. Window-free.

use std::path::{Path, PathBuf};

use hideout_registry::{DevFlags, Registry};

#[path = "../../../tests/support/scratch.rs"]
mod scratch;
use scratch::Scratch;

fn temp(name: &str) -> Scratch {
    Scratch::new("hideout-devswitch-tests", name)
}

fn sideload_folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/hideout-vectors/trust/folders/example.private.notes-0.1.0")
}

/// A registry over a hub folder whose hideout.toml is `text`, opened with nothing from the
/// process.
fn opened(name: &str, text: Option<&str>) -> (Scratch, Option<Registry>) {
    let home = temp(name);
    if let Some(t) = text {
        std::fs::write(home.join("hideout.toml"), t).unwrap();
    }
    let reg = Registry::open_with(&home, DevFlags::OFF).ok();
    (home, reg)
}

#[test]
fn dev_folders_are_on_unless_the_file_says_otherwise() {
    for (i, text) in [
        None,
        Some(""),
        Some("[dev]\nfolders = []\n"),
        Some("[dev]\non = true\n"),
        // A top-level `on` is not the dev key: the default holds.
        Some("on = true\n"),
    ]
    .into_iter()
    .enumerate()
    {
        let (_home, reg) = opened(&format!("on-{i}"), text);
        let reg = reg.unwrap();
        assert!(
            reg.dev_folders_on() && !reg.dev_folders_forced(),
            "{text:?}"
        );
    }
    for (i, text) in [
        Some("[dev]\non = false\n"),
        Some("[dev]\non = \"yes\"\n"),
        Some("[dev]\non = \"true\"\n"),
        Some("[dev]\non = 1\n"),
        Some("dev = true\n"),
        Some("[dev]\non = true\nthis is not toml"),
    ]
    .into_iter()
    .enumerate()
    {
        let (_home, reg) = opened(&format!("off-{i}"), text);
        // A file that stops the registry opening turns nothing on either.
        assert!(!reg.is_some_and(|r| r.dev_folders_on()), "{text:?}");
    }
}

/// The key is the dev-folder path only: unsigned sideload stays as the process has it.
#[test]
fn the_switch_never_turns_on_unsigned_sideload() {
    let (_home, reg) = opened("unsigned", Some("[dev]\non = true\n"));
    let mut reg = reg.unwrap();
    assert!(!reg.dev_unsigned);
    let e = reg
        .install(&sideload_folder(), "2026-11-19T12:00:00Z", &|_, _| Ok(()))
        .unwrap_err();
    assert_eq!(e.id(), Some("install.dev-mode-required"), "{e}");
}

/// Off is saved as `on = false` for the next open, a registry opened while it was on sees it off
/// at once, and on again removes the line.
#[test]
fn the_switch_is_saved_and_turning_it_off_counts_at_once() {
    let (home, reg) = opened("saved", None);
    let mut reg = reg.unwrap();
    assert!(reg.dev_folders_on());
    let stale = Registry::open_with(&home, DevFlags::OFF).unwrap();
    assert!(stale.dev_folders_on());
    reg.set_dev_on(false).unwrap();
    assert!(!reg.dev_folders_on());
    assert!(!stale.dev_folders_on(), "off narrows at once");
    let text = std::fs::read_to_string(home.join("hideout.toml")).unwrap();
    assert!(text.contains("on = false"), "{text}");
    let mut off = Registry::open_with(&home, DevFlags::OFF).unwrap();
    assert!(off.add_dev_folder(&home.display().to_string()).is_err());
    off.set_dev_on(true).unwrap();
    assert!(off.dev_folders_on());
    let text = std::fs::read_to_string(home.join("hideout.toml")).unwrap();
    assert!(!text.contains("on = "), "{text}");
}

/// A process that turned the path on itself (a lab build's start-up setting) keeps it.
#[test]
fn a_process_that_has_the_path_on_keeps_it_when_the_switch_goes_off() {
    let home = temp("forced");
    let mut reg = Registry::open_with(&home, DevFlags::both(true)).unwrap();
    assert!(reg.dev_folders_forced());
    reg.set_dev_on(false).unwrap();
    assert!(reg.dev_folders_on());
}

/// A `dev` entry that can't take the key: the save fails and the file is as it was.
#[test]
fn a_dev_entry_that_is_not_a_table_is_left_alone() {
    let (home, reg) = opened("odd", Some("dev = 5\n"));
    let mut reg = reg.unwrap();
    assert!(reg.set_dev_on(false).is_err());
    assert!(reg.set_dev_on(true).is_err());
    assert!(!reg.dev_folders_on());
    assert_eq!(
        std::fs::read_to_string(home.join("hideout.toml")).unwrap(),
        "dev = 5\n"
    );
}

/// A build without lab switches reads neither variable, and the file still works. One test owns
/// the process environment (the tests above never read it).
#[cfg(not(feature = "lab-switches"))]
#[test]
fn a_build_without_lab_switches_takes_the_file_and_no_variable() {
    std::env::set_var("HIDEOUT_DEV_MODE", "1");
    std::env::set_var("HIDEOUT_DEV_UNSIGNED", "1");
    let home = temp("installed-env");
    std::fs::write(home.join("hideout.toml"), "[dev]\non = false\n").unwrap();
    let reg = Registry::open_from_env(&home).unwrap();
    assert!(!reg.dev_folders_on() && !reg.dev_unsigned);
    std::fs::write(home.join("hideout.toml"), "").unwrap();
    let reg = Registry::open_from_env(&home).unwrap();
    assert!(reg.dev_folders_on() && !reg.dev_unsigned && !reg.dev_folders_forced());
}

/// Every line of shipped Rust that calls `set_dev_on`: the registry's own two layers and the one
/// handler of the user's click on the switch. No router method, module request, pipe or lab
/// verb, command line, adoption or installer step may join them.
#[test]
fn only_the_developer_page_calls_the_switch_writer() {
    /// The lines outside comments and outside a file's own test modules (rustfmt closes one
    /// with a brace at the start of a line).
    fn shipped(text: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let (mut test_only, mut inside) = (false, false);
        for l in text.lines() {
            if inside {
                inside = l != "}";
                continue;
            }
            if test_only
                && l.trim_start_matches("pub(crate) ").starts_with("mod ")
                && l.ends_with('{')
            {
                (test_only, inside) = (false, true);
                continue;
            }
            test_only = l.starts_with("#[cfg(test)]") || l.starts_with("#[cfg(all(test");
            if !l.trim_start().starts_with("//") {
                out.push(l);
            }
        }
        out
    }
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                if e.file_name() != "target" && e.file_name() != "tests" {
                    walk(&p, out);
                }
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for top in ["crates", "app"] {
        walk(&root.join(top), &mut files);
    }
    assert!(files.len() > 100, "the sources were not found");
    let mut found: Vec<(String, usize)> = files
        .iter()
        .filter_map(|f| {
            let text = std::fs::read_to_string(f).ok()?;
            let n = shipped(&text)
                .iter()
                .map(|l| l.matches("set_dev_on").count())
                .sum::<usize>();
            let name = f.strip_prefix(&root).ok()?.display().to_string();
            (n > 0).then(|| (name.replace('\\', "/"), n))
        })
        .collect();
    found.sort();
    let want = [
        // The definition and the call into the file layer, twice (disk and memory).
        ("crates/hideout-registry/src/dev_folder.rs", 3),
        // The definition of the file layer.
        ("crates/hideout-registry/src/hub_config.rs", 1),
        // Settings > Developer: the user's click.
        ("crates/hideout/src/dev_settings.rs", 1),
    ];
    let want: Vec<(String, usize)> = want.iter().map(|(f, n)| (f.to_string(), *n)).collect();
    assert_eq!(found, want);
}
