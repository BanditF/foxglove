//! (Gaming v2, PR C) What the Workbench says while Gaming mode holds work, and what it says when
//! it can't tell. The hold itself is the hub's `hub.gaming` bool and nothing else: this module
//! only chooses words. It reads two more facts (contract 1.50), `hub.gaming.why` (`toggle` or
//! `game`) and `hub.gaming.games` (`{check, running, set_aside}`), and every page that said
//! "while you're gaming" now names the game, or the toggle, and says what to press.
//!
//! What must hold:
//! - Only `hub.gaming` true holds. A check that is `checking` or `unavailable`, a game the user
//!   set aside (`not_gaming`) and a missing reading hold nothing, ever ([`Cause`] only says why).
//! - A missing reading is never "off" silently: an app without the two reads (or on an older
//!   hub) keeps today's words word for word ([`Cause::Unnamed`]); a check that is still running or
//!   can't run says so on the Engines section ([`Reading::note`]), and holds nothing.
//! - No word of the plan's list of internal parts appears in any line here, every line says what
//!   to press or what carries on by itself, and each line is its own accessible name.

use serde_json::Value;

/// The reason fact (contract 1.41, `toggle`, `game`, `keyboard`, `not_gaming`).
pub const WHY_FACT: &str = "hub.gaming.why";
/// The games fact (contract 1.50): `{"check", "running", "set_aside"}`.
pub const GAMES_FACT: &str = "hub.gaming.games";
/// The longest game name shown; the hub cuts to the same.
pub const NAME_MAX: usize = 30;

/// The Engines section's line while the check for games is still starting (the app watch's
/// first scan isn't done). Nothing is held and nothing says "off".
pub const CHECKING: &str = "Checking whether a game is running. If this stays, quit Hideout from the tray menu and start it again.";
/// The same, once the check ended or could not start.
pub const UNAVAILABLE: &str = "Hideout can't check for games right now, so nothing pauses for them. Turn on Gaming mode in the tray menu while you play.";

/// Today's words, said when no reason is known (no permission for the reads, an older hub, or
/// a reading that doesn't name the cause).
pub const ENGINE_UNNAMED: &str =
    "Paused while you're gaming. Turn off Gaming mode in the tray menu to continue.";
pub const TURN_UNNAMED: &str =
    "Paused while you're gaming. Turn off Gaming mode in the tray menu, then press Retry.";
pub const SEARCH_UNNAMED: &str = "Search is paused while you're gaming. It carries on by itself when Gaming mode is off in the tray menu.";

/// The toggle holds (the user turned Gaming mode on).
pub const ENGINE_TOGGLE: &str =
    "Paused because you turned on Gaming mode. Turn it off in the tray menu to continue.";
pub const TURN_TOGGLE: &str =
    "Paused because you turned on Gaming mode. Turn it off in the tray menu, then press Retry.";
pub const SETUP_UNNAMED: &str = "Setting up is paused while you're gaming. It carries on by itself when Gaming mode is off in the tray menu.";
pub const SETUP_TOGGLE: &str = "Setting up is paused because you turned on Gaming mode. It carries on by itself when you turn it off in the tray menu.";
pub const SEARCH_TOGGLE: &str = "Search is paused because you turned on Gaming mode. It carries on by itself when you turn it off in the tray menu.";

/// What the hub's check says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    Ok,
    Checking,
    Unavailable,
}

/// `hub.gaming.games` as told. A value of another shape is no reading at all
/// ([`Games::from_value`] is None), never a guess.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Games {
    pub check: Check,
    /// The games that hold, in start order.
    pub running: Vec<String>,
    /// The games the user set aside that still run (they hold nothing).
    pub set_aside: Vec<String>,
}

fn names(v: &Value) -> Option<Vec<String>> {
    v.as_array()?
        .iter()
        .map(|n| n.as_str().map(shown))
        .collect::<Option<Vec<_>>>()
}

/// A game's name as shown: no control characters, at most [`NAME_MAX`] characters.
pub fn shown(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim();
    if clean.chars().count() <= NAME_MAX {
        clean.to_string()
    } else {
        let cut: String = clean.chars().take(NAME_MAX).collect();
        format!("{}\u{2026}", cut.trim_end())
    }
}

impl Games {
    pub fn from_value(v: &Value) -> Option<Games> {
        let check = match v.get("check")?.as_str()? {
            "ok" => Check::Ok,
            "checking" => Check::Checking,
            "unavailable" => Check::Unavailable,
            _ => return None,
        };
        Some(Games {
            check,
            running: names(v.get("running")?)?,
            set_aside: names(v.get("set_aside")?)?,
        })
    }
}

