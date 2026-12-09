// SPDX-License-Identifier: MIT
//! The hub's one "gaming" fact (contract section 8.8, v1.41).
//!
//! `hub.gaming` is a bool the hub publishes itself, `false` included, like `hub.safe_mode`. It is
//! true while any of these holds ([`derive`] is the one place that decides):
//!
//! - the user's own toggle (`[gaming] on` in `hideout.toml`, the tray's **Gaming mode**);
//! - Foxglove's game mode (`keyboard.game_mode`), counted only while a live app owns the
//!   `keyboard.*` fact route. The cache keeps the last value of an app that quit, so without that
//!   rule a Foxglove that quit in game mode would hold the fact on for good.
//!
//! - a game runs (v1.42): the app watch sees a process of the games list, until it ends.
//!
//! `hub.gaming.why` says which one, for Hideout's own tray and the control pipe's `--gaming`:
//! `toggle`, `game` or `keyboard`, and no value while gaming is off. It is not a free read.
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
    /// Foxglove's keyboard is on its game layer.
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

/// Whether gaming is on, and why. The user's own toggle names itself first.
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
    pub on: bool,
    pub why: Option<Why>,
}

impl View {
    pub const OFF: View = View {
        on: false,
        why: None,
    };

    /// What `hideout.exe --gaming` prints: `on (<why>)` or `off`.
    pub fn line(&self) -> String {
        match (self.on, self.why) {
            (true, Some(w)) => format!("on ({})", w.words()),
            (true, None) => "on".into(),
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
