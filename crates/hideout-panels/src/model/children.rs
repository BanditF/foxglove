// SPDX-License-Identifier: MIT
//! Child pages in the panel host (§5.10, spec v1.33): the list under a `page` panel, and the pages
//! its rows open. A child page is an ordinary page panel with the id `<panel>.<child>`, so view
//! state, patches, events, visibility, badges and streams work on it unchanged. What is new here
//! is where its tree comes from: the hub asks the app (`ui.child.open`) when the user opens one,
//! and again after the app registers as a new instance.
//!
//! Nothing here draws a list or a tab: the window reads [`PanelHost::children`], calls
//! [`PanelHost::open_child`], [`PanelHost::new_child`] and [`PanelHost::act_on_child`], and
//! drains [`PanelHost::take_child_tabs`].

use super::{cold_words, empty_tree, HostedPanel, PanelHost, PanelKey, PanelState, PatchGate};
use crate::tree;
use hideout_contract::children::{self, KEPT_CLOSED, OPEN_PAGES, REASON_BYTES, TITLE_CHARS};
use hideout_contract::error::{Error, ErrorId};
use hideout_contract::messages::{
    Badge, ChildFrom, ChildOpened, Mark, RowAction, UiChildAction, UiChildGone, UiChildOpen,
    UiChildSet, UiChildren, UiVisibility, Visibility,
};
use hideout_contract::module::{clean_line, Slot};
use hideout_contract::panel::{self, Node, Panel};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};

/// The body of a child page whose tree is not here yet.
pub const CHILD_OPENING: &str = "Opening\u{2026}";
/// The state line of a child page that waits for its app.
pub const CHILD_STARTING: &str = "Starting\u{2026}";
/// The reason shown when the app refused or did not answer without words of its own.
pub const CHILD_NO_ANSWER: &str = "The app didn't open this. Try again.";
/// The words of a child page the app says is gone, without words of its own.
pub const CHILD_GONE: &str = "This is gone. Close this tab.";
/// The reason shown when the app refused a row's action, or did not answer, without words of its
/// own (v1.38).
pub const CHILD_ACT_FAILED: &str = "The app didn't do that. Try again.";
/// The title of a child page whose thing is gone (v1.38): never the old one, which may name what
/// was deleted. Such a page closes in the frame it is told, so this is only ever a fallback.
pub const CHILD_GONE_TITLE: &str = "Deleted page";
/// The reason shown when the app's tree breaks the contract.
pub const CHILD_UNREADABLE: &str = "This page couldn't be shown. Try again.";
/// The title of a child page nothing has named yet.
const CHILD_UNTITLED: &str = "Opening\u{2026}";
/// The root id of the empty tree a child page has until the app sends one. A `.` keeps its view
/// state apart from the app's nodes.
const PLACEHOLDER: &str = "hub.child";

/// Where a child page's tree stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChildPhase {
    /// The app is not there to ask.
    Waiting,
    /// `ui.child.open` is on its way.
    Opening,
    /// The page shows the app's tree.
    Ready,
    /// The app says it is gone (`ui.gone`), in its words.
    Gone(String),
    /// The app refused, or did not answer, with the reason.
    Refused(String),
}

/// What makes a [`HostedPanel`] a child page.
#[derive(Debug)]
pub struct ChildPage {
    parent: String,
    phase: ChildPhase,
    /// The tree is the app's (possibly of an earlier instance), not the empty one.
    has_tree: bool,
    /// The instance that sent the held tree; the panel's own moves on as soon as another is
    /// asked.
    from: String,
    /// The `ui.child.open` in flight for it, 0 when none.
    call: u64,
    /// When it was last opened or shown, for the open cap.
    used: u64,
}

impl ChildPage {
    /// The id of the page panel it was opened under.
    pub fn parent(&self) -> &str {
        &self.parent
    }

    pub fn phase(&self) -> &ChildPhase {
        &self.phase
    }

    /// Whether the app's tree is not here, so the hub draws the page itself.
    pub fn bare(&self) -> bool {
        !self.has_tree
    }
}

/// One `ui.child.open` for an app. `seq` comes back with its result.
#[derive(Clone, Debug, PartialEq)]
pub struct ChildCall {
    pub seq: u64,
    pub module: String,
    pub params: UiChildOpen,
}

/// One `ui.child.action` for an app (v1.38): the user confirmed a row's action. `seq` comes back
/// with its result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildActionCall {
    pub seq: u64,
    pub module: String,
    pub params: UiChildAction,
}

/// An app's error answer to `ui.child.open`: `data.id` and `data.reason`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChildError {
    pub id: Option<String>,
    pub reason: String,
}

/// A tab the host asks the window to open or close.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChildTab {
    /// A child page made by New: show it.
    Open(PanelKey),
    /// Close this child page's tab: the user pressed Close tab, or the open cap took it.
    Close(PanelKey),
    /// Its thing is gone for good (v1.38): close the tab, shown or not, and forget it and its
    /// title, so neither Ctrl+Shift+T nor the saved tabs bring the old title back.
    Gone(PanelKey),
}

/// A line a tile's press left on its page (v1.49).
#[derive(Debug)]
struct TileSaid {
    page: PanelKey,
    child: String,
    words: String,
    /// The list had not arrived: any list makes the line untrue.
    no_list: bool,
}

/// A New in flight: the parent page and, for a page `new` button pressed on a child page, that
/// page (v1.51).
#[derive(Debug)]
struct NewAsk {
    parent: PanelKey,
    origin: Option<PanelKey>,
}

