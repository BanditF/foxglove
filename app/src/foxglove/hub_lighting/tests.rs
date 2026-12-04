//! One test per state of the slice 4 plan's table, the reading order, the panel caps and the
//! ids. No window, no keyboard: the page is a function of its view.

use std::collections::BTreeMap;

use foxglove_link::protocol::RgbHalf;
use hideout_contract::panel::{register, Register, LIMITS};
use serde_json::Value;

use super::*;
use crate::foxglove::lights_page::tests::sample;
use crate::foxglove::scene_looks::Kind;

/// The user's split keyboard, both halves on `effect` at `brightness`.
fn card(effect: u8, brightness: u8) -> lp::View {
    let mut card = sample();
    if let Some(s) = &mut card.state {
        let h = RgbHalf {
            effect,
            brightness,
            speed: 2,
            ..s.left
        };
        s.left = h;
        s.right = Some((h, 0));
    }
    card
}

fn view(card: lp::View) -> LightingView {
    LightingView {
        hub_1_8: true,
        connected: Some(true),
        name: Some("Eyelash Corne".into()),
        changes: true,
        card: Some(card),
        read: true,
        ..LightingView::default()
    }
}

/// Breathe at 68 % on both halves.
fn on() -> LightingView {
    view(card(1, 68))
}

fn off() -> LightingView {
    let mut v = on();
    if let Some(s) = v.card.as_mut().and_then(|c| c.state.as_mut()) {
        s.left.on = false;
        if let Some((r, _)) = &mut s.right {
            r.on = false;
        }
    }
    v.layers = Some(layers());
    v
}

fn missing() -> LightingView {
    view(card(1, 255))
}

fn right_behind() -> LightingView {
    let mut v = on();
    if let Some((_, age)) = v
        .card
        .as_mut()
        .and_then(|c| c.state.as_mut())
        .and_then(|s| s.right.as_mut())
    {
        *age = 8;
    }
    v
}

fn differ() -> LightingView {
    let mut v = on();
    if let Some((r, _)) = v
        .card
        .as_mut()
        .and_then(|c| c.state.as_mut())
        .and_then(|s| s.right.as_mut())
    {
        r.effect = 0;
        r.brightness = 40;
    }
    v
}

fn failed(f: Failure) -> LightingView {
    LightingView {
        failed: Some(f),
        ..on()
    }
}

fn old_firmware() -> LightingView {
    let mut v = on();
    if let Some(c) = &mut v.card {
        c.controls = false;
    }
    v
}

fn unreadable() -> LightingView {
    let mut v = on();
    if let Some(c) = &mut v.card {
        c.state = None;
    }
    v
}

fn read_only() -> LightingView {
    let mut v = on();
    if let Some(c) = &mut v.card {
        c.focus = Some(crate::foxglove::focus_ui::Focused {
            name: "Plank".into(),
            read_only: Some("Read-only over VIA".into()),
        });
    }
    v
}

fn paused(resumable: bool) -> LightingView {
    LightingView {
        paused: true,
        resumable,
        ..on()
    }
}

fn declined(hub_1_8: bool) -> LightingView {
    LightingView {
        declined: true,
        connected: None,
        hub_1_8,
        card: None,
        ..on()
    }
}

fn layers() -> Layers {
    let mut colours = [[0x7f, 0x7f, 0x7f]; LAYERS];
    colours[0] = [0x53, 0x53, 0x53];
    colours[1] = [0x50, 0x8c, 0x73];
    Layers {
        colours,
        names: vec![Some("Base".into()), Some("Nav".into()), None],
        current: Some(0),
        sweep: true,
    }
}

/// The page with the key preview of what its card reports.
fn previewed(mut v: LightingView) -> LightingView {
    let rgb = v.card.as_ref().and_then(|c| c.state);
    v.preview = Some(preview::tests::sample(rgb));
    v
}

