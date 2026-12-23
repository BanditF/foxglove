// SPDX-License-Identifier: MIT
//! The hub's **Access** page: one list of the things on this PC that apps can touch, and under
//! each thing every app that asked for it, with its state in words. It is a second view of the
//! apps' own Permissions sections ([`crate::permission_dialog::Section`]) and nothing more: it
//! grants nothing. **Turn off** is the section's own Turn off, and **Change…** opens that app's
//! permission dialog, where Allow is still the user's click. Things with a sensitive item come
//! first and start open; the rest start folded.
//!
//! Which thing a permission belongs to is the table in [`thing_of`]: prefixes of the published
//! permission strings, so the page names no app and no vendor.
//!
//! Over the list, a card says what these switches limit and what they don't (#1529), and a row
//! whose switch doesn't limit it says so under its line. A row that couldn't be checked says that
//! instead and never reads as limited (#1534).

use crate::permission_dialog::{
    lines_under, row_mark, ChannelClass, Group, ItemWord, Section, Stream, CHANGE, NETWORK_INFO,
    NO_SWITCH_ROW, TURN_OFF,
};
use crate::theme::{Rgb, Tokens};
use eframe::egui::{self, RichText};
use hideout_supervisor::contain::Open;

pub const ID: &str = "hub.access";
pub const TITLE: &str = "Access";
/// A published icon name (the lock).
pub const ICON: &str = "lock";

pub const INTRO: &str = "What your apps asked to use on this PC, by thing. These are the same \
     switches as on each app: turning one off here turns it off there.";
/// The heading of the card that says how far the switches reach (#1529).
pub const LIMITS_TITLE: &str = "What these switches limit";
/// The card's first line. A turn-off closes what Hideout holds; a Not limited connection and a
/// stream from an app can stay open (§8.4).
pub const LIMITS_THROUGH: &str = "What an app does through Hideout, such as your keyboard and \
     lights. Turning one off takes effect at once, except on rows that say “Not limited”, where a \
     connection already open can stay open until the app stops. A live stream already coming from \
     an app may stay open until that app stops.";
/// [`LIMITS_THROUGH`] while a row couldn't be checked (#1534).
pub const LIMITS_THROUGH_UNCHECKED: &str = "What an app does through Hideout, such as your \
     keyboard and lights. Turning one off takes effect at once, except on rows that say “Not \
     limited” or “Couldn't check”, where a connection already open can stay open until the app \
     stops. A live stream already coming from an app may stay open until that app stops.";
/// [`LIMITS_THROUGH`] on a page with no rows to point at.
pub const LIMITS_THROUGH_EMPTY: &str = "What an app does through Hideout, such as your keyboard \
     and lights. Turning one off takes effect at once.";
/// The card's second line while apps run as ordinary programs.
pub const LIMITS_OWN: &str = "Not limited: what an app does on its own. Apps run as ordinary \
     programs on your PC, so an app can use the network, your files, devices and sound, and \
     more, whatever is set here. Rows we know this about say “Not limited”.";
/// The card's second line while the containment setting is on.
pub const LIMITS_KEPT: &str = "Windows also keeps each app off the network, away from your files \
     and away from devices, unless you allowed that; it treats all device permissions as one. An \
     app with “Use any network” or “Read and write your files” allowed runs as an ordinary program \
     instead. An app that was already running is kept this way from its next start. Rows we know \
     are not limited say “Not limited”.";
/// The sentences of [`LIMITS_OWN`] and [`LIMITS_KEPT`] that point at rows.
const OWN_ROWS: &str = " Rows we know this about say “Not limited”.";
const KEPT_ROWS: &str = " Rows we know are not limited say “Not limited”.";
/// Added to the card's second line while a row couldn't be checked (#1534).
const UNCHECKED_ROWS: &str = " Rows Hideout couldn't check say “Couldn't check”.";
/// Over the list while the record of apps left running couldn't be read at the hub's start
/// (#1534).
pub const UNREAD: &str = "Hideout couldn't check for apps left running before it restarted. \
     Restart your PC to end any.";
/// The card's last line: the way to stop an app, in a running row's menu (#1561).
pub const LIMITS_STOP: &str =
    "To stop an app completely, choose Turn off in its row's menu on the Apps page.";
/// The last line in a hub with no such menu (no supervisor).
pub const LIMITS_STOP_QUIT: &str = "To stop an app, choose Quit Hideout in the tray menu. \
     Hideout's apps stop while it's closed.";
pub const SENSITIVE: &str = "Sensitive";
pub const EMPTY: &str = "No app has asked for anything yet.";

const STATE_W: f32 = 130.0;
const BUTTON_W: f32 = 84.0;

fn c(rgb: Rgb) -> egui::Color32 {
    egui::Color32::from_rgb(rgb.0, rgb.1, rgb.2)
}

