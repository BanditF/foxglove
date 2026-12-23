// SPDX-License-Identifier: MIT
//! A page laid out as a `split` (§5.2, v1.34): two panes that fill the page and scroll on their
//! own, the handle between them and the hub's hide button. Below [`NARROW`] one pane shows at a
//! time, with a switch named by the panes' titles. The share, whether the second pane is hidden
//! and where each pane is scrolled are view state (§5.6), by node id.

use crate::model::{Interaction, PanelHost, PanelKey};
use crate::render::{self, DrawReport};
use crate::view::ViewState;
use egui::{Align, Key, Layout, Rect, Sense, Ui, UiBuilder, Vec2};
use hideout_contract::module::clean_line;
use hideout_contract::panel::{
    page_split, Node, SPLIT_HIDE_CHARS, SPLIT_RATIO, SPLIT_RATIO_DEFAULT,
};
use serde_json::Value;

/// A page narrower than this shows one pane at a time (logical px).
pub const NARROW: f32 = 720.0;
/// The least width of the first pane beside the second.
pub const FIRST_MIN: f32 = 420.0;
/// The least width of the second pane beside the first.
const SIDE_MIN: f32 = 240.0;
/// The width of the handle between them.
const HANDLE: f32 = 8.0;
/// How far one arrow key moves the handle (a share of the page).
const STEP: f64 = 0.05;

/// What the user did to one `split`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SplitView {
    /// The first pane's share, once the user moved the handle.
    pub ratio: Option<f64>,
    /// The second pane is hidden.
    pub hidden: bool,
    /// The pane on screen while the page is narrow.
    pub shown: usize,
}

/// What a draw needs of the split, apart from the tree.
struct Split {
    id: String,
    /// The page tree's id.
    root: String,
    ratio: f64,
    name: String,
    hide: String,
    panes: [(String, String); 2],
    follow: bool,
}

fn words(n: &Node, key: &str, max: usize) -> Option<String> {
    n.props
        .get(key)
        .and_then(Value::as_str)
        .and_then(|s| clean_line(s, max))
}

fn read(tree: &Node) -> Option<Split> {
    let split = page_split(tree)?;
    let [first, second] = &split.children[..] else {
        return None;
    };
    let pane = |n: &Node, other: &str| {
        let title = words(n, "title", 40).or_else(|| words(n, "label", 40));
        (n.id.clone(), title.unwrap_or_else(|| other.to_string()))
    };
    let hide = words(split, "hide", SPLIT_HIDE_CHARS).unwrap_or_else(|| "side panes".into());
    Some(Split {
        id: split.id.clone(),
        root: tree.id.clone(),
        ratio: split
            .props
            .get("ratio")
            .and_then(Value::as_f64)
            .unwrap_or(SPLIT_RATIO_DEFAULT),
        name: words(split, "name", 80).unwrap_or_else(|| "Resize side panes".into()),
        hide,
        panes: [pane(first, "Main"), pane(second, "Side")],
        follow: [tree, split, first].into_iter().any(render::follows_end),
    })
}

/// Whether the page `key` is laid out as a split.
pub(crate) fn is_split(host: &PanelHost, key: &PanelKey) -> bool {
    host.panel(key).is_some_and(|p| read(&p.tree).is_some())
}

/// Puts the pane that holds a node the page is about to show (a button's `opens`, the `home`
/// field, the `tabs` **Alt+N** asked) on screen.
fn reveal(view: &mut ViewState, tree: &Node, split: &Split) {
    let target = view
        .focus
        .as_deref()
        .or(view.go_home.as_deref())
        .or(view.tab_key.as_ref().map(|(tabs, _)| tabs.as_str()));
    let Some(target) = target else {
        return;
    };
    let pane = if target == crate::sections::SETTINGS_ID {
        Some(1)
    } else {
        page_split(tree).and_then(|s| {
            s.children
                .iter()
                .position(|c| crate::view::ids(c).contains(target))
        })
    };
    if let Some(i) = pane {
        let state = view.split.entry(split.id.clone()).or_default();
        state.shown = i;
        if i == 1 {
            state.hidden = false;
        }
    }
}

/// A child `Ui` for `rect`, the same one for a pane in every layout.
fn region(ui: &mut Ui, rect: Rect, salt: &str) -> Ui {
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(("hideout.split", salt))
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child
}