/// The host's record of lists, calls in flight and closed pages.
#[derive(Debug, Default)]
pub(super) struct Children {
    /// The last list for each page panel. Kept while the app is away, without marks.
    lists: HashMap<PanelKey, UiChildren>,
    /// The registered instance of each app that is there to ask.
    instances: HashMap<String, String>,
    /// `ui.child.open` for a page, by `seq`.
    opens: HashMap<u64, PanelKey>,
    /// `ui.child.open {new: true}`, by `seq`: the parent page, and (v1.51) the page a `new`
    /// button was pressed on when that is not the parent, so an app's refusal shows there too.
    news: HashMap<u64, NewAsk>,
    calls: Vec<ChildCall>,
    /// `ui.child.action` in flight, by `seq`: the child page it is for (v1.38).
    acts: HashMap<u64, PanelKey>,
    act_calls: Vec<ChildActionCall>,
    tabs: Vec<ChildTab>,
    /// Pages a `new` button's refusal was left on (v1.40): its words go when a New goes out.
    refused: Vec<PanelKey>,
    /// Lines a tile's press left on a page (v1.49): the page, the child asked for, the words and
    /// whether the list had not arrived. They go when a tile or row opens, and when a list
    /// arrives that makes them untrue.
    tile_said: Vec<TileSaid>,
    /// Page panels whose list arrived since the window last looked (v1.38): a restored tab of a
    /// child the list no longer has is dropped.
    listed: Vec<PanelKey>,
    /// Closed child pages whose view state is kept, oldest first.
    closed: VecDeque<PanelKey>,
    seq: u64,
    clock: u64,
}

impl Children {
    fn call(
        &mut self,
        module: &str,
        panel: &str,
        new: bool,
        group: Option<&str>,
        from: Option<ChildFrom>,
    ) -> u64 {
        self.seq += 1;
        self.calls.push(ChildCall {
            seq: self.seq,
            module: module.to_string(),
            params: UiChildOpen {
                panel: panel.to_string(),
                new: new.then_some(true),
                group: group.map(str::to_string),
                from,
            },
        });
        self.seq
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    /// Cached rows are drawn without marks until the app sends a list again. A row's `said`
    /// goes with its mark (it says what is going on, which may be stale); a row with no mark
    /// keeps its note, a fixed string of the app, so the row keeps its height.
    fn unmark(&mut self, module: &str) {
        for list in self
            .lists
            .iter_mut()
            .filter(|(k, _)| k.module == module)
            .map(|(_, list)| list)
        {
            for row in list.groups.iter_mut().flat_map(|g| g.rows.iter_mut()) {
                if row.mark != Mark::None {
                    row.mark = Mark::None;
                    row.said = None;
                }
            }
        }
    }

    pub(super) fn removed(&mut self, module: &str) {
        self.lists.retain(|k, _| k.module != module);
        self.instances.remove(module);
        self.opens.retain(|_, k| k.module != module);
        self.news.retain(|_, k| k.parent.module != module);
        self.calls.retain(|c| c.module != module);
        self.acts.retain(|_, k| k.module != module);
        self.act_calls.retain(|c| c.module != module);
        self.tabs.retain(
            |(ChildTab::Open(k) | ChildTab::Close(k) | ChildTab::Gone(k))| k.module != module,
        );
        self.closed.retain(|k| k.module != module);
        self.refused.retain(|k| k.module != module);
        self.listed.retain(|k| k.module != module);
    }
}

/// `raw` cleaned to one line of at most [`REASON_BYTES`] bytes.
fn reason_line(raw: &str) -> Option<String> {
    let mut line = clean_line(raw, REASON_BYTES)?;
    if line.len() > REASON_BYTES {
        let ellipsis = '\u{2026}';
        while line.len() > REASON_BYTES - ellipsis.len_utf8() {
            line.pop();
        }
        line.push(ellipsis);
    }
    Some(line)
}

fn placeholder() -> Node {
    Node {
        id: PLACEHOLDER.into(),
        ..empty_tree()
    }
}

impl PanelHost {
    /// The last list the app sent under the page panel `parent`.
    pub fn children(&self, parent: &PanelKey) -> Option<&UiChildren> {
        self.children.lists.get(parent)
    }

    /// The `ui.child.open` calls to send, oldest first.
    pub fn take_child_calls(&mut self) -> Vec<ChildCall> {
        std::mem::take(&mut self.children.calls)
    }

    /// The page panels whose list arrived since the last call (v1.38).
    pub fn take_listed(&mut self) -> Vec<PanelKey> {
        std::mem::take(&mut self.children.listed)
    }

    /// Whether the list under the child page `key`'s parent says for sure that the child is no
    /// longer there (v1.38): the list arrived, holds every row (no `more`) and not this one.
    pub fn unlisted(&self, key: &PanelKey) -> bool {
        let Some((parent, child)) = children::split(&key.panel) else {
            return false;
        };
        self.children
            .lists
            .get(&PanelKey::new(&key.module, parent))
            .is_some_and(|l| {
                l.more.is_none() && !l.groups.iter().flat_map(|g| &g.rows).any(|r| r.id == child)
            })
    }

    /// The title of the row that names the child page `key`, from the app's list on hand: the only
    /// title a child tab shows before its page is answered (v1.38).
    pub fn listed_title(&self, key: &PanelKey) -> Option<String> {
        self.row_title(key)
    }

    /// The tabs to open or close since the last call.
    pub fn take_child_tabs(&mut self) -> Vec<ChildTab> {
        std::mem::take(&mut self.children.tabs)
    }

    /// `ui.children` from `module` (§5.10): replaces the list under one of its page panels. A list
    /// for another panel, or one that breaks the contract, is ignored and logged.
    pub fn set_children(&mut self, module: &str, list: UiChildren) {
        let key = PanelKey::new(module, &list.panel);
        let page = self
            .panel(&key)
            .is_some_and(|p| p.slot == Slot::Page && p.child.is_none() && !p.cold);
        if !page {
            log::warn!(
                "{module}: ui.children for {} ignored: not a page panel",
                list.panel
            );
            return;
        }
        match children::accept(list) {
            Ok(list) => {
                self.children.lists.insert(key.clone(), list);
                self.untell_tiles(&key);
                self.title_from_rows(&key);
                if !self.children.listed.contains(&key) {
                    self.children.listed.push(key);
                }
            }
            Err(e) => log::warn!("{module}: ui.children on {} refused: {e}", key.panel),
        }
    }

