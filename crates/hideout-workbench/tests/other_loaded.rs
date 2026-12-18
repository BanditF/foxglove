//! (#1848) Another program's model in the way, at the route: against a recorded machine (no
//! server, no tool, no GPU, no lock file). Fakes only: nothing here reaches LM Studio.
//!
//! What must hold:
//! - A copy of the asked model that is already loaded is used as it is: no load, no card.
//! - Another program's load that leaves no room, or an unknown reading beside it, is named in a
//!   refusal; nothing is unloaded by a start.
//! - The press unloads only what the card named, still listed, not ours and safe to pass to the
//!   tool, under the lock; Gaming mode, the reservation, a held lock and Stop unload nothing.

use std::cell::{Cell, RefCell};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use hideout_acp::model::Failure;
use hideout_workbench::route_local::ladder::{Cause, Short};
use hideout_workbench::route_local::{
    Held, Loads, LocalRoute, LocalSpec, Machine, NotPrepared, Prepared, Ran, Step,
};
use serde_json::{json, Value};

const QWEN: &str = "qwen/qwen4-35b-a3b";
const COPY: &str = "unsloth/qwen4-35b-a3b";
const OTHER: &str = "lmstudio-community/some-other-model";
const OTHER_MIB: u64 = 20_000;

struct Fake {
    models: RefCell<Vec<Value>>,
    free: Cell<Option<u64>>,
    /// Every run of the tool, and `lock`.
    log: RefCell<Vec<String>>,
    gaming: Cell<bool>,
    reserved: Cell<bool>,
    tool: Cell<bool>,
    lock_free: Cell<bool>,
    unload: Cell<Ran>,
    /// The one instance whose unload fails.
    fails: RefCell<Option<String>>,
}

impl Fake {
    fn new(models: Vec<Value>, free: Option<u64>) -> Fake {
        Fake {
            models: RefCell::new(models),
            free: Cell::new(free),
            log: RefCell::new(vec![]),
            gaming: Cell::new(false),
            reserved: Cell::new(false),
            tool: Cell::new(true),
            lock_free: Cell::new(true),
            unload: Cell::new(Ran::Exited(0)),
            fails: RefCell::new(None),
        }
    }

    fn log(&self) -> Vec<String> {
        self.log.borrow().clone()
    }

    fn runs(&self) -> Vec<String> {
        self.log().into_iter().filter(|l| l != "lock").collect()
    }
}

impl Machine for Fake {
    fn list(&self, _: Duration) -> Option<Value> {
        Some(json!({"models": self.models.borrow().clone()}))
    }

    fn tool_present(&self) -> bool {
        self.tool.get()
    }

    fn run_tool(&self, args: &[String], _: Duration) -> Ran {
        match args[0].as_str() {
            "load" => {
                self.log.borrow_mut().push(format!("load {}", args[1]));
                let at = args.iter().position(|a| a == "--identifier").unwrap();
                let c = args.iter().position(|a| a == "--context-length").unwrap();
                let ctx: u64 = args[c + 1].parse().unwrap();
                for m in self.models.borrow_mut().iter_mut() {
                    if m["key"] == args[1].as_str() {
                        m["loaded_instances"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!({"id": args[at + 1], "config": {"context_length": ctx}}));
                    }
                }
                Ran::Exited(0)
            }
            _ => {
                self.log.borrow_mut().push(args.join(" "));
                if self.fails.borrow().as_deref() == Some(args[1].as_str()) {
                    return Ran::Exited(1);
                }
                if self.unload.get() == Ran::Exited(0) {
                    for m in self.models.borrow_mut().iter_mut() {
                        m["loaded_instances"]
                            .as_array_mut()
                            .unwrap()
                            .retain(|i| i["id"] != args[1].as_str());
                    }
                    // The card gets its memory back.
                    self.free.set(self.free.get().map(|f| f + OTHER_MIB));
                }
                self.unload.get()
            }
        }
    }

    fn free_vram_mib(&self) -> Option<u64> {
        self.free.get()
    }

    fn reserved_file(&self) -> bool {
        self.reserved.get()
    }

    fn gaming(&self) -> bool {
        self.gaming.get()
    }

    fn lock(&self, _: &str, _: Duration, _: &mut dyn FnMut()) -> Option<Held> {
        self.log.borrow_mut().push("lock".into());
        self.lock_free.get().then(|| Held::new(()))
    }
}