/// Pane `i` in its own scroll area. The hub's Keys and Settings (§4.7) follow the second pane.
fn pane(
    host: &mut PanelHost,
    ui: &mut Ui,
    key: &PanelKey,
    split: &Split,
    i: usize,
    report: &mut DrawReport,
) {
    let id = &split.panes[i].0;
    let follow = i == 0 && split.follow;
    let kept = host
        .view(key)
        .filter(|v| v.restore && !(follow && v.at_end))
        .and_then(|v| v.panes.get(id));
    let area = egui::ScrollArea::vertical()
        .id_salt((render::node_salt(key, id), "pane"))
        .auto_shrink([false, false])
        .max_height(ui.available_height());
    let mut area = render::placed(area, kept, follow);
    if follow {
        let marked = crate::card::marks_cards(host.manifest(&key.module).map(|m| m.hub.as_str()));
        let pending = host
            .panel(key)
            .and_then(|p| page_split(&p.tree))
            .and_then(|s| s.children.get(i))
            .map(|a| crate::card::cards(a, marked))
            .unwrap_or_default();
        area = render::before_cards(host.view_mut(key), pending, area);
    }
    let output = area.show(ui, |ui| {
        let top = ui.max_rect().top();
        let drawn = render::pane_body(host, ui, key, i);
        if i == 1 {
            crate::sections::page_sections_ui(host, ui, key);
        }
        if follow {
            render::to_end(host, ui, key);
        }
        (top, drawn)
    });
    let view = host.view_mut(key);
    if follow {
        render::after_cards(ui, view, &output);
    }
    render::keep_place(ui, &mut view.panes, &mut view.at_end, id, follow, &output);
    report.merge(output.inner.1);
}

/// Pane `i` is off screen while the page is in sight (hidden, or the narrow switch is on the
/// other one): each of its `tabs` with `report` that told its tab sends an empty one, once, and
/// tells the tab again when it is drawn.
fn off_screen(host: &mut PanelHost, ui: &Ui, key: &PanelKey, i: usize) {
    if !ui.is_enabled() || !host.view(key).is_some_and(|v| v.on_screen) {
        return;
    }
    let pane = host
        .panel(key)
        .and_then(|p| page_split(&p.tree))
        .and_then(|s| s.children.get(i));
    let mut stack: Vec<&Node> = pane.into_iter().collect();
    let mut tabs = Vec::new();
    while let Some(n) = stack.pop() {
        if n.kind == "tabs" {
            tabs.push(n.id.clone());
        }
        stack.extend(n.children.iter());
    }
    for node in tabs {
        if host.view_mut(key).reported.remove(&node).is_none() {
            continue;
        }
        host.emit(Interaction {
            key: key.clone(),
            node,
            kind: "tab".to_string(),
            value: Value::String(String::new()),
            optimistic: false,
        });
    }
}