    /// The title of the row that names the child page `key`, if its parent's list has one.
    fn row_title(&self, key: &PanelKey) -> Option<String> {
        let (parent, child) = children::split(&key.panel)?;
        let list = self
            .children
            .lists
            .get(&PanelKey::new(&key.module, parent))?;
        list.groups
            .iter()
            .flat_map(|g| &g.rows)
            .find(|r| r.id == child)
            .and_then(|r| clean_line(&r.title, TITLE_CHARS))
    }

    /// A list under `parent` arrived: its pages with no tree, or no title, take their row's.
    fn title_from_rows(&mut self, parent: &PanelKey) {
        let titles: Vec<(usize, String)> = self
            .panels
            .iter()
            .enumerate()
            .filter(|(_, p)| p.key.module == parent.module)
            .filter(|(_, p)| {
                p.child.as_ref().is_some_and(|c| {
                    c.parent == parent.panel
                        && !matches!(c.phase, ChildPhase::Gone(_))
                        && (c.bare() || p.title == CHILD_UNTITLED)
                })
            })
            .filter_map(|(i, p)| self.row_title(&p.key).map(|t| (i, t)))
            .collect();
        for (i, title) in titles {
            self.panels[i].title = title;
        }
    }

    /// The user opened the child page `key` (`<panel>.<child>`), by a row or a restored tab.
    /// `title` is shown until the app answers. Returns whether there is a page to show: not for
    /// an id that names no child, nor when every open page of the app has unsaved changes and
    /// the cap is reached.
    pub fn open_child(&mut self, key: &PanelKey, title: &str) -> bool {
        let Some((parent, _)) = children::split(&key.panel) else {
            return false;
        };
        let used = self.children.tick();
        // A row opening makes an earlier tile's line untrue.
        self.untell_module(&key.module, |_| true);
        if let Some(i) = self.index(key) {
            let Some(c) = self.panels[i].child.as_mut() else {
                return false;
            };
            c.used = used;
            if matches!(c.phase, ChildPhase::Gone(_) | ChildPhase::Refused(_)) {
                self.ask_child(i);
            }
            return true;
        }
        if !self.make_room(&key.module) {
            let name = self.module_name(&key.module);
            self.child_notice(
                &PanelKey::new(&key.module, parent),
                format!("Close a {name} page with unsaved changes first."),
            );
            return false;
        }
        let i = self.add_child(key, parent, title, used);
        self.ask_child(i);
        true
    }

    /// The user clicked, or pressed Enter on, a picture with `opens: "child:<child>"` (v1.49) on
    /// the page `from` of an app. The child is looked up only in the list that same app sent
    /// for the page's parent (the page itself, when it is not a child page), never in another
    /// app's. Returns the list's own panel and the row's title, to open as the row does; with no
    /// such row, nothing opens, and the page says so and what to do.
    pub fn tile_child(&mut self, from: &PanelKey, child: &str) -> Option<(PanelKey, String)> {
        let parent = children::split(&from.panel)
            .map(|(parent, _)| parent)
            .unwrap_or(&from.panel);
        let entry = PanelKey::new(&from.module, parent);
        let listed = self.children.lists.contains_key(&entry);
        let title = children::id_ok(child)
            .then(|| {
                self.row_title(&PanelKey::new(
                    &from.module,
                    children::panel_id(&entry.panel, child),
                ))
            })
            .flatten();
        let name = self.module_name(&from.module);
        match title {
            Some(title) => {
                // A line an earlier tile left is not true any more.
                self.untell_module(&from.module, |_| true);
                Some((entry, title))
            }
            None => {
                let (words, no_list) = if listed {
                    (
                        format!("{name} no longer lists that page. Open it from the list instead."),
                        false,
                    )
                } else {
                    (
                        format!("{name} is still sending its list. Try again in a moment."),
                        true,
                    )
                };
                self.child_notice(from, words.clone());
                self.children.tile_said.retain(|t| &t.page != from);
                self.children.tile_said.push(TileSaid {
                    page: from.clone(),
                    child: child.to_string(),
                    words,
                    no_list,
                });
                None
            }
        }
    }

    /// Takes away the tile lines of `module` that `gone` says are untrue, when still showing.
    fn untell_module(&mut self, module: &str, gone: impl Fn(&TileSaid) -> bool) {
        let said = std::mem::take(&mut self.children.tile_said);
        for t in said {
            if t.page.module == module && gone(&t) {
                if let Some(i) = self.index(&t.page) {
                    if self.panels[i].notice.as_deref() == Some(t.words.as_str()) {
                        self.panels[i].notice = None;
                    }
                }
            } else {
                self.children.tile_said.push(t);
            }
        }
    }

