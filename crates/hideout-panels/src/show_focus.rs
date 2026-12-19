// SPDX-License-Identifier: MIT
//! `focus_on_show` (§5.2, v1.54, #2059): a node that appears is announced politely, and takes
//! the keyboard focus only when the keyboard is free. The target is always words (a `live` value
//! or a one-line `markdown` heading), never a control, and nothing is ever pressed.
//!
//! - [`Show`]: what one panel's view state keeps: which ids its last tree had, the arrivals not
//!   drawn yet, the node the hub last put the focus on and the limits ([`Budget`]).
//! - [`gate`]: whether an arrival moves the focus and is announced.
//! - [`watch`]: whether the last input of a window was a key or a pointer.

use crate::view::{ids, ViewState};
use egui::{Context, Event, Id, Pos2, RichText, Sense, Ui, ViewportId};
use hideout_contract::panel::Node;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Seconds between two moves of the focus in one panel.
const MOVE_EVERY: f64 = 10.0;
/// Moves in one panel until the user's next own key or click in it.
const MOVES_PER_INPUT: u32 = 3;
/// Seconds between two announcements in one panel.
const SAY_EVERY: f64 = 5.0;
/// Nodes of one draw that share an announcement: the one that takes the focus and one more.
const SAID_AT_ONCE: u8 = 2;
/// Seconds between two log lines about dropped moves and announcements of one panel.
const LOG_EVERY: f64 = 60.0;
/// The draws of an arrival in which the hub acts, the first included.
const DRAWS: u64 = 3;

/// A frame of one window.
type Frame = (ViewportId, u64);

fn frame(ctx: &Context) -> Frame {
    (ctx.viewport_id(), ctx.cumulative_frame_nr())
}

/// Whether the node asks for it. Anything but `true` does not.
pub(crate) fn asks(n: &Node) -> bool {
    n.props.get("focus_on_show") == Some(&Value::Bool(true))
}

/// The words of a `markdown` text that is one heading line, and its level (1 to 3). A heading
/// with no words is not one.
pub(crate) fn heading(text: &str) -> Option<(&str, usize)> {
    let mut lines = text.lines();
    let line = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    ["# ", "## ", "### "]
        .iter()
        .zip(1..)
        .find_map(|(mark, level)| Some((line.strip_prefix(mark)?, level)))
        .filter(|(words, _)| !words.trim().is_empty())
}

/// The limits of one panel. A move or an announcement over one is dropped, never kept.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Budget {
    moved_at: Option<f64>,
    /// Moves since the user's last key or click in the panel.
    moves: u32,
    said_at: Option<f64>,
    /// The frame of the last announcement, and how many nodes it covered.
    said_in: Option<(Frame, u8)>,
    dropped: u32,
    logged_at: Option<f64>,
}

impl Budget {
    fn take_move(&mut self, now: f64) -> bool {
        let ok =
            self.moves < MOVES_PER_INPUT && self.moved_at.is_none_or(|at| now - at >= MOVE_EVERY);
        if ok {
            self.moved_at = Some(now);
            self.moves += 1;
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
        ok
    }

    fn take_say(&mut self, now: f64, at: Frame) -> bool {
        if let Some((last, n)) = &mut self.said_in {
            if *last == at && *n < SAID_AT_ONCE {
                *n += 1;
                return true;
            }
        }
        let ok = self.said_at.is_none_or(|was| now - was >= SAY_EVERY);
        if ok {
            self.said_at = Some(now);
            self.said_in = Some((at, 1));
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
        ok
    }

    /// The count of drops to log, at most once a minute.
    fn drops_due(&mut self, now: f64) -> Option<u32> {
        if self.dropped == 0 || self.logged_at.is_some_and(|at| now - at < LOG_EVERY) {
            return None;
        }
        self.logged_at = Some(now);
        Some(std::mem::take(&mut self.dropped))
    }
}

/// What the hub knows when an arrival is drawn.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Gate {
    /// The panel is a page, on a window that has the system focus.
    pub front: bool,
    /// A dialog, menu or list is open.
    pub dialog: bool,
    /// The last input in the window was a key.
    pub key_last: bool,
    pub focused: Option<Id>,
    /// Where the hub last put the focus in this panel.
    pub placed: Option<Id>,
    /// The button of a `focus_after` that has not landed yet.
    pub pressed: Option<Id>,
    /// The focus is in a text field.
    pub field: bool,
}

impl Gate {
    /// The keyboard is free: nowhere, or still where the hub put it (or is about to move it
    /// from).
    fn parked(&self) -> bool {
        match self.focused {
            None => true,
            Some(id) => self.placed == Some(id) || self.pressed == Some(id),
        }
    }
}

/// What to do with an arrival.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Verdict {
    pub moves: bool,
    pub says: bool,
}

