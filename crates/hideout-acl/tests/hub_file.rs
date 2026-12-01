// SPDX-License-Identifier: MIT
//! One writer at a time for a settings file (#1553): every writer starts from what the one before
//! saved, a held lock answers busy within the wait, and a stopped holder holds nothing.
//! Window-free.

#![cfg(windows)]

use std::io::{self, BufRead};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use hideout_acl::{hold_hub_file, HUB_FILE_WAIT};

#[path = "../../../tests/support/scratch.rs"]
mod scratch;
use scratch::Scratch;

fn temp(name: &str) -> Scratch {
    Scratch::new("hideout-hubfile-tests", name)
}

/// Replaces the file's text with `next`, waiting at most `wait` for it.
fn put(file: &Path, wait: Duration, next: &str) -> io::Result<()> {
    hold_hub_file(file, wait, |_| Ok((Some(next.to_string()), ())))
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_change_reads_the_file_as_it_is_and_leaves_only_the_file_and_its_lock() {
    let dir = temp("change");
    let file = dir.join("hideout.toml");
    let saw = hold_hub_file(&file, HUB_FILE_WAIT, |now| {
        Ok::<_, io::Error>((Some("one\n".into()), now.map(String::from)))
    })
    .unwrap();
    assert_eq!(saw, None, "there was no file yet");
    let saw = hold_hub_file(&file, HUB_FILE_WAIT, |now| {
        let now = now.unwrap().to_string();
        Ok::<_, io::Error>((Some(format!("{now}two\n")), now))
    })
    .unwrap();
    assert_eq!(saw, "one\n");
    // A change with no text writes nothing.
    hold_hub_file(&file, HUB_FILE_WAIT, |_| Ok::<_, io::Error>((None, ()))).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\ntwo\n");
    assert_eq!(names(&dir), ["hideout.toml", "hideout.toml.lock"]);
}

#[test]
fn writers_at_the_same_time_keep_every_change() {
    const WRITERS: usize = 2;
    const EACH: usize = 40;
    let dir = temp("together");
    let file = dir.join("hideout.toml");
    std::thread::scope(|s| {
        for writer in 0..WRITERS {
            let file = &file;
            s.spawn(move || {
                for n in 0..EACH {
                    hold_hub_file(file, Duration::from_secs(60), |now| {
                        let now = now.unwrap_or_default();
                        Ok::<_, io::Error>((Some(format!("{now}{writer}-{n}\n")), ()))
                    })
                    .unwrap();
                }
            });
        }
    });
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(text.lines().count(), WRITERS * EACH);
    for writer in 0..WRITERS {
        for n in 0..EACH {
            let line = format!("{writer}-{n}");
            assert!(text.lines().any(|l| l == line), "{line} is missing");
        }
    }
}

#[test]
fn a_refused_or_failed_change_leaves_the_file_as_it_was() {
    let dir = temp("refused");
    let file = dir.join("hideout.toml");
    put(&file, HUB_FILE_WAIT, "kept\n").unwrap();

    // The change refuses.
    let e = hold_hub_file(&file, HUB_FILE_WAIT, |_| {
        Err::<(Option<String>, ()), _>(io::Error::other("no"))
    })
    .unwrap_err();
    assert_eq!(e.to_string(), "no");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "kept\n");

    // The file can't be replaced: something reads it and shares only reading.
    let reader =
        std::os::windows::fs::OpenOptionsExt::share_mode(std::fs::OpenOptions::new().read(true), 1)
            .open(&file)
            .unwrap();
    assert!(put(&file, HUB_FILE_WAIT, "next\n").is_err());
    drop(reader);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "kept\n");
    assert_eq!(names(&dir), ["hideout.toml", "hideout.toml.lock"]);

    // The file can't be read as text: it is not written over, and the change is not asked.
    std::fs::write(&file, [0xff, 0xfe, 0x00]).unwrap();
    assert!(put(&file, HUB_FILE_WAIT, "next\n").is_err());
    assert_eq!(std::fs::read(&file).unwrap(), [0xff, 0xfe, 0x00]);
}

