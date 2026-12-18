// SPDX-License-Identifier: MIT
//! View state, kept by the hub per panel and keyed by node id (§5.6). It lives apart from the
//! tree, so a new registration of the same panel finds it again.

pub use crate::split::SplitView;
use hideout_contract::messages::{PatchOp, PatchOpKind};
use hideout_contract::panel::Node;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// What the user did to one panel that the module never sees.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewState {
    /// Scroll offset `[x, y]` of a scrolling node (the panel root, `list`, `table`, `log`).
    pub scroll: HashMap<String, [f32; 2]>,
    /// The selected child of a `tabs` node, by the child's id (so reordering keeps it).
    pub tab: HashMap<String, String>,
    /// Whether a `section` is open.
    pub open: HashMap<String, bool>,
    /// Text being typed in a `text_input`. A `secret` field's text never enters it (v1.31).
    pub text: HashMap<String, String>,
    /// What the user did to a `split` (v1.34), by its id.
    pub split: HashMap<String, SplitView>,
    /// Scroll offset `[x, y]` of each pane of a split page, by the pane's node id.
    pub panes: HashMap<String, [f32; 2]>,
    /// The `home` field (v1.34) that **Esc** asked for, until it is drawn.
    pub(crate) go_home: Option<String>,
    /// The next **Esc** is the page's: at its last draw no text field, and nothing outside it,
    /// had the focus.
    pub(crate) esc_goes_home: bool,
    /// How often the panel has come into sight; `tabs` with `report` (v1.34) tell each once.
    pub(crate) appeared: u64,
    /// The panel is in sight, by the last `ui.visibility`.
    pub(crate) on_screen: bool,
    /// The `appeared` each reporting `tabs` node last told, by its id.
    pub(crate) reported: HashMap<String, u64>,
    /// A `follow_end` page (v1.33) was at its end at the last draw: it opens at the new end,
    /// not at the kept offset.
    pub at_end: bool,
    /// The cards of the following area that wait for their buttons.
    pub(crate) cards: crate::card::Cards,
    /// Values the user set that wait for the module's answer to their `ui.event` (§5.3). Drawn
    /// in place of the tree's value; a refusal drops them.
    pub optimistic: HashMap<String, Value>,
    /// A `commit: "release"` slider held by the pointer: the value under it and the frame it was
    /// last seen held. Sent when the button comes up (v1.31).
    pub held: HashMap<String, (f64, u64)>,
    /// A node to bring into view on the next draw (a button's `opens = "page#<node>"`, v1.4);
    /// a `section` there opens. Cleared once drawn.
    pub focus: Option<String>,
    /// A node a button's `opens = "here#<node>"` asked for (v1.35): the next draw shows it, if
    /// the panel has it.
    pub(crate) here: Option<String>,
    /// The `tabs` with `keys` (v1.35), by id, and the child **Alt+N** asked for, until drawn.
    pub(crate) tab_key: Option<(String, usize)>,
    /// What had the focus in the page, at its last draw, so that **Alt+N** stays the page's when
    /// the focused widget is scrolled out of sight.
    pub(crate) page_focus: Option<egui::Id>,
    /// `focus` is new: the next draw selects the tabs and opens the sections that hold it, once
    /// (v1.32), so the user can leave them again.
    pub(crate) reveal: bool,
    /// A `text_input` whose text the hub gave back after a refused send (v1.32): its caret goes
    /// to the end at its next draw.
    pub(crate) caret_end: HashSet<String>,
    /// The page is one New just made (§5.10): its next draw focuses the field that sends.
    pub(crate) compose: bool,
    /// A `value` node that takes the keyboard focus at its next draw (a button's `focus_after`,
    /// pressed: the button is gone, so a screen reader lands on the line that says what happened).
    pub refocus: Option<String>,
    /// The frame `refocus` was asked in: a line that is not drawn within a few frames drops it.
    pub refocus_frame: u64,
    /// `focus_on_show` (v1.54): what appeared, where the hub put the focus, and the limits.
    pub(crate) show: crate::show_focus::Show,
    /// The `launch` entry whose cold button holds the keyboard focus (the hub-made page, v1.30).
    pub cold_focus: Option<String>,
    /// The entry whose button in the app's own page takes the focus when it replaces the cold
    /// page; dropped after a few frames when the app has no such button.
    pub handover: Option<String>,
    /// The frame `handover` was first seen at a draw (0: not yet).
    pub handover_frame: u64,
    /// Set when the panel was (re)built: the next draw pushes the scroll offsets back into egui.
    pub(crate) restore: bool,
    /// Which arrival of a node this is, by id; part of a button's egui id, so that the focus on
    /// a button that left is never found on one that came after it.
    born: HashMap<String, u64>,
    /// The last number `born` gave out.
    births: u64,
}

