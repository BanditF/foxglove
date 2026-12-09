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

/// An on-demand app (activation `open` or `call`) that was running when the hub came back and
/// gives up waiting for it (exit 0 before it is back) is started again too: the page that asked
/// for it is still waiting, and nothing would ask a second time (the Workbench, #1748 follow-up).
#[test]
fn an_on_demand_app_taken_back_that_exits_0_before_it_is_back_is_started_again() {
    let (mut p, t) = (Policy::new(), Instant::now());
    known(&mut p, t, false);
    let cmds = exited(&mut p, t, 0);
    assert!(launched(&cmds), "not started again: {cmds:?}");
    assert!(!states(&cmds).contains(&Value::Null), "{cmds:?}");
    assert_eq!(p.crashes(ID, t), 0);
}

/// An on-demand app that is back and then exits 0 has finished: it rests until asked again.
#[test]
fn an_on_demand_app_that_is_back_rests_after_exit_0() {
    let (mut p, t) = (Policy::new(), Instant::now());
    known(&mut p, t, false);
    p.handle(Ev::Ready { id: ID.into() }, t);
    assert!(!launched(&exited(&mut p, t, 0)));
    assert_eq!(p.state(ID), Some(State::Idle));
}

/// With the Workbench's real manifest (`crates/hideout-workbench/module.toml`: kind `service`,
/// activation `open`), as the driver learns it: taken back, then exit 0 before it is back, it
/// is started again, and its page never reads as idle meanwhile.
#[test]
fn the_workbench_taken_back_that_exits_0_is_started_again() {
    let text = include_str!("../../hideout-workbench/module.toml");
    let m = hideout_contract::module::Module::parse(text, &Default::default())
        .expect("the Workbench's manifest reads");
    assert_eq!(m.activation_on, vec!["open".to_string()]);
    let at_enable = crate::driver::starts_at_enable(Some(&m));
    assert!(!at_enable, "the Workbench starts on open, not on enable");
    let (mut p, t) = (Policy::new(), Instant::now());
    let cmds = known(&mut p, t, at_enable);
    assert!(!launched(&cmds), "a second instance was started");
    assert_eq!(states(&cmds), vec![json!("starting")], "{cmds:?}");
    let cmds = exited(&mut p, t + Duration::from_secs(30), 0);
    assert!(launched(&cmds), "not started again: {cmds:?}");
    assert!(!states(&cmds).contains(&Value::Null), "{cmds:?}");
    let h: Vec<String> = p.history(ID).into_iter().map(|(_, l)| l).collect();
    assert!(
        h.iter()
            .any(|l| l == "taken back, exited with code 0 before it was back; started again"),
        "{h:?}"
    );
}

/// Safe mode starts nothing (§7.10): a taken-back on-demand app that exits 0 before it is back
/// is not started again while it holds.
#[test]
fn safe_mode_blocks_the_taken_back_restart() {
    let (mut p, t) = (Policy::new(), Instant::now());
    known(&mut p, t, false);
    p.safe_mode = true;
    assert!(!launched(&exited(&mut p, t, 0)));
}

/// An app turned off after it was taken back, with `at_enable = false`, is not started by its
/// exit 0.
#[test]
fn a_disabled_taken_back_app_is_not_restarted() {
    let (mut p, t) = (Policy::new(), Instant::now());
    known(&mut p, t, false);
    p.slots.get_mut(ID).unwrap().enabled = false;
    assert!(!launched(&exited(&mut p, t, 0)));
}