/// The card's lines under [`LIMITS_TITLE`]. `contains`: the containment setting. `rows`: the
/// page lists any, so the lines may point at them. `unchecked`: one of them couldn't be checked.
/// `can_stop`: the Apps page's rows offer Turn off.
pub fn limits_lines(contains: bool, rows: bool, unchecked: bool, can_stop: bool) -> [String; 3] {
    let (own, pointer) = if contains {
        (LIMITS_KEPT, KEPT_ROWS)
    } else {
        (LIMITS_OWN, OWN_ROWS)
    };
    let (through, own) = match (rows, unchecked) {
        (true, true) => (LIMITS_THROUGH_UNCHECKED, format!("{own}{UNCHECKED_ROWS}")),
        (true, false) => (LIMITS_THROUGH, own.into()),
        (false, _) => (
            LIMITS_THROUGH_EMPTY,
            own.strip_suffix(pointer).unwrap_or(own).into(),
        ),
    };
    let stop = if can_stop {
        LIMITS_STOP
    } else {
        LIMITS_STOP_QUIT
    };
    [through.into(), own, stop.into()]
}

/// A thing on the PC that an app can touch, in the page's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Thing {
    Keys,
    Microphone,
    Network,
    Files,
    Ai,
    Keyboard,
    PcLights,
    Programs,
    Windows,
    Tray,
    BetweenApps,
    Other,
}

impl Thing {
    pub fn title(self) -> &'static str {
        match self {
            Thing::Keys => "Keys in every app",
            Thing::Microphone => "Microphone and sound",
            Thing::Network => "Network",
            Thing::Files => "Files and saved secrets",
            Thing::Ai => "AI",
            Thing::Keyboard => "Keyboard, its lights and screen",
            Thing::PcLights => "PC lights",
            Thing::Programs => "Other programs",
            Thing::Windows => "Windows on screen",
            Thing::Tray => "Tray and notifications",
            Thing::BetweenApps => "Status and questions between apps",
            Thing::Other => "Other",
        }
    }
}

/// Starts of permission strings and the thing each belongs to; the first match wins. A
/// `provide:` item is matched by what it provides.
const THINGS: &[(&str, Thing)] = &[
    ("key.events", Thing::Keys),
    ("audio.", Thing::Microphone),
    ("net", Thing::Network),
    ("files", Thing::Files),
    ("secrets", Thing::Files),
    ("ai.", Thing::Ai),
    ("hid.raw", Thing::Keyboard),
    ("device.hid:", Thing::Keyboard),
    ("devices.", Thing::Keyboard),
    ("lighting.", Thing::Keyboard),
    ("lights.", Thing::Keyboard),
    ("screens.", Thing::Keyboard),
    ("health.", Thing::Keyboard),
    ("pc_lighting.", Thing::PcLights),
    ("apps.", Thing::Programs),
    ("ui.window", Thing::Windows),
    ("overlay.", Thing::Windows),
    ("tray.", Thing::Tray),
    ("hub.notify", Thing::Tray),
    ("facts.", Thing::BetweenApps),
    ("channel.", Thing::BetweenApps),
];

/// The thing a permission string belongs to.
pub fn thing_of(raw: &str) -> Thing {
    let (what, provided) = match raw.strip_prefix("provide:") {
        Some(m) => (m, true),
        None => (raw, false),
    };
    THINGS
        .iter()
        .find(|(p, _)| what.starts_with(p))
        .map(|(_, t)| *t)
        .unwrap_or(if provided {
            Thing::BetweenApps
        } else {
            Thing::Other
        })
}

/// One app's item under a thing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessRow {
    /// The app's id and its name.
    pub app: String,
    pub name: String,
    pub raw: String,
    pub line: String,
    pub word: ItemWord,
    pub sensitive: bool,
    /// Why the switch isn't said to limit this, when it isn't (#1529, #1534).
    pub open: Option<Open>,
    /// For a live stream: what it carries.
    pub stream: Option<Stream>,
    /// A network item shown as information (#2062): it keeps its word ("Waits for your OK") and
    /// its Change… button, with the information line under it.
    pub info: bool,
}

impl AccessRow {
    /// The line under the permission line: what a live stream carries, then why the row's
    /// switch isn't said to limit it, and for a row with no switch and no such reason, that
    /// Hideout does nothing with it (#1534).
    pub fn row_line(&self) -> Option<String> {
        let mark = if self.info {
            Some(NETWORK_INFO.to_string())
        } else {
            self.open
                .map(|why| row_mark(why, &self.name))
                .or_else(|| (self.word == ItemWord::NoSwitch).then(|| NO_SWITCH_ROW.to_string()))
        };
        lines_under(self.stream.as_ref(), mark)
    }

    /// The row's accessible name under `thing`: what the row shows, in its order.
    pub fn said(&self, thing: Thing) -> String {
        let mut s = format!(
            "{}: {}, {}, {}",
            thing.title(),
            self.name,
            self.line,
            self.word.word()
        );
        if let Some(line) = self.row_line() {
            s.push_str(&format!(". {line}"));
        }
        s
    }
}

/// A thing and every app's item on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThingGroup {
    pub thing: Thing,
    pub rows: Vec<AccessRow>,
}

