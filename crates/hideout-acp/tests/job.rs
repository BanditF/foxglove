//! The engine's Job Object (plan §6 "Job Object"): its memory cap holds, it nests inside
//! whatever job runs the tests (the module's job in production) with no breakaway, and ending
//! the job or the engine ends the process. Window-free: the child is the fake agent, hidden,
//! waiting on its stdin.
#![cfg(windows)]

use std::process::{Command, Stdio};
use std::time::Duration;

use hideout_acp::job::EngineJob;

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
    job.kill();
    // Ended by the job: wait returns at once (a bound in case it doesn't).
    let start = std::time::Instant::now();
    let status = child.wait().unwrap();
    assert!(!status.success());
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[test]
fn dropping_the_job_ends_the_engine() {
    let job = EngineJob::create(0).unwrap();
    assert_eq!(job.memory_cap().unwrap(), 0);
    let mut child = job.spawn(fake_agent()).unwrap();
    // Its stdin stays open, so it would wait forever: only the job's close can end it.
    let _stdin = child.stdin.take();
    drop(job);
    child.wait().expect("kill on close ended it");
}
