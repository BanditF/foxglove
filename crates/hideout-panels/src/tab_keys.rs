// SPDX-License-Identifier: MIT
//! `keys` on `tabs` (§5.2, v1.35): **Alt+1** to **Alt+9** show that child while the focus is in
//! the page, and the child's first control takes it. The keys are not the page's while a dialog,
//! a menu or a list is open, or while something outside the page has the focus. Only **Alt**
//! alone counts: **AltGr** types characters and arrives as **Ctrl+Alt**.

use crate::model::{ChildPage, PanelHost, PanelKey, PanelState};
use egui::{Context, Event, Id, Key, LayerId, Modifiers, Rect, Ui};
use hideout_contract::panel::Node;
use serde_json::Value;

pub(crate) const KEYS: [Key; 9] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];

/// The panel's `tabs` with `keys`, if it has one.
fn keyed(tree: &Node) -> Option<&Node> {
    let mut stack = vec![tree];
    while let Some(n) = stack.pop() {
        if n.kind == "tabs" && n.props.get("keys") == Some(&Value::Bool(true)) {
            return Some(n);
        }
        stack.extend(n.children.iter());
    }
    None
}

/// Whether the widget `id` was drawn in `page` on `layer`.
fn inside(ctx: &Context, id: Id, layer: LayerId, page: Rect) -> bool {
    ctx.read_response(id)
        .is_some_and(|r| r.layer_id == layer && page.contains(r.rect.center()))
}

/// Takes the first **Alt+N** for one of `count` tabs out of the input, with the character the
/// same press typed.
fn take(ctx: &Context, count: usize) -> Option<usize> {
    let alone = |m: &Modifiers| m.alt && !m.ctrl && !m.shift && !m.command && !m.mac_cmd;
    ctx.input_mut(|input| {
        let events = &mut input.events;
        let (at, n) = events.iter().enumerate().find_map(|(at, e)| match e {
            Event::Key {
                key,
                physical_key,
                pressed: true,
                modifiers,
                ..
            } if alone(modifiers) => {
                // The physical key too: some layouts need Shift for the digits.
                let among = |k: &Key| KEYS.iter().take(count).position(|n| n == k);
                among(key)
                    .or_else(|| physical_key.as_ref().and_then(among))
                    .map(|n| (at, n))
            }
            _ => None,
        })?;
        events.remove(at);
        if matches!(events.get(at), Some(Event::Text(_))) {
            events.remove(at);
        }
        Some(n)
    })
}

/// Before the page draws into `page`: asks for the tab **Alt+N** names.
pub(crate) fn before(host: &mut PanelHost, ui: &Ui, key: &PanelKey, page: Rect) {
    let Some(panel) = host.panel(key) else {
        return;
    };
    if !ui.is_enabled()
        || panel.state != PanelState::Live
        || panel.child.as_ref().is_some_and(ChildPage::bare)
    {
        return;
    }
    let Some((tabs, count)) = keyed(&panel.tree).map(|t| (t.id.clone(), t.children.len())) else {
        return;
    };
    let ctx = ui.ctx();
    // The hub draws its dialogs after the page: this is the one of the last frame.
    if ctx.memory(|m| m.top_modal_layer().is_some()) || egui::Popup::is_any_open(ctx) {
        return;
    }
    let ours = match ctx.memory(|m| m.focused()) {
        None => true,
        Some(id) => {
            host.view(key).is_some_and(|v| v.page_focus == Some(id))
                || inside(ctx, id, ui.layer_id(), page)
        }
    };
    if !ours {
        return;
    }
    let Some(n) = take(ctx, count) else {
        return;
    };
    if let Some((panel, view, ..)) = host.parts(key) {
        view.show(&panel.tree, &tabs);
        view.tab_key = Some((tabs, n));
        ctx.request_repaint();
    }
}

/// After the page drew into `page` on `layer`: remembers the focus when it is in the page.
pub(crate) fn after(
    host: &mut PanelHost,
    ctx: &Context,
    key: &PanelKey,
    layer: LayerId,
    page: Rect,
) {
    if host.panel(key).and_then(|p| keyed(&p.tree)).is_none() {
        return;
    }
    let focused = ctx.memory(|m| m.focused());
    let view = host.view_mut(key);
    view.tab_key = None;
    view.page_focus =
        focused.filter(|id| view.page_focus == Some(*id) || inside(ctx, *id, layer, page));
}