#[test]
fn a_lock_name_that_is_not_an_ordinary_file_refuses_the_change() {
    let dir = temp("not-a-file");
    let file = dir.join("hideout.toml");
    std::fs::create_dir(dir.join("hideout.toml.lock")).unwrap();
    assert!(put(&file, HUB_FILE_WAIT, "next\n").is_err());
    assert!(!file.exists());
}

const HOLD_IN: &str = "HIDEOUT_TEST_HOLD_FILE_IN";
const HOLDING: &str = "holding the settings file";

/// Not a test of its own: the body of the other process of the test below.
#[test]
fn another_process_that_holds_the_file() {
    let Some(dir) = std::env::var_os(HOLD_IN) else {
        return;
    };
    let file = Path::new(&dir).join("hideout.toml");
    hold_hub_file(&file, HUB_FILE_WAIT, |_| {
        println!("{HOLDING}");
        // Until stopped, or until the test that started this process is gone.
        let _ = std::io::Read::read(&mut std::io::stdin(), &mut [0]);
        Ok::<_, io::Error>((None, ()))
    })
    .unwrap();
}

/// Another process, without a window, that holds the file in `dir` when this answers.
fn holder(dir: &Path) -> Child {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "another_process_that_holds_the_file",
            "--nocapture",
        ])
        .env(HOLD_IN, dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .unwrap();
    let said = io::BufReader::new(child.stdout.take().unwrap())
        .lines()
        .any(|line| line.unwrap().contains(HOLDING));
    assert!(said, "the other process holds nothing");
    child
}

#[test]
fn another_holder_answers_busy_within_the_wait_and_a_stopped_one_holds_nothing() {
    let dir = temp("stopped");
    let file = dir.join("hideout.toml");
    put(&file, HUB_FILE_WAIT, "before\n").unwrap();
    let mut other = holder(&dir);

    for wait in [Duration::ZERO, Duration::from_millis(300)] {
        let asked = Instant::now();
        let e = put(&file, wait, "after\n").unwrap_err();
        let took = asked.elapsed();
        assert_eq!(e.kind(), io::ErrorKind::WouldBlock, "{e}");
        assert!(e.to_string().contains("hideout.toml.lock"), "{e}");
        // The system's timer may end a wait a little early.
        assert!(took + Duration::from_millis(50) >= wait, "{took:?}");
        assert!(took < Duration::from_secs(30), "{took:?}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "before\n");
    }

    // Stopped with no chance to release anything.
    other.kill().unwrap();
    other.wait().unwrap();

    put(&file, HUB_FILE_WAIT, "after\n").unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "after\n");
}

#[test]
fn a_waiting_writer_gets_the_file_when_the_holder_lets_go() {
    let dir = temp("handed-on");
    let file = dir.join("hideout.toml");
    std::thread::scope(|s| {
        // Made here, so a failed assertion lets the holder end.
        let (held, is_held) = std::sync::mpsc::channel();
        let (let_go, may_let_go) = std::sync::mpsc::channel::<()>();
        let file = &file;
        s.spawn(move || {
            hold_hub_file(file, HUB_FILE_WAIT, |_| {
                held.send(()).unwrap();
                let _ = may_let_go.recv();
                Ok::<_, io::Error>((Some("first\n".into()), ()))
            })
            .unwrap();
        });
        is_held.recv().unwrap();
        let second = s.spawn(move || {
            hold_hub_file(file, Duration::from_secs(60), |now| {
                Ok::<_, io::Error>((None, now.map(String::from)))
            })
            .unwrap()
        });
        let_go.send(()).unwrap();
        assert_eq!(second.join().unwrap().as_deref(), Some("first\n"));
    });
}