/// A listed model with these instance ids.
fn model(key: &str, instances: &[&str]) -> Value {
    let loaded: Vec<Value> = instances
        .iter()
        .map(|i| json!({"id": i, "config": {"context_length": 262144}}))
        .collect();
    json!({"key": key, "size_bytes": 34359738368u64, "loaded_instances": loaded})
}

/// Qwen on disk and another program's model loaded, with no room beside it.
fn crowded() -> Fake {
    Fake::new(vec![model(QWEN, &[]), model(OTHER, &[OTHER])], Some(8_300))
}

fn route() -> LocalRoute {
    LocalRoute::new(LocalSpec::shipped())
}

fn start(r: &mut LocalRoute, m: &Fake) -> Result<Prepared, NotPrepared> {
    r.prepare(m, false, &AtomicBool::new(false), &mut |_| {})
}

fn named(r: Result<Prepared, NotPrepared>) -> (Vec<String>, Vec<String>, bool) {
    match r {
        Err(NotPrepared::Refused(Failure::OtherLoaded {
            models,
            loads,
            can_unload,
            server,
            in_use,
        })) => {
            assert_eq!((server.as_str(), in_use), ("LM Studio", None));
            (
                models,
                loads.into_iter().map(|(_, i)| i).collect(),
                can_unload,
            )
        }
        other => panic!("{other:?}"),
    }
}

/// The card's pairs for these instance ids: each under the model that holds it now, else the
/// other model (and, in a doctored transcript, ours).
fn pairs(m: &Fake, instances: &[&str]) -> Loads {
    instances
        .iter()
        .map(|i| {
            let model = m
                .models
                .borrow()
                .iter()
                .find(|l| {
                    l["loaded_instances"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|x| x["id"] == *i))
                })
                .map_or(OTHER.to_string(), |l| {
                    l["key"].as_str().unwrap().to_string()
                });
            (model, i.to_string())
        })
        .collect()
}

fn press_pairs(
    r: &mut LocalRoute,
    m: &Fake,
    named: &Loads,
    stop: bool,
    in_use: Option<&str>,
) -> (Result<(), NotPrepared>, Vec<Step>) {
    let mut steps = vec![];
    let got = r.unload_others(
        m,
        named,
        false,
        &AtomicBool::new(stop),
        &mut |s| steps.push(s),
        &|_| in_use.map(str::to_string),
    );
    (got, steps)
}

fn press(
    r: &mut LocalRoute,
    m: &Fake,
    named: &[&str],
    stop: bool,
) -> (Result<(), NotPrepared>, Vec<Step>) {
    let named = pairs(m, named);
    press_pairs(r, m, &named, stop, None)
}

#[test]
fn a_loaded_copy_of_the_asked_model_is_used_as_it_is() {
    let m = Fake::new(vec![model(QWEN, &[]), model(COPY, &[COPY])], Some(8_300));
    let p = start(&mut route(), &m).unwrap();
    assert_eq!((p.model.as_str(), p.api_id.as_str()), (COPY, COPY));
    assert!(!p.own);
    assert_eq!(p.short, None);
    assert!(m.log().is_empty(), "{:?}", m.log());
}

#[test]
fn a_smaller_loaded_copy_says_so() {
    let mut copy = model(COPY, &[COPY]);
    copy["loaded_instances"][0]["config"]["context_length"] = json!(32768);
    let m = Fake::new(vec![model(QWEN, &[]), copy], Some(8_300));
    let p = start(&mut route(), &m).unwrap();
    assert_eq!(
        p.short,
        Some(Short {
            asked: 262_144,
            got: 32_768,
            cause: Cause::Loaded
        })
    );
}

#[test]
fn another_programs_load_in_the_way_is_named_and_nothing_is_run() {
    for (tool, can) in [(true, true), (false, false)] {
        let m = crowded();
        m.tool.set(tool);
        let (models, instances, can_unload) = named(start(&mut route(), &m));
        assert_eq!(models, [OTHER]);
        assert_eq!(instances, [OTHER]);
        assert_eq!(can_unload, can);
        assert!(m.log().is_empty(), "{:?}", m.log());
    }
}

