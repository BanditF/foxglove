// SPDX-License-Identifier: MIT
//! Tests for the supervisor policy, moved out of policy.rs.

use super::*;

mod history_tests {
    use super::*;

    /// Copy diagnostics' history: exit codes (hex for NTSTATUS), crash numbers, the stop and
    /// the ladder steps tried, in order.
    #[test]
    fn the_history_has_exit_codes_crashes_and_steps() {
        let mut p = Policy::new();
        let t0 = Instant::now();
        let id = "m.art".to_string();
        p.handle(
            Ev::Known {
                id: id.clone(),
                name: "Art".into(),
                enabled: true,
                at_enable: true,
                previous: None,
            },
            t0,
        );
        for n in 1..=5u64 {
            let t = t0 + Duration::from_secs(n);
            p.handle(
                Ev::Started {
                    id: id.clone(),
                    instance: n,
                },
                t,
            );
            p.handle(
                Ev::Exited {
                    id: id.clone(),
                    instance: n,
                    code: 0xC000_0005,
                },
                t,
            );
        }
        p.handle(
            Ev::StartAgain { id: id.clone() },
            t0 + Duration::from_secs(9),
        );
        let h: Vec<String> = p.history(&id).into_iter().map(|(_, l)| l).collect();
        assert!(
            h.contains(&"exited with code 3221225477 (0xC0000005)".to_string()),
            "{h:?}"
        );
        assert!(h.contains(&"crash 5 of 5 in 10 min".to_string()), "{h:?}");
        assert!(
            h.iter()
                .any(|l| l.starts_with("crash-stopped (stop 1); next step start-again")),
            "{h:?}"
        );
        assert_eq!(
            h.last().map(String::as_str),
            Some("step tried: start-again")
        );
        assert_eq!(p.stops(&id), 1);
        assert_eq!(exit_code(1), "1");
        assert_eq!(exit_code(-1), "4294967295 (0xFFFFFFFF)");
    }
}

/// #1534: a copy left from before a Hideout restart, and an app restarted because it couldn't
/// be taken back.
mod earlier_copy_tests {
    use super::*;

    const ID: &str = "m.art";

    fn known(enabled: bool, at_enable: bool) -> Ev {
        Ev::Known {
            id: ID.into(),
            name: "Art".into(),
            enabled,
            at_enable,
            previous: None,
        }
    }

    fn earlier(why: Option<Left>) -> Ev {
        Ev::Earlier { id: ID.into(), why }
    }

    /// #1561: what a launch asked for earlier says late neither ends an unsaved Off nor
    /// starts the app; a refused instance is still ended.
    #[test]
    fn a_late_launch_result_keeps_an_unsaved_off() {
        let t = Instant::now();
        let mut p = Policy::new();
        p.handle(known(true, true), t);
        p.handle(
            Ev::DisableUnsaved {
                id: ID.into(),
                why: crate::words::OffUnsaved::Unsaved,
            },
            t,
        );
        let id = || ID.to_string();
        for ev in [
            Ev::LaunchFailed {
                id: id(),
                reason: "no".into(),
            },
            Ev::NeedsOk { id: id() },
            Ev::NotInstalled {
                id: id(),
                path: "x".into(),
            },
            Ev::VersionMismatch {
                id: id(),
                said: None,
                registered: "1".into(),
            },
            Ev::Refused { id: id() },
            Ev::NeedsHub { id: id() },
        ] {
            let refused = matches!(ev, Ev::Refused { .. });
            let cmds = p.handle(ev, t);
            let ended = cmds
                .iter()
                .any(|c| matches!(c, Cmd::KillInstance { id, .. } if id == ID));
            assert_eq!(ended, refused, "{cmds:?}");
            assert_eq!(p.state(ID), Some(State::Off));
            assert!(p.off_is_unsaved(ID));
            assert!(!cmds.iter().any(|c| matches!(c, Cmd::Launch { .. })));
        }
        // Start again then says what blocks it, and starts nothing.
        let cmds = p.handle(Ev::Enable { id: id() }, t);
        assert_eq!(p.state(ID), Some(State::NeedsHub));
        assert!(!p.off_is_unsaved(ID));
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::Launch { .. })));
    }

    /// #1553: an Off that couldn't be saved is said before the state reads off, goes with every
    /// start, saved Off and removal, and holds the app off against a list read that still
    /// says on.
    #[test]
    fn an_unsaved_off_is_said_until_something_settles_it() {
        use crate::words::OffUnsaved;
        let t = Instant::now();
        let unsaved = || Ev::DisableUnsaved {
            id: ID.into(),
            why: OffUnsaved::Busy,
        };
        let mut p = Policy::new();
        p.handle(known(true, true), t);

        let cmds = p.handle(unsaved(), t);
        assert_eq!(p.state(ID), Some(State::Off));
        assert_eq!(fact(&cmds, "off"), Some(json!("busy")));
        let at = |k: &str| {
            let want = format!("module.{ID}.{k}");
            cmds.iter()
                .position(|c| matches!(c, Cmd::Publish { key, .. } if *key == want))
        };
        assert!(at("off") < at("state"));
        // A read that says off settles nothing here.
        assert_eq!(fact(&p.handle(known(false, true), t), "off"), None);
        // One that still says on starts nothing: still off, and still said.
        let cmds = p.handle(known(true, true), t);
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::Launch { .. })));
        assert_eq!(fact(&cmds, "state"), Some(json!("off")));
        assert_eq!(fact(&cmds, "off"), None);
        assert_eq!(p.enabled(ID), Some(false));
        assert_eq!(p.off_unsaved(), [ID]);
        // Start again releases it.
        let cmds = p.handle(Ev::Enable { id: ID.into() }, t);
        assert!(cmds.iter().any(|c| matches!(c, Cmd::Launch { .. })));
        assert_eq!(fact(&cmds, "off"), Some(Value::Null));

        for settles in [
            Ev::Disable { id: ID.into() },
            Ev::Enable { id: ID.into() },
            Ev::SavedBack {
                id: ID.into(),
                failed: None,
            },
        ] {
            p.handle(unsaved(), t);
            assert_eq!(fact(&p.handle(settles, t), "off"), Some(Value::Null));
            assert!(p.off_unsaved().is_empty());
        }
        // Nothing to clear: nothing published.
        let cmds = p.handle(Ev::Disable { id: ID.into() }, t);
        assert_eq!(fact(&cmds, "off"), None);

        p.handle(unsaved(), t);
        assert!(p.forget(ID));
        assert!(p.off_unsaved().is_empty());
        // An app with no slot has the fact all the same.
        let cmds = p.handle(unsaved(), t);
        assert_eq!(fact(&cmds, "off"), Some(json!("busy")));
        // Learnt only now, from a file that says on: held off too.
        let cmds = p.handle(known(true, true), t);
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::Launch { .. })));
        assert_eq!(fact(&cmds, "state"), Some(json!("off")));
        assert_eq!(p.off_unsaved(), [ID]);
    }

    fn start_again() -> Ev {
        Ev::StartAgain { id: ID.into() }
    }

    fn launches(cmds: &[Cmd]) -> usize {
        cmds.iter()
            .filter(|c| matches!(c, Cmd::Launch { .. }))
            .count()
    }

    fn checks(cmds: &[Cmd]) -> usize {
        cmds.iter()
            .filter(|c| matches!(c, Cmd::CheckEarlier { .. }))
            .count()
    }

    /// The last value `cmds` publishes for the app's fact `k`; `None`: it isn't published.
    fn fact(cmds: &[Cmd], k: &str) -> Option<Value> {
        let key = format!("module.{ID}.{k}");
        cmds.iter().rev().find_map(|c| match c {
            Cmd::Publish { key: at, value } if *at == key => Some(value.clone()),
            _ => None,
        })
    }

    /// A hub restart that found a copy it couldn't account for.
    fn left(why: Left, at_enable: bool) -> (Policy, Vec<Cmd>) {
        let mut p = Policy::new();
        let t = Instant::now();
        let mut cmds = p.handle(earlier(Some(why)), t);
        cmds.extend(p.handle(known(true, at_enable), t));
        (p, cmds)
    }

    #[test]
    fn nothing_starts_beside_an_earlier_copy_and_the_row_says_why() {
        for why in [Left::Unchecked, Left::Unidentified, Left::NotEnded] {
            let (mut p, cmds) = left(why, true);
            assert_eq!((launches(&cmds), checks(&cmds)), (0, 0), "{why:?}");
            assert_eq!(p.state(ID), Some(State::InstallFailed));
            assert_eq!(fact(&cmds, "reason"), Some(json!(words::earlier_row(why))));
            assert_eq!(fact(&cmds, "earlier"), Some(json!(why.id())));
            assert_eq!(fact(&cmds, "failed"), Some(json!("earlier")));
            // No timer and no call starts it.
            assert_eq!(p.next_deadline(), None);
            let cmds = p.handle(Ev::Activate { id: ID.into() }, Instant::now());
            assert_eq!(launches(&cmds), 0, "{why:?}");
        }
    }

    #[test]
    fn try_again_looks_once_and_starts_only_when_the_copy_is_gone() {
        let (mut p, _) = left(Left::NotEnded, true);
        let t = Instant::now();
        let cmds = p.handle(start_again(), t);
        assert_eq!((launches(&cmds), checks(&cmds)), (0, 1));
        assert_eq!(fact(&cmds, "reason"), Some(json!(words::CHECKING_EARLIER)));
        assert_eq!(fact(&cmds, "earlier"), Some(json!("checking")));
        // Pressed again while the look runs: no second look.
        let cmds = p.handle(start_again(), t);
        assert_eq!((launches(&cmds), checks(&cmds)), (0, 0));
        // Still there: the row says why again.
        let cmds = p.handle(earlier(Some(Left::NotEnded)), t);
        assert_eq!((launches(&cmds), checks(&cmds)), (0, 0));
        assert_eq!(
            fact(&cmds, "reason"),
            Some(json!(words::earlier_row(Left::NotEnded)))
        );
        // Gone: it starts, once.
        assert_eq!(checks(&p.handle(start_again(), t)), 1);
        let cmds = p.handle(earlier(None), t);
        assert_eq!((launches(&cmds), checks(&cmds)), (1, 0));
        assert_eq!(p.state(ID), Some(State::Starting));
        assert_eq!(fact(&cmds, "earlier"), Some(Value::Null));
        assert_eq!(fact(&cmds, "failed"), Some(Value::Null));
    }

    #[test]
    fn turning_it_off_keeps_the_fact_and_turning_it_on_looks_first() {
        let (mut p, _) = left(Left::Unidentified, true);
        let t = Instant::now();
        let cmds = p.handle(Ev::Disable { id: ID.into() }, t);
        assert_eq!(p.state(ID), Some(State::Off));
        assert_eq!(fact(&cmds, "earlier"), None, "the fact stays");
        let cmds = p.handle(Ev::Enable { id: ID.into() }, t);
        assert_eq!((launches(&cmds), checks(&cmds)), (0, 1));
        // Turned off while the look runs: the answer starts nothing.
        p.handle(Ev::Disable { id: ID.into() }, t);
        let cmds = p.handle(earlier(None), t);
        assert_eq!(launches(&cmds), 0);
        assert_eq!(p.state(ID), Some(State::Off));
    }

    #[test]
    fn an_app_that_waits_for_its_first_use_only_gets_the_look() {
        let mut p = Policy::new();
        let t = Instant::now();
        p.handle(earlier(Some(Left::Unchecked)), t);
        p.handle(known(false, false), t);
        let cmds = p.handle(Ev::Enable { id: ID.into() }, t);
        assert_eq!((launches(&cmds), checks(&cmds)), (0, 1));
        let cmds = p.handle(earlier(None), t);
        assert_eq!(launches(&cmds), 0);
        assert_eq!(p.state(ID), Some(State::Idle));
        assert_eq!(fact(&cmds, "failed"), Some(Value::Null));
    }

    #[test]
    fn safe_mode_and_start_normally_start_nothing_beside_it() {
        let mut p = Policy::new();
        p.safe_mode = true;
        let t = Instant::now();
        p.handle(earlier(Some(Left::Unchecked)), t);
        let cmds = p.handle(known(true, true), t);
        assert_eq!((launches(&cmds), checks(&cmds)), (0, 0));
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        let cmds = p.handle(Ev::StartNormally, t);
        assert_eq!(launches(&cmds), 0);
    }

    /// The next start of an app that was ended because it couldn't be taken back says so, also
    /// when that start waits for the app's first use. The line goes with the next state.
    #[test]
    fn the_restart_is_said_once_it_runs_again() {
        for at_enable in [true, false] {
            let mut p = Policy::new();
            let t = Instant::now();
            p.handle(Ev::Relaunched { id: ID.into() }, t);
            let mut cmds = p.handle(known(true, at_enable), t);
            if !at_enable {
                assert_eq!(launches(&cmds), 0);
                cmds = p.handle(Ev::Activate { id: ID.into() }, t);
            }
            assert_eq!(launches(&cmds), 1);
            assert_eq!(fact(&cmds, "relaunched"), None);
            p.handle(
                Ev::Started {
                    id: ID.into(),
                    instance: 1,
                },
                t,
            );
            let cmds = p.handle(Ev::Ready { id: ID.into() }, t);
            assert_eq!(fact(&cmds, "relaunched"), Some(json!(true)));
            let cmds = p.handle(Ev::Disable { id: ID.into() }, t);
            assert_eq!(fact(&cmds, "relaunched"), Some(Value::Null));
        }
    }
}

mod safe_mode_tests {
    use super::*;

    fn known(id: &str, enabled: bool, at_enable: bool) -> Ev {
        Ev::Known {
            id: id.into(),
            name: id.into(),
            enabled,
            at_enable,
            previous: None,
        }
    }

