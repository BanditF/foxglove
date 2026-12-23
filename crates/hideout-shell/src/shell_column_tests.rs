// SPDX-License-Identifier: MIT
//! Window-free tests of the list column, its marks, New, the child pages' tabs and the palette's
//! rows (§5.10), through the real frame code with a mock feed.

use super::*;
use eframe::egui::accesskit::{Action as Ak, ActionRequest, NodeId, Role};
use hideout_contract::messages::{ChildOpened, UiChildren};
use hideout_panels::{ChildActionCall, ChildCall, ChildError};
use serde_json::{json, Value};

const M: &str = "m.example-art";
const ENTRY: &str = "Workbench";
const WIDE: f32 = 1100.0;
const NARROW: f32 = 700.0;

fn child(id: &str) -> TabId {
    TabId::panel(M, format!("chat.{id}"))
}

fn list(value: Value) -> Inbound {
    let list: UiChildren = serde_json::from_value(value).unwrap();
    Inbound::Children {
        module: M.into(),
        list,
    }
}

fn rows() -> Value {
    let menu = json!({"id": "c1", "title": "Weekend menu plan", "mark": "running",
                      "said": "Writing a reply"});
    json!({"panel": "chat", "new": "New conversation", "groups": [
        {"id": "now", "title": "Now", "rows": [
            menu,
            {"id": "c2", "title": "Tax notes", "mark": "attention", "said": "New reply"}]},
        {"id": "all", "title": "All", "note": "Newest first.", "rows": [
            menu,
            {"id": "c3", "title": "Old thing"}]}]})
}

fn composer(words: &str) -> Value {
    json!({"type": "column", "id": "root", "children": [
        {"type": "text", "id": "words", "props": {"text": words}},
        {"type": "text_input", "id": "say", "props": {"multiline": true, "send": "Send"}}]})
}

struct Win {
    ctx: egui::Context,
    hub: Hub,
    router: RouterEnd,
    width: f32,
    out: egui::FullOutput,
    dir: PathBuf,
}

impl Win {
    /// A hub with the app's page registered and nothing listed yet.
    fn bare(name: &str) -> Self {
        let dir = temp_dir(name);
        Self::at(dir, true)
    }

    fn at(dir: PathBuf, registered: bool) -> Self {
        let ctx = ctx();
        ctx.enable_accesskit();
        let (router, feed) = channel();
        let hub = hub_in(&dir, Some(Box::new(feed)));
        let mut w = Self {
            ctx,
            hub,
            router,
            width: WIDE,
            out: Default::default(),
            dir,
        };
        if registered {
            w.router.push(register(M, "Art", "chat", ENTRY));
        }
        w.frames(vec![]);
        w
    }

    /// The same, with the list sent and the entry's own page on screen.
    fn listed(name: &str) -> Self {
        let mut w = Self::bare(name);
        w.router.push(list(rows()));
        w.hub.open(TabId::panel(M, "chat"));
        w.frames(vec![]);
        w.router.take();
        w
    }

    fn frame(&mut self, events: Vec<Event>) {
        let input = input(self.width, 640.0, events);
        self.out = self.ctx.run(input, |c| self.hub.frame(c));
    }

    fn frames(&mut self, events: Vec<Event>) {
        self.frame(events);
        for _ in 0..3 {
            self.frame(vec![]);
        }
    }

    fn nodes(&self, role: Role) -> Vec<(NodeId, String)> {
        let update = self.out.platform_output.accesskit_update.as_ref().unwrap();
        update
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == role)
            .map(|(id, n)| (*id, n.label().unwrap_or_default().to_string()))
            .collect()
    }

    fn names(&self, role: Role) -> Vec<String> {
        self.nodes(role).into_iter().map(|(_, l)| l).collect()
    }

    fn id(&self, role: Role, label: &str) -> NodeId {
        self.nodes(role)
            .into_iter()
            .find(|(_, l)| l == label)
            .unwrap_or_else(|| panic!("no {role:?} {label:?}: {:?}", self.names(role)))
            .0
    }

    fn has(&self, role: Role, label: &str) -> bool {
        self.names(role).iter().any(|l| l == label)
    }

    fn said(&self, words: &str) -> bool {
        node_labels(&self.out).iter().any(|l| l == words)
    }

    fn click(&mut self, id: NodeId) {
        self.frames(vec![Event::AccessKitActionRequest(ActionRequest {
            action: Ak::Click,
            target: id,
            data: None,
        })]);
    }

    fn press(&mut self, role: Role, label: &str) {
        let id = self.id(role, label);
        self.click(id);
    }

    /// The rail icon of the app's page.
    fn press_rail(&mut self) {
        let id = self
            .nodes(Role::Tab)
            .into_iter()
            .find(|(_, l)| l.starts_with(ENTRY))
            .expect("a rail icon")
            .0;
        self.click(id);
    }

    fn hover(&mut self, role: Role, label: &str) {
        let id = self.id(role, label);
        let update = self.out.platform_output.accesskit_update.as_ref().unwrap();
        let b = update
            .nodes
            .iter()
            .find(|(n, _)| *n == id)
            .and_then(|(_, n)| n.bounds())
            .expect("bounds");
        let at = egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32);
        self.frames(vec![Event::PointerMoved(at)]);
    }

    fn calls(&mut self) -> Vec<ChildCall> {
        self.router
            .take()
            .into_iter()
            .filter_map(|o| match o {
                Outbound::ChildOpen(c) => Some(c),
                _ => None,
            })
            .collect()
    }

    fn answer(&mut self, seq: u64, child: Option<&str>, title: &str) {
        self.router.push(Inbound::ChildOpened {
            module: M.into(),
            seq,
            result: Ok(ChildOpened {
                child: child.map(str::to_string),
                title: title.into(),
                tree: composer(&format!("{title} page.")),
            }),
        });
        self.frames(vec![]);
    }

    /// Presses a row and answers the app's side of it.
    fn open_row(&mut self, name: &str, title: &str) {
        self.press(Role::ListItem, name);
        let call = self.calls().pop().expect("the page is asked for");
        self.answer(call.seq, None, title);
    }

    /// The accessible description of the button `label` when it is greyed.
    fn greyed(&self, label: &str) -> Option<String> {
        let id = self.id(Role::Button, label);
        let update = self.out.platform_output.accesskit_update.as_ref().unwrap();
        let (_, node) = update.nodes.iter().find(|(n, _)| *n == id).unwrap();
        node.is_disabled()
            .then(|| node.description().unwrap_or_default().to_string())
    }

    fn column_shown(&self) -> bool {
        self.has(Role::List, ENTRY)
    }

    fn active(&self) -> TabId {
        self.hub.tabs.active_id().cloned().unwrap()
    }
}

const ART_STOPPED: &str = "Art isn't running. Start it, then try again.";
const MENU: &str = "Weekend menu plan, Writing a reply";
const TAX: &str = "Tax notes, New reply";

