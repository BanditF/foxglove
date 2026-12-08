// SPDX-License-Identifier: MIT
//! #1748: an app taken back after a hub restart keeps the start rule of one this hub started.
//! The events come in the driver's order: `Taking`, `Known` (its own start rule), `Adopted`.

use super::*;

const ID: &str = "example.lab.taken";

fn known(p: &mut Policy, t: Instant, at_enable: bool) -> Vec<Cmd> {
    p.handle(Ev::Taking { id: ID.into() }, t);
    let mut out = p.handle(
        Ev::Known {
            id: ID.into(),
            name: "Lab".into(),
            enabled: true,
            at_enable,
            previous: None,
        },
        t,
    );
    out.extend(p.handle(
        Ev::Adopted {
            id: ID.into(),
            instance: 7,
        },
        t,
    ));
    out
}

fn launched(cmds: &[Cmd]) -> bool {
    cmds.iter()
        .any(|c| matches!(c, Cmd::Launch { id } if id == ID))
}

/// The row's state facts, in order (null: idle).
fn states(cmds: &[Cmd]) -> Vec<Value> {
    let key = format!("module.{ID}.state");
    cmds.iter()
        .filter_map(|c| match c {
            Cmd::Publish { key: k, value } if *k == key => Some(value.clone()),
            _ => None,
        })
        .collect()
}

fn exited(p: &mut Policy, t: Instant, code: i64) -> Vec<Cmd> {
    p.handle(
        Ev::Exited {
            id: ID.into(),
            instance: 7,
            code,
        },
        t,
    )
}

#[test]
fn taking_back_starts_no_second_instance_and_never_reads_as_idle() {
    let (mut p, t) = (Policy::new(), Instant::now());
    let cmds = known(&mut p, t, true);
    assert!(!launched(&cmds), "a second instance was started");
    // A waiter on the row (the sign-in copy) would read a null as "not started".
    assert_eq!(states(&cmds), vec![json!("starting")], "{cmds:?}");
    assert_eq!(p.state(ID), Some(State::Starting));
}

/// What must hold: taken back, then exiting 0 while the hub expected it to run on, it is
/// started again at once (within the normal backoff), and its history says so.
#[test]
fn a_taken_back_app_that_exits_0_is_started_again() {
    let (mut p, t) = (Policy::new(), Instant::now());
    known(&mut p, t, true);
    let t1 = t + Duration::from_secs(29);
    let cmds = exited(&mut p, t1, 0);
    assert!(launched(&cmds), "not started again: {cmds:?}");
    assert!(!states(&cmds).contains(&Value::Null), "{cmds:?}");
    let h: Vec<String> = p.history(ID).into_iter().map(|(_, l)| l).collect();
    assert!(
        h.iter()
            .any(|l| l == "taken back, exited with code 0 before it was back; started again"),
        "{h:?}"
    );
    // The new instance is an ordinary one: no crash was counted.
    assert_eq!(p.crashes(ID, t1), 0);
}

/// A crash of a taken-back app is restarted on the crash backoff, as one this hub started.
#[test]
fn a_taken_back_app_that_crashes_is_restarted_on_the_backoff() {
    let (mut p, t) = (Policy::new(), Instant::now());
    known(&mut p, t, true);
    p.handle(Ev::Ready { id: ID.into() }, t);
    assert!(!launched(&exited(&mut p, t, 3)));
    assert_eq!(p.next_deadline(), Some(t + backoff(1)));
    assert!(launched(&p.tick(t + backoff(1))));
}

/// Once back and running, an exit 0 is a stop, as for an instance this hub started (§7.7).
#[test]
fn a_taken_back_app_that_is_back_stops_as_a_started_one_does() {
    let (mut p, t) = (Policy::new(), Instant::now());
    known(&mut p, t, true);
    p.handle(Ev::Ready { id: ID.into() }, t);
    assert!(!launched(&exited(&mut p, t, 0)));
    assert_eq!(p.state(ID), Some(State::Idle));
}

/// An on-demand app is not started by an exit, taken back or not.
#[test]
fn an_on_demand_app_taken_back_rests_after_exit_0() {
    let (mut p, t) = (Policy::new(), Instant::now());
    known(&mut p, t, false);
    assert!(!launched(&exited(&mut p, t, 0)));
    assert_eq!(p.state(ID), Some(State::Idle));
}
