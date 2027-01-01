// SPDX-License-Identifier: MIT
//! Draws one panel's tree in egui (§5.2). Each panel draws in its own guarded scope: a panic
//! greys that panel ("<Module>'s page couldn't be shown"), not the hub (§5.5). Input becomes
//! [`Interaction`]s that the host turns into `ui.event`. Live streams are stubs until H2.9: a
//! `canvas` draws its declared shapes, `image` and `text` show what they are bound to.

use crate::asset_view;
use crate::assets::Assets;
use crate::model::{
    binding, send_words, ChildPage, ChildPhase, HostedPanel, Interaction, PanelHost, PanelKey,
    PanelState, CHILD_OPENING,
};
use crate::secret::{is_secret, SecretText};
use crate::stream_view::{self, StreamDraw};
use crate::streams::{StreamAct, StreamKey, Streams};
use crate::view::ViewState;
use egui::{Color32, Rect, RichText, Sense, Stroke, Ui, Vec2};
use foxglove_plugin::wipe::WipeString;
use hideout_contract::messages::ActivityKind;
use hideout_contract::module::Slot;
use hideout_contract::panel::{child_opens, Node};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};

/// What one draw saw: the screen rect of each node (tab buttons as `<tabs>#<child>`, colour
/// swatches as `<color>#<index>` and its picker as `<color>#picker`, canvas shapes as
/// `<canvas>/<shape>`), for hit tests and window-free tests.
#[derive(Debug, Default)]
pub struct DrawReport {
    pub rects: HashMap<String, Rect>,
    pub panicked: bool,
    /// Stream controls pressed this draw (already applied; the hub handles `OpenLog`).
    pub stream_acts: Vec<StreamAct>,
    /// Buttons with `opens` or `action` that were pressed (v1.4). An `action` is already queued
    /// as `action.invoke` ([`PanelHost::invoke`]); an `opens` is for the hub to navigate
    /// ([`PanelHost::navigate`]).
    pub go: Vec<Go>,
    /// The text of each `value` and `label` drawn, in tree order: a tile's accessible name is
    /// its title and these (docs/hideout-plugin-modules-ux.md, Keyboard and screen reader).
    pub texts: Vec<String>,
    /// The first `value` drawn (a tile's glance) and its `tone`: what the tray panel tells a
    /// state change by (docs/hideout-plugin-modules-ux.md, Keyboard and screen reader).
    pub glance: Option<Glance>,
    /// The first `label`'s text (a tile's sub line).
    pub sub: Option<String>,
}

/// A `value` node's text and `tone` as drawn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Glance {
    pub text: String,
    /// The `tone` word as given (`None` without one).
    pub tone: Option<String>,
}

/// A button that the hub handles itself (§5.2, v1.4): no `ui.event` is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Go {
    /// `opens`: `"page"`, `"page#<node id>"`, `"settings"`, `"apps"`, `"panel:<id>"` or
    /// `"panel:<id>#<node id>"`, about the panel's own module.
    Open { module: String, target: String },
    /// `action`: one of the module's `[[actions]]`.
    Action { module: String, action: String },
    /// `launch` (v1.29): one of the module's `[[launch]]` entries, from the user's own press of
    /// a button on its `page` panel. Already queued as [`HubCall::Launch`].
    Launch {
        module: String,
        launch: String,
        panel: String,
        node: String,
    },
    /// `opens` on an `image` (v1.49), `child:<id>`: the user's own click or Enter on the picture
    /// of the page `panel`. The hub finds the row `child` in the list of `module` only.
    Child {
        module: String,
        panel: String,
        child: String,
    },
}

impl DrawReport {
    /// Adds what another part of the same page saw.
    pub(crate) fn merge(&mut self, part: DrawReport) {
        for (id, rect) in part.rects {
            self.rects.entry(id).or_insert(rect);
        }
        self.panicked |= part.panicked;
        self.stream_acts.extend(part.stream_acts);
        self.go.extend(part.go);
        self.texts.extend(part.texts);
        self.glance = self.glance.take().or(part.glance);
        self.sub = self.sub.take().or(part.sub);
    }
}

/// Draws the panel `key` into `ui`. Unknown keys draw nothing.
pub fn panel_ui(host: &mut PanelHost, ui: &mut Ui, key: &PanelKey) -> DrawReport {
    panel_body(host, ui, key, Body::PAGE)
}

/// A module's page as the hub shows it: its state and notice lines, which stay in sight, then
/// its tree and the hub's Keys and Settings (§4.7) in one scroll area. With the sections after the tree's own area, a page taller than the window
/// left them below its bottom edge, where nothing could scroll to them (#1117). `quiet` leaves
/// out the state line: the hub drew the crash bar or the stopped card above the page
/// (docs/hideout-supervisor-ux.md), which already say the state. The offset is kept in the view
/// state under the tree's root, as the tree's own area keeps it (§5.6).
/// A page laid out as a `split` (v1.34) fills the room instead, and its panes scroll on their
/// own ([`crate::split`]).
pub fn page_ui(host: &mut PanelHost, ui: &mut Ui, key: &PanelKey, quiet: bool) -> DrawReport {
    let all = ui.available_rect_before_wrap();
    crate::home::before(host, ui.ctx(), key);
    crate::tab_keys::before(host, ui, key, all);
    let report = page_tree(host, ui, key, quiet);
    crate::home::after(host, ui.ctx(), key, ui.layer_id(), all);
    crate::tab_keys::after(host, ui.ctx(), key, ui.layer_id(), all);
    report
}

fn page_tree(host: &mut PanelHost, ui: &mut Ui, key: &PanelKey, quiet: bool) -> DrawReport {
    let Some(root) = host.panel(key).map(|p| p.tree.id.clone()) else {
        return DrawReport::default();
    };
    // Above the scroll area: why a press was refused, or why the controls are greyed, shows
    // wherever the page is scrolled to.
    let header_panicked = panel_header(host, ui, key, !quiet);
    // A stopped panel draws no tree, nor does a child page the hub words itself (v1.33): the
    // short page neither takes the kept place nor writes over it.
    let stopped = |host: &PanelHost| {
        host.panel(key).is_some_and(|p| {
            matches!(p.state, PanelState::Broken | PanelState::Quarantined)
                || p.child.as_ref().is_some_and(ChildPage::bare)
        })
    };
    if !stopped(host) && crate::split::is_split(host, key) {
        let mut report = crate::split::page(host, ui, key);
        report.panicked |= header_panicked;
        return report;
    }
    let follow = host.panel(key).is_some_and(|p| follows_end(&p.tree));
    let area = egui::ScrollArea::vertical()
        .id_salt(node_salt(key, &root))
        .auto_shrink([false, true]);
    let kept = host
        .view(key)
        .filter(|v| !stopped(host) && v.restore && !(follow && v.at_end))
        .and_then(|v| v.scroll.get(&root));
    let mut area = placed(area, kept, follow);
    let follow_cards = follow && !stopped(host);
    if follow_cards {
        let marked = crate::card::marks_cards(host.manifest(&key.module).map(|m| m.hub.as_str()));
        let pending = host
            .panel(key)
            .map(|p| crate::card::cards(&p.tree, marked))
            .unwrap_or_default();
        area = before_cards(host.view_mut(key), pending, area);
    }
    let body = Body::INSIDE;
    let output = area.show(ui, |ui| {
        let top = ui.max_rect().top();
        let report = panel_body(host, ui, key, body);
        crate::sections::page_sections_ui(host, ui, key);
        if follow_cards {
            to_end(host, ui, key);
        }
        (top, report)
    });
    if follow_cards {
        after_cards(ui, host.view_mut(key), &output);
    }
    if !stopped(host) {
        let view = host.view_mut(key);
        keep_place(
            ui,
            &mut view.scroll,
            &mut view.at_end,
            &root,
            follow,
            &output,
        );
    }
    let (_, mut report) = output.inner;
    report.panicked |= header_panicked;
    report
}

/// Pane `i` of a split page, for [`crate::split`], which brings its scroll area.
pub(crate) fn pane_body(host: &mut PanelHost, ui: &mut Ui, key: &PanelKey, i: usize) -> DrawReport {
    let body = Body {
        part: Some(i),
        ..Body::INSIDE
    };
    panel_body(host, ui, key, body)
}

/// Whether a node asks to stay at its end (`follow_end`, v1.33).
pub(crate) fn follows_end(n: &Node) -> bool {
    n.props.get("follow_end") == Some(&Value::Bool(true))
}

/// A scroll area that takes its `kept` place back after a rebuild (§5.6). With `follow` (v1.33)
/// it opens at the end and stays there while its content grows, until the user scrolls up; a
/// page left at its end comes back at the new one, so it has nothing `kept`.
pub(crate) fn placed(
    area: egui::ScrollArea,
    kept: Option<&[f32; 2]>,
    follow: bool,
) -> egui::ScrollArea {
    match kept {
        // For this draw the area doesn't stick: egui would take a fresh one to its end.
        Some([x, y]) => area.scroll_offset(Vec2::new(*x, *y)),
        None => area.stick_to_bottom(follow),
    }
}

/// [`crate::card::before`] for a following area about to draw.
pub(crate) fn before_cards(
    view: &mut ViewState,
    pending: Vec<String>,
    area: egui::ScrollArea,
) -> egui::ScrollArea {
    let asked = view.focus.clone().or_else(|| view.here.clone());
    crate::card::before(&mut view.cards, pending, asked, area)
}

/// At the end of a following area's content: scrolls there when "Jump to latest" asked. Measured
/// in the same draw, so content that has just grown is not left below.
pub(crate) fn to_end(host: &PanelHost, ui: &Ui, key: &PanelKey) {
    if host.view(key).is_some_and(|v| v.cards.jumping()) {
        ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
    }
}

/// [`crate::card::after`] for a following area that drew; its content gave back its top and
/// what it saw.
pub(crate) fn after_cards(
    ui: &mut Ui,
    view: &mut ViewState,
    output: &egui::scroll_area::ScrollAreaOutput<(f32, DrawReport)>,
) {
    if ui.is_sizing_pass() {
        return;
    }
    let drawn = crate::card::Drawn {
        area: output.id,
        offset: output.state.offset.y,
        content: output.content_size.y,
        view: output.inner_rect,
        top: output.inner.0,
    };
    crate::card::after(ui, &mut view.cards, drawn, &output.inner.1.rects);
}

/// Keeps a scroll area's offset under `id` in `places`, and for a `follow` area whether it is at
/// its end.
pub(crate) fn keep_place<R>(
    ui: &Ui,
    places: &mut HashMap<String, [f32; 2]>,
    at_end: &mut bool,
    id: &str,
    follow: bool,
    output: &egui::scroll_area::ScrollAreaOutput<R>,
) {
    let o = output.state.offset;
    let before = places.insert(id.to_string(), [o.x, o.y]);
    if follow {
        let end = (output.content_size.y - output.inner_rect.height()).max(0.0);
        *at_end = o.y >= end - 0.5;
        // egui moves to the end after it has drawn: one more frame shows it.
        if before != Some([o.x, o.y]) {
            ui.ctx().request_repaint();
        }
    }
}

/// A button of a child page the hub words itself (v1.33).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ChildButton {
    Close,
    Retry,
}

/// The body of a child page whose tree isn't here: "Opening\u{2026}", or why there is none, with
/// the way on. A waiting or quarantined page says so in the lines above.
fn child_words(
    ui: &mut Ui,
    panel: &HostedPanel,
    rects: &mut HashMap<String, Rect>,
) -> Option<ChildButton> {
    let phase = panel.child.as_ref()?.phase();
    let (words, button) = match phase {
        ChildPhase::Opening => (CHILD_OPENING, None),
        ChildPhase::Gone(words) => (
            words.as_str(),
            Some(("hub.child.close", "Close tab", ChildButton::Close)),
        ),
        ChildPhase::Refused(reason) => (
            reason.as_str(),
            Some(("hub.child.retry", "Try again", ChildButton::Retry)),
        ),
        ChildPhase::Waiting | ChildPhase::Ready => return None,
    };
    cold_line(ui, words, None);
    let (id, label, press) = button?;
    let r = ui.button(label);
    rects.insert(id.to_string(), r.rect);
    r.clicked().then_some(press)
}

/// [`draw_header`] for [`page_ui`], covered as [`panel_body`] covers a body: whether it
/// panicked.
fn panel_header(host: &mut PanelHost, ui: &mut Ui, key: &PanelKey, banner: bool) -> bool {
    let mut panicked = false;
    host.breadcrumb = Some(key.clone());
    if let Some((panel, ..)) = host.parts(key) {
        if catch_unwind(AssertUnwindSafe(|| draw_header(ui, panel, banner))).is_err() {
            log::error!("{}/{}: drawing the panel panicked", key.module, key.panel);
            panel.state = PanelState::Broken;
            panicked = true;
        }
    }
    host.breadcrumb = None;
    panicked
}

/// How a panel body draws.
#[derive(Clone, Copy)]
struct Body {
    /// The lines above the tree ([`draw_header`]); [`page_ui`] draws them itself.
    header: bool,
    /// The state line above a panel that isn't live.
    banner: bool,
    /// In a scroll area of its own ([`page_ui`] brings one). A tile has a small fixed body (the
    /// tile caps, §5.5) and never scrolls: in the tray grid a scroll area clipped it at its
    /// minimum height, which cut off a fourth row (the Focus timer's Pause under its meter,
    /// #991).
    scroll: bool,
    /// Press the body's button this draw (Space on a focused tile).
    press: bool,
    /// Only this pane of the page's `split` (v1.34).
    part: Option<usize>,
}

impl Body {
    const PAGE: Body = Body {
        header: true,
        banner: true,
        scroll: true,
        press: false,
        part: None,
    };
    /// Inside a scroll area of [`page_ui`]'s, under the lines it drew itself.
    const INSIDE: Body = Body {
        header: false,
        banner: false,
        scroll: false,
        press: false,
        part: None,
    };
}

