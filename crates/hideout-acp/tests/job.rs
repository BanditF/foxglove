//! The engine's Job Object (plan §6 "Job Object"): its memory cap holds, it nests inside
//! whatever job runs the tests (the module's job in production) with no breakaway, and ending
//! the job or the engine ends the process. Window-free: the child is the fake agent, hidden,
//! waiting on its stdin.
#![cfg(windows)]

use std::process::{Command, Stdio};
use std::time::Duration;

use hideout_acp::job::{priority_class, wait_exit, EngineJob, BELOW_NORMAL};

/// Bounded: every wait in these tests ends within this.
const WAIT_MS: u32 = 20_000;

fn fake_agent() -> Command {
    // Started only through EngineJob::spawn, which adds CREATE_NO_WINDOW.
    let mut c = Command::new(env!("CARGO_BIN_EXE_hideout-fake-acp"));
    hideout_acp::job::no_window(&mut c);
    let scenario = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("hideout-acp-job-{}.json", std::process::id()));
    std::fs::write(&scenario, "{}").unwrap();
    c.arg(scenario)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    c
}

#[test]
fn the_job_caps_memory_and_ending_it_ends_the_engine() {
    let job = EngineJob::create(256).unwrap();
    assert_eq!(job.memory_cap().unwrap(), 256 << 20);
    let mut child = job.spawn(fake_agent()).unwrap();
    assert_eq!(
        job.active_processes().unwrap(),
        1,
        "the engine runs inside the job"
    );
    assert_eq!(priority_class(&child), BELOW_NORMAL);
    job.kill();
    assert!(wait_exit(&child, WAIT_MS), "ended by the job");
    assert!(!child.wait().unwrap().success());
}

#[test]
fn dropping_the_job_ends_the_engine() {
    let job = EngineJob::create(0).unwrap();
    assert_eq!(job.memory_cap().unwrap(), 0);
    let mut child = job.spawn(fake_agent()).unwrap();
    // Its stdin stays open, so it would wait forever: only the job's close can end it.
    let _stdin = child.stdin.take();
    drop(job);
    assert!(wait_exit(&child, WAIT_MS), "kill on close ended it");
    let _ = child.wait();
}

#[test]
fn a_grandchild_is_held_below_normal_and_ends_with_the_job() {
    use std::io::BufRead;
    let job = EngineJob::create(0).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_hideout-fake-acp"));
    hideout_acp::job::no_window(&mut c);
    c.arg("--spawn-child")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = job.spawn(c).unwrap();
    let _stdin = child.stdin.take();
    // "child <pid> <class>", read on a thread so the wait is bounded.
    let out = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::BufReader::new(out).read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx
        .recv_timeout(Duration::from_millis(WAIT_MS as u64))
        .expect("the grandchild reported");
    let parts: Vec<&str> = line.split_whitespace().collect();
    assert_eq!(parts.first(), Some(&"child"), "{line}");
    assert_eq!(parts[2].parse::<u32>().unwrap(), BELOW_NORMAL, "{line}");
    // The engine, the grandchild, and the console hosts Windows starts for each.
    assert!(job.active_processes().unwrap() >= 2, "both inside the job");
    job.kill();
    assert!(wait_exit(&child, WAIT_MS));
    let _ = child.wait();
    // The grandchild went with it: the job holds no process.
    let deadline = std::time::Instant::now() + Duration::from_millis(WAIT_MS as u64);
    while job.active_processes().unwrap() > 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the grandchild outlived the job"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
