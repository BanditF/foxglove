//! The Lighting page's wiring (#1696) against the hub's router, with a keyboard of the test's own.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::*;
use crate::foxglove::hub_lighting::preview::{self, Preview};
use crate::foxglove::hub_lighting::{words as w, Layers, LAYERS};
use crate::foxglove::hub_lights::{Desk, Wake};
use crate::foxglove::keyboard_settings as ks;
use crate::foxglove::lights_act::Acted;
use crate::foxglove::lights_draft::{self, Sent, ONE_TRIP};
use crate::foxglove::lights_page::{self as lp, Draft, Intent};
use crate::foxglove::{lights_palette as pal, palette_file};
use foxglove_link::protocol::RgbState;

const KEYBOARD: &str = "device.hid:keyboard";

struct State {
    view: lp::View,
    paused: bool,
    openable: bool,
    resumed: u32,
    acted: Vec<Intent>,
    /// What a keyboard change is answered with.
    answer: ks::Sending,
    result: Option<(String, ks::Outcome)>,
    last_read: Option<Instant>,
    /// The `not_before` of each read asked for.
    reads: Vec<Option<Instant>>,
    layers: Layers,
    /// Saving the settings fails.
    unsaved: bool,
    /// The left half's brightness in each report a preview was asked from.
    previewed: Vec<Option<u8>>,
}

#[derive(Clone)]
struct Fake(Arc<Mutex<State>>);

impl Fake {
    fn new() -> Fake {
        Fake(Arc::new(Mutex::new(State {
            view: lp::tests::sample(),
            paused: false,
            openable: false,
            resumed: 0,
            acted: Vec::new(),
            answer: ks::Sending::Started,
            result: Some(("Lights".into(), ks::Outcome::Done)),
            last_read: None,
            reads: Vec::new(),
            layers: Layers {
                colours: [[10, 20, 30]; LAYERS],
                names: vec![Some("Base".into()), Some("Nav".into())],
                current: None,
                sweep: false,
            },
            unsaved: false,
            previewed: Vec::new(),
        })))
    }

    fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        f(&mut self.0.lock().unwrap())
    }

    fn acted(&self) -> Vec<Intent> {
        self.with(|s| std::mem::take(&mut s.acted))
    }

    fn reads(&self) -> usize {
        self.with(|s| s.reads.len())
    }
}

impl Desk for Fake {
    fn view(&self) -> lp::View {
        self.with(|s| s.view.clone())
    }
    fn paused(&self) -> bool {
        self.with(|s| s.paused)
    }
    fn resume(&self) {
        self.with(|s| {
            s.paused = false;
            s.resumed += 1;
        });
    }
    fn preview(&self, rgb: Option<&RgbState>) -> Option<Preview> {
        self.with(|s| s.previewed.push(rgb.map(|r| r.left.brightness)));
        Some(preview::tests::sample(rgb.copied()))
    }
    fn openable(&self) -> bool {
        self.with(|s| s.openable)
    }
    fn windows_through(&self) -> bool {
        false
    }
    fn act(&self, intent: Intent, _view: &lp::View, draft: &mut Draft) -> Acted {
        self.with(|s| {
            s.acted.push(intent.clone());
            match lights_draft::change_of(&intent) {
                Some(change) => {
                    draft.sent = Some(Sent {
                        change,
                        at: Instant::now(),
                    });
                    Acted::Sent(s.answer.clone())
                }
                None => Acted::Done,
            }
        })
    }
    fn result(&self) -> Option<(String, ks::Outcome)> {
        self.with(|s| s.result.clone())
    }
    fn invoking(&self) -> bool {
        false
    }
    fn last_read(&self) -> Option<Instant> {
        self.with(|s| s.last_read)
    }
    fn sent_at(&self, _kind: ks::Kind, _now: Instant) -> Option<Instant> {
        None
    }
    fn read(&self, not_before: Option<Instant>, _wake: Wake) {
        self.with(|s| s.reads.push(not_before));
    }
    fn layers(&self) -> Option<Layers> {
        Some(self.with(|s| s.layers.clone()))
    }
    fn set_layer_colour(&self, layer: usize, colour: [u8; 3]) -> Result<(), String> {
        self.with(|s| {
            if s.unsaved {
                return Err("the disk is full".into());
            }
            s.layers.colours[layer] = colour;
            Ok(())
        })
    }
    fn set_sweep(&self, on: bool) -> Result<(), String> {
        self.with(|s| {
            if s.unsaved {
                return Err("the disk is full".into());
            }
            s.layers.sweep = on;
            Ok(())
        })
    }
}

