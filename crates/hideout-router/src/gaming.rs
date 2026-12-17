// SPDX-License-Identifier: MIT
//! The hub's one "gaming" fact (contract section 8.8, v1.41).
//!
//! `hub.gaming` is a bool the hub publishes itself, `false` included, like `hub.safe_mode`. It
//! means "compute is held": it is true while either of these holds ([`holds_compute`] is the one
//! place that decides, and `hideout --gaming` exits 3 for exactly this):
//!
//! - the user's own toggle (`[gaming] on` in `hideout.toml`, the tray's **Gaming mode**);
//! - a game runs (v1.42): the app watch sees a process of the games list, until it ends, unless
//!   the user set that process aside (see below).
//!
//! Foxglove's game mode (`keyboard.game_mode`) is only a hint for the UI and the lighting: it is
//! no evidence that the GPU or CPU is tied up, so it never holds compute. It is still counted for
//! display ([`derive`]), only while a live app owns the `keyboard.*` fact route (the cache keeps
//! the last value of an app that quit).
//!
//! `hub.gaming.why` says what [`derive`] shows, for Hideout's own tray and the control pipe's
//! `--gaming`: `toggle`, `game`, `not_gaming` or `keyboard`. `keyboard` and `not_gaming` can be
//! there while `hub.gaming` is false: the hint, and "you said you're not gaming" for a set-aside
//! game that still runs. No value when none applies. It is not a free read.
//!
//! `hub.gaming.games` (v1.50) names the games: `{"check":"ok","running":[...],"set_aside":[...]}`
//! ([`View::games_fact`]). `running` lists the games that hold, `set_aside` the ones the user set
//! aside that still run, each by its name (the last folder of its `games.toml` line).
//!
//! The user can set a running game aside ("I'm not gaming", or an off click on a Gaming mode
//! that a game holds on): the hub then ignores that game *process* until it exits. A new process
//! (the same game started again) or a second game holds again. The set-aside list lives in
//! memory only, so a Hideout restart forgets it. The toggle always wins over it.
//!
//! The app watch's first scan, and its end, are events: until the first scan the check is
//! [`Check::Checking`], and after the watch ended [`Check::Unavailable`]. Neither holds
//! anything, and neither says "off": `--gaming` says `unknown` (exit 6).

use std::collections::BTreeSet;

use serde_json::{json, Value};

/// The fact: a bool, always published.
pub const FACT: &str = "hub.gaming";
/// The fact that says why gaming is on (`toggle`, `game`, `not_gaming` or `keyboard`); none while
/// none applies.
pub const WHY_FACT: &str = "hub.gaming.why";
/// The fact that names the games (v1.50), and whether the hub can see them.
pub const GAMES_FACT: &str = "hub.gaming.games";
/// The fact the keyboard input reads.
pub const KEYBOARD_FACT: &str = "keyboard.game_mode";
/// A game's name is cut to this many characters, "…" included.
pub const NAME_MAX: usize = 30;

/// Whether the hub can see which games run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Check {
    /// The game watch has not reported its first scan yet.
    Checking,
    /// The game watch reported, and is running. Also a hub that doesn't watch games at all (a
    /// lab hub): it has no game to miss.
    #[default]
    Ok,
    /// The game watch ended or could not start: games can't be seen.
    Unavailable,
}

impl Check {
    /// The value in [`GAMES_FACT`].
    pub fn token(self) -> &'static str {
        match self {
            Check::Checking => "checking",
            Check::Ok => "ok",
            Check::Unavailable => "unavailable",
        }
    }
}

/// Why gaming is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The user turned Gaming mode on.
    Toggle,
    /// A game from the games list runs.
    Game,
    /// Foxglove's keyboard is on its game layer: a hint, it holds no compute.
    Keyboard,
    /// The user said they're not gaming, and the game they set aside still runs. Nothing is held.
    NotGaming,
}