pub(crate) fn gate(g: &Gate, budget: &mut Budget, now: f64, at: (ViewportId, u64)) -> Verdict {
    let free = g.front && !g.dialog && g.key_last && !g.field && g.parked();
    Verdict {
        moves: free && budget.take_move(now),
        says: budget.take_say(now, at),
    }
}

/// The heading or status line that arrived: announced by its live region, or not (a limit, or
/// the focus says it).
#[derive(Clone, Debug, PartialEq)]
struct Said {
    words: String,
    said: bool,
    at: Frame,
}

/// What one panel keeps for `focus_on_show`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Show {
    /// The ids of the last tree of this hub run; `None` before the first.
    seen: Option<HashSet<String>>,
    /// What `insert`s of applied patches brought since that tree.
    inserted: HashSet<String>,
    /// Asking nodes that appeared, with the frame of the panel's first draw since.
    arrivals: HashMap<String, Option<Frame>>,
    /// The panel's last draw.
    drawn: Option<Frame>,
    said: HashMap<String, Said>,
    pub placed: Option<Id>,
    /// The button of the last `focus_after`.
    pub pressed: Option<Id>,
    budget: Budget,
}

impl Show {
    pub(crate) fn inserted(&mut self, sub: &Node) {
        self.inserted
            .extend(ids(sub).into_iter().map(str::to_string));
    }

    /// The panel's tree is now `tree`. Its asking nodes that the last one did not have, or that
    /// were inserted again, appeared; they are kept only when the panel is `in_sight`.
    pub(crate) fn tree(&mut self, tree: &Node, in_sight: bool) {
        let inserted = std::mem::take(&mut self.inserted);
        let now = ids(tree);
        self.arrivals.retain(|id, _| now.contains(id.as_str()));
        self.said.retain(|id, _| now.contains(id.as_str()));
        if let Some(seen) = &self.seen {
            let mut stack = vec![tree];
            while let Some(n) = stack.pop() {
                stack.extend(n.children.iter());
                if asks(n) && (!seen.contains(&n.id) || inserted.contains(&n.id)) {
                    self.said.remove(&n.id);
                    if in_sight {
                        self.arrivals.insert(n.id.clone(), None);
                    }
                }
            }
        }
        self.seen = Some(now.into_iter().map(str::to_string).collect());
    }

    /// The next tree is a first one: a page the user opens.
    pub(crate) fn forget_tree(&mut self) {
        self.seen = None;
        self.arrivals.clear();
        self.said.clear();
    }

    /// The panel left the screen: what has not been drawn is never acted on.
    pub(crate) fn hidden(&mut self) {
        self.arrivals.clear();
    }

    /// At the start of a draw of the panel: arrivals that were not on screen, or whose draws
    /// have passed, are dropped.
    fn drawn(&mut self, at: Frame) {
        let on_screen = self
            .drawn
            .is_some_and(|(v, n)| v == at.0 && n.saturating_add(1) >= at.1);
        self.arrivals.retain(|_, first| match first {
            None => {
                *first = Some(at);
                on_screen
            }
            Some((v, n)) => *v == at.0 && at.1 < n.saturating_add(DRAWS),
        });
        self.drawn = Some(at);
    }

    /// Whether the node `id` is drawn for the first time since it appeared.
    pub(crate) fn take(&mut self, id: &str) -> bool {
        !self.arrivals.is_empty() && self.arrivals.remove(id).is_some()
    }
}

/// What a window's last input was.
#[derive(Clone, Copy, Debug, Default)]
struct Input {
    key_last: bool,
    /// The frame of the last key the user pressed (a held key's repeats are not one).
    key_at: Option<u64>,
    /// The frame and place of the last click.
    click_at: Option<(u64, Pos2)>,
}

fn input_id(window: ViewportId) -> Id {
    Id::new(("hideout.last_input", window))
}

fn record(ctx: &Context) {
    let (window, now) = frame(ctx);
    let mut input: Input = ctx.data(|d| d.get_temp(input_id(window)).unwrap_or_default());
    ctx.input(|i| {
        for event in &i.events {
            match event {
                Event::Key {
                    pressed: true,
                    repeat,
                    ..
                } => {
                    input.key_last = true;
                    if !repeat {
                        input.key_at = Some(now);
                    }
                }
                Event::Text(_) => input.key_last = true,
                Event::PointerButton {
                    pos, pressed: true, ..
                } => {
                    input.key_last = false;
                    input.click_at = Some((now, *pos));
                }
                Event::MouseWheel { .. } | Event::Touch { .. } => input.key_last = false,
                _ => {}
            }
        }
    });
    ctx.data_mut(|d| d.insert_temp(input_id(window), input));
}

