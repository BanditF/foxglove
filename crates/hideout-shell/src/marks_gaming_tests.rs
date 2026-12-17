// SPDX-License-Identifier: MIT
//! The tray's Gaming mode words (gaming v2, ux-plan-gaming-tray.md): the plan's 11-row truth
//! table, every string exact, window-free. Each row feeds the facts the hub publishes
//! (`hub.gaming`, `hub.gaming.why`, `hub.gaming.games`) and reads what the tray and the strip say.

use crate::marks::{
    fit_tip, not_gaming_click, set_not_gaming_setter, GamingItem, Marks, GAMING_CANT_CHECK,
    GAMING_CHECKING, GAMING_LABEL, GAMING_SET_ASIDE, NOT_GAMING_LABEL, NO_HUB_NOT_GAMING, TIP_MAX,
    TOLD,
};
use serde_json::{json, Value};

const T: &str = "Escape from Tarkov";

/// The facts of one state, in the order the hub publishes them.
fn marks(on: bool, why: Option<&str>, check: &str, running: &[&str], aside: &[&str]) -> Marks {
    let mut m = Marks::default();
    m.fact("hub.gaming", &json!(on));
    m.fact("hub.gaming.why", &why.map_or(Value::Null, |w| json!(w)));
    m.fact(
        "hub.gaming.games",
        &json!({"check": check, "running": running, "set_aside": aside}),
    );
    m
}

/// One row of the plan's table: the facts, and what each place says.
struct Row {
    n: u8,
    m: Marks,
    item: &'static str,
    checked: bool,
    shown: bool,
    strip: Option<&'static str>,
    suffix: Option<&'static str>,
    /// `hideout --gaming`'s line.
    line: &'static str,
}

fn rows() -> Vec<Row> {
    let on_you = "Gaming mode: turned on by you";
    let tip_you = " \u{b7} Gaming mode is on (turned on by you)";
    let mut v = vec![
        Row {
            n: 1,
            m: marks(false, None, "ok", &[], &[]),
            item: "Gaming mode",
            checked: false,
            shown: false,
            strip: None,
            suffix: None,
            line: "off",
        },
        Row {
            n: 2,
            m: marks(false, Some("keyboard"), "ok", &[], &[]),
            item: "Gaming mode",
            checked: false,
            shown: false,
            strip: None,
            suffix: None,
            line: "off (keyboard game layer is on; it pauses nothing)",
        },
        Row {
            n: 3,
            m: marks(true, Some("toggle"), "ok", &[], &[]),
            item: on_you,
            checked: true,
            shown: false,
            strip: Some(on_you),
            suffix: Some(tip_you),
            line: "on (you turned it on)",
        },
        Row {
            n: 4,
            m: marks(true, Some("game"), "ok", &[T], &[]),
            item: "Gaming mode: Escape from Tarkov is running",
            checked: true,
            shown: true,
            strip: Some("Gaming mode: Escape from Tarkov is running"),
            suffix: Some(" \u{b7} Gaming mode is on (Escape from Tarkov is running)"),
            line: "on (Escape from Tarkov is running)",
        },
        Row {
            n: 5,
            m: marks(true, Some("toggle"), "ok", &[T], &[]),
            item: on_you,
            checked: true,
            shown: false,
            strip: Some(on_you),
            suffix: Some(tip_you),
            line: "on (you turned it on; Escape from Tarkov is running)",
        },
        Row {
            n: 6,
            m: marks(false, Some("not_gaming"), "ok", &[], &[T]),
            item: "Gaming mode: off, you said you're not gaming",
            checked: false,
            shown: false,
            strip: None,
            suffix: None,
            line: "off (you said you're not gaming; Escape from Tarkov stays set aside until it closes)",
        },
        Row {
            n: 7,
            m: marks(true, Some("game"), "ok", &[T, "Rust"], &[]),
            item: "Gaming mode: Escape from Tarkov and Rust are running",
            checked: true,
            shown: true,
            strip: Some("Gaming mode: Escape from Tarkov and Rust are running"),
            suffix: Some(" \u{b7} Gaming mode is on (Escape from Tarkov and Rust are running)"),
            line: "on (Escape from Tarkov and Rust are running)",
        },
        Row {
            n: 8,
            m: marks(true, Some("game"), "ok", &[T, "Rust", "Arc Raiders"], &[]),
            item: "Gaming mode: Escape from Tarkov and 2 other games are running",
            checked: true,
            shown: true,
            strip: Some("Gaming mode: Escape from Tarkov and 2 other games are running"),
            suffix: Some(
                " \u{b7} Gaming mode is on (Escape from Tarkov and 2 other games are running)",
            ),
            line: "on (Escape from Tarkov and 2 other games are running)",
        },
        Row {
            n: 9,
            m: marks(false, None, "checking", &[], &[]),
            item: "Gaming mode: checking for games\u{2026}",
            checked: false,
            shown: false,
            strip: None,
            suffix: None,
            line: "unknown (Hideout is still checking for games. Run this again in a moment.)",
        },
        Row {
            n: 10,
            m: marks(true, Some("toggle"), "checking", &[], &[]),
            item: on_you,
            checked: true,
            shown: false,
            strip: Some(on_you),
            suffix: Some(tip_you),
            line: "on (you turned it on)",
        },
        Row {
            n: 11,
            m: marks(false, None, "unavailable", &[], &[]),
            item: "Gaming mode: can't check for games",
            checked: false,
            shown: false,
            strip: Some("Gaming mode: can't check for games"),
            suffix: Some(" \u{b7} Gaming mode: can't check for games"),
            line: "unknown (Hideout can't check for games right now. Turn on Gaming mode in the tray menu while you play.)",
        },
    ];
    // Row 10 with the check unavailable says the same (the toggle names itself first).
    v.push(Row {
        n: 10,
        m: marks(true, Some("toggle"), "unavailable", &[], &[]),
        item: on_you,
        checked: true,
        shown: false,
        strip: Some(on_you),
        suffix: Some(tip_you),
        line: "on (you turned it on)",
    });
    // Row 4 with a set-aside game: the game that holds is named alone.
    v.push(Row {
        n: 4,
        m: marks(true, Some("game"), "ok", &["Rust"], &[T]),
        item: "Gaming mode: Rust is running",
        checked: true,
        shown: true,
        strip: Some("Gaming mode: Rust is running"),
        suffix: Some(" \u{b7} Gaming mode is on (Rust is running)"),
        line: "on (Rust is running)",
    });
    v
}

