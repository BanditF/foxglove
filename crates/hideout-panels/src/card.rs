// SPDX-License-Identifier: MIT
//! A card that asks, in a `follow_end` area (v1.33): a `column` there with a row of buttons of
//! its own, such as an approval. (v1.55) For a module that declares `hub` 1.19 or later it is the
//! `column` with `asks: true` instead, its buttons at any depth; the layout rule stays for an
//! older module or one with no manifest known, and `asks` is ignored there. Following the end would open a long one at its buttons with its
//! start scrolled off, so a newly shown card that the end would cut shows its start first. When
//! it is answered the area follows the end again, unless the user has scrolled back past it.
//! The move waits while the keyboard is in a field of the area that holds unsent text, or on a
//! control there that it would take off screen. Away from its end the area offers "Jump to
//! latest".

use hideout_contract::module::HUB_1_19;
use hideout_contract::panel::Node;
use hideout_contract::Version;
use std::collections::HashSet;

/// What the hub remembers about the cards of a panel's following area.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Cards {
    /// The cards in the tree now, in its order, by id.
    pending: Vec<String>,
    /// The cards whose start has been on screen, or was brought there: no card is brought up
    /// twice.
    seen: HashSet<String>,
    /// The card whose start the next draw shows.
    show: Option<String>,
    /// The card shown from its start, and the offset that showed it.
    reading: Option<(String, f32)>,
    /// The next draw goes back to the end, at this offset.
    again: Option<f32>,
    /// The node the draw under way was asked to show, which wins if the area draws it.
    asked: Option<String>,
    /// "Jump to latest" was pressed: the next draw goes to the end.
    jump: bool,
    /// The draw under way goes to the end.
    jumping: bool,
    /// The focused control a card last waited for.
    waited: Option<egui::Id>,
}

impl Cards {
    /// Forgets the cards that are no longer in the tree.
    pub(crate) fn retain(&mut self, ids: &HashSet<&str>) {
        self.seen.retain(|id| ids.contains(id.as_str()));
    }

    /// Whether `id` is a card that waits for its buttons.
    pub(crate) fn is_pending(&self, id: &str) -> bool {
        self.pending.iter().any(|p| p == id)
    }

    /// Whether this draw goes to the end of the area, once its content is laid out.
    pub(crate) fn jumping(&self) -> bool {
        self.jumping
    }

    /// Whether this draw shows the start of the card `id`.
    pub(crate) fn shows(&self, id: &str) -> bool {
        self.show.as_deref() == Some(id)
    }
}

/// Whether a node is a `column` with a row of buttons of its own.
pub(crate) fn has_buttons(n: &Node) -> bool {
    n.kind == "column"
        && n.children
            .iter()
            .any(|row| row.kind == "row" && row.children.iter().any(|b| b.kind == "button"))
}

/// Whether a module that declares `hub` marks its own cards (v1.55, #2076): `hub` 1.19 or later
/// does, with `asks: true` on a `column`. No manifest known, an older `hub` or one that does not
/// parse keeps the layout rule ([`has_buttons`]), and `asks` is ignored.
pub(crate) fn marks_cards(hub: Option<&str>) -> bool {
    hub.and_then(Version::parse).is_some_and(|v| v >= HUB_1_19)
}

/// Whether a node is a `column` with `asks: true` (v1.55).
pub(crate) fn asks(n: &Node) -> bool {
    n.kind == "column" && n.props.get("asks") == Some(&serde_json::Value::Bool(true))
}

/// The cards among the children of a following area's node, by id. `marked` is
/// [`marks_cards`] for the module that drew it: a card is the `column` that says it asks, with
/// its buttons at any depth; else the `column` with a `row` of `button`s of its own.
pub(crate) fn cards(area: &Node, marked: bool) -> Vec<String> {
    area.children
        .iter()
        .filter(|c| if marked { asks(c) } else { has_buttons(c) })
        .map(|c| c.id.clone())
        .collect()
}

/// Before a following area draws: notes its cards, and takes the area off the end for the draw
/// that moves.
pub(crate) fn before(
    cards: &mut Cards,
    pending: Vec<String>,
    asked: Option<String>,
    area: egui::ScrollArea,
) -> egui::ScrollArea {
    cards.pending = pending;
    cards.asked = asked;
    // A card that left is new when its id comes back.
    cards.seen.retain(|id| cards.pending.contains(id));
    if cards.show.as_ref().is_some_and(|id| !cards.is_pending(id)) {
        cards.show = None;
    }
    cards.jumping = std::mem::take(&mut cards.jump);
    if cards.jumping {
        area.animated(false)
    } else if cards.show.is_some() {
        cards.again = None;
        // At once: a glide would pass the buttons under the pointer.
        area.stick_to_bottom(false).animated(false)
    } else if let Some(end) = cards.again.take() {
        area.stick_to_bottom(false).vertical_scroll_offset(end)
    } else {
        area
    }
}

