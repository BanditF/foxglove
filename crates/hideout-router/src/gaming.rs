// SPDX-License-Identifier: MIT
//! The hub's one "gaming" fact (contract section 8.8, v1.41).
//!
//! `hub.gaming` is a bool the hub publishes itself, `false` included, like `hub.safe_mode`. It
//! means "compute is held": it is true while either of these holds ([`holds_compute`] is the one
//! place that decides, and `hideout --gaming` exits 3 for exactly this):
//!
//! - the user's own toggle (`[gaming] on` in `hideout.toml`, the tray's **Gaming mode**);
//! - a game runs (v1.42): the app watch sees a process of the games list, until it ends.
//!
//! Foxglove's game mode (`keyboard.game_mode`) is only a hint for the UI and the lighting: it is
//! no evidence that the GPU or CPU is tied up, so it never holds compute. It is still counted for
//! display ([`derive`]), only while a live app owns the `keyboard.*` fact route (the cache keeps
//! the last value of an app that quit).
//!
//! `hub.gaming.why` says what [`derive`] shows, for Hideout's own tray and the control pipe's
//! `--gaming`: `toggle`, `game` or `keyboard`. `keyboard` can be there while `hub.gaming` is
//! false: that is the hint. No value when none applies. It is not a free read.
//!
//! The user can turn gaming off while a detection holds it on (the tray item is the one place that
//! can always be done from). The hub then ignores that input until it ends: here, until the game
//! layer goes off, or the app that reports it leaves, or the game exits. The override lives in memory only.

/// The fact: a bool, always published.
pub const FACT: &str = "hub.gaming";
/// The fact that says why gaming is on (`toggle` or `keyboard`); none while it is off.
pub const WHY_FACT: &str = "hub.gaming.why";
/// The fact the keyboard input reads.
pub const KEYBOARD_FACT: &str = "keyboard.game_mode";

/// Why gaming is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The user turned Gaming mode on.
    Toggle,
    /// A game from the games list runs.
    Game,
    /// Foxglove's keyboard is on its game layer: a hint, it holds no compute.
    Keyboard,
}

impl Why {
    /// The value of [`WHY_FACT`].
    pub fn token(self) -> &'static str {
        match self {
            Why::Toggle => "toggle",
            Why::Game => "game",
            Why::Keyboard => "keyboard",
        }
    }

    /// The reason in plain words, as the tray and `hideout --gaming` say it.
    pub fn words(self) -> &'static str {
        match self {
            Why::Toggle => "you turned it on",
            Why::Game => "game running",
            Why::Keyboard => "keyboard game layer",
        }
    }

    pub fn from_token(s: &str) -> Option<Why> {
        match s {
            "toggle" => Some(Why::Toggle),
            "game" => Some(Why::Game),
            "keyboard" => Some(Why::Keyboard),
            _ => None,
        }
    }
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
    /// The user turned gaming off while the keyboard input held it on.
    pub ignore_keyboard: bool,
    /// The app watch says a game from the list runs.
    pub game_running: bool,
    /// The user turned gaming off while a game held it on: ignored until that game ends.
    pub ignore_game: bool,
}

impl Inputs {
    /// Whether the keyboard input counts now (before the user's override).
    pub fn keyboard_counts(&self) -> bool {
        self.keyboard_game_mode && self.keyboard_owner_live
    }
}

/// Whether compute is held (what `hub.gaming` says): the user's toggle, or a game that runs and
/// was not turned off by the user. The keyboard's game layer never counts. A measured load above
/// the busy threshold joins here later (design: review/workbench/design-gaming-busy.md).
pub fn holds_compute(i: Inputs) -> bool {
    i.toggle || (i.game_running && !i.ignore_game)
}

/// What to show, and why: the hold's reason, or the keyboard layer as a hint. The user's own
/// toggle names itself first. The bool is "something to show", not "compute is held"; use
/// [`holds_compute`] for that.
pub fn derive(i: Inputs) -> (bool, Option<Why>) {
    if i.toggle {
        return (true, Some(Why::Toggle));
    }
    if i.game_running && !i.ignore_game {
        return (true, Some(Why::Game));
    }
    if i.keyboard_counts() && !i.ignore_keyboard {
        return (true, Some(Why::Keyboard));
    }
    (false, None)
}

