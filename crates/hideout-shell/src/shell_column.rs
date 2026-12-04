// SPDX-License-Identifier: MIT
//! The list column beside the rail (§5.10, spec v1.33): the rows an app listed under one of its
//! pages, their marks, New, and the tabs of the child pages the rows open. The hub draws all of
//! it; the app's words are plain text.
//!
//! An "entry" here is the rail entry's panel: the page panel a list is under. A child page
//! (`<panel>.<child>`) belongs to the entry of its parent.

use super::*;
use crate::prefs::ColumnPrefs;
use hideout_contract::children;
use hideout_contract::messages::{ChildGroup, ChildRow, Mark as RowMark, UiChildren};
use hideout_panels::ChildTab;

pub(super) const HIDE_LIST: &str = "Hide the list";
pub(super) const SHOW_LIST: &str = "Show the list";
/// A list the app has not sent since the hub started.
pub(super) const LIST_STARTING: &str = "Starting\u{2026}";
/// A list the app sent with no rows and no notes.
pub(super) const LIST_EMPTY: &str = "Nothing here yet.";
const HIDE_GLYPH: &str = "\u{2039}";
const SHOW_GLYPH: &str = "\u{203A}";
const FOLDED_GLYPH: &str = "\u{25B8}";
const OPEN_GLYPH: &str = "\u{25BE}";
const CLOSE_GLYPH: &str = "\u{00D7}";
/// A palette entry's target for a row of a list (opaque to the palette).
const CHILD_TARGET: &str = "hub.child:";

/// A row's height, and a marked row's with its second line.
const ROW_H: f32 = 32.0;
const MARKED_H: f32 = 46.0;
/// The height of a group header's New button.
const GROUP_NEW_H: f32 = 24.0;
/// The room left of a row's title for its mark, and right of it for its close button.
const MARK_W: f32 = 22.0;
const CLOSE_W: f32 = 24.0;

/// What the window keeps for the column.
#[derive(Default)]
pub(super) struct Column {
    /// The choices kept in `hideout.toml` `[column]`.
    pub(super) prefs: ColumnPrefs,
    /// What of `prefs` was last handed to the settings writer.
    saved: ColumnPrefs,
    /// The last frame had room for the column beside the page.
    wide: bool,
    /// In a narrow window: the entry whose list lies over the page.
    overlay: Option<PanelKey>,
    /// The entry whose list was drawn this frame.
    shown: Option<PanelKey>,
    /// The entry whose New was pressed and not answered yet: a refusal must be seen.
    asked_new: Option<PanelKey>,
}

impl Column {
    pub(super) fn new(prefs: ColumnPrefs) -> Self {
        Self {
            saved: prefs.clone(),
            prefs,
            ..Self::default()
        }
    }
}

/// An entry's key in `[column]`.
fn entry_id(k: &PanelKey) -> String {
    format!("{}/{}", k.module, k.panel)
}

fn child_key(entry: &PanelKey, row: &str) -> PanelKey {
    PanelKey::new(&entry.module, children::panel_id(&entry.panel, row))
}

/// The dimming beside the column when it lies over a narrow window's page.
fn scrim(dark: bool) -> egui::Color32 {
    egui::Color32::from_black_alpha(if dark { 120 } else { 56 })
}

fn tab_of(key: &PanelKey) -> TabId {
    TabId::panel(&key.module, &key.panel)
}

/// Whether `key` is a registered page panel that is no child page.
fn is_page(panels: &PanelHost, key: &PanelKey) -> bool {
    panels
        .panel(key)
        .is_some_and(|p| p.slot == Slot::Page && p.child.is_none())
}

/// The registered page panel `key` would be a child page of.
pub(super) fn parent_in(panels: &PanelHost, key: &PanelKey) -> Option<PanelKey> {
    let (parent, _) = children::split(&key.panel)?;
    let parent = PanelKey::new(&key.module, parent);
    is_page(panels, &parent).then_some(parent)
}