/// A live link with `desk` as its keyboard, the first read ended and the page drawn.
fn page(desk: &Fake, grants: &[&str], facts: &foxglove_devices::facts::Facts) -> Rig {
    let mut rig = Rig::new(grants);
    rig.link = Link::new(Vec::new(), launch()).with_lights(Box::new(desk.clone()));
    rig.connect(facts);
    if desk.reads() > 0 {
        rig.link.lights_read();
        redraw(&mut rig, facts);
    }
    rig
}

fn granted() -> [&'static str; 2] {
    [GRANT, KEYBOARD]
}

fn redraw(rig: &mut Rig, facts: &foxglove_devices::facts::Facts) {
    rig.link.take_panels_stale();
    rig.link
        .refresh_panels(&facts.list(FACTS), STOPPED_NONE)
        .unwrap();
    rig.pump();
}

/// A control used in the hub; `Err` is the answer's words.
fn used(rig: &mut Rig, node: &str, kind: &str, value: Value) -> Result<(), String> {
    rig.link.writer_mut().clear();
    let event = json!({"jsonrpc":"2.0","id":50,"method":"ui.event","params":
        {"panel":"lighting","node":node,"kind":kind,"value":value}});
    rig.link.line(&event.to_string()).unwrap();
    let out = String::from_utf8(std::mem::take(rig.link.writer_mut())).unwrap();
    let answer: Value = out
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|v| v["id"] == 50)
        .expect("the event is answered");
    match answer["error"]["message"].as_str() {
        Some(why) => Err(why.to_string()),
        None => Ok(()),
    }
}

fn visibility(rig: &mut Rig, state: &str) {
    let told = json!({"jsonrpc":"2.0","method":"ui.visibility","params":
        {"panel":"lighting","state":state}});
    rig.link.line(&told.to_string()).unwrap();
}

/// The Lighting page as last sent.
fn lighting(rig: &Rig) -> String {
    let shown = rig.link.shown.as_ref().expect("panels");
    shown
        .iter()
        .find(|p| p["id"] == "lighting")
        .expect("the page")
        .to_string()
}

#[test]
fn each_control_asks_the_keyboard_for_what_it_says() {
    let desk = Fake::new();
    // A palette with effects of its own, so its pills are on the card.
    let harmony = palette_file::bundled()
        .iter()
        .find(|p| !pal::effects(p).is_empty())
        .expect("a palette with effects");
    desk.with(|s| s.view.palette.chosen = harmony.name.clone());
    let mut rig = page(&desk, &granted(), &board());
    assert!(
        lighting(&rig).contains("lt-brightness"),
        "{}",
        lighting(&rig)
    );
    let left = desk.with(|s| s.view.state.unwrap().left);
    let apply = |hue, sat, brightness| Intent::Apply {
        hue,
        sat,
        brightness,
    };
    let look = pal::effects(harmony)[0];
    let other = &palette_file::bundled()[1];
    let red = crate::foxglove::accent::hue_sat(255, 0, 0);
    for (node, kind, value, want) in [
        ("lt-on", "change", json!(false), Intent::Lights(false)),
        ("lt-turn-on", "click", Value::Null, Intent::Lights(true)),
        ("lt-turn-off", "click", Value::Null, Intent::Lights(false)),
        (
            "lt-effect",
            "change",
            json!(lp::EFFECTS[1]),
            Intent::Effect(1),
        ),
        (
            "lt-effect",
            "change",
            json!(pal::effect_label(look)),
            Intent::PaletteEffect(look),
        ),
        ("lt-speed", "change", json!(4), Intent::Speed(4)),
        // Each part of the colour is changed on the one already on its way.
        (
            "lt-brightness",
            "change",
            json!(40),
            apply(left.hue, left.sat, 40),
        ),
        ("lt-hue", "change", json!(100), apply(100, left.sat, 40)),
        ("lt-sat", "change", json!(50), apply(100, 50, 40)),
        (
            "lt-colour",
            "change",
            json!("#ff0000"),
            apply(red.0, red.1, 40),
        ),
        (
            "lt-palette",
            "change",
            json!(pal::short(other)),
            Intent::Palette(other.name.clone()),
        ),
        ("lt-stop-scene", "click", Value::Null, Intent::PaletteStop),
        ("lt-retry", "click", Value::Null, Intent::PaletteStop),
    ] {
        assert_eq!(used(&mut rig, node, kind, value), Ok(()), "{node}");
        assert_eq!(desk.acted(), [want], "{node}");
    }
    // On again, as the page draws a change on its way.
    assert_eq!(used(&mut rig, "lt-turn-on", "click", Value::Null), Ok(()));
    desk.acted();
    // The page's own control asks the keyboard for nothing.
    assert_eq!(used(&mut rig, "lt-custom", "change", json!(true)), Ok(()));
    redraw(&mut rig, &board());
    assert!(lighting(&rig).contains("lt-hue"));
    assert_eq!(desk.acted(), []);
}

