// SPDX-License-Identifier: MIT
//! What the tray icon says about the modules (docs/hideout-supervisor-ux.md, "Tray quiet rule"):
//! a red dot only for a stopped module and one that needs a newer Hideout, an amber dot for safe
//! mode, and nothing for restarts, updates or starts. While a search for the module that breaks
//! Hideout runs (#1033) the amber dot stays and the line says where it is. Fed from the hub's facts on the router's
//! thread; the UI thread applies a change once (`take_change`), so a restart never wakes it.

use crate::icon::State;
use hideout_router::gaming::Reading;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

/// The menu's status line while there are no modules at all (and only then).
pub const QUIET_LINE: &str = "No apps yet";
/// Modules exist but none is running (all turned off).
pub const NONE_RUNNING: &str = "No app is running";
/// The menu's status line while Hideout is paused.
pub const PAUSED_LINE: &str = "Paused";

/// The tray's **Gaming mode** item (contract v1.41): checked exactly while `hub.gaming` is on.
/// Its words name the reason (docs: ux-plan-gaming-tray.md): the game that runs, "turned on by
/// you", "off, you said you're not gaming", or that Hideout is checking or can't check. The
/// keyboard's game layer alone leaves the item plain and unchecked (it pauses nothing).
pub const GAMING_LABEL: &str = "Gaming mode";
/// The plain item that sets the games running now aside (shown only while a game holds).
pub const NOT_GAMING_LABEL: &str = "I'm not gaming";
/// The item until the hub has said which games run (and never "off" before that).
pub const GAMING_CHECKING: &str = "Gaming mode: checking for games\u{2026}";
/// The item (and the strip) while the hub can't see games.
pub const GAMING_CANT_CHECK: &str = "Gaming mode: can't check for games";
/// The item while the user said they're not gaming and the set-aside game still runs.
pub const GAMING_SET_ASIDE: &str = "Gaming mode: off, you said you're not gaming";

/// What the tray's Gaming mode item shows, and whether **I'm not gaming** is in the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GamingItem {
    pub checked: bool,
    pub text: String,
    /// **I'm not gaming** is in the menu: only while a game is what holds compute.
    pub not_gaming: bool,
}

impl GamingItem {
    /// What the tray starts with, before any fact: checking, not off.
    pub fn initial() -> GamingItem {
        GamingItem {
            checked: false,
            text: GAMING_CHECKING.into(),
            not_gaming: false,
        }
    }
}

/// What `hub.gaming.games` said (contract v1.50).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Games {
    check: hideout_router::gaming::Check,
    running: Vec<String>,
    set_aside: Vec<String>,
}

/// Whether the three gaming facts describe one state. The hub sends them one after the other, so
/// a reader sees "off" with the reason still "game", or a game's reason before its name: those are
/// not shown (the last agreeing state stays). A game that holds is named; off holds no game, and
/// "set aside" names the game set aside.
fn gaming_agrees(r: &Reading) -> bool {
    use hideout_router::gaming::Why;
    if r.on {
        return r.why != Some(Why::Game) || !r.running.is_empty();
    }
    match r.why {
        Some(Why::Toggle | Why::Game) => false,
        Some(Why::NotGaming) => r.running.is_empty() && !r.set_aside.is_empty(),
        _ => r.running.is_empty(),
    }
}

fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Words whose loss would turn a line into its opposite ("Art is not running").
const NEGATIONS: &[&str] = &[
    "not", "no", "never", "stopped", "can't", "couldn't", "isn't", "won't", "didn't",
];

/// "Hideout · line" plus the gaming `suffix`, in at most [`TIP_MAX`] UTF-16 units: the suffix is
/// whole, the line is cut at a word boundary with "…", and a line that can't be cut without losing
/// a "not" (or can't keep one word) goes, leaving the product name and the suffix.
pub(crate) fn fit_tip(product: &str, line: &str, suffix: &str) -> String {
    let full = format!("{product} \u{b7} {line}");
    if units(&full) + units(suffix) <= TIP_MAX {
        return full + suffix;
    }
    let head = format!("{product} \u{b7} ");
    let room = TIP_MAX.saturating_sub(units(suffix));
    let words: Vec<&str> = line.split(' ').collect();
    let mut kept = String::new();
    let mut n = 0;
    for w in &words {
        let cand = if kept.is_empty() {
            (*w).to_string()
        } else {
            format!("{kept} {w}")
        };
        if units(&head) + units(&cand) + 1 > room {
            break;
        }
        kept = cand;
        n += 1;
    }
    let loses_a_not = words[n..].iter().any(|w| {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'');
        NEGATIONS.contains(&w.to_lowercase().as_str())
    });
    if kept.is_empty() || loses_a_not {
        return format!("{product}{suffix}");
    }
    format!("{head}{kept}\u{2026}{suffix}")
}

/// "A is running", "A and B are running", "A and 2 other games are running".
fn games_said(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [a] => format!("{a} is running"),
        [a, b] => format!("{a} and {b} are running"),
        [a, rest @ ..] => format!("{a} and {} other games are running", rest.len()),
    }
}

/// The longest tray tooltip Windows shows (127 characters and the end mark).
pub(crate) const TIP_MAX: usize = 127;

/// The longest module name a tray line shows whole.
const NAME_MAX: usize = 30;

/// "Art, update waiting for you": a state's words after the app's name, as a tab says them
/// (the first letter goes lower case).
fn said_after(name: &str, words: &str) -> String {
    let mut c = words.chars();
    match c.next() {
        Some(f) => format!("{name}, {}{}", f.to_lowercase(), c.as_str()),
        None => name.to_string(),
    }
}

/// "1 app is running", "3 apps are running".
pub fn running_line(n: usize) -> String {
    if n == 1 {
        "1 app is running".into()
    } else {
        format!("{n} apps are running")
    }
}

/// What a module's state says in the tray when nobody has to act, most pressing first: the
/// order the status line picks.
const NOTES: &[&str] = &[
    "needs-ok",
    "couldnt-start",
    "quarantined",
    "update-waiting",
    "update-busy",
    "updating",
    "restarting",
    "starting",
    "waiting",
];

/// Lease families the tray menu offers Resume for (#1142, contract §8.5 v1.17): the family, the
/// item's words, how the holders are introduced, and the words when nobody holds it but the
/// provider still owes a resume (`owed`, v1.23, #1420: the family is in the fact as `[]`). One
/// item, only while a lease of it is held or owed; the status line and the icon stay quiet (a
/// pause somebody asked for doesn't need the user).
const RESUMES: &[(&str, &str, &str, &str)] = &[(
    "wallpaper-engine",
    "Resume wallpapers",
    "paused by",
    "didn't resume last time",
)];

/// "Arete", "Arete and Render queue", "Arete and 2 more".
fn holder_words(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, rest @ ..] => format!("{a} and {} more", rest.len()),
    }
}

/// Why a module needs the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Need {
    Stopped,
    NeedsHub,
    /// Its publisher withdrew the running version (#1026).
    Withdrawn,
}

/// The games fact: none for a value that isn't one (the check is then still `checking`). A check
/// word this tray doesn't know reads "can't check", never "ok".
fn parse_games(v: &serde_json::Value) -> Option<Games> {
    use hideout_router::gaming::{short_name, Check};
    let o = v.as_object()?;
    let check = match o.get("check")?.as_str()? {
        "ok" => Check::Ok,
        "checking" => Check::Checking,
        _ => Check::Unavailable,
    };
    let names = |k: &str| -> Vec<String> {
        o.get(k)
            .and_then(|a| a.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|n| n.as_str())
                    .map(short_name)
                    .collect()
            })
            .unwrap_or_default()
    };
    Some(Games {
        check,
        running: names("running"),
        set_aside: names("set_aside"),
    })
}