/// Each row of a list once: one row may be in two groups.
fn unique_rows(list: &UiChildren) -> Vec<&ChildRow> {
    let mut seen = HashSet::new();
    list.groups
        .iter()
        .flat_map(|g| g.rows.iter())
        .filter(|r| seen.insert(r.id.as_str()))
        .collect()
}

/// What a rail entry's list adds up to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Summary {
    pub(super) need: usize,
    pub(super) working: usize,
}

impl Summary {
    pub(super) fn of(list: &UiChildren) -> Self {
        let rows = unique_rows(list);
        let count = |m: RowMark| rows.iter().filter(|r| r.mark == m).count();
        Self {
            need: count(RowMark::Attention),
            working: count(RowMark::Running),
        }
    }

    /// The words after the entry's name: ", 1 needs a look, 1 working"; only the parts that
    /// are not zero.
    pub(super) fn words(&self) -> String {
        let mut out = String::new();
        match self.need {
            0 => {}
            1 => out.push_str(", 1 needs a look"),
            n => out.push_str(&format!(", {n} need a look")),
        }
        if self.working > 0 {
            out.push_str(&format!(", {} working", self.working));
        }
        out
    }

    /// The entry's look with the list's mark on it: the dot if any row asks for a look, else
    /// the ring while one is running. A state mark of the app itself (stopped) stays.
    pub(super) fn mark(&self, mut look: Look) -> Look {
        if look.state != TabState::Live {
            return look;
        }
        if self.need > 0 {
            look.mark = Mark::Attention;
        } else if self.working > 0 {
            look.state = TabState::Busy("Working".into());
        }
        look
    }
}

/// A row's accessible name: what it shows.
pub(super) fn row_name(row: &ChildRow) -> String {
    match (row.mark, row.said.as_deref()) {
        (RowMark::None, _) | (_, None) => row.title.clone(),
        (_, Some(said)) => format!("{}, {said}", row.title),
    }
}

/// What the user did in the column this frame.
enum Pick {
    Row(String, String),
    Close(String),
    /// New, on the list or on the header of this group.
    New(Option<String>),
    Hide,
    Fold(String),
}

impl Hub {
    /// The entry `id` belongs to: a child page's parent, else the panel itself. `None` for a
    /// hub page.
    pub(super) fn entry_of(&self, id: &TabId) -> Option<PanelKey> {
        let key = key_of(id)?;
        let parent = match self.panels.panel(&key) {
            Some(p) => p.child.as_ref().map(|c| c.parent().to_string()),
            None => children::split(&key.panel).map(|(parent, _)| parent.to_string()),
        };
        Some(match parent {
            Some(parent) => PanelKey::new(&key.module, parent),
            None => key,
        })
    }

    /// The page panel a tab that names a child page would be opened under, when it is here.
    fn parent_page(&self, id: &TabId) -> Option<PanelKey> {
        parent_in(&self.panels, &key_of(id)?)
    }

    /// Whether the entry has a list column: the app sent a list, or did in an earlier run (the
    /// column then waits for it), or one of its child pages is open.
    pub(super) fn has_column(&self, entry: &PanelKey) -> bool {
        is_page(&self.panels, entry)
            && (self.panels.children(entry).is_some()
                || self.column.prefs.lists.contains(&entry_id(entry))
                || self.tabs.tabs().iter().any(|t| {
                    key_of(&t.id).is_some_and(|k| {
                        k.module == entry.module
                            && children::split(&k.panel).is_some_and(|(p, _)| p == entry.panel)
                    })
                }))
    }

    /// The entry of the tab on screen, when it has a list column.
    pub(super) fn active_column(&self) -> Option<PanelKey> {
        let entry = self.entry_of(self.tabs.active_id()?)?;
        self.has_column(&entry).then_some(entry)
    }

    /// The entry with a column that is not drawn now (the header offers it).
    pub(super) fn hidden_column(&self) -> Option<PanelKey> {
        self.active_column()
            .filter(|k| self.column.shown.as_ref() != Some(k))
    }

    pub(super) fn show_column(&mut self, entry: &PanelKey) {
        if self.column.wide {
            self.column.prefs.hidden.remove(&entry_id(entry));
        } else {
            self.column.overlay = Some(entry.clone());
        }
    }

