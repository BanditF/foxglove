//! The budget (plan G3a, section 5): pure arithmetic over the ledger. Nothing here reads the card,
//! a file or the clock; the caller says what it knows.
//!
//! What must hold:
//! - **Unknown never fits.** A need or a free reading that is not known is [`Admit::Unknown`],
//!   never 0 and never "fits".
//! - **An estimate never counts as measured.** An estimated need is used only for a load on a
//!   card with nothing ledgered; with anything ledgered it is unknown.
//! - **Victims are measured, idle and answerable.** A busy model, a foreign one (no file, or an
//!   owner that can't be told), one of an owner that doesn't answer, and one whose size is an
//!   estimate or missing are never chosen. Within a class the least recently used goes first.
//! - **No partial plans.** When the room can't be reached, nothing is planned: nobody gives up a
//!   model for a load that still wouldn't fit.

use super::ledger::Resident;

/// What a model needs on the card, and how well that is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// Measured on this PC for this model, rung and fit mode.
    Measured(u64),
    /// Worked out from the file size (the straight-line estimate).
    Estimate(u64),
    /// Nothing is known.
    Unknown,
}

/// The answer to "may this load go now".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admit {
    /// `need + margin` is free.
    Fits,
    /// It is known not to fit: room must be made (or the load refused).
    NeedsRoom,
    /// Not known: never taken for "fits".
    Unknown,
}

/// Whether a load of `need` fits in `free` with `margin` left over (all MiB). `anything_ledgered`
/// is whether any resident file holds an entry.
pub fn admit(need: Need, free: Option<u64>, margin: u64, anything_ledgered: bool) -> Admit {
    let need = match need {
        Need::Measured(n) => n,
        Need::Estimate(n) if !anything_ledgered => n,
        Need::Estimate(_) | Need::Unknown => return Admit::Unknown,
    };
    let Some(free) = free else {
        return Admit::Unknown;
    };
    if u128::from(need) + u128::from(margin) <= u128::from(free) {
        Admit::Fits
    } else {
        Admit::NeedsRoom
    }
}

/// (#1845) What is known of two models together on the card, from a reading taken with both loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairNeed {
    /// Both loaded at once measured `together` MiB; the model already on the card measured
    /// `other_alone` MiB by itself at the size it is loaded at. Taken at the two sizes in use only.
    Measured { together: u64, other_alone: u64 },
    /// Measured together and found to spill past the card (first words slow, main memory growing):
    /// never together, whatever is free.
    Spills,
    /// Never measured together at these two sizes (or a size read is an estimate): not known.
    Unmeasured,
}

/// Whether a model may load beside the one on the card, from a pair reading, with `free` MiB
/// showing now and `margin` left over (all MiB). Only a measured, non-spilling pair with a free
/// reading says [`Admit::Fits`]: the pair needs `together - other_alone` more than is on the card,
/// plus the margin. A missing reading is never 0; an unmeasured pair is [`Admit::Unknown`], never
/// "fits"; a spilling pair is [`Admit::NeedsRoom`].
pub fn admit_pair(pair: PairNeed, free: Option<u64>, margin: u64) -> Admit {
    let (together, other_alone) = match pair {
        PairNeed::Spills => return Admit::NeedsRoom,
        PairNeed::Unmeasured => return Admit::Unknown,
        PairNeed::Measured {
            together,
            other_alone,
        } => (together, other_alone),
    };
    let Some(free) = free else {
        return Admit::Unknown;
    };
    if u128::from(together) + u128::from(margin) <= u128::from(free) + u128::from(other_alone) {
        Admit::Fits
    } else {
        Admit::NeedsRoom
    }
}

/// The sort key of a candidate: class rank, last use, owner, instance.
type Sort<'a> = (usize, u64, &'a str, &'a str);

/// One model that could give room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Victim {
    pub owner: String,
    pub instance: String,
    pub class: String,
    /// Its measured size in MiB.
    pub mib: u64,
}

/// Why a plan stopped short, the most useful reason first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    /// A model that could help is busy: waiting may help.
    Busy,
    /// Something that could help can't be told or doesn't answer: it counts only through the
    /// free reading.
    Foreign,
    /// A model that could help has no measured size.
    Unknown,
}

/// Who gives room, and whether that is enough.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Models of this app's own to give back, in order.
    pub own: Vec<Victim>,
    /// Models of other apps to ask for, in order.
    pub ask: Vec<Victim>,
    /// The room can't be reached: `own` and `ask` are empty.
    pub short: bool,
    /// Why, when short and something was in the way.
    pub blocked_by: Option<Blocked>,
}