/// Every row: item, check, whether I'm not gaming is shown, strip, tooltip suffix, and
/// `hideout --gaming`'s line (from the router's own reading, over the same facts).
#[test]
fn the_eleven_rows_say_exactly_the_plans_words() {
    for r in rows() {
        let who = format!("row {}", r.n);
        let item = r.m.gaming_item();
        assert_eq!(item.text, r.item, "{who}");
        assert_eq!(item.checked, r.checked, "{who}");
        assert_eq!(item.not_gaming, r.shown, "{who}");
        assert_eq!(r.m.gaming_strip_text().as_deref(), r.strip, "{who}");
        let tip = r.m.look().2;
        match r.suffix {
            Some(s) => assert!(tip.ends_with(s), "{who}: {tip}"),
            None => assert_eq!(tip, "Hideout \u{b7} No apps yet", "{who}"),
        }
        assert_eq!(r.m.gaming_reading().line(), r.line, "{who}");
    }
}

/// The item is checked exactly when compute is held, and the strip text equals the item's while
/// it is checked; computed apart from the item's words, over every combination of the facts.
#[test]
fn checked_exactly_when_held_and_the_unknowns_never_hold_or_pose_as_off() {
    let whys = [
        None,
        Some("toggle"),
        Some("game"),
        Some("keyboard"),
        Some("not_gaming"),
    ];
    for on in [false, true] {
        for why in whys {
            for check in ["checking", "ok", "unavailable"] {
                for running in [&[][..], &[T][..]] {
                    // Facts that describe one state only (the tray keeps the last whole state).
                    let coherent = if on {
                        why != Some("game") || !running.is_empty()
                    } else {
                        running.is_empty() && !matches!(why, Some("toggle" | "game" | "not_gaming"))
                    };
                    if !coherent {
                        continue;
                    }
                    let m = marks(on, why, check, running, &[]);
                    let item = m.gaming_item();
                    assert_eq!(item.checked, on, "{on} {why:?} {check}");
                    if item.checked {
                        assert_eq!(m.gaming_strip_text().as_deref(), Some(item.text.as_str()));
                    }
                    if !on && check != "ok" {
                        // Unknown is said, never plain "Gaming mode" (which reads as off).
                        assert_ne!(item.text, GAMING_LABEL, "{on} {why:?} {check}");
                        assert!(!item.not_gaming);
                    }
                    // Shown exactly while a game is what holds.
                    assert_eq!(item.not_gaming, on && why == Some("game"), "{on} {why:?}");
                }
            }
        }
    }
}