    fn launches(cmds: &[Cmd]) -> Vec<String> {
        cmds.iter()
            .filter_map(|c| match c {
                Cmd::Launch { id } => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    /// Safe mode starts nothing; Start normally starts each enabled module that starts at
    /// enable, once, and nothing that is off or waits for a call.
    #[test]
    fn start_normally_starts_the_enabled_modules() {
        let mut p = Policy::new();
        p.safe_mode = true;
        let t = Instant::now();
        let mut cmds = Vec::new();
        for ev in [
            known("m.art", true, true),
            known("m.beat", true, true),
            known("m.call", true, false),
            known("m.off", false, true),
        ] {
            cmds.extend(p.handle(ev, t));
        }
        assert!(launches(&cmds).is_empty(), "safe mode started {cmds:?}");
        assert!(p
            .handle(
                Ev::Activate {
                    id: "m.call".into()
                },
                t
            )
            .is_empty());
        let cmds = p.handle(Ev::StartNormally, t);
        assert_eq!(launches(&cmds), ["m.art", "m.beat"]);
        assert!(!p.safe_mode);
        assert_eq!(p.state("m.art"), Some(State::Starting));
        // Pressed again (the tray and the banner): nothing starts twice.
        assert!(launches(&p.handle(Ev::StartNormally, t)).is_empty());
        // Activation works again outside safe mode.
        assert_eq!(
            launches(&p.handle(
                Ev::Activate {
                    id: "m.call".into()
                },
                t
            )),
            ["m.call"]
        );
        assert!(p
            .history("m.art")
            .iter()
            .any(|(_, l)| l == "safe mode ended: started normally"));
    }

    /// A search's rounds (#1033): in safe mode only the round's modules start; the next round
    /// stops the ones out of it (no crash, still enabled); `None` stops them all; activation
    /// stays held for modules out of the round; Start normally ends the round and starts all.
    #[test]
    fn rounds_start_their_half_and_stop_the_rest() {
        let mut p = Policy::new();
        p.safe_mode = true;
        let t = Instant::now();
        for id in ["m.a", "m.b", "m.c"] {
            assert!(launches(&p.handle(known(id, true, true), t)).is_empty());
        }
        p.handle(known("m.off", false, true), t);
        let set = |ids: &[&str]| Some(ids.iter().map(|s| s.to_string()).collect());
        assert_eq!(p.startable().len(), 3);
        let cmds = p.handle(
            Ev::Round {
                on: set(&["m.a", "m.b", "m.off"]),
            },
            t,
        );
        assert_eq!(launches(&cmds), ["m.a", "m.b"]);
        p.handle(
            Ev::Started {
                id: "m.a".into(),
                instance: 1,
            },
            t,
        );
        p.handle(Ev::Ready { id: "m.a".into() }, t);
        p.handle(
            Ev::Started {
                id: "m.b".into(),
                instance: 1,
            },
            t,
        );
        assert!(launches(&p.handle(Ev::Activate { id: "m.c".into() }, t)).is_empty());
        let cmds = p.handle(Ev::Round { on: set(&["m.c"]) }, t);
        assert_eq!(launches(&cmds), ["m.c"]);
        let kills: Vec<_> = cmds
            .iter()
            .filter_map(|c| match c {
                Cmd::Kill { id } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(kills, ["m.a", "m.b"]);
        assert_eq!(p.state("m.a"), Some(State::Idle));
        // The killed instance's exit is no crash.
        p.handle(
            Ev::Exited {
                id: "m.a".into(),
                instance: 1,
                code: 1,
            },
            t,
        );
        assert_eq!(p.crashes("m.a", t), 0);
        assert_eq!(p.state("m.a"), Some(State::Idle));
        p.handle(
            Ev::Started {
                id: "m.c".into(),
                instance: 1,
            },
            t,
        );
        let cmds = p.handle(Ev::Round { on: None }, t);
        assert!(launches(&cmds).is_empty());
        assert!(cmds.contains(&Cmd::Kill { id: "m.c".into() }));
        assert!(p.safe_mode && p.round.is_none());
        let cmds = p.handle(Ev::StartNormally, t);
        assert_eq!(launches(&cmds), ["m.a", "m.b", "m.c"]);
    }

    /// An enabled row that is not started at enable rests idle and says so with a null state
    /// fact, so a waiter on the row (the sign-in copy) is answered at once.
    #[test]
    fn an_enabled_idle_row_publishes_its_state() {
        let mut p = Policy::new();
        let cmds = p.handle(known("m.rest", true, false), Instant::now());
        assert_eq!(p.state("m.rest"), Some(State::Idle));
        assert!(cmds.iter().any(|c| matches!(
            c,
            Cmd::Publish { key, value } if key == "module.m.rest.state" && value.is_null()
        )));
        assert!(launches(&cmds).is_empty());
    }

    /// Turn on in safe mode (#1033): saved on, not started, no state id (the row reads "On ·
    /// not started in safe mode"); Start normally then starts it.
    #[test]
    fn turn_on_in_safe_mode_waits_for_start_normally() {
        let mut p = Policy::new();
        p.safe_mode = true;
        let t = Instant::now();
        p.handle(known("m.oak", false, true), t);
        assert_eq!(p.state("m.oak"), Some(State::Off));
        let cmds = p.handle(Ev::Enable { id: "m.oak".into() }, t);
        assert!(launches(&cmds).is_empty(), "safe mode started {cmds:?}");
        assert_eq!(p.state("m.oak"), Some(State::Idle));
        assert_eq!(State::Idle.id(), None);
        assert_eq!(launches(&p.handle(Ev::StartNormally, t)), ["m.oak"]);
    }

    /// The last `module.<id>.held` value published in `cmds`.
    fn held_fact<'a>(cmds: &'a [Cmd], id: &str) -> Option<&'a Value> {
        let want = format!("module.{id}.held");
        cmds.iter().rev().find_map(|c| match c {
            Cmd::Publish { key, value } if *key == want => Some(value),
            _ => None,
        })
    }

    /// `module.<id>.held` (#1517): true from Known in safe mode and before the state, null for
    /// an app on in a round, true again when a round drops it, null for all after Start
    /// normally. `held` answers the same, also for an app not known yet.
    #[test]
    fn the_held_fact_follows_safe_mode_and_the_round() {
        let mut p = Policy::new();
        p.safe_mode = true;
        let t = Instant::now();
        let cmds = p.handle(known("m.a", true, true), t);
        assert_eq!(held_fact(&cmds, "m.a"), Some(&json!(true)));
        let at = |key: &str| {
            cmds.iter()
                .position(|c| matches!(c, Cmd::Publish { key: k, .. } if k == key))
        };
        assert!(at("module.m.a.held") < at("module.m.a.state"), "{cmds:?}");
        let cmds = p.handle(known("m.off", false, true), t);
        assert_eq!(held_fact(&cmds, "m.off"), Some(&json!(true)));
        p.handle(known("m.b", true, true), t);
        assert!(p.held("m.a") && p.held("m.new"));
        let set = |ids: &[&str]| Some(ids.iter().map(|s| s.to_string()).collect());
        let cmds = p.handle(Ev::Round { on: set(&["m.a"]) }, t);
        assert_eq!(held_fact(&cmds, "m.a"), Some(&Value::Null));
        assert_eq!(held_fact(&cmds, "m.b"), Some(&json!(true)));
        assert_eq!(held_fact(&cmds, "m.off"), Some(&json!(true)));
        assert!(!p.held("m.a") && p.held("m.b"));
        let cmds = p.handle(Ev::Round { on: set(&["m.b"]) }, t);
        assert_eq!(held_fact(&cmds, "m.a"), Some(&json!(true)));
        assert_eq!(held_fact(&cmds, "m.b"), Some(&Value::Null));
        let cmds = p.handle(Ev::StartNormally, t);
        for id in ["m.a", "m.b", "m.off"] {
            assert_eq!(held_fact(&cmds, id), Some(&Value::Null), "{id}");
            assert!(!p.held(id), "{id}");
        }
        let cmds = p.handle(known("m.a", true, true), t);
        assert_eq!(held_fact(&cmds, "m.a"), Some(&Value::Null));
    }

    /// Step truth (#1517): the way out the held lines name works. A stopped app is held (Start
    /// again does nothing); after Start normally, also after Stop finding, it is not held and
    /// Start again starts it.
    #[test]
    fn a_stopped_app_starts_by_hand_after_start_normally() {
        for search in [false, true] {
            let mut p = Policy::new();
            let t = Instant::now();
            p.handle(known("m.a", true, true), t);
            let mut n = 0;
            while p.state("m.a") != Some(State::CrashStopped) {
                n += 1;
                assert!(n < 20, "never stopped");
                p.handle(
                    Ev::Started {
                        id: "m.a".into(),
                        instance: n,
                    },
                    t,
                );
                p.handle(
                    Ev::Exited {
                        id: "m.a".into(),
                        instance: n,
                        code: 1,
                    },
                    t,
                );
                if p.state("m.a") == Some(State::Restarting) {
                    p.tick(t + Duration::from_secs(120));
                }
            }
            p.safe_mode = true;
            if search {
                let on = Some(BTreeSet::from(["m.a".to_string()]));
                p.handle(Ev::Round { on }, t);
                // Stop finding.
                p.handle(Ev::Round { on: None }, t);
            }
            assert!(p.held("m.a"));
            let again = Ev::StartAgain { id: "m.a".into() };
            assert!(launches(&p.handle(again.clone(), t)).is_empty());
            // Start normally leaves a stopped app as it is.
            assert!(launches(&p.handle(Ev::StartNormally, t)).is_empty());
            assert!(!p.held("m.a"));
            assert_eq!(launches(&p.handle(again, t)), ["m.a"], "search {search}");
        }
    }
}

mod withdrawn_tests {
    use super::*;

    const ID: &str = "m.art";

    fn running(p: &mut Policy, t: Instant, previous: Option<&str>) {
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Art".into(),
                enabled: true,
                at_enable: true,
                previous: previous.map(String::from),
            },
            t,
        );
        p.handle(
            Ev::Started {
                id: ID.into(),
                instance: 1,
            },
            t,
        );
        p.handle(Ev::Ready { id: ID.into() }, t);
    }

    fn revoked(go_back: Option<&str>) -> Ev {
        Ev::Revoked {
            id: ID.into(),
            version: "0.5.0".into(),
            go_back: go_back.map(String::from),
        }
    }

    fn fact<'a>(cmds: &'a [Cmd], key: &str) -> Option<&'a Value> {
        let want = format!("module.{ID}.{key}");
        cmds.iter().rev().find_map(|c| match c {
            Cmd::Publish { key: k, value } if *k == want => Some(value),
            _ => None,
        })
    }

    fn count(cmds: &[Cmd], f: impl Fn(&Cmd) -> bool) -> usize {
        cmds.iter().filter(|c| f(c)).count()
    }

    /// Stopped, Withdrawn, one notification per version, and nothing starts it.
    #[test]
    fn a_withdrawn_running_module_stops_and_stays_stopped() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, Some("0.4.2"));
        let cmds = p.handle(revoked(Some("0.4.2")), t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Kill { .. })), 1);
        assert_eq!(p.state(ID), Some(State::Revoked));
        assert_eq!(fact(&cmds, "state"), Some(&json!("revoked")));
        assert_eq!(fact(&cmds, "reason"), Some(&json!(words::WITHDRAWN_LINE)));
        assert_eq!(fact(&cmds, "previous"), Some(&json!("0.4.2")));
        let notes: Vec<&Cmd> = cmds
            .iter()
            .filter(|c| matches!(c, Cmd::Notify { .. }))
            .collect();
        assert_eq!(notes.len(), 1);
        if let Cmd::Notify { title, body, .. } = notes[0] {
            assert_eq!(title, "Art 0.5.0 was withdrawn");
            assert_eq!(body, "Its publisher withdrew it, so Hideout stopped it.");
        }
        assert!(cmds.contains(&Cmd::RememberNotified {
            id: ID.into(),
            version: "0.5.0".into()
        }));
        // Its exit afterwards is no crash; nothing restarts it.
        let cmds = p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 1,
            },
            t,
        );
        assert!(cmds.is_empty(), "{cmds:?}");
        assert_eq!(p.crashes(ID, t), 0);
        // Start again, an activation, Enable and Start normally start nothing.
        for ev in [
            Ev::StartAgain { id: ID.into() },
            Ev::Activate { id: ID.into() },
            Ev::Enable { id: ID.into() },
            Ev::StartNormally,
        ] {
            let cmds = p.handle(ev.clone(), t);
            assert_eq!(
                count(&cmds, |c| matches!(c, Cmd::Launch { .. })),
                0,
                "{ev:?} started it"
            );
            assert_eq!(p.state(ID), Some(State::Revoked), "{ev:?}");
        }
        // Seen again: no second notification.
        let cmds = p.handle(revoked(Some("0.4.2")), t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Notify { .. })), 0);
    }

    /// A later sign-in: the card again (state revoked), no notification.
    #[test]
    fn a_withdrawal_notified_before_is_not_notified_again() {
        let mut p = Policy::new();
        p.already_notified(ID, "0.5.0");
        let t = Instant::now();
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Art".into(),
                enabled: true,
                at_enable: false,
                previous: None,
            },
            t,
        );
        let cmds = p.handle(revoked(None), t);
        assert_eq!(p.state(ID), Some(State::Revoked));
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Notify { .. })), 0);
        // The stop reaches the driver also with no instance known to run (#1450).
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Kill { .. })), 1);
        // Another withdrawn version is a new event: notified once.
        let cmds = p.handle(
            Ev::Revoked {
                id: ID.into(),
                version: "0.5.1".into(),
                go_back: None,
            },
            t,
        );
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Notify { .. })), 1);
    }

    /// Turn off: Off (the dot goes), still withdrawn; a Turn on that arrives anyway doesn't
    /// start it.
    #[test]
    fn turned_off_it_stays_off_and_withdrawn() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, None);
        p.handle(revoked(None), t);
        let cmds = p.handle(Ev::Disable { id: ID.into() }, t);
        assert_eq!(fact(&cmds, "state"), Some(&json!("off")));
        assert_eq!(p.withdrawn(ID), Some("0.5.0"));
        let cmds = p.handle(Ev::Enable { id: ID.into() }, t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
        assert_eq!(p.state(ID), Some(State::Revoked));
        // Withdrawn while off: nothing to stop, no notification.
        let mut p = Policy::new();
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Art".into(),
                enabled: false,
                at_enable: true,
                previous: None,
            },
            t,
        );
        let cmds = p.handle(revoked(None), t);
        assert_eq!(p.state(ID), Some(State::Off));
        assert!(cmds.iter().all(|c| !matches!(c, Cmd::Notify { .. })));
    }

    /// A launch refused only for the missing OK reads "Waits for your OK" and `failed` is `ok`,
    /// never the crash wording; a plain launch failure still says `launch` (not misreported).
    #[test]
    fn a_missing_ok_is_worded_as_waiting_and_a_failed_start_is_not_misreported() {
        let t = Instant::now();
        let mut p = Policy::new();
        running(&mut p, t, None);
        let cmds = p.handle(Ev::NeedsOk { id: ID.into() }, t);
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        assert_eq!(fact(&cmds, "failed"), Some(&json!("ok")));
        assert_eq!(fact(&cmds, "reason"), Some(&json!(words::WAITS_FOR_OK)));
        let mut p = Policy::new();
        running(&mut p, t, None);
        let cmds = p.handle(
            Ev::LaunchFailed {
                id: ID.into(),
                reason: words::DIDNT_START.into(),
            },
            t,
        );
        assert_eq!(fact(&cmds, "failed"), Some(&json!("launch")));
        assert_eq!(fact(&cmds, "reason"), Some(&json!(words::DIDNT_START)));
    }

    /// The user's Allow turns the module on: a module that sat in `install-failed` is started,
    /// as Start again does. Safe mode and a module that is off for another reason start nothing
    /// extra, and a module that is already running is not started twice.
    #[test]
    fn turn_on_after_the_ok_starts_a_module_that_could_not_start() {
        let t = Instant::now();
        let mut p = Policy::new();
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Art".into(),
                enabled: true,
                at_enable: true,
                previous: None,
            },
            t,
        );
        p.handle(Ev::NeedsOk { id: ID.into() }, t);
        let cmds = p.handle(Ev::Enable { id: ID.into() }, t);
        assert_eq!(
            count(&cmds, |c| matches!(c, Cmd::Launch { .. })),
            1,
            "{cmds:?}"
        );
        // Not turned on (no Enable): a missing OK alone starts nothing.
        let mut p = Policy::new();
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Art".into(),
                enabled: true,
                at_enable: true,
                previous: None,
            },
            t,
        );
        let cmds = p.handle(Ev::NeedsOk { id: ID.into() }, t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
        // Safe mode: held, nothing starts.
        let mut p = Policy::new();
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Art".into(),
                enabled: true,
                at_enable: true,
                previous: None,
            },
            t,
        );
        p.handle(Ev::NeedsOk { id: ID.into() }, t);
        p.safe_mode = true;
        let cmds = p.handle(Ev::Enable { id: ID.into() }, t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
        // A running module: Enable starts nothing.
        let mut p = Policy::new();
        running(&mut p, t, None);
        let cmds = p.handle(Ev::Enable { id: ID.into() }, t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
    }

    fn known_slot(p: &mut Policy, id: &str, at_enable: bool, t: Instant) {
        p.handle(
            Ev::Known {
                id: id.into(),
                name: id.into(),
                enabled: true,
                at_enable,
                previous: None,
            },
            t,
        );
    }

    /// An on-demand module (`at_enable` false) whose start (an open of its page) was refused
    /// only for the missing OK: the Turn on that follows the user's Allow starts it, as the open
    /// asked (the Workbench after an update, 2026-12-18). Before, it stayed "Waits for your OK"
    /// with its page on "Starting…", and no later open started it either (an open starts only
    /// an idle module).
    #[test]
    fn an_on_demand_module_whose_start_waited_for_the_ok_starts_after_the_allow() {
        let t = Instant::now();
        let mut p = Policy::new();
        known_slot(&mut p, ID, false, t);
        let launches = |cmds: &[Cmd]| count(cmds, |c| matches!(c, Cmd::Launch { .. }));
        // The page opens: the start is asked for, and refused for the missing OK.
        assert_eq!(launches(&p.handle(Ev::Activate { id: ID.into() }, t)), 1);
        p.handle(Ev::NeedsOk { id: ID.into() }, t);
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        // The Allow, then its Turn on: the start goes ahead (the launch checks the OK again).
        let cmds = p.handle(Ev::Enable { id: ID.into() }, t);
        assert_eq!(launches(&cmds), 1, "{cmds:?}");
        assert_eq!(p.state(ID), Some(State::Starting));
    }

    /// The same module, when the OK was given another way (Change..., the command line): the
    /// next open of its page tries the start again. With the OK still missing the launch refuses
    /// again, so it only reads "Waits for your OK" once more.
    #[test]
    fn an_open_tries_again_a_start_that_waited_for_the_ok() {
        let t = Instant::now();
        let mut p = Policy::new();
        known_slot(&mut p, ID, false, t);
        let launches = |cmds: &[Cmd]| count(cmds, |c| matches!(c, Cmd::Launch { .. }));
        p.handle(Ev::Activate { id: ID.into() }, t);
        p.handle(Ev::NeedsOk { id: ID.into() }, t);
        assert_eq!(launches(&p.handle(Ev::Activate { id: ID.into() }, t)), 1);
        // Refused again: still waiting, and the next open tries once more.
        p.handle(Ev::NeedsOk { id: ID.into() }, t);
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        assert_eq!(launches(&p.handle(Ev::Activate { id: ID.into() }, t)), 1);
    }

    /// Review 2060 M1: a quarantine that arrives while the launch runs, with the missing-OK
    /// refusal landing after it, marks nothing. No later open or Turn on clears the quarantine;
    /// Start again still does, as before.
    #[test]
    fn a_late_missing_ok_after_a_quarantine_never_lets_an_open_clear_it() {
        let t = Instant::now();
        let launches = |cmds: &[Cmd]| count(cmds, |c| matches!(c, Cmd::Launch { .. }));
        let mut p = Policy::new();
        known_slot(&mut p, ID, false, t);
        assert_eq!(launches(&p.handle(Ev::Activate { id: ID.into() }, t)), 1);
        p.handle(Ev::Quarantine { id: ID.into() }, t);
        p.handle(Ev::NeedsOk { id: ID.into() }, t);
        assert_eq!(launches(&p.handle(Ev::Activate { id: ID.into() }, t)), 0);
        assert_eq!(launches(&p.handle(Ev::Enable { id: ID.into() }, t)), 0);
        assert_eq!(launches(&p.handle(Ev::Activate { id: ID.into() }, t)), 0);
        // Needs a newer hub, the same way.
        let mut p = Policy::new();
        known_slot(&mut p, ID, false, t);
        p.handle(Ev::Activate { id: ID.into() }, t);
        p.handle(Ev::NeedsHub { id: ID.into() }, t);
        p.handle(Ev::NeedsOk { id: ID.into() }, t);
        assert_eq!(launches(&p.handle(Ev::Activate { id: ID.into() }, t)), 0);
        assert_eq!(launches(&p.handle(Ev::Enable { id: ID.into() }, t)), 0);
        // The quarantine's own way out is unchanged: Start again.
        let mut p = Policy::new();
        known_slot(&mut p, ID, false, t);
        p.handle(Ev::Activate { id: ID.into() }, t);
        p.handle(Ev::Quarantine { id: ID.into() }, t);
        p.handle(Ev::NeedsOk { id: ID.into() }, t);
        assert_eq!(launches(&p.handle(Ev::StartAgain { id: ID.into() }, t)), 1);
    }

    /// Review 2060 S4: turned off after it waited, opened: nothing starts. Turn on pressed twice,
    /// or a Turn on and an open together: one start. Another refusal after the missing OK
    /// (not installed, another version) ends the wait. The start after the OK has its own line.
    #[test]
    fn the_start_after_the_ok_happens_once_and_only_while_it_waits() {
        let t = Instant::now();
        let launches = |cmds: &[Cmd]| count(cmds, |c| matches!(c, Cmd::Launch { .. }));
        let waiting = |p: &mut Policy| {
            known_slot(p, ID, false, t);
            p.handle(Ev::Activate { id: ID.into() }, t);
            p.handle(Ev::NeedsOk { id: ID.into() }, t);
        };
        // Turned off, then opened.
        let mut p = Policy::new();
        waiting(&mut p);
        p.handle(Ev::Disable { id: ID.into() }, t);
        assert_eq!(launches(&p.handle(Ev::Activate { id: ID.into() }, t)), 0);
        // Turn on twice.
        let mut p = Policy::new();
        waiting(&mut p);
        assert_eq!(launches(&p.handle(Ev::Enable { id: ID.into() }, t)), 1);
        assert_eq!(launches(&p.handle(Ev::Enable { id: ID.into() }, t)), 0);
        let h: Vec<String> = p.history(ID).into_iter().map(|(_, l)| l).collect();
        assert!(
            h.iter()
                .any(|l| l == "start after the OK it waited for (turned on)"),
            "{h:?}"
        );
        // A Turn on and an open together.
        let mut p = Policy::new();
        waiting(&mut p);
        let mut n = launches(&p.handle(Ev::Enable { id: ID.into() }, t));
        n += launches(&p.handle(Ev::Activate { id: ID.into() }, t));
        assert_eq!(n, 1);
        // Another refusal after the missing OK ends the wait.
        let mut p = Policy::new();
        waiting(&mut p);
        p.handle(
            Ev::NotInstalled {
                id: ID.into(),
                path: "C:/gone/app.exe".into(),
            },
            t,
        );
        assert_eq!(launches(&p.handle(Ev::Activate { id: ID.into() }, t)), 0);
        let mut p = Policy::new();
        waiting(&mut p);
        p.handle(
            Ev::VersionMismatch {
                id: ID.into(),
                said: Some("9.9.9".into()),
                registered: "1.0.0".into(),
            },
            t,
        );
        assert_eq!(launches(&p.handle(Ev::Enable { id: ID.into() }, t)), 0);
    }

    /// What does not change: an on-demand module whose start never waited for the OK is not
    /// launched by Turn on (it starts when it is needed); one that failed for another reason
    /// is not started again by an open; safe mode holds every start.
    #[test]
    fn only_a_start_that_waited_for_the_ok_goes_ahead_after_it() {
        let t = Instant::now();
        let launches = |cmds: &[Cmd]| count(cmds, |c| matches!(c, Cmd::Launch { .. }));
        // Off, turned on: idle until needed.
        let mut p = Policy::new();
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Art".into(),
                enabled: false,
                at_enable: false,
                previous: None,
            },
            t,
        );
        assert_eq!(launches(&p.handle(Ev::Enable { id: ID.into() }, t)), 0);
        assert_eq!(p.state(ID), Some(State::Idle));
        // A launch failure that is not the missing OK: an open starts nothing.
        let mut p = Policy::new();
        known_slot(&mut p, ID, false, t);
        p.handle(Ev::Activate { id: ID.into() }, t);
        p.handle(
            Ev::LaunchFailed {
                id: ID.into(),
                reason: words::DIDNT_START.into(),
            },
            t,
        );
        assert_eq!(launches(&p.handle(Ev::Activate { id: ID.into() }, t)), 0);
        assert_eq!(launches(&p.handle(Ev::Enable { id: ID.into() }, t)), 0);
        // Safe mode: the Allow's Turn on and an open start nothing.
        let mut p = Policy::new();
        known_slot(&mut p, ID, false, t);
        p.handle(Ev::Activate { id: ID.into() }, t);
        p.handle(Ev::NeedsOk { id: ID.into() }, t);
        p.safe_mode = true;
        assert_eq!(launches(&p.handle(Ev::Enable { id: ID.into() }, t)), 0);
        assert_eq!(launches(&p.handle(Ev::Activate { id: ID.into() }, t)), 0);
    }

    /// A missing OK raises no stopped or crash toast, and an Enable for one module never
    /// launches another module that also waits for its OK.
    #[test]
    fn a_missing_ok_raises_no_toast_and_one_enable_never_starts_another_module() {
        let t = Instant::now();
        let mut p = Policy::new();
        known_slot(&mut p, "a", true, t);
        known_slot(&mut p, "b", true, t);
        let cmds = p.handle(Ev::NeedsOk { id: "b".into() }, t);
        assert_eq!(
            count(&cmds, |c| matches!(c, Cmd::Notify { .. })),
            0,
            "{cmds:?}"
        );
        p.handle(Ev::NeedsOk { id: "a".into() }, t);
        let cmds = p.handle(Ev::Enable { id: "a".into() }, t);
        let launched: Vec<&Cmd> = cmds
            .iter()
            .filter(|c| matches!(c, Cmd::Launch { .. }))
            .collect();
        assert_eq!(launched.len(), 1, "{cmds:?}");
        assert!(format!("{:?}", launched[0]).contains("\"a\""));
        assert_eq!(p.state("b"), Some(State::InstallFailed));
    }

    /// An adopted module whose program is gone, or that says another version than its
    /// registration: install-failed with the one sentence as its reason and `failed` saying
    /// which.
    #[test]
    fn adopted_failures_carry_their_one_sentence() {
        let t = Instant::now();
        let mut p = Policy::new();
        running(&mut p, t, None);
        let cmds = p.handle(
            Ev::NotInstalled {
                id: ID.into(),
                path: "C:/Apps/Art/art.exe".into(),
            },
            t,
        );
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        assert_eq!(fact(&cmds, "failed"), Some(&json!("missing")));
        assert_eq!(
            fact(&cmds, "reason"),
            Some(&json!(
                "Art isn't installed on this PC \u{2014} it was registered from C:/Apps/Art/art.exe"
            ))
        );
        let mut p = Policy::new();
        running(&mut p, t, None);
        let mut cmds = p.handle(Ev::Refused { id: ID.into() }, t);
        cmds.extend(p.handle(
            Ev::VersionMismatch {
                id: ID.into(),
                said: Some("0.5.0".into()),
                registered: "0.4.0".into(),
            },
            t,
        ));
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        let last = |k: &str| {
            cmds.iter().rev().find_map(|c| match c {
                Cmd::Publish { key, value } if key == &format!("module.{ID}.{k}") => Some(value),
                _ => None,
            })
        };
        assert_eq!(last("failed"), Some(&json!("version")));
        assert_eq!(
            last("reason"),
            Some(&json!(
                "Art is version 0.5.0 but was registered as 0.4.0 \u{2014} register it again"
            ))
        );
    }

    /// Check for updates: checking, then nothing newer or couldn't check; a fixed version
    /// clears it and the module starts.
    #[test]
    fn check_for_updates_then_a_fixed_version_starts() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, None);
        p.handle(revoked(None), t);
        let cmds = p.handle(Ev::Check { id: ID.into() }, t);
        assert_eq!(fact(&cmds, "check"), Some(&json!("checking")));
        assert!(cmds.contains(&Cmd::CheckUpdates { id: ID.into() }));
        let cmds = p.handle(
            Ev::Checked {
                id: ID.into(),
                reached: true,
            },
            t,
        );
        assert_eq!(fact(&cmds, "check"), Some(&json!("none")));
        let cmds = p.handle(
            Ev::Checked {
                id: ID.into(),
                reached: false,
            },
            t,
        );
        assert_eq!(fact(&cmds, "check"), Some(&json!("failed")));
        let cmds = p.handle(Ev::Cleared { id: ID.into() }, t);
        assert_eq!(fact(&cmds, "check"), Some(&Value::Null));
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 1);
        assert_eq!(p.state(ID), Some(State::Starting));
        // Not withdrawn: a check does nothing.
        assert!(p.handle(Ev::Check { id: ID.into() }, t).is_empty());
    }

    /// Go back: only with a kept version that isn't withdrawn; a rollback, then a start.
    #[test]
    fn go_back_rolls_back_and_starts() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, Some("0.4.2"));
        p.handle(revoked(None), t);
        let cmds = p.handle(Ev::GoBack { id: ID.into() }, t);
        assert!(cmds.is_empty(), "no Go back without a version: {cmds:?}");
        p.handle(revoked(Some("0.4.2")), t);
        let mut cmds = p.handle(Ev::GoBack { id: ID.into() }, t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
        let ok = Ev::RolledBack {
            id: ID.into(),
            ok: true,
        };
        cmds.extend(p.handle(ok, t));
        let order: Vec<&Cmd> = cmds
            .iter()
            .filter(|c| matches!(c, Cmd::RollBack { .. } | Cmd::Launch { .. }))
            .collect();
        assert_eq!(
            order,
            [
                &Cmd::RollBack { id: ID.into() },
                &Cmd::Launch { id: ID.into() }
            ]
        );
        assert_eq!(p.withdrawn(ID), None);
        assert!(p
            .history(ID)
            .iter()
            .any(|(_, l)| l == "stopped: its publisher withdrew 0.5.0 (catalog revocation)"));
    }

    /// A refused Go back: no start, the card stays, Go back goes and the version is named.
    #[test]
    fn a_refused_go_back_starts_nothing() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, Some("0.4.2"));
        p.handle(revoked(Some("0.4.2")), t);
        p.handle(Ev::GoBack { id: ID.into() }, t);
        let kept = Ev::Kept {
            id: ID.into(),
            kept: Some(Kept::Unlisted("0.4.2".into())),
        };
        p.handle(kept, t);
        let no = Ev::RolledBack {
            id: ID.into(),
            ok: false,
        };
        let cmds = p.handle(no, t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
        assert_eq!(fact(&cmds, "previous"), Some(&Value::Null));
        assert_eq!(fact(&cmds, "unlisted"), Some(&json!("0.4.2")));
        assert_eq!(p.state(ID), Some(State::Revoked));
        let cmds = p.handle(Ev::GoBack { id: ID.into() }, t);
        assert!(cmds.is_empty(), "no Go back once unlisted: {cmds:?}");
    }

    /// A refused automatic rollback: no "Went back", no start, and the stopped card without
    /// Go back, naming the version.
    #[test]
    fn a_refused_automatic_rollback_says_nothing() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, None);
        let updated = Ev::Updated {
            id: ID.into(),
            version: "0.5.0".into(),
            previous: "0.4.2".into(),
        };
        p.handle(updated, t);
        let mut cmds = Vec::new();
        for _ in 0..CRASH_LIMIT {
            p.crash(ID, t, &mut cmds);
        }
        let said =
            |c: &Cmd| matches!(c, Cmd::Notify { title, .. } if title.starts_with("Went back"));
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::RollBack { .. })), 1);
        assert_eq!(count(&cmds, said), 0);
        let kept = Ev::Kept {
            id: ID.into(),
            kept: Some(Kept::Unlisted("0.4.2".into())),
        };
        p.handle(kept, t);
        let no = Ev::RolledBack {
            id: ID.into(),
            ok: false,
        };
        let cmds = p.handle(no, t);
        assert_eq!(count(&cmds, said), 0);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
        assert_eq!(p.state(ID), Some(State::CrashStopped));
        assert_eq!(fact(&cmds, "previous"), Some(&Value::Null));
        assert_eq!(fact(&cmds, "unlisted"), Some(&json!("0.4.2")));
        assert_ne!(fact(&cmds, "recovery"), Some(&json!("go-back")));
    }

    /// A refusal because the source's list isn't loaded: nothing starts, its own fact, and Go
    /// back returns once the version checks out.
    #[test]
    fn an_unchecked_kept_version_comes_back_when_it_checks_out() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, Some("0.4.2"));
        p.handle(revoked(Some("0.4.2")), t);
        p.handle(Ev::GoBack { id: ID.into() }, t);
        let kept = |kept| Ev::Kept {
            id: ID.into(),
            kept: Some(kept),
        };
        p.handle(kept(Kept::Unchecked("0.4.2".into())), t);
        let no = Ev::RolledBack {
            id: ID.into(),
            ok: false,
        };
        let cmds = p.handle(no, t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
        assert_eq!(fact(&cmds, "previous"), Some(&Value::Null));
        assert_eq!(fact(&cmds, "unlisted"), Some(&Value::Null));
        assert_eq!(fact(&cmds, "unchecked"), Some(&json!("0.4.2")));
        let cmds = p.handle(kept(Kept::Usable("0.4.2".into())), t);
        assert_eq!(fact(&cmds, "previous"), Some(&json!("0.4.2")));
        assert_eq!(fact(&cmds, "unchecked"), Some(&Value::Null));
    }

    /// A refused automatic rollback shows the last step with the line, then Go back once the
    /// version checks out.
    #[test]
    fn an_unchecked_automatic_rollback_ends_at_the_last_step() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, None);
        let updated = Ev::Updated {
            id: ID.into(),
            version: "0.5.0".into(),
            previous: "0.4.2".into(),
        };
        p.handle(updated, t);
        let mut cmds = Vec::new();
        for _ in 0..CRASH_LIMIT {
            p.crash(ID, t, &mut cmds);
        }
        let kept = |kept| Ev::Kept {
            id: ID.into(),
            kept: Some(kept),
        };
        p.handle(kept(Kept::Unchecked("0.4.2".into())), t);
        let no = Ev::RolledBack {
            id: ID.into(),
            ok: false,
        };
        let cmds = p.handle(no, t);
        assert_eq!(p.state(ID), Some(State::CrashStopped));
        assert_eq!(fact(&cmds, "recovery"), Some(&json!("last")));
        assert_eq!(fact(&cmds, "unchecked"), Some(&json!("0.4.2")));
        let cmds = p.handle(kept(Kept::Usable("0.4.2".into())), t);
        assert_eq!(fact(&cmds, "recovery"), Some(&json!("go-back")));
        assert_eq!(fact(&cmds, "previous"), Some(&json!("0.4.2")));
        assert_eq!(fact(&cmds, "unchecked"), Some(&Value::Null));
    }

    /// A first crash stop has no Go back to wait for: no line about one.
    #[test]
    fn an_early_stop_says_nothing_of_an_unchecked_version() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, Some("0.4.2"));
        let mut cmds = Vec::new();
        for _ in 0..CRASH_LIMIT {
            p.crash(ID, t, &mut cmds);
        }
        let kept = Ev::Kept {
            id: ID.into(),
            kept: Some(Kept::Unchecked("0.4.2".into())),
        };
        let cmds = p.handle(kept, t);
        assert_eq!(fact(&cmds, "recovery"), Some(&json!("start-again")));
        assert_eq!(fact(&cmds, "unchecked"), Some(&Value::Null));
    }

    /// The search's Go back refused with no card up: the app says why, with its next step.
    #[test]
    fn a_refused_search_go_back_says_why_and_what_to_press() {
        let cases = [
            (
                Kept::Unlisted("0.4.2".into()),
                words::cant_go_back_try("0.4.2"),
            ),
            (
                Kept::Unchecked("0.4.2".into()),
                words::cant_check_back_try("0.4.2"),
            ),
        ];
        for (kept, said) in cases {
            let mut p = Policy::new();
            let t = Instant::now();
            let known = Ev::Known {
                id: ID.into(),
                name: "Art".into(),
                enabled: true,
                at_enable: true,
                previous: Some("0.4.2".into()),
            };
            p.handle(known, t);
            let kept = Ev::Kept {
                id: ID.into(),
                kept: Some(kept),
            };
            p.handle(kept, t);
            let no = Ev::RolledBack {
                id: ID.into(),
                ok: false,
            };
            let cmds = p.handle(no, t);
            assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
            assert_eq!(p.state(ID), Some(State::InstallFailed));
            assert_eq!(fact(&cmds, "reason"), Some(&json!(said)));
            assert_eq!(fact(&cmds, "failed"), Some(&json!("launch")));
        }
    }

    /// A restart that was waiting is called off, and the crash bar's fact goes.
    #[test]
    fn a_waiting_restart_is_called_off() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, None);
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 1,
            },
            t,
        );
        assert_eq!(p.state(ID), Some(State::Restarting));
        let cmds = p.handle(revoked(None), t);
        assert_eq!(fact(&cmds, "restart"), Some(&Value::Null));
        assert_eq!(p.next_deadline(), None);
        assert!(p.tick(t + Duration::from_secs(120)).is_empty());
        assert_eq!(p.state(ID), Some(State::Revoked));
    }

    /// A turn-off while a crash restart waits: off, its countdown goes, and no timer is left
    /// to start it.
    #[test]
    fn turning_off_a_waiting_restart_starts_nothing_later() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, None);
        let exit = Ev::Exited {
            id: ID.into(),
            instance: 1,
            code: 1,
        };
        let cmds = p.handle(exit, t);
        assert_eq!(p.state(ID), Some(State::Restarting));
        assert!(fact(&cmds, "restart").is_some_and(|v| !v.is_null()));
        assert!(p.next_deadline().is_some());
        let cmds = p.handle(Ev::Disable { id: ID.into() }, t);
        assert_eq!(p.state(ID), Some(State::Off));
        assert_eq!(fact(&cmds, "restart"), Some(&Value::Null));
        assert_eq!(p.next_deadline(), None);
        assert!(p.tick(t + Duration::from_secs(120)).is_empty());
        assert_eq!(p.state(ID), Some(State::Off));
    }

    /// A start by hand ends a crash restart's countdown, so a planned restart after it isn't
    /// read as one after a crash.
    #[test]
    fn a_start_ends_a_crash_restarts_countdown() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, None);
        let exit = Ev::Exited {
            id: ID.into(),
            instance: 1,
            code: 1,
        };
        let cmds = p.handle(exit, t);
        assert!(fact(&cmds, "restart").is_some_and(|v| !v.is_null()));
        let cmds = p.handle(Ev::StartAgain { id: ID.into() }, t);
        assert!(cmds.iter().any(|c| matches!(c, Cmd::Launch { .. })));
        assert_eq!(fact(&cmds, "restart"), Some(&Value::Null));
    }

    /// A turn-off of an app that reads Waiting turns off that app alone: what needs it goes on
    /// reading Waiting, and what it needs is left as it is.
    #[test]
    fn turning_off_a_waiting_app_leaves_the_others_as_they_are() {
        let mut p = Policy::new();
        let t = Instant::now();
        // "c" needs "b", which needs "a".
        for (n, id) in ["a", "b", "c"].into_iter().enumerate() {
            let known = Ev::Known {
                id: id.into(),
                name: id.to_uppercase(),
                enabled: true,
                at_enable: true,
                previous: None,
            };
            p.handle(known, t);
            let started = Ev::Started {
                id: id.into(),
                instance: n as u64 + 1,
            };
            p.handle(started, t);
            p.handle(Ev::Ready { id: id.into() }, t);
        }
        for (id, on) in [("b", "a"), ("c", "b")] {
            let on = BTreeSet::from([on.to_string()]);
            p.handle(Ev::Depends { id: id.into(), on }, t);
        }
        let exit = Ev::Exited {
            id: "a".into(),
            instance: 1,
            code: 1,
        };
        p.handle(exit, t);
        assert_eq!(p.state("b"), Some(State::Waiting));
        assert_eq!(p.state("c"), Some(State::Waiting));
        let cmds = p.handle(Ev::Disable { id: "b".into() }, t);
        assert_eq!(p.state("b"), Some(State::Off));
        assert_eq!(p.state("c"), Some(State::Waiting));
        assert_eq!(p.state("a"), Some(State::Restarting));
        let ends: Vec<&Cmd> = cmds
            .iter()
            .filter(|c| matches!(c, Cmd::Kill { .. } | Cmd::Launch { .. }))
            .collect();
        assert_eq!(ends, [&Cmd::Kill { id: "b".into() }]);
        // The restart that was due is the other app's alone.
        let cmds = p.tick(t + Duration::from_secs(120));
        assert!(!cmds.contains(&Cmd::Launch { id: "b".into() }), "{cmds:?}");
        assert_eq!(p.state("b"), Some(State::Off));
    }

    /// A module removed while its restart waited (#1054): forgotten, nothing starts later, and
    /// it isn't among the startable modules or its history.
    #[test]
    fn a_removed_module_is_forgotten() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, None);
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 1,
            },
            t,
        );
        assert_eq!(p.state(ID), Some(State::Restarting));
        assert!(p.forget(ID));
        assert_eq!(p.state(ID), None);
        assert!(p.known().is_empty() && p.history(ID).is_empty());
        assert_eq!(p.next_deadline(), None);
        assert!(p.tick(t + Duration::from_secs(120)).is_empty());
        assert!(!p.forget(ID), "forgotten twice");
    }
}