/// The state as the hub's own programs read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    /// Compute is held ([`holds_compute`]): `hub.gaming`, and exit 3 of `--gaming`.
    pub on: bool,
    /// The reason to show ([`derive`]); `Keyboard` with `on` false is the hint.
    pub why: Option<Why>,
}

impl View {
    pub const OFF: View = View {
        on: false,
        why: None,
    };

    /// What `hideout.exe --gaming` prints: `on (<why>)`, `off`, or `off (<hint>)` while only the
    /// keyboard layer is on.
    pub fn line(&self) -> String {
        match (self.on, self.why) {
            (true, Some(w)) => format!("on ({})", w.words()),
            (true, None) => "on".into(),
            (false, Some(Why::Keyboard)) => {
                format!(
                    "off ({} is on: a hint, nothing is held)",
                    Why::Keyboard.words()
                )
            }
            (false, _) => "off".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn i(toggle: bool, game_mode: bool, live: bool, ignore: bool) -> Inputs {
        Inputs {
            toggle,
            keyboard_game_mode: game_mode,
            keyboard_owner_live: live,
            ignore_keyboard: ignore,
            ..Inputs::default()
        }
    }

    /// The whole truth table: 64 rows.
    #[test]
    fn derive_truth_table() {
        for bits in 0u8..64 {
            let b = |n: u8| bits & (1 << n) != 0;
            let (t, g, l, x, run, ig) = (b(0), b(1), b(2), b(3), b(4), b(5));
            let got = derive(Inputs {
                game_running: run,
                ignore_game: ig,
                ..i(t, g, l, x)
            });
            let want = if t {
                (true, Some(Why::Toggle))
            } else if run && !ig {
                (true, Some(Why::Game))
            } else if g && l && !x {
                (true, Some(Why::Keyboard))
            } else {
                (false, None)
            };
            assert_eq!(
                got, want,
                "toggle {t} game_mode {g} owner_live {l} ignore {x} game {run} ignore_game {ig}"
            );
        }
    }

    /// Who holds compute: the 64 rows against an independent formula.
    #[test]
    fn holds_compute_truth_table() {
        for bits in 0u8..64 {
            let b = |n: u8| bits & (1 << n) != 0;
            let (t, g, l, x, run, ig) = (b(0), b(1), b(2), b(3), b(4), b(5));
            let inp = Inputs {
                game_running: run,
                ignore_game: ig,
                ..i(t, g, l, x)
            };
            let want = t || (run && !ig);
            assert_eq!(
                holds_compute(inp),
                want,
                "toggle {t} game_mode {g} owner_live {l} ignore {x} game {run} ignore_game {ig}"
            );
        }
    }

    /// The decision of 12/16: the game layer alone holds nothing, however it is set.
    #[test]
    fn a_keyboard_only_state_shows_a_hint_and_holds_no_compute() {
        for ignore in [false, true] {
            let inp = i(false, true, true, ignore);
            assert!(!holds_compute(inp), "ignore {ignore}");
        }
        let inp = i(false, true, true, false);
        assert_eq!(derive(inp), (true, Some(Why::Keyboard)));
        let v = View {
            on: holds_compute(inp),
            why: derive(inp).1,
        };
        assert!(!v.on);
        assert_eq!(
            v.line(),
            "off (keyboard game layer is on: a hint, nothing is held)"
        );
    }

    #[test]
    fn a_stale_keyboard_value_with_no_live_owner_is_off() {
        assert_eq!(derive(i(false, true, false, false)), (false, None));
    }

    #[test]
    fn the_line_says_why_or_off() {
        let on = View {
            on: true,
            why: Some(Why::Keyboard),
        };
        assert_eq!(on.line(), "on (keyboard game layer)");
        let game = View {
            on: true,
            why: Some(Why::Game),
        };
        assert_eq!(game.line(), "on (game running)");
        assert_eq!(View::OFF.line(), "off");
    }

    #[test]
    fn tokens_round_trip() {
        for w in [Why::Toggle, Why::Game, Why::Keyboard] {
            assert_eq!(Why::from_token(w.token()), Some(w));
        }
        assert_eq!(Why::from_token("something new"), None);
    }
}
