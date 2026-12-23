// SPDX-License-Identifier: MIT
//! Child pages (§5.10, spec v1.33): the list under a `page` panel and the ids of its pages.
//!
//! A child page is the page panel `<panel>.<child id>`. Item ids have no `.`, so such an id never
//! collides with a panel the manifest declares. Every word in a list is text an app wrote: it is
//! cleaned here and shown as plain text.

use std::collections::BTreeSet;

use crate::error::{fail, Error, ErrorId};
use crate::messages::{Mark, RowAction, UiChildren};
use crate::module::{clean_line, item_id_ok};

/// The longest id of a child, a group or a row.
pub const ID_BYTES: usize = 64;
/// The most groups in one list.
pub const GROUPS: usize = 32;
/// The most rows in one list, over all its groups.
pub const ROWS: usize = 500;
/// The most characters of a row's or a group's title.
pub const TITLE_CHARS: usize = 60;
/// The most characters of a row's `said`, the words of its mark or its note.
pub const SAID_CHARS: usize = 40;
/// The most characters of a group's note.
pub const NOTE_CHARS: usize = 120;
/// The most characters of the words of the New button and of the Show more row.
pub const BUTTON_CHARS: usize = 40;
/// The most bytes of a row action's question, the words of the hub's confirm (v1.38).
pub const ASK_BYTES: usize = 240;
/// The most bytes of the reason an app gives for not opening a child page.
pub const REASON_BYTES: usize = 64;
/// The most child pages of one app that are open at once.
pub const OPEN_PAGES: usize = 32;
/// The number of closed child pages whose view state (scroll, drafts) the hub keeps.
pub const KEPT_CLOSED: usize = 20;

/// The longest node id the hub names in `from` on `ui.child.open` (v1.51), the same bound as a
/// node named by `opens`.
pub const FROM_NODE_BYTES: usize = 128;

/// Whether the node id of a page `new` button can go out as `from.node` (v1.51): 1 to
/// [`FROM_NODE_BYTES`] bytes and none of the characters a drawn name hides (controls, bidi,
/// zero-width: [`crate::module::hidden_in_name`]). It is an opaque id, never read as a path.
pub fn from_node_ok(node: &str) -> bool {
    !node.is_empty()
        && node.len() <= FROM_NODE_BYTES
        && !node.chars().any(crate::module::hidden_in_name)
}

/// Whether `id` can name a child, a group or a row: `a-z`, `0-9`, `-`, 1 to [`ID_BYTES`].
pub fn id_ok(id: &str) -> bool {
    id.len() <= ID_BYTES && item_id_ok(id)
}

/// The panel id of the child `child` of the page panel `parent`.
pub fn panel_id(parent: &str, child: &str) -> String {
    format!("{parent}.{child}")
}

/// The parent panel and the child id of a child page's panel id; `None` for any other id.
pub fn split(panel: &str) -> Option<(&str, &str)> {
    panel
        .split_once('.')
        .filter(|(parent, child)| item_id_ok(parent) && id_ok(child))
}

fn check_id(what: &str, id: &str) -> Result<(), Error> {
    if id_ok(id) {
        return Ok(());
    }
    fail(
        ErrorId::UiProp,
        format!("a {what} id is 1 to {ID_BYTES} of a-z, 0-9 and -"),
    )
}

/// Words that have to be there, cleaned and cut to `max` characters.
fn words(what: &str, raw: &str, max: usize) -> Result<String, Error> {
    match clean_line(raw, max) {
        Some(line) => Ok(line),
        None => fail(ErrorId::UiProp, format!("{what} needs words")),
    }
}

/// Words that may be left out: nothing left after cleaning is the same as absent.
fn maybe(raw: Option<String>, max: usize) -> Option<String> {
    raw.and_then(|r| clean_line(&r, max))
}

/// `raw` cleaned to one line of at most `max` bytes, cut on a character with an ellipsis when
/// longer. `None` when nothing is left.
pub fn bytes_line(raw: &str, max: usize) -> Option<String> {
    let mut line = clean_line(raw, max)?;
    if line.len() > max {
        let ellipsis = '\u{2026}';
        while line.len() > max - ellipsis.len_utf8() {
            line.pop();
        }
        line.push(ellipsis);
    }
    Some(line)
}

/// A row's action with its words cleaned and cut (v1.38): each one has to say something.
fn row_action(mut action: RowAction) -> Result<RowAction, Error> {
    action.label = words("a row action's label", &action.label, BUTTON_CHARS)?;
    action.confirm = words("a row action's confirm", &action.confirm, BUTTON_CHARS)?;
    action.ask = match bytes_line(&action.ask, ASK_BYTES) {
        Some(ask) => ask,
        None => return fail(ErrorId::UiProp, "a row action's ask needs words"),
    };
    Ok(action)
}

