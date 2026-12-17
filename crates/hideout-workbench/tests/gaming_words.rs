//! Gaming v2, PR C (plan `ux-plan-gaming-tray.md`, "Workbench, Making, search: the held lines"):
//! what the Workbench says while Gaming mode holds, and when it can't tell. Window-free, no
//! process, no hub: the words, the reading's rules and the pages' lines, exact strings.
//!
//! What must hold:
//! - Each place (Engines, failed turn, search, Making) says the toggle, or the game(s), and what to
//!   press, for the toggle and for 1, 2 and 3+ games, word for word.
//! - Without a reading (no permission, an older hub, a shape not known) the old words stay.
//! - Only `hub.gaming` holds: a check that is `checking` or `unavailable` and a game set aside
//!   say their own line (or nothing) and never the pause.
//! - No line names an internal part, and each line says a step or what carries on by itself.

use hideout_workbench::engines::{self, GAMING_LINE};
use hideout_workbench::gaming::{
    games_phrase, shown, Cause, Check, Games, Reading, CHECKING, ENGINE_TOGGLE, ENGINE_UNNAMED,
    SEARCH_TOGGLE, SEARCH_UNNAMED, TURN_TOGGLE, TURN_UNNAMED, UNAVAILABLE,
};
use hideout_workbench::long::{self, Folders, Hold, Long};
use hideout_workbench::route_local::Readiness;
use serde_json::{json, Value};

fn n(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| s.to_string()).collect()
}

fn games(check: Check, running: &[&str], aside: &[&str]) -> Games {
    Games {
        check,
        running: n(running),
        set_aside: n(aside),
    }
}

fn reading(why: Option<&str>, g: Option<Games>) -> Reading {
    Reading {
        why: why.map(str::to_string),
        games: g,
    }
}

fn find<'a>(v: &'a Value, id: &str) -> Option<&'a Value> {
    if v["id"] == id {
        return Some(v);
    }
    v["children"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|c| find(c, id))
}

fn count(v: &Value, id: &str) -> usize {
    usize::from(v["id"] == id)
        + v["children"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| count(c, id))
            .sum::<usize>()
}

/// The truth table's rows, as the Workbench reads them: (row, hub.gaming, why, games fact).
fn rows() -> Vec<(&'static str, bool, Reading)> {
    let one = games(Check::Ok, &["Escape from Tarkov"], &[]);
    let two = games(Check::Ok, &["Escape from Tarkov", "Rust"], &[]);
    let three = games(
        Check::Ok,
        &["Escape from Tarkov", "Rust", "Arc Raiders"],
        &[],
    );
    vec![
        (
            "1 off",
            false,
            reading(None, Some(games(Check::Ok, &[], &[]))),
        ),
        (
            "3 toggle",
            true,
            reading(Some("toggle"), Some(games(Check::Ok, &[], &[]))),
        ),
        ("4 one game", true, reading(Some("game"), Some(one.clone()))),
        // Row 5: both hold; the toggle names itself first.
        (
            "5 toggle and game",
            true,
            reading(Some("toggle"), Some(one)),
        ),
        ("7 two games", true, reading(Some("game"), Some(two))),
        ("8 three games", true, reading(Some("game"), Some(three))),
        (
            "6 set aside",
            false,
            reading(
                Some("not_gaming"),
                Some(games(Check::Ok, &[], &["Escape from Tarkov"])),
            ),
        ),
        (
            "9 checking",
            false,
            reading(None, Some(games(Check::Checking, &[], &[]))),
        ),
        (
            "10 toggle, checking",
            true,
            reading(Some("toggle"), Some(games(Check::Checking, &[], &[]))),
        ),
        (
            "10 toggle, unavailable",
            true,
            reading(Some("toggle"), Some(games(Check::Unavailable, &[], &[]))),
        ),
        (
            "11 unavailable",
            false,
            reading(None, Some(games(Check::Unavailable, &[], &[]))),
        ),
    ]
}

#[test]
fn the_phrase_for_one_two_and_three_or_more_games() {
    assert_eq!(
        games_phrase(&n(&["Escape from Tarkov"])),
        "Escape from Tarkov"
    );
    assert_eq!(
        games_phrase(&n(&["Escape from Tarkov", "Rust"])),
        "Escape from Tarkov and Rust"
    );
    assert_eq!(
        games_phrase(&n(&["Escape from Tarkov", "Rust", "Arc Raiders"])),
        "Escape from Tarkov and 2 other games"
    );
    assert_eq!(
        games_phrase(&n(&["A", "B", "C", "D"])),
        "A and 3 other games"
    );
}