    fn hide_column(&mut self, entry: &PanelKey) {
        if self.column.wide {
            self.column.prefs.hidden.insert(entry_id(entry));
        } else {
            self.column.overlay = None;
        }
    }

    /// Opens `id`, or switches to its tab; a tab in its own window is brought forward.
    fn bring(&mut self, id: TabId) {
        match self.tabs.position(&id) {
            Some(i) if self.tabs.tabs()[i].popped => self.focus_popout(&id),
            Some(i) => self.apply(Action::Activate(i)),
            None => self.open(id),
        }
    }

    /// A press on a rail icon. For an entry with a list: pressing the one on screen hides or
    /// shows its column; another opens the tab it showed last.
    pub(super) fn press_rail(&mut self, target: TabId) {
        let Some(entry) = key_of(&target).filter(|k| self.has_column(k)) else {
            self.bring(target);
            return;
        };
        let active = self.tabs.active_id().cloned();
        if let Some(active) = active.filter(|a| self.entry_of(a).as_ref() == Some(&entry)) {
            self.card_target = None;
            let popped = self
                .tabs
                .position(&active)
                .is_some_and(|i| self.tabs.tabs()[i].popped);
            if popped {
                self.focus_popout(&active);
            } else if self.column.shown.as_ref() == Some(&entry) {
                self.hide_column(&entry);
            } else {
                self.show_column(&entry);
            }
            return;
        }
        let last = self
            .column
            .prefs
            .last
            .get(&entry_id(&entry))
            .map(|panel| TabId::panel(&entry.module, panel))
            .filter(|id| self.tabs.is_open(id));
        self.bring(last.unwrap_or(target));
        if !self.column.wide {
            self.column.overlay = Some(entry);
        }
    }

    /// Shows the entry's own page when its column is not on screen, so a line on it is seen.
    fn reveal_notice(&mut self, entry: &PanelKey) {
        let noticed = self.panels.panel(entry).is_some_and(|p| p.notice.is_some());
        if noticed && self.column.shown.as_ref() != Some(entry) {
            self.bring(tab_of(entry));
        }
    }

    /// A row was picked (in the column or the palette): its child page's tab. The user's own
    /// open, so the page coming on screen counts as `open` (§4.6) as any page does; listing the
    /// rows starts nothing.
    pub(super) fn open_row(&mut self, entry: &PanelKey, row: &str, title: &str) {
        let key = child_key(entry, row);
        let id = tab_of(&key);
        let popped = self
            .tabs
            .position(&id)
            .is_some_and(|i| self.tabs.tabs()[i].popped);
        // Asks again for a page the app refused or called gone.
        if !self.panels.open_child(&key, title) {
            log::warn!("{}: {} could not be opened", key.module, key.panel);
            self.reveal_notice(entry);
            return;
        }
        if popped {
            self.focus_popout(&id);
        } else {
            self.bring(id);
        }
        self.column.overlay = None;
    }

    /// New on the entry's list, or on the header of its group `group`.
    pub(super) fn press_new(&mut self, entry: &PanelKey, group: Option<&str>) {
        self.panels.new_child_in(entry, group);
        if self.panels.panel(entry).is_some_and(|p| p.notice.is_some()) {
            self.reveal_notice(entry);
        } else {
            self.column.asked_new = Some(entry.clone());
            self.column.overlay = None;
        }
    }