/// The tray's view of the modules.
#[derive(Debug, Default)]
pub struct Marks {
    names: BTreeMap<String, String>,
    /// In the order the modules came to need the user: the first is the root cause named.
    needs: Vec<(String, Need)>,
    safe_mode: bool,
    paused: bool,
    /// What the tray shows now (the last `take_change`).
    shown: Option<(State, String, String)>,
    /// Whether the tray menu has **Start normally** now (the last `take_safe_change`).
    shown_safe: Option<bool>,
    /// The search's tray words (#1033), `None` without one.
    search: Option<hideout_supervisor::bisect::Tray>,
    /// What the menu's search items show now (the last `take_search_change`).
    shown_search: Option<Option<hideout_supervisor::bisect::Tray>>,
    /// Who holds leases, per provider and family (the hub fact `module.<id>.lease_holders`).
    holders: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    /// What the menu's Resume item shows now (the last `take_resume_change`).
    shown_resume: Option<Option<String>>,
    /// The apps the watch has seen (`apps.seen.<name>` is true), for Home's Connected.
    seen: BTreeSet<String>,
    /// Each module's state fact (`module.<id>.state`), as the hub published it.
    states: BTreeMap<String, String>,
    /// Why an install-failed module failed (`module.<id>.failed`: "ok" or "launch").
    failed: BTreeMap<String, String>,
    /// The modules safe mode holds (`module.<id>.held` is true, #1517).
    held_apps: BTreeSet<String>,
    /// The apps that are on in Hideout and can run on their own (#1705).
    on_its_own: BTreeSet<String>,
    /// The "Run … on its own" items the menu has now (the last `take_on_its_own_change`).
    shown_on_its_own: Vec<(String, String)>,
    /// This hub runs on a folder of its own: "Hideout (lab)".
    lab: bool,
    /// `hub.gaming`, `hub.gaming.why` and `hub.gaming.games` as the hub published them
    /// (contract v1.41, v1.50). Without the games fact the check is still `checking`.
    gaming: bool,
    gaming_why: Option<hideout_router::gaming::Why>,
    games: Option<Games>,
    /// The last reading whose three facts agree (see `gaming_agrees`): the hub publishes
    /// `hub.gaming`, `.why` and `.games` one after the other, and the tray never shows a mix of
    /// two states in between.
    settled: Option<Reading>,
    /// What the menu's Gaming mode item shows now (the last `take_gaming_change`).
    shown_gaming: Option<GamingItem>,
}

impl Marks {
    /// A module's name for people, from its manifest.
    pub fn name(&mut self, id: &str, name: &str) {
        self.names.insert(id.into(), name.into());
    }

    /// A module left the inventory (Remove from Hideout): the tray forgets everything it knew of it,
    /// so "No apps yet" returns when it was the last one.
    pub fn forget(&mut self, id: &str) {
        self.names.remove(id);
        self.states.remove(id);
        self.failed.remove(id);
        self.held_apps.remove(id);
        self.holders.remove(id);
        self.on_its_own.remove(id);
        self.needs.retain(|(n, _)| n != id);
    }

    /// A hub on a folder of its own says "Hideout (lab)" in its tooltip.
    pub fn set_lab(&mut self, on: bool) {
        self.lab = on;
    }