/// [`panel_ui`]; `banner` draws the state line above a panel that isn't live (a tile's frame
/// says the state itself, without the module's name).
fn panel_body(host: &mut PanelHost, ui: &mut Ui, key: &PanelKey, body: Body) -> DrawReport {
    let mut report = DrawReport::default();
    let mut out = Vec::new();
    let mut go = Vec::new();
    let mut acts = Vec::new();
    host.breadcrumb = Some(key.clone());
    let mut child_press = None;
    let mut pick = None;
    let mut new_child = None;
    let mut activity = Vec::new();
    // A hot swap keeps its streams' last frames at full colour for up to 2 s (UX).
    let swap_grace = host
        .last_seen(&key.module, std::time::Instant::now())
        .is_some_and(|d| d < crate::streams::BACK_GRACE);
    if let Some((panel, view, facts, assets, keys, streams, secrets)) = host.parts(key) {
        let running = panel.state == PanelState::Live
            || (swap_grace && panel.state == PanelState::Greyed("updating".into()));
        if view.refocus.is_some()
            && ui.ctx().cumulative_frame_nr() > view.refocus_frame.saturating_add(3)
        {
            view.refocus = None;
        }
        if view.handover.is_some() {
            let now = ui.ctx().cumulative_frame_nr();
            if view.handover_frame == 0 {
                view.handover_frame = now.max(1);
            } else if now > view.handover_frame.saturating_add(3) {
                view.handover = None;
                view.handover_frame = 0;
            }
        }
        let page = panel.slot == Slot::Page;
        crate::show_focus::before(view, ui);
        let mut d = Draw {
            own_gap: None,
            fresh: false,
            key,
            page,
            view,
            facts,
            assets,
            keys,
            out: &mut out,
            go: &mut go,
            rects: &mut report.rects,
            texts: &mut report.texts,
            glance: &mut report.glance,
            sub: &mut report.sub,
            press: body.press,
            streams,
            secrets,
            stream_acts: &mut acts,
            running,
            now: std::time::Instant::now(),
            beside: false,
            cell: None,
            sliders: SliderColumns::default(),
            pick: &mut pick,
            new_child: &mut new_child,
            activity: &mut activity,
        };
        match catch_unwind(AssertUnwindSafe(|| draw_panel(ui, panel, &mut d, body))) {
            Ok(press) => child_press = press,
            Err(_) => {
                log::error!("{}/{}: drawing the panel panicked", key.module, key.panel);
                panel.state = PanelState::Broken;
                report.panicked = true;
            }
        }
        crate::show_focus::after(d.view, ui.ctx(), &key.panel);
    }
    host.breadcrumb = None;
    match child_press {
        Some(ChildButton::Close) => host.close_child_tab(key),
        Some(ChildButton::Retry) => host.retry_child(key),
        None => {}
    }
    for i in out {
        host.emit(i);
    }
    // The clock is read once per draw, not per event: the hub's 5 s limit does not need finer.
    let at = std::time::Instant::now();
    for (node, kind) in activity {
        host.note_activity(key, &node, kind, at);
    }
    if let Some((node, title)) = pick {
        host.pick_press(key, &node, title.as_deref());
    }
    if let Some((node, group)) = new_child {
        host.new_pressed(key, &node, group.as_deref());
    }
    for g in &go {
        match g {
            Go::Action { module, action } => host.invoke(module, action),
            Go::Launch {
                module,
                launch,
                panel,
                node,
            } => host.launch_pressed(module, launch, panel, node),
            Go::Open { .. } | Go::Child { .. } => {}
        }
    }
    report.go = go;
    let now = std::time::Instant::now();
    for a in &acts {
        host.streams.act(a, now);
    }
    report.stream_acts = acts;
    report
}

/// The colour for a `tone` (§5.2, v1.4) on the current theme; `None` for `neutral` and unknown
/// words (the text colour). Each is at least 4.5:1 on the panel surface. `off` is the quiet
/// colour of a `label`; a `value` draws it as text (#1689).
fn tone_color(ui: &Ui, p: &Map<String, Value>) -> Option<Color32> {
    let word = s(p, "tone")?;
    if word == "off" {
        return Some(off_color(ui.visuals()));
    }
    tone_rgb(word, ui.visuals().dark_mode).map(|(r, g, b)| Color32::from_rgb(r, g, b))
}

/// The theme colour of a coloured `tone` word on a dark or light surface; `None` for
/// `neutral`, `off` (no colour of its own: [`off_color`] on a label, text on a value) and
/// unknown words.
pub fn tone_rgb(word: &str, dark: bool) -> Option<(u8, u8, u8)> {
    let pick = |d: (u8, u8, u8), l: (u8, u8, u8)| Some(if dark { d } else { l });
    match word {
        "active" => pick((0xFF, 0x9E, 0x57), (0xA8, 0x46, 0x00)),
        "live" => pick((0xFF, 0x7A, 0x7A), (0xB0, 0x1E, 0x1E)),
        "ok" => pick((0x72, 0xD6, 0x8F), (0x1C, 0x6E, 0x34)),
        "attention" => pick((0xF5, 0xC4, 0x51), (0x80, 0x5A, 0x00)),
        _ => None,
    }
}

fn toned(ui: &Ui, p: &Map<String, Value>, text: RichText) -> RichText {
    match tone_color(ui, p) {
        Some(c) => text.color(c),
        None => text,
    }
}

fn lum(c: Color32) -> f32 {
    let ch = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.039_28 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
}

/// WCAG contrast ratio of two opaque colours.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// The `off` tone: the weak text colour as it lands on the panel and window fills, pulled toward
/// the text colour only as far as needed for 4.5:1 on both (egui's weak text is 4.4:1 on the
/// light panel, #1142 review).
pub fn off_color(v: &egui::Visuals) -> Color32 {
    let fills = [v.panel_fill.to_opaque(), v.window_fill.to_opaque()];
    let (weak, text) = (v.weak_text_color(), v.text_color());
    for i in 0..=20 {
        let c = weak.lerp_to_gamma(text, i as f32 / 20.0);
        if fills.iter().all(|f| contrast(over(c, *f), *f) >= 4.5) {
            return over(c, fills[0]);
        }
    }
    text
}

/// The edge of an unchecked toggle: the resting edge colour pulled toward the text colour only as
/// far as needed for 3:1 (WCAG 1.4.11) on the page, the card and the box's own fill.
pub fn toggle_edge(v: &egui::Visuals) -> Color32 {
    let fills = [
        v.panel_fill.to_opaque(),
        v.window_fill.to_opaque(),
        v.faint_bg_color.to_opaque(),
        v.widgets.inactive.bg_fill.to_opaque(),
    ];
    let (from, text) = (v.widgets.inactive.bg_stroke.color, v.text_color());
    for i in 0..=20 {
        let c = from.lerp_to_gamma(text, i as f32 / 20.0);
        if fills.iter().all(|f| contrast(c, *f) >= 3.0) {
            return c;
        }
    }
    text
}

/// Draws `add` (a checkbox): its edge is the [`toggle_edge`] at rest and the full text colour under
/// the pointer, with the keyboard focus or a press (the `active` style).
pub fn toggle_box<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope(|ui| {
        let edge = toggle_edge(ui.visuals());
        let text = ui.visuals().text_color();
        let w = &mut ui.visuals_mut().widgets;
        w.inactive.bg_stroke = Stroke::new(EDGE_WIDTH, edge);
        w.hovered.bg_stroke = Stroke::new(EDGE_WIDTH, text);
        w.active.bg_stroke = Stroke::new(EDGE_WIDTH, text);
        add(ui)
    })
    .inner
}

/// The styles of a choice's list items: the kit's plain 1 px look (the quiet border at rest,
/// a quarter of the way to the text colour under the pointer), not the 1.5 px edge of a control.
pub fn list_widgets(v: &egui::Visuals) -> egui::style::Widgets {
    let mut w = v.widgets.clone();
    let quiet = w.noninteractive.bg_stroke;
    let hover = Stroke::new(quiet.width, quiet.color.lerp_to_gamma(v.text_color(), 0.25));
    for state in [&mut w.inactive, &mut w.active, &mut w.open] {
        state.bg_stroke = quiet;
    }
    w.hovered.bg_stroke = hover;
    w
}

/// Draws `add` (a combo box): the button's edge is the [`toggle_edge`] at rest and the full text
/// colour under the pointer, with the keyboard focus, a press or the open list (1784 for toggles,
/// 1797 must-fix 3 for choices). `add` gets the widget styles as they were before, to put back
/// inside the popup, whose items keep the kit's plain look.
pub fn choice_box<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui, &egui::style::Widgets) -> R) -> R {
    let plain = list_widgets(ui.visuals());
    ui.scope(|ui| {
        let edge = toggle_edge(ui.visuals());
        let text = ui.visuals().text_color();
        let w = &mut ui.visuals_mut().widgets;
        w.inactive.bg_stroke = Stroke::new(EDGE_WIDTH, edge);
        for state in [&mut w.hovered, &mut w.active, &mut w.open] {
            state.bg_stroke = Stroke::new(EDGE_WIDTH, text);
        }
        add(ui, &plain)
    })
    .inner
}

/// The strokes of a bordered control, for every state (1799, after the toggle's 1785 and the
/// choice's 1798): the [`toggle_edge`] at rest and the full text colour at the same 1.5 px under
/// the pointer, with a press, with the keyboard focus and while a list is open. The width is the
/// same in every state and `expansion` stays 0, so a control never changes size between states.
/// The hub's kit calls this once for every button, text box and list button it draws.
pub fn edge_widgets(v: &mut egui::Visuals) {
    let edge = toggle_edge(v);
    let text = v.text_color();
    let w = &mut v.widgets;
    w.inactive.bg_stroke = Stroke::new(EDGE_WIDTH, edge);
    for state in [&mut w.hovered, &mut w.active, &mut w.open] {
        state.bg_stroke = Stroke::new(EDGE_WIDTH, text);
    }
}

/// The width of a bordered control's edge in every state.
pub const EDGE_WIDTH: f32 = 1.5;

/// Draws `add` (a text field): the edge of [`edge_widgets`] at rest, under the pointer and while
/// pressed, and, while the field has the keyboard focus, the text colour at the same width drawn
/// over the field (egui's own focus stroke is `selection.stroke`, a colour for text on the accent,
/// 1 px; it is also the colour of selected text, so it is left as it is and covered here).
pub fn field_box(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> egui::Response) -> egui::Response {
    ui.scope(|ui| {
        let mut v = ui.visuals().clone();
        edge_widgets(&mut v);
        *ui.visuals_mut() = v;
        let r = add(ui);
        if r.has_focus() {
            let v = ui.visuals();
            ui.painter().rect_stroke(
                r.rect,
                v.widgets.active.corner_radius,
                Stroke::new(EDGE_WIDTH, v.text_color()),
                egui::StrokeKind::Inside,
            );
        }
        r
    })
    .inner
}

/// The keyboard focus ring of words that can hold the focus and are not a control: a `live` or
/// named `value`, a `focus_on_show` heading (#2106). The ring of a row, painted just outside the
/// words so that it crosses no letter and nothing moves. It ends inside the 3 points a scroll
/// area leaves beside its content.
pub(crate) fn words_ring(ui: &Ui, r: &egui::Response) {
    if r.has_focus() {
        let v = ui.visuals();
        ui.painter().rect_stroke(
            r.rect.expand(1.0),
            v.widgets.active.corner_radius,
            Stroke::new(RING_WIDTH, v.hyperlink_color),
            egui::StrokeKind::Outside,
        );
    }
}

/// The most text an assistive tool may set into one field in a single `SetValue`, in UTF-8
/// bytes (#1755). Typed text has no cap of its own, but a `submit` has to fit one frame, so a
/// quarter of `MAX_FRAME_BYTES` is the most taken; a longer value is refused whole (the field
/// keeps what it had), not cut.
pub const MAX_SET_VALUE_BYTES: usize = hideout_contract::panel::MAX_FRAME_BYTES / 4;

/// Accessibility `SetValue` for a text field (#1755): UI Automation's `ValuePattern.SetValue`,
/// which voice input and other assistive tools use, arrives as an AccessKit action that egui's
/// `TextEdit` ignores. This makes the field offer the action and takes a request the way typed
/// text is taken: the field's own string is replaced and the caret goes to its end, so the draft,
/// what the draft enables (Send) and egui's undo history (fed from the text each frame) follow as
/// they do for keystrokes. Call it right after the `TextEdit` is added, with its response id and
/// before anything reads `text`. A value over [`MAX_SET_VALUE_BYTES`] is refused. A one-line
/// field takes line breaks as spaces. Gives whether `text` was set.
pub(crate) fn accept_set_value(
    ctx: &egui::Context,
    id: egui::Id,
    text: &mut impl egui::TextBuffer,
    multiline: bool,
) -> bool {
    ctx.accesskit_node_builder(id, |a| a.add_action(egui::accesskit::Action::SetValue));
    let mut value = None;
    ctx.input_mut(|i| {
        i.consume_accesskit_action_requests(id, |r| {
            if r.action == egui::accesskit::Action::SetValue {
                if let Some(egui::accesskit::ActionData::Value(v)) = &r.data {
                    value = Some(WipeString::from(&**v));
                }
                true
            } else {
                false
            }
        });
    });
    let Some(mut value) = value else {
        return false;
    };
    if value.len() > MAX_SET_VALUE_BYTES {
        log::warn!(
            "a text field was set {} bytes through accessibility; refused (over {})",
            value.len(),
            MAX_SET_VALUE_BYTES
        );
        return false;
    }
    if !multiline {
        value = value.replace(['\r', '\n'], " ").into();
    }
    text.replace_with(&value);
    if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
        let end = egui::text::CCursor::new(text.as_str().chars().count());
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(end)));
        state.store(ctx, id);
    }
    ctx.request_repaint();
    true
}

/// Gives the rows drawn next in `ui` (a list, a row of tabs, a switch) the plain 1 px look of
/// [`list_widgets`], so a selected or hovered row is not framed like a button (1799).
pub fn plain_rows(ui: &mut Ui) {
    let plain = list_widgets(ui.visuals());
    ui.visuals_mut().widgets = plain;
}

/// The width of the keyboard focus ring of a tab or a list row.
pub const RING_WIDTH: f32 = 2.0;

/// The keyboard focus ring of a tab or a list row (#1819): [`RING_WIDTH`] painted inside `r`,
/// over the quiet 1 px border of [`plain_rows`], so nothing moves. It is in the accent. On a row
/// whose selected fill is the accent itself it is in the colour of the words on it, set in by its
/// own width: at the very edge it would only look like a smaller row. `selection.stroke` is only
/// read: it is also the colour of selected text.
pub fn row_ring(ui: &Ui, r: &egui::Response, selected: bool) {
    if !r.has_focus() {
        return;
    }
    let v = ui.visuals();
    let accent = v.hyperlink_color;
    let (rect, color) = if selected && v.selection.bg_fill == accent {
        (r.rect.shrink(RING_WIDTH), v.selection.stroke.color)
    } else {
        (r.rect, accent)
    };
    ui.painter().rect_stroke(
        rect,
        v.widgets.active.corner_radius,
        Stroke::new(RING_WIDTH, color),
        egui::StrokeKind::Inside,
    );
}

/// `top` (premultiplied, maybe translucent) drawn over the opaque `fill`.
fn over(top: Color32, fill: Color32) -> Color32 {
    let k = 1.0 - f32::from(top.a()) / 255.0;
    let ch = |t: u8, f: u8| (f32::from(t) + f32::from(f) * k).round().min(255.0) as u8;
    Color32::from_rgb(
        ch(top.r(), fill.r()),
        ch(top.g(), fill.g()),
        ch(top.b(), fill.b()),
    )
}

/// Fill and text of a disabled button: the quiet weak text colour, pulled toward the normal text colour only as far
/// as needed to reach 4.5:1 against the fill (egui's own graying is below that).
pub fn disabled_button_colors(v: &egui::Visuals) -> (Color32, Color32) {
    let fill = v.widgets.inactive.weak_bg_fill.to_opaque();
    let (weak, strong) = (v.weak_text_color(), v.strong_text_color());
    for i in 0..=20 {
        let text = weak.lerp_to_gamma(strong, i as f32 / 20.0);
        if contrast(text, fill) >= 4.5 {
            return (fill, text);
        }
    }
    (fill, strong)
}