fn right_unread() -> LightingView {
    let mut v = on();
    if let Some(s) = v.card.as_mut().and_then(|c| c.state.as_mut()) {
        s.right = None;
    }
    v
}

/// Every state, by the name the hub's vectors give it.
pub fn states() -> Vec<(&'static str, LightingView)> {
    let waiting = LightingView {
        hub_1_8: true,
        ..LightingView::default()
    };
    let absent = LightingView {
        connected: Some(false),
        ..on()
    };
    vec![
        ("waiting", waiting),
        ("keyboard absent", absent),
        (
            "on",
            LightingView {
                layers: Some(layers()),
                ..on()
            },
        ),
        ("off", off()),
        ("reading missing", missing()),
        (
            "reading missing, older hub",
            LightingView {
                hub_1_8: false,
                ..missing()
            },
        ),
        ("right half behind", right_behind()),
        ("halves differ", differ()),
        (
            "write failed",
            failed(Failure::Failed("the keyboard didn't answer".into())),
        ),
        ("keyboard went back", failed(Failure::WentBack)),
        ("own colours", view(card(2, 68))),
        (
            "custom colour",
            LightingView {
                custom_open: true,
                ..on()
            },
        ),
        ("old firmware", old_firmware()),
        ("lights not reported", unreadable()),
        ("shown, not changed here", read_only()),
        (
            "Windows holds, through",
            LightingView {
                windows: Some(Windows::Through),
                ..on()
            },
        ),
        (
            "Windows holds, after",
            LightingView {
                windows: Some(Windows::After),
                ..on()
            },
        ),
        (
            "scene draws",
            LightingView {
                scene: true,
                ..on()
            },
        ),
        (
            "another app",
            LightingView {
                other_app: Some("bandit-hud".into()),
                ..on()
            },
        ),
        ("paused", paused(true)),
        ("paused, resume from the tray", paused(false)),
        ("declined", declined(true)),
        ("declined, older hub", declined(false)),
        ("key preview, a still colour", previewed(view(card(0, 68)))),
        ("key preview, a moving effect", previewed(view(card(3, 68)))),
        ("key preview, lights off", previewed(off())),
        (
            "key preview, right half not read",
            previewed(right_unread()),
        ),
        ("key preview, nothing read", previewed(unreadable())),
    ]
}

/// Every node, in reading order.
fn nodes(tree: &Value) -> Vec<&Value> {
    let mut out = vec![tree];
    for k in tree["children"].as_array().into_iter().flatten() {
        out.extend(nodes(k));
    }
    out
}

fn find<'a>(tree: &'a Value, id: &str) -> Option<&'a Value> {
    nodes(tree).into_iter().find(|n| n["id"] == id)
}