#[test]
fn a_value_the_page_never_offered_is_refused() {
    let desk = Fake::new();
    let mut rig = page(&desk, &granted(), &board());
    for (node, kind, value) in [
        ("lt-effect", "change", json!("Disco")),
        ("lt-speed", "change", json!(0)),
        ("lt-brightness", "change", json!(101)),
        ("lt-hue", "change", json!("x")),
        ("lt-colour", "change", json!("red")),
        ("lt-palette", "change", json!("None such")),
        ("lt-nothing", "change", json!(1)),
    ] {
        assert_eq!(
            used(&mut rig, node, kind, value),
            Err(w::UNKNOWN_CONTROL.into()),
            "{node}"
        );
    }
    assert_eq!(
        used(&mut rig, "lt-retry", "click", Value::Null),
        Err(w::NOTHING_TO_RETRY.into())
    );
    assert_eq!(desk.acted(), []);
}

#[test]
fn a_refusal_says_why_and_what_to_do() {
    let off = |rig: &mut Rig| used(rig, "lt-on", "change", json!(false));

    let desk = Fake::new();
    let mut rig = page(&desk, &granted(), &board());
    desk.with(|s| s.answer = ks::Sending::Busy);
    assert_eq!(off(&mut rig), Err(w::BUSY.into()));
    desk.with(|s| s.answer = ks::Sending::Refused(ks::Outcome::NoKeyboard));
    assert_eq!(off(&mut rig), Err(w::REFUSED_AWAY.into()));
    desk.with(|s| s.view.controls = false);
    assert_eq!(off(&mut rig), Err(w::NO_CONTROL_LINE.into()));
    desk.acted();

    // Paused: only Resume does anything.
    desk.with(|s| {
        s.view.controls = true;
        s.paused = true;
    });
    assert_eq!(off(&mut rig), Err(w::REFUSED_PAUSED.into()));
    assert_eq!(used(&mut rig, "lt-resume", "click", Value::Null), Ok(()));
    assert_eq!(desk.with(|s| s.resumed), 1);
    assert_eq!(desk.acted(), []);

    // Another app has the lights.
    rig.link.hub.lights.set_other_app(Some("bandit-hud".into()));
    assert_eq!(off(&mut rig), Err(w::OTHER_APP_LINE.into()));
    redraw(&mut rig, &board());
    let drawn = lighting(&rig);
    assert!(drawn.contains(w::OTHER_APP), "{drawn}");
    assert!(!drawn.contains("bandit-hud"), "{drawn}");

    // The keyboard went.
    let facts = board();
    facts.set("keyboard.connected", Fact::Bool(false));
    rig.link.hub.lights.set_other_app(None);
    redraw(&mut rig, &facts);
    assert_eq!(off(&mut rig), Err(w::REFUSED_AWAY.into()));
    assert_eq!(desk.acted(), []);

    // The hub hasn't allowed the keyboard, and it can't be opened.
    let desk = Fake::new();
    let mut rig = page(&desk, &[GRANT], &board());
    assert_eq!(off(&mut rig), Err(w::NOT_ALLOWED_LINE.into()));
    desk.with(|s| s.openable = true);
    assert_eq!(off(&mut rig), Ok(()));
}

#[test]
fn a_module_that_is_not_live_takes_no_change() {
    let desk = Fake::new();
    let mut rig = page(&desk, &[], &board());
    assert!(!rig.link.live());
    assert!(used(&mut rig, "lt-on", "change", json!(false)).is_err());
    assert_eq!(desk.acted(), []);
}