#[test]
fn an_unknown_reading_beside_another_programs_load_is_never_a_fit() {
    let m = Fake::new(vec![model(QWEN, &[]), model(OTHER, &[OTHER])], None);
    let (models, _, can_unload) = named(start(&mut route(), &m));
    assert_eq!(models, [OTHER]);
    assert!(can_unload);
    assert!(m.log().is_empty(), "{:?}", m.log());
}

#[test]
fn an_unknown_reading_with_nothing_loaded_loads_as_before() {
    let m = Fake::new(vec![model(QWEN, &[])], None);
    start(&mut route(), &m).unwrap();
    assert_eq!(m.runs(), [format!("load {QWEN}")]);
}

#[test]
fn an_id_the_tool_could_read_as_an_option_is_never_offered_or_passed() {
    let long = "a".repeat(201);
    for bad in ["--all", "-a", "a b", "a\nb", "", long.as_str()] {
        // Known numbers and no usable id: the plain no-room card.
        let m = Fake::new(vec![model(QWEN, &[]), model(OTHER, &[bad])], Some(8_300));
        let mut r = route();
        assert!(
            matches!(
                start(&mut r, &m),
                Err(NotPrepared::Refused(Failure::NoFit { .. }))
            ),
            "{bad:?}"
        );
        // No numbers either: the model is named and no press is offered.
        m.free.set(None);
        let (models, instances, can_unload) = named(start(&mut r, &m));
        assert_eq!((models.len(), instances.len(), can_unload), (1, 0, false));
        // Even named (a doctored transcript), it never reaches the tool.
        press(&mut r, &m, &[bad], false).0.unwrap();
        assert!(m.runs().is_empty(), "{bad:?}: {:?}", m.runs());
    }
}

#[test]
fn at_most_eight_models_are_named_and_only_their_loads_offered() {
    let keys: Vec<String> = (0..10).map(|n| format!("acme/m{n}")).collect();
    let mut list = vec![model(QWEN, &[])];
    list.extend(keys.iter().map(|k| model(k, &[k])));
    let m = Fake::new(list, Some(8_300));
    let (models, instances, _) = named(start(&mut route(), &m));
    assert_eq!(models, keys[..8]);
    assert_eq!(instances, keys[..8]);
}

#[test]
fn the_press_unloads_what_the_card_named_under_the_lock_and_the_start_then_loads() {
    let m = crowded();
    let mut r = route();
    let (_, instances, _) = named(start(&mut r, &m));
    // A load that appeared after the card was drawn is never touched.
    m.models.borrow_mut().push(model("acme/later", &["later"]));
    let (got, steps) = press(&mut r, &m, &[&instances[0]], false);
    got.unwrap();
    assert_eq!(
        steps,
        [Step::Unloading {
            model: OTHER.into()
        }]
    );
    assert_eq!(m.log(), ["lock".to_string(), format!("unload {OTHER}")]);
    start(&mut r, &m).unwrap();
    assert_eq!(m.runs().last(), Some(&format!("load {QWEN}")));
    assert!(!m.runs().iter().any(|l| l.contains("later")));
}

#[test]
fn a_named_load_that_is_gone_is_skipped() {
    let m = crowded();
    m.models.borrow_mut()[1] = model(OTHER, &[]);
    press(&mut route(), &m, &[OTHER], false).0.unwrap();
    assert!(m.runs().is_empty(), "{:?}", m.runs());
}

#[test]
fn a_load_of_ours_is_never_unloaded_by_the_press() {
    let m = Fake::new(vec![model(QWEN, &[])], Some(30_000));
    let mut r = route();
    start(&mut r, &m).unwrap();
    let ours = r.ours().next().unwrap().to_string();
    press(&mut r, &m, &[&ours], false).0.unwrap();
    assert_eq!(m.runs(), [format!("load {QWEN}")]);
}

#[test]
fn an_unload_that_fails_or_runs_out_of_time_says_so_and_stops_there() {
    for ran in [Ran::Exited(1), Ran::TimedOut, Ran::NotStarted] {
        let m = Fake::new(
            vec![model(QWEN, &[]), model(OTHER, &["one", "two"])],
            Some(8_300),
        );
        m.unload.set(ran);
        let got = press(&mut route(), &m, &["one", "two"], false).0;
        assert_eq!(
            got,
            Err(NotPrepared::Refused(Failure::UnloadFailed {
                model: OTHER.into(),
                server: "LM Studio".into(),
                unloaded: vec![],
            }))
        );
        assert_eq!(m.runs(), ["unload one"], "no second try");
    }
}