/// Before any fact the tray says it is checking (row 9), not off; the first item is reported
/// once and then nothing changes until a fact does.
#[test]
fn before_any_fact_it_says_checking_and_a_repeat_is_no_change() {
    let mut m = Marks::default();
    assert_eq!(m.gaming_item(), GamingItem::initial());
    assert_eq!(m.gaming_item().text, GAMING_CHECKING);
    assert!(!m.changed() || m.take_change().is_some());
    assert_eq!(m.gaming_strip_text(), None);
    m.fact("hub.gaming", &json!(false));
    // The hub's games fact is still to come: not off yet.
    assert_eq!(m.gaming_item().text, GAMING_CHECKING);
    m.fact(
        "hub.gaming.games",
        &json!({"check": "ok", "running": [], "set_aside": []}),
    );
    assert_eq!(m.gaming_item().text, GAMING_LABEL);
    assert_eq!(m.take_gaming_change().unwrap().text, GAMING_LABEL);
    assert_eq!(m.take_gaming_change(), None);
    // The same facts again change nothing.
    m.fact(
        "hub.gaming.games",
        &json!({"check": "ok", "running": [], "set_aside": []}),
    );
    assert!(m.take_gaming_change().is_none());
    // A cleared or unknown games fact never reads as ok.
    m.fact("hub.gaming.games", &Value::Null);
    assert_eq!(m.gaming_item().text, GAMING_CHECKING);
    m.fact("hub.gaming.games", &json!({"check": "something new"}));
    assert_eq!(m.gaming_item().text, GAMING_CANT_CHECK);
}

/// The item follows the game through its life: holds, set aside, gone, and starts again; the
/// facts may arrive in any order and the end state is the same.
#[test]
fn the_override_lifecycle_in_words() {
    let mut m = marks(true, Some("game"), "ok", &[T], &[]);
    assert!(m.take_gaming_change().unwrap().not_gaming);
    // I'm not gaming: the hub says off, set aside.
    m.fact("hub.gaming", &json!(false));
    m.fact("hub.gaming.why", &json!("not_gaming"));
    m.fact(
        "hub.gaming.games",
        &json!({"check": "ok", "running": [], "set_aside": [T]}),
    );
    let item = m.take_gaming_change().unwrap();
    assert_eq!(item.text, GAMING_SET_ASIDE);
    assert!(!item.checked && !item.not_gaming);
    // The game closes: plain.
    m.fact("hub.gaming.why", &Value::Null);
    m.fact(
        "hub.gaming.games",
        &json!({"check": "ok", "running": [], "set_aside": []}),
    );
    assert_eq!(m.take_gaming_change().unwrap().text, GAMING_LABEL);
    // It starts again: it holds again, with I'm not gaming back.
    m.fact(
        "hub.gaming.games",
        &json!({"check": "ok", "running": [T], "set_aside": []}),
    );
    m.fact("hub.gaming.why", &json!("game"));
    m.fact("hub.gaming", &json!(true));
    let item = m.take_gaming_change().unwrap();
    assert!(item.checked && item.not_gaming);
}

/// The 127-character tooltip: with the longest names the whole suffix stays and the line is cut.
#[test]
fn the_tooltip_keeps_the_whole_suffix_with_the_longest_names() {
    let long = "A".repeat(29) + "\u{2026}";
    assert_eq!(long.chars().count(), 30);
    let sets: [&[&str]; 4] = [&[], &[&long], &[&long, &long], &[&long, "b", "c", "d"]];
    for running in sets {
        for (on, why, check) in [
            (true, Some("game"), "ok"),
            (true, Some("toggle"), "ok"),
            (false, None, "unavailable"),
        ] {
            let running = if why == Some("game") { running } else { &[] };
            for line_len in [0usize, 20, 60, 130, 300] {
                let mut m = marks(on, why, check, running, &[]);
                m.name("a.art", &"x".repeat(line_len));
                m.fact("module.a.art.state", &json!("starting"));
                let tip = m.look().2;
                let suffix = m.gaming_tip_suffix().unwrap();
                assert!(tip.encode_utf16().count() <= TIP_MAX, "{tip}");
                assert!(tip.ends_with(&suffix), "{tip}");
            }
        }
    }
}

/// No word the owner shouldn't meet is in any gaming string: the tray, the strip, the tooltip,
/// the toast and `hideout --gaming`'s lines (plus the hub's own name).
#[test]
fn no_internal_word_in_any_gaming_string() {
    let mut all: Vec<String> = vec![
        GAMING_LABEL.into(),
        NOT_GAMING_LABEL.into(),
        GAMING_CHECKING.into(),
        GAMING_CANT_CHECK.into(),
        GAMING_SET_ASIDE.into(),
        NO_HUB_NOT_GAMING.into(),
    ];
    for r in rows() {
        all.push(r.m.gaming_item().text);
        all.extend(r.m.gaming_strip_text());
        all.push(r.m.look().2);
        all.push(r.m.gaming_reading().line());
    }
    for s in &all {
        let s = s.to_lowercase();
        for bad in [
            "module",
            "plugin",
            "hash",
            "grant",
            "provider",
            "runner",
            "vendor",
            "token",
            "sdk",
            "acp",
            "hub",
            "lm studio",
            "vram",
        ] {
            assert!(!s.contains(bad), "{bad} in {s}");
        }
    }
}