    /// Ctrl+N: New, when the entry on screen has one.
    pub(super) fn column_keys(&mut self, ctx: &egui::Context) {
        let Some(entry) = self
            .active_column()
            .filter(|k| self.panels.children(k).is_some_and(|l| l.new.is_some()))
        else {
            return;
        };
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N)) {
            self.press_new(&entry, None);
        }
    }

    /// The tabs the panel host asks for: a page New made, or one it closed. Returns whether
    /// there were any.
    pub(super) fn drain_child_tabs(&mut self) -> bool {
        let asked = self.panels.take_child_tabs();
        let any = !asked.is_empty();
        for tab in asked {
            match tab {
                ChildTab::Open(key) => {
                    if self
                        .column
                        .asked_new
                        .as_ref()
                        .is_some_and(|e| e.module == key.module)
                    {
                        self.column.asked_new = None;
                    }
                    self.open(tab_of(&key));
                }
                ChildTab::Close(key) => {
                    let id = tab_of(&key);
                    if let Some(a) = self.asking.as_mut() {
                        a.retain(|x| x != &id);
                        if a.is_empty() {
                            self.asking = None;
                        }
                    }
                    if self.tabs.is_open(&id) {
                        self.closed(&[id]);
                    }
                }
            }
        }
        // New refused after the press: its words are on the entry's page and column.
        if let Some(entry) = self.column.asked_new.clone() {
            if self
                .panels
                .panel(&entry)
                .is_some_and(|p| p.notice.is_some())
            {
                self.column.asked_new = None;
                self.reveal_notice(&entry);
            }
        }
        any
    }

    /// A child page's tab that is on screen (restored, or brought back with Ctrl+Shift+T) and
    /// has no page yet: opened once its parent page is registered. Tabs that are not shown wait.
    /// Returns whether there were any.
    pub(super) fn wake_child_tabs(&mut self) -> bool {
        let active = self.tabs.active_id();
        let wanted: Vec<(TabId, String)> = self
            .tabs
            .tabs()
            .iter()
            .filter(|t| t.popped || Some(&t.id) == active)
            .filter(|t| self.parent_page(&t.id).is_some())
            .filter(|t| key_of(&t.id).is_some_and(|k| self.panels.panel(&k).is_none()))
            .map(|t| (t.id.clone(), t.title.clone()))
            .collect();
        let any = !wanted.is_empty();
        for (id, title) in wanted {
            let (Some(key), Some(parent)) = (key_of(&id), self.parent_page(&id)) else {
                continue;
            };
            if !self.panels.open_child(&key, &title) {
                // The refusal's words are on the parent page.
                self.closed(&[id]);
                self.open(tab_of(&parent));
            }
        }
        any
    }

    /// Keeps what the column remembers: which entries have a list and the tab each showed last.
    /// Saved only when it changed.
    pub(super) fn keep_column(&mut self) {
        let listed: Vec<String> = self
            .panels
            .in_slot(Slot::Page)
            .filter(|p| self.panels.children(&p.key).is_some())
            .map(|p| entry_id(&p.key))
            .collect();
        self.column.prefs.lists.extend(listed);
        let on = self
            .active_column()
            .zip(self.tabs.active_id().and_then(key_of));
        if let Some((entry, tab)) = on {
            self.column.prefs.last.insert(entry_id(&entry), tab.panel);
        }
        if self.column.prefs == self.column.saved {
            return;
        }
        self.column.saved = self.column.prefs.clone();
        let Ok(mut p) = self.shared.prefs.lock() else {
            return;
        };
        p.column = self.column.prefs.clone();
        self.shared.save_prefs(&p);
    }

    /// A removed app's choices go with it.
    pub(super) fn forget_column(&mut self, module: &str) {
        let prefix = format!("{module}/");
        let p = &mut self.column.prefs;
        for set in [&mut p.hidden, &mut p.lists, &mut p.folded] {
            set.retain(|k| !k.starts_with(&prefix));
        }
        p.last.retain(|k, _| !k.starts_with(&prefix));
        if self
            .column
            .overlay
            .as_ref()
            .is_some_and(|k| k.module == module)
        {
            self.column.overlay = None;
        }
        if self
            .column
            .asked_new
            .as_ref()
            .is_some_and(|k| k.module == module)
        {
            self.column.asked_new = None;
        }
    }

    /// The column of the entry on screen: beside the rail while the page keeps its least width,
    /// else over the page when the user asked for it.
    pub(super) fn column_ui(&mut self, ctx: &egui::Context, t: &Tokens) {
        let room = ctx.available_rect();
        self.column.wide = room.width() - crate::kit::COLUMN_LIST >= crate::kit::PAGE_MIN;
        self.column.shown = None;
        let entry = self.active_column();
        if self.column.wide || self.column.overlay != entry {
            self.column.overlay = None;
        }
        let Some(entry) = entry else { return };
        let frame = egui::Frame::new()
            .fill(c(t.chrome))
            .inner_margin(egui::Margin::same(8));
        if self.column.wide {
            if self.column.prefs.hidden.contains(&entry_id(&entry)) {
                return;
            }
            self.column.shown = Some(entry.clone());
            let picks = egui::SidePanel::left("hideout.column")
                .resizable(false)
                .exact_width(crate::kit::COLUMN_LIST)
                .frame(frame)
                .show(ctx, |ui| self.column_body(ui, t, &entry))
                .inner;
            self.picked(&entry, picks);
            return;
        }
        if self.column.overlay.is_none() {
            return;
        }
        if self.asking.is_none()
            && !self.palette.open
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.column.overlay = None;
            return;
        }
        self.column.shown = Some(entry.clone());
        let area = egui::Area::new(egui::Id::new("hideout.column.over"))
            .order(egui::Order::Foreground)
            .fixed_pos(room.min)
            .show(ctx, |ui| {
                // The page beside it is dimmed: the list lies over it. Paint only, so a press
                // there still reaches the page.
                let mut beside = room;
                beside.min.x += crate::kit::COLUMN_LIST;
                ui.painter()
                    .with_clip_rect(beside)
                    .rect_filled(beside, 0.0, scrim(t.dark));
                frame
                    .stroke(egui::Stroke::new(1.0_f32, c(t.border)))
                    .show(ui, |ui| {
                        // The frame's margins and stroke are outside the width asked for.
                        ui.set_width(crate::kit::COLUMN_LIST - 18.0);
                        ui.set_height(room.height() - 18.0);
                        self.column_body(ui, t, &entry)
                    })
                    .inner
            });
        // A press right of it goes to the page and takes the list away. (Left of it is the
        // rail, whose icon shows and hides it itself.)
        let beside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| p.x > area.response.rect.right())
        });
        if beside {
            self.column.overlay = None;
        }
        self.picked(&entry, area.inner);
    }

    fn picked(&mut self, entry: &PanelKey, pick: Option<Pick>) {
        match pick {
            Some(Pick::Row(id, title)) => self.open_row(entry, &id, &title),
            Some(Pick::Close(id)) => {
                let id = tab_of(&child_key(entry, &id));
                if let Some(i) = self.tabs.position(&id) {
                    self.apply(Action::Close(i));
                }
            }
            Some(Pick::New(group)) => self.press_new(entry, group.as_deref()),
            Some(Pick::Hide) => self.hide_column(entry),
            Some(Pick::Fold(group)) => {
                let k = format!("{}/{group}", entry_id(entry));
                if !self.column.prefs.folded.remove(&k) {
                    self.column.prefs.folded.insert(k);
                }
            }
            None => {}
        }
    }

    /// The column's header, New and groups. Draws only; what was pressed comes back.
    fn column_body(&self, ui: &mut egui::Ui, t: &Tokens, entry: &PanelKey) -> Option<Pick> {
        let panel = self.panels.panel(entry)?;
        let mut pick = None;
        let name = panel.title.clone();
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let hide = ui.button(HIDE_GLYPH).on_hover_text(HIDE_LIST);
                ui.ctx()
                    .accesskit_node_builder(hide.id, |n| n.set_label(HIDE_LIST));
                if hide.clicked() {
                    pick = Some(Pick::Hide);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let title = egui::RichText::new(&name).strong().color(c(t.text));
                    ui.add(egui::Label::new(title).truncate());
                });
            });
        });
        let list = self.panels.children(entry);
        // The app's own state, in the hub's words; its marks belong to the rows.
        let look = Look {
            mark: Mark::None,
            ..self.panel_look(panel, false)
        };
        let line = match look.state_line() {
            Some(line) => Some((line, matches!(look.state, TabState::Stopped(_)))),
            None if list.is_none() || panel.cold || panel.state != PanelState::Live => {
                Some((LIST_STARTING.to_string(), false))
            }
            None => None,
        };
        if let Some((line, stopped)) = line {
            let col = if stopped { t.danger } else { t.text_muted };
            ui.add(egui::Label::new(egui::RichText::new(line).color(c(col))).wrap());
        }
        let list = list?;
        // Greyed while there is no app to make it.
        let refusal = self.panels.new_refusal(&entry.module);
        if let Some(words) = &list.new {
            let button = egui::Button::new(format!("+ {words}"))
                .min_size(egui::vec2(ui.available_width(), crate::kit::CONTROL));
            let r = ui.add_enabled(refusal.is_none(), button);
            if say_refusal(ui, r, refusal.as_deref()).clicked() {
                pick = Some(Pick::New(None));
            }
        }
        // The entry's page shows its own notice; elsewhere the column does.
        let on_parent = self.tabs.active_id() == Some(&tab_of(entry));
        if let Some(notice) = panel.notice.as_ref().filter(|_| !on_parent) {
            ui.add(egui::Label::new(egui::RichText::new(notice).color(c(t.text))).wrap());
        }
        let bare = list
            .groups
            .iter()
            .all(|g| g.rows.is_empty() && g.note.is_none());
        if bare && panel.state == PanelState::Live && !panel.cold {
            ui.label(egui::RichText::new(LIST_EMPTY).color(c(t.text_muted)));
        }
        egui::ScrollArea::vertical()
            .id_salt(("hideout.column", entry_id(entry)))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let name = name.clone();
                    ui.ctx().accesskit_node_builder(ui.unique_id(), |n| {
                        n.set_role(egui::accesskit::Role::List);
                        n.set_label(name);
                    });
                    for group in &list.groups {
                        if let Some(p) = self.group_ui(ui, t, entry, group) {
                            pick = Some(p);
                        }
                    }
                });
            });
        pick
    }

    fn group_ui(
        &self,
        ui: &mut egui::Ui,
        t: &Tokens,
        entry: &PanelKey,
        group: &ChildGroup,
    ) -> Option<Pick> {
        let mut pick = None;
        let key = format!("{}/{}", entry_id(entry), group.id);
        let folded = self.column.prefs.folded.contains(&key);
        ui.add_space(crate::kit::GAP);
        let refusal = self.panels.new_refusal(&entry.module);
        if let Some(p) = group_header(ui, t, group, folded, refusal.as_deref()) {
            pick = Some(p);
        }
        if folded {
            return pick;
        }
        if let Some(note) = &group.note {
            let note = egui::RichText::new(note)
                .size(crate::kit::SMALL)
                .color(c(t.text_muted));
            ui.add(egui::Label::new(note).wrap());
        }
        for row in &group.rows {
            let id = tab_of(&child_key(entry, &row.id));
            let selected = self.tabs.active_id() == Some(&id);
            let closable = !selected && self.tabs.is_open(&id);
            let salt = ("hideout.row", entry_id(entry), &group.id, &row.id);
            let salt = ui.make_persistent_id(salt);
            match row_ui(ui, t, salt, row, selected, closable) {
                (_, true) => pick = Some(Pick::Close(row.id.clone())),
                (true, _) => pick = Some(Pick::Row(row.id.clone(), row.title.clone())),
                _ => {}
            }
        }
        pick
    }

    /// The rows of every list, for the palette: "<title> — <entry>", each row once.
    pub(super) fn palette_rows(&self) -> Vec<(Entry, PanelKey, ChildRow)> {
        let mut out = Vec::new();
        for p in self.panels.in_slot(Slot::Page) {
            let Some(list) = self.panels.children(&p.key) else {
                continue;
            };
            for row in unique_rows(list) {
                let target = format!(
                    "{CHILD_TARGET}{}/{}",
                    p.key.module,
                    children::panel_id(&p.key.panel, &row.id)
                );
                let label = format!("{} \u{2014} {}", row.title, p.title);
                out.push((Entry::new(target, label), p.key.clone(), row.clone()));
            }
        }
        out
    }

    /// The header's button for a column that is not drawn.
    pub(super) fn show_list_button(&mut self, ui: &mut egui::Ui) {
        let Some(entry) = self.hidden_column() else {
            return;
        };
        let show = ui.button(SHOW_GLYPH).on_hover_text(SHOW_LIST);
        ui.ctx()
            .accesskit_node_builder(show.id, |n| n.set_label(SHOW_LIST));
        if show.clicked() {
            self.show_column(&entry);
            ui.ctx().request_repaint();
        }
    }
}