#[test]
fn gaming_the_reservation_a_held_lock_no_tool_and_stop_unload_nothing() {
    let refused = |f| Err(NotPrepared::Refused(f));
    let reserved = Failure::GpuReserved {
        during_reply: false,
    };
    let check = |set: &dyn Fn(&Fake), stop: bool, want, locked: bool| {
        let m = crowded();
        set(&m);
        assert_eq!(press(&mut route(), &m, &[OTHER], stop).0, want);
        let log: &[&str] = if locked { &["lock"] } else { &[] };
        assert_eq!(m.log(), log);
    };
    check(
        &|m| m.gaming.set(true),
        false,
        refused(Failure::Gaming),
        false,
    );
    check(&|m| m.reserved.set(true), false, refused(reserved), false);
    check(
        &|m| m.lock_free.set(false),
        false,
        refused(Failure::GpuBusy),
        true,
    );
    check(
        &|m| m.tool.set(false),
        false,
        refused(Failure::ToolMissing {
            server: "LM Studio".into(),
        }),
        false,
    );
    check(&|_| {}, true, Err(NotPrepared::Stopped), false);
}

#[test]
fn an_instance_id_under_another_model_than_the_card_named_it_is_left_alone() {
    let m = Fake::new(
        vec![
            model(QWEN, &[]),
            model(OTHER, &["a"]),
            model("acme/second", &["work"]),
        ],
        Some(8_300),
    );
    // Both models and the id are on the card, but not this pair.
    let card: Loads = vec![
        (OTHER.into(), "work".into()),
        ("acme/second".into(), "gone".into()),
    ];
    press_pairs(&mut route(), &m, &card, false, None).0.unwrap();
    assert!(m.runs().is_empty(), "{:?}", m.runs());
}

#[test]
fn a_load_another_conversation_is_using_unloads_nothing() {
    let m = crowded();
    let card = pairs(&m, &[OTHER]);
    let (got, steps) = press_pairs(&mut route(), &m, &card, false, Some(OTHER));
    assert_eq!(
        got,
        Err(NotPrepared::Refused(Failure::OtherLoaded {
            models: vec![OTHER.into()],
            loads: card,
            can_unload: true,
            server: "LM Studio".into(),
            in_use: Some(OTHER.into()),
        }))
    );
    assert!(steps.is_empty());
    assert!(m.runs().is_empty(), "{:?}", m.runs());
}

#[test]
fn a_failure_part_way_says_which_models_did_unload() {
    let m = Fake::new(
        vec![
            model(QWEN, &[]),
            model(OTHER, &["a"]),
            model("acme/second", &["b"]),
        ],
        Some(8_300),
    );
    *m.fails.borrow_mut() = Some("b".into());
    assert_eq!(
        press(&mut route(), &m, &["a", "b"], false).0,
        Err(NotPrepared::Refused(Failure::UnloadFailed {
            model: "acme/second".into(),
            server: "LM Studio".into(),
            unloaded: vec![OTHER.into()],
        }))
    );
}

#[test]
fn a_load_too_small_to_make_room_is_never_blamed() {
    // 300 MiB of another program's beside 1,000 MiB free: unloading it can't help.
    let mut small = model("acme/embed", &["acme/embed"]);
    small["size_bytes"] = json!(314572800u64);
    let m = Fake::new(vec![model(QWEN, &[]), small.clone()], Some(1_000));
    let mut r = route();
    assert!(
        matches!(
            start(&mut r, &m),
            Err(NotPrepared::Refused(Failure::NoFit {
                free_mib: 1_000,
                ..
            }))
        ),
        "no card about it"
    );
    // A size the server doesn't say counts as one that could help.
    small.as_object_mut().unwrap().remove("size_bytes");
    let m = Fake::new(vec![model(QWEN, &[]), small], Some(1_000));
    assert_eq!(named(start(&mut route(), &m)).0, ["acme/embed"]);
    assert!(m.log().is_empty(), "{:?}", m.log());
}

#[test]
fn an_instance_id_that_looks_like_a_placeholder_is_passed_as_it_is() {
    let m = Fake::new(
        vec![model(QWEN, &[]), model(OTHER, &["{model}"])],
        Some(8_300),
    );
    press(&mut route(), &m, &["{model}"], false).0.unwrap();
    assert_eq!(m.runs(), ["unload {model}"]);
}
