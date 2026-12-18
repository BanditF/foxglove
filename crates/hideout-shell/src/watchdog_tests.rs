// SPDX-License-Identifier: MIT
//! The watchdog's decisions on an injected clock (#2093): no window, no process.

use super::*;

const S: Duration = SLICE;

fn sample(beats: u64, busy: bool, hold: Hold) -> Sample {
    Sample { beats, busy, hold }
}

/// Looks once per slice from `from` with no progress; the looks until the probe.
fn looks_to_probe(stall: &mut Stall, from: u64, hold: Hold, most: u64) -> Option<u64> {
    (1..=most).find(|i| stall.look(S * (from + i) as u32, sample(1, true, hold)) == Step::Probe)
}

fn armed() -> Stall {
    let mut s = Stall::default();
    assert_eq!(s.look(S, sample(1, true, Hold::None)), Step::Watch);
    s
}

#[test]
fn a_silent_turn_is_probed_after_the_limit_and_not_before() {
    let mut s = armed();
    let n = looks_to_probe(&mut s, 1, Hold::None, 1000);
    assert_eq!(n, Some(STALL_LIMIT.as_secs()));
}

#[test]
fn progress_starts_the_count_again_and_rest_sleeps() {
    let mut s = armed();
    for i in 2..100 {
        assert_eq!(
            s.look(S * i, sample(u64::from(i), true, Hold::None)),
            Step::Watch
        );
    }
    // The turn ended since the last look: one more look, then sleep.
    assert_eq!(s.look(S * 100, sample(200, false, Hold::None)), Step::Watch);
    assert_eq!(s.look(S * 101, sample(200, false, Hold::None)), Step::Sleep);
}

#[test]
fn time_the_watchdog_did_not_see_is_not_counted() {
    let mut s = armed();
    // Eight hours of sleep, standby or a frozen process between two looks: one slice.
    let later = Duration::from_secs(8 * 3600);
    assert_eq!(s.look(later, sample(1, true, Hold::None)), Step::Watch);
    assert_eq!(s.stalled(), SLICE);
    // And an unbiased clock that did not move adds nothing.
    assert_eq!(s.look(later, sample(1, true, Hold::None)), Step::Watch);
    assert_eq!(s.stalled(), SLICE);
}

#[test]
fn a_debugger_or_session_end_holds_and_a_modal_stretches() {
    let mut s = armed();
    assert_eq!(looks_to_probe(&mut s, 1, Hold::Full, 1000), None);
    let mut s = armed();
    assert_eq!(
        looks_to_probe(&mut s, 1, Hold::Modal, 1000),
        Some(MODAL_LIMIT.as_secs())
    );
}

/// Turns `per_second` turns a second for `seconds`, as the loop would (sleeping what it's told).
fn run(p: &mut Pacer, at: &mut Instant, per_second: u32, seconds: u64) -> (u64, u32) {
    let end = *at + Duration::from_secs(seconds);
    let (mut turns, mut said) = (0, 0);
    while *at < end {
        let pace = p.turn(*at);
        said += u32::from(pace.say);
        turns += 1;
        *at += pace.wait.max(Duration::from_secs(1) / per_second);
    }
    (turns, said)
}

#[test]
fn a_long_spin_is_capped_and_said_once() {
    let (mut p, mut at) = (Pacer::default(), Instant::now());
    run(&mut p, &mut at, 1300, 30);
    assert!(!p.capped(), "not yet a minute");
    let (_, said) = run(&mut p, &mut at, 1300, 40);
    assert!(p.capped());
    assert_eq!(said, 1);
    let (turns, said) = run(&mut p, &mut at, 1300, 10);
    assert!(turns <= 10 * 63, "{turns} turns under the cap");
    assert_eq!(said, 0);
    // A rest lifts the cap; a second spin caps again without another line.
    at += Duration::from_secs(1);
    p.turn(at);
    assert!(!p.capped());
    let (_, said) = run(&mut p, &mut at, 1300, 70);
    assert!(p.capped());
    assert_eq!(said, 0);
}

#[test]
fn ordinary_rates_and_broken_runs_are_never_capped() {
    let (mut p, mut at) = (Pacer::default(), Instant::now());
    run(&mut p, &mut at, 60, 300);
    run(&mut p, &mut at, SPIN_RATE - 10, 300);
    assert!(!p.capped());
    for _ in 0..5 {
        run(&mut p, &mut at, 1300, 50);
        run(&mut p, &mut at, 60, 3);
    }
    assert!(!p.capped());
}

#[test]
fn a_restart_happens_at_most_once_per_period() {
    let dir = crate::scratch::Scratch::new("watchdog", "restart");
    let record = dir.join("run").join("hang-restart.json");
    let period = RESTART_PERIOD.as_millis() as u64;
    let t0 = 1_800_000_000_000;
    assert!(claim_restart(&record, t0), "no record yet");
    assert!(!claim_restart(&record, t0 + 1));
    assert!(!claim_restart(&record, t0 + period - 1));
    assert!(!claim_restart(&record, t0 - 1000), "the clock went back");
    // The refusals left the first restart's time.
    assert!(claim_restart(&record, t0 + period));
    std::fs::write(&record, b"{ torn").unwrap();
    assert!(!claim_restart(&record, t0 + 10 * period), "damaged");
    assert!(claim_restart(&record, t0 + 11 * period), "rewritten");
    // A record that cannot be written refuses.
    assert!(!claim_restart(&dir, t0));
}

#[test]
fn the_new_hub_starts_in_the_tray_and_is_told_whom_to_wait_for() {
    let c = restart_command(Path::new("hideout.exe"), 42);
    let args: Vec<String> = c
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args, ["--tray", "--after-hang", "42"]);
    assert_eq!(old_pid(args), Some(42));
    assert_eq!(old_pid(["--tray".to_string()]), None);
    assert_eq!(old_pid([AFTER_HANG_ARG.to_string(), "x".into()]), None);
}