#[test]
fn the_page_reads_when_shown_and_on_changes_and_stops_when_closed() {
    let facts = board();
    let desk = Fake::new();
    let mut rig = page(&desk, &granted(), &facts);
    // The keyboard being there asked for one read.
    assert_eq!(desk.reads(), 1);
    // Drawing again asks for none.
    redraw(&mut rig, &facts);
    assert_eq!(desk.reads(), 1);

    visibility(&mut rig, "visible");
    assert!(rig.link.take_panels_stale());
    assert_eq!(desk.reads(), 2);
    // One read at a time; whatever was asked meanwhile is one more.
    rig.link.lights_changed();
    rig.link.lights_changed();
    assert_eq!(desk.reads(), 2);
    rig.link.lights_read();
    assert_eq!(desk.reads(), 3);
    rig.link.lights_read();
    assert_eq!(desk.reads(), 3, "nothing repeats");

    visibility(&mut rig, "hidden");
    rig.link.lights_changed();
    assert_eq!(desk.reads(), 4, "hidden still follows changes");
    rig.link.lights_changed();
    visibility(&mut rig, "closed");
    rig.link.take_panels_stale();
    rig.link.lights_read();
    rig.link.lights_changed();
    assert_eq!(desk.reads(), 4, "closed asks for nothing");
    assert!(!rig.link.take_panels_stale());

    visibility(&mut rig, "visible");
    assert_eq!(desk.reads(), 5);
}

/// Sends brightness 40, then lets a read that had time to carry it end.
fn change_and_read(desk: &Fake, rig: &mut Rig, facts: &foxglove_devices::facts::Facts) {
    assert_eq!(used(rig, "lt-brightness", "change", json!(40)), Ok(()));
    redraw(rig, facts);
    assert!(!lighting(rig).contains("lt-result"));
    rig.link.lights_changed();
    desk.with(|s| s.last_read = Some(Instant::now() + ONE_TRIP + ONE_TRIP));
    rig.link.lights_read();
    redraw(rig, facts);
}

#[test]
fn a_change_that_failed_says_so_with_try_again() {
    let facts = board();
    let desk = Fake::new();
    let mut rig = page(&desk, &granted(), &facts);
    desk.with(|s| {
        s.result = Some((
            "Set colour".into(),
            ks::Outcome::Failed("the keyboard didn't answer".into()),
        ));
    });
    change_and_read(&desk, &mut rig, &facts);
    let shown = lighting(&rig);
    let why = ks::Outcome::Failed("the keyboard didn't answer".into()).words();
    assert!(shown.contains(&w::failed(&why)), "{shown}");
    assert!(shown.contains("lt-retry"));
    assert!(!rig.patches.is_empty());
    desk.acted();
    assert_eq!(used(&mut rig, "lt-retry", "click", Value::Null), Ok(()));
    assert!(matches!(
        desk.acted()[..],
        [Intent::Apply { brightness: 40, .. }]
    ));
    redraw(&mut rig, &facts);
    assert!(!lighting(&rig).contains("lt-result"), "a new try clears it");
}

#[test]
fn a_change_the_keyboard_took_leaves_no_line_and_one_it_did_not_says_it_went_back() {
    let facts = board();
    let desk = Fake::new();
    let mut rig = page(&desk, &granted(), &facts);
    change_and_read(&desk, &mut rig, &facts);
    let shown = lighting(&rig);
    assert!(
        shown.contains("lt-result") && shown.contains(w::NOT_KEPT),
        "{shown}"
    );

    let desk = Fake::new();
    let mut rig = page(&desk, &granted(), &facts);
    assert_eq!(used(&mut rig, "lt-brightness", "change", json!(40)), Ok(()));
    desk.with(|s| {
        let state = s.view.state.as_mut().unwrap();
        state.left.brightness = 40;
        s.last_read = Some(Instant::now() + ONE_TRIP + ONE_TRIP);
    });
    rig.link.lights_changed();
    rig.link.lights_read();
    redraw(&mut rig, &facts);
    assert!(!lighting(&rig).contains("lt-result"));
}

#[test]
fn a_read_too_soon_after_a_change_asks_for_one_later() {
    let facts = board();
    let desk = Fake::new();
    let mut rig = page(&desk, &granted(), &facts);
    assert_eq!(used(&mut rig, "lt-brightness", "change", json!(40)), Ok(()));
    rig.link.lights_changed();
    let (asked, not_before) = desk.with(|s| (s.reads.len(), *s.reads.last().unwrap()));
    assert!(not_before.is_some(), "not before the keyboard can answer");
    desk.with(|s| s.last_read = Some(Instant::now()));
    rig.link.lights_read();
    assert_eq!(desk.reads(), asked + 1);
    redraw(&mut rig, &facts);
    assert!(!lighting(&rig).contains("lt-result"), "not judged yet");
}