/// What one draw of a following area came to, in points from the top of its content.
pub(crate) struct Drawn {
    /// The scroll area's id.
    pub area: egui::Id,
    pub offset: f32,
    pub content: f32,
    /// The part of the screen the area shows.
    pub view: egui::Rect,
    /// The screen `y` of the content's top.
    pub top: f32,
}

/// Where [`unsent`] leaves the field it noted.
const UNSENT: &str = "hideout.unsent";

type Noted = (u64, egui::LayerId, egui::Rect);

/// A text field that holds unsent text calls this as it draws: while it has the keyboard, a card
/// of its area waits.
pub(crate) fn unsent(ui: &egui::Ui, field: &egui::Response) {
    if field.has_focus() {
        let noted: Noted = (ui.ctx().cumulative_frame_nr(), field.layer_id, field.rect);
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new(UNSENT), noted));
    }
}

/// Whether `rect`, drawn in `layer`, is part of the area's content.
fn inside(ui: &egui::Ui, drawn: &Drawn, layer: egui::LayerId, rect: egui::Rect) -> bool {
    let at = rect.center();
    layer == ui.layer_id()
        && drawn.view.x_range().contains(at.x)
        && (drawn.top..=drawn.top + drawn.content).contains(&at.y)
}

/// Whether the keyboard is in a field of the area, drawn this frame, that holds unsent text.
fn typing(ui: &egui::Ui, drawn: &Drawn) -> bool {
    let now = ui.ctx().cumulative_frame_nr();
    ui.ctx()
        .data(|d| d.get_temp::<Noted>(egui::Id::new(UNSENT)))
        .is_some_and(|(frame, layer, rect)| frame == now && inside(ui, drawn, layer, rect))
}

/// The focused control of the area, other than a text field, that showing the area from `start`
/// would take off screen: a key would still press it there.
fn left_behind(ui: &egui::Ui, drawn: &Drawn, start: f32) -> Option<egui::Id> {
    let ctx = ui.ctx();
    let id = ctx.memory(|m| m.focused())?;
    if egui::TextEdit::load_state(ctx, id).is_some() {
        return None;
    }
    // The area itself takes the keyboard too, and presses nothing.
    let r = ctx.read_response(id).filter(|r| r.sense.senses_click())?;
    let (top, bottom) = (r.rect.top() - drawn.top, r.rect.bottom() - drawn.top);
    let off = top < start - 0.5 || bottom > start + drawn.view.height() + 0.5;
    (off && inside(ui, drawn, r.layer_id, r.rect)).then_some(id)
}

/// "Jump to latest" in the bottom right corner of an area that is away from its end, in the words
/// a stream uses (UX17). Rows of buttons start at the left, so it mostly covers margin.
fn latest(ui: &mut egui::Ui, cards: &mut Cards, drawn: &Drawn) {
    if drawn.content - drawn.offset - drawn.view.height() <= 4.0 {
        return;
    }
    let fill = ui.visuals().window_fill;
    let edge = ui.visuals().widgets.noninteractive.bg_stroke;
    let place = egui::UiBuilder::new()
        .id_salt(("hideout.latest", drawn.area))
        .max_rect(drawn.view.shrink(4.0))
        .layout(egui::Layout::bottom_up(egui::Align::Max));
    let chip = egui::Button::new("Jump to latest").fill(fill).stroke(edge);
    if ui.new_child(place).add(chip).clicked() {
        cards.jump = true;
        cards.show = None;
        cards.again = None;
        ui.ctx().request_repaint();
    }
}

/// After a following area drew: picks the card the next draw shows from its start, or goes back
/// to the end once that card is answered, and offers the way to the end while the area is away
/// from it. Asks for a repaint only when it moves something.
pub(crate) fn after(
    ui: &mut egui::Ui,
    cards: &mut Cards,
    drawn: Drawn,
    rects: &std::collections::HashMap<String, egui::Rect>,
) {
    pick(ui, cards, &drawn, rects);
    latest(ui, cards, &drawn);
}