/// Plans the room for a load of `need` MiB with `free` free and `margin` kept back. `order` is the
/// data's evict order (a class it doesn't list goes last, as `other`); `me` is this app's owner id.
pub fn victims(
    residents: &[Resident],
    need: u64,
    free: u64,
    margin: u64,
    order: &[String],
    me: &str,
) -> Plan {
    let want = u128::from(need) + u128::from(margin);
    if want <= u128::from(free) {
        return Plan::default();
    }
    let rank = |class: &str| {
        order
            .iter()
            .position(|c| c == class)
            .or_else(|| order.iter().position(|c| c == super::ledger::OTHER))
            .unwrap_or(order.len())
    };
    let (mut busy, mut foreign, mut unknown) = (false, false, false);
    // Sorted by (class rank, last use, owner, instance): the order of giving.
    let mut able: Vec<(Sort<'_>, Victim)> = Vec::new();
    for r in residents {
        let mine = r.owner == me;
        for e in &r.entries {
            if e.busy {
                busy = true;
            } else if r.foreign || (!mine && !r.answers) {
                foreign = true;
            } else if !(e.mib_measured && e.mib.is_some()) {
                unknown = true;
            } else if let Some(mib) = e.mib {
                able.push((
                    (rank(&e.class), e.last_use, &r.owner, &e.instance),
                    Victim {
                        owner: r.owner.clone(),
                        instance: e.instance.clone(),
                        class: e.class.clone(),
                        mib,
                    },
                ));
            }
        }
    }
    able.sort_by(|a, b| a.0.cmp(&b.0));
    let mut got = u128::from(free);
    let mut plan = Plan::default();
    for (_, v) in able {
        if got >= want {
            break;
        }
        got += u128::from(v.mib);
        if v.owner == me {
            plan.own.push(v);
        } else {
            plan.ask.push(v);
        }
    }
    if got < want {
        return Plan {
            short: true,
            blocked_by: if busy {
                Some(Blocked::Busy)
            } else if unknown {
                Some(Blocked::Unknown)
            } else if foreign {
                Some(Blocked::Foreign)
            } else {
                None
            },
            ..Plan::default()
        };
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::super::ledger::{App, Entry};
    use super::*;

    fn entry(instance: &str, class: &str, mib: Option<u64>, measured: bool, last: u64) -> Entry {
        Entry {
            runtime: "lm-studio".into(),
            instance: instance.into(),
            model: "m/x".into(),
            class: class.into(),
            context: 32768,
            fit: "all-gpu".into(),
            mib,
            mib_measured: measured,
            ram_mib: None,
            busy: false,
            since: 1,
            last_use: last,
        }
    }

    fn res(owner: &str, answers: bool, foreign: bool, entries: Vec<Entry>) -> Resident {
        Resident {
            owner: owner.into(),
            app: App::Workbench,
            pid: 1,
            answers,
            entries,
            foreign,
        }
    }

    fn order() -> Vec<String> {
        ["generator", "catcher", "reasoner", "other"]
            .map(String::from)
            .to_vec()
    }

    #[test]
    fn a_measured_pair_fits_only_when_both_sizes_and_the_margin_are_free() {
        use PairNeed::Measured;
        // (context, together, other alone): the shipped pairs' shapes at three sizes, and a
        // 262144 pair (Qwen alone 28200, together 37000: 8800 more is needed beside it).
        for (ctx, together, alone) in [
            (4096, 12_000, 8_000),
            (32_768, 29_684, 21_761),
            (262_144, 37_000, 28_200),
        ] {
            let need = together - alone;
            for margin in [0, 2048] {
                let p = Measured {
                    together,
                    other_alone: alone,
                };
                let at = |free| admit_pair(p, Some(free), margin);
                assert_eq!(at(need + margin), Admit::Fits, "{ctx} margin {margin}");
                assert_eq!(
                    at(need + margin - 1),
                    Admit::NeedsRoom,
                    "{ctx} margin {margin}"
                );
                assert_eq!(at(0), Admit::NeedsRoom, "{ctx}");
                assert_eq!(admit_pair(p, None, margin), Admit::Unknown, "{ctx}");
            }
        }
    }

    #[test]
    fn an_unmeasured_or_spilling_pair_never_fits() {
        for free in [None, Some(0), Some(99_999), Some(u64::MAX)] {
            assert_eq!(admit_pair(PairNeed::Unmeasured, free, 2048), Admit::Unknown);
            assert_eq!(admit_pair(PairNeed::Spills, free, 0), Admit::NeedsRoom);
        }
    }

    #[test]
    fn a_pair_sum_does_not_overflow() {
        let p = PairNeed::Measured {
            together: u64::MAX,
            other_alone: 0,
        };
        assert_eq!(admit_pair(p, Some(u64::MAX), 1), Admit::NeedsRoom);
    }

    #[test]
    fn a_measured_need_fits_when_it_and_the_margin_are_free() {
        assert_eq!(
            admit(Need::Measured(20_000), Some(22_048), 2048, false),
            Admit::Fits
        );
        assert_eq!(
            admit(Need::Measured(20_000), Some(22_047), 2048, false),
            Admit::NeedsRoom
        );
        assert_eq!(
            admit(Need::Measured(u64::MAX), Some(u64::MAX), 2048, false),
            Admit::NeedsRoom
        );
    }

    #[test]
    fn unknown_never_fits() {
        assert_eq!(
            admit(Need::Unknown, Some(99_999), 2048, false),
            Admit::Unknown
        );
        assert_eq!(admit(Need::Measured(1), None, 2048, false), Admit::Unknown);
        assert_eq!(admit(Need::Measured(0), None, 0, true), Admit::Unknown);
    }

    #[test]
    fn an_estimate_counts_only_with_nothing_ledgered() {
        assert_eq!(
            admit(Need::Estimate(1000), Some(40_000), 2048, false),
            Admit::Fits
        );
        assert_eq!(
            admit(Need::Estimate(1000), Some(40_000), 2048, true),
            Admit::Unknown
        );
        assert_eq!(
            admit(Need::Estimate(1000), None, 2048, false),
            Admit::Unknown
        );
    }

    #[test]
    fn nothing_is_asked_when_it_already_fits() {
        let r = [res(
            "a",
            true,
            false,
            vec![entry("i", "reasoner", Some(1), true, 1)],
        )];
        assert_eq!(
            victims(&r, 100, 5000, 2048, &order(), "me"),
            Plan::default()
        );
    }

    #[test]
    fn victims_go_by_class_then_least_recently_used() {
        let r = [
            res(
                "me",
                false,
                false,
                vec![
                    entry("deep", "reasoner", Some(10_000), true, 5),
                    entry("quick-new", "catcher", Some(10_000), true, 9),
                    entry("quick-old", "catcher", Some(10_000), true, 2),
                ],
            ),
            res(
                "th",
                true,
                false,
                vec![entry("chat", "other", Some(10_000), true, 1)],
            ),
        ];
        let p = victims(&r, 22_000, 0, 2048, &order(), "me");
        let names: Vec<_> = p
            .own
            .iter()
            .chain(&p.ask)
            .map(|v| v.instance.as_str())
            .collect();
        // 24048 wanted, 10000 each: three victims, catchers first (oldest first), then the deep one.
        assert_eq!(names, ["quick-old", "quick-new", "deep"]);
        assert!(!p.short && p.ask.is_empty());
        // One more MiB needed than three give: the other app's idle model is asked, last.
        let p = victims(&r, 30_000, 0, 2048, &order(), "me");
        assert_eq!(p.own.len(), 3);
        assert_eq!(p.ask[0].instance, "chat");
    }

    #[test]
    fn a_class_the_data_does_not_list_goes_with_other() {
        let r = [res(
            "th",
            true,
            false,
            vec![
                entry("odd", "mystery", Some(5000), true, 1),
                entry("deep", "reasoner", Some(5000), true, 1),
            ],
        )];
        let p = victims(&r, 3000, 2000, 2048, &order(), "me");
        assert_eq!(p.ask[0].instance, "deep", "reasoner before other");
    }

    #[test]
    fn a_busy_model_is_never_chosen_and_the_plan_says_why() {
        let mut busy = entry("deep", "reasoner", Some(30_000), true, 1);
        busy.busy = true;
        let r = [res("me", false, false, vec![busy])];
        let p = victims(&r, 20_000, 1000, 2048, &order(), "me");
        assert_eq!(
            p,
            Plan {
                short: true,
                blocked_by: Some(Blocked::Busy),
                ..Plan::default()
            }
        );
    }

    #[test]
    fn a_foreign_owner_and_one_that_does_not_answer_are_never_chosen() {
        let e = || vec![entry("x", "catcher", Some(30_000), true, 1)];
        for r in [res("th", true, true, e()), res("th", false, false, e())] {
            let p = victims(&[r], 20_000, 1000, 2048, &order(), "me");
            assert!(p.short && p.own.is_empty() && p.ask.is_empty());
            assert_eq!(p.blocked_by, Some(Blocked::Foreign));
        }
        // Our own file may give back its own idle model although it answers no requests.
        let p = victims(
            &[res("me", false, false, e())],
            20_000,
            1000,
            2048,
            &order(),
            "me",
        );
        assert_eq!(p.own.len(), 1);
    }

    #[test]
    fn an_estimate_or_a_missing_size_is_never_a_victim() {
        for e in [
            entry("x", "catcher", Some(30_000), false, 1),
            entry("x", "catcher", None, false, 1),
        ] {
            let p = victims(
                &[res("me", false, false, vec![e])],
                20_000,
                1000,
                2048,
                &order(),
                "me",
            );
            assert!(p.short);
            assert_eq!(p.blocked_by, Some(Blocked::Unknown));
        }
    }

    #[test]
    fn a_plan_that_cannot_reach_the_room_plans_nothing() {
        let r = [res(
            "me",
            false,
            false,
            vec![entry("x", "catcher", Some(1000), true, 1)],
        )];
        let p = victims(&r, 20_000, 1000, 2048, &order(), "me");
        assert!(p.short && p.own.is_empty() && p.ask.is_empty() && p.blocked_by.is_none());
    }
}