#[test]
fn the_layers_save_the_apps_settings_and_send_the_keyboard_nothing() {
    let facts = board();
    let desk = Fake::new();
    let mut rig = page(&desk, &granted(), &facts);
    let drawn = lighting(&rig);
    assert!(drawn.contains("Layer 1 · Nav"), "{drawn}");
    desk.acted();
    for (node, value) in [
        ("lt-layer-1", json!("#0a0B0c")),
        ("lt-layer-7", json!("#ff0000")),
        ("lt-sweep", json!(true)),
    ] {
        assert_eq!(used(&mut rig, node, "change", value), Ok(()), "{node}");
    }
    let layers = desk.with(|s| s.layers.clone());
    assert_eq!(layers.colours[1], [10, 11, 12]);
    assert_eq!(layers.colours[7], [255, 0, 0]);
    assert_eq!(layers.colours[0], [10, 20, 30]);
    assert!(layers.sweep);
    assert!(desk.acted().is_empty());
    redraw(&mut rig, &facts);
    let drawn = lighting(&rig);
    assert!(drawn.contains("#0a0b0c"), "{drawn}");

    for (node, value) in [
        ("lt-layer-8", json!("#000000")),
        ("lt-layer-01", json!("#000000")),
        ("lt-layer-0", json!("red")),
        ("lt-sweep", json!("on")),
    ] {
        let answer = used(&mut rig, node, "change", value);
        assert_eq!(answer, Err(w::UNKNOWN_CONTROL.into()), "{node}");
    }
    desk.with(|s| s.unsaved = true);
    let answer = used(&mut rig, "lt-layer-0", "change", json!("#000000"));
    assert_eq!(answer, Err(w::COLOUR_NOT_SAVED.into()));
    let answer = used(&mut rig, "lt-sweep", "change", json!(false));
    assert_eq!(answer, Err(w::SWEEP_NOT_SAVED.into()));
    desk.with(|s| {
        s.unsaved = false;
        s.paused = true;
    });
    let answer = used(&mut rig, "lt-sweep", "change", json!(false));
    assert_eq!(answer, Err(w::REFUSED_PAUSED.into()));
    assert!(desk.with(|s| s.layers.sweep));
}

#[test]
fn a_hub_from_1_8_is_sent_the_buttons_that_open_pages() {
    let desk = Fake::new();
    let rig = page(&desk, &granted(), &board());
    assert!(rig.link.hub.lights.hub_1_8);
    assert!(said(&rig.panels, "panel:lighting"), "{:?}", rig.panels);
}

#[test]
fn an_older_hub_is_sent_none() {
    let desk = Fake::new();
    let mut link = Link::new(Vec::new(), launch()).with_lights(Box::new(desk));
    link.start().unwrap();
    let first = String::from_utf8(std::mem::take(link.writer_mut())).unwrap();
    let hello: Value = serde_json::from_str(first.lines().next().unwrap()).unwrap();
    let reply = json!({"jsonrpc":"2.0","id":hello["id"],"result":
        {"hub":"1.7","app":"hideout","api":{},"granted":[GRANT, KEYBOARD]}});
    link.line(&reply.to_string()).unwrap();
    assert!(!link.hub.lights.hub_1_8);
    assert!(link.hub.lights.allowed);
}

#[test]
fn the_app_that_provides_the_lights_is_found() {
    let desk = Fake::new();
    let mut rig = page(&desk, &granted(), &board());
    rig.link
        .provided
        .insert("bandit-hud".into(), vec!["lights.*".into()]);
    rig.link.off = vec!["foxglove.lights"];
    assert_eq!(rig.link.lights_owner(), Some("bandit-hud".into()));
    rig.link.off = Vec::new();
    assert_eq!(rig.link.lights_owner(), None);
}

#[test]
fn the_key_preview_is_drawn_from_the_report_and_asks_the_keyboard_nothing() {
    let desk = Fake::new();
    let reported = desk.with(|s| s.view.state.unwrap().left.brightness);
    let mut rig = page(&desk, &granted(), &board());
    assert!(
        lighting(&rig).contains(preview::CANVAS),
        "{}",
        lighting(&rig)
    );
    // A change on its way is drawn on the controls, not on the keys: they are what was read.
    assert_eq!(used(&mut rig, "lt-brightness", "change", json!(40)), Ok(()));
    desk.acted();
    desk.with(|s| s.previewed.clear());
    redraw(&mut rig, &board());
    assert_eq!(desk.with(|s| s.previewed.clone()), [Some(reported)]);
    // A click on the drawing is no control: nothing is asked and nothing is drawn again.
    let reads = desk.reads();
    rig.link.take_panels_stale();
    assert_eq!(
        used(&mut rig, preview::CANVAS, "click", Value::Null),
        Ok(())
    );
    assert!(!rig.link.take_panels_stale());
    assert_eq!(desk.acted(), []);
    assert_eq!(desk.reads(), reads);
}