#[test]
fn every_place_says_the_toggle_or_the_games_and_what_to_press_word_for_word() {
    let tarkov = Cause::Games(n(&["Escape from Tarkov"]));
    let two = Cause::Games(n(&["Escape from Tarkov", "Rust"]));
    let three = Cause::Games(n(&["Escape from Tarkov", "Rust", "Arc Raiders"]));
    // The toggle holds.
    assert_eq!(
        Cause::Toggle.engine(),
        "Paused because you turned on Gaming mode. Turn it off in the tray menu to continue."
    );
    assert_eq!(
        Cause::Toggle.turn(),
        "Paused because you turned on Gaming mode. Turn it off in the tray menu, then press Retry."
    );
    assert_eq!(
        Cause::Toggle.search(),
        "Search is paused because you turned on Gaming mode. It carries on by itself when you turn it off in the tray menu."
    );
    assert_eq!(
        Cause::Toggle.making(3),
        "Paused because you turned on Gaming mode: 3 waiting. Making carries on by itself when you turn it off in the tray menu."
    );
    // One game.
    assert_eq!(
        tarkov.engine(),
        "Paused while Escape from Tarkov is running. Not playing? Choose \"I'm not gaming\" in the tray menu."
    );
    assert_eq!(
        tarkov.turn(),
        "Paused while Escape from Tarkov is running. Not playing? Choose \"I'm not gaming\" in the tray menu, then press Retry."
    );
    assert_eq!(
        tarkov.search(),
        "Search is paused while Escape from Tarkov is running. It carries on by itself when the game closes, or choose \"I'm not gaming\" in the tray menu."
    );
    assert_eq!(
        tarkov.making(2),
        "Paused while Escape from Tarkov is running: 2 waiting. Making carries on by itself when the game closes, or choose \"I'm not gaming\" in the tray menu."
    );
    // Two games: "are", "the games close".
    assert_eq!(
        two.engine(),
        "Paused while Escape from Tarkov and Rust are running. Not playing? Choose \"I'm not gaming\" in the tray menu."
    );
    assert_eq!(
        two.turn(),
        "Paused while Escape from Tarkov and Rust are running. Not playing? Choose \"I'm not gaming\" in the tray menu, then press Retry."
    );
    assert_eq!(
        two.search(),
        "Search is paused while Escape from Tarkov and Rust are running. It carries on by itself when the games close, or choose \"I'm not gaming\" in the tray menu."
    );
    assert_eq!(
        two.making(1),
        "Paused while Escape from Tarkov and Rust are running: 1 waiting. Making carries on by itself when the games close, or choose \"I'm not gaming\" in the tray menu."
    );
    // Three or more.
    assert_eq!(
        three.engine(),
        "Paused while Escape from Tarkov and 2 other games are running. Not playing? Choose \"I'm not gaming\" in the tray menu."
    );
    assert_eq!(
        three.making(4),
        "Paused while Escape from Tarkov and 2 other games are running: 4 waiting. Making carries on by itself when the games close, or choose \"I'm not gaming\" in the tray menu."
    );
    assert_eq!(
        three.search(),
        "Search is paused while Escape from Tarkov and 2 other games are running. It carries on by itself when the games close, or choose \"I'm not gaming\" in the tray menu."
    );
    assert_eq!(
        three.turn(),
        "Paused while Escape from Tarkov and 2 other games are running. Not playing? Choose \"I'm not gaming\" in the tray menu, then press Retry."
    );
    // The two lines for a check that can't say, word for word.
    assert_eq!(
        CHECKING,
        "Checking whether a game is running. If this stays, quit Hideout from the tray menu and start it again."
    );
    assert_eq!(
        UNAVAILABLE,
        "Hideout can't check for games right now, so nothing pauses for them. Turn on Gaming mode in the tray menu while you play."
    );
    // The constants the pages use are these.
    assert_eq!(ENGINE_TOGGLE, Cause::Toggle.engine());
    assert_eq!(TURN_TOGGLE, Cause::Toggle.turn());
    assert_eq!(SEARCH_TOGGLE, Cause::Toggle.search());
}