fn pick(
    ui: &egui::Ui,
    cards: &mut Cards,
    drawn: &Drawn,
    rects: &std::collections::HashMap<String, egui::Rect>,
) {
    let ctx = ui.ctx();
    let view = drawn.view.height();
    // An area this window has not drawn before holds no place of its own: its cards are new to
    // it, and one it opens at the end of shows its start.
    let known = egui::Id::new(("hideout.cards", drawn.area));
    if ctx.data_mut(|d| d.get_temp::<bool>(known)).is_none() {
        ctx.data_mut(|d| d.insert_temp(known, true));
        cards.seen.clear();
    }
    let end = (drawn.content - view).max(0.0);
    let at_end = drawn.offset >= end - 0.5;
    if let Some(id) = cards.show.take() {
        cards.reading = Some((id, drawn.offset));
    } else if let Some((id, from)) = cards.reading.clone() {
        if !cards.is_pending(&id) {
            cards.reading = None;
            if !at_end && drawn.offset >= from - 1.0 {
                cards.again = Some(end);
                ctx.request_repaint();
                // A card that came with the answer is looked at from the end, next draw.
                return;
            }
        }
    }
    let asked = cards
        .asked
        .take()
        .is_some_and(|t| t == crate::sections::SETTINGS_ID || rects.contains_key(&t));
    // A move would take unsent text being typed off screen, or a control from under a pressed
    // pointer: the card waits, unseen, until the user is done.
    let held = typing(ui, drawn) || ctx.input(|i| i.pointer.any_down());
    let mut first = None;
    for id in &cards.pending {
        let Some(r) = rects.get(id) else {
            continue;
        };
        if cards.seen.contains(id) {
            continue;
        }
        let (start, stop) = (r.top() - drawn.top, r.bottom() - drawn.top);
        if start >= drawn.offset - 0.5 && start < drawn.offset + view {
            cards.seen.insert(id.clone());
            continue;
        }
        // The end would cut its start off, and shows some of it or stops just short of it.
        let cut = at_end && start < end - 0.5 && stop > end - view;
        if first.is_none() && !held && cut {
            first = Some((id.clone(), start));
        }
    }
    if let Some((id, start)) = first.filter(|_| !asked) {
        if let Some(control) = left_behind(ui, drawn, start) {
            // One more frame the first time: a control that has just left the tree loses the
            // focus only after this one.
            if cards.waited.replace(control) != Some(control) {
                ctx.request_repaint();
            }
            return;
        }
        cards.waited = None;
        cards.seen.insert(id.clone());
        cards.show = Some(id);
        cards.reading = None;
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(v: serde_json::Value) -> Node {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn a_module_declaring_hub_1_19_or_later_marks_its_cards() {
        for hub in ["1.19", "1.20", "2.0"] {
            assert!(marks_cards(Some(hub)), "{hub}");
        }
        for hub in ["1.18", "1.0", "0.9", "1.19.1", "", "x"] {
            assert!(!marks_cards(Some(hub)), "{hub}");
        }
        assert!(!marks_cards(None), "no manifest known");
    }

    #[test]
    fn a_card_is_the_marked_column_or_the_one_with_its_own_row() {
        let button = json!({"type": "button", "id": "b", "props": {"label": "Go"}});
        let area = node(json!({"type": "column", "id": "talk", "children": [
            {"type": "column", "id": "row-card", "children": [
                {"type": "row", "id": "r1", "children": [button.clone()]}]},
            {"type": "column", "id": "marked", "props": {"asks": true}, "children": [
                {"type": "column", "id": "deep", "children": [
                    {"type": "row", "id": "r2", "children": [button.clone()]}]}]},
            {"type": "column", "id": "off", "props": {"asks": false}, "children": [
                {"type": "row", "id": "r3", "children": [button.clone()]}]},
            {"type": "row", "id": "not-a-column", "props": {"asks": true}, "children": [button]}]}));
        assert_eq!(cards(&area, false), ["row-card", "off"]);
        assert_eq!(cards(&area, true), ["marked"]);
    }

    // -----------------------------------------------------------------------------------------
    // The Workbench's own pages (#2076, slice 2): the cards its kept page vectors have under the
    // layout rule a module of hub 1.18 gets, and under the `asks` rule its manifest now declares.

    /// What a block of the Workbench's conversation is, by what it holds.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    enum Block {
        /// A permission card waiting for Allow or Deny (also the card that asks again).
        Approval,
        /// A turn's failed line with Retry (or "Unload ... and try again").
        Failed,
        /// A read-only turn's cut-off line with Retry.
        Incomplete,
        /// The line that says sending is paused, with Retry.
        Notice,
        /// A picture or a linked file's line with Save a copy / Show file.
        Picture,
        Other,
    }

    fn block(n: &Node) -> Block {
        let has = |suffix: &str| n.children.iter().any(|c| c.id.ends_with(suffix));
        if n.id.ends_with("-failed") {
            Block::Failed
        } else if n.id.ends_with("-incomplete-box") {
            Block::Incomplete
        } else if n.id == "wb-notice-card" {
            Block::Notice
        } else if has("-wait") {
            Block::Approval
        } else if has("-cap") || has("-line") {
            Block::Picture
        } else {
            Block::Other
        }
    }

    /// Every `follow_end` area in a vector file, with the file's name.
    fn areas(v: &serde_json::Value, out: &mut Vec<Node>) {
        match v {
            serde_json::Value::Object(o) => {
                if o.contains_key("type") && o.contains_key("id") {
                    if let Ok(n) = serde_json::from_value::<Node>(v.clone()) {
                        walk(&n, out);
                        return;
                    }
                }
                o.values().for_each(|x| areas(x, out));
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| areas(x, out)),
            _ => {}
        }
    }

    fn walk(n: &Node, out: &mut Vec<Node>) {
        if n.props.get("follow_end") == Some(&serde_json::Value::Bool(true)) {
            out.push(n.clone());
        }
        n.children.iter().for_each(|c| walk(c, out));
    }

    #[test]
    fn the_workbench_marks_exactly_the_cards_that_ask_a_decision() {
        use std::collections::{BTreeMap, BTreeSet};
        // The manifest the hub holds for the Workbench: the real file.
        let manifest = hideout_contract::module::Module::parse(
            include_str!("../../hideout-workbench/module.toml"),
            &hideout_contract::module::Context::default(),
        )
        .unwrap();
        assert!(marks_cards(Some(&manifest.hub)), "hub {}", manifest.hub);
        // A fake module that declares the last hub before the mark is the "before" side.
        assert!(!marks_cards(Some("1.18")));

        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors");
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                // The Workbench crate's own vectors. `workbench-projects` and `workbench-terminal`
                // are what Thicket (another module, hub 1.6) sends, with its own cards.
                name.starts_with("workbench")
                    && name.ends_with(".json")
                    && !name.starts_with("workbench-projects")
                    && !name.starts_with("workbench-terminal")
            })
            .collect();
        files.sort();
        assert!(files.len() > 10, "{files:?}");
        // block -> (cards by layout, cards by `asks`)
        let mut seen: BTreeMap<Block, (BTreeSet<String>, BTreeSet<String>)> = BTreeMap::new();
        let mut areas_seen = 0;
        for f in &files {
            let v: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(f).unwrap()).unwrap();
            let mut all = Vec::new();
            areas(&v, &mut all);
            for area in all {
                areas_seen += 1;
                let name = f.file_name().unwrap().to_string_lossy().into_owned();
                let before = cards(&area, false);
                let after = cards(&area, true);
                // Whatever asks is a card the layout rule found too (nothing new becomes one),
                // and what the layout rule found and `asks` leaves out is a block the audit
                // decided is plain.
                for id in &after {
                    assert!(before.contains(id), "{name}: {id} asks but has no buttons");
                }
                for c in &area.children {
                    let b = block(c);
                    let (l, a) = seen.entry(b).or_default();
                    if before.contains(&c.id) {
                        l.insert(format!("{name}:{}", c.id));
                    }
                    if after.contains(&c.id) {
                        a.insert(format!("{name}:{}", c.id));
                    }
                    if b == Block::Approval {
                        // A waiting approval is a card either way; an answered one is neither.
                        assert_eq!(
                            before.contains(&c.id),
                            after.contains(&c.id),
                            "{name}: {}",
                            c.id
                        );
                    } else {
                        assert!(!after.contains(&c.id), "{name}: {} is plain", c.id);
                    }
                }
            }
        }
        assert!(areas_seen > 100, "{areas_seen} follow_end areas");
        for (b, (layout, asks)) in &seen {
            eprintln!("{b:?}: layout {} asks {}", layout.len(), asks.len());
            for id in layout {
                eprintln!(
                    "    {id} {}",
                    if asks.contains(id) { "asks" } else { "plain" }
                );
            }
        }
        let count = |b: Block| seen.get(&b).map_or((0, 0), |(l, a)| (l.len(), a.len()));
        // Expected diff: the approvals stay cards; the failed lines and the notice are plain.
        let (l, a) = count(Block::Approval);
        assert!(l > 0 && l == a, "approvals: {l} {a}");
        for b in [Block::Failed, Block::Notice] {
            let (l, a) = count(b);
            assert!(l > 0 && a == 0, "{b:?}: {l} {a}");
        }
        // The pictures keep the row of buttons in a column of their own (`-acts`): not a card by
        // either rule, whatever the hub's copy of the manifest says.
        assert_eq!(count(Block::Picture), (0, 0));
        assert_eq!(count(Block::Other), (0, 0), "{:?}", seen.get(&Block::Other));
    }
}