impl ThingGroup {
    /// Any item here is a sensitive one: the group comes first and starts open.
    pub fn sensitive(&self) -> bool {
        self.rows.iter().any(|r| r.sensitive)
    }

    pub fn allowed(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.word == ItemWord::Allowed)
            .count()
    }

    /// The rows with no switch (#1534).
    pub fn no_switch(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.word == ItemWord::NoSwitch)
            .count()
    }

    fn apps(&self) -> usize {
        let mut ids: Vec<&str> = self.rows.iter().map(|r| r.app.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        ids.len()
    }

    pub fn not_limited(&self) -> usize {
        self.marked(false)
    }

    /// The rows that couldn't be checked (#1534).
    pub fn unchecked(&self) -> usize {
        self.marked(true)
    }

    fn marked(&self, unchecked: bool) -> usize {
        self.rows
            .iter()
            .filter(|r| r.open.is_some_and(|o| o.unchecked() == unchecked))
            .count()
    }

    /// "2 apps, 3 allowed", then ", 1 with no switch", ", 1 not limited" and ", 1 not checked"
    /// while a row is, so a folded group says it too (also the fold's accessible name, after the
    /// thing's title). "nothing allowed" only where every row has a switch (#1534).
    pub fn summary(&self) -> String {
        let apps = match self.apps() {
            1 => "1 app".to_string(),
            n => format!("{n} apps"),
        };
        let none = self.no_switch();
        let mut s = match self.allowed() {
            0 if none == 0 => format!("{apps}, nothing allowed"),
            0 => apps,
            n => format!("{apps}, {n} allowed"),
        };
        if none > 0 {
            s.push_str(&format!(", {none} with no switch"));
        }
        let open = self.not_limited();
        if open > 0 {
            s.push_str(&format!(", {open} not limited"));
        }
        let unchecked = self.unchecked();
        if unchecked > 0 {
            s.push_str(&format!(", {unchecked} not checked"));
        }
        s
    }
}

/// The apps' sections as things: sensitive things first, then the page's order; inside a thing
/// by app name. Items that can't be allowed are left out.
pub fn group(sections: &[Section]) -> Vec<ThingGroup> {
    let mut out: Vec<ThingGroup> = Vec::new();
    for s in sections {
        for i in &s.items {
            if i.word == ItemWord::CantBeAllowed {
                continue;
            }
            // A stream of key presses is where a user looks for what sees the keys (§6.2).
            let thing = match &i.stream {
                Some(s) if s.class == ChannelClass::Keys => Thing::Keys,
                _ => thing_of(&i.raw),
            };
            let info = s.info(i);
            let row = AccessRow {
                app: s.id.clone(),
                name: s.name.clone(),
                raw: i.raw.clone(),
                line: i.line.clone(),
                word: i.word,
                sensitive: i.group == Group::Sensitive && !info,
                open: if info { None } else { s.held.open(&i.raw) },
                stream: i.stream.clone(),
                info,
            };
            match out.iter_mut().find(|g| g.thing == thing) {
                Some(g) => g.rows.push(row),
                None => out.push(ThingGroup {
                    thing,
                    rows: vec![row],
                }),
            }
        }
    }
    for g in &mut out {
        g.rows
            .sort_by(|a, b| (&a.name, &a.app, &a.raw).cmp(&(&b.name, &b.app, &b.raw)));
    }
    out.sort_by_key(|g| (!g.sensitive(), g.thing));
    out
}

/// What the user pressed on the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccessAsk {
    /// Turn off one allowed item of an app.
    TurnOff { app: String, raw: String },
    /// Open the app's permission dialog.
    Change { app: String },
}

fn word_colour(t: &Tokens, w: ItemWord) -> egui::Color32 {
    c(match w {
        ItemWord::Allowed => t.ok,
        ItemWord::Off => t.text_muted,
        ItemWord::Waits => t.attention,
        ItemWord::CantBeAllowed | ItemWord::NoSwitch => t.text,
    })
}

fn cell<R>(ui: &mut egui::Ui, w: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.allocate_ui_with_layout(
        egui::vec2(w, crate::kit::CONTROL),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_width(w);
            add(ui)
        },
    )
    .inner
}