/// Widest a `choice` dropdown draws, and the most characters of the chosen name it shows.
const CHOICE_WIDTH: f32 = 240.0;
const CHOICE_CHARS: usize = 28;
/// A choice's list grows to this many options before it scrolls (egui's own cap shows five).
pub const CHOICE_ROWS: usize = 10;

/// The tallest a choice's list of `options` grows before it scrolls: every option up to
/// [`CHOICE_ROWS`], each a button row and the gap after it, and a little room for the frame.
pub fn choice_list_height(ui: &Ui, options: usize) -> f32 {
    let row = ui.text_style_height(&egui::TextStyle::Button)
        + 2.0 * ui.spacing().button_padding.y
        + ui.spacing().item_spacing.y;
    options.min(CHOICE_ROWS) as f32 * row + 8.0
}

/// The chosen name a `choice` draws and the width of its box: the whole name when it is longer
/// than [`CHOICE_CHARS`] but fits on the line (a long label such as "This PC, quick helper
/// (model)" is not cut at a narrow window); else the name cut with an ellipsis (its full name is
/// the tooltip), in the usual width. `room` is the line, or the cell inside a `grid`. The accessible name is the full value either way.
fn choice_shown(ui: &Ui, current: &str, room: f32) -> (String, f32) {
    let cut = ellipsize(current, CHOICE_CHARS);
    if cut == current {
        return (cut, CHOICE_WIDTH);
    }
    let spacing = ui.spacing();
    let whole = text_width(ui, current.into(), egui::TextStyle::Button)
        + spacing.icon_spacing
        + spacing.icon_width
        + 2.0 * spacing.button_padding.x;
    if whole <= room {
        (current.to_string(), whole.max(CHOICE_WIDTH))
    } else {
        (cut, CHOICE_WIDTH)
    }
}

/// `text` cut to `max` characters with a trailing ellipsis; unchanged when it fits.
pub fn ellipsize(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('\u{2026}');
    out
}

pub(crate) fn node_salt(key: &PanelKey, node: &str) -> egui::Id {
    egui::Id::new(("hideout.panel", &key.module, &key.panel, node))
}

struct Draw<'a> {
    key: &'a PanelKey,
    /// The panel is the module's `page`: the only place a `launch` button works.
    page: bool,
    view: &'a mut ViewState,
    facts: &'a HashMap<String, Value>,
    assets: &'a Assets,
    keys: &'a HashMap<(String, String), String>,
    out: &'a mut Vec<Interaction>,
    go: &'a mut Vec<Go>,
    rects: &'a mut HashMap<String, Rect>,
    texts: &'a mut Vec<String>,
    glance: &'a mut Option<Glance>,
    sub: &'a mut Option<String>,
    /// Press the first enabled button drawn (Space on a focused tile).
    press: bool,
    streams: &'a Streams,
    /// What is typed in `secret` fields; it never enters `view`.
    secrets: &'a mut SecretText,
    stream_acts: &'a mut Vec<StreamAct>,
    running: bool,
    now: std::time::Instant,
    /// Inside a `row` or a `grid`, however deep: what is drawn shares its line.
    beside: bool,
    /// Inside a `grid`: the widest one cell's words may run.
    cell: Option<f32>,
    /// The widths this panel's sliders in columns share.
    sliders: SliderColumns,
    /// A `pick` button the user pressed (v1.34), with its `pick_title`: the picker opens once
    /// the panel has drawn.
    pick: &'a mut Option<(String, Option<String>)>,
    /// A `new` button the user pressed (v1.40), with its `group`: the hub does what the list's
    /// New does once the panel has drawn.
    new_child: &'a mut Option<(String, Option<String>)>,
    /// The `activity` fields that took the focus or whose text changed this draw (v1.46): what
    /// happened, never the text.
    activity: &'a mut Vec<(String, ActivityKind)>,
    /// (v1.53) Set for one [`node`] that is a child of a tight column: the style's own gap, which
    /// the child's insides keep.
    own_gap: Option<f32>,
    /// (v1.54) The node being drawn asks with `focus_on_show` and has just appeared.
    fresh: bool,
}

impl Draw<'_> {
    fn stream(&mut self) -> StreamDraw<'_> {
        StreamDraw {
            key: self.key,
            streams: self.streams,
            acts: self.stream_acts,
            running: self.running,
            now: self.now,
        }
    }

    fn emit(&mut self, node: &str, kind: &str, value: Value, optimistic: bool) {
        self.out.push(Interaction {
            key: self.key.clone(),
            node: node.to_string(),
            kind: kind.to_string(),
            value,
            optimistic,
        });
    }

    /// The node's props with its binding and any optimistic value filled in.
    fn props(&self, n: &Node) -> Map<String, Value> {
        let mut p = n.props.clone();
        if let Some(v) = binding(n).and_then(|f| self.facts.get(f)) {
            p.insert("value".into(), v.clone());
        }
        if let Some(v) = self.view.optimistic.get(&n.id) {
            p.insert("value".into(), v.clone());
        }
        p
    }

    /// Gives the field of `node` the focus when **Esc** asked for it (`home`, v1.34).
    fn go_home(&mut self, node: &str, field: &egui::Response) {
        if self.view.go_home.as_deref() == Some(node) {
            field.request_focus();
            field.scroll_to_me(None);
            self.view.go_home = None;
        }
    }

    fn salt(&self, n: &Node) -> egui::Id {
        node_salt(self.key, &n.id)
    }

    /// A scroll area keyed by node id whose offset lives in the view state (§5.6).
    fn scrolled(
        &mut self,
        ui: &mut Ui,
        n: &Node,
        max_h: f32,
        body: impl FnOnce(&mut Ui, &mut Self),
    ) {
        let follow = follows_end(n);
        let area = egui::ScrollArea::vertical()
            .id_salt(self.salt(n))
            .max_height(max_h)
            .auto_shrink([false, true]);
        let view = &*self.view;
        let kept = view
            .scroll
            .get(&n.id)
            .filter(|_| view.restore && !(follow && view.at_end));
        let area = placed(area, kept, follow);
        let output = area.show(ui, |ui| body(ui, self));
        let view = &mut *self.view;
        keep_place(
            ui,
            &mut view.scroll,
            &mut view.at_end,
            &n.id,
            follow,
            &output,
        );
    }
}

fn s<'a>(p: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    p.get(k).and_then(Value::as_str)
}

fn f(p: &Map<String, Value>, k: &str) -> Option<f64> {
    p.get(k).and_then(Value::as_f64)
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "\u{2014}".into(),
        other => other.to_string(),
    }
}

/// A line the hub says about a page it made (v1.30): one node, role Status, heard politely
/// when its words change, named by exactly what is drawn.
fn cold_line(ui: &mut Ui, text: &str, color: Option<egui::Color32>) {
    let mut words = RichText::new(text);
    if let Some(c) = color {
        words = words.color(c);
    }
    let r = ui.label(words);
    ui.ctx().accesskit_node_builder(r.id, |a| {
        a.set_role(egui::accesskit::Role::Status);
        a.set_live(egui::accesskit::Live::Polite);
        a.set_label(text);
    });
}

/// What the hub says above a panel's tree: the state line (with `banner`), a cold page's note
/// and why the last press was refused.
fn draw_header(ui: &mut Ui, panel: &HostedPanel, banner: bool) {
    if let (PanelState::Cold { line }, true) = (&panel.state, banner) {
        // The hub's own page: its line in the text colour (nothing is wrong with the page), the
        // outcome of the last press under it.
        cold_line(ui, line, None);
    } else if let Some(b) = panel
        .state
        .banner(&panel.module_name)
        .filter(|_| banner && !matches!(panel.state, PanelState::Cold { .. }))
    {
        let label = ui.label(RichText::new(b).color(ui.visuals().warn_fg_color));
        // The state or error id lives in the tooltip, not in the line a person reads.
        if let Some(d) = panel.state.details() {
            label.on_hover_text(d);
        }
    }
    if let (Some(note), PanelState::Cold { .. }) = (&panel.cold_note, &panel.state) {
        cold_line(ui, note, None);
    }
    if let Some(n) = &panel.notice {
        let r = ui.label(RichText::new(n).color(ui.visuals().error_fg_color));
        // A refusal says why: polite, heard without taking the focus (#1534). The words are the
        // node's name: a live node with no name is not announced.
        ui.ctx().accesskit_node_builder(r.id, |a| {
            a.set_role(egui::accesskit::Role::Status);
            a.set_live(egui::accesskit::Live::Polite);
            a.set_label(n.as_str());
        });
    }
}

fn draw_panel(
    ui: &mut Ui,
    panel: &mut HostedPanel,
    d: &mut Draw,
    body: Body,
) -> Option<ChildButton> {
    if body.header {
        draw_header(ui, panel, body.banner);
    }
    // Broken and quarantined panels draw nothing more: drawing is what failed.
    if matches!(panel.state, PanelState::Broken | PanelState::Quarantined) {
        return None;
    }
    // A child page without its tree: the view state waits for it.
    if panel.child.as_ref().is_some_and(ChildPage::bare) {
        return child_words(ui, panel, d.rects);
    }
    let tree = &panel.tree;
    // One pane of a split page draws that part of the tree; the whole of it holds the ids.
    let shown = match body.part {
        Some(i) => hideout_contract::panel::page_split(tree)?.children.get(i)?,
        None => tree,
    };
    // A cold page's tree is the hub's: the node a button asked for waits for the app's.
    if !matches!(panel.state, PanelState::Cold { .. }) {
        // A split page took it before it chose the pane on screen.
        if body.part.is_none() {
            d.view.take_here(tree);
        }
        d.view.reveal_focus(tree);
    }
    // A node a running app's page doesn't have is not waited for: the page stays as it is.
    if panel.state == PanelState::Live {
        d.view.drop_missing_focus(tree);
    }
    let mut columns = SliderColumns::default();
    slider_columns(ui, shown, d, &mut columns);
    d.sliders = columns;
    // A cold page's buttons carry their own `disabled`: the page itself is enabled.
    let live = panel.state == PanelState::Live || matches!(panel.state, PanelState::Cold { .. });
    ui.add_enabled_ui(live, |ui| {
        if body.scroll {
            d.scrolled(ui, shown, f32::INFINITY, |ui, d| node(ui, shown, d));
        } else {
            node(ui, shown, d);
        }
    });
    // A split page takes both panes' places back before it forgets the rebuild or New.
    if body.part.is_none() {
        d.view.restore = false;
        d.view.compose = false;
    }
    None
}

fn node(ui: &mut Ui, n: &Node, d: &mut Draw) {
    let mut scope = egui::UiBuilder::new();
    if n.kind == "button" || crate::show_focus::asks(n) {
        // egui numbers widgets by their place: without this a button that takes another's place
        // takes its keyboard focus too, and a press under way. So would a control that takes the
        // place of words the hub focused (`focus_on_show`). The kind is part of it: a node
        // registered again as something else must not inherit the focus either.
        scope = scope.id_salt((&n.id, d.view.born(&n.id), n.kind.as_str()));
    }
    let own_gap = d.own_gap.take();
    // A sizing pass (a new grid) draws nothing to focus: the arrival waits for the next.
    d.fresh = !ui.is_sizing_pass() && d.view.show.take(&n.id);
    let r = ui
        .scope_builder(scope, |ui| {
            if let Some(gap) = own_gap {
                ui.spacing_mut().item_spacing.y = gap;
            }
            widget(ui, n, d)
        })
        .response;
    if d.view.focus.as_deref() == Some(n.id.as_str()) {
        r.scroll_to_me(Some(egui::Align::TOP));
        d.view.focus = None;
    }
    if d.view.cards.shows(&n.id) {
        r.scroll_to_me(Some(egui::Align::TOP));
    }
    d.rects.entry(n.id.clone()).or_insert(r.rect);
}

fn children(ui: &mut Ui, n: &Node, d: &mut Draw) {
    for (i, c) in n.children.iter().enumerate() {
        node(ui, c, d);
        gap_after(
            ui,
            c,
            i + 1 == n.children.len(),
            ui.spacing().item_spacing.y,
            d,
        );
    }
}

/// A `column`'s children. Between two blocks that each have buttons of their own (one run
/// after another) lies a line, so no block's buttons read as the next one's.
///
/// (v1.53) With `gap: "tight"` they stand half the style's gap apart.
fn column(ui: &mut Ui, n: &Node, d: &mut Draw) {
    let gap = ui.spacing().item_spacing.y;
    let tight = is_tight(n, d);
    if tight {
        ui.spacing_mut().item_spacing.y = gap / 2.0;
    }
    let mut block = false;
    for (i, c) in n.children.iter().enumerate() {
        let this = crate::card::has_buttons(c);
        if block && this {
            ui.separator();
        }
        block = this;
        d.own_gap = tight.then_some(gap);
        node(ui, c, d);
        gap_after(ui, c, i + 1 == n.children.len(), gap, d);
    }
}

/// Whether a node is a `column` with `gap: "tight"` (v1.53, §5.2).
fn is_tight(n: &Node, d: &Draw) -> bool {
    n.kind == "column" && d.props(n).get("gap").and_then(Value::as_str) == Some("tight")
}

/// (v1.53) How wide a tight column in `row` may be, so that its words wrap under its picture and
/// leave its neighbours their room: the picture's `width`; without one, that of the first such
/// column beside it, else an even share of the row. `None` for any other node.
fn tile_width(ui: &Ui, c: &Node, row: &Node, d: &Draw) -> Option<f32> {
    if !is_tight(c, d) || d.view.cards.is_pending(&c.id) {
        return None;
    }
    let picture = |c: &Node| {
        let images = c.children.iter().filter(|i| i.kind == "image");
        images.filter_map(|i| f(&d.props(i), "width")).next()
    };
    let beside = || {
        let tiles = row.children.iter().filter(|c| is_tight(c, d));
        tiles.filter_map(picture).next()
    };
    let of = row.children.len();
    let gaps = ui.spacing().item_spacing.x * of.saturating_sub(1) as f32;
    let share = (ui.max_rect().width() - gaps) / of.max(1) as f32;
    Some(picture(c).or_else(beside).map_or(share, |w| w as f32))
}

/// (v1.53) After a tight column that has a sibling below it, one more of the style's gaps, so
/// what belongs together stands closer than what does not. Only a vertical stack calls this.
fn gap_after(ui: &mut Ui, c: &Node, last: bool, gap: f32, d: &Draw) {
    if !last && is_tight(c, d) {
        ui.add_space(gap);
    }
}

/// What a continued line of mono text ends with.
const WRAPPED: &str = "\u{21a9}";