    fn product(&self) -> &'static str {
        if self.lab {
            crate::PRODUCT_LAB
        } else {
            crate::PRODUCT
        }
    }

    /// The name in a line, cut with an ellipsis past [`NAME_MAX`] characters so the tooltip
    /// stays inside Windows' 127. `None` when none is known: a line never shows the id (#1561).
    fn module_name(&self, id: &str) -> Option<String> {
        let name = hideout_supervisor::words::app_name(id, self.names.get(id)?)?;
        Some(if name.chars().count() <= NAME_MAX {
            name.to_string()
        } else {
            let head: String = name.chars().take(NAME_MAX - 1).collect();
            format!("{}\u{2026}", head.trim_end())
        })
    }

    /// What a line about `id` starts with.
    fn subject(&self, id: &str) -> String {
        self.module_name(id).unwrap_or_else(|| "An app".into())
    }

    /// What names `id` further into a line.
    fn object(&self, id: &str) -> String {
        self.module_name(id).unwrap_or_else(|| "the app".into())
    }

    /// The note a module's state gives (a member of [`NOTES`]), `None` for a quiet one.
    fn note(&self, id: &str) -> Option<&'static str> {
        let state = self.states.get(id)?.as_str();
        Some(match state {
            // No known cause is still a failure: the safe generic line.
            "install-failed" => match self.failed.get(id).map(String::as_str) {
                Some("ok") => "needs-ok",
                _ => "couldnt-start",
            },
            "quarantined" => "quarantined",
            "update-waiting" => "update-waiting",
            "update-busy" => "update-busy",
            "updating" => "updating",
            "restarting" => "restarting",
            "starting" => "starting",
            "waiting" => "waiting",
            _ => return None,
        })
    }

    /// The plain line for a module and a note: names the module, never an id.
    fn note_line(&self, id: &str, note: &str) -> String {
        let name = self.subject(id);
        match note {
            "needs-ok" => format!("{name} needs your OK"),
            "couldnt-start" => format!("{name} couldn't start"),
            "quarantined" => hideout_supervisor::words::quarantined_title(&name),
            // The row's, the tab's and the page's own words, after the name.
            "update-waiting" => said_after(&name, hideout_supervisor::words::UPDATE_WAITING),
            "update-busy" => said_after(&name, hideout_supervisor::words::UPDATE_READY),
            "updating" => said_after(&name, hideout_supervisor::words::UPDATING),
            "restarting" => format!("{name} is restarting"),
            "starting" => format!("{name} is starting"),
            _ => format!("{name} is waiting for another app"),
        }
    }

    /// The status line when no module needs the red dot: the most pressing note, else how many
    /// run. "No apps yet" only when Hideout knows no module at all.
    fn quiet_line(&self) -> String {
        for want in NOTES {
            if let Some(id) = self.states.keys().find(|id| self.note(id) == Some(*want)) {
                return self.note_line(id, want);
            }
        }
        if self.names.is_empty() && self.states.is_empty() {
            return QUIET_LINE.into();
        }
        match self.states.values().filter(|s| *s == "running").count() {
            0 => NONE_RUNNING.into(),
            n => running_line(n),
        }
    }

    /// A hub fact. Only `module.<id>.state`, `.failed`, `.held` and `.lease_holders`,
    /// `apps.seen.<name>` and `hub.safe_mode` matter here.
    pub fn fact(&mut self, key: &str, value: &serde_json::Value) {
        if key == hideout_router::gaming::FACT {
            self.gaming = value.as_bool() == Some(true);
            self.settle();
            return;
        }
        if key == hideout_router::gaming::GAMES_FACT {
            self.games = parse_games(value);
            self.settle();
            return;
        }
        if key == hideout_router::gaming::WHY_FACT {
            self.gaming_why = value
                .as_str()
                .and_then(hideout_router::gaming::Why::from_token);
            self.settle();
            return;
        }
        if key == "hub.safe_mode" {
            self.safe_mode = value.as_bool() == Some(true);
            return;
        }
        if let Some(name) = key.strip_prefix("apps.seen.") {
            if value.as_bool() == Some(true) {
                self.seen.insert(name.into());
            } else {
                self.seen.remove(name);
            }
            return;
        }
        let holders_suffix = format!(".{}", hideout_contract::lease::HOLDERS_FACT);
        if let Some(id) = key
            .strip_prefix("module.")
            .and_then(|r| r.strip_suffix(holders_suffix.as_str()))
        {
            let families: BTreeMap<String, Vec<String>> =
                serde_json::from_value(value.clone()).unwrap_or_default();
            if families.is_empty() {
                self.holders.remove(id);
            } else {
                self.holders.insert(id.into(), families);
            }
            return;
        }
        if let Some(id) = key
            .strip_prefix("module.")
            .and_then(|r| r.strip_suffix(".failed"))
        {
            match value.as_str() {
                Some(f) => self.failed.insert(id.into(), f.into()),
                None => self.failed.remove(id),
            };
            return;
        }
        if let Some(id) = key
            .strip_prefix("module.")
            .and_then(|r| r.strip_suffix(".held"))
        {
            if value.as_bool() == Some(true) {
                self.held_apps.insert(id.into());
            } else {
                self.held_apps.remove(id);
            }
            return;
        }
        let Some(id) = key
            .strip_prefix("module.")
            .and_then(|r| r.strip_suffix(".state"))
        else {
            return;
        };
        match value.as_str() {
            Some(s) => self.states.insert(id.into(), s.into()),
            None => self.states.remove(id),
        };
        let need = match value.as_str() {
            Some("crash-stopped" | "crash-looped") => Some(Need::Stopped),
            Some("needs-hub") => Some(Need::NeedsHub),
            Some("revoked") => Some(Need::Withdrawn),
            _ => None,
        };
        let at = self.needs.iter().position(|(i, _)| i == id);
        match (need, at) {
            // Still needing the user keeps its place in the order.
            (Some(n), Some(i)) => self.needs[i].1 = n,
            (Some(n), None) => self.needs.push((id.into(), n)),
            (None, Some(i)) => {
                self.needs.remove(i);
            }
            (None, None) => {}
        }
    }

    pub fn set_paused(&mut self, on: bool) {
        self.paused = on;
    }

    /// The search's tray words (#1033).
    pub fn set_search(&mut self, s: Option<hideout_supervisor::bisect::Tray>) {
        self.search = s;
    }

    /// Whether `hub.gaming` is on now, whatever the reason (the strip and the item use
    /// [`Self::gaming_strip_text`] and [`Self::gaming_item`]).
    pub fn gaming_on(&self) -> bool {
        self.gaming
    }

    /// Where gaming stands, as `hideout --gaming` reads it: what holds, why, whether the hub can
    /// see games, and the games by name. Without the games fact the check is `checking`.
    pub fn gaming_reading(&self) -> Reading {
        self.settled.clone().unwrap_or_else(|| self.live_reading())
    }

    /// Takes the facts as they are now as the reading, unless they are between two states.
    fn settle(&mut self) {
        let live = self.live_reading();
        if gaming_agrees(&live) {
            self.settled = Some(live);
        }
    }

    /// The facts as they are now, whether or not they agree yet.
    fn live_reading(&self) -> Reading {
        use hideout_router::gaming::{Check, Why};
        let (check, running, set_aside) = match &self.games {
            Some(g) => (g.check, g.running.clone(), g.set_aside.clone()),
            None => (Check::Checking, Vec::new(), Vec::new()),
        };
        Reading {
            on: self.gaming,
            why: self.gaming_why,
            check,
            toggle: self.gaming && self.gaming_why == Some(Why::Toggle),
            keyboard: self.gaming_why == Some(Why::Keyboard),
            running,
            set_aside,
        }
    }

    /// What names the reason in the item and the tooltip while gaming is on: "turned on by you",
    /// "Escape from Tarkov is running" (a game that holds), none for a reason this tray doesn't know.
    fn gaming_reason(&self, r: &Reading) -> Option<String> {
        use hideout_router::gaming::Why;
        match r.why? {
            Why::Toggle => Some("turned on by you".into()),
            Why::Game => Some(
                Some(games_said(&r.running))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| Why::Game.words().into()),
            ),
            _ => None,
        }
    }

    /// The Gaming mode item (the 11 rows of the plan's truth table): checked exactly while
    /// compute is held. Unknown (checking, can't check) is said and never checked, so it never
    /// poses as off or as on. **I'm not gaming** is in the menu only while a game holds.
    pub fn gaming_item(&self) -> GamingItem {
        use hideout_router::gaming::{Check, Why};
        let r = self.gaming_reading();
        if r.on {
            let text = match self.gaming_reason(&r) {
                Some(why) => format!("{GAMING_LABEL}: {why}"),
                None => GAMING_LABEL.to_string(),
            };
            return GamingItem {
                checked: true,
                text,
                not_gaming: r.why == Some(Why::Game),
            };
        }
        let text = match r.check {
            Check::Checking => GAMING_CHECKING,
            Check::Unavailable => GAMING_CANT_CHECK,
            Check::Ok if r.why == Some(Why::NotGaming) => GAMING_SET_ASIDE,
            Check::Ok => GAMING_LABEL,
        };
        GamingItem {
            checked: false,
            text: text.into(),
            not_gaming: false,
        }
    }

    /// The status strip's Gaming mode text: exactly the tray item's words while it is checked and
    /// while the hub can't check (that lasts, and says what to do); none otherwise (one source
    /// for both). While it is still checking there is no strip item (it lasts a moment).
    pub fn gaming_strip_text(&self) -> Option<String> {
        use hideout_router::gaming::Check;
        let item = self.gaming_item();
        (item.checked || self.gaming_reading().check == Check::Unavailable && !self.gaming)
            .then_some(item.text)
    }

    /// The suffix without the names, for names too long to fit the tooltip.
    pub(crate) fn gaming_tip_short(&self, suffix: &str) -> String {
        if self.gaming_reading().on {
            format!(" \u{b7} {GAMING_LABEL} is on")
        } else {
            suffix.to_string()
        }
    }

    /// The tray tooltip's suffix: " \u{b7} Gaming mode is on (Escape from Tarkov is running)" while
    /// compute is held, " \u{b7} Gaming mode: can't check for games" while games can't be seen. None
    /// otherwise (off, only the keyboard layer, set aside, still checking).
    pub(crate) fn gaming_tip_suffix(&self) -> Option<String> {
        use hideout_router::gaming::Check;
        let r = self.gaming_reading();
        if !r.on {
            return (r.check == Check::Unavailable).then(|| format!(" \u{b7} {GAMING_CANT_CHECK}"));
        }
        Some(match self.gaming_reason(&r) {
            Some(why) => format!(" \u{b7} {GAMING_LABEL} is on ({why})"),
            None => format!(" \u{b7} {GAMING_LABEL} is on"),
        })
    }

    /// The Gaming mode item, when it differs from what the menu has.
    pub fn take_gaming_change(&mut self) -> Option<GamingItem> {
        let now = self.gaming_item();
        if self.shown_gaming.as_ref() == Some(&now) {
            return None;
        }
        self.shown_gaming = Some(now.clone());
        Some(now)
    }

    /// The menu's Resume item (#1142): its words while a family it has words for is held.
    pub fn resume_item(&self) -> Option<String> {
        self.held().map(|(words, why)| format!("{words} ({why})"))
    }

    /// Home's Connected line while the wallpapers are held: "Paused by Arete."
    pub fn paused_line(&self) -> Option<String> {
        let (_, why) = self.held()?;
        let mut c = why.chars();
        let first = c.next()?.to_uppercase();
        Some(format!("{first}{}.", c.as_str()))
    }

    /// The apps the watch has seen, by name.
    pub fn seen_apps(&self) -> Vec<String> {
        self.seen.iter().cloned().collect()
    }

    /// The held family the Resume item stands for: its words and why ("paused by Arete").
    fn held(&self) -> Option<(&'static str, String)> {
        RESUMES.iter().find_map(|(family, words, by, owed)| {
            let mut names: Vec<String> = self
                .holders
                .values()
                .filter_map(|f| f.get(*family))
                .flatten()
                .cloned()
                .collect();
            names.sort();
            names.dedup();
            if !names.is_empty() {
                return Some((*words, format!("{by} {}", holder_words(&names))));
            }
            // Nobody holds it, but a provider still owes the resume: the family is there, empty.
            let owed_here = self.holders.values().any(|f| f.contains_key(*family));
            owed_here.then(|| (*words, owed.to_string()))
        })
    }

    /// What Resume ends: (provider, family) for each held family the item stands for.
    pub fn resume_targets(&self) -> Vec<(String, String)> {
        let Some((family, ..)) = RESUMES
            .iter()
            .find(|(f, ..)| self.holders.values().any(|h| h.contains_key(*f)))
        else {
            return Vec::new();
        };
        self.holders
            .iter()
            .filter(|(_, h)| h.contains_key(*family))
            .map(|(p, _)| (p.clone(), family.to_string()))
            .collect()
    }

    /// Whether app `id`, which can run on its own, is saved on in Hideout (#1705).
    pub fn set_on_its_own(&mut self, id: &str, saved_on: bool) {
        if saved_on {
            self.on_its_own.insert(id.into());
        } else {
            self.on_its_own.remove(id);
        }
    }

    /// The menu's "Run … on its own" items (#1705): the app and its words. An app without a
    /// name yet has none.
    pub fn on_its_own_items(&self) -> Vec<(String, String)> {
        self.on_its_own
            .iter()
            .filter_map(|id| {
                let name = self.module_name(id)?;
                Some((
                    id.clone(),
                    hideout_supervisor::words::on_its_own_label(&name),
                ))
            })
            .collect()
    }

    /// Those items, when they differ from what the menu has.
    pub fn take_on_its_own_change(&mut self) -> Option<Vec<(String, String)>> {
        let now = self.on_its_own_items();
        if self.shown_on_its_own == now {
            return None;
        }
        self.shown_on_its_own = now.clone();
        Some(now)
    }

    /// The Resume item, when it differs from what the menu has.
    pub fn take_resume_change(&mut self) -> Option<Option<String>> {
        let now = self.resume_item();
        if self.shown_resume.clone().unwrap_or(None) == now {
            return None;
        }
        self.shown_resume = Some(now.clone());
        Some(now)
    }

    /// Start normally is in the menu: safe mode, and no search running (its own items then).
    fn safe_item(&self) -> bool {
        self.safe_mode && !self.search.as_ref().is_some_and(|s| s.stop)
    }

    /// The glyph, the menu's status line and the icon's tooltip. Root cause once: one module is
    /// named, the first that needs the user.
    pub fn look(&self) -> (State, String, String) {
        let product = self.product();
        if self.paused {
            return (
                State::Paused,
                PAUSED_LINE.into(),
                format!("{product} \u{b7} paused"),
            );
        }
        if let Some((id, need)) = self.needs.first() {
            let name = self.subject(id);
            let object = self.object(id);
            let line = match need {
                // Held by safe mode, opening the app cannot start it (#1517).
                Need::Stopped if self.held_apps.contains(id) => {
                    hideout_supervisor::words::held_tray_line(&name)
                }
                Need::Stopped => {
                    let (a, _) = hideout_supervisor::words::tray_lines(&name);
                    let (_, b) = hideout_supervisor::words::tray_lines(&object);
                    format!("{a} \u{b7} {b}")
                }
                Need::NeedsHub => format!("{name} needs a newer Hideout"),
                Need::Withdrawn => {
                    let (a, _) = hideout_supervisor::words::withdrawn_tray_lines(&name);
                    let (_, b) = hideout_supervisor::words::withdrawn_tray_lines(&object);
                    format!("{a} \u{b7} {b}")
                }
            };
            let tip = format!("{product} \u{b7} {line}");
            return (State::NeedsYou, line, tip);
        }
        if let Some(s) = &self.search {
            // "Hideout · finding the app (round 2 of 4)": the line and the tooltip.
            return (State::SafeMode, s.line.clone(), s.line.clone());
        }
        if self.safe_mode {
            return (
                State::SafeMode,
                "Safe mode".into(),
                format!("{product} \u{b7} safe mode"),
            );
        }
        // The dot stays quiet (nothing here needs a decision); the line always says where
        // things stand.
        let line = self.quiet_line();
        let mut tip = format!("{product} \u{b7} {line}");
        if let Some(suffix) = self.gaming_tip_suffix() {
            // A reminder for the user who never opens the menu; the glyph and line stay as they
            // are. Paused, needs-you and safe mode keep their own tooltips above. Windows cuts a
            // tray tooltip at 127 UTF-16 units: the gaming part stays whole, the line is cut.
            // Names too long for the product's tooltip (wide characters) say less, never cut.
            let suffix = if units(product) + units(&suffix) > TIP_MAX {
                self.gaming_tip_short(&suffix)
            } else {
                suffix
            };
            tip = fit_tip(product, &line, &suffix);
        }
        (State::Normal, line, tip)
    }

    /// The look, when it differs from what the tray shows; it then counts as shown.
    pub fn take_change(&mut self) -> Option<(State, String, String)> {
        let look = self.look();
        if self.shown.as_ref() == Some(&look) {
            return None;
        }
        self.shown = Some(look.clone());
        Some(look)
    }

    /// Safe mode, for the menu's **Start normally**, when it differs from what the menu has.
    /// Kept apart from the look: a stopped module is named over safe mode, but the way out of
    /// safe mode stays in the menu.
    pub fn take_safe_change(&mut self) -> Option<bool> {
        let on = self.safe_item();
        if self.shown_safe == Some(on) {
            return None;
        }
        self.shown_safe = Some(on);
        Some(on)
    }

    /// The search's menu items, when they differ from what the menu has.
    pub fn take_search_change(&mut self) -> Option<Option<hideout_supervisor::bisect::Tray>> {
        if self.shown_search.clone().unwrap_or(None) == self.search {
            return None;
        }
        self.shown_search = Some(self.search.clone());
        Some(self.search.clone())
    }

    /// Whether the look or the menu differs from what the tray shows (a wake is worth it).
    pub fn changed(&self) -> bool {
        self.shown.as_ref() != Some(&self.look())
            || self.shown_safe != Some(self.safe_item())
            || self.shown_search.clone().unwrap_or(None) != self.search
            || self.shown_resume.clone().unwrap_or(None) != self.resume_item()
            || self.shown_on_its_own != self.on_its_own_items()
            // The tray starts with the item as `GamingItem::initial` says.
            || self.shown_gaming.clone().unwrap_or_else(GamingItem::initial) != self.gaming_item()
    }
}

