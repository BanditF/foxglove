// SPDX-License-Identifier: MIT
//! A card that asks, in a `follow_end` area (v1.33): a `column` there with a row of buttons of
//! its own, such as an approval. Following the end would open a long one at its buttons with its
//! start scrolled off, so a newly shown card that the end would cut shows its start first. When
//! it is answered the area follows the end again, unless the user has scrolled back past it.
//! While the user types in a field of the area, the move waits. Away from its end the area offers
//! "Jump to latest".

use hideout_contract::panel::Node;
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

/// The cards among the children of a following area's node, by id.
pub(crate) fn cards(area: &Node) -> Vec<String> {
    area.children
        .iter()
        .filter(|c| has_buttons(c))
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

/// Whether the keyboard is in a text field of the area's content.
fn typing(ui: &egui::Ui, drawn: &Drawn) -> bool {
    let ctx = ui.ctx();
    ctx.memory(|m| m.focused()).is_some_and(|id| {
        egui::TextEdit::load_state(ctx, id).is_some()
            && ctx.read_response(id).is_some_and(|r| {
                let at = r.rect.center();
                r.layer_id == ui.layer_id()
                    && drawn.view.x_range().contains(at.x)
                    && (drawn.top..=drawn.top + drawn.content).contains(&at.y)
            })
    })
}

/// "Jump to latest" over the bottom edge of an area that is away from its end, in the words a
/// stream uses (UX17).
fn latest(ui: &mut egui::Ui, cards: &mut Cards, drawn: &Drawn) {
    if drawn.content - drawn.offset - drawn.view.height() <= 4.0 {
        return;
    }
    let fill = ui.visuals().window_fill;
    let edge = ui.visuals().widgets.noninteractive.bg_stroke;
    let place = egui::UiBuilder::new()
        .id_salt(("hideout.latest", drawn.area))
        .max_rect(drawn.view.shrink(4.0))
        .layout(egui::Layout::bottom_up(egui::Align::Center));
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
    // A move would take the field being typed in off screen, or a control from under a pressed
    // pointer: the card waits, unseen, until the user leaves it.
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
            first = Some(id.clone());
        }
    }
    if let Some(id) = first.filter(|_| !asked) {
        cards.seen.insert(id.clone());
        cards.show = Some(id);
        cards.reading = None;
        ctx.request_repaint();
    }
}