/// Unstreamed mono text, which wraps with a mark at the end of each line that goes on, so one
/// long command can't pass for several. Room for the mark is taken only from a text that wraps.
/// The mark is painted: the words read and copy as sent.
fn mono_text(ui: &mut Ui, text: RichText) {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let color = ui.visuals().weak_text_color();
    let mark = ui
        .painter()
        .layout_no_wrap(WRAPPED.to_string(), font, color);
    let right = ui.available_rect_before_wrap().right();
    let whole = egui::WidgetText::from(text.clone()).into_galley(
        ui,
        Some(egui::TextWrapMode::Wrap),
        ui.available_width(),
        egui::TextStyle::Monospace,
    );
    let wraps = continued(&whole).next().is_some();
    let room = if wraps { mark.size().x + 4.0 } else { 0.0 };
    let (at, galley, response) = ui
        .scope(|ui| {
            if wraps {
                ui.set_max_width((ui.available_width() - room).max(room));
            }
            let label = egui::Label::new(text).wrap();
            let (at, galley, response) = label.layout_in_ui(ui);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Label, ui.is_enabled(), galley.text())
            });
            (at, galley, response)
        })
        .inner;
    if !ui.is_rect_visible(response.rect) {
        return;
    }
    let ink = ui.visuals().text_color();
    if ui.style().interaction.selectable_labels {
        egui::text_selection::LabelSelectionState::label_text_selection(
            ui,
            &response,
            at,
            galley.clone(),
            ink,
            Stroke::NONE,
        );
    } else {
        ui.painter()
            .add(egui::epaint::TextShape::new(at, galley.clone(), ink));
    }
    for y in continued(&galley) {
        let place = egui::pos2(right - mark.size().x, at.y + y);
        ui.painter().galley(place, mark.clone(), color);
    }
}

/// The top of each row of `galley` whose line goes on in the next row.
fn continued(galley: &egui::Galley) -> impl Iterator<Item = f32> + '_ {
    let rows = &galley.rows;
    rows.iter()
        .enumerate()
        .filter(|(i, row)| !row.ends_with_newline && i + 1 < rows.len())
        .map(|(_, row)| row.pos.y)
}

/// A button's or a section title's words, wrapped to `room` so the control stays inside its pane.
/// A screen reader still hears them whole.
fn wrapped(ui: &Ui, words: impl Into<egui::WidgetText>, room: f32) -> egui::WidgetText {
    let wrap = Some(egui::TextWrapMode::Wrap);
    let font = egui::TextStyle::Button;
    words
        .into()
        .into_galley(ui, wrap, room.max(1.0), font)
        .into()
}

/// What a bound key's chip takes beside its button.
fn chip_room(ui: &Ui, key: Option<&str>) -> f32 {
    key.map_or(0.0, |key| {
        let words = RichText::new(key).small().monospace();
        // Its words, margins and outline, and the gap before it.
        text_width(ui, words.into(), egui::TextStyle::Small) + 12.0 + ui.spacing().item_spacing.x
    })
}

/// How far a `label` is drawn in from the leading edge (v1.43 `indent`, §5.2): 1 or 2 steps of
/// a toggle's box and the gap after it, so one step stands under the words of the toggle above.
/// Anything but a whole 1 or 2 is no indent, and the label is drawn as it always was.
pub fn indent_room(ui: &Ui, p: &Map<String, Value>) -> f32 {
    let steps = match p.get("indent").and_then(Value::as_u64) {
        Some(n @ (1 | 2)) => n as f32,
        _ => return 0.0,
    };
    steps * (ui.spacing().icon_width + ui.spacing().icon_spacing)
}

/// How wide `words` are on one line.
fn text_width(ui: &Ui, words: egui::WidgetText, font: egui::TextStyle) -> f32 {
    let one_line = Some(egui::TextWrapMode::Extend);
    words
        .into_galley(ui, one_line, f32::INFINITY, font)
        .size()
        .x
}

/// How wide a `choice` is on one line: its words, if it has any, then the box showing `shown`.
fn choice_room(ui: &Ui, label: &str, shown: &str) -> f32 {
    let spacing = ui.spacing();
    let chosen = text_width(ui, shown.into(), egui::TextStyle::Button)
        + spacing.icon_spacing
        + spacing.icon_width
        + 2.0 * spacing.button_padding.x;
    let words = if label.is_empty() {
        0.0
    } else {
        text_width(ui, label.into(), egui::TextStyle::Body) + spacing.item_spacing.x
    };
    words + chosen.max(CHOICE_WIDTH)
}

/// Before words in a `row` (a button, a choice, a section title, a label, a value or a text): starts
/// a new line when they don't fit on what is left of this one, so they aren't squeezed into a sliver.
/// A long text before them can leave next to nothing, and words drawn there widen the whole column.
fn line_for(ui: &mut Ui, n: &Node, d: &Draw) {
    let left = ui.available_size_before_wrap().x;
    if d.cell.is_some() || left >= ui.max_rect().width() - 0.5 {
        return;
    }
    let p = d.props(n);
    if words_room(ui, n, &p, d).is_some_and(|width| width > left) {
        ui.end_row();
    }
}

/// How wide a node's words are on one line with what stands around them; `None` for a node that
/// isn't measured.
fn words_room(ui: &Ui, n: &Node, p: &Map<String, Value>, d: &Draw) -> Option<f32> {
    let pad = ui.spacing().button_padding.x;
    let (button, body) = (egui::TextStyle::Button, egui::TextStyle::Body);
    let shown = |k: &str| text_of(p.get(k).unwrap_or(&Value::Null));
    Some(match n.kind.as_str() {
        "button" => {
            let key =
                s(p, "action").and_then(|a| d.keys.get(&(d.key.module.clone(), a.to_string())));
            let words = s(p, "label").unwrap_or_default();
            text_width(ui, words.into(), button)
                + 2.0 * pad
                + chip_room(ui, key.map(|k| k.as_str()))
        }
        "choice" => {
            let current = s(p, "value").unwrap_or_default();
            let label = s(p, "label").unwrap_or_default();
            choice_room(
                ui,
                label,
                &choice_shown(ui, current, d.cell.unwrap_or_else(|| ui.available_width())).0,
            )
        }
        "section" => {
            let words = s(p, "title").or(s(p, "label")).unwrap_or_default();
            text_width(ui, words.into(), button) + ui.spacing().indent + pad
        }
        "label" => {
            let words = text_of(p.get("value").or(p.get("text")).unwrap_or(&Value::Null));
            text_width(ui, words.into(), body) + indent_room(ui, p)
        }
        // A streamed text is a box of its own, not words.
        "text" if n.stream_name().is_none() => {
            let mut words = RichText::new(s(p, "text").unwrap_or_default());
            if p.get("mono").and_then(Value::as_bool) == Some(true) {
                words = words.monospace();
            }
            text_width(ui, words.into(), body)
        }
        "value" => {
            let mut words = RichText::new(shown("value"));
            if p.get("live").and_then(Value::as_bool) != Some(true) {
                words = words.strong().size(18.0);
            }
            let label = s(p, "label").filter(|l| !l.is_empty()).map_or(0.0, |l| {
                text_width(ui, l.into(), body.clone()) + ui.spacing().item_spacing.x
            });
            label + text_width(ui, words.into(), body)
        }
        _ => return None,
    })
}