static MARKS: Mutex<Option<Marks>> = Mutex::new(None);
static WAKER: Mutex<Option<Box<dyn Fn() + Send>>> = Mutex::new(None);
/// Ends a family's leases at a provider (the hub's router, set by the hub at start).
static RESUMER: Mutex<Option<Resumer>> = Mutex::new(None);

/// Ends the leases of `family` at `provider` (the tray's Resume, #1142).
pub type Resumer = Box<dyn Fn(&str, &str) + Send>;

/// Tells the user in a notification. Tests record the words instead of showing a notification
/// (no toast, no registry write).
fn tell(body: &str) {
    #[cfg(test)]
    TOLD.lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(body.into());
    #[cfg(not(test))]
    crate::notify::toast(
        "Gaming mode".into(),
        body.into(),
        Vec::new(),
        String::new(),
        std::sync::Arc::new(|_: &str| {}),
    );
}

/// What `tell` was asked to say in tests.
#[cfg(test)]
pub(crate) static TOLD: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Applies the user's Gaming mode click (the hub's router and `hideout.toml`).
pub type GamingSetter = Box<dyn Fn(bool) + Send + Sync>;
static GAMING_SETTER: Mutex<Option<SharedGamingSetter>> = Mutex::new(None);
type SharedGamingSetter = std::sync::Arc<dyn Fn(bool) + Send + Sync>;