impl Why {
    /// The value of [`WHY_FACT`].
    pub fn token(self) -> &'static str {
        match self {
            Why::Toggle => "toggle",
            Why::Game => "game",
            Why::Keyboard => "keyboard",
            Why::NotGaming => "not_gaming",
        }
    }

    /// The reason in plain words, as the tray and `hideout --gaming` say it.
    pub fn words(self) -> &'static str {
        match self {
            Why::Toggle => "you turned it on",
            Why::Game => "game running",
            Why::Keyboard => "keyboard game layer",
            Why::NotGaming => "you said you're not gaming",
        }
    }

    pub fn from_token(s: &str) -> Option<Why> {
        match s {
            "toggle" => Some(Why::Toggle),
            "game" => Some(Why::Game),
            "keyboard" => Some(Why::Keyboard),
            "not_gaming" => Some(Why::NotGaming),
            _ => None,
        }
    }
}

/// One running game process, as the app watch reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proc {
    /// Process id and creation time: one process, however Windows reuses the id.
    pub pid: u32,
    pub created: u64,
    /// The exe file name, for the hub's log only.
    pub exe: String,
    /// The game's name: the last folder of the `games.toml` line it matched.
    pub name: String,
}

impl Proc {
    pub fn id(&self) -> (u32, u64) {
        (self.pid, self.created)
    }
}

/// A game's name as shown: control characters become spaces, and a name over [`NAME_MAX`]
/// characters is cut with "…".
pub fn short_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let clean = clean.trim();
    if clean.chars().count() <= NAME_MAX {
        return clean.to_string();
    }
    let mut cut: String = clean.chars().take(NAME_MAX - 1).collect();
    cut.push('\u{2026}');
    cut
}

/// The games that run, by name, in start order, one entry per name: (those that hold, those the
/// user set aside). A game holds while any of its processes is not set aside; it is set aside
/// when all of them are.
pub fn split_games(procs: &[Proc], aside: &BTreeSet<(u32, u64)>) -> (Vec<String>, Vec<String>) {
    let mut holding: Vec<String> = Vec::new();
    let mut set_aside: Vec<String> = Vec::new();
    for p in procs {
        let name = short_name(&p.name);
        if !aside.contains(&p.id()) && !holding.contains(&name) {
            holding.push(name);
        }
    }
    for p in procs {
        let name = short_name(&p.name);
        if !holding.contains(&name) && !set_aside.contains(&name) {
            set_aside.push(name);
        }
    }
    (holding, set_aside)
}

/// What [`derive`] reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Inputs {
    /// `[gaming] on`.
    pub toggle: bool,
    /// The cached `keyboard.game_mode` is `true`.
    pub keyboard_game_mode: bool,
    /// An app that is connected owns the `keyboard.*` fact route.
    pub keyboard_owner_live: bool,
    /// A game runs that the user has not set aside.
    pub game_running: bool,
    /// A game the user set aside still runs, and no other game holds.
    pub set_aside: bool,
    /// Whether the hub can see games.
    pub check: Check,
}

impl Inputs {
    /// Whether the keyboard input counts now (a live app reports the layer on).
    pub fn keyboard_counts(&self) -> bool {
        self.keyboard_game_mode && self.keyboard_owner_live
    }
}

/// Whether compute is held (what `hub.gaming` says): the user's toggle, or a game that runs and
/// was not set aside by the user. The keyboard's game layer never counts, and neither does an
/// unknown check. A measured load above the busy threshold joins here later (design:
/// review/workbench/design-gaming-busy.md).
pub fn holds_compute(i: Inputs) -> bool {
    i.toggle || i.game_running
}

/// What to show, and why: the hold's reason, the set-aside words, or the keyboard layer as a
/// hint. The user's own toggle names itself first. While the check is unknown there is nothing to
/// show here (the unknown is said by [`View::line`]). The bool is "something to show", not
/// "compute is held"; use [`holds_compute`] for that.
pub fn derive(i: Inputs) -> (bool, Option<Why>) {
    if i.toggle {
        return (true, Some(Why::Toggle));
    }
    if i.game_running {
        return (true, Some(Why::Game));
    }
    if i.check != Check::Ok {
        return (false, None);
    }
    if i.set_aside {
        return (true, Some(Why::NotGaming));
    }
    if i.keyboard_counts() {
        return (true, Some(Why::Keyboard));
    }
    (false, None)
}