/// A `ui.children` list as the hub keeps it: ids checked (`ui.prop`), the group and row caps
/// (`ui.limits`), every word cleaned and cut, and a mark other than `none` said in words
/// (`ui.prop`). Group ids are unique, and so are row ids within a group; the same row may be in
/// two groups. A list that fails any of this is refused whole.
pub fn accept(mut list: UiChildren) -> Result<UiChildren, Error> {
    if list.groups.len() > GROUPS {
        return fail(ErrorId::UiLimits, format!("more than {GROUPS} groups"));
    }
    if list.groups.iter().map(|g| g.rows.len()).sum::<usize>() > ROWS {
        return fail(ErrorId::UiLimits, format!("more than {ROWS} rows"));
    }
    let mut groups = BTreeSet::new();
    for group in &mut list.groups {
        check_id("group", &group.id)?;
        if !groups.insert(group.id.clone()) {
            return fail(ErrorId::UiProp, "two groups have one id");
        }
        group.title = words("a group's title", &group.title, TITLE_CHARS)?;
        group.note = maybe(group.note.take(), NOTE_CHARS);
        group.new = maybe(group.new.take(), BUTTON_CHARS);
        let mut rows = BTreeSet::new();
        for row in &mut group.rows {
            check_id("row", &row.id)?;
            if !rows.insert(row.id.clone()) {
                return fail(ErrorId::UiProp, "two rows of a group have one id");
            }
            row.title = words("a row's title", &row.title, TITLE_CHARS)?;
            row.said = maybe(row.said.take(), SAID_CHARS);
            if row.mark != Mark::None && row.said.is_none() {
                return fail(ErrorId::UiProp, "a mark needs said, the words for it");
            }
            row.action = row.action.take().map(row_action).transpose()?;
        }
    }
    list.new = maybe(list.new.take(), BUTTON_CHARS);
    list.more = maybe(list.more.take(), BUTTON_CHARS);
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{ChildGroup, ChildRow};

    fn row(id: &str, title: &str) -> ChildRow {
        ChildRow {
            id: id.into(),
            title: title.into(),
            mark: Mark::None,
            said: None,
            action: None,
        }
    }

    fn list(rows: Vec<ChildRow>) -> UiChildren {
        UiChildren {
            panel: "page".into(),
            new: Some("New note".into()),
            groups: vec![ChildGroup {
                id: "recent".into(),
                title: "Recent".into(),
                note: None,
                rows,
                new: None,
            }],
            more: None,
        }
    }

    #[test]
    fn child_ids_split_once() {
        assert_eq!(panel_id("page", "a-1"), "page.a-1");
        assert_eq!(split("page.a-1"), Some(("page", "a-1")));
        for other in ["page", "page.", ".a", "page.a.b", "page.A", "Page.a"] {
            assert_eq!(split(other), None, "{other}");
        }
        assert_eq!(split(&format!("page.{}", "a".repeat(ID_BYTES + 1))), None);
    }

    #[test]
    fn words_are_cleaned_and_cut() {
        let long = "x".repeat(TITLE_CHARS + 5);
        let kept = accept(list(vec![
            row("a", "one\u{202e}\ntwo\u{7}"),
            row("b", &long),
        ]))
        .unwrap();
        assert_eq!(kept.groups[0].rows[0].title, "one two");
        assert_eq!(kept.groups[0].rows[1].title.chars().count(), TITLE_CHARS);
        let mut grouped = list(vec![row("a", "A")]);
        grouped.groups[0].new = Some("New\u{202e} here".into());
        assert_eq!(
            accept(grouped).unwrap().groups[0].new.as_deref(),
            Some("New here")
        );
    }

    #[test]
    fn a_mark_is_said_and_caps_hold() {
        let mut marked = row("a", "A");
        marked.mark = Mark::Running;
        marked.said = Some("\u{200b}".into());
        assert_eq!(
            accept(list(vec![marked.clone()])).unwrap_err().id,
            ErrorId::UiProp
        );
        marked.said = Some("working".into());
        assert!(accept(list(vec![marked])).is_ok());
        let many = (0..=ROWS).map(|i| row(&format!("r{i}"), "A")).collect();
        assert_eq!(accept(list(many)).unwrap_err().id, ErrorId::UiLimits);
        let twice = vec![row("a", "A"), row("a", "B")];
        assert_eq!(accept(list(twice)).unwrap_err().id, ErrorId::UiProp);
    }

    #[test]
    fn a_row_action_is_cleaned_cut_and_needs_words() {
        let mut acted = row("a", "A");
        acted.action = Some(RowAction {
            label: "Delete\u{202e}".into(),
            ask: format!("Delete \u{7}this{}", "\u{e9}".repeat(ASK_BYTES)),
            confirm: "Delete\nforever".into(),
        });
        let kept = accept(list(vec![acted.clone()])).unwrap();
        let action = kept.groups[0].rows[0].action.clone().unwrap();
        assert_eq!(action.label, "Delete");
        assert_eq!(action.confirm, "Delete forever");
        assert!(action.ask.starts_with("Delete this"), "{}", action.ask);
        assert!(action.ask.len() <= ASK_BYTES, "{}", action.ask.len());
        assert!(action.ask.ends_with('\u{2026}'));
        for empty in ["label", "ask", "confirm"] {
            let mut bad = acted.clone();
            let a = bad.action.as_mut().unwrap();
            let field = match empty {
                "label" => &mut a.label,
                "ask" => &mut a.ask,
                _ => &mut a.confirm,
            };
            *field = "\u{200b} ".into();
            let id = accept(list(vec![bad])).unwrap_err().id;
            assert_eq!(id, ErrorId::UiProp, "{empty}");
        }
        // Absent stays absent, and a list from before v1.38 reads the same.
        let plain: UiChildren = serde_json::from_value(serde_json::json!({
            "panel": "page", "groups": [{"id": "g", "title": "G",
                "rows": [{"id": "a", "title": "A"}]}]}))
        .unwrap();
        assert_eq!(accept(plain).unwrap().groups[0].rows[0].action, None);
    }

    #[test]
    fn bytes_lines_cut_on_a_character() {
        assert_eq!(bytes_line("short", 10).as_deref(), Some("short"));
        let cut = bytes_line(&"\u{e9}".repeat(20), 9).unwrap();
        assert!(cut.len() <= 9 && cut.ends_with('\u{2026}'), "{cut}");
        assert_eq!(bytes_line("\u{7}\u{200b}", 9), None);
    }
}