/// Sets every game that runs now aside (the hub's `hideout::gaming_toggle::not_gaming`).
pub type NotGamingSetter = Box<dyn Fn() + Send + Sync>;
static NOT_GAMING_SETTER: Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Marks) -> R) -> R {
    let mut g = MARKS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Marks::default))
}

fn wake_if_changed() {
    if with(|m| m.changed()) {
        if let Some(w) = WAKER.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            w();
        }
    }
}

/// Whether this hub runs on a folder of its own (the shell calls it at start).
pub(crate) fn note_lab(on: bool) {
    with(|m| m.set_lab(on));
    wake_if_changed();
}

/// A module's name for the tray lines (the hub calls it for each manifest).
pub fn note_name(id: &str, name: &str) {
    with(|m| m.name(id, name));
    wake_if_changed();
}

/// A module left the inventory (the hub calls it on a removal).
pub fn note_removed(id: &str) {
    with(|m| m.forget(id));
    wake_if_changed();
}

/// Whether app `id`, which can run on its own, is saved on in Hideout: the tray offers to run
/// it on its own while it is (#1705). The hub calls it at start and when its settings change.
pub fn note_on_its_own(id: &str, saved_on: bool) {
    with(|m| m.set_on_its_own(id, saved_on));
    wake_if_changed();
}

/// A hub fact (the hub calls it for every fact). Wakes the UI thread only when the tray's look
/// changes.
pub fn note_fact(key: &str, value: &serde_json::Value) {
    with(|m| m.fact(key, value));
    wake_if_changed();
}

/// Pause Hideout from the tray menu.
pub(crate) fn note_paused(on: bool) {
    with(|m| m.set_paused(on));
    wake_if_changed();
}

/// The status strip's Gaming mode text (contract v1.41), none while it is off.
pub(crate) fn gaming_strip_text() -> Option<String> {
    with(|m| m.gaming_strip_text())
}

/// The Gaming mode item, when it changed.
pub(crate) fn take_gaming_change() -> Option<GamingItem> {
    with(|m| m.take_gaming_change())
}

/// How the tray's Gaming mode click reaches the hub: `f(on)` is the user's word, applied at once
/// and saved in `hideout.toml`.
pub fn set_gaming_setter(f: GamingSetter) {
    *GAMING_SETTER.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::sync::Arc::from(f));
}

/// Said when a click on Gaming mode finds no hub to tell (never in a shipped Hideout, whose tray
/// and router start together; kept so a check never flicks back without a word).
const NO_HUB_TO_TELL: &str =
    "Gaming mode didn't change, because Hideout isn't ready. Start Hideout, then click it again.";

/// The user's click on the tray's Gaming mode: `on` is the state the click left the item in. With
/// no hub to tell, the item goes back to what the hub last said.
pub(crate) fn gaming_click(on: bool) {
    let f = GAMING_SETTER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    match f {
        Some(f) => {
            log::info!(
                "Gaming mode {} from the tray",
                if on { "on" } else { "off" }
            );
            f(on)
        }
        None => {
            log::warn!("Gaming mode from the tray: no hub in this Hideout; the item is put back");
            tell(NO_HUB_TO_TELL);
            // A sentinel no item equals, so the tray is told its true state again.
            with(|m| {
                m.shown_gaming = Some(GamingItem {
                    checked: !on,
                    text: String::new(),
                    not_gaming: false,
                })
            });
            wake_if_changed();
        }
    }
}

/// How the tray's **I'm not gaming** reaches the hub (in-process, like the Gaming mode click).
pub fn set_not_gaming_setter(f: NotGamingSetter) {
    *NOT_GAMING_SETTER.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::sync::Arc::from(f));
}

/// Said when a choice of I'm not gaming finds no hub to tell (never in a shipped Hideout).
pub const NO_HUB_NOT_GAMING: &str = "\"I'm not gaming\" didn't work, because Hideout isn't ready. Start Hideout, then choose it again.";

/// The user's choice of **I'm not gaming**. The hub logs what it set aside; the item goes by
/// itself when `hub.gaming` and `hub.gaming.games` change.
pub(crate) fn not_gaming_click() {
    let f = NOT_GAMING_SETTER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    match f {
        Some(f) => f(),
        None => {
            log::warn!("Gaming mode: \"I'm not gaming\" from the tray: no hub in this Hideout");
            tell(NO_HUB_NOT_GAMING);
        }
    }
}

/// The search's tray words (#1033); the hub calls it on every change of the search.
pub fn note_search(s: Option<hideout_supervisor::bisect::Tray>) {
    with(|m| m.set_search(s));
    wake_if_changed();
}

/// How the tray's Resume reaches the router: `f(provider, family)` ends those leases (#1142).
pub fn set_resumer(f: Resumer) {
    *RESUMER.lock().unwrap_or_else(|e| e.into_inner()) = Some(f);
}

/// The tray's Resume: every lease of the family the item stands for ends, at every provider.
pub(crate) fn resume() {
    let targets = with(|m| m.resume_targets());
    let g = RESUMER.lock().unwrap_or_else(|e| e.into_inner());
    let Some(f) = g.as_ref() else {
        log::warn!("Resume from the tray: no router in this hub");
        return;
    };
    for (provider, family) in targets {
        log::info!("Resume from the tray: {family} leases at {provider} end");
        f(&provider, &family);
    }
}

/// Home's Connected line while the wallpapers are held.
pub(crate) fn paused_line() -> Option<String> {
    with(|m| m.paused_line())
}

/// The apps the watch has seen, for Home's Connected.
pub(crate) fn seen_apps() -> Vec<String> {
    with(|m| m.seen_apps())
}

/// The Resume item, when it changed.
pub(crate) fn take_resume_change() -> Option<Option<String>> {
    with(|m| m.take_resume_change())
}

/// The "Run … on its own" items, when they changed.
pub(crate) fn take_on_its_own_change() -> Option<Vec<(String, String)>> {
    with(|m| m.take_on_its_own_change())
}

/// How the UI thread gets woken for a change.
pub(crate) fn set_waker(w: Box<dyn Fn() + Send>) {
    *WAKER.lock().unwrap_or_else(|e| e.into_inner()) = Some(w);
}

/// The change for the UI thread to apply to the tray, if any.
pub(crate) fn take_change() -> Option<(State, String, String)> {
    with(|m| m.take_change())
}

/// Safe mode for the tray menu's **Start normally**, when it changed.
pub(crate) fn take_safe_change() -> Option<bool> {
    with(|m| m.take_safe_change())
}