fn ids(tree: &Value) -> Vec<String> {
    nodes(tree)
        .iter()
        .map(|n| n["id"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// A node's own words: its text, value or label.
fn said(tree: &Value, id: &str) -> String {
    let n = find(tree, id).unwrap_or_else(|| panic!("no {id} in {:?}", ids(tree)));
    let keys: &[&str] = match n["type"].as_str() {
        Some("value") => &["value"],
        Some("label") => &["text"],
        Some("section") => &["title"],
        _ => &["label"],
    };
    keys.iter()
        .find_map(|k| n["props"][*k].as_str())
        .unwrap_or_default()
        .to_string()
}

fn state(tree: &Value) -> (String, String) {
    let n = find(tree, "lt-state").expect("lt-state");
    assert_eq!(n["props"]["live"], true, "changes are announced");
    (
        said(tree, "lt-state"),
        n["props"]["tone"].as_str().unwrap().into(),
    )
}

/// The ids of the things a person can use.
fn controls_of(tree: &Value) -> Vec<String> {
    nodes(tree)
        .iter()
        .filter(|n| {
            ["button", "toggle", "slider", "choice", "color"]
                .contains(&n["type"].as_str().unwrap_or_default())
        })
        .map(|n| n["id"].as_str().unwrap().to_string())
        .collect()
}

/// A state with a state line, a sentence and at most one button.
#[track_caller]
fn only_says(v: &LightingView, value: &str, tone: &str, line: &str, buttons: &[&str]) {
    let t = tree(v);
    assert_eq!(state(&t), (value.to_string(), tone.to_string()));
    assert_eq!(said(&t, "lt-why"), line);
    assert_eq!(controls_of(&t), buttons);
    assert!(find(&t, "lt-intro").is_none());
}

fn named_state(name: &str) -> LightingView {
    states()
        .into_iter()
        .find(|(n, _)| *n == name)
        .expect("state")
        .1
}

#[test]
fn waiting_for_the_first_report() {
    let line = "This page updates once the keyboard reports.";
    only_says(
        &named_state("waiting"),
        "Waiting for the keyboard",
        "neutral",
        line,
        &[],
    );
    // Connected, but the lights haven't been asked for yet.
    let mut v = unreadable();
    v.read = false;
    only_says(&v, "Waiting for the keyboard", "neutral", line, &[]);
}

#[test]
fn an_absent_keyboard_shows_nothing_stale() {
    let v = named_state("keyboard absent");
    only_says(&v, "Not connected", "off", "Turn it on or plug it in.", &[]);
    let text = tree(&v).to_string();
    assert!(!text.contains("68") && !text.contains("Breathe"), "{text}");
}

#[test]
fn lights_on_show_every_control_in_reading_order() {
    let v = named_state("on");
    let t = tree(&v);
    assert_eq!(
        state(&t),
        ("Breathe · 68 %".to_string(), "active".to_string())
    );
    assert_eq!(
        said(&t, "lt-intro"),
        "Changes show on the keyboard at once."
    );
    assert_eq!(said(&t, "lt-halves"), "Both halves match.");
    assert_eq!(said(&t, "lt-keyboard"), "Keyboard: Eyelash Corne");
    assert_eq!(
        controls_of(&t),
        [
            "lt-on",
            "lt-effect",
            "lt-brightness",
            "lt-speed",
            "lt-colour",
            "lt-custom",
            "lt-palette",
            "lt-layer-0",
            "lt-layer-1",
            "lt-layer-2",
            "lt-layer-3",
            "lt-layer-4",
            "lt-layer-5",
            "lt-layer-6",
            "lt-layer-7",
            "lt-sweep",
            "lt-more"
        ]
    );
    let order = ids(&t);
    let at = |id: &str| order.iter().position(|i| i == id).expect("node");
    assert!(at("lt-intro") < at("lt-state"));
    assert!(at("lt-state") < at("lt-halves"));
    assert!(at("lt-halves") < at("lt-keyboard"));
    assert!(at("lt-keyboard") < at("lt-layers"));
    assert!(at("lt-layers") < at("lt-more"));

    let on = find(&t, "lt-on").unwrap();
    assert_eq!(said(&t, "lt-on"), "Lights");
    assert_eq!(on["props"]["value"], true);
    let effect = &find(&t, "lt-effect").unwrap()["props"];
    assert_eq!(effect["label"], "Effect");
    assert_eq!(effect["value"], "Breathe");
    assert_eq!(
        effect["options"],
        serde_json::json!(["Solid", "Breathe", "Spectrum", "Swirl"]),
        "Bandit offers no palette effects"
    );
    for (id, label, value, min, max, suffix) in [
        ("lt-brightness", "Brightness", 68.0, 0.0, 100.0, " %"),
        ("lt-speed", "Speed", 2.0, 1.0, 5.0, " of 5"),
    ] {
        assert_eq!(
            find(&t, id).unwrap()["props"],
            serde_json::json!({"label": label, "value": value, "min": min, "max": max,
                "step": 1.0, "suffix": suffix, "commit": "release"})
        );
    }
    let colour = &find(&t, "lt-colour").unwrap()["props"];
    assert_eq!(colour["label"], "Colour");
    assert_eq!(colour["picker"], false);
    assert_eq!(colour["value"], "#f08a3c", "the swatch it is");
    let names: Vec<&str> = colour["swatches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Bandit orange",
            "Ember",
            "Amber",
            "Pine",
            "Steel blue",
            "White"
        ]
    );
    assert_eq!(said(&t, "lt-custom"), "Custom colour");
    assert_eq!(
        said(&t, "lt-palette-help"),
        "Picks the colours the swatches and palette effects use."
    );
    assert_eq!(said(&t, "lt-more"), "More in Foxglove settings");
}

#[test]
fn a_steady_effect_has_no_speed() {
    let t = tree(&view(card(0, 80)));
    assert!(find(&t, "lt-speed").is_none());
    assert!(find(&t, "lt-brightness").is_some());
}

#[test]
fn lights_off_offer_the_switch_and_the_layers() {
    let t = tree(&named_state("off"));
    assert_eq!(state(&t), ("Off".to_string(), "off".to_string()));
    assert_eq!(said(&t, "lt-why"), "The keyboard's lights are off.");
    assert_eq!(find(&t, "lt-on").unwrap()["props"]["value"], false);
    let controls = controls_of(&t);
    assert_eq!(controls[0], "lt-on");
    assert!(controls[1].starts_with("lt-layer-"), "{controls:?}");
    assert!(find(&t, "lt-halves").is_none(), "{t}");
}

#[test]
fn a_missing_reading_is_never_a_number() {
    let t = tree(&missing());
    assert_eq!(state(&t).0, "Breathe");
    let slider = &find(&t, "lt-brightness").unwrap()["props"];
    assert!(slider.get("value").is_none(), "{slider}");
    // A hub before 1.8 would draw that at the minimum: it gets the words.
    let t = tree(&named_state("reading missing, older hub"));
    assert!(find(&t, "lt-brightness").is_none());
    assert_eq!(
        said(&t, "lt-brightness-missing"),
        "Brightness: not reported yet"
    );
}

#[test]
fn a_right_half_behind_says_when_it_was_read() {
    let t = tree(&right_behind());
    assert_eq!(said(&t, "lt-halves"), "Right half: last read 8 s ago");
    assert!(find(&t, "lt-brightness").is_some());
    let mut v = on();
    if let Some(s) = v.card.as_mut().and_then(|c| c.state.as_mut()) {
        s.right = None;
    }
    assert_eq!(said(&tree(&v), "lt-halves"), "Right half: not read yet");
}

#[test]
fn differing_halves_are_both_named() {
    let t = tree(&differ());
    assert_eq!(
        said(&t, "lt-halves"),
        "Left: Breathe · 68 %. Right: Solid · 40 %."
    );
    let mut v = on();
    if let Some((r, _)) = v
        .card
        .as_mut()
        .and_then(|c| c.state.as_mut())
        .and_then(|s| s.right.as_mut())
    {
        r.hue = 200;
    }
    assert_eq!(
        said(&tree(&v), "lt-halves"),
        "Both halves show different colours."
    );
}

#[test]
fn a_one_piece_board_has_no_halves_line() {
    let mut v = on();
    if let Some(c) = &mut v.card {
        c.parts = crate::foxglove::fixtures::second_desk::board().parts();
    }
    assert!(find(&tree(&v), "lt-halves").is_none());
}

#[test]
fn a_failed_write_keeps_the_state_and_offers_another_try() {
    let t = tree(&named_state("write failed"));
    assert_eq!(state(&t).0, "Breathe · 68 %");
    assert_eq!(
        said(&t, "lt-result"),
        "Couldn't change the lights: the keyboard didn't answer."
    );
    let result = &find(&t, "lt-result").unwrap()["props"];
    assert_eq!(
        (&result["tone"], &result["live"]),
        (&"attention".into(), &true.into())
    );
    assert_eq!(said(&t, "lt-retry"), "Try again");
    assert_eq!(
        find(&t, "lt-retry").unwrap()["props"]["focus_after"],
        "lt-result"
    );
}

#[test]
fn a_change_the_keyboard_dropped_says_what_it_shows() {
    let t = tree(&named_state("keyboard went back"));
    assert_eq!(
        said(&t, "lt-result"),
        "The keyboard didn't keep that change. It shows Breathe · 68 % again."
    );
    assert!(find(&t, "lt-retry").is_some());
    let t = tree(&LightingView {
        failed: Some(Failure::WentBack),
        ..off()
    });
    assert_eq!(
        said(&t, "lt-result"),
        "The keyboard didn't keep that change. It shows its lights off again."
    );
}

#[test]
fn an_effect_with_its_own_colours_has_no_colour_row() {
    let t = tree(&named_state("own colours"));
    assert_eq!(
        said(&t, "lt-colour-own"),
        "Spectrum makes its own colours. Brightness and speed still apply."
    );
    for id in ["lt-colour", "lt-custom", "lt-hue", "lt-sat"] {
        assert!(find(&t, id).is_none(), "{id}");
    }
}

#[test]
fn a_custom_colour_adds_hue_and_saturation() {
    let t = tree(&named_state("custom colour"));
    assert_eq!(find(&t, "lt-hue").unwrap()["props"]["suffix"], "°");
    assert_eq!(find(&t, "lt-hue").unwrap()["props"]["value"], 26.0);
    assert_eq!(said(&t, "lt-sat"), "Saturation");
    assert!(find(&tree(&on()), "lt-hue").is_none());
}

#[test]
fn a_palette_offers_its_swatches_and_effects() {
    let mut c = card(1, 68);
    let harmony = palette_file::bundled()
        .iter()
        .find(|p| !pal::effects(p).is_empty())
        .expect("a harmony palette");
    c.palette.chosen = harmony.name.clone();
    c.palette.running = Some(Kind::TwoTone);
    let t = tree(&view(c));
    assert_eq!(state(&t).0, "Two-tone · 68 %");
    let effect = &find(&t, "lt-effect").unwrap()["props"];
    assert_eq!(effect["value"], "Two-tone");
    let options = effect["options"].as_array().unwrap();
    assert!(options.contains(&"Slow sweep".into()), "{options:?}");
    let swatches = find(&t, "lt-colour").unwrap()["props"]["swatches"]
        .as_array()
        .unwrap()
        .len();
    assert!(swatches > lp::SWATCHES.len());
    assert_eq!(
        find(&t, "lt-palette").unwrap()["props"]["value"],
        pal::short(harmony)
    );
}

#[test]
fn firmware_without_lighting_control_says_what_adds_it() {
    only_says(
        &old_firmware(),
        "Can't change these lights",
        "attention",
        "This keyboard's firmware has no lighting control Foxglove can use. Updating its \
         firmware adds it.",
        &[OPEN_KEYBOARD],
    );
    assert_eq!(
        said(&tree(&old_firmware()), OPEN_KEYBOARD),
        "Open Foxglove settings"
    );
}

#[test]
fn lights_nobody_reports_can_still_be_changed() {
    let t = tree(&unreadable());
    assert_eq!(
        state(&t),
        ("Lights not reported".to_string(), "neutral".to_string())
    );
    assert_eq!(
        said(&t, "lt-why"),
        "This keyboard's firmware doesn't report its lights. Changes still go to it."
    );
    // No switch that would claim on or off.
    assert!(find(&t, "lt-on").is_none());
    assert_eq!(said(&t, "lt-turn-on"), "Turn lights on");
    assert_eq!(said(&t, "lt-turn-off"), "Turn lights off");
    assert!(find(&t, "lt-effect").unwrap()["props"]
        .get("value")
        .is_none());
    for id in ["lt-brightness", "lt-speed"] {
        assert!(
            find(&t, id).unwrap()["props"].get("value").is_none(),
            "{id}"
        );
    }
    assert!(find(&t, "lt-colour").unwrap()["props"]
        .get("value")
        .is_none());
}

#[test]
fn a_keyboard_foxglove_cant_change_sends_to_settings() {
    let line = "Foxglove can't change this keyboard's lights from Hideout yet. \
        Open Foxglove settings to change them.";
    only_says(
        &read_only(),
        "Not changed here",
        "neutral",
        line,
        &[OPEN_LIGHTS],
    );
    // What the app registers until the writes are wired.
    only_says(
        &LightingView::facts(Some(true), None),
        "Not changed here",
        "neutral",
        line,
        &[OPEN_LIGHTS],
    );
}

#[test]
fn windows_holding_the_lights_says_when_changes_show() {
    for (name, line) in [
        (
            "Windows holds, through",
            "Windows Dynamic Lighting is drawing the lights. Your changes show through it.",
        ),
        (
            "Windows holds, after",
            "Windows Dynamic Lighting is drawing the lights. Your changes show when it lets go.",
        ),
    ] {
        let t = tree(&named_state(name));
        assert_eq!(said(&t, "lt-windows"), line);
        assert!(find(&t, "lt-brightness").is_some());
    }
}

#[test]
fn a_running_scene_can_be_stopped() {
    let t = tree(&named_state("scene draws"));
    assert_eq!(
        said(&t, "lt-scene"),
        "A Foxglove scene is drawing the lights. Your change shows when it stops."
    );
    assert_eq!(said(&t, "lt-stop-scene"), "Stop scene");
    assert!(find(&t, "lt-brightness").is_some());
}

#[test]
fn another_app_with_the_lights_points_at_apps_and_shows_no_id() {
    let line = "Another app in Hideout changes the keyboard's lights now. Change them in that app.";
    let mut v = named_state("another app");
    only_says(
        &v,
        "Another app has the lights",
        "neutral",
        line,
        &["lt-apps"],
    );
    let t = tree(&v);
    assert_eq!(find(&t, "lt-apps").unwrap()["props"]["opens"], "apps");
    assert!(!t.to_string().contains("bandit-hud"), "{t}");
    // An older hub refuses the whole panel for `opens: "apps"`.
    v.hub_1_8 = false;
    only_says(&v, "Another app has the lights", "neutral", line, &[]);
    assert!(!tree(&v).to_string().contains("bandit-hud"));
}

#[test]
fn paused_shows_the_lights_and_changes_nothing() {
    let line = "Foxglove is paused, so it isn't changing the lights.";
    let t = tree(&paused(true));
    assert_eq!(state(&t).0, "Breathe · 68 %");
    assert_eq!(said(&t, "lt-why"), line);
    assert_eq!(controls_of(&t), ["lt-resume"]);
    assert_eq!(said(&t, "lt-resume"), "Resume Foxglove");
    let t = tree(&paused(false));
    assert!(controls_of(&t).is_empty());
    assert_eq!(
        said(&t, "lt-resume-help"),
        "Resume Foxglove from its tray menu."
    );
}

#[test]
fn a_keyboard_hideout_has_not_allowed_points_at_apps() {
    let line = "Hideout hasn't let Foxglove use the keyboard. Press Allow on Foxglove in Apps.";
    only_says(
        &declined(true),
        "Not allowed",
        "attention",
        line,
        &["lt-apps"],
    );
    let t = tree(&declined(true));
    assert_eq!(find(&t, "lt-apps").unwrap()["props"]["opens"], "apps");
    // An older hub refuses the whole panel for `opens: "apps"`.
    only_says(&declined(false), "Not allowed", "attention", line, &[]);
}

#[test]
fn layers_are_named_and_mark_the_one_held() {
    let t = tree(&named_state("on"));
    assert_eq!(said(&t, "lt-layer-0"), "Layer 0 · Base (now)");
    assert_eq!(said(&t, "lt-layer-1"), "Layer 1 · Nav");
    assert_eq!(said(&t, "lt-layer-2"), "Layer 2");
    assert_eq!(said(&t, "lt-layer-7"), "Layers 7 and up");
    let one = &find(&t, "lt-layer-1").unwrap()["props"];
    // Each picker is announced by its own visible line, and no two alike.
    let mut names = std::collections::BTreeSet::new();
    for i in 0..LAYERS {
        let id = format!("lt-layer-{i}");
        let props = &find(&t, &id).unwrap()["props"];
        assert_eq!(props["name"], props["label"], "{id}");
        let name = props["name"].as_str().unwrap().to_string();
        assert!(names.insert(name), "{id}");
    }
    assert_eq!(one["value"], "#508c73");
    assert!(one.get("picker").is_none(), "layer colours keep the picker");
    assert_eq!(said(&t, "lt-sweep"), "Sweep on layer change");
    assert_eq!(said(&t, "lt-sweep-help"), "Shows while a scene runs.");
    let mut l = layers();
    l.current = Some(9);
    l.names = vec![Some("A very long layer name that goes on".into())];
    let t = tree(&LightingView {
        layers: Some(l),
        ..on()
    });
    assert_eq!(said(&t, "lt-layer-7"), "Layers 7 and up (now)");
    assert!(said(&t, "lt-layer-0").chars().count() <= 40);
    // A name is the keyboard's text: shown as one plain line.
    let mut l = layers();
    l.current = Some(7);
    l.names = vec![Some("Na\nv\u{202e} **x**".into()), Some(" \t ".into())];
    l.names.resize(LAYERS, Some("Last".into()));
    let t = tree(&LightingView {
        layers: Some(l),
        ..on()
    });
    assert_eq!(said(&t, "lt-layer-0"), "Layer 0 · Na v **x**");
    assert_eq!(said(&t, "lt-layer-1"), "Layer 1");
    assert_eq!(said(&t, "lt-layer-7"), "Layers 7 and up (now)");
    // A hub before 1.8 draws no words for a colour: they come first.
    let t = tree(&LightingView {
        layers: Some(layers()),
        hub_1_8: false,
        ..on()
    });
    for i in 0..LAYERS {
        let id = format!("lt-layer-{i}");
        assert_eq!(said(&t, &format!("{id}-label")), said(&t, &id));
    }
    // No colours known to change: no section.
    assert!(find(&tree(&on()), "lt-layers").is_none());
}

#[test]
fn hubs_from_1_8_take_the_new_props() {
    for v in ["1.8", "1.10", "2.0", "1.8.1"] {
        assert!(hub_takes_1_8(v), "{v}");
    }
    for v in ["1.7", "1.0", "0.9", "", "1", "new"] {
        assert!(!hub_takes_1_8(v), "{v}");
    }
}

#[test]
fn an_older_hub_gets_nothing_it_would_refuse_or_draw_at_the_minimum() {
    for (name, mut v) in states() {
        v.hub_1_8 = false;
        for n in nodes(&tree(&v)) {
            assert!(n["props"].get("opens").is_none(), "{name}: {n}");
            if n["type"] == "slider" {
                assert!(n["props"]["value"].is_number(), "{name}: {n}");
            }
        }
    }
}

#[test]
fn an_older_hub_gets_every_colour_with_its_words_and_never_an_unknown_one() {
    for (name, mut v) in states() {
        v.hub_1_8 = false;
        v.layers = v.layers.or_else(|| Some(layers()));
        let t = tree(&v);
        let all = nodes(&t);
        for (i, n) in all.iter().enumerate() {
            if n["type"] != "color" {
                continue;
            }
            assert!(n["props"]["value"].is_string(), "{name}: {n}");
            let id = format!("{}-label", n["id"].as_str().unwrap());
            assert_eq!(all[i - 1]["id"], id.as_str(), "{name}");
            assert_eq!(said(&t, &id), said(&t, n["id"].as_str().unwrap()), "{name}");
        }
    }
    let mut unknown = unreadable();
    unknown.read = true;
    unknown.hub_1_8 = false;
    let t = tree(&unknown);
    assert!(find(&t, "lt-colour").is_none());
    assert_eq!(said(&t, "lt-colour-missing"), "Colour: not reported yet");
    // From 1.8 the control words itself.
    unknown.hub_1_8 = true;
    let t = tree(&unknown);
    assert!(find(&t, "lt-colour").is_some_and(|c| c["props"].get("value").is_none()));
    assert!(find(&t, "lt-colour-label").is_none());
}

#[test]
fn another_try_is_offered_only_where_it_could_work() {
    let failed = Some(Failure::Failed("the keyboard didn't answer".into()));
    for (name, mut v) in states() {
        v.failed.clone_from(&failed);
        let t = tree(&v);
        let blocked = v.paused || find(&t, "lt-effect").is_none() && find(&t, "lt-on").is_none();
        if blocked {
            assert!(find(&t, "lt-retry").is_none(), "{name}");
        }
    }
    let t = tree(&LightingView {
        failed,
        ..paused(true)
    });
    assert_eq!(
        said(&t, "lt-result"),
        "Couldn't change the lights: the keyboard didn't answer."
    );
    assert_eq!(controls_of(&t), ["lt-resume"]);
}

#[test]
fn every_state_passes_the_panel_checks() {
    for (name, v) in states() {
        let (ok, rejected) = register(
            &Register {
                instance: "x".into(),
                panels: vec![panel(&v)],
            },
            Some(&[PANEL.to_string()]),
            &LIMITS,
        );
        assert!(rejected.is_empty(), "{name}: {rejected:?}");
        assert_eq!(ok.len(), 1, "{name}");
        let t = tree(&v);
        let mut seen = ids(&t);
        let n = seen.len();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), n, "{name}: ids are unique");
        assert!(
            seen.iter().all(|i| i.starts_with("lt-")),
            "{name}: {seen:?}"
        );
        let text = t.to_string().to_lowercase();
        for word in ["module", "hash", "grant", "permission"] {
            assert!(!text.contains(word), "{name}: {word}");
        }
    }
}