/// Choosing I'm not gaming reaches the hub's setter once per choice, in-process.
#[test]
fn choosing_im_not_gaming_goes_to_the_setter_the_hub_registered() {
    let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    // No setter yet: it tells the user (recorded here, no real notification) and doesn't panic.
    not_gaming_click();
    assert!(TOLD.lock().unwrap().iter().any(|t| t == NO_HUB_NOT_GAMING));
    let s = seen.clone();
    set_not_gaming_setter(Box::new(move || {
        s.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }));
    not_gaming_click();
    not_gaming_click();
    assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(
        NO_HUB_NOT_GAMING,
        "\"I'm not gaming\" didn't work, because Hideout isn't ready. Start Hideout, then choose it again."
    );
}

/// A game's name with `&` is said as written in every string (the tray escapes it for the menu).
#[test]
fn an_ampersand_in_a_name_is_kept_in_the_words() {
    let m = marks(true, Some("game"), "ok", &["Command & Conquer"], &[]);
    assert_eq!(
        m.gaming_item().text,
        "Gaming mode: Command & Conquer is running"
    );
    assert_eq!(
        crate::tray::menu_text(&m.gaming_item().text),
        "Gaming mode: Command && Conquer is running"
    );
}

/// The tooltip counts UTF-16 units: two 30-emoji names (60 units each) still keep the suffix.
#[test]
fn the_tooltip_counts_utf16_units_not_characters() {
    let emoji = "\u{1F3AE}".repeat(30);
    let m = marks(true, Some("game"), "ok", &[&emoji, &emoji], &[]);
    let tip = m.look().2;
    let suffix = m.gaming_tip_suffix().unwrap();
    assert!(tip.encode_utf16().count() <= TIP_MAX, "{tip}");
    // The names don't fit at all: the tooltip says it without them, whole.
    assert!(suffix.encode_utf16().count() > TIP_MAX);
    assert!(tip.ends_with(" \u{b7} Gaming mode is on"), "{tip}");
    // One emoji name fits and is kept.
    let m = marks(true, Some("game"), "ok", &[&emoji], &[]);
    assert!(m.look().2.ends_with(&m.gaming_tip_suffix().unwrap()));
}

/// A cut never drops a "not": the line is kept whole, cut after whole words that keep it true, or
/// goes down to the product name.
#[test]
fn a_cut_line_never_loses_its_not() {
    let suffix = " \u{b7} Gaming mode is on (Escape from Tarkov and Rust are running)";
    for pad in 0..60 {
        let line = format!("{}Foxglove is not running", "x".repeat(pad));
        let tip = fit_tip("Hideout", &line, suffix);
        assert!(tip.encode_utf16().count() <= TIP_MAX, "{tip}");
        assert!(tip.ends_with(suffix), "{tip}");
        let body = tip.strip_suffix(suffix).unwrap();
        assert!(body == "Hideout" || body.contains(" not"), "{tip}");
    }
    assert_eq!(
        fit_tip("Hideout", "Foxglove is not running", suffix),
        "Hideout \u{b7} Foxglove is not running".to_string() + suffix
    );
}

/// Between two facts of one change the tray keeps the last whole state: after "I'm not gaming" the
/// hub's `hub.gaming` goes false before `why` and `games`, and the item never reads plain.
#[test]
fn between_two_facts_the_last_whole_state_stays() {
    let mut m = marks(true, Some("game"), "ok", &[T], &[]);
    let held = m.gaming_item();
    m.fact("hub.gaming", &json!(false));
    assert_eq!(m.gaming_item(), held, "off with the reason still game");
    m.fact("hub.gaming.why", &json!("not_gaming"));
    assert_eq!(m.gaming_item(), held, "set aside, not named yet");
    m.fact(
        "hub.gaming.games",
        &json!({"check": "ok", "running": [], "set_aside": [T]}),
    );
    assert_eq!(m.gaming_item().text, GAMING_SET_ASIDE);
    // A game starts: the reason before its name changes nothing.
    let mut m = marks(false, None, "ok", &[], &[]);
    let plain = m.gaming_item();
    m.fact("hub.gaming", &json!(true));
    m.fact("hub.gaming.why", &json!("game"));
    // The reason before its name never says "game running" or names a game not known yet.
    assert_eq!(m.gaming_item().text, "Gaming mode", "{plain:?}");
    m.fact(
        "hub.gaming.games",
        &json!({"check": "ok", "running": [T], "set_aside": []}),
    );
    assert_eq!(
        m.gaming_item().text,
        "Gaming mode: Escape from Tarkov is running"
    );
}