fn row_ui(ui: &mut egui::Ui, t: &Tokens, g: &ThingGroup, r: &AccessRow) -> Option<AccessAsk> {
    let mut out = None;
    let line_w = (ui.available_width() - STATE_W - BUTTON_W - 16.0).max(160.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let l = ui
            .allocate_ui_with_layout(
                egui::vec2(line_w, crate::kit::CONTROL),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(line_w);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(
                        RichText::new(&r.name)
                            .size(crate::kit::SMALL)
                            .color(c(t.text_muted)),
                    );
                    let line = RichText::new(&r.line).color(c(t.text));
                    let line = ui.add(egui::Label::new(line).wrap());
                    if let Some(own) = r.row_line() {
                        let own = RichText::new(own)
                            .size(crate::kit::SMALL)
                            .color(c(t.text_muted));
                        let own = ui.add(egui::Label::new(own).wrap());
                        // Said with the permission line's name: no second node.
                        ui.ctx().accesskit_node_builder(own.id, |n| n.set_hidden());
                    }
                    line
                },
            )
            .inner;
        let said = r.said(g.thing);
        ui.ctx().accesskit_node_builder(l.id, |n| n.set_label(said));
        cell(ui, STATE_W, |ui| {
            ui.label(
                RichText::new(r.word.word())
                    .strong()
                    .color(word_colour(t, r.word)),
            );
        });
        // A button reached by Tab carries the row's mark as its description.
        let named = |ui: &mut egui::Ui, id: egui::Id, said: String| {
            let about = r.row_line();
            ui.ctx().accesskit_node_builder(id, |n| {
                n.set_label(said);
                if let Some(about) = about {
                    n.set_description(about);
                }
            });
        };
        cell(ui, BUTTON_W, |ui| {
            // Nothing to press where nothing is switched (#1534).
            if r.word == ItemWord::NoSwitch {
                return;
            }
            if r.word == ItemWord::Allowed {
                let b = ui.button(TURN_OFF);
                named(ui, b.id, format!("{TURN_OFF}: {}, {}", r.name, r.line));
                if b.clicked() {
                    out = Some(AccessAsk::TurnOff {
                        app: r.app.clone(),
                        raw: r.raw.clone(),
                    });
                }
            } else {
                let b = ui.button(CHANGE);
                let said = format!("Change what {} is allowed: {}", r.name, r.line);
                named(ui, b.id, said);
                if b.clicked() {
                    out = Some(AccessAsk::Change { app: r.app.clone() });
                }
            }
        });
    });
    out
}

/// The card that says what the switches limit: plain text, no action, nothing folded.
fn limits_ui(ui: &mut egui::Ui, t: &Tokens, contains: bool, groups: &[ThingGroup]) {
    let unchecked = groups.iter().any(|g| g.unchecked() > 0);
    crate::kit::card(t).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(LIMITS_TITLE).strong().color(c(t.text)));
        // `true`: the hub builds this page only where a supervisor runs, so the Apps rows
        // have their menu. [`LIMITS_STOP_QUIT`] can't show in today's hub for that reason:
        // a hub that couldn't start its supervisor (another one holds the folder) has no
        // router either, and builds no Access page. The line is for a page built without
        // the row menu.
        for line in limits_lines(contains, !groups.is_empty(), unchecked, true) {
            ui.add(egui::Label::new(RichText::new(line).color(c(t.text))).wrap());
        }
    });
    ui.add_space(crate::kit::GAP);
}