#[test]
fn an_id_is_always_the_same_control_and_a_new_reading_is_a_patch() {
    let mut kinds: BTreeMap<String, String> = BTreeMap::new();
    for (name, v) in states() {
        for n in nodes(&tree(&v)) {
            let id = n["id"].as_str().unwrap().to_string();
            let kind = n["type"].as_str().unwrap().to_string();
            let first = kinds.entry(id.clone()).or_insert_with(|| kind.clone());
            assert_eq!(*first, kind, "{name}: {id}");
        }
    }
    let mut brighter = card(1, 90);
    if let Some(s) = &mut brighter.state {
        s.left.hue = 200;
    }
    let ops = foxglove_plugin::ui::diff(&tree(&on()), &tree(&view(brighter))).expect("a patch");
    assert!(!ops.is_empty());
    assert!(
        foxglove_plugin::ui::diff(&tree(&on()), &tree(&missing())).is_some(),
        "a reading that goes missing is a patch on a 1.8 hub"
    );
}

#[test]
fn the_key_preview_sits_above_the_keyboard_on_hubs_from_1_8() {
    let v = previewed(on());
    let seen = ids(&tree(&v));
    let at = |id: &str| seen.iter().position(|i| i == id);
    assert!(at(preview::CANVAS) > at("lt-state"));
    assert!(at(preview::CANVAS) < at(preview::LINE));
    assert!(at(preview::LINE) < at("lt-keyboard"));
    let older = LightingView {
        hub_1_8: false,
        ..v.clone()
    };
    assert!(find(&tree(&older), preview::CANVAS).is_none());
    let paused = LightingView { paused: true, ..v };
    assert!(find(&tree(&paused), preview::CANVAS).is_none());
}