/// Watches the input of every window of `ctx`, from the first panel drawn: keys that the hub
/// takes before a page draws count too.
fn watch(ctx: &Context) {
    let id = Id::new("hideout.input_watch");
    if ctx.data(|d| d.get_temp::<bool>(id)).is_none() {
        ctx.data_mut(|d| d.insert_temp(id, true));
        ctx.on_begin_pass("hideout.last_input", Arc::new(record));
        record(ctx);
    }
}

fn last_input(ctx: &Context) -> Input {
    ctx.data(|d| d.get_temp(input_id(ctx.viewport_id())).unwrap_or_default())
}

/// Before a panel's tree draws: the user's own key or click in it gives it its moves back.
pub(crate) fn before(view: &mut ViewState, ui: &Ui) {
    let ctx = ui.ctx();
    watch(ctx);
    let at = frame(ctx);
    let input = last_input(ctx);
    let inside = |pos: Pos2| ui.clip_rect().contains(pos);
    // Tab moves the focus at the end of its frame: the key counts in the next one too.
    let key = input.key_at.is_some_and(|n| n.saturating_add(1) >= at.1)
        && ctx
            .memory(|m| m.focused())
            .and_then(|id| ctx.read_response(id))
            .is_some_and(|r| r.layer_id == ui.layer_id() && inside(r.rect.center()));
    let click = input.click_at.is_some_and(|(n, pos)| {
        n == at.1 && inside(pos) && ctx.layer_id_at(pos) == Some(ui.layer_id())
    });
    if key || click {
        view.show.budget.moves = 0;
    }
    view.show.drawn(at);
}

/// After a panel's tree drew: a focus that left the node the hub put it on is the user's.
pub(crate) fn after(view: &mut ViewState, ctx: &Context, panel: &str) {
    if view.show.placed.is_some() && ctx.memory(|m| m.focused()) != view.show.placed {
        view.show.placed = None;
    }
    // Its draws pass even when nothing else asks for a frame.
    if !view.show.arrivals.is_empty() {
        ctx.request_repaint();
    }
    let now = ctx.input(|i| i.time);
    if let Some(n) = view.show.budget.drops_due(now) {
        log::info!("{panel}: focus_on_show: {n} moves or announcements over the limit dropped");
    }
}

/// The first draw of an arrival, `response` being its words: moves the focus to them when the
/// gate lets it.
pub(crate) fn arrive(
    view: &mut ViewState,
    ui: &Ui,
    response: &egui::Response,
    id: &str,
    words: &str,
    page: bool,
) {
    let ctx = ui.ctx();
    let at = frame(ctx);
    let focused = ctx.memory(|m| m.focused());
    let g = Gate {
        front: page && ui.input(|i| i.focused),
        dialog: ctx.memory(|m| m.top_modal_layer().is_some()) || egui::Popup::is_any_open(ctx),
        key_last: last_input(ctx).key_last,
        focused,
        placed: view.show.placed,
        pressed: view.show.pressed.filter(|_| view.refocus.is_some()),
        field: focused.is_some_and(|f| egui::TextEdit::load_state(ctx, f).is_some()),
    };
    let now = ui.input(|i| i.time);
    let verdict = gate(&g, &mut view.show.budget, now, at);
    if verdict.moves {
        response.request_focus();
        view.show.placed = Some(response.id);
        // It wins over a `focus_after` still on its way.
        view.refocus = None;
        ctx.request_repaint();
    }
    view.show.said.insert(
        id.to_string(),
        Said {
            words: words.to_string(),
            // The focus says the words: a live region too would have them read twice.
            said: verdict.says && !verdict.moves,
            at,
        },
    );
}

/// Whether a `live` value may be a live region this draw: not while it says the words of an
/// arrival that was over the limit or took the focus.
pub(crate) fn status_is_live(view: &mut ViewState, id: &str, words: &str) -> bool {
    match view.show.said.get(id) {
        Some(s) if !s.said && s.words == words => false,
        Some(_) => {
            view.show.said.remove(id);
            true
        }
        None => true,
    }
}