/// A greyed New says why and what to do, on hover and to a screen reader; its name stays the
/// line it shows.
fn say_refusal(ui: &egui::Ui, button: egui::Response, why: Option<&str>) -> egui::Response {
    let Some(why) = why else { return button };
    ui.ctx()
        .accesskit_node_builder(button.id, |n| n.set_description(why));
    button.on_disabled_hover_text(why)
}

/// A group's header: its title, which folds it, and its own New button when it has one. The
/// button stands right of the title when both fit whole, and on its own line under it when not.
fn group_header(
    ui: &mut egui::Ui,
    t: &Tokens,
    group: &ChildGroup,
    folded: bool,
    refusal: Option<&str>,
) -> Option<Pick> {
    let mut pick = None;
    let glyph = if folded { FOLDED_GLYPH } else { OPEN_GLYPH };
    let line = format!("{glyph} {}", group.title);
    let new = group.new.as_ref().map(|words| format!("+ {words}"));
    let width = ui.available_width();
    let pad = 2.0 * ui.spacing().button_padding.x;
    let wide = |text: &str| {
        let (galley, _) = one_line(ui, text, crate::kit::SMALL, c(t.text), f32::INFINITY);
        galley.size().x + pad
    };
    let beside = new
        .as_deref()
        .map(|new| wide(&line) + ui.spacing().item_spacing.x + wide(new))
        .is_some_and(|both| both <= width);
    let small = |text: &str, color: Color32| {
        egui::RichText::new(text)
            .size(crate::kit::SMALL)
            .color(color)
    };
    let mut fold = |ui: &mut egui::Ui| {
        let words = small(&line, c(t.text_muted));
        let head = ui.add(egui::Button::new(words).frame(false).truncate());
        let title = group.title.clone();
        ui.ctx().accesskit_node_builder(head.id, |n| {
            n.set_label(title);
            n.set_expanded(!folded);
        });
        if head.clicked() {
            pick = Some(Pick::Fold(group.id.clone()));
        }
    };
    let mut pressed = false;
    let mut button = |ui: &mut egui::Ui, new: &str| {
        let words = small(new, c(t.text));
        // Lower than the list's own New.
        ui.spacing_mut().interact_size.y = GROUP_NEW_H;
        let r = ui.add_enabled(refusal.is_none(), egui::Button::new(words).truncate());
        pressed = say_refusal(ui, r, refusal).clicked();
    };
    match &new {
        Some(new) if beside => {
            ui.horizontal(|ui| {
                fold(ui);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    button(ui, new);
                });
            });
        }
        Some(new) => {
            fold(ui);
            ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                button(ui, new);
            });
        }
        None => fold(ui),
    }
    if pressed {
        pick = Some(Pick::New(Some(group.id.clone())));
    }
    pick
}