impl ViewState {
    /// Drops the state of nodes that are no longer in `tree`, so it cannot grow without bound
    /// over many registrations. Optimistic values are dropped too: a new tree is the module's word.
    pub(crate) fn rebuilt(&mut self, tree: &Node) {
        let ids = ids(tree);
        self.scroll.retain(|k, _| ids.contains(k.as_str()));
        self.tab.retain(|k, _| ids.contains(k.as_str()));
        self.open.retain(|k, _| ids.contains(k.as_str()));
        let secret = crate::secret::secret_ids(tree);
        self.text
            .retain(|k, _| ids.contains(k.as_str()) && !secret.contains(k.as_str()));
        self.held.retain(|k, _| ids.contains(k.as_str()));
        self.split.retain(|k, _| ids.contains(k.as_str()));
        self.panes.retain(|k, _| ids.contains(k.as_str()));
        self.reported.retain(|k, _| ids.contains(k.as_str()));
        self.cards.retain(&ids);
        self.forget_born(&ids);
        self.optimistic.clear();
        self.restore = true;
    }

    /// Which arrival of the node `id` the tree holds.
    pub(crate) fn born(&self, id: &str) -> u64 {
        self.born.get(id).copied().unwrap_or(0)
    }

    /// Forgets the arrivals of nodes that are not in `ids`.
    pub(crate) fn forget_born(&mut self, ids: &HashSet<&str>) {
        self.born.retain(|k, _| ids.contains(k.as_str()));
    }

    /// Notes what the `insert`s of an applied patch brought: new, also under an id the patch
    /// removed just before.
    pub(crate) fn inserted(&mut self, ops: &[PatchOp]) {
        for op in ops.iter().filter(|o| o.op == PatchOpKind::Insert) {
            let sub = op.tree.clone().map(serde_json::from_value::<Node>);
            if let Some(Ok(sub)) = sub {
                self.show.inserted(&sub);
                self.arrived(&sub);
            }
        }
    }

    /// Notes that `sub` came into the tree: its nodes are new, whatever ids they carry.
    pub(crate) fn arrived(&mut self, sub: &Node) {
        self.births += 1;
        for id in ids(sub) {
            self.born.insert(id.to_string(), self.births);
        }
    }

    /// Notes what a whole new tree (a registration, or a child page's) brought: a node is new when `old` has no node of its id
    /// under the same parent, or its parent is new. With no `old`, all of it is.
    pub(crate) fn registered(&mut self, old: Option<&Node>, tree: &Node) {
        let Some(old) = old else {
            return self.arrived(tree);
        };
        let mut parents = HashMap::new();
        let mut stack = vec![old];
        while let Some(n) = stack.pop() {
            for c in &n.children {
                parents.insert(c.id.as_str(), n.id.as_str());
                stack.push(c);
            }
        }
        if old.id != tree.id {
            return self.arrived(tree);
        }
        let mut stack = vec![tree];
        while let Some(n) = stack.pop() {
            for c in &n.children {
                if parents.get(c.id.as_str()) == Some(&n.id.as_str()) {
                    stack.push(c);
                } else {
                    self.arrived(c);
                }
            }
        }
    }

    /// Turns the node a `here#` button asked for into the node to bring into view. A node the
    /// panel doesn't have does nothing.
    pub(crate) fn take_here(&mut self, tree: &Node) {
        if let Some(id) = self.here.take() {
            if crate::tree::path_to(tree, &id).is_some() {
                self.focus = Some(id);
                self.reveal = true;
            }
        }
    }

    /// Forgets a `focus` that names no node of `tree`; the hub's Settings is not a node.
    pub(crate) fn drop_missing_focus(&mut self, tree: &Node) {
        let missing = self.focus.as_deref().is_some_and(|id| {
            id != crate::sections::SETTINGS_ID && crate::tree::path_to(tree, id).is_none()
        });
        if missing {
            self.focus = None;
        }
    }

    /// Selects the tabs and opens the sections that hold the node `focus` names, so it is drawn.
    pub(crate) fn reveal_focus(&mut self, tree: &Node) {
        if !std::mem::take(&mut self.reveal) {
            return;
        }
        if let Some(id) = self.focus.clone() {
            self.show(tree, &id);
        }
    }

    /// Selects the tabs and opens the sections that hold the node `id`. A `tabs` with `report`
    /// whose tab changes this way tells its new tab at the next draw.
    pub(crate) fn show(&mut self, tree: &Node, id: &str) {
        let Some(path) = crate::tree::path_to(tree, id) else {
            return;
        };
        let mut n = tree;
        for i in path {
            let child = &n.children[i];
            match n.kind.as_str() {
                "tabs" => {
                    let was = self.tab.insert(n.id.clone(), child.id.clone());
                    let was = was
                        .filter(|w| n.children.iter().any(|c| &c.id == w))
                        .or_else(|| n.children.first().map(|c| c.id.clone()));
                    if was.as_ref() != Some(&child.id) {
                        self.reported.remove(&n.id);
                    }
                }
                "section" => {
                    self.open.insert(n.id.clone(), true);
                }
                _ => {}
            }
            n = child;
        }
    }
}

/// Every node id in `tree`, without recursion.
pub fn ids(tree: &Node) -> HashSet<&str> {
    let mut out = HashSet::new();
    let mut stack = vec![tree];
    while let Some(n) = stack.pop() {
        out.insert(n.id.as_str());
        stack.extend(n.children.iter());
    }
    out
}