    /// A list for `entry` arrived: a "still sending" line goes, and so does a "no longer lists"
    /// line for a row it now holds.
    fn untell_tiles(&mut self, entry: &PanelKey) {
        let rows: Vec<String> = self
            .children
            .lists
            .get(entry)
            .map(|l| {
                l.groups
                    .iter()
                    .flat_map(|g| &g.rows)
                    .map(|r| r.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let parent = entry.panel.clone();
        self.untell_module(&entry.module, |t| {
            let of = children::split(&t.page.panel)
                .map(|(p, _)| p)
                .unwrap_or(&t.page.panel);
            of == parent && (t.no_list || rows.contains(&t.child))
        });
    }

    /// Why `module` can't be asked for a new page now, and what to do about it. The words of
    /// the notice a New leaves, and of a greyed New button; none when it can be asked.
    pub fn new_refusal(&self, module: &str) -> Option<String> {
        if self.children.instances.contains_key(module) {
            return None;
        }
        let name = self.module_name(module);
        Some(format!("{name} isn't running. Start it, then try again."))
    }

    /// The user pressed New on the list of the page panel `parent`.
    pub fn new_child(&mut self, parent: &PanelKey) {
        self.new_child_in(parent, None);
    }

    /// The user pressed New on the header of the list's group `group` (v1.34).
    pub fn new_child_in(&mut self, parent: &PanelKey, group: Option<&str>) {
        self.send_new(parent, group, None);
    }

    /// A New for `parent`. `press` is set only by a page `new` button (v1.51): the page and
    /// button the press came from, which go out as `from`, built here from the hub's own draw.
    fn send_new(
        &mut self,
        parent: &PanelKey,
        group: Option<&str>,
        press: Option<(&PanelKey, &str)>,
    ) {
        if self.children.news.values().any(|k| &k.parent == parent) {
            return;
        }
        if let Some(words) = self.new_refusal(&parent.module) {
            self.child_notice(parent, words);
            return;
        }
        // A refusal `new_pressed` left on a page, a child's too, goes when a New goes out.
        for key in std::mem::take(&mut self.children.refused) {
            if let Some(i) = self.index(&key) {
                self.panels[i].notice = None;
            }
        }
        if let Some(i) = self.index(parent) {
            self.panels[i].notice = None;
        }
        // A button id that is not an id to send (empty, over 128 bytes, hidden characters) makes
        // a plain New, as a hub of 1.17 sends: no `from`. The id text is never logged.
        if let Some((_, node)) = press.filter(|(_, n)| !children::from_node_ok(n)) {
            log::warn!(
                "{}: page new button id not sent as from ({} bytes)",
                self.module_name(&parent.module),
                node.len()
            );
        }
        let from = press
            .filter(|(_, node)| children::from_node_ok(node))
            .map(|(page, node)| ChildFrom {
                panel: page.panel.clone(),
                node: node.to_string(),
            });
        let seq = self
            .children
            .call(&parent.module, &parent.panel, true, group, from);
        let origin = press.map(|(page, _)| page).filter(|p| *p != parent);
        self.children.news.insert(
            seq,
            NewAsk {
                parent: parent.clone(),
                origin: origin.cloned(),
            },
        );
    }

    /// The user pressed a `new` button (v1.40) on the page panel `key`, with its `group`: the hub
    /// does what the list's New does for the app's list, which is the page's own, or for a child
    /// page the one it is under. A press that can't be answered leaves its words on the page
    /// the button is on, and sends nothing. (v1.51) The call carries `from`: the page `key` and the
    /// button `node`, both the hub's own, and an app's refusal shows on that page too.
    pub fn new_pressed(&mut self, key: &PanelKey, node: &str, group: Option<&str>) {
        let parent = children::split(&key.panel)
            .map(|(parent, _)| PanelKey::new(&key.module, parent))
            .unwrap_or_else(|| key.clone());
        let name = self.module_name(&key.module);
        let refusal = self.new_refusal(&key.module).or_else(|| {
            let Some(list) = self.children.lists.get(&parent) else {
                return Some(format!(
                    "{name} hasn't sent its list yet. Wait a moment, then press the button again."
                ));
            };
            let Some(new) = list.new.as_deref() else {
                return Some(format!(
                    "{name} can't start a new page from here. Restart {name}, then press the button again."
                ));
            };
            let known = group.is_none_or(|g| list.groups.iter().any(|x| x.id == g));
            (!known).then(|| {
                format!(
                    "That group is no longer in {name}'s list. Press {new} at the top of the list instead."
                )
            })
        });
        if let Some(words) = refusal {
            if key != &parent {
                self.child_notice(key, words.clone());
                self.children.refused.push(key.clone());
            }
            self.child_notice(&parent, words);
            self.children.refused.push(parent);
            return;
        }
        self.send_new(&parent, group, Some((key, node)));
    }

    /// **Try again** on a child page the app did not open.
    pub fn retry_child(&mut self, key: &PanelKey) {
        let refused = self.index(key).filter(|i| {
            self.panels[*i]
                .child
                .as_ref()
                .is_some_and(|c| matches!(c.phase, ChildPhase::Gone(_) | ChildPhase::Refused(_)))
        });
        if let Some(i) = refused {
            self.ask_child(i);
        }
    }

    /// **Close tab** on a child page that is gone: the page closes and the window is told. A page
    /// the app said is gone (`ui.gone`) is forgotten with it (v1.38).
    pub fn close_child_tab(&mut self, key: &PanelKey) {
        let Some(c) = self.panel(key).and_then(|p| p.child.as_ref()) else {
            return;
        };
        if matches!(c.phase, ChildPhase::Gone(_)) {
            self.forget_child(key);
            return;
        }
        self.close_panel(key);
        self.children.tabs.push(ChildTab::Close(key.clone()));
    }

    /// `ui.child.gone` from `module` (v1.38): the child's thing is gone, however it went. Its row
    /// leaves the list shown, a call in flight for it is dropped, and its page and tab close and
    /// are forgotten. An id that names no child is ignored and logged.
    pub fn child_reported_gone(&mut self, module: &str, gone: &UiChildGone) {
        let key = PanelKey::new(module, &gone.panel);
        if children::split(&key.panel).is_none() {
            log::warn!(
                "{module}: ui.child.gone for {} ignored: no child",
                gone.panel
            );
            return;
        }
        self.forget_child(&key);
    }

    /// `module`'s answer to the `ui.child.open` call `seq`. An answer to another app's call is
    /// ignored.
    pub fn child_result(
        &mut self,
        module: &str,
        seq: u64,
        result: Result<ChildOpened, ChildError>,
    ) {
        let asked = self
            .children
            .news
            .get(&seq)
            .map(|n| &n.parent)
            .or_else(|| self.children.opens.get(&seq));
        if asked.is_some_and(|k| k.module != module) {
            log::warn!("{module}: ui.child.open answer ignored: not its call");
            return;
        }
        if let Some(ask) = self.children.news.remove(&seq) {
            self.new_result(&ask, result);
            return;
        }
        let Some(key) = self.children.opens.remove(&seq) else {
            return;
        };
        let Some(i) = self.index(&key) else {
            return;
        };
        if self.panels[i].child.as_ref().is_none_or(|c| c.call != seq) {
            return;
        }
        match result {
            Ok(opened) => self.fill_child(i, Some(&opened.title), &opened.tree),
            // Gone for good (v1.38): the page and its tab close at once, no click, and nothing
            // keeps its title.
            Err(e) if e.id.as_deref() == Some(ErrorId::UiGone.id()) => {
                log::info!("{module}: {} is gone: {}", key.panel, e.reason);
                self.forget_child(&key);
            }
            Err(e) => {
                let words = reason_line(&e.reason).unwrap_or_else(|| CHILD_NO_ANSWER.into());
                self.drop_child_tree(i, ChildPhase::Refused(words));
            }
        }
    }

    /// The action of the row that names the child page `key`, when its list offers one (v1.38).
    pub fn row_action(&self, key: &PanelKey) -> Option<&RowAction> {
        let (parent, child) = children::split(&key.panel)?;
        let list = self
            .children
            .lists
            .get(&PanelKey::new(&key.module, parent))?;
        list.groups
            .iter()
            .flat_map(|g| &g.rows)
            .find(|r| r.id == child)
            .and_then(|r| r.action.as_ref())
    }

    /// The user confirmed the row action of the child `key` (v1.38): `ui.child.action` is sent,
    /// once. Nothing is sent for a row with no action. When the app is not there to ask, the
    /// parent page says so and what to do.
    pub fn act_on_child(&mut self, key: &PanelKey) {
        let Some((parent, _)) = children::split(&key.panel) else {
            return;
        };
        if self.row_action(key).is_none() || self.children.acts.values().any(|k| k == key) {
            return;
        }
        let parent = PanelKey::new(&key.module, parent);
        if let Some(words) = self.new_refusal(&key.module) {
            self.child_notice(&parent, words);
            return;
        }
        if let Some(i) = self.index(&parent) {
            self.panels[i].notice = None;
        }
        self.children.seq += 1;
        let seq = self.children.seq;
        self.children.act_calls.push(ChildActionCall {
            seq,
            module: key.module.clone(),
            params: UiChildAction {
                panel: key.panel.clone(),
            },
        });
        self.children.acts.insert(seq, key.clone());
    }

    /// The `ui.child.action` calls to send, oldest first (v1.38).
    pub fn take_child_actions(&mut self) -> Vec<ChildActionCall> {
        std::mem::take(&mut self.children.act_calls)
    }

    /// `module`'s answer to the `ui.child.action` call `seq` (v1.38). `Ok` says the thing is gone:
    /// its row leaves the list shown until the app sends the next one, and its page and tab
    /// close. A refusal's words go on the parent page.
    pub fn child_acted(&mut self, module: &str, seq: u64, result: Result<(), ChildError>) {
        if self
            .children
            .acts
            .get(&seq)
            .is_some_and(|k| k.module != module)
        {
            log::warn!("{module}: ui.child.action answer ignored: not its call");
            return;
        }
        let Some(key) = self.children.acts.remove(&seq) else {
            return;
        };
        let Some((parent, _)) = children::split(&key.panel) else {
            return;
        };
        if let Err(e) = result {
            let words = reason_line(&e.reason).unwrap_or_else(|| CHILD_ACT_FAILED.into());
            self.child_notice(&PanelKey::new(&key.module, parent), words);
            return;
        }
        self.forget_child(&key);
    }

    /// The child `key`'s thing is gone for good, however it went (v1.38): its row leaves the list
    /// shown, a row action in flight for it is dropped, its page closes, its kept view state
    /// goes, and the window closes and forgets every tab of it, shown or not.
    fn forget_child(&mut self, key: &PanelKey) {
        let Some((parent, child)) = children::split(&key.panel) else {
            return;
        };
        if let Some(list) = self
            .children
            .lists
            .get_mut(&PanelKey::new(&key.module, parent))
        {
            for group in &mut list.groups {
                group.rows.retain(|r| r.id != child);
            }
        }
        self.children.acts.retain(|_, k| k != key);
        self.children
            .act_calls
            .retain(|c| c.module != key.module || c.params.panel != key.panel);
        if self.panel(key).is_some_and(|p| p.child.is_some()) {
            self.close_panel(key);
        }
        self.children.closed.retain(|k| k != key);
        self.views.remove(key);
        self.children
            .tabs
            .retain(|t| t != &ChildTab::Open(key.clone()));
        self.children.tabs.push(ChildTab::Gone(key.clone()));
    }

    /// `ui.child.set` from `module`: replaces the tree of an open child page. For a page that is
    /// not open, or a tree that breaks the contract, it is ignored and logged.
    pub fn set_child(&mut self, module: &str, set: &UiChildSet) {
        let key = PanelKey::new(module, &set.panel);
        let open = self.index(&key).filter(|i| {
            self.panels[*i]
                .child
                .as_ref()
                .is_some_and(|c| c.phase == ChildPhase::Ready)
        });
        let Some(i) = open else {
            log::warn!("{module}: ui.child.set for {} ignored: not open", set.panel);
            return;
        };
        match self.child_tree(i, &set.tree) {
            Ok(tree) => self.put_child_tree(i, set.title.as_deref(), tree),
            Err(e) => log::warn!("{module}: ui.child.set on {} refused: {e}", set.panel),
        }
    }

    /// An app's refusal of a New: on the parent page and, for a page `new` button pressed on a
    /// child page (v1.51), on that page too. Both go when the next New goes out.
    fn new_refused(&mut self, ask: &NewAsk, words: String) {
        if let Some(origin) = &ask.origin {
            self.child_notice(origin, words.clone());
            if !self.children.refused.contains(origin) {
                self.children.refused.push(origin.clone());
            }
        }
        self.child_notice(&ask.parent, words);
        if !self.children.refused.contains(&ask.parent) {
            self.children.refused.push(ask.parent.clone());
        }
    }

    fn new_result(&mut self, ask: &NewAsk, result: Result<ChildOpened, ChildError>) {
        let parent = &ask.parent;
        let opened = match result {
            Ok(opened) => opened,
            Err(e) => {
                let words = reason_line(&e.reason).unwrap_or_else(|| CHILD_NO_ANSWER.into());
                self.new_refused(ask, words);
                return;
            }
        };
        let Some(child) = opened.child.as_deref().filter(|c| children::id_ok(c)) else {
            log::warn!(
                "{}: ui.child.open new answered without a child id",
                parent.module
            );
            self.new_refused(ask, CHILD_NO_ANSWER.into());
            return;
        };
        let key = PanelKey::new(&parent.module, children::panel_id(&parent.panel, child));
        let used = self.children.tick();
        let i = match self.index(&key) {
            // A registered panel of that id is not a child page: its tree stays its own.
            Some(i) if self.panels[i].child.is_none() => {
                log::warn!(
                    "{}: ui.child.open new named the registered panel {}",
                    key.module,
                    key.panel
                );
                self.new_refused(ask, CHILD_NO_ANSWER.into());
                return;
            }
            Some(i) => i,
            None => {
                if !self.make_room(&key.module) {
                    let name = self.module_name(&key.module);
                    self.child_notice(
                        parent,
                        format!("Close a {name} page with unsaved changes first."),
                    );
                    return;
                }
                self.add_child(&key, &parent.panel, &opened.title, used)
            }
        };
        let instance = self.children.instances.get(&key.module).cloned();
        self.panels[i].instance = instance.unwrap_or_default();
        self.fill_child(i, Some(&opened.title), &opened.tree);
        self.view_mut(&key).compose = true;
        self.children.tabs.push(ChildTab::Open(key));
    }

    fn child_notice(&mut self, parent: &PanelKey, words: String) {
        if let Some(i) = self.index(parent) {
            self.panels[i].notice = Some(words);
        }
    }

    /// A new child page with no tree yet. Its view state is found again if it was closed lately.
    fn add_child(&mut self, key: &PanelKey, parent: &str, title: &str, used: u64) -> usize {
        self.children.closed.retain(|k| k != key);
        self.closed.remove(key);
        // A page the user opens: nothing in its first tree appears (`focus_on_show`).
        self.views
            .entry(key.clone())
            .or_default()
            .show
            .forget_tree();
        let icon = self
            .panel(&PanelKey::new(&key.module, parent))
            .map(|p| p.icon.clone())
            .unwrap_or_default();
        // The row's title, else the one the caller had (a restored tab's).
        let title = self
            .row_title(key)
            .or_else(|| clean_line(title, TITLE_CHARS))
            .unwrap_or_else(|| CHILD_UNTITLED.into());
        self.panels.push(HostedPanel {
            key: key.clone(),
            module_name: self.module_name(&key.module),
            instance: String::new(),
            slot: Slot::Page,
            title,
            icon,
            tree: placeholder(),
            state: PanelState::Live,
            notice: None,
            badge: Badge::None,
            badge_count: None,
            cold: false,
            cold_note: None,
            child: Some(ChildPage {
                parent: parent.to_string(),
                phase: ChildPhase::Waiting,
                has_tree: false,
                from: String::new(),
                call: 0,
                used,
            }),
            gate: PatchGate::default(),
        });
        self.panels.len() - 1
    }

    /// Closes the least recently used child pages of `module` until one more fits, never one with
    /// unsaved changes. `false` when none may go.
    fn make_room(&mut self, module: &str) -> bool {
        loop {
            let open = self
                .panels
                .iter()
                .filter(|p| p.key.module == module && p.child.is_some())
                .count();
            if open < OPEN_PAGES {
                return true;
            }
            let oldest = self
                .panels
                .iter()
                .filter(|p| p.key.module == module && p.badge != Badge::Dirty)
                .filter_map(|p| p.child.as_ref().map(|c| (c.used, &p.key)))
                .min_by_key(|(used, _)| *used)
                .map(|(_, key)| key.clone());
            let Some(key) = oldest else {
                return false;
            };
            self.close_child_tab(&key);
        }
    }

    /// Asks the app for the page's tree, or leaves it waiting when the app is not there.
    fn ask_child(&mut self, i: usize) {
        let key = self.panels[i].key.clone();
        let quarantined = self.quarantined.contains(&key.module);
        let instance = self
            .children
            .instances
            .get(&key.module)
            .filter(|_| !quarantined)
            .cloned();
        self.children.opens.retain(|_, k| k != &key);
        self.children
            .calls
            .retain(|c| c.module != key.module || c.params.panel != key.panel);
        let (phase, call) = match instance {
            Some(instance) => {
                let seq = self
                    .children
                    .call(&key.module, &key.panel, false, None, None);
                self.children.opens.insert(seq, key.clone());
                self.panels[i].instance = instance;
                (ChildPhase::Opening, seq)
            }
            None => (ChildPhase::Waiting, 0),
        };
        // The app has not built this page yet: its `ui.visibility` follows the answer.
        self.sent_visibility.remove(&key);
        let p = &mut self.panels[i];
        p.notice = None;
        if let Some(c) = p.child.as_mut() {
            c.phase = phase;
            c.call = call;
        }
        self.settle_child(i, None);
    }

    /// Sets the panel state a child page's phase asks for. `gone` is the module state it greys
    /// with, when the caller knows it.
    fn settle_child(&mut self, i: usize, gone: Option<&str>) {
        let module = self.panels[i].key.module.clone();
        let Some(c) = self.panels[i].child.as_ref() else {
            return;
        };
        let state = gone
            .or_else(|| self.module_state(&module))
            .filter(|s| *s != "running")
            .unwrap_or("starting")
            .to_string();
        let there = self.children.instances.contains_key(&module);
        let next = if self.quarantined.contains(&module) {
            PanelState::Quarantined
        } else {
            match (&c.phase, c.has_tree) {
                (ChildPhase::Ready, _) if there => PanelState::Live,
                (ChildPhase::Ready, _) | (ChildPhase::Waiting, true) => PanelState::Greyed(state),
                (ChildPhase::Opening, true) => PanelState::Greyed("starting".into()),
                (ChildPhase::Waiting, false) => PanelState::Cold {
                    line: self.waiting_line(&module),
                },
                (ChildPhase::Opening, false) | (ChildPhase::Gone(_), _) => PanelState::Live,
                (ChildPhase::Refused(_), _) => PanelState::Live,
            }
        };
        self.panels[i].state = next;
    }

    /// The line of a child page that waits: "Starting…", or the cold page's line when the module
    /// is in a state that will not start by itself.
    fn waiting_line(&self, module: &str) -> String {
        let state = self.module_state(module);
        let stuck = matches!(
            state,
            Some(
                "off"
                    | "stopped"
                    | "install-failed"
                    | "crash-stopped"
                    | "crash-looped"
                    | "restarting"
                    | "revoked"
                    | "needs-hub"
                    | "waiting"
                    | "updating"
            )
        );
        let failed = self
            .facts
            .get(&format!("module.{module}.failed"))
            .and_then(Value::as_str);
        stuck
            .then(|| cold_words(state, failed, &self.module_name(module), false))
            .flatten()
            .map_or_else(|| CHILD_STARTING.to_string(), |(line, _)| line)
    }

    /// The app's tree for the child page `i`, checked as any page tree is.
    fn child_tree(&self, i: usize, value: &Value) -> Result<Node, Error> {
        let p = &self.panels[i];
        let over = |what: &str| Error::new(ErrorId::UiLimits, what.to_string());
        if panel::json_depth(value) > 2 * self.limits.depth + 2 {
            return Err(over("the tree is nested too deeply"));
        }
        let tree: Node =
            serde_json::from_value(value.clone()).map_err(|_| over("the tree can't be read"))?;
        let actions: Option<Vec<String>> = self
            .manifests
            .get(&p.key.module)
            .map(|m| m.actions.iter().map(|a| a.decl.id.clone()).collect());
        let candidate = Panel {
            id: p.key.panel.clone(),
            slot: Slot::Page,
            title: p.title.clone(),
            icon: p.icon.clone(),
            tree,
        };
        panel::validate_with(&candidate, &self.limits, actions.as_deref())?;
        if let Some(id) = tree::duplicate_id(&candidate.tree) {
            return Err(over(&format!("node id {id} used twice")));
        }
        Ok(candidate.tree)
    }

    fn fill_child(&mut self, i: usize, title: Option<&str>, value: &Value) {
        match self.child_tree(i, value) {
            Ok(tree) => self.put_child_tree(i, title, tree),
            Err(e) => {
                let key = &self.panels[i].key;
                log::warn!("{}: ui.child.open {} refused: {e}", key.module, key.panel);
                self.drop_child_tree(i, ChildPhase::Refused(CHILD_UNREADABLE.into()));
            }
        }
    }

    /// The page takes `tree`, keeping its view state by node id (§5.6).
    fn put_child_tree(&mut self, i: usize, title: Option<&str>, tree: Node) {
        let key = self.panels[i].key.clone();
        let p = &mut self.panels[i];
        // Nodes stay only in a tree the same instance replaces with another of its own.
        let old = p
            .child
            .as_ref()
            .filter(|c| c.has_tree && c.from == p.instance)
            .map(|_| &p.tree);
        let view = self.views.entry(key.clone()).or_default();
        view.registered(old, &tree);
        view.rebuilt(&tree);
        view.show
            .tree(&tree, !self.told_visibility || self.shown.contains(&key));
        self.secrets_typed.drop_panel(&key);
        if let Some(title) = title.and_then(|t| clean_line(t, TITLE_CHARS)) {
            p.title = title;
        }
        p.tree = tree;
        p.notice = None;
        p.gate = PatchGate::default();
        if let Some(c) = p.child.as_mut() {
            c.phase = ChildPhase::Ready;
            c.has_tree = true;
            c.from.clone_from(&p.instance);
            c.call = 0;
        }
        self.settle_child(i, None);
        self.sync_visibility();
    }

    /// The page has nothing to show but the hub's own words.
    fn drop_child_tree(&mut self, i: usize, phase: ChildPhase) {
        let key = self.panels[i].key.clone();
        self.forget_panel(&key);
        if let Some(v) = self.views.get_mut(&key) {
            v.show.forget_tree();
        }
        let p = &mut self.panels[i];
        // Nothing is opening any more: a page no one named takes the app's name. A gone page
        // never keeps its old title (v1.38).
        if matches!(phase, ChildPhase::Gone(_)) {
            p.title = CHILD_GONE_TITLE.into();
        } else if p.title == CHILD_UNTITLED
            && !matches!(phase, ChildPhase::Waiting | ChildPhase::Opening)
        {
            p.title = p.module_name.clone();
        }
        p.tree = placeholder();
        p.notice = None;
        p.badge = Badge::None;
        p.badge_count = None;
        p.gate = PatchGate::default();
        if let Some(c) = p.child.as_mut() {
            c.phase = phase;
            c.has_tree = false;
            c.call = 0;
        }
        self.settle_child(i, None);
    }

    /// Drops what is owed to or held for one panel; unanswered sends keep their text.
    fn forget_panel(&mut self, key: &PanelKey) {
        self.give_back_where(|d| &d.key == key);
        self.pending.retain(|_, p| &p.key != key);
        self.latest.retain(|(k, _), _| k != key);
        self.drop_events(|o| o.module == key.module && o.event.panel == key.panel);
        self.secrets_typed.drop_panel(key);
        // `ui.activity` stamps and reports of a page that goes (v1.46).
        self.activity_sent.retain(|(k, _), _| k != key);
        self.activity_out
            .retain(|(m, a)| m != &key.module || a.panel != key.panel);
        if let Some(v) = self.views.get_mut(key) {
            v.optimistic.clear();
        }
    }

    /// The user closed a child page: its tree and streams go, and its view state is kept for the
    /// last [`KEPT_CLOSED`] closed pages.
    pub(super) fn close_child(&mut self, i: usize) {
        let key = self.panels[i].key.clone();
        let knows = self.panels[i]
            .child
            .as_ref()
            .is_some_and(|c| matches!(c.phase, ChildPhase::Ready | ChildPhase::Opening));
        self.forget_panel(&key);
        self.panels.remove(i);
        self.sent_visibility.remove(&key);
        self.children.opens.retain(|_, k| k != &key);
        self.children
            .calls
            .retain(|c| c.module != key.module || c.params.panel != key.panel);
        if knows && self.children.instances.contains_key(&key.module) {
            self.visibility_out.push((
                key.module.clone(),
                UiVisibility {
                    panel: key.panel.clone(),
                    state: Visibility::Closed,
                },
            ));
        }
        if self.breadcrumb.as_ref() == Some(&key) {
            self.breadcrumb = None;
        }
        self.children.closed.push_back(key);
        while self.children.closed.len() > KEPT_CLOSED {
            if let Some(old) = self.children.closed.pop_front() {
                self.views.remove(&old);
            }
        }
    }

    /// The child pages in `shown` were used now (the open cap closes the least recently used).
    pub(super) fn children_shown(&mut self, shown: &[PanelKey]) {
        for key in shown {
            let used = self.children.tick();
            if let Some(c) = self
                .panels
                .iter_mut()
                .find(|p| &p.key == key)
                .and_then(|p| p.child.as_mut())
            {
                c.used = used;
            }
        }
    }

    /// `module` registered as `instance`: a new instance is asked for every open child page again;
    /// the same one keeps what it has.
    pub(super) fn children_registered(&mut self, module: &str, instance: &str) {
        let before = self
            .children
            .instances
            .insert(module.to_string(), instance.to_string());
        if before.as_deref().is_some_and(|b| b != instance) {
            self.children.unmark(module);
            self.children.news.retain(|_, k| k.parent.module != module);
        }
        // A list goes with a page the app no longer registers.
        let panels = &self.panels;
        self.children.lists.retain(|k, _| {
            k.module != module
                || panels
                    .iter()
                    .any(|p| &p.key == k && p.slot == Slot::Page && p.child.is_none())
        });
        let name = self.module_name(module);
        for i in 0..self.panels.len() {
            let p = &mut self.panels[i];
            if p.key.module != module || p.child.is_none() {
                continue;
            }
            p.module_name = name.clone();
            let new = p.instance != instance;
            if new {
                p.badge = Badge::None;
                p.badge_count = None;
            }
            let waiting = p
                .child
                .as_ref()
                .is_some_and(|c| c.phase == ChildPhase::Waiting);
            if new || waiting {
                self.ask_child(i);
            } else {
                self.settle_child(i, None);
            }
        }
    }

    /// The module went away: rows lose their marks, pages grey or wait, and calls in flight are
    /// made again at the next registration.
    pub(super) fn children_gone(&mut self, module: &str, state: &str) -> bool {
        self.children.instances.remove(module);
        self.children.unmark(module);
        self.children.opens.retain(|_, k| k.module != module);
        self.children.news.retain(|_, k| k.parent.module != module);
        self.children.calls.retain(|c| c.module != module);
        // An action in flight is not made again: the user asks again if it didn't happen.
        self.children.acts.retain(|_, k| k.module != module);
        self.children.act_calls.retain(|c| c.module != module);
        let mut was_live = false;
        for i in 0..self.panels.len() {
            let p = &mut self.panels[i];
            if p.key.module != module {
                continue;
            }
            let quarantined = p.state == PanelState::Quarantined;
            let live = p.state == PanelState::Live;
            let Some(c) = p.child.as_mut() else {
                continue;
            };
            was_live |= live && c.phase == ChildPhase::Ready;
            if c.phase == ChildPhase::Opening {
                c.phase = ChildPhase::Waiting;
            }
            c.call = 0;
            p.gate.queued.clear();
            if !quarantined {
                self.settle_child(i, Some(state));
            }
        }
        was_live
    }

    /// The module's facts or quarantine changed: waiting pages take the new line, and released
    /// pages leave quarantine.
    pub(super) fn sync_children(&mut self, module: &str) {
        let held = self.quarantined.contains(module);
        for i in 0..self.panels.len() {
            let p = &self.panels[i];
            let Some(c) = p.child.as_ref().filter(|_| p.key.module == module) else {
                continue;
            };
            let released = p.state == PanelState::Quarantined && !held;
            let waiting = c.phase == ChildPhase::Waiting && !held;
            // Released with its app there: nothing else would ask for it.
            if released && waiting && self.children.instances.contains_key(module) {
                self.ask_child(i);
            } else if released || waiting {
                self.settle_child(i, None);
            }
        }
    }
}