/// `text` on one line of at most `width`, cut with "…". Returns whether it was cut.
fn one_line(
    ui: &egui::Ui,
    text: &str,
    size: f32,
    color: Color32,
    width: f32,
) -> (Arc<egui::Galley>, bool) {
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_string(),
        egui::FontId::proportional(size),
        color,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    let galley = ui.painter().layout_job(job);
    let cut = galley.elided;
    (galley, cut)
}

/// One row: its mark, its title and, when marked, the app's words for the mark. Returns
/// (pressed, its close button pressed).
fn row_ui(
    ui: &mut egui::Ui,
    t: &Tokens,
    id: egui::Id,
    row: &ChildRow,
    selected: bool,
    closable: bool,
) -> (bool, bool) {
    let said = row.said.as_deref().filter(|_| row.mark != RowMark::None);
    let height = if said.is_some() { MARKED_H } else { ROW_H };
    let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), height));
    let close_id = id.with("close");
    // Read before the widgets: a Tab press moves the focus while they are made.
    let focused = ui.memory(|m| m.has_focus(id) || m.has_focus(close_id));
    let resp = ui.interact(rect, id, egui::Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    let fill = if selected {
        Some(crate::kit::raised(t))
    } else if hovered {
        Some(crate::kit::row_hover(t))
    } else {
        None
    };
    if let Some(fill) = fill {
        ui.painter()
            .rect_filled(rect, f32::from(crate::kit::RADIUS), c(fill));
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect,
            f32::from(crate::kit::RADIUS),
            egui::Stroke::new(1.5_f32, c(t.accent)),
            egui::StrokeKind::Inside,
        );
    }
    if selected {
        let bar = egui::Rect::from_min_max(
            egui::pos2(rect.left(), rect.top() + 6.0),
            egui::pos2(rect.left() + 3.0, rect.bottom() - 6.0),
        );
        ui.painter().rect_filled(bar, 1.5, c(t.accent));
    }
    let first = rect.top() + ROW_H / 2.0;
    let at = egui::pos2(rect.left() + 12.0, first);
    match row.mark {
        RowMark::None => {}
        RowMark::Running => {
            let ring = egui::Stroke::new(1.5_f32, c(t.accent));
            ui.painter()
                .add(egui::Shape::line(strip::ring_points(at, 5.0), ring));
        }
        RowMark::Attention => {
            ui.painter().circle_filled(at, 4.0, c(t.accent));
        }
        RowMark::Ok => {
            ui.painter().circle_filled(at, 4.0, c(t.ok));
        }
    }
    let show_close = closable && (hovered || focused || resp.has_focus());
    let x = rect.left() + MARK_W;
    let end = rect.right() - if show_close { CLOSE_W } else { 6.0 };
    let (title, mut cut) = one_line(ui, &row.title, crate::kit::BODY, c(t.text), end - x);
    let y = first - title.size().y / 2.0;
    ui.painter().galley(egui::pos2(x, y), title, c(t.text));
    if let Some(said) = said {
        let muted = c(t.text_muted);
        let (line, line_cut) = one_line(ui, said, crate::kit::SMALL, muted, end - x);
        cut |= line_cut;
        let y = rect.bottom() - 5.0 - line.size().y;
        ui.painter().galley(egui::pos2(x, y), line, muted);
    }
    let name = row_name(row);
    let label = name.clone();
    ui.ctx().accesskit_node_builder(id, |n| {
        n.set_role(egui::accesskit::Role::ListItem);
        n.set_label(label);
        n.set_selected(selected);
        n.add_action(egui::accesskit::Action::Click);
    });
    let resp = if cut { resp.on_hover_text(name) } else { resp };
    let mut closed = false;
    if show_close {
        let area = egui::Rect::from_center_size(
            egui::pos2(rect.right() - CLOSE_W / 2.0 - 2.0, first),
            egui::vec2(CLOSE_W - 2.0, CLOSE_W - 2.0),
        );
        let close = ui.interact(area, close_id, egui::Sense::click());
        let col = if close.hovered() || close.has_focus() {
            t.text
        } else {
            t.text_muted
        };
        ui.painter().text(
            area.center(),
            egui::Align2::CENTER_CENTER,
            CLOSE_GLYPH,
            egui::FontId::proportional(16.0),
            c(col),
        );
        if close.has_focus() {
            ui.painter().rect_stroke(
                area,
                f32::from(crate::kit::RADIUS),
                egui::Stroke::new(1.5_f32, c(t.accent)),
                egui::StrokeKind::Inside,
            );
        }
        let words = format!("Close {}", row.title);
        let label = words.clone();
        ui.ctx().accesskit_node_builder(close_id, |n| {
            n.set_role(egui::accesskit::Role::Button);
            n.set_label(label);
            n.add_action(egui::accesskit::Action::Click);
        });
        closed = close.on_hover_text(words).clicked();
    }
    (resp.clicked(), closed)
}