/// Planned exits (§7.7, #1143 P7).
mod planned_tests {
    use super::*;

    const ID: &str = "m.fox";

    fn start(p: &mut Policy, t: Instant, instance: u64) {
        if instance == 1 {
            p.handle(
                Ev::Known {
                    id: ID.into(),
                    name: "Foxglove".into(),
                    enabled: true,
                    at_enable: true,
                    previous: None,
                },
                t,
            );
        }
        p.handle(
            Ev::Started {
                id: ID.into(),
                instance,
            },
            t,
        );
        p.handle(Ev::Ready { id: ID.into() }, t);
    }

    fn exit(p: &mut Policy, t: Instant, instance: u64, code: i64) -> Vec<Cmd> {
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance,
                code,
            },
            t,
        )
    }

    fn launched(cmds: &[Cmd]) -> bool {
        cmds.iter().any(|c| matches!(c, Cmd::Launch { .. }))
    }

    #[test]
    fn the_code_is_the_documented_one() {
        assert_eq!(PLANNED_EXIT_CODE, 75);
    }

    #[test]
    fn a_planned_exit_restarts_without_counting() {
        let mut p = Policy::new();
        let t = Instant::now();
        start(&mut p, t, 1);
        let cmds = exit(&mut p, t, 1, 75);
        assert_eq!(p.state(ID), Some(State::Restarting));
        assert_eq!(p.crashes(ID, t), 0);
        assert!(!launched(&cmds));
        assert!(
            !cmds.iter().any(|c| matches!(c, Cmd::Notify { .. })),
            "no notification"
        );
        assert!(
            !cmds.iter().any(|c| matches!(c,
                Cmd::Publish { key, value } if key.ends_with(".restart") && !value.is_null())),
            "no crash bar fact"
        );
        assert_eq!(p.restart_at(ID), Some(t + PLANNED_DELAY));
        let later = t + PLANNED_DELAY;
        assert!(launched(&p.tick(later)));
    }

    #[test]
    fn planned_exits_do_not_use_the_crash_budget_or_backoff() {
        let mut p = Policy::new();
        let t = Instant::now();
        // Four crashes, with a planned exit between each pair: the fifth crash still stops it,
        // and the planned ones changed neither the count nor the backoff.
        for n in 1..=4u64 {
            start(&mut p, t, 2 * n - 1);
            exit(&mut p, t, 2 * n - 1, 1);
            assert_eq!(p.crashes(ID, t), n as usize);
            start(&mut p, t, 2 * n);
            exit(&mut p, t, 2 * n, 75);
            assert_eq!(p.crashes(ID, t), n as usize);
            assert_eq!(p.state(ID), Some(State::Restarting));
        }
        start(&mut p, t, 9);
        exit(&mut p, t, 9, 1);
        assert_eq!(p.state(ID), Some(State::CrashStopped));
    }

    #[test]
    fn a_crash_is_still_counted_and_five_still_stop() {
        let mut p = Policy::new();
        let t = Instant::now();
        for n in 1..=5u64 {
            start(&mut p, t, n);
            exit(&mut p, t, n, 74);
            assert_eq!(p.crashes(ID, t), n as usize, "74 is a crash");
        }
        assert_eq!(p.state(ID), Some(State::CrashStopped));
    }

    #[test]
    fn planned_exits_alone_never_stop_it_until_the_loop_cap() {
        let mut p = Policy::new();
        let t = Instant::now();
        for n in 1..=PLANNED_LIMIT as u64 {
            start(&mut p, t, n);
            exit(&mut p, t, n, 75);
            assert_eq!(p.state(ID), Some(State::Restarting));
            assert_eq!(p.crashes(ID, t), 0);
        }
        // A module that exits 75 in a loop is counted from the next exit on.
        start(&mut p, t, 7);
        exit(&mut p, t, 7, 75);
        assert_eq!(p.crashes(ID, t), 1);
        // Once the window has passed, planned exits are free again.
        let later = t + WINDOW + Duration::from_secs(1);
        start(&mut p, later, 8);
        exit(&mut p, later, 8, 75);
        assert_eq!(p.crashes(ID, later), 0);
    }

    fn helper(p: &mut Policy, t: Instant, instance: u64, running: bool) -> Vec<Cmd> {
        let id = ID.to_string();
        p.handle(
            if running {
                Ev::HelperRunning { id, instance }
            } else {
                Ev::HelperDone { id, instance }
            },
            t,
        )
    }

    #[test]
    fn a_live_installer_holds_the_restart_until_it_ends() {
        let mut p = Policy::new();
        let t = Instant::now();
        start(&mut p, t, 1);
        exit(&mut p, t, 1, 75);
        helper(&mut p, t, 1, true);
        // The usual 2 s pass and nothing starts.
        assert!(!launched(&p.tick(t + PLANNED_DELAY)));
        assert!(!launched(&p.tick(t + Duration::from_secs(30))));
        assert_eq!(p.state(ID), Some(State::Restarting));
        // The helper ends at 31 s: the restart follows after the usual short delay.
        let done = t + Duration::from_secs(31);
        helper(&mut p, done, 1, false);
        assert!(!launched(&p.tick(done)));
        assert!(launched(&p.tick(done + PLANNED_DELAY)));
        assert_eq!(p.crashes(ID, done), 0);
    }

    #[test]
    fn a_helper_that_never_ends_is_waited_for_at_most_the_cap() {
        let mut p = Policy::new();
        let t = Instant::now();
        start(&mut p, t, 1);
        exit(&mut p, t, 1, 75);
        helper(&mut p, t, 1, true);
        assert!(!launched(
            &p.tick(t + HELPER_WAIT_CAP - Duration::from_secs(1))
        ));
        assert!(launched(&p.tick(t + HELPER_WAIT_CAP)));
        assert_eq!(p.crashes(ID, t), 0);
        assert!(p
            .history(ID)
            .iter()
            .any(|(_, l)| l.contains("installer still running after 60 s")));
    }

    #[test]
    fn no_helper_restarts_after_the_usual_delay_and_stale_events_do_nothing() {
        let mut p = Policy::new();
        let t = Instant::now();
        start(&mut p, t, 1);
        exit(&mut p, t, 1, 75);
        // Another instance's events change nothing.
        helper(&mut p, t, 7, true);
        assert_eq!(p.restart_at(ID), Some(t + PLANNED_DELAY));
        assert!(launched(&p.tick(t + PLANNED_DELAY)));
        // After the restart a late "done" for the old instance does not touch the new one.
        helper(&mut p, t + PLANNED_DELAY, 1, false);
        assert_eq!(p.restart_at(ID), None);
    }

    #[test]
    fn a_crash_is_never_held_and_stays_counted() {
        let mut p = Policy::new();
        let t = Instant::now();
        start(&mut p, t, 1);
        exit(&mut p, t, 1, 1);
        // A helper event after a crash (it can't come from the driver) is ignored too.
        helper(&mut p, t, 1, true);
        assert_eq!(p.crashes(ID, t), 1);
        assert_eq!(p.restart_at(ID), Some(t + backoff(1)));
    }

    #[test]
    fn a_stop_during_the_hold_cancels_the_restart() {
        let mut p = Policy::new();
        let t = Instant::now();
        start(&mut p, t, 1);
        exit(&mut p, t, 1, 75);
        helper(&mut p, t, 1, true);
        p.handle(Ev::Disable { id: ID.into() }, t);
        helper(&mut p, t, 1, false);
        assert!(!launched(&p.tick(t + HELPER_WAIT_CAP)));
    }

    #[test]
    fn a_planned_exit_of_a_stopped_instance_does_nothing() {
        let mut p = Policy::new();
        let t = Instant::now();
        start(&mut p, t, 1);
        // An exit of an older instance (not the one launched now) is ignored.
        let cmds = exit(&mut p, t, 99, 75);
        assert!(cmds.is_empty());
        assert_eq!(p.state(ID), Some(State::Running));
    }
}