/// The whole reading, as `hideout --gaming` and the games fact say it: what holds, why, whether
/// the hub can see games, and the games by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    /// Compute is held ([`holds_compute`]): `hub.gaming`, and exit 3 of `--gaming`.
    pub on: bool,
    /// The reason to show ([`derive`]); `Keyboard` or `NotGaming` with `on` false is a hint.
    pub why: Option<Why>,
    /// Whether the hub can see games.
    pub check: Check,
    /// The user's toggle is on.
    pub toggle: bool,
    /// The keyboard layer counts (a hint, it holds nothing).
    pub keyboard: bool,
    /// The games that hold, by name (one per name, in start order).
    pub running: Vec<String>,
    /// The games the user set aside that still run.
    pub set_aside: Vec<String>,
}

/// The two-field summary of [`Reading`]: what holds and the reason to show. Kept for readers that
/// need no more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    /// Compute is held ([`holds_compute`]): `hub.gaming`, and exit 3 of `--gaming`.
    pub on: bool,
    /// The reason to show ([`derive`]); `Keyboard` or `NotGaming` with `on` false is a hint.
    pub why: Option<Why>,
}

impl View {
    pub const OFF: View = View {
        on: false,
        why: None,
    };

    /// The reason in words: `on (<why>)`, `off`, or `off (<hint>)` while only the keyboard layer
    /// is on. Without game names ([`Reading::line`] has them).
    pub fn line(&self) -> String {
        match (self.on, self.why) {
            (true, Some(w)) => format!("on ({})", w.words()),
            (true, None) => "on".into(),
            (false, Some(Why::Keyboard)) => {
                format!("off ({} is on; it pauses nothing)", Why::Keyboard.words())
            }
            (false, Some(Why::NotGaming)) => format!("off ({})", Why::NotGaming.words()),
            (false, _) => "off".into(),
        }
    }
}

/// "A is running", "A and B are running", "A and 2 other games are running"; `one` and `many` are
/// the endings for one game and for several (`"is running"`, `"are running"`).
fn games_phrase(names: &[String], one: &str, many: &str) -> String {
    match names {
        [] => String::new(),
        [a] => format!("{a} {one}"),
        [a, b] => format!("{a} and {b} {many}"),
        [a, rest @ ..] => format!("{a} and {} other games {many}", rest.len()),
    }
}

impl Reading {
    pub const OFF: Reading = Reading {
        on: false,
        why: None,
        check: Check::Ok,
        toggle: false,
        keyboard: false,
        running: Vec::new(),
        set_aside: Vec::new(),
    };

    /// The reading over the inputs and the games' names.
    pub fn new(i: Inputs, running: Vec<String>, set_aside: Vec<String>) -> Reading {
        Reading {
            on: holds_compute(i),
            why: derive(i).1,
            check: i.check,
            toggle: i.toggle,
            keyboard: i.keyboard_counts(),
            running,
            set_aside,
        }
    }

    /// Nothing is held and the hub can't say whether a game runs: not off, unknown.
    pub fn unknown(&self) -> bool {
        !self.on && self.check != Check::Ok
    }

    /// What `hideout.exe --gaming` prints, with its reason: `on (<why>)`, `off`, `off (<why>)`
    /// or `unknown (<what to do>)`.
    pub fn line(&self) -> String {
        if self.on {
            let games = games_phrase(&self.running, "is running", "are running");
            return match (self.toggle, games.is_empty()) {
                (true, true) => "on (you turned it on)".into(),
                (true, false) => format!("on (you turned it on; {games})"),
                (false, false) => format!("on ({games})"),
                (false, true) => "on".into(),
            };
        }
        match self.check {
            Check::Checking => {
                "unknown (Hideout is still checking for games. Run this again in a moment.)".into()
            }
            Check::Unavailable => "unknown (Hideout can't check for games right now. Turn on Gaming mode in the tray menu while you play.)".into(),
            Check::Ok if !self.set_aside.is_empty() => {
                let aside = games_phrase(
                    &self.set_aside,
                    "stays set aside until it closes",
                    "stay set aside until they close",
                );
                format!("off (you said you're not gaming; {aside})")
            }
            Check::Ok if self.keyboard => format!(
                "off ({} is on; it pauses nothing)",
                Why::Keyboard.words()
            ),
            Check::Ok => "off".into(),
        }
    }