#[test]
fn without_a_reading_today_s_words_stay_word_for_word() {
    assert_eq!(
        ENGINE_UNNAMED,
        "Paused while you're gaming. Turn off Gaming mode in the tray menu to continue."
    );
    assert_eq!(
        TURN_UNNAMED,
        "Paused while you're gaming. Turn off Gaming mode in the tray menu, then press Retry."
    );
    assert_eq!(
        SEARCH_UNNAMED,
        "Search is paused while you're gaming. It carries on by itself when Gaming mode is off in the tray menu."
    );
    assert_eq!(Cause::Unnamed.engine(), ENGINE_UNNAMED);
    assert_eq!(Cause::Unnamed.turn(), TURN_UNNAMED);
    assert_eq!(Cause::Unnamed.search(), SEARCH_UNNAMED);
    assert_eq!(
        Cause::Unnamed.making(3),
        "Paused while you're gaming: 3 waiting. Making carries on by itself when Gaming mode is off in the tray menu."
    );
    // Held, but nothing to name it by: the old words, never "off" and never a made-up game.
    for r in [
        reading(None, None),
        reading(Some("keyboard"), None),
        reading(Some("not_gaming"), None),
        reading(
            Some("something new"),
            Some(games(Check::Ok, &["Rust"], &[])),
        ),
        // The reason says a game, the games fact says none (or is missing): no name to say.
        reading(Some("game"), None),
        reading(Some("game"), Some(games(Check::Ok, &[], &[]))),
        // The games alone, with no reason, never name one: the toggle may hold too.
        reading(None, Some(games(Check::Ok, &["Rust"], &[]))),
    ] {
        assert_eq!(r.cause(true), Cause::Unnamed, "{r:?}");
    }
    // Not held: no cause at all, whatever the reading says.
    assert_eq!(
        reading(Some("game"), Some(games(Check::Ok, &["Rust"], &[]))).cause(false),
        Cause::Unnamed
    );
}

#[test]
fn a_reading_of_another_shape_is_no_reading() {
    let ok = json!({"check": "ok", "running": ["Rust"], "set_aside": []});
    assert_eq!(
        Games::from_value(&ok),
        Some(games(Check::Ok, &["Rust"], &[]))
    );
    for odd in [
        json!(null),
        json!(true),
        json!("ok"),
        json!({}),
        json!({"check": "later", "running": [], "set_aside": []}),
        json!({"check": "ok", "running": "Rust", "set_aside": []}),
        json!({"check": "ok", "running": [1], "set_aside": []}),
        json!({"check": "ok", "running": []}),
        json!({"running": [], "set_aside": []}),
    ] {
        assert_eq!(Games::from_value(&odd), None, "{odd}");
    }
    // A name is cleaned and cut to 30 characters, as the hub does.
    let long = "A".repeat(40);
    let cut = shown(&long);
    assert_eq!(cut.chars().count(), 31);
    assert!(cut.ends_with('\u{2026}'));
    assert_eq!(shown("Rust\u{7}\n"), "Rust");
}

#[test]
fn only_a_real_hold_pauses_a_check_that_cant_say_pauses_nothing() {
    for (row, on, r) in rows() {
        // The words follow `hub.gaming`: the cause is said only while it is on.
        let cause = r.cause(on);
        if !on {
            assert_eq!(cause, Cause::Unnamed, "{row}");
        }
        let section = engines::section_say(
            &Readiness::Ready,
            false,
            on,
            "Claude",
            None,
            None,
            &cause,
            r.note(on),
        );
        assert_eq!(
            r.note(true),
            None,
            "{row}: a hold says its own words, not the check's"
        );
        assert!(count(&section, GAMING_LINE) <= 1, "{row}: one line says it");
        let value = find(&section, "wb-engine-local").unwrap()["props"]["value"].clone();
        let line = find(&section, GAMING_LINE).map(|l| l["props"].clone());
        if on {
            // A hold: Paused, and the line names the cause.
            assert_eq!(value, "Paused", "{row}");
            let line = line.expect(row);
            assert_eq!(line["text"], json!(cause.engine()), "{row}");
            assert_eq!(line["tone"], "attention", "{row}");
        } else {
            // Not held, whatever the check says: the value isn't Paused.
            assert_ne!(value, "Paused", "{row}: only a hold pauses");
            match r.games.as_ref().map(|g| g.check) {
                Some(Check::Checking) => {
                    let line = line.expect(row);
                    assert_eq!(line["text"], CHECKING, "{row}");
                    assert_eq!(line["tone"], "info", "{row}");
                }
                Some(Check::Unavailable) => {
                    let line = line.expect(row);
                    assert_eq!(line["text"], UNAVAILABLE, "{row}");
                    assert_eq!(line["tone"], "info", "{row}");
                }
                // Row 1 and row 6 (set aside): nothing on the page.
                _ => assert!(line.is_none(), "{row}: {line:?}"),
            }
        }
    }
}