#[test]
fn a_list_shows_its_groups_and_rows_named_as_they_read() {
    let w = Win::listed("column-rows");
    assert!(w.column_shown());
    assert_eq!(
        w.names(Role::ListItem).len(),
        4,
        "a row in two groups is drawn in both"
    );
    for name in [MENU, TAX, "Old thing"] {
        assert!(w.has(Role::ListItem, name), "{:?}", w.names(Role::ListItem));
    }
    let texts = drawn(&w.out);
    for line in [
        "Weekend menu plan",
        "Writing a reply",
        "Tax notes",
        "New reply",
        "Newest first.",
        "+ New conversation",
    ] {
        assert!(texts.iter().any(|t| t == line), "{line}: {texts:?}");
    }
    assert!(w.has(Role::Button, "Now") && w.has(Role::Button, "All"));
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// A list of rows with notes: marked and unmarked (a note says its own words without a mark).
fn noted() -> Value {
    json!({"panel": "chat", "new": "New conversation", "groups": [
        {"id": "g", "title": "Folder", "rows": [
            {"id": "m1", "title": "Marked one", "mark": "attention", "said": "New reply"},
            {"id": "n1", "title": "Plain note", "said": "Chat only"},
            {"id": "n2", "title": "Private note", "said": "Private \u{b7} gone when Hideout closes"},
            {"id": "p1", "title": "No note"}]}]})
}

impl Win {
    fn noted(name: &str, rows: Value) -> Self {
        let mut w = Self::bare(name);
        w.router.push(list(rows));
        w.hub.open(TabId::panel(M, "chat"));
        w.frames(vec![]);
        w.router.take();
        w
    }

    /// The drawn text `text`: its rect and whether it was cut short with an ellipsis.
    fn text_of(&self, text: &str) -> Option<(egui::Rect, bool)> {
        fn walk(s: &egui::epaint::Shape, text: &str) -> Option<(egui::Rect, bool)> {
            match s {
                egui::epaint::Shape::Text(t) if t.galley.text() == text => {
                    Some((t.galley.rect.translate(t.pos.to_vec2()), t.galley.elided))
                }
                egui::epaint::Shape::Vec(all) => all.iter().find_map(|s| walk(s, text)),
                _ => None,
            }
        }
        self.out.shapes.iter().find_map(|c| walk(&c.shape, text))
    }

    fn text_top(&self, text: &str) -> Option<f32> {
        self.text_of(text).map(|(r, _)| r.top())
    }
}

#[test]
fn a_row_with_a_note_and_no_mark_draws_the_note_and_is_named_by_both() {
    let w = Win::noted("column-notes", noted());
    let texts = drawn(&w.out);
    for line in [
        "Marked one",
        "New reply",
        "Plain note",
        "Chat only",
        "Private note",
        "Private \u{b7} gone when Hideout closes",
        "No note",
    ] {
        assert!(texts.iter().any(|t| t == line), "{line}: {texts:?}");
    }
    // The visible text is the name: title, note.
    for name in [
        "Marked one, New reply",
        "Plain note, Chat only",
        "Private note, Private \u{b7} gone when Hideout closes",
        "No note",
    ] {
        assert!(
            w.has(Role::ListItem, name),
            "{name}: {:?}",
            w.names(Role::ListItem)
        );
    }
    // No row is named by its title alone when it shows a note.
    assert!(!w.has(Role::ListItem, "Plain note"));
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn a_noted_row_without_a_mark_is_as_tall_as_a_marked_one() {
    let w = Win::noted("column-note-height", noted());
    let top = |text: &str| {
        w.text_top(text)
            .unwrap_or_else(|| panic!("{text} not drawn"))
    };
    let (marked, plain, none, last) = (
        top("Marked one"),
        top("Plain note"),
        top("Private note"),
        top("No note"),
    );
    let two_lines = plain - marked;
    assert!(
        (none - plain - two_lines).abs() < 0.5,
        "{marked} {plain} {none}"
    );
    assert!((last - none - two_lines).abs() < 0.5, "{none} {last}");
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn a_long_note_is_cut_to_the_row_and_the_hover_says_it_whole() {
    // The app's note is cut at 40 characters; wide ones still overrun a narrow column.
    let long = "W".repeat(40);
    let rows = json!({"panel": "chat", "groups": [{"id": "g", "title": "Folder", "rows": [
        {"id": "n1", "title": "Plain note", "said": long}]}]});
    let mut w = Win::noted("column-long-note", rows);
    let (rect, cut) = w.text_of(&long).expect("the note is drawn");
    assert!(cut, "a note wider than the row is cut with an ellipsis");
    // The row is the column's list width less the scroll room, and the note stays inside it.
    let column = crate::kit::COLUMN_LIST - 18.0;
    assert!(
        rect.width() < column,
        "it stays inside the column ({column}): {rect:?}"
    );
    // Its name still says it whole, as the title and a marked row's note do.
    let name = format!("Plain note, {long}");
    assert!(w.has(Role::ListItem, &name));
    // The hover says the whole note: a second node, besides the row, carries the whole name.
    let whole = |w: &Win| node_labels(&w.out).iter().filter(|l| **l == name).count();
    let before = whole(&w);
    w.hover(Role::ListItem, &name);
    for _ in 0..60 {
        w.frame(vec![]);
    }
    assert!(
        whole(&w) > before,
        "the hover shows {name:?}: {:?}",
        node_labels(&w.out)
    );
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn an_app_that_goes_away_keeps_the_notes_and_the_row_heights_and_loses_the_marks() {
    let mut w = Win::noted("column-away-notes", noted());
    let top = |w: &Win, t: &str| w.text_top(t).unwrap_or_else(|| panic!("{t} not drawn"));
    let before = (
        top(&w, "Plain note"),
        top(&w, "Private note"),
        top(&w, "No note"),
    );
    w.router.push(Inbound::ModuleGone {
        module: M.into(),
        state: "exited".into(),
    });
    w.frames(vec![]);
    let texts = drawn(&w.out);
    // The fixed notes stay; the words of a mark (a status that may be stale) go with it.
    for line in ["Chat only", "Private \u{b7} gone when Hideout closes"] {
        assert!(texts.iter().any(|t| t == line), "{line}: {texts:?}");
    }
    assert!(!texts.iter().any(|t| t == "New reply"), "{texts:?}");
    assert!(w.has(Role::ListItem, "Plain note, Chat only"));
    assert!(w.has(Role::ListItem, "Marked one"));
    // The noted rows after the marked one moved up by its second line only.
    let two_lines = before.1 - before.0;
    let after = (
        top(&w, "Plain note"),
        top(&w, "Private note"),
        top(&w, "No note"),
    );
    assert!((after.1 - after.0 - two_lines).abs() < 0.5, "{after:?}");
    assert!((after.2 - after.1 - two_lines).abs() < 0.5, "{after:?}");
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn a_narrow_window_draws_the_notes_in_the_column_over_the_page() {
    let mut w = Win::noted("column-notes-narrow", noted());
    w.width = NARROW;
    w.frames(vec![]);
    assert!(!w.column_shown());
    w.press(Role::Button, column::SHOW_LIST);
    assert!(w.column_shown());
    let texts = drawn(&w.out);
    for line in ["Chat only", "New reply"] {
        assert!(texts.iter().any(|t| t == line), "{line}: {texts:?}");
    }
    assert!(w.has(Role::ListItem, "Plain note, Chat only"));
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn the_rail_icon_counts_each_row_once() {
    let w = Win::listed("column-summary");
    let name = format!("{ENTRY}, 1 needs a look, 1 working");
    assert!(w.has(Role::Tab, &name), "{:?}", w.names(Role::Tab));
    let _ = std::fs::remove_dir_all(&w.dir);

    let words = |need, working| column::Summary { need, working }.words();
    assert_eq!(words(0, 0), "");
    assert_eq!(words(2, 0), ", 2 need a look");
    assert_eq!(words(0, 3), ", 3 working");
}

#[test]
fn a_folded_group_stays_folded_and_is_kept() {
    let mut w = Win::listed("column-fold");
    w.press(Role::Button, "All");
    assert!(!w.has(Role::ListItem, "Old thing"));
    assert!(w.has(Role::ListItem, TAX));
    let kept = w.hub.shared.prefs.lock().unwrap().column.clone();
    assert!(kept.folded.contains(&format!("{M}/chat/all")), "{kept:?}");
    w.press(Role::Button, "All");
    assert!(w.has(Role::ListItem, "Old thing"));
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn a_row_opens_its_page_and_stays_selected() {
    let mut w = Win::listed("column-open");
    w.press(Role::ListItem, TAX);
    assert_eq!(w.active(), child("c2"));
    let call = w.calls().pop().expect("asked for");
    assert_eq!(call.params.panel, "chat.c2");
    assert_eq!(call.params.new, None);
    w.answer(call.seq, None, "Tax notes");
    assert!(w.said("Tax notes page."), "{:?}", node_labels(&w.out));
    assert!(w.column_shown(), "the column stays beside a child page");
    let update = w.out.platform_output.accesskit_update.as_ref().unwrap();
    let selected: Vec<&str> = update
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::ListItem && n.is_selected() == Some(true))
        .map(|(_, n)| n.label().unwrap_or_default())
        .collect();
    assert_eq!(selected, [TAX]);
    assert!(
        update
            .nodes
            .iter()
            .any(|(_, n)| n.role() == Role::Tab && n.is_selected() == Some(true)),
        "the rail icon stays selected"
    );
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn another_open_row_can_be_closed_from_the_list() {
    let mut w = Win::listed("column-close");
    w.open_row(TAX, "Tax notes");
    w.open_row("Old thing", "Old thing");
    assert!(!w.has(Role::Button, "Close Tax notes"), "only on hover");
    w.hover(Role::ListItem, TAX);
    w.press(Role::Button, "Close Tax notes");
    assert!(!w.hub.tabs.is_open(&child("c2")));
    assert_eq!(w.active(), child("c3"));
    // Ctrl+Shift+T brings it back and asks the app again.
    w.calls();
    w.frames(vec![key(Key::T, Modifiers::COMMAND | Modifiers::SHIFT)]);
    assert_eq!(w.active(), child("c2"));
    let asked: Vec<String> = w.calls().into_iter().map(|c| c.params.panel).collect();
    assert_eq!(asked, ["chat.c2"]);
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn ctrl_n_makes_a_page_and_starts_in_its_composer() {
    let mut w = Win::listed("column-new");
    w.frames(vec![key(Key::N, Modifiers::COMMAND)]);
    let call = w.calls().pop().expect("New is asked");
    assert_eq!(call.params.panel, "chat");
    assert_eq!(call.params.new, Some(true));
    w.answer(call.seq, Some("c9"), "New talk");
    assert_eq!(w.active(), child("c9"));
    let update = w.out.platform_output.accesskit_update.as_ref().unwrap();
    let focus = update.nodes.iter().find(|(id, _)| *id == update.focus);
    let role = focus.map(|(_, n)| n.role());
    assert!(
        matches!(role, Some(Role::TextInput | Role::MultilineTextInput)),
        "{role:?}"
    );
    // The button does the same.
    w.press(Role::Button, "+ New conversation");
    assert_eq!(w.calls().pop().and_then(|c| c.params.new), Some(true));
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn a_groups_new_asks_for_a_page_in_that_group() {
    let mut w = Win::listed("column-group-new");
    let long = "New conversation in this folder";
    let mut grouped = rows();
    grouped["groups"][0]["new"] = json!("New here");
    grouped["groups"][1]["title"] = json!("A project folder with a long name");
    grouped["groups"][1]["new"] = json!(long);
    w.router.push(list(grouped));
    w.frames(vec![]);
    w.press(Role::Button, "+ New here");
    let call = w.calls().pop().expect("New is asked");
    assert_eq!(call.params.panel, "chat");
    assert_eq!(call.params.new, Some(true));
    assert_eq!(call.params.group.as_deref(), Some("now"));
    w.answer(call.seq, Some("c9"), "New talk");
    assert_eq!(w.active(), child("c9"));
    // A folded group keeps its New; words that don't fit beside the title go under it.
    w.press(Role::Button, "A project folder with a long name");
    w.press(Role::Button, &format!("+ {long}"));
    let call = w.calls().pop().expect("New is asked");
    assert_eq!(call.params.group.as_deref(), Some("all"));
    w.answer(call.seq, Some("c10"), "Another talk");
    // The list's own New names no group.
    w.press(Role::Button, "+ New conversation");
    assert_eq!(w.calls().pop().expect("New is asked").params.group, None);
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn ctrl_n_does_nothing_without_a_new_button() {
    let mut w = Win::listed("column-no-new");
    let mut quiet = rows();
    quiet.as_object_mut().unwrap().remove("new");
    w.router.push(list(quiet));
    w.frames(vec![]);
    w.frames(vec![key(Key::N, Modifiers::COMMAND)]);
    assert!(w.calls().is_empty());
    assert!(!w.has(Role::Button, "+ New conversation"));
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn the_column_hides_and_shows_and_the_choice_is_kept() {
    let mut w = Win::listed("column-hide");
    w.press_rail();
    assert!(!w.column_shown());
    let entry = format!("{M}/chat");
    let hidden = |w: &Win| {
        let p = w.hub.shared.prefs.lock().unwrap();
        p.column.hidden.contains(&entry)
    };
    assert!(hidden(&w));
    w.press(Role::Button, column::SHOW_LIST);
    assert!(w.column_shown() && !hidden(&w));
    w.press(Role::Button, column::HIDE_LIST);
    assert!(!w.column_shown() && hidden(&w));
    w.press_rail();
    assert!(w.column_shown() && !hidden(&w));
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn the_rail_icon_returns_to_the_last_tab_of_its_list() {
    let mut w = Win::listed("column-last");
    w.open_row(TAX, "Tax notes");
    w.hub.open(TabId::page("settings"));
    w.frames(vec![]);
    assert!(!w.column_shown());
    w.press_rail();
    assert_eq!(w.active(), child("c2"));
    assert!(w.column_shown());
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn a_narrow_window_lays_the_column_over_the_page() {
    let mut w = Win::listed("column-narrow");
    w.width = NARROW;
    w.frames(vec![]);
    assert!(!w.column_shown(), "the page keeps its width");
    w.press(Role::Button, column::SHOW_LIST);
    assert!(w.column_shown());
    w.frames(vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(!w.column_shown());
    w.press_rail();
    assert!(w.column_shown());
    w.press(Role::ListItem, TAX);
    assert_eq!(w.active(), child("c2"));
    assert!(!w.column_shown(), "opening a row takes the list away");
    let p = w.hub.shared.prefs.lock().unwrap().column.clone();
    assert!(p.hidden.is_empty(), "a narrow window changes no choice");
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn the_palette_lists_each_row_once_and_asks_only_for_the_picked_page() {
    let mut w = Win::listed("column-palette");
    let labels: Vec<String> = w
        .hub
        .palette_rows()
        .into_iter()
        .map(|r| r.0.label)
        .collect();
    assert_eq!(
        labels,
        [
            "Weekend menu plan \u{2014} Workbench",
            "Tax notes \u{2014} Workbench",
            "Old thing \u{2014} Workbench"
        ]
    );
    w.frames(vec![key(Key::K, Modifiers::COMMAND)]);
    w.frames(vec![Event::Text("taxnotes".into())]);
    assert!(w.calls().is_empty(), "listing and typing ask for nothing");
    w.frames(vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(w.active(), child("c2"));
    let sent = w.router.take();
    assert!(
        sent.iter()
            .all(|o| matches!(o, Outbound::ChildOpen(_) | Outbound::Visibility { .. })),
        "nothing but the page is asked for: {sent:?}"
    );
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn a_restored_child_tab_waits_and_then_fills() {
    let mut first = Win::listed("column-restore");
    first.open_row("Old thing", "Old thing");
    first.open_row(TAX, "Tax notes");
    let dir = first.dir.clone();
    drop(first);

    let mut w = Win::at(dir, false);
    assert_eq!(w.active(), child("c2"));
    assert!(w.hub.tabs.is_open(&child("c3")));
    assert!(w.calls().is_empty(), "no app yet");
    w.router.push(register(M, "Art", "chat", ENTRY));
    w.frames(vec![]);
    let calls = w.calls();
    let asked: Vec<&str> = calls.iter().map(|c| c.params.panel.as_str()).collect();
    assert_eq!(asked, ["chat.c2"], "only the tab on screen");
    assert!(w.said(column::LIST_STARTING), "{:?}", node_labels(&w.out));
    assert!(w.names(Role::ListItem).is_empty(), "no list from before");
    w.answer(calls[0].seq, None, "Tax notes");
    assert!(w.said("Tax notes page."));
    w.router.push(list(rows()));
    w.frames(vec![]);
    assert!(w.has(Role::ListItem, TAX));
    assert!(!w.said(column::LIST_STARTING));
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn a_page_the_host_closes_loses_its_tab() {
    let mut w = Win::listed("column-host-close");
    w.open_row(TAX, "Tax notes");
    w.hub.panels.close_child_tab(&PanelKey::new(M, "chat.c2"));
    w.frames(vec![]);
    assert!(!w.hub.tabs.is_open(&child("c2")));
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn a_removed_apps_choices_go_with_it() {
    let mut w = Win::listed("column-removed");
    w.press(Role::Button, "All");
    w.hub.module_removed(M, "Art");
    w.hub.keep_column();
    let p = w.hub.shared.prefs.lock().unwrap().column.clone();
    assert!(p.folded.is_empty() && p.last.is_empty(), "{p:?}");
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// A made-up conversation page with its changes beside it, as a child page's tree (v1.34).
fn two_panes() -> Value {
    let talk: Vec<Value> = (1..14)
        .map(|i| {
            json!({"type": "text", "id": format!("m{i}"),
                "props": {"text": format!("Message {i}: please tidy the greeting.")}})
        })
        .chain([
            json!({"type": "button", "id": "choose", "props": {"label": "Choose folder\u{2026}",
                "pick": "folder"}}),
            json!({"type": "text_input", "id": "say",
                "props": {"multiline": true, "send": "Send", "home": true}}),
        ])
        .collect();
    let lines = json!([
        ["same", "fn greet(name: &str) {"],
        ["del", "    println!(\"hi {name}\");"],
        ["add", "    println!(\"Hello, {name}.\");"],
        [
            "add",
            "\tlog(name); // a long line that runs far past the edge of the pane and is cut"
        ],
        ["same", "}"],
        ["gap", ""],
        ["same", "fn main() {"],
        ["add", "    greet(\"fox\u{202e}\");"],
        ["same", "}"]
    ]);
    json!({"type": "split", "id": "panes",
        "props": {"name": "Resize side panes", "hide": "side panes"}, "children": [
        {"type": "column", "id": "talk", "props": {"title": "Conversation", "follow_end": true},
            "children": talk},
        {"type": "tabs", "id": "side", "props": {"label": "Project"}, "children": [
            {"type": "column", "id": "changes", "props": {"title": "Changes"}, "children": [
                {"type": "text", "id": "file", "props": {"text": "src/greet.rs", "mono": true}},
                {"type": "diff", "id": "d",
                    "props": {"name": "Changes in greet.rs", "start": [12, 12], "lines": lines}}]},
            {"type": "column", "id": "files", "props": {"title": "Files"}, "children": [
                {"type": "text", "id": "none", "props": {"text": "greet.rs"}}]}]}]})
}

/// Headless pictures of a split page with a diff at 100% and 150% (`HIDEOUT_REVIEW_DIR`, files
/// `built-split-*.png`).
#[test]
fn renders_a_split_page_with_a_diff_for_review() {
    let mut w = Win::listed("split-png");
    let mut grouped = rows();
    grouped["groups"][0]["new"] = json!("New here");
    grouped["groups"][1]["title"] = json!("example-project");
    grouped["groups"][1]["note"] = json!("X:\\example\\project");
    grouped["groups"][1]["new"] = json!("New conversation");
    w.router.push(list(grouped));
    w.frames(vec![]);
    w.press(Role::ListItem, TAX);
    let call = w.calls().pop().expect("asked for");
    w.router.push(Inbound::ChildOpened {
        module: M.into(),
        seq: call.seq,
        result: Ok(ChildOpened {
            child: None,
            title: "Tax notes".into(),
            tree: serde_json::from_value(two_panes()).unwrap(),
        }),
    });
    w.frames(vec![]);
    assert!(w.has(Role::Splitter, "Resize side panes"));
    for (theme, tag) in [(ThemeChoice::Dark, "dark"), (ThemeChoice::Light, "light")] {
        for (width, kind) in [(1280, "wide"), (900, "narrow")] {
            for (scale, at) in [(1.0_f32, 100), (1.5, 150)] {
                let size = ((width as f32 * scale) as u32, (640.0 * scale) as u32);
                if let Some(rgba) =
                    rasterise_scaled(theme, scale, size, settled(), |c| w.hub.frame(c))
                {
                    let name = format!("built-split-{kind}-{at}-{tag}.png");
                    save_png(&name, size.0, size.1, rgba);
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// Frames enough for the overlay to have faded in.
fn settled() -> Vec<Vec<Event>> {
    vec![Vec::new(); 20]
}

/// Headless pictures of the column (`HIDEOUT_REVIEW_DIR`, files `built-column-*.png`).
#[test]
fn renders_the_column_for_review() {
    let mut w = Win::listed("column-png");
    w.open_row(MENU, "Weekend menu plan");
    w.open_row(TAX, "Tax notes");
    for (theme, tag) in [(ThemeChoice::Dark, "dark"), (ThemeChoice::Light, "light")] {
        for (width, kind) in [(1100, "wide"), (700, "narrow")] {
            if let Some(rgba) = rasterise_in(theme, width, 520, settled(), |c| w.hub.frame(c)) {
                save_png(&format!("built-column-{kind}-{tag}.png"), width, 520, rgba);
            }
            if kind == "narrow" {
                w.hub.show_column(&PanelKey::new(M, "chat"));
                if let Some(rgba) = rasterise_in(theme, width, 520, settled(), |c| w.hub.frame(c)) {
                    save_png(&format!("built-column-over-{tag}.png"), width, 520, rgba);
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn a_stopped_app_greys_new_and_says_so_once() {
    let mut w = Win::listed("column-stopped");
    w.open_row(TAX, "Tax notes");
    let greyed = |w: &Win| w.greyed("+ New conversation").is_some();
    assert!(!greyed(&w));
    w.router.push(Inbound::ModuleGone {
        module: M.into(),
        state: "exited".into(),
    });
    w.frames(vec![]);
    assert!(greyed(&w));
    assert_eq!(w.greyed("+ New conversation").as_deref(), Some(ART_STOPPED));
    w.hover(Role::Button, "+ New conversation");
    // egui waits for the pointer to rest before it shows the words.
    for _ in 0..60 {
        w.frame(vec![]);
    }
    assert!(w.said(ART_STOPPED), "{:?}", node_labels(&w.out));
    assert!(w.said("Art isn't running"));
    assert!(w.said("The last page it drew stays below."));
    assert!(!w.said("Art: Not running."), "{:?}", node_labels(&w.out));
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn a_stopped_apps_group_new_is_greyed_and_says_what_to_do() {
    let mut w = Win::listed("column-stopped-group");
    let mut grouped = rows();
    grouped["groups"][0]["new"] = json!("New here");
    w.router.push(list(grouped));
    w.frames(vec![]);
    assert_eq!(w.greyed("+ New here"), None);
    w.router.push(Inbound::ModuleGone {
        module: M.into(),
        state: "exited".into(),
    });
    w.frames(vec![]);
    assert_eq!(w.greyed("+ New here").as_deref(), Some(ART_STOPPED));
    w.press(Role::Button, "+ New here");
    assert!(w.calls().is_empty());
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// The top of the node with this label, whatever its role.
fn top_of(w: &Win, label: &str) -> f64 {
    let update = w.out.platform_output.accesskit_update.as_ref().unwrap();
    update
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some(label) || n.value() == Some(label))
        .and_then(|(_, n)| n.bounds())
        .unwrap_or_else(|| panic!("no bounds for {label:?}"))
        .y0
}

#[test]
fn a_groups_new_stands_at_the_end_of_its_header_after_the_note() {
    let mut w = Win::listed("column-group-new-end");
    let mut grouped = rows();
    // Beside the title: on the title's line, with the note under it.
    grouped["groups"][0]["title"] = json!("fox-den");
    grouped["groups"][0]["note"] = json!("C:/example/fox-den");
    grouped["groups"][0]["new"] = json!("New here");
    // Too long to sit beside the title: under the note, never between title and note.
    grouped["groups"][1]["title"] = json!("A project folder with a long name");
    grouped["groups"][1]["note"] = json!("C:/example/project");
    grouped["groups"][1]["new"] = json!("New conversation in this folder");
    w.router.push(list(grouped));
    w.frames(vec![]);
    let (title, new, note) = (
        top_of(&w, "fox-den"),
        top_of(&w, "+ New here"),
        top_of(&w, "C:/example/fox-den"),
    );
    assert!((new - title).abs() < 8.0, "beside: {title} {new}");
    assert!(note > new, "the note is under the row: {note} {new}");
    let (title, note, new) = (
        top_of(&w, "A project folder with a long name"),
        top_of(&w, "C:/example/project"),
        top_of(&w, "+ New conversation in this folder"),
    );
    assert!(title < note && note < new, "{title} {note} {new}");
    // Pictures for review (`HIDEOUT_REVIEW_DIR`, files `built-group-new-*.png`).
    for (theme, tag) in [(ThemeChoice::Dark, "dark"), (ThemeChoice::Light, "light")] {
        if let Some(rgba) = rasterise_scaled(theme, 1.0, (1280, 520), settled(), |c| w.hub.frame(c))
        {
            save_png(&format!("built-group-new-{tag}.png"), 1280, 520, rgba);
        }
    }
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// The app's page with a `new` button on it, registered again over the plain one.
fn page_with_new_button() -> Inbound {
    let params = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "chat", "slot": "page", "title": ENTRY, "icon": "x",
         "tree": {"type": "column", "id": "root", "children": [
            {"type": "label", "id": "lead", "props": {"text": "Nothing here yet."}},
            {"type": "button", "id": "start",
             "props": {"label": "New conversation", "new": true}}]}}]}))
    .unwrap();
    Inbound::Register {
        call: 2,
        module: M.into(),
        name: "Art".into(),
        declared: None,
        actions: None,
        params,
    }
}

#[test]
fn a_page_button_with_new_asks_as_the_list_does_and_a_refusal_is_drawn() {
    let mut w = Win::listed("page-new-button");
    w.router.push(page_with_new_button());
    w.frames(vec![]);
    // The same call as the list's New, no group.
    w.press(Role::Button, "New conversation");
    let call = w.calls().pop().expect("New is asked");
    assert_eq!(
        (call.params.panel.as_str(), call.params.new),
        ("chat", Some(true))
    );
    assert_eq!(call.params.group, None);
    w.answer(call.seq, Some("c9"), "New talk");
    assert_eq!(w.active(), child("c9"));
    // An app whose list has no New: nothing is asked, and the page says what to do.
    let mut plain = rows();
    plain.as_object_mut().unwrap().remove("new");
    w.router.push(list(plain));
    w.hub.open(TabId::panel(M, "chat"));
    w.frames(vec![]);
    w.press(Role::Button, "New conversation");
    assert!(w.calls().is_empty());
    assert!(
        w.said("Art can't start a new page from here. Restart Art, then press the button again.")
    );
    // Pictures for review (`HIDEOUT_REVIEW_DIR`, files `built-page-new-*.png`).
    for (theme, tag) in [(ThemeChoice::Dark, "dark"), (ThemeChoice::Light, "light")] {
        for (scale, at, size) in [(1.0_f32, 100, (1280, 400)), (1.5, 150, (900, 480))] {
            let size = (
                (size.0 as f32 * scale) as u32,
                (size.1 as f32 * scale) as u32,
            );
            if let Some(rgba) = rasterise_scaled(theme, scale, size, settled(), |c| w.hub.frame(c))
            {
                save_png(
                    &format!("built-page-new-refused-{at}-{tag}.png"),
                    size.0,
                    size.1,
                    rgba,
                );
            }
        }
    }
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// Pictures of the group header at 150 % in a narrow window, where the long New is cut.
#[test]
fn renders_the_group_header_narrow_at_150_for_review() {
    let mut w = Win::listed("group-new-narrow");
    let mut grouped = rows();
    grouped["groups"][0]["title"] = json!("fox-den");
    grouped["groups"][0]["note"] = json!("C:/example/fox-den");
    grouped["groups"][0]["new"] = json!("New conversation here");
    grouped["groups"][1]["title"] = json!("A project folder with a long name");
    grouped["groups"][1]["note"] = json!("C:/example/project");
    grouped["groups"][1]["new"] = json!("New conversation in this folder");
    w.router.push(list(grouped));
    w.frames(vec![]);
    for (theme, tag) in [(ThemeChoice::Dark, "dark"), (ThemeChoice::Light, "light")] {
        let size = (1500, 780);
        if let Some(rgba) = rasterise_scaled(theme, 1.5, size, settled(), |c| w.hub.frame(c)) {
            save_png(
                &format!("built-group-new-narrow-150-{tag}.png"),
                size.0,
                size.1,
                rgba,
            );
        }
    }
    let _ = std::fs::remove_dir_all(&w.dir);
}

// ---- a row's action and its confirm (v1.38) ----

const ASK: &str = "Delete this conversation and everything in it? This can't be undone.";
const DELETE_TAX: &str = "Delete Tax notes";
const FOREVER: &str = "Delete forever";

/// Three rows: the first two offer Delete, the last nothing.
fn acted_rows() -> Value {
    let delete = json!({"label": "Delete", "ask": ASK, "confirm": FOREVER});
    json!({"panel": "chat", "new": "New conversation", "groups": [
        {"id": "all", "title": "All", "rows": [
            {"id": "c2", "title": "Tax notes", "action": delete},
            {"id": "c1", "title": "Weekend menu plan", "action": delete},
            {"id": "c3", "title": "Old thing"}]}]})
}

impl Win {
    /// The rows of [`acted_rows`] listed, and the entry's own page on screen.
    fn acted(name: &str) -> Self {
        let mut w = Self::bare(name);
        w.router.push(list(acted_rows()));
        w.hub.open(TabId::panel(M, "chat"));
        w.frames(vec![]);
        w.router.take();
        w
    }

    fn actions(&mut self) -> Vec<ChildActionCall> {
        self.router
            .take()
            .into_iter()
            .filter_map(|o| match o {
                Outbound::ChildAction(c) => Some(c),
                _ => None,
            })
            .collect()
    }

    /// Keyboard focus on the node `label` of `role`, as a screen reader or Tab would put it.
    fn focus_on(&mut self, role: Role, label: &str) {
        let target = self.id(role, label);
        self.frames(vec![Event::AccessKitActionRequest(ActionRequest {
            action: Ak::Focus,
            target,
            data: None,
        })]);
    }

    fn focused(&self) -> Option<String> {
        focused_label(&self.out)
    }

    fn asking(&self) -> bool {
        self.has(Role::AlertDialog, DELETE_TAX)
    }

    /// Hovers Tax notes and presses its Delete: the confirm opens.
    fn ask_delete(&mut self) {
        self.hover(Role::ListItem, "Tax notes");
        self.press(Role::Button, DELETE_TAX);
        assert!(self.asking(), "{:?}", node_labels(&self.out));
    }
}

#[test]
fn a_rows_action_shows_only_on_hover_or_keyboard_focus() {
    let mut w = Win::acted("column-act-shows");
    assert!(!w.has(Role::Button, DELETE_TAX), "not until hover or focus");
    w.hover(Role::ListItem, "Tax notes");
    assert!(
        w.has(Role::Button, DELETE_TAX),
        "{:?}",
        w.names(Role::Button)
    );
    assert!(
        !w.has(Role::Button, "Delete Weekend menu plan"),
        "only on its own row"
    );
    w.frames(vec![Event::PointerGone]);
    assert!(!w.has(Role::Button, DELETE_TAX));
    w.focus_on(Role::ListItem, "Tax notes");
    assert_eq!(w.focused().as_deref(), Some("Tax notes"));
    assert!(
        w.has(Role::Button, DELETE_TAX),
        "keyboard focus shows it too"
    );
    // A row with no action never has one, hovered or focused.
    w.hover(Role::ListItem, "Old thing");
    w.focus_on(Role::ListItem, "Old thing");
    assert!(!w
        .names(Role::Button)
        .iter()
        .any(|b| b.ends_with("Old thing")));
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn the_confirm_is_the_hubs_own_and_only_its_button_sends() {
    let mut w = Win::acted("column-act-confirm");
    w.ask_delete();
    assert!(w.actions().is_empty(), "the trash only asks");
    assert!(w.said(ASK), "{:?}", node_labels(&w.out));
    assert!(w.has(Role::Button, column::ASK_CANCEL) && w.has(Role::Button, FOREVER));
    // The safe choice has the focus when it opens.
    assert_eq!(w.focused().as_deref(), Some(column::ASK_CANCEL));
    w.press(Role::Button, FOREVER);
    let sent = w.actions();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].params.panel, "chat.c2");
    assert!(!w.asking());
    // The focus goes back to the list: the row after it.
    assert_eq!(w.focused().as_deref(), Some("Weekend menu plan"));
    w.frames(vec![]);
    assert!(w.actions().is_empty(), "sent once");
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn cancel_and_escape_send_nothing_and_give_the_row_its_focus_back() {
    let mut w = Win::acted("column-act-cancel");
    w.ask_delete();
    w.press(Role::Button, column::ASK_CANCEL);
    assert!(!w.asking());
    assert_eq!(w.focused().as_deref(), Some("Tax notes"));
    w.ask_delete();
    w.frames(vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(!w.asking());
    assert_eq!(w.focused().as_deref(), Some("Tax notes"));
    // Enter on the opening focus is Cancel: it never deletes.
    w.ask_delete();
    w.frames(vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(!w.asking());
    assert!(w.actions().is_empty());
    // Escape on the confirm leaves a narrow window's list where it is.
    w.width = NARROW;
    w.frames(vec![]);
    w.press(Role::Button, column::SHOW_LIST);
    w.ask_delete();
    w.frames(vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(!w.asking() && w.column_shown());
    assert!(w.actions().is_empty());
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn the_tab_closes_when_the_app_says_the_thing_is_gone() {
    let mut w = Win::acted("column-act-gone");
    w.open_row("Tax notes", "Tax notes");
    assert!(w.hub.tabs.is_open(&child("c2")));
    w.ask_delete();
    w.press(Role::Button, FOREVER);
    let seq = w.actions().pop().expect("sent").seq;
    // Until the app answers, the page stays.
    assert!(w.hub.tabs.is_open(&child("c2")));
    w.router.push(Inbound::ChildActed {
        module: M.into(),
        seq,
        result: Ok(()),
    });
    w.frames(vec![]);
    assert!(!w.hub.tabs.is_open(&child("c2")));
    assert!(!w.has(Role::ListItem, "Tax notes"), "its row goes too");
    assert!(w.has(Role::ListItem, "Weekend menu plan"));
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn a_refused_delete_says_why_and_keeps_the_tab() {
    let mut w = Win::acted("column-act-refused");
    w.open_row("Tax notes", "Tax notes");
    w.ask_delete();
    w.press(Role::Button, FOREVER);
    let seq = w.actions().pop().expect("sent").seq;
    w.router.push(Inbound::ChildActed {
        module: M.into(),
        seq,
        result: Err(ChildError::default()),
    });
    w.frames(vec![]);
    assert!(w.hub.tabs.is_open(&child("c2")));
    assert!(
        w.said(hideout_panels::CHILD_ACT_FAILED),
        "{:?}",
        node_labels(&w.out)
    );
    let _ = std::fs::remove_dir_all(&w.dir);
}

// ---- a thing gone for good leaves no tab and no title (v1.38) ----

impl Win {
    /// What the hub saved of its tabs.
    fn saved_tabs(&self) -> String {
        std::fs::read_to_string(self.dir.join("tabs.toml")).unwrap_or_default()
    }

    /// Whether `words` shows anywhere: a tab, the window's title, any drawn text or name.
    fn shows(&self, words: &str) -> bool {
        self.hub.title.contains(words)
            || self.names(Role::Tab).iter().any(|t| t.contains(words))
            || node_labels(&self.out).iter().any(|l| l.contains(words))
            || drawn(&self.out).iter().any(|l| l.contains(words))
    }

    fn gone_signal(&mut self, panel: &str) {
        self.router.push(Inbound::ChildGone {
            module: M.into(),
            gone: serde_json::from_value(json!({ "panel": panel })).unwrap(),
        });
        self.frames(vec![]);
    }
}

#[test]
fn the_apps_gone_signal_closes_the_tab_at_once_and_forgets_it() {
    let mut w = Win::acted("column-gone-signal");
    w.open_row("Weekend menu plan", "Weekend menu plan");
    w.open_row("Tax notes", "Tax notes");
    assert!(w.hub.title.contains("Tax notes"));
    // Deleted outside Hideout: the app says so, and no click is needed.
    w.gone_signal("chat.c2");
    assert!(!w.hub.tabs.is_open(&child("c2")));
    assert!(
        !w.shows("Tax notes"),
        "{:?} {}",
        w.names(Role::Tab),
        w.hub.title
    );
    assert!(!w.saved_tabs().contains("chat.c2"), "{}", w.saved_tabs());
    // Ctrl+Shift+T can't bring it back.
    w.frames(vec![key(Key::T, Modifiers::COMMAND | Modifiers::SHIFT)]);
    assert!(!w.hub.tabs.is_open(&child("c2")));
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn a_gone_answer_closes_the_tab_with_no_click() {
    let mut w = Win::acted("column-gone-answer");
    w.open_row("Weekend menu plan", "Weekend menu plan");
    w.press(Role::ListItem, "Tax notes");
    let call = w.calls().pop().expect("asked for");
    w.router.push(Inbound::ChildOpened {
        module: M.into(),
        seq: call.seq,
        result: Err(ChildError {
            id: Some("ui.gone".into()),
            reason: "This conversation is gone. Close this tab.".into(),
        }),
    });
    w.frames(vec![]);
    assert!(!w.hub.tabs.is_open(&child("c2")));
    assert!(!w.shows("Tax notes"));
    assert!(!w.shows("Close this tab"));
    assert!(!w.saved_tabs().contains("chat.c2"));
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn a_confirmed_delete_leaves_nothing_saved() {
    let mut w = Win::acted("column-gone-saved");
    w.open_row("Tax notes", "Tax notes");
    assert!(w.saved_tabs().contains("chat.c2"));
    w.ask_delete();
    w.press(Role::Button, FOREVER);
    let seq = w.actions().pop().expect("sent").seq;
    w.router.push(Inbound::ChildActed {
        module: M.into(),
        seq,
        result: Ok(()),
    });
    w.frames(vec![]);
    assert!(!w.saved_tabs().contains("chat.c2"), "{}", w.saved_tabs());
    assert!(!w.shows("Tax notes"));
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn a_child_pages_title_is_never_saved_nor_shown_from_before() {
    let mut first = Win::acted("column-gone-restore");
    first.open_row("Weekend menu plan", "Weekend menu plan");
    first.open_row("Tax notes", "Tax notes");
    first.frames(vec![]);
    let saved = first.saved_tabs();
    assert!(
        saved.contains("chat.c2") && saved.contains("chat.c1"),
        "{saved}"
    );
    assert!(
        !saved.contains("Tax notes") && !saved.contains("Weekend"),
        "{saved}"
    );
    let dir = first.dir.clone();
    drop(first);

    // Both were deleted while Hideout was closed. Before the app runs, no old title shows.
    let mut w = Win::at(dir, false);
    assert!(w.hub.tabs.is_open(&child("c1")) && w.hub.tabs.is_open(&child("c2")));
    assert!(
        !w.shows("Tax notes") && !w.shows("Weekend"),
        "{:?}",
        w.names(Role::Tab)
    );
    // The app starts and lists everything it has: the tab not on screen goes unseen.
    w.router.push(register(M, "Art", "chat", ENTRY));
    w.router.push(list(json!({"panel": "chat", "groups": [
        {"id": "all", "title": "All", "rows": [{"id": "c3", "title": "Old thing"}]}]})));
    w.frames(vec![]);
    assert!(!w.hub.tabs.is_open(&child("c1")), "not listed: gone");
    // The one on screen is asked for, and the app says it is gone.
    let call = w.calls().into_iter().find(|c| c.params.panel == "chat.c2");
    if let Some(call) = call {
        w.router.push(Inbound::ChildOpened {
            module: M.into(),
            seq: call.seq,
            result: Err(ChildError {
                id: Some("ui.gone".into()),
                reason: String::new(),
            }),
        });
        w.frames(vec![]);
    }
    assert!(!w.hub.tabs.is_open(&child("c2")));
    assert!(!w.shows("Tax notes") && !w.shows("Weekend"));
    let saved = w.saved_tabs();
    assert!(
        !saved.contains("chat.c1") && !saved.contains("chat.c2"),
        "{saved}"
    );
    let _ = std::fs::remove_dir_all(&w.dir);
}

#[test]
fn an_older_files_child_titles_never_show_and_leave_the_file() {
    let dir = temp_dir("column-gone-old-file");
    std::fs::create_dir_all(&dir).unwrap();
    let old = format!(
        "active = 0\n\n[[tab]]\nmodule = \"{M}\"\npanel = \"chat.c9\"\ntitle = \"Secret plans\"\n"
    );
    std::fs::write(dir.join("tabs.toml"), old).unwrap();
    let mut w = Win::at(dir, false);
    assert!(w.hub.tabs.is_open(&child("c9")));
    assert!(
        !w.shows("Secret plans"),
        "{:?} {}",
        w.names(Role::Tab),
        w.hub.title
    );
    w.frames(vec![]);
    assert!(
        !w.saved_tabs().contains("Secret plans"),
        "{}",
        w.saved_tabs()
    );
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// The drop writes `tabs.toml` there and then: no frame end, no exit and no save call after it,
/// so a Hideout killed right after a delete still has the tab gone on its next start.
#[test]
fn a_dropped_tab_is_gone_from_the_file_before_anything_else_runs() {
    let mut w = Win::acted("column-gone-sync");
    w.open_row("Tax notes", "Tax notes");
    assert!(w.saved_tabs().contains("chat.c2"));
    let gone = serde_json::from_value(json!({"panel": "chat.c2"})).unwrap();
    w.hub.panels.child_reported_gone(M, &gone);
    assert!(w.hub.drain_child_tabs());
    // Read straight away: nothing else has run.
    assert!(!w.saved_tabs().contains("chat.c2"), "{}", w.saved_tabs());
    assert!(!w.dir.join("tabs.toml.tmp").exists(), "renamed into place");
    // And a hub started on that folder (as after a kill) doesn't bring it back.
    let dir = w.dir.clone();
    drop(w);
    let w = Win::at(dir, false);
    assert!(!w.hub.tabs.is_open(&child("c2")));
    let _ = std::fs::remove_dir_all(&w.dir);
}

// ---- UX review of #1749: F1 and F2 ----

impl Win {
    /// The bounds of the node `label` of `role`, top and bottom.
    fn span(&self, role: Role, label: &str) -> (f64, f64) {
        let id = self.id(role, label);
        let update = self.out.platform_output.accesskit_update.as_ref().unwrap();
        let b = update
            .nodes
            .iter()
            .find(|(n, _)| *n == id)
            .and_then(|(_, n)| n.bounds())
            .expect("bounds");
        (b.y0, b.y1)
    }

    /// Hovers the row `title`, presses its Delete, confirms, and the app says it is gone.
    fn delete_row(&mut self, title: &str) {
        self.hover(Role::ListItem, title);
        self.press(Role::Button, &format!("Delete {title}"));
        self.press(Role::Button, FOREVER);
        let sent = self.actions();
        assert_eq!(sent.len(), 1, "sent");
        self.router.push(Inbound::ChildActed {
            module: M.into(),
            seq: sent[0].seq,
            result: Ok(()),
        });
        self.frames(vec![]);
    }
}

/// F1: a confirm opened on the last row of a long list is scrolled into view.
#[test]
fn a_confirm_on_the_last_row_of_a_long_list_is_brought_into_view() {
    let mut w = Win::bare("column-act-scroll");
    let delete = json!({"label": "Delete", "ask": ASK, "confirm": FOREVER});
    let rows: Vec<Value> = (0..40)
        .map(|i| json!({"id": format!("r{i}"), "title": format!("Talk {i}"), "action": delete}))
        .collect();
    w.router.push(list(
        json!({"panel": "chat", "groups": [{"id": "all", "title": "All", "rows": rows}]}),
    ));
    w.hub.open(TabId::panel(M, "chat"));
    w.frames(vec![]);
    w.focus_on(Role::ListItem, "Talk 39");
    w.press(Role::Button, "Delete Talk 39");
    assert!(w.has(Role::AlertDialog, "Delete Talk 39"));
    let (top, bottom) = w.span(Role::Button, column::ASK_CANCEL);
    assert!(top >= 0.0 && bottom <= 640.0, "Cancel at {top}..{bottom}");
    assert_eq!(w.focused().as_deref(), Some(column::ASK_CANCEL));
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// F2: deleting a group's only row keeps the keyboard focus in the list: the group's New, else
/// the next group's first row, else the list's New.
#[test]
fn deleting_a_groups_only_row_keeps_the_focus_in_the_list() {
    let delete = json!({"label": "Delete", "ask": ASK, "confirm": FOREVER});
    let lone = |new: Option<&str>| {
        let mut solo = json!({"id": "solo", "title": "Pinned",
                              "rows": [{"id": "c1", "title": "Lone talk", "action": delete}]});
        if let Some(new) = new {
            solo["new"] = json!(new);
        }
        json!({"panel": "chat", "new": "New conversation", "groups": [solo,
            {"id": "rest", "title": "Rest", "rows": [
                {"id": "c2", "title": "Tax notes", "action": delete}]}]})
    };
    let mut w = Win::bare("column-act-lone");
    w.hub.open(TabId::panel(M, "chat"));
    // The group's own New.
    w.router.push(list(lone(Some("New here"))));
    w.frames(vec![]);
    w.delete_row("Lone talk");
    assert_eq!(w.focused().as_deref(), Some("+ New here"));
    // No New on the group: the next group's first row.
    w.router.push(list(lone(None)));
    w.frames(vec![]);
    w.delete_row("Lone talk");
    assert_eq!(w.focused().as_deref(), Some("Tax notes"));
    // The last group, alone and with no New of its own: the list's New.
    w.delete_row("Tax notes");
    assert_eq!(w.focused().as_deref(), Some("+ New conversation"));
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// A page `chat` with one picture tile that opens the row `child` (contract 1.49).
fn page_with_tile(child: &str) -> Vec<Inbound> {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let hash = "a".repeat(64);
    let params = serde_json::from_value(json!({"instance": "i1", "panels": [
        {"id": "chat", "slot": "page", "title": ENTRY, "icon": "x",
         "tree": {"type": "column", "id": "root", "children": [
            {"type": "image", "id": "pic", "props": {
                "hash": hash, "aspect": 1.0, "width": 160, "label": "A sunset",
                "opens": format!("child:{child}")}}]}}]}))
    .unwrap();
    vec![
        Inbound::AssetPut {
            call: 3,
            module: M.into(),
            asset: serde_json::from_value(json!({"hash": hash, "mime": "image/png", "data": PNG}))
                .unwrap(),
        },
        Inbound::Register {
            call: 2,
            module: M.into(),
            name: "Art".into(),
            declared: None,
            actions: None,
            params,
        },
    ]
}

#[test]
fn a_tile_with_opens_opens_its_own_apps_row_page_and_a_missing_row_opens_no_tab() {
    let mut w = Win::listed("tile-opens");
    for p in page_with_tile("c2") {
        w.router.push(p);
    }
    w.frames(vec![]);
    w.hub.open(TabId::panel(M, "chat"));
    w.frames(vec![]);
    let tabs = w.hub.tabs.tabs().len();
    // The click is the tile's, by its name; the page is asked of the tile's own app.
    w.press(Role::Image, "A sunset");
    assert_eq!(w.active(), child("c2"));
    let call = w.calls().pop().expect("the page is asked for");
    assert_eq!(
        (call.module.as_str(), call.params.panel.as_str()),
        (M, "chat.c2")
    );
    w.answer(call.seq, None, "Tax notes");
    assert!(w.said("Tax notes page."));

    // A row that is not in the list opens no tab, asks nothing, and the page says so.
    let mut w = Win::listed("tile-missing");
    for p in page_with_tile("c9") {
        w.router.push(p);
    }
    w.frames(vec![]);
    w.hub.open(TabId::panel(M, "chat"));
    w.frames(vec![]);
    let tabs_before = w.hub.tabs.tabs().len();
    w.press(Role::Image, "A sunset");
    assert_eq!(w.hub.tabs.tabs().len(), tabs_before, "{tabs}");
    assert!(w.calls().is_empty());
    assert!(w.said("Art no longer lists that page. Open it from the list instead."));
    assert_eq!(w.active(), TabId::panel(M, "chat"));
    let _ = std::fs::remove_dir_all(&w.dir);
}