/// Whether a heading is a live region this draw: while it stays on screen with the words that
/// were announced. One that comes back into view, or changes, is not announced again.
pub(crate) fn heading_is_live(view: &mut ViewState, ctx: &Context, id: &str, words: &str) -> bool {
    let at = frame(ctx);
    match view.show.said.get_mut(id) {
        Some(s) if s.said && s.words == words && s.at.0 == at.0 && s.at.1 + 1 >= at.1 => {
            s.at = at;
            true
        }
        Some(_) => {
            view.show.said.remove(id);
            false
        }
        None => false,
    }
}

/// A one-line heading with `focus_on_show`, `(words, level, name)`: drawn as `markdown` draws
/// it, but it can hold the focus, and is announced when it appears.
pub(crate) fn heading_ui(
    view: &mut ViewState,
    ui: &mut Ui,
    id: &str,
    (words, level, name): (&str, usize, &str),
    fresh: bool,
    page: bool,
) {
    let text = if level == 1 {
        RichText::new(words).heading()
    } else {
        RichText::new(words).strong().size(16.0)
    };
    // Not selectable, so it has no click of its own for a key to press.
    let label = egui::Label::new(text)
        .selectable(false)
        .sense(Sense::focusable_noninteractive());
    let r = ui.add(label);
    if fresh {
        arrive(view, ui, &r, id, name, page);
    }
    crate::render::words_ring(ui, &r);
    let polite = heading_is_live(view, ui.ctx(), id, name);
    ui.ctx().accesskit_node_builder(r.id, |a| {
        a.set_role(egui::accesskit::Role::Heading);
        a.set_level(level);
        if polite {
            a.set_live(egui::accesskit::Live::Polite);
        }
        a.set_label(name);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: Frame = (ViewportId::ROOT, 1);

    fn free() -> Gate {
        Gate {
            front: true,
            dialog: false,
            key_last: true,
            focused: None,
            placed: None,
            pressed: None,
            field: false,
        }
    }

    #[test]
    fn the_focus_moves_only_when_every_condition_holds() {
        let (a, b) = (Id::new("a"), Id::new("b"));
        let moves = |g: Gate| gate(&g, &mut Budget::default(), 0.0, AT);
        assert!(moves(free()).moves);
        for parked in [(Some(a), Some(a), None), (Some(a), None, Some(a))] {
            let (focused, placed, pressed) = parked;
            let g = Gate {
                focused,
                placed,
                pressed,
                ..free()
            };
            assert!(moves(g).moves);
        }
        for g in [
            Gate {
                front: false,
                ..free()
            },
            Gate {
                dialog: true,
                ..free()
            },
            Gate {
                key_last: false,
                ..free()
            },
            Gate {
                field: true,
                ..free()
            },
            Gate {
                focused: Some(a),
                placed: Some(b),
                ..free()
            },
        ] {
            let v = moves(g);
            assert!(!v.moves && v.says, "{g:?}");
        }
    }

    #[test]
    fn the_limits_drop_and_log_once_a_minute() {
        let mut b = Budget::default();
        let at = |n| (ViewportId::ROOT, n);
        let v = |b: &mut Budget, now: f64| gate(&free(), b, now, at(now as u64));
        assert_eq!(
            v(&mut b, 0.0),
            Verdict {
                moves: true,
                says: true
            }
        );
        assert_eq!(v(&mut b, 4.0), Verdict::default());
        assert_eq!(
            v(&mut b, 5.0),
            Verdict {
                moves: false,
                says: true
            }
        );
        assert!(v(&mut b, 10.0).moves && v(&mut b, 20.0).moves);
        assert!(!v(&mut b, 30.0).moves);
        b.moves = 0;
        assert!(v(&mut b, 40.0).moves);
        assert!(b.drops_due(40.0).is_some());
        assert!(!v(&mut b, 41.0).says);
        assert_eq!(b.drops_due(41.0), None);
        assert_eq!(b.drops_due(100.0), Some(2));
    }

    #[test]
    fn a_draw_shares_one_announcement_between_two() {
        let mut b = Budget::default();
        assert!(b.take_say(0.0, AT) && b.take_say(0.0, AT));
        assert!(!b.take_say(0.0, AT));
    }

    #[test]
    fn a_heading_is_one_line() {
        assert_eq!(heading("# Ask?"), Some(("Ask?", 1)));
        assert_eq!(heading("## Ask?\r\n"), Some(("Ask?", 2)));
        assert_eq!(heading("### Ask?\n"), Some(("Ask?", 3)));
        for no in [
            "Ask?",
            "# Ask?\nmore",
            "#### Ask?",
            "",
            "- # Ask?",
            "# ",
            "##   ",
        ] {
            assert_eq!(heading(no), None, "{no:?}");
        }
    }
}