    /// What `hideout.exe --gaming` prints to a caller that may not grant: no reason.
    pub fn bare_line(&self) -> &'static str {
        if self.on {
            "on"
        } else if self.unknown() {
            "unknown"
        } else {
            "off"
        }
    }

    /// The value of [`GAMES_FACT`].
    pub fn games_fact(&self) -> Value {
        json!({
            "check": self.check.token(),
            "running": self.running,
            "set_aside": self.set_aside,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARKOV: &str = "Escape from Tarkov";

    fn names(n: usize) -> Vec<String> {
        [TARKOV, "Rust", "Arc Raiders", "Destiny 2"][..n]
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    /// The view of the plan's table: toggle, `g` games that hold, `s` set-aside games, keyboard
    /// layer (with a live owner), check state.
    fn v(toggle: bool, g: usize, s: usize, k: bool, check: Check) -> Reading {
        let i = Inputs {
            toggle,
            keyboard_game_mode: k,
            keyboard_owner_live: k,
            game_running: g > 0,
            set_aside: s > 0 && g == 0,
            check,
        };
        // Set-aside games are named after the running ones, as the router lists them.
        let aside: Vec<String> = names(4)[3 - s.min(3)..].to_vec();
        Reading::new(i, names(g), aside.into_iter().take(s).collect())
    }

    /// The plan's truth table (ux-plan-gaming-tray.md), row by row: hold, `--gaming` line.
    #[test]
    fn the_plans_truth_table_row_by_row() {
        let ok = Check::Ok;
        // Row 1: nothing.
        let r = v(false, 0, 0, false, ok);
        assert!(!r.on && !r.unknown());
        assert_eq!(r.line(), "off");
        assert_eq!(r.bare_line(), "off");
        // Row 2: the keyboard layer alone is a hint.
        let r = v(false, 0, 0, true, ok);
        assert!(!r.on && !r.unknown());
        assert_eq!(
            r.line(),
            "off (keyboard game layer is on; it pauses nothing)"
        );
        assert_eq!(r.bare_line(), "off");
        // Row 3: the toggle alone.
        let r = v(true, 0, 0, false, ok);
        assert!(r.on);
        assert_eq!(r.line(), "on (you turned it on)");
        assert_eq!(r.bare_line(), "on");
        assert_eq!(v(true, 0, 3, true, ok).line(), "on (you turned it on)");
        // Row 4: one game.
        let r = v(false, 1, 0, false, ok);
        assert!(r.on);
        assert_eq!(r.line(), "on (Escape from Tarkov is running)");
        assert_eq!(r.why, Some(Why::Game));
        //   a game that holds is named alone, even with a set-aside one still running.
        let mut r = v(false, 1, 1, false, ok);
        r.set_aside = vec!["Rust".into()];
        assert_eq!(r.line(), "on (Escape from Tarkov is running)");
        // Row 5: the toggle and a game.
        let r = v(true, 1, 0, false, ok);
        assert!(r.on);
        assert_eq!(
            r.line(),
            "on (you turned it on; Escape from Tarkov is running)"
        );
        assert_eq!(r.why, Some(Why::Toggle));
        assert_eq!(r.bare_line(), "on");
        // Row 6: only a set-aside game runs.
        let mut r = v(false, 0, 1, false, ok);
        r.set_aside = vec![TARKOV.into()];
        assert!(!r.on && !r.unknown());
        assert_eq!(r.why, Some(Why::NotGaming));
        assert_eq!(
            r.line(),
            "off (you said you're not gaming; Escape from Tarkov stays set aside until it closes)"
        );
        assert_eq!(r.bare_line(), "off");
        //   its words beat the keyboard hint.
        let mut r = v(false, 0, 1, true, ok);
        r.set_aside = vec![TARKOV.into()];
        assert!(r.line().starts_with("off (you said you're not gaming;"));
        // Row 7: two games.
        let r = v(false, 2, 0, false, ok);
        assert!(r.on);
        assert_eq!(r.line(), "on (Escape from Tarkov and Rust are running)");
        // Row 8: three or more.
        assert_eq!(
            v(false, 3, 0, false, ok).line(),
            "on (Escape from Tarkov and 2 other games are running)"
        );
        assert_eq!(
            v(false, 4, 0, false, ok).line(),
            "on (Escape from Tarkov and 3 other games are running)"
        );
        //   the toggle with several games: the same words after it.
        assert_eq!(
            v(true, 2, 0, false, ok).line(),
            "on (you turned it on; Escape from Tarkov and Rust are running)"
        );
        // Row 9: still checking: unknown, never off, never holding.
        for k in [false, true] {
            let r = v(false, 0, 0, k, Check::Checking);
            assert!(!r.on && r.unknown(), "k {k}");
            assert_eq!(
                r.line(),
                "unknown (Hideout is still checking for games. Run this again in a moment.)"
            );
            assert_eq!(r.bare_line(), "unknown");
            assert_eq!(r.why, None);
        }
        // Row 10: the toggle on while the check is unknown: row 3.
        for c in [Check::Checking, Check::Unavailable] {
            let r = v(true, 0, 0, false, c);
            assert!(r.on && !r.unknown());
            assert_eq!(r.line(), "on (you turned it on)");
            assert_eq!(r.bare_line(), "on");
        }
        // Row 11: can't check.
        let r = v(false, 0, 0, false, Check::Unavailable);
        assert!(!r.on && r.unknown());
        assert_eq!(
            r.line(),
            "unknown (Hideout can't check for games right now. Turn on Gaming mode in the tray menu while you play.)"
        );
        assert_eq!(r.bare_line(), "unknown");
    }

    /// Set-aside words with several games.
    #[test]
    fn set_aside_words_follow_the_count() {
        let mut r = v(false, 0, 0, false, Check::Ok);
        r.set_aside = names(2);
        assert_eq!(
            r.line(),
            "off (you said you're not gaming; Escape from Tarkov and Rust stay set aside until they close)"
        );
        r.set_aside = names(3);
        assert_eq!(
            r.line(),
            "off (you said you're not gaming; Escape from Tarkov and 2 other games stay set aside until they close)"
        );
    }

    /// Every combination of toggle, games that hold, set-aside games, keyboard layer and check
    /// against an independent formula: who holds, what is unknown, what `why` says.
    #[test]
    fn hold_unknown_and_why_over_every_combination() {
        for t in [false, true] {
            for g in 0..4usize {
                for s in 0..3usize {
                    for k in [false, true] {
                        for c in [Check::Checking, Check::Ok, Check::Unavailable] {
                            let r = v(t, g, s, k, c);
                            let hold = t || g > 0;
                            let unknown = !hold && c != Check::Ok;
                            let why = if t {
                                Some(Why::Toggle)
                            } else if g > 0 {
                                Some(Why::Game)
                            } else if c != Check::Ok {
                                None
                            } else if s > 0 {
                                Some(Why::NotGaming)
                            } else if k {
                                Some(Why::Keyboard)
                            } else {
                                None
                            };
                            let ctx = format!("t {t} g {g} s {s} k {k} c {c:?}");
                            assert_eq!(r.on, hold, "{ctx}");
                            assert_eq!(r.unknown(), unknown, "{ctx}");
                            assert_eq!(r.why, why, "{ctx}");
                            let word = r.line();
                            let first = word.split(' ').next().unwrap();
                            let want = if hold {
                                "on"
                            } else if unknown {
                                "unknown"
                            } else {
                                "off"
                            };
                            assert_eq!(first, want, "{ctx}");
                            assert_eq!(r.bare_line(), want, "{ctx}");
                        }
                    }
                }
            }
        }
    }

    /// The decision of 12/16: the game layer alone holds nothing, however it is set.
    #[test]
    fn a_keyboard_only_state_shows_a_hint_and_holds_no_compute() {
        let i = Inputs {
            keyboard_game_mode: true,
            keyboard_owner_live: true,
            ..Inputs::default()
        };
        assert!(!holds_compute(i));
        assert_eq!(derive(i), (true, Some(Why::Keyboard)));
        let v = Reading::new(i, vec![], vec![]);
        assert!(!v.on);
        assert_eq!(
            v.line(),
            "off (keyboard game layer is on; it pauses nothing)"
        );
    }

    #[test]
    fn a_stale_keyboard_value_with_no_live_owner_is_off() {
        let i = Inputs {
            keyboard_game_mode: true,
            ..Inputs::default()
        };
        assert_eq!(derive(i), (false, None));
    }

    /// A game holds only for processes not set aside: the name is a game, the process is the
    /// unit.
    #[test]
    fn a_game_holds_while_any_of_its_processes_is_not_set_aside() {
        let p = |pid, created, name: &str| Proc {
            pid,
            created,
            exe: "a.exe".into(),
            name: name.into(),
        };
        let procs = vec![p(1, 10, "Rust"), p(2, 11, "Rust"), p(3, 12, TARKOV)];
        let none = BTreeSet::new();
        assert_eq!(
            split_games(&procs, &none),
            (vec!["Rust".to_string(), TARKOV.to_string()], vec![])
        );
        // Both processes of Rust set aside: Rust is set aside, Tarkov still holds.
        let aside: BTreeSet<(u32, u64)> = [(1, 10), (2, 11)].into();
        assert_eq!(
            split_games(&procs, &aside),
            (vec![TARKOV.to_string()], vec!["Rust".to_string()])
        );
        // One of Rust's processes is new: the game holds again.
        let aside: BTreeSet<(u32, u64)> = [(1, 10)].into();
        assert_eq!(split_games(&procs, &aside).1, Vec::<String>::new());
        // Same id, new creation time: not set aside.
        let procs = vec![p(1, 99, "Rust")];
        let aside: BTreeSet<(u32, u64)> = [(1, 10)].into();
        assert_eq!(split_games(&procs, &aside).0, vec!["Rust".to_string()]);
    }

    #[test]
    fn names_are_cut_at_thirty_characters_with_an_ellipsis() {
        assert_eq!(short_name("Rust"), "Rust");
        let thirty = "a".repeat(30);
        assert_eq!(short_name(&thirty), thirty);
        let cut = short_name(&"b".repeat(31));
        assert_eq!(cut.chars().count(), 30);
        assert!(cut.ends_with('\u{2026}'));
        assert_eq!(short_name("Bad\nName"), "Bad Name");
    }

    #[test]
    fn the_games_fact_has_the_check_and_the_names() {
        let mut r = v(false, 1, 0, false, Check::Ok);
        r.set_aside = vec!["Rust".into()];
        assert_eq!(
            r.games_fact(),
            json!({"check": "ok", "running": [TARKOV], "set_aside": ["Rust"]})
        );
        assert_eq!(
            v(false, 0, 0, false, Check::Checking).games_fact(),
            json!({"check": "checking", "running": [], "set_aside": []})
        );
        assert_eq!(Reading::OFF.games_fact()["check"], "ok");
    }

    #[test]
    fn tokens_round_trip() {
        for w in [Why::Toggle, Why::Game, Why::Keyboard, Why::NotGaming] {
            assert_eq!(Why::from_token(w.token()), Some(w));
        }
        assert_eq!(Why::from_token("something new"), None);
        assert_eq!(Why::NotGaming.token(), "not_gaming");
    }
}