/// Draws the page. `contains`: the containment setting, `None` when it wasn't read (no card, so
/// nothing is claimed). `note` is a line about the last action (a turn-off that couldn't be
/// saved). `unread`: apps left running couldn't be looked for ([`UNREAD`]).
pub fn access_ui(
    ui: &mut egui::Ui,
    t: &Tokens,
    groups: &[ThingGroup],
    contains: Option<bool>,
    note: Option<&str>,
    unread: bool,
) -> Option<AccessAsk> {
    let mut out = None;
    ui.set_max_width(crate::kit::COLUMN);
    ui.add(egui::Label::new(RichText::new(INTRO).color(c(t.text_muted))).wrap());
    ui.add_space(crate::kit::GAP);
    if let Some(contains) = contains {
        limits_ui(ui, t, contains, groups);
    }
    if let Some(n) = note {
        ui.label(RichText::new(n).color(c(t.attention)));
        ui.add_space(crate::kit::GAP);
    }
    if unread {
        ui.add(egui::Label::new(RichText::new(UNREAD).color(c(t.attention))).wrap());
        ui.add_space(crate::kit::GAP);
    }
    if groups.is_empty() {
        ui.add_space(crate::kit::GAP);
        ui.label(RichText::new(EMPTY).color(c(t.text)));
        return None;
    }
    for g in groups {
        let mut frame = crate::kit::card(t);
        if g.sensitive() {
            frame = frame.stroke(egui::Stroke::new(1.0_f32, c(t.danger)));
        }
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            let head = egui::CollapsingHeader::new(
                RichText::new(g.thing.title()).strong().color(c(t.text)),
            )
            .id_salt(("hideout.access", g.thing))
            .default_open(g.sensitive())
            .show(ui, |ui| {
                for (k, r) in g.rows.iter().enumerate() {
                    if k > 0 {
                        ui.add_space(4.0);
                    }
                    if let Some(a) = ui.push_id(k, |ui| row_ui(ui, t, g, r)).inner {
                        out = Some(a);
                    }
                }
            });
            // Sensitive in words, never by the border's colour alone.
            let summary = if g.sensitive() {
                format!("{SENSITIVE} \u{b7} {}", g.summary())
            } else {
                g.summary()
            };
            let said = format!("{}, {summary}", g.thing.title());
            ui.ctx()
                .accesskit_node_builder(head.header_response.id, |n| n.set_label(said));
            ui.label(
                RichText::new(summary)
                    .size(crate::kit::SMALL)
                    .color(c(t.text_muted)),
            );
        });
        ui.add_space(crate::kit::GAP);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permission_dialog::SectionItem;
    use hideout_supervisor::contain::Held;

    fn section(id: &str, name: &str, items: &[(&str, Group, ItemWord)]) -> Section {
        Section {
            id: id.into(),
            name: name.into(),
            items: items
                .iter()
                .map(|(raw, group, word)| SectionItem {
                    stream: None,
                    raw: (*raw).into(),
                    line: format!("line {raw}"),
                    group: *group,
                    word: *word,
                    answered: false,
                })
                .collect(),
            allowed_on: None,
            history: Vec::new(),
            kept_void: None,
            keep: None,
            can_change: true,
            note: None,
            held: Held::Contained,
            info_held: hideout_supervisor::contain::Held::Unsaid,
        }
    }

    /// A stream of key presses goes under the keys; the others stay between apps, each said
    /// with what it carries (#1634).
    #[test]
    fn a_live_stream_goes_by_what_it_carries() {
        let streams = [
            (
                "channel.open:lights/a",
                ChannelClass::Normal,
                "It carries: Colours",
            ),
            (
                "channel.open:lights/b",
                ChannelClass::Sensitive,
                "Sensitive. It carries: Names",
            ),
            (
                "channel.open:lights/c",
                ChannelClass::Keys,
                "Sensitive. It carries: Every key",
            ),
            (
                "channel.open:lights/d",
                ChannelClass::Unknown,
                "Sensitive. Unknown data from Example Lights. Hideout can't say what this stream \
                 carries.",
            ),
        ];
        let items = streams.map(|(raw, class, _)| {
            let g = if class == ChannelClass::Normal {
                Group::MakeChanges
            } else {
                Group::Sensitive
            };
            (raw, g, ItemWord::Allowed)
        });
        let mut s = section("a", "Example", &items);
        for (i, (_, class, carries)) in s.items.iter_mut().zip(streams) {
            i.stream = Some(Stream {
                class,
                carries: carries.into(),
                from: "Example Lights".into(),
            });
        }
        let g = group(&[s]);
        let things: Vec<(Thing, bool, Vec<&str>)> = g
            .iter()
            .map(|g| {
                let mut raws: Vec<&str> = g.rows.iter().map(|r| r.raw.as_str()).collect();
                raws.sort_unstable();
                (g.thing, g.sensitive(), raws)
            })
            .collect();
        assert_eq!(things.len(), 2);
        assert!(things.contains(&(Thing::Keys, true, vec![streams[2].0])));
        assert!(things.contains(&(
            Thing::BetweenApps,
            true,
            vec![streams[0].0, streams[1].0, streams[3].0]
        )));
        for g in &g {
            for r in &g.rows {
                let carries = streams.iter().find(|s| s.0 == r.raw).unwrap().2;
                assert_eq!(r.row_line().as_deref(), Some(carries));
                assert!(
                    r.said(g.thing).ends_with(&format!(". {carries}")),
                    "{}",
                    r.said(g.thing)
                );
            }
        }
    }

    #[test]
    fn a_permission_goes_under_its_thing() {
        for (raw, thing) in [
            ("key.events", Thing::Keys),
            ("audio.inputs.mute", Thing::Microphone),
            ("net", Thing::Network),
            ("net.connect:127.0.0.1:4455", Thing::Network),
            ("files", Thing::Files),
            ("secrets.ref:obs", Thing::Files),
            ("ai.ask:local", Thing::Ai),
            ("device.hid:keyboard", Thing::Keyboard),
            ("lighting.write", Thing::Keyboard),
            ("screens.write", Thing::Keyboard),
            ("provide:lights.page", Thing::Keyboard),
            ("provide:health.read", Thing::Keyboard),
            ("provide:pc_lighting.set_zone", Thing::PcLights),
            ("apps.watch:obs64.exe", Thing::Programs),
            ("provide:overlay.set_shown", Thing::Windows),
            ("ui.window", Thing::Windows),
            ("provide:tray.panel", Thing::Tray),
            ("hub.notify", Thing::Tray),
            ("facts.write:broadcast.*", Thing::BetweenApps),
            ("channel.open:/offer:", Thing::BetweenApps),
            ("provide:scene.start", Thing::BetweenApps),
            ("something.new", Thing::Other),
        ] {
            assert_eq!(thing_of(raw), thing, "{raw}");
        }
    }

    #[test]
    fn sensitive_things_come_first_and_apps_share_a_thing() {
        let a = section(
            "m.b",
            "Beta",
            &[
                ("audio.inputs.mute", Group::MakeChanges, ItemWord::Allowed),
                ("net.connect:1.2.3.4:5", Group::Sensitive, ItemWord::Off),
                ("hid.raw", Group::CantBeAllowed, ItemWord::CantBeAllowed),
            ],
        );
        let b = section(
            "m.a",
            "Alpha",
            &[
                ("audio.inputs.read", Group::MakeChanges, ItemWord::Waits),
                ("facts.write:x.*", Group::ShareStatus, ItemWord::Allowed),
            ],
        );
        let g = group(&[a, b]);
        let things: Vec<Thing> = g.iter().map(|g| g.thing).collect();
        assert_eq!(
            things,
            vec![Thing::Network, Thing::Microphone, Thing::BetweenApps]
        );
        assert!(g[0].sensitive() && !g[1].sensitive());
        // Both apps under the microphone, by name; the item that can't be allowed is not listed.
        let mic: Vec<&str> = g[1].rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(mic, vec!["Alpha", "Beta"]);
        assert_eq!(g[1].summary(), "2 apps, 1 allowed");
        assert_eq!(g[0].summary(), "1 app, nothing allowed");
        assert!(g.iter().all(|g| g.thing != Thing::Keyboard));
    }

    /// #1529: the rows whose switch doesn't limit them are marked with why; the row says it
    /// after its state, and a folded group counts them.
    #[test]
    fn the_rows_an_app_can_do_on_its_own_say_so() {
        let items = [
            ("net", Group::Sensitive, ItemWord::Off),
            ("net.connect:1.2.3.4:5", Group::Sensitive, ItemWord::Allowed),
            ("files", Group::MakeChanges, ItemWord::Allowed),
            ("device.hid:keyboard", Group::Sensitive, ItemWord::Waits),
            ("lighting.write", Group::MakeChanges, ItemWord::Allowed),
            ("secrets", Group::MakeChanges, ItemWord::Off),
        ];
        let marked = |held: Held| {
            let mut s = section("m.a", "Alpha", &items);
            s.held = held;
            let mut raws: Vec<String> = group(&[s])
                .iter()
                .flat_map(|g| &g.rows)
                .filter(|r| r.open.is_some())
                .map(|r| r.raw.clone())
                .collect();
            raws.sort();
            raws
        };
        for held in [Held::Off, Held::Outside] {
            assert_eq!(
                marked(held),
                [
                    "device.hid:keyboard",
                    "files",
                    "net",
                    "net.connect:1.2.3.4:5",
                    "secrets"
                ]
            );
        }
        // #1534: not knowing how an app runs claims nothing about its saved secrets.
        assert_eq!(marked(Held::Unsaid), ["secrets"]);
        assert_eq!(marked(Held::Contained), [""; 0]);
        assert_eq!(marked(Held::ContainedDevices), ["device.hid:keyboard"]);
        let mut s = section("m.a", "Alpha", &items);
        s.held = Held::Off;
        let g = group(&[s]);
        let net = g.iter().find(|g| g.thing == Thing::Network).unwrap();
        assert_eq!(net.summary(), "1 app, 1 allowed, 2 not limited");
        let row = net.rows.iter().find(|r| r.raw == "net").unwrap();
        assert_eq!(
            row.said(Thing::Network),
            "Network: Alpha, line net, Off. Not limited: Alpha can do this on its own."
        );
        let light = g
            .iter()
            .flat_map(|g| &g.rows)
            .find(|r| r.raw == "lighting.write")
            .unwrap();
        assert_eq!(light.row_line(), None);
        assert_eq!(
            light.said(Thing::Keyboard),
            "Keyboard, its lights and screen: Alpha, line lighting.write, Allowed"
        );
        let own = g.iter().find(|g| g.thing == Thing::Keyboard).unwrap();
        // The device row is marked, the light row beside it is not.
        assert_eq!(own.summary(), "1 app, 1 allowed, 1 not limited");
    }

    /// #1534: a row that couldn't be checked says so in the row and its name, and a folded group
    /// counts it apart from the rows not limited; what only Hideout does has no mark.
    #[test]
    fn the_rows_that_could_not_be_checked_say_so() {
        let items = [
            ("net", Group::Sensitive, ItemWord::Allowed),
            ("lighting.write", Group::MakeChanges, ItemWord::Allowed),
        ];
        for (held, line) in [
            (
                Held::Unchecked,
                "Couldn't check if this is limited. Restart your PC so Hideout can check again.",
            ),
            (
                Held::UncheckedEarlier,
                "Couldn't check if this is limited. Restart your PC to end an earlier copy of \
                 Alpha.",
            ),
        ] {
            let mut a = section("m.a", "Alpha", &items);
            a.held = held;
            let mut b = section("m.b", "Beta", &items[..1]);
            b.held = Held::Off;
            let g = group(&[a, b]);
            let net = g.iter().find(|g| g.thing == Thing::Network).unwrap();
            assert_eq!(
                net.summary(),
                "2 apps, 2 allowed, 1 not limited, 1 not checked"
            );
            let row = net.rows.iter().find(|r| r.app == "m.a").unwrap();
            assert_eq!(row.row_line().as_deref(), Some(line));
            assert_eq!(
                row.said(Thing::Network),
                format!("Network: Alpha, line net, Allowed. {line}")
            );
            let light = g.iter().find(|g| g.thing == Thing::Keyboard).unwrap();
            assert_eq!(light.summary(), "1 app, 1 allowed");
        }
        let [through, own, _] = limits_lines(true, true, true, true);
        assert!(through.contains(
            "except on rows that say \u{201c}Not limited\u{201d} or \u{201c}Couldn't \
             check\u{201d}, where"
        ));
        assert!(own.ends_with(" Rows Hideout couldn't check say \u{201c}Couldn't check\u{201d}."));
        for contains in [false, true] {
            for line in limits_lines(contains, true, false, true) {
                assert!(!line.contains("Couldn't check"), "{line:?}");
            }
        }
        assert_eq!(
            UNREAD,
            "Hideout couldn't check for apps left running before it restarted. Restart your PC \
             to end any."
        );
    }

    /// #1534: a row with no switch reads its mark for how the app runs, and without one says
    /// Hideout does nothing with it; both pages read the same.
    #[test]
    fn a_row_with_no_switch_says_its_mark_or_that_nothing_is_done() {
        const OWN: &str = "Not limited: Alpha can do this on its own.";
        const NONE: &str = "Hideout doesn't do anything with this.";
        const UNCHECKED: &str = "Couldn't check if this is limited. Restart your PC so Hideout \
             can check again.";
        const EARLIER: &str = "Couldn't check if this is limited. Restart your PC to end an \
             earlier copy of Alpha.";
        for (held, secret) in [
            (Held::Off, OWN),
            (Held::Outside, OWN),
            (Held::Contained, NONE),
            (Held::ContainedDevices, NONE),
            (Held::Unsaid, NONE),
            (Held::Unchecked, UNCHECKED),
            (Held::UncheckedEarlier, EARLIER),
        ] {
            let mut s = section(
                "m.a",
                "Alpha",
                &[
                    ("ui.window", Group::MakeChanges, ItemWord::NoSwitch),
                    ("secrets.ref:vault", Group::Sensitive, ItemWord::NoSwitch),
                ],
            );
            s.held = held;
            for (i, under) in s.items.iter().zip([OWN, secret]) {
                assert_eq!(s.row_line(i).as_deref(), Some(under), "{held:?}");
                assert_eq!(
                    s.row_said(i),
                    format!("{}: {}, No switch. {under}", i.group.heading(), i.line)
                );
            }
            let g = group(&[s]);
            for r in g.iter().flat_map(|g| &g.rows) {
                let under = if r.raw == "ui.window" { OWN } else { secret };
                assert_eq!(r.row_line().as_deref(), Some(under), "{held:?}");
                let thing = thing_of(&r.raw);
                assert_eq!(
                    r.said(thing),
                    format!("{}: Alpha, {}, No switch. {under}", thing.title(), r.line)
                );
            }
        }
    }

    /// #1534: a thing's summary counts the rows with no switch apart, and says "nothing
    /// allowed" only where none of its rows is without one.
    #[test]
    fn a_summary_counts_the_rows_with_no_switch() {
        use ItemWord::{Allowed, NoSwitch, Off, Waits};
        let of = |held: Held, items: &[(&str, Group, ItemWord)]| {
            let mut s = section("m.a", "Alpha", items);
            s.held = held;
            let g = group(&[s]);
            assert_eq!(g.len(), 1, "one thing");
            g[0].summary()
        };
        let secret = |w| ("secrets.ref:vault", Group::Sensitive, w);
        let files = |w| ("files", Group::MakeChanges, w);
        assert_eq!(
            of(Held::Off, &[("ui.window", Group::MakeChanges, NoSwitch)]),
            "1 app, 1 with no switch, 1 not limited"
        );
        for (held, items, summary) in [
            (
                Held::Contained,
                vec![secret(NoSwitch)],
                "1 app, 1 with no switch",
            ),
            (
                Held::Contained,
                vec![secret(NoSwitch), files(Off)],
                "1 app, 1 with no switch",
            ),
            (
                Held::Contained,
                vec![secret(NoSwitch), files(Allowed)],
                "1 app, 1 allowed, 1 with no switch",
            ),
            (
                Held::Off,
                vec![secret(NoSwitch), files(Allowed)],
                "1 app, 1 allowed, 1 with no switch, 2 not limited",
            ),
            (
                Held::Unchecked,
                vec![secret(NoSwitch)],
                "1 app, 1 with no switch, 1 not checked",
            ),
            (Held::Contained, vec![files(Off)], "1 app, nothing allowed"),
            // Still waiting: it doesn't read "No switch" yet.
            (
                Held::Contained,
                vec![secret(Waits)],
                "1 app, nothing allowed",
            ),
        ] {
            assert_eq!(of(held, &items), summary, "{held:?} {items:?}");
        }
    }

    /// #2062: a network item nobody answered keeps its word (it waits for an Allow) and shows
    /// the information line, and is left out of the Sensitive and "not limited" counts; one with
    /// a saved answer, "Use any network" and an app that is not an ordinary program by its
    /// setting keep their switch and their mark.
    #[test]
    fn a_network_item_never_answered_shows_the_information_line() {
        use ItemWord::{Off, Waits};
        const NET: &str = "net.connect:api.example.com:443";
        let net = |w| (NET, Group::Sensitive, w);
        let of = |held: Held, items: &[(&str, Group, ItemWord)]| {
            let mut s = section("m.a", "Alpha", items);
            s.held = held;
            s.info_held = held;
            group(&[s])
        };
        let g = of(Held::Off, &[net(Waits)]);
        let r = &g[0].rows[0];
        assert!(r.info && r.word == Waits && !r.sensitive && r.open.is_none());
        assert_eq!(r.row_line().as_deref(), Some(NETWORK_INFO));
        assert!(r
            .said(g[0].thing)
            .ends_with(&format!("{}. {NETWORK_INFO}", Waits.word())));
        assert!(!g[0].sensitive());
        assert_eq!(g[0].summary(), "1 app, nothing allowed");
        // Not an ordinary program by its setting: the same row has no information line.
        for held in [Held::Contained, Held::Unchecked, Held::Unsaid] {
            let g = of(held, &[net(Waits)]);
            assert!(!g[0].rows[0].info, "{held:?}");
        }
        // A saved decline keeps Off and its mark; so does an earlier choice.
        let g = of(Held::Off, &[net(Off)]);
        let r = &g[0].rows[0];
        assert!(!r.info && r.word == Off && r.sensitive);
        assert!(r.row_line().unwrap().starts_with("Not limited:"));
        let mut s = section("m.a", "Alpha", &[net(Waits)]);
        s.held = Held::Off;
        s.info_held = Held::Off;
        s.items[0].answered = true;
        assert!(!group(&[s])[0].rows[0].info);
        // "Use any network" and a wide host or port keep their switch.
        for raw in ["net", "net.connect:*.com:*", "net.connect:example.com:*"] {
            let g = of(Held::Off, &[(raw, Group::Sensitive, Waits)]);
            assert!(!g[0].rows[0].info, "{raw}");
        }
    }

    /// #1534: the card's first line in its three forms. Wherever rows can be turned off, it
    /// says a live stream from an app may outlast the turn-off.
    #[test]
    fn the_first_line_says_what_can_outlast_a_turn_off() {
        let start = "What an app does through Hideout, such as your keyboard and lights. Turning \
                     one off takes effect at once";
        let rows = "where a connection already open can stay open until the app stops. A live \
                    stream already coming from an app may stay open until that app stops.";
        assert_eq!(
            limits_lines(false, true, false, true)[0],
            format!("{start}, except on rows that say \u{201c}Not limited\u{201d}, {rows}")
        );
        assert_eq!(
            limits_lines(false, true, true, true)[0],
            format!(
                "{start}, except on rows that say \u{201c}Not limited\u{201d} or \
                 \u{201c}Couldn't check\u{201d}, {rows}"
            )
        );
        assert_eq!(
            limits_lines(false, false, false, true)[0],
            format!("{start}.")
        );
    }

    /// #1529: the card says which way apps run, points at rows only when there are some, and
    /// its words name no setting, file or Windows feature.
    #[test]
    fn the_card_says_how_far_the_switches_reach() {
        let lines = |contains, rows| limits_lines(contains, rows, false, true);
        let (off, on) = (lines(false, true), lines(true, true));
        assert_eq!((&off[0], &off[2]), (&on[0], &on[2]));
        assert!(off[0].contains("except on rows that say \u{201c}Not limited\u{201d}"));
        assert!(!off[0].contains("Everything"));
        assert!(off[1].starts_with("Not limited: what an app does on its own."));
        assert!(on[1].starts_with("Windows also keeps each app off the network"));
        assert!(on[1].contains("it treats all device permissions as one"));
        assert_eq!(
            off[2],
            "To stop an app completely, choose Turn off in its row's menu on the Apps page."
        );
        let no_menu = limits_lines(false, true, false, false);
        assert_eq!(
            no_menu[2],
            "To stop an app, choose Quit Hideout in the tray menu. Hideout's apps stop while \
             it's closed."
        );
        assert_eq!(&no_menu[..2], &off[..2]);
        assert!(!INTRO.contains("can touch"));
        let (none_off, none_on) = (lines(false, false), lines(true, false));
        assert!(none_off[1].ends_with("whatever is set here."));
        assert!(none_on[1].ends_with("from its next start."));
        for line in none_off.iter().chain(&none_on) {
            assert!(!line.to_lowercase().contains("rows"), "{line:?}");
        }
        let unchecked = limits_lines(true, true, true, true);
        for line in off
            .iter()
            .chain(&on)
            .chain(&none_off)
            .chain(&unchecked)
            .map(String::as_str)
            .chain([LIMITS_TITLE, INTRO, UNREAD, LIMITS_STOP_QUIT])
        {
            let l = line.to_lowercase();
            for bad in [
                "module",
                "grant",
                "hash",
                "sandbox",
                "contain",
                "setting",
                "hideout.toml",
                "appcontainer",
            ] {
                assert!(!l.contains(bad), "{bad:?} in {line:?}");
            }
        }
    }
}
