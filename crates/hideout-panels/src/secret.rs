// SPDX-License-Identifier: MIT
//! What is typed in `secret` fields (`text_input`, §5.2, v1.31): memory only. It is kept apart
//! from [`crate::view::ViewState`] and the tree, never printed, and dropped when it is sent, when
//! its panel hides or closes, and when the panel is registered again.

use crate::model::PanelKey;
use hideout_contract::panel::Node;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fmt;

/// Whether `node` is a masked field for a password or key.
pub(crate) fn is_secret(node: &Node) -> bool {
    node.kind == "text_input" && node.props.get("secret") == Some(&Value::Bool(true))
}

/// The ids of the `secret` fields in `tree`, without recursion.
pub(crate) fn secret_ids(tree: &Node) -> HashSet<&str> {
    let mut out = HashSet::new();
    let mut stack = vec![tree];
    while let Some(n) = stack.pop() {
        if is_secret(n) {
            out.insert(n.id.as_str());
        }
        stack.extend(n.children.iter());
    }
    out
}

/// The typed text of every `secret` field, by panel and node id. Its `Debug` shows nothing.
#[derive(Default)]
pub(crate) struct SecretText(HashMap<(PanelKey, String), String>);

impl fmt::Debug for SecretText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretText(<not shown>)")
    }
}

impl SecretText {
    /// What is typed in the field now (empty when nothing is).
    pub(crate) fn get(&self, key: &PanelKey, node: &str) -> String {
        self.0
            .get(&(key.clone(), node.to_string()))
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn set(&mut self, key: &PanelKey, node: &str, text: String) {
        let at = (key.clone(), node.to_string());
        if text.is_empty() {
            self.0.remove(&at);
        } else {
            self.0.insert(at, text);
        }
    }

    pub(crate) fn holds(&self, key: &PanelKey, node: &str) -> bool {
        self.0.contains_key(&(key.clone(), node.to_string()))
    }

    /// Keeps only what `keep(panel, node)` accepts.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&PanelKey, &str) -> bool) {
        self.0.retain(|(k, n), _| keep(k, n));
    }

    pub(crate) fn drop_panel(&mut self, key: &PanelKey) {
        self.retain(|k, _| k != key);
    }

    pub(crate) fn drop_module(&mut self, module: &str) {
        self.retain(|k, _| k.module != module);
    }
}