fn widget(ui: &mut Ui, n: &Node, d: &mut Draw) {
    let p = d.props(n);
    let label = s(&p, "label").unwrap_or_default().to_string();
    match n.kind.as_str() {
        "column" if d.view.cards.is_pending(&n.id) => {
            // A card that asks has an edge of its own.
            egui::Frame::group(ui.style())
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_min_width(ui.available_width());
                        column(ui, n, d);
                    });
                });
        }
        "column" => {
            ui.vertical(|ui| column(ui, n, d));
        }
        "row" => {
            let outer = std::mem::replace(&mut d.beside, true);
            ui.horizontal_wrapped(|ui| {
                for c in &n.children {
                    line_for(ui, c, d);
                    match tile_width(ui, c, n, d) {
                        Some(width) => {
                            let room = width.min(ui.available_size_before_wrap().x);
                            ui.vertical(|ui| {
                                ui.set_max_width(room);
                                node(ui, c, d);
                            });
                        }
                        None => node(ui, c, d),
                    }
                }
            });
            d.beside = outer;
        }
        "grid" => {
            let cols = f(&p, "columns").unwrap_or(2.0).clamp(1.0, 64.0) as usize;
            let outer = std::mem::replace(&mut d.beside, true);
            let gaps = ui.spacing().item_spacing.x * (cols - 1) as f32;
            let cell = (ui.available_width() - gaps) / cols as f32;
            let outer_cell = d.cell.replace(d.cell.map_or(cell, |c| c / cols as f32));
            egui::Grid::new(d.salt(n)).show(ui, |ui| {
                for (i, c) in n.children.iter().enumerate() {
                    node(ui, c, d);
                    if (i + 1) % cols == 0 {
                        ui.end_row();
                    }
                }
            });
            d.beside = outer;
            d.cell = outer_cell;
        }
        "section" => {
            let title = s(&p, "title").unwrap_or(&label).to_string();
            let default = p.get("open").and_then(Value::as_bool).unwrap_or(true);
            if d.view.focus.as_deref() == Some(n.id.as_str()) {
                d.view.open.insert(n.id.clone(), true);
            }
            let open = *d.view.open.get(&n.id).unwrap_or(&default);
            // The header never wraps words of its own accord, so it is given them wrapped.
            let around = ui.spacing().indent + ui.spacing().button_padding.x;
            let title = wrapped(
                ui,
                title,
                d.cell.unwrap_or_else(|| ui.available_width()) - around,
            );
            let r = egui::CollapsingHeader::new(title)
                .id_salt(d.salt(n))
                .open(Some(open))
                .show(ui, |ui| children(ui, n, d));
            if r.header_response.clicked() {
                d.view.open.insert(n.id.clone(), !open);
            }
        }
        "tabs" => tabs(ui, n, d),
        // Anywhere but a page's own layout ([`crate::split`]) the panes stack.
        "split" => {
            ui.vertical(|ui| children(ui, n, d));
        }
        "diff" => crate::diff::draw(ui, &p),
        "label" => {
            let text = text_of(p.get("value").or(p.get("text")).unwrap_or(&Value::Null));
            d.texts.push(text.clone());
            if d.sub.is_none() {
                *d.sub = Some(text.clone());
            }
            let words = toned(ui, &p, RichText::new(text));
            let room = indent_room(ui, &p);
            if room > 0.0 {
                // (v1.43) Spacing only, on the leading side: the text wraps inside what is left
                // and the node, its name and its place in the keyboard order are the label's own.
                let mut margin = egui::Margin::ZERO;
                if ui.layout().prefer_right_to_left() {
                    margin.right = room.round() as i8;
                } else {
                    margin.left = room.round() as i8;
                }
                egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                    ui.label(words);
                });
            } else {
                ui.label(words);
            }
        }
        "value" => {
            // `live`: a status line, polite, announced when its words change (#1142).
            let live = p.get("live").and_then(Value::as_bool).unwrap_or(false);
            // A status line is one line of text: its row takes no control's height, so its
            // words stand level with the label.
            if live {
                ui.spacing_mut().interact_size.y = 0.0;
            }
            ui.horizontal_wrapped(|ui| {
                if !label.is_empty() {
                    ui.label(RichText::new(&label).weak());
                }
                let value = text_of(p.get("value").unwrap_or(&Value::Null));
                d.texts.push(value.clone());
                if d.glance.is_none() {
                    *d.glance = Some(Glance {
                        text: value.clone(),
                        tone: s(&p, "tone").map(String::from),
                    });
                }
                // A reading is drawn large; a status line is a sentence, at the text's size.
                let text = if live {
                    RichText::new(value)
                } else {
                    RichText::new(value).strong().size(18.0)
                };
                // The state line of an idle app is not a disabled one: `off` reads as text.
                let text = if s(&p, "tone") == Some("off") {
                    text
                } else {
                    toned(ui, &p, text)
                };
                // Words stay whole: only one wider than a whole line (an app's name, untrusted) is
                // broken, so none runs off the page.
                let text = {
                    use egui::text::LayoutJob;
                    let mut job = LayoutJob::default();
                    text.append_to(
                        &mut job,
                        ui.style(),
                        egui::FontSelection::Default,
                        egui::Align::LEFT,
                    );
                    job
                };
                // A named value is reachable by a screen reader (focusable, not clickable);
                // an unnamed one stays plain text.
                let r = if s(&p, "name").is_some() || live {
                    ui.add(
                        egui::Label::new(text)
                            .wrap_mode(egui::TextWrapMode::Wrap)
                            .sense(egui::Sense::focusable_noninteractive()),
                    )
                } else {
                    ui.add(egui::Label::new(text).wrap_mode(egui::TextWrapMode::Wrap))
                };
                // A declared accessible name beats the visible words ("Graphics card
                // temperature, 64 degrees Celsius" for "64 °C").
                if let Some(name) = s(&p, "name") {
                    let (enabled, name) = (ui.is_enabled(), name.to_string());
                    r.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Label, enabled, &name)
                    });
                }
                if live {
                    let words = s(&p, "name")
                        .map(String::from)
                        .unwrap_or_else(|| text_of(p.get("value").unwrap_or(&Value::Null)));
                    if d.view.refocus.as_deref() == Some(n.id.as_str()) {
                        r.request_focus();
                        d.view.show.placed = Some(r.id);
                        d.view.refocus = None;
                    }
                    // After `focus_after`: a `focus_on_show` of the same draw wins.
                    if d.fresh {
                        crate::show_focus::arrive(d.view, ui, &r, &n.id, &words, d.page);
                    }
                    let polite = crate::show_focus::status_is_live(d.view, &n.id, &words);
                    ui.ctx().accesskit_node_builder(r.id, |a| {
                        a.set_role(egui::accesskit::Role::Status);
                        if polite {
                            a.set_live(egui::accesskit::Live::Polite);
                        }
                        // The name is what Windows announces (#1534).
                        a.set_label(words.as_str());
                        a.set_value(words);
                    });
                }
                // After the moves above, so the ring shows in the frame the focus arrives.
                words_ring(ui, &r);
            });
        }
        "button" => {
            let action = s(&p, "action").map(String::from);
            let opens = s(&p, "opens").map(String::from);
            let launch = s(&p, "launch").map(String::from);
            let pick = s(&p, "pick") == Some("folder");
            // (v1.40) New for the app's list, from a button on its page.
            let new = d.page && p.get("new").and_then(Value::as_bool) == Some(true);
            // `disabled` (#1117): drawn greyed, never clicked, never sends. The module says why beside it.
            let off = p.get("disabled").and_then(Value::as_bool).unwrap_or(false);
            ui.horizontal(|ui| {
                let keys = d.keys;
                let bound = action
                    .as_ref()
                    .and_then(|a| keys.get(&(d.key.module.clone(), a.clone())));
                let room = d.cell.unwrap_or_else(|| ui.available_width())
                    - 2.0 * ui.spacing().button_padding.x
                    - chip_room(ui, bound.map(|k| k.as_str()));
                let button = if off {
                    // Drawn quiet but readable (4.5:1), hover-only so it never clicks.
                    let (fill, text) = disabled_button_colors(ui.visuals());
                    let b = egui::Button::new(wrapped(ui, RichText::new(&label).color(text), room))
                        .fill(fill)
                        .sense(egui::Sense::hover());
                    ui.add(b)
                } else {
                    ui.add(egui::Button::new(wrapped(ui, &label, room)))
                };
                if let Some(l) = &launch {
                    if n.id.starts_with("cold-launch-") {
                        // The hub-made page: remember the focus for the hand-over (v1.30).
                        if button.has_focus() {
                            d.view.cold_focus = Some(l.clone());
                        } else if d.view.cold_focus.as_deref() == Some(l.as_str()) {
                            d.view.cold_focus = None;
                        }
                    } else if d.view.handover.as_deref() == Some(l.as_str()) && !off {
                        button.request_focus();
                        d.view.handover = None;
                        d.view.handover_frame = 0;
                    }
                }
                // A screen reader hears the key with the name: "Unmute, F13".
                if let Some(k) = bound {
                    let (enabled, name) = (ui.is_enabled() && !off, format!("{label}, {k}"));
                    button.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &name)
                    });
                }
                if off && bound.is_none() {
                    let name = label.clone();
                    button.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, false, &name)
                    });
                }
                // A declared accessible name beats the visible words ("Reconnect Bandit HUD"),
                // except on a `launch` button, which is announced as drawn: what it starts is
                // what the person reads.
                if let (Some(name), true) = (
                    s(&p, "name"),
                    bound.is_none() && !off && launch.is_none() && !new,
                ) {
                    let (enabled, name) = (ui.is_enabled(), name.to_string());
                    button.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &name)
                    });
                }
                let pressed = d.press && !off && ui.is_enabled();
                d.press = false;
                let clicked = button.clicked() || pressed;
                // The bound key as a chip beside the button (v1.4).
                if let Some(k) = bound {
                    key_chip(ui, k);
                }
                if !clicked {
                    return;
                }
                let module = d.key.module.clone();
                // Only a keyboard press moves the focus (a mouse click leaves it).
                let refocus = s(&p, "focus_after").filter(|_| button.has_focus() || pressed);
                if refocus.is_some() {
                    d.view.show.pressed = Some(button.id);
                }
                if let Some(launch) = launch {
                    // Only the user's own click or key on the button itself, on the app's page,
                    // while it is enabled: never a press made for them (`pressed`), and no
                    // `click` event.
                    if !(d.page && button.clicked() && !off && ui.is_enabled()) {
                        return;
                    }
                    if let Some(to) = refocus {
                        d.view.refocus = Some(to.to_string());
                        d.view.refocus_frame = ui.ctx().cumulative_frame_nr();
                    }
                    d.go.push(Go::Launch {
                        module,
                        launch,
                        panel: d.key.panel.clone(),
                        node: n.id.clone(),
                    });
                    return;
                }
                if new {
                    // As with `launch`: only the user's own press on the app's page, and there is
                    // no `click` event. The hub does what the list's New does.
                    if button.clicked() && !off && ui.is_enabled() {
                        *d.new_child = Some((n.id.clone(), s(&p, "group").map(String::from)));
                    }
                    return;
                }
                if pick {
                    // As with `launch`: only the user's own press on the app's page opens the
                    // picker, and there is no `click` event.
                    if d.page && button.clicked() && !off && ui.is_enabled() {
                        if let Some(to) = refocus {
                            d.view.refocus = Some(to.to_string());
                            d.view.refocus_frame = ui.ctx().cumulative_frame_nr();
                        }
                        let title = s(&p, "pick_title").map(String::from);
                        *d.pick = Some((n.id.clone(), title));
                    }
                    return;
                }
                match (action, opens) {
                    (Some(action), _) => d.go.push(Go::Action { module, action }),
                    // (v1.56) The app's own child page, as a picture's `opens` does (v1.49): only
                    // on a page (the hub refuses it elsewhere), and no `click` event is sent.
                    (None, Some(target)) if child_opens(&target).is_some() => {
                        if let (true, Some(child)) = (d.page, child_opens(&target)) {
                            d.go.push(Go::Child {
                                module,
                                panel: d.key.panel.clone(),
                                child: child.to_string(),
                            });
                        }
                    }
                    (None, Some(target)) => match target.strip_prefix("here#") {
                        // The panel's own node (v1.35): the hub shows it; nothing is sent.
                        Some(node) => {
                            d.view.here = Some(node.to_string());
                            ui.ctx().request_repaint();
                        }
                        None => d.go.push(Go::Open { module, target }),
                    },
                    (None, None) => {
                        if let Some(to) = refocus {
                            d.view.refocus = Some(to.to_string());
                            d.view.refocus_frame = ui.ctx().cumulative_frame_nr();
                        }
                        d.emit(&n.id, "click", Value::Null, false)
                    }
                }
            });
        }
        "toggle" => {
            let mut on = p.get("value").and_then(Value::as_bool).unwrap_or(false);
            let r = toggle_box(ui, |ui| ui.checkbox(&mut on, &label));
            if let Some(name) = s(&p, "name") {
                let (enabled, name) = (ui.is_enabled(), name.to_string());
                r.widget_info(|| {
                    egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, on, &name)
                });
            }
            if r.changed() {
                d.emit(&n.id, "change", Value::Bool(on), true);
            }
        }
        "slider" => slider(ui, n, &p, &label, d),
        "choice" => {
            let options: Vec<String> = p
                .get("options")
                .and_then(Value::as_array)
                .map(|a| a.iter().map(text_of).collect())
                .unwrap_or_default();
            let current = s(&p, "value").unwrap_or_default().to_string();
            // (v1.45) `repick`: a pick of the option already shown is sent too.
            let repick = p.get("repick").and_then(Value::as_bool) == Some(true);
            // Capped width; a long name is cut with an ellipsis and the full name is the tooltip.
            let (shown, box_width) =
                choice_shown(ui, &current, d.cell.unwrap_or_else(|| ui.available_width()));
            // The declared label is drawn left of the box, or above it where the two don't fit
            // beside each other, and is its accessible name with the current value:
            // "Chat profile, daily" (#1216). A box past the edge would widen the whole column.
            let above = !label.is_empty()
                && d.cell.is_none()
                && choice_room(ui, &label, &shown) > ui.available_width();
            let draw = |ui: &mut Ui| {
                if !label.is_empty() {
                    ui.label(&label);
                }
                let combo = egui::ComboBox::from_id_salt(d.salt(n))
                    .width(box_width)
                    .height(choice_list_height(ui, options.len()))
                    .selected_text(&shown);
                let r = choice_box(ui, |ui, plain| {
                    combo.show_ui(ui, |ui| {
                        ui.visuals_mut().widgets = plain.clone();
                        for o in &options {
                            let selected = o == &current;
                            let r = ui.selectable_label(selected, o);
                            row_ring(ui, &r, selected);
                            if r.clicked() && (repick || !selected) {
                                d.emit(&n.id, "change", Value::String(o.clone()), true);
                            }
                        }
                    })
                });
                let r = if shown != current {
                    egui::InnerResponse::new(r.inner, r.response.on_hover_text(&current))
                } else {
                    r
                };
                let name = if label.is_empty() {
                    current.clone()
                } else {
                    format!("{label}, {current}")
                };
                let enabled = ui.is_enabled();
                r.response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, enabled, &name)
                });
            };
            if above {
                ui.vertical(draw);
            } else {
                ui.horizontal(draw);
            }
        }
        "color" => color(ui, n, &p, &label, d),
        "text_input" if is_secret(n) => secret_input(ui, n, &p, &label, d),
        "text_input" => text_input(ui, n, &p, &label, d),
        "list" => {
            let items: Vec<String> = p
                .get("items")
                .and_then(Value::as_array)
                .map(|a| a.iter().map(text_of).collect())
                .unwrap_or_default();
            let selected = f(&p, "value").map(|v| v as usize);
            d.scrolled(ui, n, 240.0, |ui, d| {
                plain_rows(ui);
                for (i, it) in items.iter().enumerate() {
                    let r = ui.selectable_label(selected == Some(i), it);
                    row_ring(ui, &r, selected == Some(i));
                    if r.clicked() {
                        d.emit(&n.id, "select", Value::from(i), true);
                    }
                }
            });
        }
        "table" => {
            let cols: Vec<String> = p
                .get("columns")
                .and_then(Value::as_array)
                .map(|a| a.iter().map(text_of).collect())
                .unwrap_or_default();
            let rows = p
                .get("rows")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let salt = d.salt(n);
            d.scrolled(ui, n, 320.0, |ui, _| {
                egui::Grid::new(salt).striped(true).show(ui, |ui| {
                    for c in &cols {
                        ui.label(RichText::new(c).strong());
                    }
                    ui.end_row();
                    for row in &rows {
                        for cell in row.as_array().into_iter().flatten() {
                            ui.label(text_of(cell));
                        }
                        ui.end_row();
                    }
                });
            });
        }
        "meter" => {
            let max = f(&p, "max").unwrap_or(1.0).max(f64::EPSILON);
            // No value (absent or null) is no reading: the bar keeps its place and is not drawn,
            // so a missing reading never looks like 0.
            let value = f(&p, "value");
            let v = (value.unwrap_or(0.0) / max).clamp(0.0, 1.0) as f32;
            let mut bar = egui::ProgressBar::new(v);
            if !label.is_empty() {
                // The meter's name is its words ("VRAM 9.8 of 12.0 GiB"), never a bare percent:
                // a tile's accessible name carries it (UX plan #1117).
                d.texts.push(label.clone());
                bar = bar.text(&label);
            }
            if value.is_none() && !label.is_empty() {
                // No reading, but words: they stay, as plain text in the bar's place and at its
                // height. No bar, no percent and no progress role.
                let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
                ui.allocate_ui_with_layout(
                    size,
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| ui.label(&label),
                );
                return;
            }
            let r = if value.is_some() && !label.is_empty() {
                meter_with_text(ui, bar, v, &label)
            } else {
                ui.add_visible(value.is_some(), bar)
            };
            // With no words to draw, `name` is the meter's screen-reader-only name: the value
            // beside it already says the number. An undrawn bar has no name either.
            if let (true, true, Some(name)) = (value.is_some(), label.is_empty(), s(&p, "name")) {
                let (enabled, name) = (ui.is_enabled(), name.to_string());
                r.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::ProgressIndicator, enabled, &name)
                });
            }
        }
        "image" | "gallery" => {
            if n.stream_name().is_some() {
                stream_view::image(ui, n, &p, &mut d.stream());
            } else if n.kind == "image" {
                // (v1.49) Only on a page, and only a well-formed `child:<id>`: the picture then
                // opens that page and not its larger view. Drawn, named and focused as before.
                let child = d
                    .page
                    .then(|| s(&p, "opens"))
                    .flatten()
                    .and_then(hideout_contract::panel::child_opens)
                    .map(String::from);
                if asset_view::image(ui, n, &p, d.assets, child.is_some()) {
                    if let Some(child) = child {
                        d.go.push(Go::Child {
                            module: d.key.module.clone(),
                            panel: d.key.panel.clone(),
                            child,
                        });
                    }
                }
            } else {
                asset_view::gallery(ui, n, &p, d.assets);
            }
        }
        "log" => {
            let lines: Vec<String> = p
                .get("lines")
                .and_then(Value::as_array)
                .map(|a| a.iter().map(text_of).collect())
                .unwrap_or_default();
            d.scrolled(ui, n, 240.0, |ui, _| {
                for l in &lines {
                    ui.label(RichText::new(l).monospace());
                }
            });
        }
        "markdown" | "text" if n.stream_name().is_some() => {
            stream_view::text(ui, n, &p, &mut d.stream());
        }
        "markdown" => {
            let text = s(&p, "text").unwrap_or_default();
            match crate::show_focus::heading(text).filter(|_| crate::show_focus::asks(n)) {
                Some((words, level)) => {
                    let name = s(&p, "name").unwrap_or(words);
                    let line = (words, level, name);
                    crate::show_focus::heading_ui(d.view, ui, &n.id, line, d.fresh, d.page);
                }
                None => markdown(ui, text),
            }
        }
        "text" => {
            let text = RichText::new(s(&p, "text").unwrap_or_default());
            if p.get("mono").and_then(Value::as_bool) != Some(true) {
                ui.label(text);
            } else if d.beside {
                ui.label(text.monospace());
            } else {
                mono_text(ui, text.monospace());
            }
        }
        "canvas" => canvas(ui, n, &p, d),
        #[cfg(test)]
        "test.panic" => panic!("test panic in a panel"),
        _ => {
            ui.label(RichText::new("Needs a newer Hideout").color(ui.visuals().warn_fg_color));
        }
    }
}

/// What stands in a slider's place when there is no reading (v1.31).
const NOT_REPORTED: &str = "not reported yet";

/// How many `step`s Page Up and Page Down move a focused slider.
const PAGE_STEPS: f64 = 5.0;

/// The widest words and the widest value among a panel's sliders that have a column to
/// themselves: sharing them lines the rails up.
#[derive(Clone, Copy, Debug, Default)]
struct SliderColumns {
    words: f32,
    value: f32,
}

/// The most of a line a slider's words take; longer ones wrap.
const WORDS_SHARE: f32 = 0.4;

/// Adds the widths of the sliders under `n`; those in a `row` or `grid` keep their own.
fn slider_columns(ui: &Ui, n: &Node, d: &Draw, into: &mut SliderColumns) {
    match n.kind.as_str() {
        "row" | "grid" => return,
        "slider" => {
            let p = d.props(n);
            if let Some(reported) = f(&p, "value") {
                let words = words_width(ui, s(&p, "label").unwrap_or_default());
                into.words = into.words.max(words);
                into.value = into.value.max(value_width(ui, &p, reported));
            }
        }
        _ => {}
    }
    for c in &n.children {
        slider_columns(ui, c, d, into);
    }
}

/// How wide `text` is on one line, with a point to spare against rounding; 0 for none.
fn words_width(ui: &Ui, text: &str) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let colour = ui.visuals().text_color();
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, colour);
    galley.size().x.ceil() + 1.0
}

/// A slider's ends and step.
fn range(p: &Map<String, Value>) -> (f64, f64, Option<f64>) {
    let lo = f(p, "min").unwrap_or(0.0);
    let hi = f(p, "max").unwrap_or(1.0).max(lo);
    (lo, hi, f(p, "step").filter(|s| *s > 0.0))
}

/// The room the widest value a slider can show takes. A drag doesn't change it.
fn value_width(ui: &Ui, p: &Map<String, Value>, reported: f64) -> f32 {
    let (lo, hi, step) = range(p);
    let mut widest = vec![lo, hi, reported];
    // Off whole steps a drag shows up to three decimals, wider than the ends.
    if step.is_none_or(|s| s.fract() != 0.0) || lo.fract() != 0.0 {
        widest.extend([lo, hi].map(|v| v.trunc() + 0.888_f64.copysign(v)));
    }
    widest
        .iter()
        .map(|&v| words_width(ui, &value_text(v, s(p, "suffix"))))
        .fold(0.0, f32::max)
}