/// The search's menu items, when they changed.
pub(crate) fn take_search_change() -> Option<Option<hideout_supervisor::bisect::Tray>> {
    with(|m| m.take_search_change())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The tray's way back (#1705) is there exactly while the app is saved on.
    #[test]
    fn run_on_its_own_is_offered_while_the_app_is_saved_on() {
        let mut m = Marks::default();
        m.take_change();
        m.take_safe_change();
        m.set_on_its_own("foxglove", true);
        assert_eq!(m.take_on_its_own_change(), None, "no name, no item");
        m.name("foxglove", "Foxglove");
        let item = (
            "foxglove".to_string(),
            "Run Foxglove on its own".to_string(),
        );
        assert!(m.changed());
        assert_eq!(m.take_on_its_own_change(), Some(vec![item.clone()]));
        assert_eq!(m.take_on_its_own_change(), None);
        // Whether it runs makes no difference: only the saved setting.
        m.fact("module.foxglove.state", &json!("crash-stopped"));
        assert_eq!(m.on_its_own_items(), std::slice::from_ref(&item));
        m.set_on_its_own("foxglove", false);
        assert_eq!(m.take_on_its_own_change(), Some(Vec::new()));
        m.set_on_its_own("foxglove", true);
        m.forget("foxglove");
        assert!(m.on_its_own_items().is_empty());
    }

    #[test]
    fn only_stopped_needs_hub_and_safe_mode_touch_the_tray() {
        let mut m = Marks::default();
        m.name("a.art", "Art");
        assert_eq!(m.take_change().unwrap().0, State::Normal);
        for s in ["starting", "running", "restarting", "updating", "off"] {
            m.fact("module.a.art.state", &json!(s));
            m.fact(
                "module.a.art.restart",
                &json!({"delay_s": 4, "crash": 2, "of": 5}),
            );
            // The line may say where things stand; the dot stays quiet.
            assert_eq!(m.look().0, State::Normal, "{s} touched the dot");
        }
        m.fact("module.a.art.state", &json!("crash-stopped"));
        let (state, line, tip) = m.take_change().unwrap();
        assert_eq!(state, State::NeedsYou);
        assert_eq!(line, "Art stopped \u{b7} Open Art to start it again");
        assert!(tip.starts_with("Hideout"));
        m.fact("module.a.art.state", &json!("starting"));
        assert_eq!(m.take_change().unwrap().0, State::Normal);
        m.fact("module.b.x.state", &json!("needs-hub"));
        assert_eq!(m.take_change().unwrap().0, State::NeedsYou);
        m.fact("module.b.x.state", &serde_json::Value::Null);
        m.fact("hub.safe_mode", &json!(true));
        let (state, line, tip) = m.take_change().unwrap();
        assert_eq!(
            (state, line.as_str(), tip.as_str()),
            (State::SafeMode, "Safe mode", "Hideout \u{b7} safe mode")
        );
        // A stopped module is named over safe mode; pause wins over both.
        m.fact("module.a.art.state", &json!("crash-looped"));
        assert_eq!(m.look().0, State::NeedsYou);
        m.set_paused(true);
        assert_eq!(m.look().0, State::Paused);
    }

    /// A stopped app that safe mode holds (#1517): the line no longer says opening it starts it.
    /// The line follows the fact both ways, and another app's hold changes nothing.
    #[test]
    fn a_held_stopped_app_says_safe_mode_is_on() {
        let mut m = Marks::default();
        m.name("a.art", "Art");
        m.fact("hub.safe_mode", &json!(true));
        m.fact("module.a.art.state", &json!("crash-stopped"));
        m.fact("module.b.x.held", &json!(true));
        let plain = "Art stopped \u{b7} Open Art to start it again";
        assert_eq!(m.take_change().unwrap().1, plain);
        for stopped in ["crash-stopped", "crash-looped"] {
            m.fact("module.a.art.state", &json!(stopped));
            m.fact("module.a.art.held", &json!(true));
            let (state, line, tip) = m.look();
            assert_eq!(state, State::NeedsYou);
            assert_eq!(line, "Art stopped \u{b7} Safe mode is on");
            assert_eq!(tip, "Hideout \u{b7} Art stopped \u{b7} Safe mode is on");
        }
        assert!(m.changed(), "the held fact wakes the tray");
        m.fact("module.a.art.held", &serde_json::Value::Null);
        assert_eq!(m.look().1, plain);
        m.fact("module.a.art.held", &json!(true));
        m.forget("a.art");
        m.fact("module.a.art.state", &json!("crash-stopped"));
        assert!(m.look().1.ends_with("to start it again"), "{}", m.look().1);
    }

    /// A withdrawn version (#1026): the red dot and "Art was withdrawn", root cause only; the
    /// dot goes once it is turned off or updated. The publisher's note never reaches the tray.
    #[test]
    fn a_withdrawn_module_puts_a_red_dot_on_the_tray() {
        let mut m = Marks::default();
        m.name("a.art", "Art");
        let _ = m.take_change();
        m.fact(
            "module.a.art.revoked",
            &json!({"version": "0.5.0", "reason": "secret note"}),
        );
        assert_eq!(m.take_change(), None, "the router's fact alone is no state");
        m.fact("module.a.art.state", &json!("revoked"));
        let (state, line, tip) = m.take_change().unwrap();
        assert_eq!(state, State::NeedsYou);
        assert_eq!(
            line,
            "Art was withdrawn \u{b7} Open Art to check for updates"
        );
        assert!(!tip.contains("secret") && !line.contains("secret"));
        m.fact("module.a.art.state", &json!("off"));
        assert_eq!(m.take_change().unwrap().0, State::Normal);
    }

    #[test]
    fn the_tray_names_the_first_module_that_stopped() {
        let mut m = Marks::default();
        m.name("z.last", "Zed");
        m.name("a.first", "Art");
        m.fact("module.z.last.state", &json!("crash-stopped"));
        m.fact("module.a.first.state", &json!("crash-stopped"));
        assert!(m.look().1.starts_with("Zed stopped"), "{:?}", m.look());
        // Still stopped (the fact again): it keeps its place.
        m.fact("module.z.last.state", &json!("crash-looped"));
        assert!(m.look().1.starts_with("Zed stopped"));
        m.fact("module.z.last.state", &json!("starting"));
        assert!(m.look().1.starts_with("Art stopped"));
    }

    /// The menu's Start normally follows safe mode even while a stopped module is named.
    #[test]
    fn start_normally_stays_in_the_menu_while_safe_mode_lasts() {
        let mut m = Marks::default();
        assert_eq!(m.take_safe_change(), Some(false));
        assert_eq!(m.take_safe_change(), None);
        m.fact("module.a.art.state", &json!("crash-stopped"));
        let _ = m.take_change();
        m.fact("hub.safe_mode", &json!(true));
        assert!(m.changed());
        assert_eq!(m.take_change(), None, "the stopped module stays named");
        assert_eq!(m.take_safe_change(), Some(true));
        m.fact("hub.safe_mode", &json!(false));
        assert_eq!(m.take_safe_change(), Some(false));
        assert!(!m.changed());
    }

    /// During a search (#1033): the amber dot with the search's line as line and tooltip;
    /// Start normally leaves the menu while it runs and comes back at a result.
    #[test]
    fn a_search_keeps_the_amber_dot_and_names_the_round() {
        use hideout_supervisor::bisect::Tray;
        let mut m = Marks::default();
        m.fact("hub.safe_mode", &json!(true));
        assert_eq!(m.take_safe_change(), Some(true));
        let _ = m.take_search_change();
        let round = Tray {
            line: "Hideout \u{b7} finding the app (round 2 of 4)".into(),
            start_next: None,
            stop: true,
        };
        m.set_search(Some(round.clone()));
        assert!(m.changed());
        let (state, line, tip) = m.take_change().unwrap();
        assert_eq!(state, State::SafeMode);
        assert_eq!(
            (line.as_str(), tip.as_str()),
            (round.line.as_str(), round.line.as_str())
        );
        assert_eq!(
            m.take_safe_change(),
            Some(false),
            "Start normally out of the menu"
        );
        assert_eq!(m.take_search_change(), Some(Some(round)));
        assert_eq!(m.take_search_change(), None);
        m.set_search(Some(Tray {
            line: "Hideout \u{b7} found the app".into(),
            start_next: None,
            stop: false,
        }));
        assert_eq!(m.take_safe_change(), Some(true), "back with the result");
        m.set_search(None);
        assert_eq!(m.take_change().unwrap().1, "Safe mode");
        assert_eq!(m.take_search_change(), Some(None));
        assert_eq!(m.take_search_change(), None);
    }

    /// Home's Connected: the pause in a sentence, and the seen apps as their facts say.
    #[test]
    fn connected_reads_the_pause_and_the_seen_apps() {
        let mut m = Marks::default();
        assert_eq!(m.paused_line(), None);
        assert!(m.seen_apps().is_empty());
        let key = &format!("module.foxglove.{}", hideout_contract::lease::HOLDERS_FACT);
        m.fact(key, &json!({"wallpaper-engine": ["Arete"]}));
        assert_eq!(m.paused_line().as_deref(), Some("Paused by Arete."));
        m.fact(key, &json!({"wallpaper-engine": []}));
        assert_eq!(m.paused_line().as_deref(), Some("Didn't resume last time."));
        m.fact("apps.seen.obs64.exe", &json!(true));
        m.fact("apps.seen.zed.exe", &json!(true));
        assert_eq!(m.seen_apps(), ["obs64.exe", "zed.exe"]);
        m.fact("apps.seen.obs64.exe", &json!(false));
        assert_eq!(m.seen_apps(), ["zed.exe"]);
    }

    /// Resume (#1142): one item while somebody holds a wallpaper pause, naming who; the status
    /// line and the dot stay quiet; it goes when nothing is held. Other families get no item.
    #[test]
    fn resume_shows_only_while_a_pause_is_held_and_keeps_the_tray_quiet() {
        let mut m = Marks::default();
        let quiet = m.take_change().unwrap();
        let _ = (m.take_safe_change(), m.take_search_change());
        assert_eq!(m.take_resume_change(), None, "nothing held: no item");
        let key = "module.foxglove.lease_holders";
        m.fact(key, &json!({"lighting": ["Arete"]}));
        assert_eq!(m.take_resume_change(), None, "no words for lighting");
        assert!(m.resume_targets().is_empty());
        m.fact(
            key,
            &json!({"wallpaper-engine": ["Arete"], "lighting": ["X"]}),
        );
        assert!(m.changed());
        assert_eq!(
            m.take_resume_change(),
            Some(Some("Resume wallpapers (paused by Arete)".into()))
        );
        assert_eq!(m.take_change(), None, "status line and dot stay quiet");
        assert_eq!(m.look(), quiet);
        m.fact(key, &json!({"wallpaper-engine": ["Arete", "Render queue"]}));
        assert_eq!(
            m.resume_item().unwrap(),
            "Resume wallpapers (paused by Arete and Render queue)"
        );
        m.fact(
            "module.other.lease_holders",
            &json!({"wallpaper-engine": ["Zed"]}),
        );
        assert_eq!(
            m.resume_item().unwrap(),
            "Resume wallpapers (paused by Arete and 2 more)"
        );
        assert_eq!(
            m.resume_targets(),
            [
                ("foxglove".to_string(), "wallpaper-engine".to_string()),
                ("other".to_string(), "wallpaper-engine".to_string())
            ]
        );
        m.fact(key, &serde_json::Value::Null);
        m.fact("module.other.lease_holders", &serde_json::Value::Null);
        assert_eq!(m.take_resume_change(), Some(None));
        assert!(!m.changed());
    }

    /// Owed (#1420): the provider still owes a resume, so its family is in the fact with no
    /// names. The item stays with the owed words; names from any provider win; Resume still
    /// reaches the provider; the status line and the dot stay quiet.
    #[test]
    fn an_owed_resume_keeps_the_item_with_its_own_words() {
        let mut m = Marks::default();
        let quiet = m.take_change().unwrap();
        let _ = (m.take_safe_change(), m.take_search_change());
        let key = "module.foxglove.lease_holders";
        m.fact(key, &json!({"wallpaper-engine": []}));
        assert_eq!(
            m.take_resume_change(),
            Some(Some("Resume wallpapers (didn't resume last time)".into()))
        );
        assert_eq!(
            m.resume_targets(),
            [("foxglove".to_string(), "wallpaper-engine".to_string())]
        );
        assert_eq!(m.take_change(), None, "status line and dot stay quiet");
        assert_eq!(m.look(), quiet);
        // The same words again are no change.
        m.fact(key, &json!({"wallpaper-engine": []}));
        assert_eq!(m.take_resume_change(), None);
        // Names, from the same provider or another, win over the owed words.
        m.fact(key, &json!({"wallpaper-engine": ["Arete"]}));
        assert_eq!(
            m.resume_item().unwrap(),
            "Resume wallpapers (paused by Arete)"
        );
        m.fact(key, &json!({"wallpaper-engine": []}));
        m.fact(
            "module.other.lease_holders",
            &json!({"wallpaper-engine": ["Zed"]}),
        );
        assert_eq!(
            m.resume_item().unwrap(),
            "Resume wallpapers (paused by Zed)"
        );
        assert_eq!(m.resume_targets().len(), 2, "both providers get Resume");
        // Another family empty is not offered; the owed item goes with the fact.
        m.fact("module.other.lease_holders", &serde_json::Value::Null);
        m.fact(key, &json!({"lighting": []}));
        assert_eq!(m.resume_item(), None);
        assert!(m.resume_targets().is_empty());
        m.fact(key, &json!({"wallpaper-engine": []}));
        m.fact(key, &serde_json::Value::Null);
        assert_eq!(m.take_resume_change(), Some(None));
    }

    /// Remove from Hideout: once the last module is forgotten the tray says "No apps yet" again.
    #[test]
    fn removing_the_last_module_brings_back_no_apps_yet() {
        let mut m = Marks::default();
        m.name("a.art", "Art");
        m.name("b.fox", "Fox");
        m.fact("module.a.art.state", &json!("running"));
        m.fact("module.b.fox.state", &json!("off"));
        assert_eq!(m.look().1, "1 app is running");
        m.forget("a.art");
        assert_eq!(m.look().1, "No app is running", "Fox is still known");
        m.forget("b.fox");
        assert_eq!(m.look().1, "No apps yet");
        m.forget("never.was");
        assert_eq!(m.look().1, "No apps yet");
    }

    /// Every state has a plain line; "No apps yet" is only for no modules at all (#8).
    #[test]
    fn every_state_has_a_status_line() {
        let mut m = Marks::default();
        assert_eq!(m.look().1, "No apps yet");
        m.name("a.art", "Art");
        assert_eq!(m.look().1, "No app is running", "known but off");
        let line = |m: &mut Marks, state: &str| {
            m.fact("module.a.art.state", &json!(state));
            m.look()
        };
        for (state, want) in [
            ("running", "1 app is running"),
            ("off", "No app is running"),
            ("starting", "Art is starting"),
            ("restarting", "Art is restarting"),
            ("waiting", "Art is waiting for another app"),
            ("updating", "Art, updating\u{2026}"),
            ("update-busy", "Art, update ready"),
            ("update-waiting", "Art, update waiting for you"),
            ("quarantined", "Art's page couldn't be shown"),
        ] {
            let (_, got, tip) = line(&mut m, state);
            assert_eq!(got, want, "{state}");
            assert_ne!(got, "No apps yet", "{state}");
            assert_eq!(tip, format!("Hideout \u{b7} {want}"), "{state}");
        }
        // Refused for a missing OK, or for a launch failure: told apart by `failed`.
        m.fact("module.a.art.state", &json!("install-failed"));
        assert_eq!(m.look().1, "Art couldn't start", "no known cause");
        m.fact("module.a.art.failed", &json!("ok"));
        assert_eq!(m.look().1, "Art needs your OK");
        m.fact("module.a.art.failed", &json!("launch"));
        assert_eq!(m.look().1, "Art couldn't start");
        m.fact("module.a.art.failed", &serde_json::Value::Null);
        // Two running, and a module that waits on the user is named over the count.
        m.fact("module.a.art.state", &json!("running"));
        m.fact("module.b.x.state", &json!("running"));
        assert_eq!(m.look().1, "2 apps are running");
        m.name("b.x", "Echo");
        m.fact("module.b.x.state", &json!("update-waiting"));
        assert_eq!(m.look().1, "Echo, update waiting for you");
        // Paused and safe mode keep their own lines.
        m.set_paused(true);
        assert_eq!(m.look().1, "Paused");
        m.set_paused(false);
        // A module that goes away leaves nothing behind.
        m.fact("module.b.x.state", &serde_json::Value::Null);
        assert_eq!(m.look().1, "1 app is running");
    }

    /// A long manifest name is cut with an ellipsis; the tooltip fits Windows' 127 characters.
    #[test]
    fn a_long_name_is_cut_and_the_tooltip_fits() {
        let long = "A very long module name that goes on and on and on and on";
        for state in [
            "starting",
            "waiting",
            "update-busy",
            "update-waiting",
            "quarantined",
            "crash-stopped",
            "revoked",
            "needs-hub",
        ] {
            let mut m = Marks::default();
            m.set_lab(true);
            m.name("a.art", long);
            m.fact("module.a.art.state", &json!(state));
            let (_, line, tip) = m.look();
            assert!(line.contains('\u{2026}'), "{state}: {line}");
            assert!(!line.contains(long), "{state}: {line}");
            assert!(tip.encode_utf16().count() <= 127, "{state}: {tip}");
        }
        let mut m = Marks::default();
        m.name("a.art", "Art");
        m.fact("module.a.art.state", &json!("starting"));
        assert_eq!(m.look().1, "Art is starting", "a short name is whole");
    }

    /// A lab hub (own folder) says so in the tooltip; the user's hub never does.
    #[test]
    fn a_lab_hub_says_lab_in_the_tooltip() {
        let mut m = Marks::default();
        m.name("a.art", "Art");
        m.fact("module.a.art.state", &json!("running"));
        assert_eq!(m.look().2, "Hideout \u{b7} 1 app is running");
        m.set_lab(true);
        assert_eq!(m.look().2, "Hideout (lab) \u{b7} 1 app is running");
        m.fact("hub.safe_mode", &json!(true));
        assert_eq!(m.look().2, "Hideout (lab) \u{b7} safe mode");
        m.set_paused(true);
        assert_eq!(m.look().2, "Hideout (lab) \u{b7} paused");
        m.set_lab(false);
        assert!(!m.look().2.contains("lab"));
    }

    #[test]
    fn tray_lines_hold_no_ids() {
        let mut m = Marks::default();
        m.name("x.y", "Art");
        m.fact("module.x.y.state", &json!("crash-stopped"));
        let (_, line, tip) = m.look();
        for s in [line, tip] {
            assert!(!s.contains("x.y") && !s.contains("crash-stopped"), "{s}");
        }
    }

    /// #1561: an app with no name of its own (none known, empty, or only its id) is "an app"
    /// in the tray, never its id; with a name each line names it.
    #[test]
    fn tray_lines_for_an_app_with_no_name_say_an_app() {
        let id = "com.example.idonly";
        let look = |name: Option<&str>, state: &str, failed: Option<&str>, held: bool| {
            let mut m = Marks::default();
            if let Some(n) = name {
                m.name(id, n);
            }
            if let Some(f) = failed {
                m.fact(&format!("module.{id}.failed"), &json!(f));
            }
            m.fact(&format!("module.{id}.held"), &json!(held));
            m.fact(&format!("module.{id}.state"), &json!(state));
            let (_, line, tip) = m.look();
            assert!(!line.contains(id) && !tip.contains(id), "{line} / {tip}");
            line
        };
        for (state, failed, held, none, art) in [
            (
                "install-failed",
                Some("ok"),
                false,
                "An app needs your OK",
                "Art needs your OK",
            ),
            (
                "install-failed",
                None,
                false,
                "An app couldn't start",
                "Art couldn't start",
            ),
            (
                "restarting",
                None,
                false,
                "An app is restarting",
                "Art is restarting",
            ),
            (
                "starting",
                None,
                false,
                "An app is starting",
                "Art is starting",
            ),
            (
                "waiting",
                None,
                false,
                "An app is waiting for another app",
                "Art is waiting for another app",
            ),
            (
                "needs-hub",
                None,
                false,
                "An app needs a newer Hideout",
                "Art needs a newer Hideout",
            ),
            (
                "crash-stopped",
                None,
                false,
                "An app stopped \u{b7} Open the app to start it again",
                "Art stopped \u{b7} Open Art to start it again",
            ),
            (
                "crash-stopped",
                None,
                true,
                "An app stopped \u{b7} Safe mode is on",
                "Art stopped \u{b7} Safe mode is on",
            ),
            (
                "revoked",
                None,
                false,
                "An app was withdrawn \u{b7} Open the app to check for updates",
                "Art was withdrawn \u{b7} Open Art to check for updates",
            ),
        ] {
            for unnamed in [None, Some(id), Some("")] {
                assert_eq!(look(unnamed, state, failed, held), none, "{unnamed:?}");
            }
            assert_eq!(look(Some("Art"), state, failed, held), art);
        }
        for state in ["quarantined", "update-waiting", "update-busy", "updating"] {
            let none = look(None, state, None, false);
            assert!(none.starts_with("An app"), "{state}: {none}");
            let art = look(Some("Art"), state, None, false);
            assert_eq!(none, art.replacen("Art", "An app", 1), "{state}");
        }
    }

    /// A program outside Hideout comes in the fact inside quotes (#1466 I4): the item shows it
    /// as it is, so it never reads as the Hideout app of the same name.
    #[test]
    fn a_quoted_holder_is_shown_as_it_comes() {
        let mut m = Marks::default();
        let key = "module.foxglove.lease_holders";
        m.fact(key, &json!({"wallpaper-engine": ["\u{201c}Zed\u{201d}"]}));
        assert_eq!(
            m.resume_item().unwrap(),
            "Resume wallpapers (paused by \u{201c}Zed\u{201d})"
        );
        m.fact(
            key,
            &json!({"wallpaper-engine": ["Arete", "\u{201c}Arete\u{201d}"]}),
        );
        assert_eq!(
            m.resume_item().unwrap(),
            "Resume wallpapers (paused by Arete and \u{201c}Arete\u{201d})"
        );
    }

    /// The click reaches the setter the hub registered with the state the click left the item
    /// in; with none registered it only logs and puts the item back (nothing to apply).
    #[test]
    fn a_gaming_click_goes_to_the_setter_the_hub_registered() {
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        // No setter yet: nothing to call, and no panic.
        gaming_click(true);
        let s = seen.clone();
        set_gaming_setter(Box::new(move |on| s.lock().unwrap().push(on)));
        gaming_click(true);
        gaming_click(false);
        assert_eq!(*seen.lock().unwrap(), [true, false]);
    }

    /// The review image's data (v1.41): the Gaming mode item in each state, from this model,
    /// written to `HIDEOUT_REVIEW_DIR/tray-menu-gaming.json` for the Pillow mock (the native menu
    /// can't be drawn window-free). Without the variable it only checks the states.
    #[test]
    fn review_states_of_the_gaming_item() {
        let mut m = Marks::default();
        let mut states = Vec::new();
        let off = json!({"check": "ok", "running": [], "set_aside": []});
        m.fact("hub.gaming.games", &off);
        states.push(("A", m.gaming_item()));
        m.fact("hub.gaming", &json!(true));
        m.fact("hub.gaming.why", &json!("toggle"));
        states.push(("B", m.gaming_item()));
        m.fact("hub.gaming.why", &json!("game"));
        m.fact(
            "hub.gaming.games",
            &json!({"check": "ok", "running": ["Escape from Tarkov"], "set_aside": []}),
        );
        states.push(("C", m.gaming_item()));
        assert_eq!(states[0].1.text, "Gaming mode");
        assert!(!states[0].1.checked && states[1].1.checked && states[2].1.checked);
        assert_eq!(
            states[2].1.text,
            "Gaming mode: Escape from Tarkov is running"
        );
        let Some(dir) = std::env::var_os("HIDEOUT_REVIEW_DIR") else {
            return;
        };
        let doc: Vec<serde_json::Value> = states
            .iter()
            .map(|(k, i)| json!({"state": k, "checked": i.checked, "text": i.text}))
            .collect();
        let path = std::path::Path::new(&dir).join("tray-menu-gaming.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
        println!("{}", path.display());
    }
}
