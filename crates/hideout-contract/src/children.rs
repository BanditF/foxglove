// SPDX-License-Identifier: MIT
//! Child pages (§5.10, spec v1.33): the list under a `page` panel and the ids of its pages.
//!
//! A child page is the page panel `<panel>.<child id>`. Item ids have no `.`, so such an id never
//! collides with a panel the manifest declares. Every word in a list is text an app wrote: it is
//! cleaned here and shown as plain text.

use std::collections::BTreeSet;

use crate::error::{fail, Error, ErrorId};
use crate::messages::{Mark, UiChildren};
use crate::module::{clean_line, item_id_ok};

/// The longest id of a child, a group or a row.
pub const ID_BYTES: usize = 64;
/// The most groups in one list.
pub const GROUPS: usize = 32;
/// The most rows in one list, over all its groups.
pub const ROWS: usize = 500;
/// The most characters of a row's or a group's title.
pub const TITLE_CHARS: usize = 60;
/// The most characters of the words that say a row's mark.
pub const SAID_CHARS: usize = 40;
/// The most characters of a group's note.
pub const NOTE_CHARS: usize = 120;
/// The most characters of the words of the New button and of the Show more row.
pub const BUTTON_CHARS: usize = 40;
/// The most bytes of the reason an app gives for not opening a child page.
pub const REASON_BYTES: usize = 64;
/// The most child pages of one app that are open at once.
pub const OPEN_PAGES: usize = 32;
/// The number of closed child pages whose view state (scroll, drafts) the hub keeps.
pub const KEPT_CLOSED: usize = 20;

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
}