/// A `slider` (§5.2): its words, the rail, then the value. With no value (absent, `null` or not a number) it draws its words and
/// [`NOT_REPORTED`] where the slider would be: no handle, no event, never the minimum. With
/// `commit: "release"` a drag or press sends once, when the button comes up; a key step or an
/// assistive step sends at once. The value is drawn as plain text: egui's number box keeps a
/// text of its own and applies it when it loses the focus, which sends values nobody chose.
fn slider(ui: &mut Ui, n: &Node, p: &Map<String, Value>, label: &str, d: &mut Draw) {
    let name = s(p, "name");
    let Some(reported) = f(p, "value") else {
        d.view.held.remove(&n.id);
        let line = if label.is_empty() {
            let mut line = NOT_REPORTED.to_string();
            line[..1].make_ascii_uppercase();
            line
        } else {
            format!("{label}: {NOT_REPORTED}")
        };
        d.texts.push(line.clone());
        // At the slider's height, so the page doesn't move when the reading arrives.
        let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(
            size,
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let colour = off_color(ui.visuals());
                ui.label(RichText::new(line).color(colour))
            },
        );
        return;
    };
    let (lo, hi, step) = range(p);
    let release = s(p, "commit") == Some("release");
    let now = ui.ctx().cumulative_frame_nr();
    // A hold that stopped being drawn (the page went away mid-drag) is not sent later.
    if d.view
        .held
        .get(&n.id)
        .is_some_and(|(_, seen)| now > seen.saturating_add(2))
    {
        d.view.held.remove(&n.id);
    }
    let held = d.view.held.get(&n.id).map(|(v, _)| *v);
    let mut v = held.unwrap_or(reported);
    // In a column the words and the value have the same room on every slider of the panel and
    // the rail takes the rest. With a `row` or `grid` anywhere around it, it keeps its own
    // width: a column there would otherwise push its neighbours off the page.
    let column = (!d.beside && !ui.layout().is_horizontal()).then(|| {
        let most = (ui.available_width() * WORDS_SHARE).floor();
        let words = d.sliders.words.max(words_width(ui, label)).min(most);
        let value = d.sliders.value.max(value_width(ui, p, reported));
        (words, rail_width(ui, words, value))
    });
    let r = ui
        .horizontal(|ui| {
            match column {
                Some((words, rail)) => {
                    ui.spacing_mut().slider_width = rail;
                    if words > 0.0 {
                        let size = egui::vec2(words, ui.spacing().interact_size.y);
                        let layout = egui::Layout::left_to_right(egui::Align::Center);
                        ui.allocate_ui_with_layout(size, layout, |ui| {
                            ui.set_width(words);
                            ui.add(egui::Label::new(label).wrap());
                        });
                    }
                }
                None if !label.is_empty() => {
                    ui.label(label);
                }
                None => {}
            }
            // `Edits`: a reported value off the step or outside the range is shown as it is,
            // and only the user's own change is a change.
            let mut widget = egui::Slider::new(&mut v, lo..=hi)
                .clamping(egui::SliderClamping::Edits)
                .show_value(false);
            if let Some(step) = step {
                widget = widget.step_by(step);
            }
            let r = ui.add(widget);
            // A page key's step (below) is drawn at the next frame.
            ui.label(value_text(v, s(p, "suffix")));
            r
        })
        .inner;
    let mut changed = r.changed();
    // Page Up and Page Down: five steps.
    if let (Some(step), true) = (step, r.has_focus()) {
        let pages = ui.input_mut(|i| {
            let none = egui::Modifiers::NONE;
            i.count_and_consume_key(none, egui::Key::PageUp) as f64
                - i.count_and_consume_key(none, egui::Key::PageDown) as f64
        });
        let to = (v + pages * PAGE_STEPS * step).clamp(lo, hi);
        if pages != 0.0 && to != v {
            v = to;
            changed = true;
        }
    }
    // The rail carries the name (`name`, otherwise the words) and the value as it is drawn.
    let name = name.unwrap_or(label);
    if !name.is_empty() {
        let (enabled, name) = (ui.is_enabled(), name.to_string());
        r.widget_info(|| egui::WidgetInfo::slider(enabled, v, &name));
    }
    let said = value_text(v, s(p, "suffix"));
    ui.ctx().accesskit_node_builder(r.id, |n| n.set_value(said));
    if release && r.is_pointer_button_down_on() {
        if changed || held.is_some() {
            d.view.held.insert(n.id.clone(), (v, now));
        }
        return;
    }
    if d.view.held.remove(&n.id).is_some() || changed {
        let value = serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number);
        d.emit(&n.id, "change", value, true);
    }
}

/// What is left of the line for a slider's rail beside its `words` and its `value`; never
/// narrower than a rail is anyway.
fn rail_width(ui: &Ui, words: f32, value: f32) -> f32 {
    let gap = ui.spacing().item_spacing.x;
    let words = if words > 0.0 { words + gap } else { 0.0 };
    (ui.available_width() - words - gap - value - 1.0)
        .floor()
        .max(ui.spacing().slider_width)
}

/// A slider's value as drawn: up to three decimals, then the unit.
fn value_text(v: f64, suffix: Option<&str>) -> String {
    let number = egui::emath::format_with_decimals_in_range(v, 0..=3);
    format!("{number}{}", suffix.unwrap_or_default())
}

/// A named swatch of a `color` node: `{name, value}`.
fn swatches(p: &Map<String, Value>) -> Vec<(&str, &str, Color32)> {
    p.get("swatches")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let name = s.get("name")?.as_str()?;
            let value = s.get("value")?.as_str()?;
            Some((name, value, Color32::from_hex(value).ok()?))
        })
        .collect()
}

/// A `color` (§5.2): its words, its named swatches (a press sends that value) and, unless
/// `picker` is false, the picker button. The swatch of the current value wears a ring and says
/// "selected"; with no value, none does.
fn color(ui: &mut Ui, n: &Node, p: &Map<String, Value>, label: &str, d: &mut Draw) {
    let current = s(p, "value").and_then(|v| Color32::from_hex(v).ok());
    let picker = p.get("picker").and_then(Value::as_bool).unwrap_or(true);
    let name = s(p, "name").unwrap_or(label);
    ui.horizontal_wrapped(|ui| {
        if !label.is_empty() {
            d.texts.push(label.to_string());
            ui.label(label);
        }
        for (i, (swatch, value, fill)) in swatches(p).into_iter().enumerate() {
            let selected = current == Some(fill);
            let side = ui.spacing().interact_size.y.max(24.0);
            let (rect, r) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
            let v = ui.visuals();
            let inner = rect.shrink(4.0);
            ui.painter().rect_filled(inner, 3.0, fill);
            // An edge in the text colour, so a swatch near the page's own fill still shows.
            ui.painter().rect_stroke(
                inner,
                3.0,
                Stroke::new(1.0_f32, v.weak_text_color()),
                egui::StrokeKind::Inside,
            );
            if selected {
                ui.painter().rect_stroke(
                    rect.shrink(1.0),
                    5.0,
                    Stroke::new(2.0_f32, v.strong_text_color()),
                    egui::StrokeKind::Inside,
                );
            }
            // The accent (the selection fill), like the hub's other focus marks: 2 px for the
            // keyboard, 1 px under the pointer. Outside the selected ring, so both show.
            if r.has_focus() || r.hovered() {
                let width = if r.has_focus() { 2.0_f32 } else { 1.0 };
                ui.painter().rect_stroke(
                    rect.expand(1.0),
                    6.0,
                    Stroke::new(width, v.selection.bg_fill),
                    egui::StrokeKind::Outside,
                );
            }
            let said = if selected {
                format!("{swatch}, selected")
            } else {
                swatch.to_string()
            };
            let r = r.on_hover_text(swatch);
            let enabled = ui.is_enabled();
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &said));
            d.rects.insert(format!("{}#{i}", n.id), r.rect);
            if r.clicked() {
                d.emit(&n.id, "change", Value::String(value.to_string()), true);
            }
        }
        if picker {
            let mut c = current.unwrap_or(Color32::BLACK);
            let r = ui.color_edit_button_srgba(&mut c);
            if !name.is_empty() {
                let enabled = ui.is_enabled();
                r.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::ColorButton, enabled, name)
                });
            }
            d.rects.insert(format!("{}#picker", n.id), r.rect);
            if r.changed() {
                let v = format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b());
                d.emit(&n.id, "change", Value::String(v), true);
            }
        }
    });
}

fn tabs(ui: &mut Ui, n: &Node, d: &mut Draw) {
    if n.children.is_empty() {
        return;
    }
    let chosen = d
        .view
        .tab
        .get(&n.id)
        .and_then(|id| n.children.iter().position(|c| &c.id == id))
        .unwrap_or(0);
    let mut pick = chosen;
    let mut clicked = false;
    let keys = n.props.get("keys") == Some(&Value::Bool(true));
    // **Alt+N** asked for a tab (v1.35): it counts as a click, and its first control takes the
    // focus.
    let asked = match &d.view.tab_key {
        Some((id, i)) if id == &n.id => Some(*i),
        _ => None,
    };
    if asked.is_some() {
        d.view.tab_key = None;
    }
    let asked = asked.filter(|i| *i < n.children.len() && ui.is_enabled());
    ui.horizontal(|ui| {
        plain_rows(ui);
        for (i, c) in n.children.iter().enumerate() {
            let name = s(&c.props, "title")
                .or(s(&c.props, "label"))
                .unwrap_or(&c.id)
                .to_string();
            let mut r = ui.selectable_label(i == chosen, name);
            row_ring(ui, &r, i == chosen);
            if keys && i < crate::tab_keys::KEYS.len() {
                r = r.on_hover_text(format!("Alt+{}", i + 1));
            }
            d.rects.insert(format!("{}#{}", n.id, c.id), r.rect);
            if r.clicked() {
                pick = i;
                clicked = true;
            }
        }
    });
    if let Some(i) = asked {
        pick = i;
        clicked = true;
    }
    if pick != chosen || !d.view.tab.contains_key(&n.id) {
        d.view.tab.insert(n.id.clone(), n.children[pick].id.clone());
    }
    // `report` (v1.34): the app is told the user's pick, and the tab on screen once each time
    // the page comes into sight.
    if n.props.get("report") == Some(&Value::Bool(true)) && ui.is_enabled() {
        let appeared = d.view.appeared;
        let due = d.view.on_screen && d.view.reported.get(&n.id) != Some(&appeared);
        if (clicked && pick != chosen) || due {
            d.view.reported.insert(n.id.clone(), appeared);
            d.emit(
                &n.id,
                "tab",
                Value::String(n.children[pick].id.clone()),
                false,
            );
        }
    }
    ui.separator();
    if asked.is_none() {
        node(ui, &n.children[pick], d);
        return;
    }
    // The next widget that can take the focus is the tab's first control.
    ui.memory_mut(|m| {
        if let Some(had) = m.focused() {
            m.surrender_focus(had);
        }
        m.move_focus(egui::FocusDirection::Next);
    });
    node(ui, &n.children[pick], d);
    // A tab with no control leaves the focus nowhere, not on whatever is drawn after it.
    let first = ui.memory_mut(|m| {
        m.move_focus(egui::FocusDirection::None);
        m.focused()
    });
    if let Some(r) = first.and_then(|id| ui.ctx().read_response(id)) {
        r.scroll_to_me(None);
    }
    ui.ctx().request_repaint();
}

/// A one-line field as tall as the button beside it (#1819): the kit's control height, with the
/// text centred in it. Without this the field is its text plus its margin (23 px) next to a
/// 32 px button.
pub(crate) fn one_line<'a>(ui: &Ui, edit: egui::TextEdit<'a>) -> egui::TextEdit<'a> {
    edit.min_size(egui::vec2(0.0, ui.spacing().interact_size.y))
        .vertical_align(egui::Align::Center)
}

/// Drops egui's undo history of a masked field, which would hold copies of the text (egui
/// frees them without wiping them).
pub(crate) fn forget_undo(ctx: &egui::Context, id: egui::Id) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
        state.clear_undoer();
        state.store(ctx, id);
    }
}

/// Width of a `secret` field, as the settings form's secret rows draw theirs.
const SECRET_WIDTH: f32 = 240.0;

/// A `text_input` with `secret` (§5.2, v1.31), after the settings form's secret row: a masked
/// field and the hub's own **Save**. What is typed is held by the host only, and Enter or Save
/// sends it once.
fn secret_input(ui: &mut Ui, n: &Node, p: &Map<String, Value>, label: &str, d: &mut Draw) {
    // Text typed while the field was plain is not carried over.
    d.view.text.remove(&n.id);
    let id = d.salt(n).with("secret");
    let mut text = d.secrets.get(d.key, &n.id);
    let named = (!label.is_empty()).then(|| ui.label(label).id);
    let (r, save) = ui
        .horizontal(|ui| {
            let mut edit = one_line(ui, egui::TextEdit::singleline(&mut text))
                .id(id)
                .password(true)
                .desired_width(SECRET_WIDTH);
            if let Some(h) = s(p, "hint") {
                edit = edit.hint_text(h);
            }
            let mut r = field_box(ui, |ui| ui.add(edit));
            if let Some(name) = named {
                r = r.labelled_by(name);
            }
            let save = ui.add_enabled(!text.0.is_empty(), egui::Button::new("Save"));
            (r, save)
        })
        .inner;
    // Accessibility SetValue (#1755), as for a plain field; the Save button was drawn from the
    // text before it, so it lights a frame later.
    accept_set_value(ui.ctx(), r.id, &mut text, false);
    forget_undo(ui.ctx(), r.id);
    if let Some(words) = s(p, "description") {
        ui.ctx()
            .accesskit_node_builder(r.id, |a| a.set_description(words));
    }
    d.go_home(&n.id, &r);
    d.rects.insert(format!("{}#field", n.id), r.rect);
    d.rects.insert(format!("{}#save", n.id), save.rect);
    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    if (save.clicked() || enter) && !text.0.is_empty() {
        // Only a keyboard send moves the focus, as with a button's `focus_after`.
        if let Some(to) = s(p, "focus_after").filter(|_| enter || save.has_focus()) {
            d.view.refocus = Some(to.to_string());
            d.view.refocus_frame = ui.ctx().cumulative_frame_nr();
            d.view.show.pressed = Some(save.id);
        }
        d.secrets.set(d.key, &n.id, Default::default());
        // The event's copy: the host wipes it (see [`PanelHost::emit`]).
        d.emit(&n.id, "submit", Value::String(text.0.to_string()), false);
    } else {
        if !text.0.is_empty() {
            crate::card::unsent(ui, &r);
        }
        d.secrets.set(d.key, &n.id, text);
    }
}