#[test]
fn the_engines_line_says_each_row_of_the_table() {
    let expect = |row: &str| -> Option<String> {
        Some(
            match row {
                "3 toggle" | "5 toggle and game" | "10 toggle, checking"
                | "10 toggle, unavailable" => {
                    "Paused because you turned on Gaming mode. Turn it off in the tray menu to continue."
                }
                "4 one game" => {
                    "Paused while Escape from Tarkov is running. Not playing? Choose \"I'm not gaming\" in the tray menu."
                }
                "7 two games" => {
                    "Paused while Escape from Tarkov and Rust are running. Not playing? Choose \"I'm not gaming\" in the tray menu."
                }
                "8 three games" => {
                    "Paused while Escape from Tarkov and 2 other games are running. Not playing? Choose \"I'm not gaming\" in the tray menu."
                }
                "9 checking" => {
                    "Checking whether a game is running. If this stays, quit Hideout from the tray menu and start it again."
                }
                "11 unavailable" => {
                    "Hideout can't check for games right now, so nothing pauses for them. Turn on Gaming mode in the tray menu while you play."
                }
                _ => return None,
            }
            .to_string(),
        )
    };
    for (row, on, r) in rows() {
        let section = engines::section_say(
            &Readiness::Ready,
            false,
            on,
            "Claude",
            None,
            None,
            &r.cause(on),
            r.note(on),
        );
        let got =
            find(&section, GAMING_LINE).map(|l| l["props"]["text"].as_str().unwrap().to_string());
        assert_eq!(got, expect(row), "{row}");
    }
}

#[test]
fn the_search_line_says_the_cause_only_under_a_hold() {
    let l = Long {
        search: true,
        ..Long::default()
    };
    let state = |hold: Hold, cause: &Cause| {
        find(
            &long::section_say(&l, hold, &Folders::default(), cause),
            long::SEARCH_STATE,
        )
        .map(|n| n["props"]["text"].as_str().unwrap().to_string())
    };
    let tarkov = Cause::Games(n(&["Escape from Tarkov"]));
    assert_eq!(state(Hold::Gaming, &tarkov), Some(tarkov.search()));
    assert_eq!(
        state(Hold::Gaming, &Cause::Toggle),
        Some(SEARCH_TOGGLE.into())
    );
    assert_eq!(
        state(Hold::Gaming, &Cause::Unnamed),
        Some(SEARCH_UNNAMED.into())
    );
    // No hold, no line, whatever cause the app was last told of.
    assert_eq!(state(Hold::None, &tarkov), None);
    // The other holds keep their own words.
    assert_eq!(
        state(Hold::Reserved, &tarkov),
        Some(long::PAUSED_RESERVED.into())
    );
    // The old section is the unnamed one, byte for byte.
    assert_eq!(
        long::section(&l, Hold::Gaming, &Folders::default()),
        long::section_say(&l, Hold::Gaming, &Folders::default(), &Cause::Unnamed)
    );
}

fn texts(v: &Value, out: &mut Vec<String>) {
    for key in ["text", "value", "label"] {
        if let Some(t) = v["props"][key].as_str() {
            out.push(t.to_string());
        }
    }
    for c in v["children"].as_array().into_iter().flatten() {
        texts(c, out);
    }
}

#[test]
fn no_line_names_an_internal_part_and_each_says_a_step() {
    let banned = [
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
        "permission",
    ];
    let mut all: Vec<String> = Vec::new();
    for (_, _, r) in rows() {
        for on in [true, false] {
            let c = r.cause(on);
            all.extend([c.engine(), c.turn(), c.search(), c.making(3)]);
        }
    }
    all.extend([CHECKING.to_string(), UNAVAILABLE.to_string()]);
    for line in &all {
        let lower = line.to_lowercase();
        for b in banned {
            assert!(!lower.contains(b), "{b:?} in {line}");
        }
        // Every line says what to press, or what carries on by itself.
        assert!(
            lower.contains("tray menu"),
            "a line that says no step: {line}"
        );
        assert!(!line.contains("  ") && !line.trim().is_empty());
    }
    // The visible text is also the accessible name: a line is one text node, no other label.
    let section = engines::section_say(
        &Readiness::Ready,
        false,
        true,
        "Claude",
        None,
        None,
        &Cause::Games(n(&["Rust"])),
        None,
    );
    let line = find(&section, GAMING_LINE).unwrap();
    assert!(line["props"].get("label").is_none());
    let mut seen = Vec::new();
    texts(line, &mut seen);
    assert_eq!(seen, vec![Cause::Games(n(&["Rust"])).engine()]);
}