/// Why compute is held, for the words only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Cause {
    /// Not told: today's words.
    #[default]
    Unnamed,
    /// The user turned Gaming mode on.
    Toggle,
    /// These games run (never empty).
    Games(Vec<String>),
}

/// What the app was last told of the reason and the games.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// `hub.gaming.why`, the token as told (None: no value, no permission or an older hub).
    pub why: Option<String>,
    pub games: Option<Games>,
}

impl Reading {
    /// Why `hub.gaming` (`on`) holds. Only a reason the hub names is said: `game` with names
    /// from the games fact, or `toggle`. Anything else keeps today's words.
    pub fn cause(&self, on: bool) -> Cause {
        if !on {
            return Cause::Unnamed;
        }
        match self.why.as_deref() {
            Some("toggle") => Cause::Toggle,
            Some("game") => match &self.games {
                Some(g) if !g.running.is_empty() => Cause::Games(g.running.clone()),
                _ => Cause::Unnamed,
            },
            _ => Cause::Unnamed,
        }
    }

    /// The Engines section's line when nothing is held and the check can't say no game runs.
    /// With the toggle on the hold's own words show instead, and a reading that isn't there says
    /// nothing (today's page).
    pub fn note(&self, on: bool) -> Option<&'static str> {
        if on {
            return None;
        }
        match self.games.as_ref()?.check {
            Check::Ok => None,
            Check::Checking => Some(CHECKING),
            Check::Unavailable => Some(UNAVAILABLE),
        }
    }
}

/// `Escape from Tarkov`, `Escape from Tarkov and Rust`, `Escape from Tarkov and 2 other games`.
pub fn games_phrase(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, rest @ ..] => format!("{a} and {} other games", rest.len()),
    }
}

impl Cause {
    fn games(&self) -> Option<(String, &'static str, &'static str)> {
        match self {
            Cause::Games(n) => {
                let many = n.len() > 1;
                Some((
                    games_phrase(n),
                    if many { "are" } else { "is" },
                    if many {
                        "the games close"
                    } else {
                        "the game closes"
                    },
                ))
            }
            _ => None,
        }
    }

    /// The Engines line and the prewarm line.
    pub fn engine(&self) -> String {
        match self.games() {
            Some((g, be, _)) => format!(
                "Paused while {g} {be} running. Not playing? Choose \"I'm not gaming\" in the tray menu."
            ),
            None if *self == Cause::Toggle => ENGINE_TOGGLE.into(),
            None => ENGINE_UNNAMED.into(),
        }
    }

    /// A failed turn: the same, and the step that is needed, Retry.
    pub fn turn(&self) -> String {
        match self.games() {
            Some((g, be, _)) => format!(
                "Paused while {g} {be} running. Not playing? Choose \"I'm not gaming\" in the tray menu, then press Retry."
            ),
            None if *self == Cause::Toggle => TURN_TOGGLE.into(),
            None => TURN_UNNAMED.into(),
        }
    }

    /// Project search's line.
    pub fn search(&self) -> String {
        match self.games() {
            Some((g, be, closes)) => format!(
                "Search is paused while {g} {be} running. It carries on by itself when {closes}, or choose \"I'm not gaming\" in the tray menu."
            ),
            None if *self == Cause::Toggle => SEARCH_TOGGLE.into(),
            None => SEARCH_UNNAMED.into(),
        }
    }

    /// Setting up the picture and video maker (G4f): the search family's words. The press of Set up
    /// while this holds starts it by itself when the hold ends.
    pub fn setup(&self) -> String {
        match self.games() {
            Some((g, be, closes)) => format!(
                "Setting up is paused while {g} {be} running. It carries on by itself when {closes}, or choose \"I'm not gaming\" in the tray menu."
            ),
            None if *self == Cause::Toggle => SETUP_TOGGLE.into(),
            None => SETUP_UNNAMED.into(),
        }
    }

    /// Making's line, with how many jobs wait.
    pub fn making(&self, waiting: usize) -> String {
        match self.games() {
            Some((g, be, closes)) => format!(
                "Paused while {g} {be} running: {waiting} waiting. Making carries on by itself when {closes}, or choose \"I'm not gaming\" in the tray menu."
            ),
            None if *self == Cause::Toggle => format!(
                "Paused because you turned on Gaming mode: {waiting} waiting. Making carries on by itself when you turn it off in the tray menu."
            ),
            None => crate::generate::words::paused(waiting),
        }
    }

    /// The log's words (`local start not asked: ...`): the game is named, never user copy.
    pub fn diag(&self) -> String {
        match self.games() {
            Some((g, be, _)) => format!("{g} {be} running"),
            None if *self == Cause::Toggle => "you turned on Gaming mode".into(),
            None => "Gaming mode is on".into(),
        }
    }
}