/// A plain `text_input`: its `label` drawn above it names it, and with `send` (v1.32; on a
/// one-line field since v1.35) the hub's own button beside it sends what is typed.
fn text_input(ui: &mut Ui, n: &Node, p: &Map<String, Value>, label: &str, d: &mut Draw) {
    let multiline = p.get("multiline").and_then(Value::as_bool).unwrap_or(false);
    let send = send_words(p);
    let salt = d.salt(n);
    let named = (!label.is_empty()).then(|| ui.label(label).id);
    let text = d
        .view
        .text
        .entry(n.id.clone())
        .or_insert_with(|| s(p, "value").unwrap_or_default().to_string());
    let set = std::cell::Cell::new(false);
    let field = |ui: &mut Ui, text: &mut String, width: f32| {
        let mut edit = if multiline {
            egui::TextEdit::multiline(text)
        } else {
            one_line(ui, egui::TextEdit::singleline(text))
        };
        if let Some(h) = s(p, "hint") {
            edit = edit.hint_text(h);
        }
        let r = field_box(ui, |ui| ui.add(edit.id_salt(salt).desired_width(width)));
        // Accessibility SetValue (#1755): taken here so the button below sees the new text.
        if accept_set_value(ui.ctx(), r.id, text, multiline) {
            set.set(true);
        }
        match named {
            Some(name) => {
                // Also the field's own name (#2123): a reader that does not follow the link
                // to the label sees an edit field with no name, and an empty one not at all.
                r.ctx.accesskit_node_builder(r.id, |b| b.set_label(label));
                r.labelled_by(name)
            }
            None => r,
        }
    };
    let (r, button) = match send {
        None => (field(ui, text, f32::INFINITY), None),
        Some(words) => {
            let galley = egui::WidgetText::from(words).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Button,
            );
            let wide = (galley.size().x + 2.0 * ui.spacing().button_padding.x)
                .max(ui.spacing().interact_size.x);
            let button = |ui: &mut Ui, text: &str| {
                ui.add_enabled(!text.trim().is_empty(), egui::Button::new(words))
            };
            // Beside the field, unless the words would leave it less than half the line.
            if wide <= ui.available_width() / 2.0 {
                ui.horizontal_top(|ui| {
                    // The field's frame adds its margin to the width asked for.
                    let margin = egui::Margin::symmetric(4, 2).sum().x;
                    let room = ui.available_width() - wide - ui.spacing().item_spacing.x - margin;
                    let r = field(ui, text, room);
                    let b = button(ui, text);
                    (r, Some(b))
                })
                .inner
            } else {
                let r = field(ui, text, f32::INFINITY);
                let b = button(ui, text);
                (r, Some(b))
            }
        }
    };
    // **Esc** asked for this field (`home`): it takes the focus, with the caret at the end.
    // (`text` borrows the view, so this is not `Draw::go_home`.)
    if d.view.go_home.as_deref() == Some(n.id.as_str()) {
        d.view.go_home = None;
        d.view.caret_end.insert(n.id.clone());
        r.request_focus();
        r.scroll_to_me(None);
    }
    d.rects.insert(format!("{}#field", n.id), r.rect);
    // `activity` (v1.46): the field took the keyboard focus, or its text changed. Only what
    // happened is kept; the hub's host sends it on, at most once in 5 s, with no text.
    if p.get("activity") == Some(&Value::Bool(true)) && ui.input(|i| i.focused) {
        if r.gained_focus() {
            d.activity.push((n.id.clone(), ActivityKind::Focus));
        }
        if r.changed() || set.get() {
            d.activity.push((n.id.clone(), ActivityKind::Typing));
        }
    }
    if let Some(b) = &button {
        d.rects.insert(format!("{}#send", n.id), b.rect);
    }
    if d.view.caret_end.remove(&n.id) {
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), r.id) {
            let end = egui::text::CCursor::new(text.chars().count());
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(end)));
            state.store(ui.ctx(), r.id);
        }
    }
    // Enter sends a single line; Ctrl+Enter sends a multi-line one.
    let enter = if multiline {
        r.has_focus() && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter))
    } else {
        r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
    };
    // A page New just made starts in the field that sends.
    if button.is_some() && std::mem::take(&mut d.view.compose) {
        r.request_focus();
    }
    // A one-line field with `send` keeps the focus over **Enter**, blank or not, and over a
    // press of its button (v1.35).
    if !multiline && button.as_ref().is_some_and(|b| enter || b.clicked()) {
        r.request_focus();
    }
    // What this draw sends is no longer unsent, though the host empties the field only later.
    let sends = enter || button.as_ref().is_some_and(egui::Response::clicked);
    if !sends && !text.trim().is_empty() {
        crate::card::unsent(ui, &r);
    }
    match button {
        None if enter => {
            let value = std::mem::take(text);
            d.emit(&n.id, "submit", Value::String(value), false);
        }
        // With nothing typed, a field with `send` sends nothing. It empties when the host has
        // queued the event, and gets the text back if the app refuses it.
        Some(b) if (enter || b.clicked()) && !text.trim().is_empty() => {
            // Pressed from the keyboard: the button goes grey, so the focus goes to the field.
            if b.has_focus() {
                r.request_focus();
            }
            let value = text.clone();
            ui.ctx().request_repaint();
            d.emit(&n.id, "submit", Value::String(value), false);
        }
        _ => {}
    }
}

/// The safe markdown subset (§5.2): headings, bullets, code blocks and bold lines; no HTML,
/// no links, no images. Everything is drawn as text.
pub(crate) fn markdown(ui: &mut Ui, text: &str) {
    let mut code = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            code = !code;
            continue;
        }
        if code {
            ui.label(RichText::new(line).monospace());
        } else if let Some(h) = line.strip_prefix("# ") {
            ui.label(RichText::new(h).heading());
        } else if let Some(h) = line.strip_prefix("## ").or(line.strip_prefix("### ")) {
            ui.label(RichText::new(h).strong().size(16.0));
        } else if let Some(b) = line.strip_prefix("- ").or(line.strip_prefix("* ")) {
            ui.label(format!("\u{2022} {}", b.replace("**", "")));
        } else if line.len() > 4 && line.starts_with("**") && line.ends_with("**") {
            ui.label(RichText::new(&line[2..line.len() - 2]).strong());
        } else {
            ui.label(line.replace("**", ""));
        }
    }
}

/// A progress bar with readable text. egui writes the text in one colour across the whole bar
/// (`selection.stroke`, here the colour for text on the accent), so past the fill it was dark on
/// the dark track (#1117). egui's own copy is left unpainted (it still names the node for screen
/// readers) and the text is painted twice, cut at the fill's edge: the on-accent colour over the
/// fill, the text colour over the track. The corners are the widgets', not egui's pill, so the
/// fill's edge is straight where the text crosses it.
fn meter_with_text(
    ui: &mut Ui,
    bar: egui::ProgressBar,
    progress: f32,
    text: &str,
) -> egui::Response {
    let radius = ui.visuals().widgets.inactive.corner_radius;
    let before = ui.visuals().override_text_color;
    ui.visuals_mut().override_text_color = Some(Color32::TRANSPARENT);
    let r = ui.add(bar.corner_radius(radius));
    ui.visuals_mut().override_text_color = before;
    if !ui.is_rect_visible(r.rect) {
        return r;
    }
    let galley = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Button,
    );
    // The fill and the text's place as egui's `ProgressBar` has them.
    let round = f32::from(radius.sw.max(radius.nw)).min(r.rect.height() / 2.0);
    let edge = r.rect.left() + (r.rect.width() * progress).max(2.0 * round);
    let at = r.rect.left_center() + Vec2::new(ui.spacing().item_spacing.x, -galley.size().y / 2.0);
    let (mut fill, mut track) = (r.rect, r.rect);
    fill.max.x = edge.min(r.rect.right());
    track.min.x = fill.max.x;
    let v = ui.visuals();
    for (part, colour) in [(fill, v.selection.stroke.color), (track, v.text_color())] {
        ui.painter()
            .with_clip_rect(part.intersect(ui.clip_rect()))
            .galley_with_override_text_color(at, galley.clone(), colour);
    }
    r
}

/// A retained set of shapes (§5.2): drawn from their props, a click returns the shape id. A
/// streamed canvas takes each shape's colour from the stream's last frame (in declared order)
/// and scales uniformly to the node's width (§5.2 v1.5, UX sizing).
fn canvas(ui: &mut Ui, n: &Node, p: &Map<String, Value>, d: &mut Draw) {
    let w = f(p, "width").unwrap_or(400.0).clamp(1.0, 4096.0) as f32;
    let h = f(p, "height").unwrap_or(200.0).clamp(1.0, 4096.0) as f32;
    let streamed = n.stream_name().is_some();
    let k = StreamKey::new(d.key.clone(), &n.id);
    // A still canvas keeps its own size, shrunk (to half at most) where the page is narrower.
    let scale = if streamed {
        stream_view::canvas_scale(ui, w, h)
    } else {
        (ui.available_width() / w).clamp(0.5, 1.0)
    };
    let (area, resp) = ui.allocate_exact_size(Vec2::new(w, h) * scale, Sense::click());
    let painter = ui.painter_at(area);
    let fg = ui.visuals().text_color();
    let mut hit = None;
    for (i, sh) in n.children.iter().enumerate() {
        let sp = &sh.props;
        let (x, y) = (
            f(sp, "x").unwrap_or(0.0) as f32,
            f(sp, "y").unwrap_or(0.0) as f32,
        );
        let (sw, shh) = (
            f(sp, "w").unwrap_or(10.0) as f32,
            f(sp, "h").unwrap_or(10.0) as f32,
        );
        let rect = Rect::from_min_size(
            area.min + Vec2::new(x, y) * scale,
            Vec2::new(sw, shh) * scale,
        );
        let color = stream_view::shape_colour(d.streams, &k, i)
            .or_else(|| s(sp, "color").and_then(|c| Color32::from_hex(c).ok()))
            .unwrap_or(ui.visuals().widgets.inactive.bg_fill);
        match sh.kind.as_str() {
            "rect" => {
                painter.rect_filled(rect, 0.0, color);
            }
            "key" => {
                painter.rect_filled(rect, 4.0, color);
            }
            "circle" => {
                let r = f(sp, "r").map_or(sw.min(shh) / 2.0, |r| r as f32) * scale;
                painter.circle_filled(area.min + Vec2::new(x, y) * scale, r, color);
            }
            "text" => {
                painter.text(
                    rect.min,
                    egui::Align2::LEFT_TOP,
                    s(sp, "text").unwrap_or_default(),
                    egui::FontId::proportional(
                        f(sp, "size").unwrap_or(13.0) as f32 * scale.min(1.0),
                    ),
                    fg,
                );
            }
            _ => {}
        }
        d.rects.insert(format!("{}/{}", n.id, sh.id), rect);
        if let Some(pos) = resp.interact_pointer_pos() {
            if resp.clicked() && rect.contains(pos) {
                hit = Some(sh.id.clone());
            }
        }
    }
    if streamed {
        stream_view::canvas_marks(ui, area, n, p, &resp, &mut d.stream());
    } else if let Some(label) = s(p, "label").filter(|l| !l.is_empty()) {
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, label));
    }
    if let Some(id) = hit {
        d.emit(&n.id, "click", Value::String(id), false);
    }
}

/// A system font for window-free render tests (the crate ships no fonts). `None` when the
/// machine has none of the usual ones.
#[doc(hidden)]
pub fn test_fonts() -> Option<egui::FontDefinitions> {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let candidates = [
        format!("{windir}\\Fonts\\segoeui.ttf"),
        format!("{windir}\\Fonts\\arial.ttf"),
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf".into(),
        "/usr/share/fonts/TTF/DejaVuSans.ttf".into(),
        "/System/Library/Fonts/Supplemental/Arial.ttf".into(),
    ];
    let bytes = candidates.iter().find_map(|p| std::fs::read(p).ok())?;
    let mut fonts = egui::FontDefinitions::empty();
    fonts.font_data.insert(
        "test".into(),
        std::sync::Arc::new(egui::FontData::from_owned(bytes)),
    );
    for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.insert(fam, vec!["test".into()]);
    }
    Some(fonts)
}

/// A bound key as a small chip ("F13"), drawn by the hub beside a button with `action` and in the
/// Keys section.
pub fn key_chip(ui: &mut Ui, key: &str) {
    let stroke = Stroke::new(1.0_f32, ui.visuals().weak_text_color());
    egui::Frame::new()
        .stroke(stroke)
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(key).small().monospace());
        });
}