/// The handle between the panes: dragged, or moved by the arrow keys while it has the focus.
/// Returns the share the user asked for.
fn handle(
    ui: &mut Ui,
    key: &PanelKey,
    split: &Split,
    rect: Rect,
    page: Rect,
    share: f64,
) -> Option<f64> {
    let id = render::node_salt(key, &split.id).with("handle");
    let r = ui.interact(rect, id, Sense::click_and_drag());
    let (low, high) = SPLIT_RATIO;
    let room = (page.width() - HANDLE).max(1.0);
    // The shares that keep both panes at their least widths.
    let low = low.max(f64::from(FIRST_MIN / room)).min(high);
    let high = high.min(f64::from((room - SIDE_MIN) / room)).max(low);
    let mut asked = None;
    if r.clicked() || r.drag_started() {
        r.request_focus();
    }
    if r.dragged() {
        if let Some(at) = r.interact_pointer_pos() {
            let to = f64::from((at.x - page.left() - HANDLE / 2.0) / room);
            asked = Some(to.clamp(low, high));
        }
    }
    if r.has_focus() {
        let filter = egui::EventFilter {
            horizontal_arrows: true,
            ..Default::default()
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
        let steps = ui.input(|i| {
            i.num_presses(Key::ArrowRight) as i32 - i.num_presses(Key::ArrowLeft) as i32
        });
        if steps != 0 {
            let to = share.clamp(low, high) + STEP * f64::from(steps);
            asked = Some(to.clamp(low, high));
        }
    }
    let percent = (share * 100.0).round();
    ui.ctx().accesskit_node_builder(id, |a| {
        a.set_role(egui::accesskit::Role::Splitter);
        a.set_label(split.name.as_str());
        a.set_numeric_value(percent);
        a.set_min_numeric_value(SPLIT_RATIO.0 * 100.0);
        a.set_max_numeric_value(SPLIT_RATIO.1 * 100.0);
    });
    let active = r.hovered() || r.dragged() || r.has_focus();
    let stroke = if active {
        egui::Stroke::new(3.0_f32, ui.visuals().selection.bg_fill)
    } else {
        ui.visuals().widgets.noninteractive.bg_stroke
    };
    ui.painter().vline(rect.center().x, rect.y_range(), stroke);
    if r.hovered() || r.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    asked
}

/// The hub's hide or show button, at the right of `strip`. True when pressed.
fn toggle(ui: &mut Ui, strip: Rect, label: &str, rects_id: &str, report: &mut DrawReport) -> bool {
    let mut child = region(ui, strip, "toggle");
    let r = child
        .with_layout(Layout::right_to_left(Align::Min), |ui| ui.button(label))
        .inner;
    report.rects.insert(rects_id.to_string(), r.rect);
    r.clicked()
}

/// Draws the split page `key` into all the room `ui` has left.
pub(crate) fn page(host: &mut PanelHost, ui: &mut Ui, key: &PanelKey) -> DrawReport {
    let mut report = DrawReport::default();
    let Some(split) = host.panel(key).and_then(|p| read(&p.tree)) else {
        return report;
    };
    if let Some((panel, view, ..)) = host.parts(key) {
        view.take_here(&panel.tree);
        reveal(view, &panel.tree, &split);
    }
    let mut state = host
        .view(key)
        .and_then(|v| v.split.get(&split.id))
        .copied()
        .unwrap_or_default();
    let free = ui.available_rect_before_wrap();
    let height = if free.height().is_finite() {
        free.height().max(120.0)
    } else {
        480.0
    };
    let page = Rect::from_min_size(free.min, Vec2::new(free.width(), height));
    report.rects.insert(split.id.clone(), page);
    let strip_height = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
    let below = |r: Rect| Rect::from_min_max(r.min + Vec2::new(0.0, strip_height), r.max);
    let strip = |r: Rect| Rect::from_min_size(r.min, Vec2::new(r.width(), strip_height));
    let mut changed = false;
    if page.width() < NARROW {
        let shown = state.shown.min(1);
        let mut switch = region(ui, strip(page), "switch");
        switch.horizontal(|ui| {
            crate::render::plain_rows(ui);
            for (i, (id, title)) in split.panes.iter().enumerate() {
                let r = ui.selectable_label(i == shown, title);
                crate::render::row_ring(ui, &r, i == shown);
                report.rects.insert(format!("{}#{id}", split.id), r.rect);
                if r.clicked() && i != shown {
                    state.shown = i;
                    changed = true;
                    ui.ctx().request_repaint();
                }
            }
        });
        let salt = ["first", "second"][shown];
        let mut body = region(ui, below(page), salt);
        pane(host, &mut body, key, &split, shown, &mut report);
        off_screen(host, ui, key, 1 - shown);
    } else if state.hidden {
        let mut first = region(ui, below(page), "first");
        pane(host, &mut first, key, &split, 0, &mut report);
        off_screen(host, ui, key, 1);
        let label = format!("Show {}", split.hide);
        if toggle(
            ui,
            strip(page),
            &label,
            &format!("{}#show", split.id),
            &mut report,
        ) {
            state.hidden = false;
            changed = true;
            ui.ctx().request_repaint();
        }
    } else {
        let room = page.width() - HANDLE;
        let wanted = state.ratio.unwrap_or(split.ratio) as f32;
        let wide = (wanted * room).clamp(FIRST_MIN, room - SIDE_MIN);
        let left = Rect::from_min_size(page.min, Vec2::new(wide, height));
        let bar = Rect::from_min_size(left.right_top(), Vec2::new(HANDLE, height));
        let side = Rect::from_min_max(bar.right_top(), page.max);
        let mut first = region(ui, left, "first");
        pane(host, &mut first, key, &split, 0, &mut report);
        report.rects.insert(format!("{}#handle", split.id), bar);
        if let Some(to) = handle(ui, key, &split, bar, page, f64::from(wide / room)) {
            state.ratio = Some(to);
            changed = true;
            ui.ctx().request_repaint();
        }
        let label = format!("Hide {}", split.hide);
        if toggle(
            ui,
            strip(side),
            &label,
            &format!("{}#hide", split.id),
            &mut report,
        ) {
            state.hidden = true;
            state.shown = 0;
            changed = true;
            ui.ctx().request_repaint();
        }
        let mut second = region(ui, below(side), "second");
        pane(host, &mut second, key, &split, 1, &mut report);
    }
    let view = host.view_mut(key);
    if changed {
        view.split.insert(split.id.clone(), state);
    }
    view.restore = false;
    view.compose = false;
    // A `page#<node>` that names the split or the page itself has nothing to scroll to.
    if view
        .focus
        .as_deref()
        .is_some_and(|f| f == split.id || f == split.root)
    {
        view.focus = None;
    }
    ui.allocate_rect(page, Sense::hover());
    report
}