mod rebuild_tests {
    use super::*;

    const ID: &str = "m.fox";

    fn running(p: &mut Policy, t: Instant) {
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Foxglove".into(),
                enabled: true,
                at_enable: true,
                previous: None,
            },
            t,
        );
        p.handle(
            Ev::Started {
                id: ID.into(),
                instance: 1,
            },
            t,
        );
        p.handle(Ev::Ready { id: ID.into() }, t);
    }

    fn rebuilt(p: &mut Policy, t: Instant) -> Vec<Cmd> {
        p.handle(Ev::Rebuilt { id: ID.into() }, t)
    }

    fn launches(c: &[Cmd]) -> usize {
        c.iter().filter(|c| matches!(c, Cmd::Launch { .. })).count()
    }

    #[test]
    fn a_running_app_is_asked_to_exit_and_the_exit_starts_the_new_build() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let c = rebuilt(&mut p, t);
        assert!(c.contains(&Cmd::Exit { id: ID.into() }));
        assert_eq!(launches(&c), 0, "it starts when the old one is gone");
        assert_eq!(p.state(ID), Some(State::Restarting));
        let c = p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 0,
            },
            t,
        );
        assert_eq!(launches(&c), 1);
        assert_eq!(p.crashes(ID, t), 0, "no crash counted");
    }

    #[test]
    fn an_exit_that_does_not_come_ends_through_the_job_not_as_a_crash() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        rebuilt(&mut p, t);
        let c = p.tick(t + EXIT_AFTER_PIPE);
        let (id, instance) = (ID.to_string(), 1);
        assert!(c.contains(&Cmd::KillInstance { id, instance }));
        assert_eq!(p.crashes(ID, t), 0);
    }

    fn by_hand(p: &mut Policy, t: Instant) -> Vec<Cmd> {
        p.handle(Ev::RestartByHand { id: ID.into() }, t)
    }

    fn named_fact(c: &[Cmd], name: &str) -> Option<Value> {
        c.iter().rev().find_map(|c| match c {
            Cmd::Publish { key, value } if key == &format!("module.{ID}.{name}") => {
                Some(value.clone())
            }
            _ => None,
        })
    }

    #[test]
    fn a_restart_press_exits_then_launches_and_counts_nothing() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let c = by_hand(&mut p, t);
        assert!(c.contains(&Cmd::Exit { id: ID.into() }), "{c:?}");
        assert_eq!(launches(&c), 0, "it starts when the old one is gone");
        assert_eq!(p.state(ID), Some(State::Restarting));
        assert!(by_hand(&mut p, t).is_empty(), "a second press does nothing");
        let c = p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 1,
            },
            t,
        );
        assert_eq!(launches(&c), 1);
        assert_eq!(p.crashes(ID, t), 0, "no crash counted");
        assert_eq!(named_fact(&c, "hand_restarted"), None, "not before it runs");
        p.handle(
            Ev::Started {
                id: ID.into(),
                instance: 2,
            },
            t,
        );
        let c = p.handle(Ev::Ready { id: ID.into() }, t);
        assert_eq!(named_fact(&c, "hand_restarted"), Some(json!(true)));
        assert_eq!(named_fact(&c, "rebuilt"), None);
        // The next other state takes the line away.
        let c = p.handle(Ev::Disable { id: ID.into() }, t);
        assert_eq!(named_fact(&c, "hand_restarted"), Some(Value::Null));
    }

    #[test]
    fn a_restart_press_is_held_unless_the_app_just_runs() {
        let t = Instant::now();
        // Nothing known, off, waiting after a crash, and a rebuild's restart under way.
        let mut p = Policy::new();
        assert!(by_hand(&mut p, t).is_empty());
        running(&mut p, t);
        p.handle(Ev::Disable { id: ID.into() }, t);
        assert!(by_hand(&mut p, t).is_empty(), "off");
        let mut p = Policy::new();
        running(&mut p, t);
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 1,
            },
            t,
        );
        assert!(by_hand(&mut p, t).is_empty(), "waiting after a crash");
        let mut p = Policy::new();
        running(&mut p, t);
        rebuilt(&mut p, t);
        assert!(by_hand(&mut p, t).is_empty(), "a swap is under way");
        // An update under way holds it too.
        let mut p = Policy::new();
        running(&mut p, t);
        p.slots.get_mut(ID).unwrap().applying = true;
        assert!(by_hand(&mut p, t).is_empty(), "a change is being applied");
        assert_eq!(p.state(ID), Some(State::Running));
    }

    #[test]
    fn a_refused_restart_shows_its_line_only_while_the_app_runs() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let refused = |p: &mut Policy, line: Option<&str>| {
            p.handle(
                Ev::RestartRefused {
                    id: ID.into(),
                    line: line.map(String::from),
                },
                t,
            )
        };
        assert!(refused(&mut p, None).is_empty());
        let c = refused(&mut p, Some("no"));
        assert_eq!(named_fact(&c, "restart_refused"), Some(json!("no")));
        assert_eq!(c.len(), 1, "nothing is stopped or started: {c:?}");
        assert_eq!(p.state(ID), Some(State::Running));
        let c = refused(&mut p, None);
        assert_eq!(named_fact(&c, "restart_refused"), Some(Value::Null));
        refused(&mut p, Some("no"));
        let c = by_hand(&mut p, t);
        assert_eq!(named_fact(&c, "restart_refused"), Some(Value::Null));
        assert!(refused(&mut p, Some("late")).is_empty(), "not running");
    }

    #[test]
    fn two_builds_in_a_row_make_one_restart() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        rebuilt(&mut p, t);
        let c = rebuilt(&mut p, t);
        assert!(c.is_empty(), "the stop is already under way: {c:?}");
    }

    #[test]
    fn a_stopped_app_starts_with_a_fresh_count_and_a_crash_wait_is_cut_short() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let mut inst = 1;
        for n in 0..CRASH_LIMIT {
            let at = t + Duration::from_secs(n as u64);
            p.handle(
                Ev::Exited {
                    id: ID.into(),
                    instance: inst,
                    code: 1,
                },
                at,
            );
            if n + 1 < CRASH_LIMIT {
                // A rebuild during the wait: the new build starts now.
                assert_eq!(p.state(ID), Some(State::Restarting));
                assert!(p.restart_at(ID).is_some());
                inst += 1;
                p.handle(
                    Ev::Started {
                        id: ID.into(),
                        instance: inst,
                    },
                    at,
                );
            }
        }
        assert_eq!(p.state(ID), Some(State::CrashStopped));
        let c = rebuilt(&mut p, t + Duration::from_secs(9));
        assert_eq!(launches(&c), 1, "the new build is the fix");
        assert_eq!(p.crashes(ID, t + Duration::from_secs(9)), 0);
    }

    #[test]
    fn a_crash_wait_gives_way_to_the_new_build_without_clearing_the_count() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 1,
            },
            t,
        );
        assert_eq!(p.restart_at(ID), Some(t + backoff(1)));
        rebuilt(&mut p, t);
        assert_eq!(p.restart_at(ID), Some(t));
        assert_eq!(p.crashes(ID, t), 1, "still counted");
        assert_eq!(launches(&p.tick(t)), 1);
    }

    #[test]
    fn off_idle_and_safe_mode_do_nothing() {
        let t = Instant::now();
        // Off.
        let mut p = Policy::new();
        running(&mut p, t);
        p.handle(Ev::Disable { id: ID.into() }, t);
        assert!(rebuilt(&mut p, t).is_empty());
        // Idle (stopped by its own clean exit).
        let mut p = Policy::new();
        running(&mut p, t);
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 0,
            },
            t,
        );
        assert_eq!(p.state(ID), Some(State::Idle));
        assert!(rebuilt(&mut p, t).is_empty());
        // Safe mode.
        let mut p = Policy::new();
        running(&mut p, t);
        p.safe_mode = true;
        assert!(rebuilt(&mut p, t).is_empty());
        // Unknown id.
        assert!(Policy::new()
            .handle(Ev::Rebuilt { id: "x".into() }, t)
            .is_empty());
    }

    #[test]
    fn the_flapping_cap_holds_the_twenty_first_restart_in_ten_minutes() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        for n in 0..REBUILD_LIMIT {
            let inst = n as u64 + 1;
            let at = t + Duration::from_secs(n as u64 * 5);
            let c = rebuilt(&mut p, at);
            assert!(c.contains(&Cmd::Exit { id: ID.into() }), "restart {n}");
            p.handle(
                Ev::Exited {
                    id: ID.into(),
                    instance: inst,
                    code: 0,
                },
                at,
            );
            p.handle(
                Ev::Started {
                    id: ID.into(),
                    instance: inst + 1,
                },
                at,
            );
            p.handle(Ev::Ready { id: ID.into() }, at);
        }
        let at = t + Duration::from_secs(REBUILD_LIMIT as u64 * 5);
        assert!(rebuilt(&mut p, at).is_empty(), "held");
        assert_eq!(p.state(ID), Some(State::Running), "still running as it was");
        assert!(p
            .history(ID)
            .iter()
            .any(|(_, l)| l.contains("rebuild restart held")));
        // Ten minutes after the first, the window has room again.
        let later = t + WINDOW + Duration::from_secs(1);
        assert!(rebuilt(&mut p, later)
            .iter()
            .any(|c| matches!(c, Cmd::Exit { .. })));
    }

    fn rebuilt_fact(c: &[Cmd]) -> Option<Value> {
        c.iter().rev().find_map(|c| match c {
            Cmd::Publish { key, value } if key == &format!("module.{ID}.rebuilt") => {
                Some(value.clone())
            }
            _ => None,
        })
    }

    #[test]
    fn the_cap_note_is_written_once_per_full_window() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        for n in 0..REBUILD_LIMIT {
            let at = t + Duration::from_secs(n as u64 * 5);
            rebuilt(&mut p, at);
            let inst = n as u64 + 1;
            p.handle(
                Ev::Exited {
                    id: ID.into(),
                    instance: inst,
                    code: 0,
                },
                at,
            );
            p.handle(
                Ev::Started {
                    id: ID.into(),
                    instance: inst + 1,
                },
                at,
            );
            p.handle(Ev::Ready { id: ID.into() }, at);
        }
        let at = t + Duration::from_secs(REBUILD_LIMIT as u64 * 5);
        for k in 0..5 {
            rebuilt(&mut p, at + Duration::from_secs(k));
        }
        let held = p
            .history(ID)
            .iter()
            .filter(|(_, l)| l.contains("rebuild restart held"))
            .count();
        assert_eq!(held, 1);
    }

    #[test]
    fn a_wait_for_an_installer_helper_is_not_cut_short_by_a_build() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: i64::from(PLANNED_EXIT_CODE),
            },
            t,
        );
        p.handle(
            Ev::HelperRunning {
                id: ID.into(),
                instance: 1,
            },
            t,
        );
        let before = p.restart_at(ID);
        assert!(rebuilt(&mut p, t).is_empty());
        assert_eq!(p.restart_at(ID), before, "the hold stays");
    }

    #[test]
    fn the_rebuilt_line_shows_from_running_until_the_next_state_change() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let c = rebuilt(&mut p, t);
        assert_eq!(rebuilt_fact(&c), None, "not while it restarts");
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 0,
            },
            t,
        );
        p.handle(
            Ev::Started {
                id: ID.into(),
                instance: 2,
            },
            t,
        );
        let c = p.handle(Ev::Ready { id: ID.into() }, t);
        assert_eq!(rebuilt_fact(&c), Some(json!(true)));
        // The next crash clears it.
        let c = p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 2,
                code: 1,
            },
            t,
        );
        assert_eq!(rebuilt_fact(&c), Some(Value::Null));
    }

    // #1451: a turn-off that changes how the app is contained restarts what runs.

    fn reapply(p: &mut Policy, t: Instant) -> Vec<Cmd> {
        p.handle(
            Ev::Reapply {
                id: ID.into(),
                instance: None,
            },
            t,
        )
    }

    fn started(p: &mut Policy, t: Instant, instance: u64) -> Vec<Cmd> {
        p.handle(
            Ev::Started {
                id: ID.into(),
                instance,
            },
            t,
        )
    }

    fn fact(c: &[Cmd], name: &str) -> Option<Value> {
        c.iter().rev().find_map(|c| match c {
            Cmd::Publish { key, value } if key == &format!("module.{ID}.{name}") => {
                Some(value.clone())
            }
            _ => None,
        })
    }

    fn applied(c: &[Cmd]) -> Vec<Applied> {
        c.iter()
            .filter_map(|c| match c {
                Cmd::Applied { how, .. } => Some(*how),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_turn_off_ends_the_running_app_at_once_and_its_end_starts_it_again() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let c = reapply(&mut p, t);
        assert!(c.contains(&Cmd::Kill { id: ID.into() }), "{c:?}");
        assert!(
            !c.iter().any(|c| matches!(c, Cmd::Exit { .. })),
            "it is not asked first: until it has ended it runs as it was allowed before"
        );
        assert_eq!(launches(&c), 0, "it starts when the old one is gone");
        assert_eq!(p.state(ID), Some(State::Restarting));
        assert!(applied(&c).is_empty(), "the answer waits for the outcome");
        // Its end is no crash, whatever its exit code.
        let c = exited(&mut p, t, 1, 1);
        assert_eq!(launches(&c), 1);
        assert_eq!(p.crashes(ID, t), 0);
        assert!(applied(&c).is_empty());
        let c = started(&mut p, t, 2);
        assert_eq!(applied(&c), [Applied::Restarted]);
    }

    /// Checklist 1: the line appears only after Running and goes at the next state change.
    #[test]
    fn the_restarted_line_shows_from_running_until_the_next_state_change() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let mut before = reapply(&mut p, t);
        before.extend(exited(&mut p, t, 1, 1));
        before.extend(started(&mut p, t, 2));
        assert_eq!(fact(&before, "restarted"), None, "not before it runs");
        let c = p.handle(Ev::Ready { id: ID.into() }, t);
        assert_eq!(p.state(ID), Some(State::Running));
        assert_eq!(fact(&c, "restarted"), Some(json!(true)));
        // The next state other than Running clears it, and a later start does not bring it back.
        let c = exited(&mut p, t, 2, 1);
        assert_eq!(fact(&c, "restarted"), Some(Value::Null));
        started(&mut p, t, 3);
        let c = p.handle(Ev::Ready { id: ID.into() }, t);
        assert_eq!(fact(&c, "restarted"), None);
    }

    /// Checklist 6: a rebuild line and a restart line never show together; the later cause is
    /// the one the row names.
    #[test]
    fn a_rebuild_line_and_a_restart_line_never_show_together() {
        // A turn-off while the app restarts for a new build: the row names the turn-off.
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        rebuilt(&mut p, t);
        reapply(&mut p, t);
        exited(&mut p, t, 1, 1);
        started(&mut p, t, 2);
        let c = p.handle(Ev::Ready { id: ID.into() }, t);
        assert_eq!(fact(&c, "restarted"), Some(json!(true)));
        assert_eq!(fact(&c, "rebuilt"), None);

        // A new build while the restarted line shows: the line goes before the rebuilt one
        // can show, and only the rebuilt one comes back.
        let later = t + Duration::from_secs(1);
        let mut c = rebuilt(&mut p, later);
        assert_eq!(fact(&c, "restarted"), Some(Value::Null));
        c.extend(exited(&mut p, later, 2, 0));
        c.extend(started(&mut p, later, 3));
        c.extend(p.handle(Ev::Ready { id: ID.into() }, later));
        assert_eq!(fact(&c, "rebuilt"), Some(json!(true)));
        assert_eq!(fact(&c, "restarted"), Some(Value::Null));

        // A new build right after the restart to apply started, before it is ready.
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        reapply(&mut p, t);
        exited(&mut p, t, 1, 1);
        started(&mut p, t, 2);
        let mut c = rebuilt(&mut p, t);
        c.extend(exited(&mut p, t, 2, 0));
        c.extend(started(&mut p, t, 3));
        c.extend(p.handle(Ev::Ready { id: ID.into() }, t));
        assert_eq!(fact(&c, "rebuilt"), Some(json!(true)));
        assert_eq!(fact(&c, "restarted"), None);
    }

    /// An app that can't be started again is stopped, and its row says why (checklist 3's
    /// facts: install-failed with `failed` = "apply").
    #[test]
    fn an_app_that_cant_restart_to_apply_is_stopped_and_says_so() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        reapply(&mut p, t);
        exited(&mut p, t, 1, 1);
        let c = p.handle(
            Ev::LaunchFailed {
                id: ID.into(),
                reason: words::DIDNT_START.into(),
            },
            t,
        );
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        assert_eq!(fact(&c, "failed"), Some(json!("apply")));
        assert_eq!(
            fact(&c, "reason"),
            Some(json!(words::COULDNT_RESTART_TO_APPLY))
        );
        assert_eq!(applied(&c), [Applied::Stopped]);
        assert_eq!(fact(&c, "restarted"), None);
        // Start again starts it; no restarted line then, and a later failure reads as any other.
        let c = p.handle(Ev::StartAgain { id: ID.into() }, t);
        assert_eq!(launches(&c), 1);
        let c = p.handle(
            Ev::LaunchFailed {
                id: ID.into(),
                reason: words::DIDNT_START.into(),
            },
            t,
        );
        assert_eq!(fact(&c, "failed"), Some(json!("launch")));
        assert!(applied(&c).is_empty());
    }

    #[test]
    fn a_restart_to_apply_that_may_not_start_ends_stopped() {
        // Turned off by the user while it restarts.
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        reapply(&mut p, t);
        let c = p.handle(Ev::Disable { id: ID.into() }, t);
        assert_eq!(applied(&c), [Applied::Stopped]);
        assert_eq!(p.state(ID), Some(State::Off));
        assert_eq!(launches(&exited(&mut p, t, 1, 1)), 0);

        // The program is gone.
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        reapply(&mut p, t);
        exited(&mut p, t, 1, 1);
        let c = p.handle(
            Ev::NotInstalled {
                id: ID.into(),
                path: "C:\\gone.exe".into(),
            },
            t,
        );
        assert_eq!(applied(&c), [Applied::Stopped]);
        assert_ne!(p.state(ID), Some(State::Restarting));
    }

    #[test]
    fn a_turn_off_with_nothing_running_restarts_nothing() {
        let (mut p, t) = (Policy::new(), Instant::now());
        // Not known at all.
        assert_eq!(applied(&reapply(&mut p, t)), [Applied::NotRunning]);
        // Known and stopped.
        running(&mut p, t);
        exited(&mut p, t, 1, 0);
        let c = reapply(&mut p, t);
        assert_eq!(applied(&c), [Applied::NotRunning]);
        assert_eq!(launches(&c), 0);
        assert_eq!(fact(&c, "restarted"), None);
        assert_eq!(p.state(ID), Some(State::Idle));
    }

    #[test]
    fn a_second_turn_off_during_the_restart_shares_its_answer() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        reapply(&mut p, t);
        assert!(reapply(&mut p, t).is_empty());
        exited(&mut p, t, 1, 1);
        assert!(reapply(&mut p, t).is_empty(), "the launch is under way");
        assert_eq!(applied(&started(&mut p, t, 2)), [Applied::Restarted]);
    }

    /// Whoever waits for the restart's answer always gets one: an end that is not reported
    /// within the stop wait counts as stopped, and a late end starts nothing.
    #[test]
    fn a_restart_to_apply_with_no_end_reported_ends_stopped() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        reapply(&mut p, t);
        assert_eq!(p.next_deadline(), Some(t + EXIT_AFTER_PIPE));
        assert!(applied(&p.tick(t + EXIT_AFTER_PIPE - Duration::from_millis(1))).is_empty());
        let c = p.tick(t + EXIT_AFTER_PIPE);
        assert_eq!(applied(&c), [Applied::Stopped]);
        assert!(c.contains(&Cmd::Kill { id: ID.into() }), "{c:?}");
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        assert_eq!(fact(&c, "failed"), Some(json!("apply")));
        assert_eq!(launches(&c), 0);
        let late = exited(&mut p, t + EXIT_AFTER_PIPE, 1, 1);
        assert_eq!(launches(&late), 0);
        assert_eq!(p.crashes(ID, t + EXIT_AFTER_PIPE), 0);
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        // An end reported in time: no deadline is left to fire.
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        reapply(&mut p, t);
        exited(&mut p, t, 1, 1);
        started(&mut p, t, 2);
        assert!(applied(&p.tick(t + EXIT_AFTER_PIPE)).is_empty());
        assert_ne!(p.state(ID), Some(State::InstallFailed));
    }

    /// A turn-off that could not be recorded: the running app is stopped, not restarted.
    #[test]
    fn a_turn_off_that_cant_be_recorded_stops_the_running_app() {
        let stop = |p: &mut Policy, t| p.handle(Ev::StopUnapplied { id: ID.into() }, t);
        let (mut p, t) = (Policy::new(), Instant::now());
        // Nothing known, nothing running: nothing to do.
        assert!(stop(&mut p, t).is_empty());
        running(&mut p, t);
        let c = stop(&mut p, t);
        assert!(c.contains(&Cmd::Kill { id: ID.into() }), "{c:?}");
        assert_eq!(launches(&c), 0);
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        // Its own value and words: no restart was tried.
        assert_eq!(fact(&c, "failed"), Some(json!("unsaved")));
        assert_eq!(fact(&c, "reason"), Some(json!(words::STOPPED_UNSAVED)));
        assert_eq!(p.restart_at(ID), None);
        assert_eq!(launches(&exited(&mut p, t, 1, 1)), 0);
        assert_eq!(p.crashes(ID, t), 0);
        // Already stopped: ended once more, and nothing else is said.
        assert_eq!(stop(&mut p, t), [Cmd::Kill { id: ID.into() }]);
        // Start again is the way back.
        assert_eq!(launches(&p.handle(Ev::StartAgain { id: ID.into() }, t)), 1);
        // A restart to apply that is under way hears Stopped.
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        reapply(&mut p, t);
        let c = stop(&mut p, t);
        assert_eq!(applied(&c), [Applied::Stopped]);
        assert_eq!(launches(&exited(&mut p, t, 1, 1)), 0);
    }

    /// A turn-off that can't be recorded while the app is gone and due to come back (a
    /// restart after a crash): nothing starts it as it was allowed before.
    #[test]
    fn a_turn_off_that_cant_be_recorded_drops_a_pending_restart() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        assert_eq!(launches(&exited(&mut p, t, 1, 1)), 0);
        let due = p
            .restart_at(ID)
            .expect("a restart after the crash is pending");
        let c = p.handle(Ev::StopUnapplied { id: ID.into() }, t);
        assert!(c.contains(&Cmd::Kill { id: ID.into() }), "{c:?}");
        assert_eq!(launches(&c), 0);
        assert_eq!(p.restart_at(ID), None);
        assert_eq!(p.next_deadline(), None);
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        assert_eq!(fact(&c, "failed"), Some(json!("unsaved")));
        assert_eq!(launches(&p.tick(due)), 0);
        assert_eq!(launches(&p.tick(due + Duration::from_secs(600))), 0);
        // Start again is the way back.
        assert_eq!(
            launches(&p.handle(Ev::StartAgain { id: ID.into() }, due)),
            1
        );
    }

    /// The driver's check after a start counts for that instance only.
    #[test]
    fn the_check_after_a_start_restarts_that_instance_only() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let stale = p.handle(
            Ev::Reapply {
                id: ID.into(),
                instance: Some(7),
            },
            t,
        );
        assert!(stale.is_empty());
        let c = p.handle(
            Ev::Reapply {
                id: ID.into(),
                instance: Some(1),
            },
            t,
        );
        assert!(c.contains(&Cmd::Kill { id: ID.into() }));
        assert_eq!(launches(&exited(&mut p, t, 1, 1)), 1);
    }

    /// A turn-off is not held for a helper an ended instance left running: it ends too.
    #[test]
    fn a_turn_off_ends_what_an_ended_instance_left_running() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        exited(&mut p, t, 1, i64::from(PLANNED_EXIT_CODE));
        p.handle(
            Ev::HelperRunning {
                id: ID.into(),
                instance: 1,
            },
            t,
        );
        let c = reapply(&mut p, t);
        assert!(c.contains(&Cmd::Kill { id: ID.into() }));
        assert_eq!(applied(&c), [Applied::NotRunning]);
        assert_eq!(p.restart_at(ID), Some(t), "the held restart goes ahead");
    }

    // The stop for a rebuild is only ever sent after the driver verified and pinned the new
    // build (`rebuild_preflight`); these cover what the policy does once the swap is under way.

    fn exited(p: &mut Policy, t: Instant, inst: u64, code: i64) -> Vec<Cmd> {
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: inst,
                code,
            },
            t,
        )
    }

    #[test]
    fn the_old_copy_crashing_mid_swap_still_starts_the_verified_build_once() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        rebuilt(&mut p, t);
        // It dies badly instead of exiting cleanly.
        let c = exited(&mut p, t, 1, 139);
        assert_eq!(launches(&c), 1, "the new build starts: {c:?}");
        assert_eq!(p.crashes(ID, t), 0, "the swap's own exit is not a crash");
        // And nothing else starts later.
        assert_eq!(launches(&p.tick(t + Duration::from_secs(60))), 0);
    }

    #[test]
    fn an_old_copy_that_will_not_exit_is_killed_and_the_new_build_starts_once() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        rebuilt(&mut p, t);
        let c = p.tick(t + EXIT_AFTER_PIPE);
        let (id, instance) = (ID.to_string(), 1);
        assert!(c.contains(&Cmd::KillInstance { id, instance }));
        assert_eq!(launches(&c), 0, "not before it is gone");
        let c = exited(&mut p, t + EXIT_AFTER_PIPE, 1, 1);
        assert_eq!(launches(&c), 1);
        assert_eq!(p.crashes(ID, t + EXIT_AFTER_PIPE), 0);
    }

    #[test]
    fn a_build_that_will_not_start_after_the_stop_ends_in_the_row_and_does_not_loop() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        rebuilt(&mut p, t);
        assert_eq!(launches(&exited(&mut p, t, 1, 0)), 1);
        // The driver's launch check refused it (file gone, folder changed, trust changed).
        p.handle(
            Ev::LaunchFailed {
                id: ID.into(),
                reason: "Couldn't start".into(),
            },
            t,
        );
        assert_ne!(p.state(ID), Some(State::Running));
        assert_ne!(p.state(ID), Some(State::Restarting));
        for secs in [1, 5, 60, 600] {
            assert_eq!(
                launches(&p.tick(t + Duration::from_secs(secs))),
                0,
                "no start loop after {secs} s"
            );
        }
        assert_eq!(p.crashes(ID, t), 0);
    }

    #[test]
    fn a_second_trigger_during_the_stop_adds_no_second_stop_or_start() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let first = rebuilt(&mut p, t);
        assert!(first.contains(&Cmd::Exit { id: ID.into() }));
        for _ in 0..3 {
            assert!(rebuilt(&mut p, t).is_empty());
        }
        assert_eq!(launches(&exited(&mut p, t, 1, 0)), 1, "one start in all");
    }

    #[test]
    fn the_new_build_crashing_right_after_the_swap_takes_the_crash_ladder_not_a_rebuild() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        rebuilt(&mut p, t);
        exited(&mut p, t, 1, 0);
        p.handle(
            Ev::Started {
                id: ID.into(),
                instance: 2,
            },
            t,
        );
        let c = exited(&mut p, t + Duration::from_secs(1), 2, 1);
        assert_eq!(p.crashes(ID, t + Duration::from_secs(1)), 1);
        assert_eq!(p.state(ID), Some(State::Restarting));
        assert!(!c.contains(&Cmd::Exit { id: ID.into() }));
    }
}