/// The tile body without the state line (the tile frame says it) and without a scroll area,
/// for [`crate::tray`]; `press` presses its button (Space on the focused tile).
pub(crate) fn tile_body(
    host: &mut PanelHost,
    ui: &mut Ui,
    key: &PanelKey,
    press: bool,
) -> DrawReport {
    panel_body(
        host,
        ui,
        key,
        Body {
            header: true,
            banner: false,
            scroll: false,
            press,
            part: None,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use hideout_contract::panel::Register;
    use serde_json::json;

    /// A press made for the user (Space on a focused tile in the tray) presses an ordinary
    /// button and never a `launch` one, whatever panel it draws.
    #[test]
    fn a_press_made_for_the_user_starts_nothing() {
        let Some(fonts) = crate::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return;
        };
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        for (props, calls) in [
            (json!({"label": "Start", "launch": "web-ui"}), 0),
            (json!({"label": "Toggle", "action": "toggle"}), 1),
        ] {
            let mut host = PanelHost::default();
            let params: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
                {"id": "page", "slot": "page", "title": "T", "icon": "x",
                 "tree": {"type": "button", "id": "go", "props": props}}]}))
            .unwrap();
            assert!(host.register("m", "Example", None, &params).is_empty());
            let key = PanelKey::new("m", "page");
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    tile_body(&mut host, ui, &key, true);
                });
            });
            assert_eq!(host.take_hub_calls().len(), calls, "{props}");
        }
    }

    /// The renderer's own page check, behind the one at registration and at a patch: the same
    /// click asks for a start on a page and for nothing on a panel in another slot.
    #[test]
    fn only_a_page_panel_takes_a_launch_click() {
        let Some(fonts) = crate::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return;
        };
        for (slot, calls) in [(Slot::Page, 1), (Slot::Tile, 0)] {
            let ctx = egui::Context::default();
            ctx.set_fonts(fonts.clone());
            let mut host = PanelHost::default();
            let params: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
                {"id": "page", "slot": "page", "title": "T", "icon": "x", "tree":
                    {"type": "button", "id": "go",
                     "props": {"label": "Start", "launch": "web-ui"}}}]}))
            .unwrap();
            assert!(host.register("m", "Example", None, &params).is_empty());
            let key = PanelKey::new("m", "page");
            host.parts(&key).unwrap().0.slot = slot;
            let mut at = egui::Pos2::ZERO;
            let mut frame = |events: Vec<egui::Event>, host: &mut PanelHost| {
                let input = egui::RawInput {
                    events,
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        if let Some(r) = panel_ui(host, ui, &key).rects.get("go") {
                            at = r.center();
                        }
                    });
                });
                at
            };
            frame(vec![], &mut host);
            let on = frame(vec![], &mut host);
            let button = |pressed| egui::Event::PointerButton {
                pos: on,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(vec![egui::Event::PointerMoved(on), button(true)], &mut host);
            frame(vec![button(false)], &mut host);
            assert_eq!(host.take_hub_calls().len(), calls, "{slot:?}");
        }
    }

    #[test]
    fn a_panicking_panel_greys_itself_not_the_hub() {
        let Some(fonts) = crate::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return;
        };
        let mut host = PanelHost::default();
        let tree = json!({"type": "column", "id": "root", "children": [
            {"type": "test.panic", "id": "boom"}]});
        let params: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
            {"id": "bad", "slot": "page", "title": "Bad", "icon": "x", "tree": tree},
            {"id": "good", "slot": "page", "title": "Good", "icon": "x",
             "tree": {"type": "label", "id": "l", "props": {"text": "ok"}}}]}))
        .unwrap();
        assert!(host.register("m", "Example", None, &params).is_empty());
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        let (bad, good) = (PanelKey::new("m", "bad"), PanelKey::new("m", "good"));
        let mut reports = Vec::new();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                reports.push(panel_ui(&mut host, ui, &bad));
                reports.push(panel_ui(&mut host, ui, &good));
            });
        });
        assert!(reports[0].panicked && !reports[1].panicked);
        assert_eq!(host.panel(&bad).unwrap().state, PanelState::Broken);
        assert!(host.panel(&good).unwrap().live());
        assert!(host.breadcrumb().is_none());
    }

    #[test]
    fn disabled_button_text_has_4_5_contrast_on_its_fill() {
        assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
        for v in [egui::Visuals::dark(), egui::Visuals::light()] {
            let (fill, text) = disabled_button_colors(&v);
            let c = contrast(text, fill);
            assert!(c >= 4.5, "contrast {c} on {fill:?}");
        }
    }

    /// The `off` tone reads at 4.5:1 on the panel and window fills, on egui's themes and on
    /// Hideout's light panel (#fa f8 f6, where the plain weak text is 4.4:1).
    #[test]
    fn the_off_tone_has_4_5_contrast() {
        let mut hideout_light = egui::Visuals::light();
        hideout_light.panel_fill = Color32::from_rgb(0xfa, 0xf8, 0xf6);
        hideout_light.widgets.noninteractive.fg_stroke.color = Color32::from_rgb(0x1f, 0x1b, 0x18);
        for v in [egui::Visuals::dark(), egui::Visuals::light(), hideout_light] {
            let c = off_color(&v);
            for f in [v.panel_fill, v.window_fill] {
                let r = contrast(c, f);
                assert!(r >= 4.5, "contrast {r} of {c:?} on {f:?}");
            }
            assert_ne!(c, v.text_color(), "still quieter than the text");
        }
    }

    /// An `off` value is the app's state line and draws in the text colour, as `neutral` does;
    /// an `off` label stays quiet (#1689).
    #[test]
    fn an_off_value_draws_as_text_and_an_off_label_stays_quiet() {
        let Some(fonts) = crate::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return;
        };
        let mut host = PanelHost::default();
        let tree = json!({"type": "column", "id": "c", "children": [
            {"type": "value", "id": "off", "props": {"value": "GPU free", "tone": "off"}},
            {"type": "value", "id": "plain", "props": {"value": "Plain", "tone": "neutral"}},
            {"type": "label", "id": "l", "props": {"text": "Quiet", "tone": "off"}}]});
        let params: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
            {"id": "p", "slot": "page", "title": "P", "icon": "x", "tree": tree}]}))
        .unwrap();
        assert!(host.register("m", "Example", None, &params).is_empty());
        let key = PanelKey::new("m", "p");
        for base in [egui::Visuals::dark(), egui::Visuals::light()] {
            let ctx = egui::Context::default();
            ctx.set_fonts(fonts.clone());
            ctx.set_visuals(base);
            let mut visuals = egui::Visuals::default();
            let out = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    visuals = ui.visuals().clone();
                    panel_ui(&mut host, ui, &key);
                });
            });
            let colour = |words: &str| {
                out.shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.text() == words => {
                            let own = t.galley.job.sections[0].format.color;
                            Some(
                                t.override_text_color
                                    .unwrap_or(if own == Color32::PLACEHOLDER {
                                        t.fallback_color
                                    } else {
                                        own
                                    }),
                            )
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{words} not drawn"))
            };
            assert_eq!(colour("GPU free"), colour("Plain"));
            assert_eq!(colour("GPU free"), visuals.strong_text_color());
            assert_eq!(colour("Quiet"), off_color(&visuals));
            assert_ne!(colour("GPU free"), off_color(&visuals));
        }
    }

    #[test]
    fn a_long_choice_value_is_cut_with_an_ellipsis() {
        assert_eq!(ellipsize("daily", 28), "daily");
        let cut = ellipsize(&"x".repeat(64), 28);
        assert_eq!(cut.chars().count(), 28);
        assert!(cut.ends_with('\u{2026}'));
    }

    #[test]
    fn a_long_choice_keeps_its_full_accessible_name() {
        let Some(fonts) = crate::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return;
        };
        let long = "p".repeat(60);
        let mut host = PanelHost::default();
        let tree = json!({"type": "choice", "id": "profile", "props": {
            "label": "Chat profile", "value": long, "options": [long, "code"]}});
        let params: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
            {"id": "p", "slot": "page", "title": "P", "icon": "x", "tree": tree}]}))
        .unwrap();
        assert!(host.register("m", "Example", None, &params).is_empty());
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.enable_accesskit();
        let key = PanelKey::new("m", "p");
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel_ui(&mut host, ui, &key);
            });
        });
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let want = format!("Chat profile, {long}");
        assert!(nodes
            .iter()
            .any(|(_, n)| n.role() == egui::accesskit::Role::ComboBox
                && n.label() == Some(want.as_str())));
    }

    /// The chosen name is drawn whole when it fits the line and cut (full name as the tooltip)
    /// when it does not; a name of the usual length is unchanged. Window-free.
    #[test]
    fn a_long_choice_is_whole_where_it_fits_and_cut_where_it_does_not() {
        let Some(fonts) = crate::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return;
        };
        let long = "This PC, quick helper (inkling-2-mini)";
        assert!(long.chars().count() > CHOICE_CHARS);
        let at = |width: f32, value: &str| {
            let ctx = egui::Context::default();
            ctx.set_fonts(fonts.clone());
            let mut got = None;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 600.0),
                )),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    got = Some(choice_shown(ui, value, ui.available_width()));
                });
            });
            got.unwrap()
        };
        let (wide, w) = at(730.0, long);
        assert_eq!(wide, long);
        assert!((CHOICE_WIDTH..=730.0).contains(&w), "{w}");
        let (narrow, w) = at(180.0, long);
        assert_eq!(narrow, ellipsize(long, CHOICE_CHARS));
        assert_eq!(w, CHOICE_WIDTH);
        assert_eq!(at(730.0, "daily"), ("daily".to_string(), CHOICE_WIDTH));
    }

    /// A choice in a `grid` cell is measured against its cell (the line shared by the columns),
    /// not what is left of the line: a name that fits a two-column cell is whole there and is
    /// cut in a three-column cell.
    #[test]
    fn a_long_choice_in_a_grid_cell_is_measured_against_the_cell() {
        let Some(fonts) = crate::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return;
        };
        let drawn = |columns: usize, long: &str| {
            let choice = |id: &str| {
                json!({"type": "choice", "id": id, "props": {
                    "value": long, "options": [long, "x"]}})
            };
            let kids: Vec<Value> = (0..columns).map(|i| choice(&format!("c{i}"))).collect();
            let tree = json!({"type": "column", "id": "root", "children": [
                {"type": "grid", "id": "g", "props": {"columns": columns}, "children": kids}]});
            let mut host = PanelHost::default();
            let params: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
                {"id": "p", "slot": "page", "title": "P", "icon": "x", "tree": tree}]}))
            .unwrap();
            assert!(host.register("m", "Example", None, &params).is_empty());
            let ctx = egui::Context::default();
            ctx.set_fonts(fonts.clone());
            let key = PanelKey::new("m", "p");
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(730.0, 600.0),
                )),
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    panel_ui(&mut host, ui, &key);
                });
            });
            out.shapes
                .iter()
                .map(|s| format!("{:?}", s.shape))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let long = "q".repeat(36);
        assert!(
            drawn(2, &long).contains(&long),
            "whole in a two-column cell"
        );
        let three = drawn(3, &long);
        assert!(!three.contains(&long), "cut in a three-column cell");
        assert!(three.contains('\u{2026}'), "with an ellipsis");
    }

    #[test]
    fn a_choice_draws_its_label_and_is_named_by_it() {
        let Some(fonts) = crate::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return;
        };
        let mut host = PanelHost::default();
        let tree = json!({"type": "choice", "id": "profile", "props": {
            "label": "Chat profile", "value": "daily", "options": ["daily", "code"]}});
        let params: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
            {"id": "p", "slot": "page", "title": "P", "icon": "x", "tree": tree}]}))
        .unwrap();
        assert!(host.register("m", "Example", None, &params).is_empty());
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.enable_accesskit();
        let key = PanelKey::new("m", "p");
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel_ui(&mut host, ui, &key);
            });
        });
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let named = |role, name: &str| {
            nodes
                .iter()
                .any(|(_, n)| n.role() == role && n.label() == Some(name))
        };
        let drawn = out
            .shapes
            .iter()
            .any(|s| format!("{:?}", s.shape).contains("Chat profile"));
        assert!(drawn, "the label is drawn");
        assert!(named(
            egui::accesskit::Role::ComboBox,
            "Chat profile, daily"
        ));
    }

    /// A meter with no value (null or absent) is a missing reading: it is accepted, keeps its
    /// place and draws no bar, so it never reads as 0.
    #[test]
    fn a_meter_with_no_value_is_accepted_and_draws_no_bar() {
        let Some(fonts) = crate::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return;
        };
        let mut host = PanelHost::default();
        let tree = json!({"type": "column", "id": "c", "children": [
            {"type": "meter", "id": "none", "props": {
                "value": null, "max": 100, "name": "Fan, not reported"}},
            {"type": "meter", "id": "absent", "props": {"max": 100}},
            {"type": "meter", "id": "some", "props": {
                "value": 23, "max": 100, "name": "Processor, 23 percent busy"}}]});
        let params: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
            {"id": "p", "slot": "page", "title": "P", "icon": "x", "tree": tree}]}))
        .unwrap();
        assert!(host.register("m", "Example", None, &params).is_empty());
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.enable_accesskit();
        let key = PanelKey::new("m", "p");
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel_ui(&mut host, ui, &key);
            });
        });
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let named = |name: &str| nodes.iter().any(|(_, n)| n.label() == Some(name));
        assert!(named("Processor, 23 percent busy"));
        assert!(
            !named("Fan, not reported"),
            "no bar: the value beside it says the reading is missing"
        );
    }

    /// A meter with no value keeps its words: they are plain text where the bar would be, and
    /// nothing there is a progress bar.
    #[test]
    fn a_meter_with_no_value_keeps_its_label_as_plain_text() {
        let Some(fonts) = crate::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return;
        };
        let mut host = PanelHost::default();
        let tree = json!({"type": "column", "id": "c", "children": [
            {"type": "meter", "id": "none", "props": {
                "value": null, "max": 100, "label": "VRAM 9.8 of 12.0 GiB"}}]});
        let params: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
            {"id": "p", "slot": "page", "title": "P", "icon": "x", "tree": tree}]}))
        .unwrap();
        assert!(host.register("m", "Example", None, &params).is_empty());
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.enable_accesskit();
        let key = PanelKey::new("m", "p");
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel_ui(&mut host, ui, &key);
            });
        });
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let labels = nodes
            .iter()
            .filter(|(_, n)| {
                n.role() == egui::accesskit::Role::Label
                    && n.value() == Some("VRAM 9.8 of 12.0 GiB")
            })
            .count();
        assert_eq!(labels, 1, "the label is drawn once, as plain text");
        assert!(
            nodes
                .iter()
                .all(|(_, n)| n.role() != egui::accesskit::Role::ProgressIndicator),
            "no bar and no progress role"
        );
    }

    #[test]
    fn a_value_and_a_meter_keep_their_declared_name_for_screen_readers() {
        let Some(fonts) = crate::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return;
        };
        let mut host = PanelHost::default();
        let tree = json!({"type": "column", "id": "c", "children": [
            {"type": "value", "id": "v", "props": {
                "value": "64 \u{b0}C", "name": "Graphics card temperature, 64 degrees Celsius"}},
            {"type": "meter", "id": "m", "props": {
                "value": 23, "max": 100, "name": "Processor, 23 percent busy"}}]});
        let params: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
            {"id": "p", "slot": "page", "title": "P", "icon": "x", "tree": tree}]}))
        .unwrap();
        assert!(host.register("m", "Example", None, &params).is_empty());
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.enable_accesskit();
        let key = PanelKey::new("m", "p");
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel_ui(&mut host, ui, &key);
            });
        });
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        // A label's words are its AccessKit value; every other role's are its label.
        let named = |name: &str| {
            nodes
                .iter()
                .any(|(_, n)| n.label() == Some(name) || n.value() == Some(name))
        };
        assert!(named("Graphics card temperature, 64 degrees Celsius"));
        assert!(named("Processor, 23 percent busy"));
    }

    /// #1534: why a press was refused is a polite status line with its words as its name.
    #[test]
    fn a_refused_press_shows_its_reason_as_a_polite_status() {
        let Some(fonts) = crate::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return;
        };
        let mut host = PanelHost::default();
        let tree = json!({"type": "column", "id": "c", "children": [
            {"type": "button", "id": "retry", "props": {"label": "Try again"}}]});
        let params: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
            {"id": "p", "slot": "page", "title": "P", "icon": "x", "tree": tree}]}))
        .unwrap();
        assert!(host.register("m", "Example", None, &params).is_empty());
        let key = PanelKey::new("m", "p");
        host.emit(Interaction {
            key: key.clone(),
            node: "retry".into(),
            kind: "click".into(),
            value: serde_json::Value::Null,
            optimistic: false,
        });
        let seq = host.take_events()[0].seq;
        host.event_result(seq, Err("Still not allowed.".into()));
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.enable_accesskit();
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel_ui(&mut host, ui, &key);
            });
        });
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        assert!(nodes
            .iter()
            .any(|(_, n)| n.role() == egui::accesskit::Role::Status
                && n.live() == Some(egui::accesskit::Live::Polite)
                && n.label() == Some("Still not allowed.")));
    }

    /// #1142: a `live` value is a polite status node; a button's `focus_after` sends the focus
    /// to it once pressed.
    #[test]
    fn a_live_value_is_a_polite_status_and_takes_the_focus_after_a_press() {
        let Some(fonts) = crate::render::test_fonts() else {
            eprintln!("no system font; render test skipped");
            return;
        };
        let mut host = PanelHost::default();
        let tree = json!({"type": "column", "id": "c", "children": [
            {"type": "value", "id": "state", "props": {"value": "Wallpapers paused by Arete", "live": true}},
            {"type": "button", "id": "go", "props": {
                "label": "Resume wallpapers", "name": "Resume wallpapers, paused by Arete",
                "focus_after": "state"}}]});
        let params: Register = serde_json::from_value(json!({"instance": "i1", "panels": [
            {"id": "p", "slot": "page", "title": "P", "icon": "x", "tree": tree}]}))
        .unwrap();
        assert!(host.register("m", "Example", None, &params).is_empty());
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.enable_accesskit();
        let key = PanelKey::new("m", "p");
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel_ui(&mut host, ui, &key);
            });
        });
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        assert!(nodes
            .iter()
            .any(|(_, n)| n.role() == egui::accesskit::Role::Status
                && n.live() == Some(egui::accesskit::Live::Polite)
                && n.label() == Some("Wallpapers paused by Arete")
                && n.value() == Some("Wallpapers paused by Arete")));
        assert!(nodes
            .iter()
            .any(|(_, n)| n.role() == egui::accesskit::Role::Button
                && n.label() == Some("Resume wallpapers, paused by Arete")));
        // The meter draws no words of its own: the name is not printed in the bar.
        let drawn = out
            .shapes
            .iter()
            .any(|s| format!("{:?}", s.shape).contains("Processor, 23"));
        assert!(!drawn, "the meter's name is not drawn");
    }
}
