// SPDX-License-Identifier: MIT
//! What is typed in `secret` fields (`text_input`, §5.2, v1.31): memory only. It is kept apart
//! from [`crate::view::ViewState`] and the tree, never printed, and dropped when it is sent, when
//! its panel hides or closes, and when the panel is registered again. The settings form's secret
//! rows keep what is typed here too, dropped when sent, cancelled, or their page hides or closes.
//!
//! The text is held in [`Typed`], which wipes what it lets go of (#1835). egui's own passing
//! copies (input events, its per-frame and undo copies) are freed without being wiped.

use crate::model::PanelKey;
use foxglove_plugin::wipe::WipeString;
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

/// What a masked field edits: a [`WipeString`], so egui's edits leave no earlier copy in it.
#[derive(Clone, Default)]
pub(crate) struct Typed(pub(crate) WipeString);

impl egui::TextBuffer for Typed {
    fn is_mutable(&self) -> bool {
        true
    }

    fn as_str(&self) -> &str {
        &self.0
    }

    fn insert_text(&mut self, text: &str, char_index: usize) -> usize {
        let at = self.byte_index_from_char_index(char_index);
        self.0.insert_str(at, text);
        text.chars().count()
    }

    fn delete_char_range(&mut self, chars: std::ops::Range<usize>) {
        let start = self.byte_index_from_char_index(chars.start);
        let end = self.byte_index_from_char_index(chars.end);
        self.0.remove_range(start..end);
    }

    fn type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<Typed>()
    }
}

/// The typed text of every `secret` field, by panel and node id, and of the settings form's
/// secret rows, by page panel and secret name. Its `Debug` shows nothing.
#[derive(Default)]
pub(crate) struct SecretText {
    fields: HashMap<(PanelKey, String), Typed>,
    settings: HashMap<(PanelKey, String), Typed>,
}

impl fmt::Debug for SecretText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretText(<not shown>)")
    }
}

impl SecretText {
    /// What is typed in the field now (empty when nothing is).
    pub(crate) fn get(&self, key: &PanelKey, node: &str) -> Typed {
        read(&self.fields, key, node)
    }

    pub(crate) fn set(&mut self, key: &PanelKey, node: &str, text: Typed) {
        write(&mut self.fields, key, node, text);
    }

    /// What is typed in the settings form's row for the secret `name` on the page `key`.
    pub(crate) fn setting(&self, key: &PanelKey, name: &str) -> Typed {
        read(&self.settings, key, name)
    }

    pub(crate) fn set_setting(&mut self, key: &PanelKey, name: &str, text: Typed) {
        write(&mut self.settings, key, name, text);
    }

    pub(crate) fn holds(&self, key: &PanelKey, node: &str) -> bool {
        self.fields.contains_key(&(key.clone(), node.to_string()))
    }

    /// Keeps only the panel fields `keep(panel, node)` accepts; the settings rows stay.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&PanelKey, &str) -> bool) {
        self.fields.retain(|(k, n), _| keep(k, n));
    }

    /// The page or panel left the screen or closed: its fields and settings rows.
    pub(crate) fn drop_panel(&mut self, key: &PanelKey) {
        self.retain(|k, _| k != key);
        self.settings.retain(|(k, _), _| k != key);
    }

    /// The app's panels start over: its fields. The settings rows stay, as secrets can be set
    /// while the app is down.
    pub(crate) fn drop_module(&mut self, module: &str) {
        self.retain(|k, _| k.module != module);
    }

    /// The app was removed: everything typed for it.
    pub(crate) fn remove_module(&mut self, module: &str) {
        self.drop_module(module);
        self.settings.retain(|(k, _), _| k.module != module);
    }
}

fn read(map: &HashMap<(PanelKey, String), Typed>, key: &PanelKey, at: &str) -> Typed {
    map.get(&(key.clone(), at.to_string()))
        .cloned()
        .unwrap_or_default()
}

fn write(map: &mut HashMap<(PanelKey, String), Typed>, key: &PanelKey, at: &str, text: Typed) {
    let at = (key.clone(), at.to_string());
    if text.0.is_empty() {
        map.remove(&at);
    } else {
        map.insert(at, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::TextBuffer;

    #[test]
    fn egui_edits_a_typed_secret_by_character() {
        let mut t = Typed::default();
        assert_eq!(t.insert_text("du\u{e9}my", 0), 5);
        t.delete_char_range(2..3);
        assert_eq!(t.as_str(), "dumy");
        t.insert_text("m", 2);
        assert_eq!(t.as_str(), "dummy");
        t.replace_with("other");
        assert_eq!(t.as_str(), "other");
    }

    #[test]
    fn settings_rows_go_with_their_page_and_app_only() {
        let key = PanelKey::new("m.one", "page");
        let mut all = SecretText::default();
        let typed = || Typed("dummy".into());
        all.set_setting(&key, "pw", typed());
        all.set(&key, "field", typed());
        all.drop_module("m.one");
        assert!(!all.holds(&key, "field"));
        assert_eq!(&*all.setting(&key, "pw").0, "dummy");
        all.drop_panel(&key);
        assert!(all.setting(&key, "pw").0.is_empty());
        all.set_setting(&key, "pw", typed());
        all.remove_module("m.one");
        assert!(all.setting(&key, "pw").0.is_empty());
    }
}
