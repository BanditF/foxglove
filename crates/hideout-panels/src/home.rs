// SPDX-License-Identifier: MIT
//! `home` on a `text_input` (§5.2, v1.34): **Esc** with the focus in the page, but not in a
//! field, moves it to that field. egui drops the focus on Esc before anything draws, so the page
//! keeps what the focus was on at its last draw. A dialog (a modal layer) keeps its own Esc and
//! focus.

use crate::model::{PanelHost, PanelKey};
use egui::{Context, Id, Key, LayerId, Modifiers, Rect};
use hideout_contract::panel::Node;
use serde_json::Value;

/// The page's `home` field, if it has one.
fn field(tree: &Node) -> Option<&str> {
    let mut stack = vec![tree];
    while let Some(n) = stack.pop() {
        if n.kind == "text_input" && n.props.get("home") == Some(&Value::Bool(true)) {
            return Some(&n.id);
        }
        stack.extend(n.children.iter());
    }
    None
}

/// Before the page draws: asks for the `home` field when Esc was pressed for this page.
pub(crate) fn before(host: &mut PanelHost, ctx: &Context, key: &PanelKey) {
    let Some(home) = host
        .panel(key)
        .and_then(|p| field(&p.tree))
        .map(String::from)
    else {
        return;
    };
    // A dialog takes Esc, and so does an open menu or list, to close.
    if dialog_up(ctx)
        || egui::Popup::is_any_open(ctx)
        || !host.view(key).is_some_and(|v| v.esc_goes_home)
    {
        return;
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        host.view_mut(key).go_home = Some(home);
        ctx.request_repaint();
    }
}

/// Whether a dialog was up at the last frame; the hub draws its dialogs after the page.
fn dialog_up(ctx: &Context) -> bool {
    ctx.memory(|m| m.top_modal_layer().is_some())
}

/// After the page drew into `page` on `layer`: whether the next Esc is the page's. It is not
/// while a text field or a dialog has the focus, or something outside the page.
pub(crate) fn after(
    host: &mut PanelHost,
    ctx: &Context,
    key: &PanelKey,
    layer: LayerId,
    page: Rect,
) {
    if host.panel(key).and_then(|p| field(&p.tree)).is_none() {
        return;
    }
    let focused: Option<Id> = ctx.memory(|m| m.focused());
    let ours = match focused {
        None => !dialog_up(ctx),
        Some(id) => {
            egui::TextEdit::load_state(ctx, id).is_none()
                && ctx
                    .read_response(id)
                    .is_some_and(|r| r.layer_id == layer && page.contains(r.rect.center()))
        }
    };
    let view = host.view_mut(key);
    view.esc_goes_home = ours;
    view.go_home = None;
}