/// #1450: turn off, a withdrawn version, quarantine and a search's round leave nothing of the
/// module running, whenever they arrive.
mod stop_tests {
    use super::*;

    const ID: &str = "m.stop";

    fn known(p: &mut Policy, t: Instant, enabled: bool) -> Vec<Cmd> {
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Stop".into(),
                enabled,
                at_enable: true,
                previous: None,
            },
            t,
        )
    }

    fn started(p: &mut Policy, t: Instant, instance: u64) -> Vec<Cmd> {
        let id = ID.to_string();
        p.handle(Ev::Started { id, instance }, t)
    }

    fn exited(p: &mut Policy, t: Instant, instance: u64, code: i64) -> Vec<Cmd> {
        let id = ID.to_string();
        p.handle(Ev::Exited { id, instance, code }, t)
    }

    fn kills(cmds: &[Cmd]) -> usize {
        let kill = Cmd::Kill { id: ID.into() };
        cmds.iter().filter(|c| **c == kill).count()
    }

    /// How often `cmds` ends exactly instance `n`.
    fn ends(cmds: &[Cmd], n: u64) -> usize {
        let kill = Cmd::KillInstance {
            id: ID.into(),
            instance: n,
        };
        cmds.iter().filter(|c| **c == kill).count()
    }

    fn launched(cmds: &[Cmd]) -> bool {
        cmds.iter().any(|c| matches!(c, Cmd::Launch { .. }))
    }

    /// The four stops, each as the event the driver feeds.
    fn stops() -> Vec<(&'static str, Ev, State)> {
        let id = ID.to_string();
        vec![
            ("turn off", Ev::Disable { id: id.clone() }, State::Off),
            (
                "withdrawn",
                Ev::Revoked {
                    id: id.clone(),
                    version: "1.0.0".into(),
                    go_back: None,
                },
                State::Revoked,
            ),
            (
                "quarantine",
                Ev::Quarantine { id: id.clone() },
                State::Quarantined,
            ),
            (
                "round",
                Ev::Round {
                    on: Some(BTreeSet::new()),
                },
                State::Idle,
            ),
        ]
    }

    /// A policy for `stop`: a search's round only holds a module back in safe mode.
    fn policy(stop: &Ev) -> Policy {
        let mut p = Policy::new();
        p.safe_mode = matches!(stop, Ev::Round { .. });
        p.round = p.safe_mode.then(|| BTreeSet::from([ID.to_string()]));
        p
    }

    #[test]
    fn a_stop_reaches_the_driver_after_the_instance_has_ended() {
        for (what, stop, _) in stops() {
            let (mut p, t) = (policy(&stop), Instant::now());
            known(&mut p, t, true);
            started(&mut p, t, 1);
            p.handle(Ev::Ready { id: ID.into() }, t);
            // Its process ended by itself: the policy knows of no running instance.
            exited(&mut p, t, 1, 0);
            assert_eq!(p.state(ID), Some(State::Idle), "{what}");
            assert_eq!(kills(&p.handle(stop, t)), 1, "{what}");
        }
    }

    #[test]
    fn a_stop_while_running_is_sent_once_and_a_second_stop_is_harmless() {
        for (what, stop, state) in stops() {
            let (mut p, t) = (policy(&stop), Instant::now());
            known(&mut p, t, true);
            started(&mut p, t, 1);
            p.handle(Ev::Ready { id: ID.into() }, t);
            assert_eq!(kills(&p.handle(stop.clone(), t)), 1, "{what}");
            assert_eq!(p.state(ID), Some(state), "{what}");
            // The ended process's exit and a repeated stop start nothing and count nothing.
            assert!(!launched(&exited(&mut p, t, 1, 1)), "{what}");
            assert!(!launched(&p.handle(stop, t)), "{what}");
            assert_eq!(p.state(ID), Some(state), "{what}");
            assert_eq!(p.crashes(ID, t), 0, "{what}");
        }
    }

    #[test]
    fn a_stop_during_a_helper_hold_ends_the_hold() {
        for (what, stop, state) in stops() {
            let (mut p, t) = (policy(&stop), Instant::now());
            known(&mut p, t, true);
            started(&mut p, t, 1);
            p.handle(Ev::Ready { id: ID.into() }, t);
            exited(&mut p, t, 1, i64::from(PLANNED_EXIT_CODE));
            let id = ID.to_string();
            p.handle(Ev::HelperRunning { id, instance: 1 }, t);
            assert!(p.helper_held(ID, 1), "{what}");
            assert!(!p.helper_held(ID, 2), "another instance holds nothing");
            assert_eq!(kills(&p.handle(stop, t)), 1, "{what}");
            assert!(!p.helper_held(ID, 1), "{what}");
            assert_eq!(p.state(ID), Some(state), "{what}");
            // The helper's end, and the cap's time, start nothing afterwards.
            let id = ID.to_string();
            assert!(!launched(&p.handle(Ev::HelperDone { id, instance: 1 }, t)));
            assert!(!launched(&p.tick(t + HELPER_WAIT_CAP)), "{what}");
            assert_eq!(p.state(ID), Some(state), "{what}");
        }
    }

    /// The cap ends the waiting, not the installer: the restart goes ahead with no stop sent,
    /// and a stop afterwards still reaches the driver, which ends what was left running.
    #[test]
    fn the_cap_restarts_without_ending_the_helper_and_a_later_stop_ends_it() {
        for (what, stop, state) in stops() {
            let (mut p, t) = (policy(&stop), Instant::now());
            known(&mut p, t, true);
            started(&mut p, t, 1);
            p.handle(Ev::Ready { id: ID.into() }, t);
            exited(&mut p, t, 1, i64::from(PLANNED_EXIT_CODE));
            let id = ID.to_string();
            p.handle(Ev::HelperRunning { id, instance: 1 }, t);
            let cmds = p.tick(t + HELPER_WAIT_CAP);
            assert!(launched(&cmds), "{what}: {cmds:?}");
            assert_eq!(kills(&cmds), 0, "{what}: the cap ended the installer");
            assert!(!cmds.iter().any(|c| matches!(c, Cmd::KillInstance { .. })));
            assert!(!p.helper_held(ID, 1), "{what}");
            // The module runs again; the helper's late end changes nothing.
            assert_eq!(kills(&started(&mut p, t, 2)), 0, "{what}");
            p.handle(Ev::Ready { id: ID.into() }, t);
            let id = ID.to_string();
            assert!(p.handle(Ev::HelperDone { id, instance: 1 }, t).is_empty());
            assert_eq!(p.state(ID), Some(State::Running), "{what}");
            // A stop afterwards ends everything of the module, the old helper included.
            assert_eq!(kills(&p.handle(stop, t)), 1, "{what}");
            assert_eq!(p.state(ID), Some(state), "{what}");
        }
        // A helper that ended in time: the restart needs no stop.
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        started(&mut p, t, 1);
        p.handle(Ev::Ready { id: ID.into() }, t);
        exited(&mut p, t, 1, i64::from(PLANNED_EXIT_CODE));
        let id = ID.to_string();
        p.handle(Ev::HelperRunning { id, instance: 1 }, t);
        let id = ID.to_string();
        p.handle(Ev::HelperDone { id, instance: 1 }, t);
        let cmds = p.tick(t + PLANNED_DELAY);
        assert!(launched(&cmds) && kills(&cmds) == 0, "{cmds:?}");
    }

    /// After the cap, an end that is not a stop names its instance: what an earlier instance
    /// left running is ended only by a stop.
    #[test]
    fn after_the_cap_only_a_stop_ends_what_was_left_running() {
        type End = fn(&mut Policy, Instant) -> Vec<Cmd>;
        let ends_of: [(&str, End); 4] = [
            ("fault", |p, t| p.handle(Ev::Fault { id: ID.into() }, t)),
            ("refused", |p, t| p.handle(Ev::Refused { id: ID.into() }, t)),
            ("no ready", |p, t| p.tick(t + Duration::from_secs(31))),
            ("pipe gone", |p, t| {
                p.handle(Ev::Ready { id: ID.into() }, t);
                p.handle(Ev::PipeGone { id: ID.into() }, t);
                p.tick(t + Duration::from_secs(6))
            }),
        ];
        for (what, end) in ends_of {
            let (mut p, t) = (Policy::new(), Instant::now());
            known(&mut p, t, true);
            started(&mut p, t, 1);
            p.handle(Ev::Ready { id: ID.into() }, t);
            exited(&mut p, t, 1, i64::from(PLANNED_EXIT_CODE));
            let id = ID.to_string();
            p.handle(Ev::HelperRunning { id, instance: 1 }, t);
            let t = t + HELPER_WAIT_CAP;
            assert!(launched(&p.tick(t)), "{what}");
            started(&mut p, t, 2);
            let cmds = end(&mut p, t);
            assert_eq!(kills(&cmds), 0, "{what}: {cmds:?}");
            assert_eq!(ends(&cmds, 2), 1, "{what}: {cmds:?}");
            // A stop still ends everything of the module.
            let cmds = p.handle(Ev::Disable { id: ID.into() }, t);
            assert_eq!(kills(&cmds), 1, "{what}: {cmds:?}");
        }
    }

    #[test]
    fn an_instance_that_arrives_after_a_stop_is_stopped() {
        for (what, stop, state) in stops() {
            let (mut p, t) = (policy(&stop), Instant::now());
            // The start is asked for and not yet answered when the stop comes.
            assert!(launched(&known(&mut p, t, true)), "{what}");
            assert_eq!(p.state(ID), Some(State::Starting), "{what}");
            p.handle(stop, t);
            assert_eq!(p.state(ID), Some(state), "{what}");
            // The instance arrives: stopped, never ready, never running.
            assert_eq!(ends(&started(&mut p, t, 1), 1), 1, "{what}");
            p.handle(Ev::Ready { id: ID.into() }, t);
            assert_eq!(p.state(ID), Some(state), "{what}");
            assert_eq!(p.next_deadline(), None, "{what}: a timer was left");
            // Its end is not a crash and starts nothing.
            assert!(!launched(&exited(&mut p, t, 1, 1)), "{what}");
            assert_eq!(p.state(ID), Some(state), "{what}");
            assert_eq!(p.crashes(ID, t), 0, "{what}");
            assert!(p
                .history(ID)
                .iter()
                .any(|(_, l)| l == "instance 1 stopped: it may not run"));
        }
    }

    #[test]
    fn an_instance_of_a_module_that_needs_a_newer_hub_or_is_gone_is_stopped() {
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        p.handle(Ev::NeedsHub { id: ID.into() }, t);
        assert_eq!(ends(&started(&mut p, t, 1), 1), 1);
        assert_eq!(p.state(ID), Some(State::NeedsHub));
        // Removed while its start was under way: no slot, and still nothing runs.
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        assert!(p.forget(ID));
        assert_eq!(ends(&started(&mut p, t, 1), 1), 1);
        assert_eq!(p.state(ID), None);
    }

    #[test]
    fn a_wanted_start_and_the_start_after_turning_on_again_run() {
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        assert_eq!(kills(&started(&mut p, t, 1)), 0);
        p.handle(Ev::Ready { id: ID.into() }, t);
        assert_eq!(p.state(ID), Some(State::Running));
        p.handle(Ev::Disable { id: ID.into() }, t);
        exited(&mut p, t, 1, 1);
        assert!(launched(&p.handle(Ev::Enable { id: ID.into() }, t)));
        assert_eq!(kills(&started(&mut p, t, 2)), 0);
        p.handle(Ev::Ready { id: ID.into() }, t);
        assert_eq!(p.state(ID), Some(State::Running));
    }

    #[test]
    fn a_taken_back_instance_that_may_not_run_is_stopped() {
        let adopted = |p: &mut Policy, t: Instant| {
            let id = ID.to_string();
            p.handle(Ev::Adopted { id, instance: 4 }, t)
        };
        // Wanted: taken back as before, with its grace period.
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        exited(&mut p, t, 0, 0);
        assert_eq!(kills(&adopted(&mut p, t)), 0);
        assert_eq!(p.state(ID), Some(State::Starting));
        assert_eq!(p.next_deadline(), Some(t + GRACE));
        // Off.
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, false);
        assert_eq!(ends(&adopted(&mut p, t), 4), 1);
        assert_eq!(p.state(ID), Some(State::Off));
        assert_eq!(p.next_deadline(), None);
        // Withdrawn, quarantined, waiting for a newer hub.
        for (what, stop, state) in stops().into_iter().skip(1).take(2) {
            let (mut p, t) = (Policy::new(), Instant::now());
            known(&mut p, t, true);
            exited(&mut p, t, 0, 0);
            p.handle(stop, t);
            assert_eq!(ends(&adopted(&mut p, t), 4), 1, "{what}");
            assert_eq!(p.state(ID), Some(state), "{what}");
            p.handle(Ev::Ready { id: ID.into() }, t);
            assert_eq!(p.state(ID), Some(state), "{what}");
        }
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        p.handle(Ev::NeedsHub { id: ID.into() }, t);
        assert_eq!(ends(&adopted(&mut p, t), 4), 1);
        assert_eq!(p.state(ID), Some(State::NeedsHub));
        // Safe mode starts nothing and takes nothing back.
        let (mut p, t) = (Policy::new(), Instant::now());
        p.safe_mode = true;
        known(&mut p, t, true);
        assert_eq!(ends(&adopted(&mut p, t), 4), 1);
        assert_eq!(p.state(ID), Some(State::Idle));
        assert_eq!(p.next_deadline(), None);
    }

    /// A turned-away instance is ended by its number: the instance that runs by then, wanted,
    /// is left alone. An older instance arriving after a later one changes nothing either.
    #[test]
    fn ending_a_turned_away_instance_never_ends_a_later_one() {
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        started(&mut p, t, 5);
        p.handle(Ev::Ready { id: ID.into() }, t);
        let cmds = started(&mut p, t, 3);
        assert_eq!((ends(&cmds, 3), kills(&cmds)), (1, 0), "{cmds:?}");
        assert_eq!(p.instance(ID), 5);
        assert_eq!(p.state(ID), Some(State::Running));
        // The older one's exit is not the running one's.
        assert!(exited(&mut p, t, 3, 1).is_empty());
        assert_eq!(p.state(ID), Some(State::Running));
    }

    /// Safe mode starts no module, by hand either (§7.10): Start again, Start with default
    /// settings and Go back ask for no launch and change nothing while it holds the module.
    #[test]
    fn a_hand_start_in_safe_mode_starts_nothing() {
        let hand = |id: String| {
            [
                Ev::StartAgain { id: id.clone() },
                Ev::StartDefaults { id: id.clone() },
                Ev::GoBack { id },
            ]
        };
        let (mut p, t) = (Policy::new(), Instant::now());
        p.safe_mode = true;
        known(&mut p, t, true);
        assert_eq!(p.state(ID), Some(State::Idle));
        for ev in hand(ID.to_string()) {
            let cmds = p.handle(ev, t);
            assert!(!launched(&cmds), "{cmds:?}");
            assert_eq!(p.state(ID), Some(State::Idle));
        }
        assert!(p
            .history(ID)
            .iter()
            .any(|(_, l)| l == "not started: safe mode holds it"));
        // Quarantined in safe mode: Start again does not lift the quarantine.
        p.handle(Ev::Quarantine { id: ID.into() }, t);
        assert!(!launched(&p.handle(Ev::StartAgain { id: ID.into() }, t)));
        assert_eq!(p.state(ID), Some(State::Quarantined));
        // In the search's round a hand start works as before.
        p.round = Some(BTreeSet::from([ID.to_string()]));
        assert!(launched(&p.handle(Ev::StartAgain { id: ID.into() }, t)));
        // And after Start normally.
        let (mut p, t) = (Policy::new(), Instant::now());
        p.safe_mode = true;
        known(&mut p, t, true);
        p.handle(Ev::StartNormally, t);
        started(&mut p, t, 1);
        exited(&mut p, t, 1, 0);
        assert!(launched(&p.handle(Ev::StartAgain { id: ID.into() }, t)));
    }

    /// A hand start while a restart is held for a helper: the helper is ended first, then the
    /// module starts.
    #[test]
    fn a_hand_start_during_a_helper_hold_ends_the_helper_first() {
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        started(&mut p, t, 1);
        p.handle(Ev::Ready { id: ID.into() }, t);
        exited(&mut p, t, 1, i64::from(PLANNED_EXIT_CODE));
        let id = ID.to_string();
        p.handle(Ev::HelperRunning { id, instance: 1 }, t);
        assert!(p.helper_held(ID, 1));
        assert_eq!(p.state(ID), Some(State::Restarting));
        let cmds = p.handle(Ev::StartAgain { id: ID.into() }, t);
        let kill = cmds.iter().position(|c| *c == Cmd::Kill { id: ID.into() });
        let launch = cmds.iter().position(|c| matches!(c, Cmd::Launch { .. }));
        assert!(kill.is_some() && kill < launch, "{cmds:?}");
        assert!(!p.helper_held(ID, 1));
        // The helper's end starts nothing more.
        let id = ID.to_string();
        assert!(!launched(&p.handle(Ev::HelperDone { id, instance: 1 }, t)));
        assert!(!launched(&p.tick(t + HELPER_WAIT_CAP)));
    }

    /// A planned exit no restart is held for (the module was turned off, or its end was
    /// already counted): what it left running has no hold to run on under.
    #[test]
    fn a_planned_exit_with_no_restart_due_holds_nothing() {
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        started(&mut p, t, 1);
        p.handle(Ev::Ready { id: ID.into() }, t);
        p.handle(Ev::Disable { id: ID.into() }, t);
        exited(&mut p, t, 1, i64::from(PLANNED_EXIT_CODE));
        let id = ID.to_string();
        p.handle(Ev::HelperRunning { id, instance: 1 }, t);
        assert!(!p.helper_held(ID, 1));
        assert_eq!(p.state(ID), Some(State::Off));
        // An end already counted as a stop: the planned code after it holds nothing.
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        started(&mut p, t, 1);
        p.handle(Ev::Ready { id: ID.into() }, t);
        exited(&mut p, t, 1, 0);
        exited(&mut p, t, 1, i64::from(PLANNED_EXIT_CODE));
        let id = ID.to_string();
        p.handle(Ev::HelperRunning { id, instance: 1 }, t);
        assert!(!p.helper_held(ID, 1));
        assert_eq!(p.next_deadline(), None);
    }
}
