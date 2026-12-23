//! Chat-only conversations in the app's loop (#2123 L3d): the Engines switch, a new conversation's
//! Saving choice, send, stream, Stop, Retry, delete, and the list rows. The state is
//! [`crate::layer`], the words and the page [`crate::layer_page`]; this connects them to the
//! hub's calls and the local route's readiness. Nothing here starts the helper program.

use super::*;
use crate::layer::{self, Deleted, Outcome, Pick};
use crate::layer_page::{self as page, words as lw};

impl Service {
    /// Whether the switch is on, as the settings file says now.
    pub(super) fn chat_only_on(&self) -> bool {
        layer::switch_on(self.store.dir())
    }

    /// Whether a copy that started with the switch on may stand: only a settings file that says
    /// it is off ends it. One that can't be read (after a few short tries) is not "off".
    pub(super) fn chat_only_kept(&self) -> bool {
        layer::switch_still_on(self.store.dir())
    }

    /// Whether a new conversation on `route` is a chat-only one: the switch is on, it runs on
    /// this PC, nothing keeps the data folder from being written, and the layer's data is
    /// readable (one written by a newer Hideout is left alone).
    pub(super) fn layer_wanted(&self, route: Route) -> bool {
        route == Route::Local
            && !self.unfinished()
            && self.layer.health() == layer::Health::Ok
            && self.chat_only_on()
    }

    pub(super) fn intro_visible(&self) -> bool {
        !self.intro_hidden && !layer::intro_seen(self.store.dir())
    }

    /// The first-run line goes for good (a press of Got it, or any pick in Saving). A save that
    /// fails only means it shows again next time.
    fn intro_done(&mut self) {
        if self.intro_hidden {
            return;
        }
        self.intro_hidden = true;
        let dir = self.store.dir().to_path_buf();
        let id = self.engine.id.clone();
        if !self.unfinished() {
            let _ =
                crate::settings::save(&dir, &id, |t| layer::edit_flag(layer::INTRO_KEY, true, t));
        }
    }

    /// The Engines switch changed. Nothing is moved, converted or deleted either way.
    pub(super) fn chatonly_changed(&mut self, value: &Value) -> Result<Value, RpcError> {
        let Some(on) = value.as_bool() else {
            self.page_changed();
            return Err(refused(crate::long::STALE));
        };
        let done = self.save_setting(|t| layer::edit_flag(layer::SWITCH_KEY, on, t))?;
        // Drafts and open pages show the new state at once.
        self.redraw_drafts();
        let ids: Vec<String> = self
            .visible
            .iter()
            .filter(|id| self.layer.chat(id).is_some())
            .cloned()
            .collect();
        for id in ids {
            self.layer_page_now(&id);
        }
        Ok(done)
    }

    /// The Saving pick on a draft: nothing is written until the first message.
    fn draft_saving(&mut self, id: &str, value: &Value) -> Result<Value, RpcError> {
        let Some(pick) = value.as_str().and_then(Pick::parse) else {
            self.redraw_drafts();
            return Err(refused(crate::long::STALE));
        };
        if let Some(d) = self.drafts.get_mut(id) {
            d.saving = pick;
        }
        self.intro_done();
        self.redraw_drafts();
        Ok(json!({}))
    }

    /// The Saving pick on a conversation: the layer's rules decide.
    fn chat_saving(&mut self, id: &str, value: &Value) -> Result<Value, RpcError> {
        let Some(pick) = value.as_str().and_then(Pick::parse) else {
            self.layer_page_now(id);
            return Err(refused(crate::long::STALE));
        };
        self.intro_done();
        let r = self.layer.pick(id, pick);
        match r {
            Ok(said) => {
                if let Some(c) = self.layer.chat_mut(id) {
                    c.said = said.map(|p| (lw::saving_now(p), false));
                }
                self.layer_page_now(id);
                Ok(json!({}))
            }
            Err(refusal) => {
                if let Some(c) = self.layer.chat_mut(id) {
                    c.said = Some((refusal.long.to_string(), true));
                }
                // The choice snaps back: the page is drawn as it is, with the long line.
                self.layer_page_now(id);
                Err(refused(refusal.short))
            }
        }
    }

    /// A control of a new conversation's or a chat-only conversation's page that is the layer's.
    /// `None`: not a layer control.
    pub(super) fn layer_child_event(
        &mut self,
        id: &str,
        event: &UiEvent,
    ) -> Option<Result<Value, RpcError>> {
        let draft = self.drafts.contains_key(id);
        let chat = self.layer.has(id);
        let node = event.node.as_str();
        // (#2151 item 5) A conversation a newer Hideout saved: every control it had is held. A
        // press that arrives anyway changes nothing and says so (the page line says the rest).
        if chat && !draft && self.layer.is_read_only() {
            let retry = node
                .strip_prefix('t')
                .and_then(|r| r.strip_suffix("-retry"))
                .is_some_and(|t| t.parse::<usize>().is_ok());
            return match (node, event.kind.as_str()) {
                (page::SAVING, "change")
                | (page::INTRO_CHANGE | page::INTRO_GOT_IT, "click")
                | ("wb-stop", "click") => Some(Err(refused(lw::REFUSE_SEND))),
                (_, "click") if retry => Some(Err(refused(lw::REFUSE_SEND))),
                _ => None,
            };
        }
        match (node, event.kind.as_str()) {
            (page::SAVING, "change") if draft => Some(self.draft_saving(id, &event.value)),
            (page::SAVING, "change") if chat => {
                let _ = self.layer.open(id);
                Some(self.chat_saving(id, &event.value))
            }
            (page::INTRO_CHANGE | page::INTRO_GOT_IT, "click") if draft || chat => {
                // Change only moves the keyboard to Saving: the line goes after a real pick, or
                // Got it.
                if node == page::INTRO_GOT_IT {
                    self.intro_done();
                }
                if draft {
                    self.redraw_drafts();
                } else {
                    self.layer_page_now(id);
                }
                Some(Ok(json!({})))
            }
            ("wb-stop", "click") if chat => {
                self.layer.stop(id);
                self.layer_page_now(id);
                Some(Ok(json!({})))
            }
            (n, "click") if chat => {
                let turn = n
                    .strip_prefix('t')
                    .and_then(|r| r.strip_suffix("-retry"))
                    .and_then(|t| t.parse::<usize>().ok())?;
                let _ = turn;
                Some(self.layer_retry(id))
            }
            _ => None,
        }
    }

    /// A new conversation's first message, chat only: the layer makes the conversation (the
    /// first thing written is that message), then the request goes.
    pub(super) fn submit_layer_draft(
        &mut self,
        id: &str,
        text: &str,
        draft: Draft,
    ) -> Result<Value, RpcError> {
        let Some(folder) = draft.folder.clone() else {
            return Err(refused(words::NO_FOLDER));
        };
        if !Path::new(&folder).is_dir() {
            return Err(refused(&words::folder_gone(&shown(&folder, 200))));
        }
        let role = self.draft_role(&draft);
        let model = self.role_model_name(&role);
        self.layer.ensure_read();
        self.layer
            .make(id, draft.saving, &folder, &model, role, store::now_ms());
        self.drafts.remove(id);
        self.last_folder = Some(folder);
        self.visible.insert(id.into());
        let r = self.layer_submit(id, text);
        self.list();
        self.page_changed();
        r
    }

    /// Send on a chat-only conversation.
    pub(super) fn layer_submit(&mut self, id: &str, text: &str) -> Result<Value, RpcError> {
        if self.layer.is_read_only() {
            return Err(refused(lw::REFUSE_SEND));
        }
        if self.layer.open(id).is_err() {
            return Err(refused(words::CANT_READ));
        }
        if !self.chat_only_on() {
            return Err(refused(lw::OFF_HINT));
        }
        let (unknown, running) = self
            .layer
            .chat(id)
            .map_or((false, false), |c| (c.pick().is_none(), c.running()));
        if unknown {
            return Err(refused(lw::UNKNOWN_HINT));
        }
        if running {
            return Err(refused(lw::BUSY));
        }
        let plan = match self.layer.begin(id, text, store::now_ms()) {
            Ok(p) => p,
            Err(e) => {
                log::warn!("workbench: a chat-only message wasn't taken: {e}");
                return Err(refused(words::NOT_SAVED));
            }
        };
        // Only a send that goes changes the header's model.
        self.copy_model_now(id);
        self.layer_go(id, plan);
        self.list();
        Ok(json!({}))
    }

    fn layer_retry(&mut self, id: &str) -> Result<Value, RpcError> {
        if self.layer.is_read_only() {
            return Err(refused(lw::REFUSE_SEND));
        }
        if !self.chat_only_on() {
            return Err(refused(lw::OFF_HINT));
        }
        if self
            .layer
            .chat(id)
            .is_some_and(|c| matches!(c.failed, Some(Failure::ContextFull)))
        {
            // No Retry is drawn for it; a press that arrives anyway changes nothing.
            return Err(refused(lw::TOO_LONG_SHORT));
        }
        if self.layer.chat(id).is_some_and(layer::Chat::running) {
            return Err(refused(lw::BUSY));
        }
        let plan = self
            .layer
            .again(id)
            .map_err(|_| refused(words::NOT_RUNNING))?;
        self.copy_model_now(id);
        self.layer_go(id, plan);
        self.list();
        Ok(json!({}))
    }

    /// (L3e e2) A copy was pinned to the model on this PC when it was made. When it is sent in,
    /// the replies made here (and the header from then on) name the model on this PC now (the copied replies
    /// keep the names they had).
    fn copy_model_now(&mut self, id: &str) {
        let Some(c) = self.layer.chat(id) else { return };
        if c.copy.is_none() || c.running() {
            return;
        }
        let model = self.role_model_name(&c.role.clone());
        if let Some(c) = self.layer.chat_mut(id) {
            if !model.trim().is_empty() && c.model != model {
                c.model = model;
            }
        }
    }

    /// The request goes: the route is made ready on its own thread, then one streamed request.
    fn layer_go(&mut self, id: &str, plan: layer::Plan) {
        let Some(setup) = self.setup.clone() else {
            // No live side: recorded only.
            self.layer_changed(id);
            return;
        };
        let Some((gen, stop)) = self.layer.run_begins(id) else {
            return;
        };
        let role = self.layer.chat(id).and_then(|c| c.role.clone());
        self.start_roles.insert(id.to_string(), role.clone());
        self.claims.fetch_add(1, Ordering::SeqCst);
        self.sync_holds();
        let job = layer::Job {
            id: id.to_string(),
            gen,
            graph: plan.graph,
            refs: plan.refs,
            copy: plan.copy,
            setup,
            warm: self.warm().cloned(),
            memory: self.default_memory(),
            role,
            reserved: self.reserved,
            stop,
            limits: self.stream_limits,
        };
        if self.gaming_get.is_some() {
            self.deferred_layer.push(job);
        } else {
            self.begin_layer(job);
        }
        self.mark(id, RowMark::Working);
        self.layer_changed(id);
    }

    /// Starts the request, or, with Gaming mode on, nothing is loaded or sent: it fails with
    /// Gaming mode's words and Retry.
    pub(super) fn begin_layer(&mut self, job: layer::Job) {
        if self.gaming {
            let _ = self.tx.send(Input::Layer {
                id: job.id.clone(),
                gen: job.gen,
                say: layer::Say::Ended(layer::Ended::Failed(Failure::Gaming)),
            });
            return;
        }
        layer::start(job, self.tx.clone());
    }

    /// A thread of a request said something.
    pub(super) fn layer_input(&mut self, id: &str, gen: u64, say: layer::Say) {
        let prepared = matches!(say, layer::Say::Prepared { .. });
        if !self.layer.current(id, gen) {
            // Stopped, deleted or replaced meanwhile: a turn it counted on the model is given
            // back, under the role the start began with (kept until this arrives).
            if prepared {
                if let Some(w) = self.warm().cloned() {
                    w.turn_ended_for(self.role_of(id).as_deref());
                }
            }
            if (prepared || matches!(say, layer::Say::Ended(_))) && !self.layer.has(id) {
                self.start_roles.remove(id);
            }
            return;
        }
        if prepared {
            // The route's wait counted a turn on the warm-up's model: it is this conversation's
            // until its reply ends.
            if let Some(w) = self.warm().cloned() {
                let role = self.role_of(id);
                if self.count_turn(id).is_none() {
                    w.turn_ended_for(role.as_deref());
                }
            }
        }
        match self.layer.said(id, gen, say) {
            Outcome::Stale => {}
            Outcome::Redraw => self.layer_changed(id),
            Outcome::Prepared { note, short } => {
                self.layer_notes.remove(id);
                // The route's own notes speak of another engine and of "memory": a chat-only
                // page says it in its own words.
                if let Some(line) = page::route_line(note.is_some(), short.is_some()) {
                    self.layer_notes.insert(id.to_string(), line.to_string());
                }
                self.layer_changed(id);
            }
            Outcome::Ended => {
                self.warm_turn_ended(id);
                self.mark(id, RowMark::None);
                self.layer_changed(id);
                self.next_in_room();
            }
        }
    }

    /// The page of chat-only conversation `id`, as it is now.
    pub(super) fn layer_tree(&self, id: &str) -> Option<Value> {
        let chat = self.layer.chat(id)?;
        let note = self.layer_notes.get(id).map(String::as_str);
        Some(page::tree(&page::View {
            chat,
            on: self.chat_only_on(),
            intro: self.chat_only_on() && self.intro_visible() && chat.copy.is_none(),
            note,
            original_there: self
                .layer
                .link_of_copy(id)
                .is_some_and(|l| self.store.get(&l.legacy_id).is_some()),
        }))
    }

    pub(super) fn layer_title(&self, id: &str) -> String {
        let t = self.layer.chat(id).map_or(String::new(), |c| {
            shown(c.title.lines().next().unwrap_or_default(), TITLE_CHARS)
        });
        if t.is_empty() {
            words::NEW.into()
        } else {
            t
        }
    }

    /// The page is drawn now (a press's answer shows at once).
    pub(super) fn layer_page_now(&mut self, id: &str) {
        if let Some(tree) = self.layer_tree(id) {
            let title = self.layer_title(id);
            self.set_page(id, title, tree);
        }
    }

    /// The page changed (a streamed word): it goes at the patch rate, and only if it is open.
    pub(super) fn layer_changed(&mut self, id: &str) {
        self.touch_page(id);
    }

    /// `ui.child.open` of a chat-only conversation.
    pub(super) fn layer_open(&mut self, id: &str) -> Result<ChildOpened, RpcError> {
        // (#2151 item 5) A newer Hideout's file is read again each time a page opens, so what it
        // added, deleted or finished since shows without a restart (an event, never a poll).
        if self.layer.is_read_only() {
            let before = (
                self.layer.rows(),
                self.layer.newer_facts(),
                self.layer.health(),
            );
            let seen = before.0.iter().find(|r| r.id == id).cloned();
            let dropped = self.layer.refresh_read_only();
            // Pages open for conversations the file no longer lists close (the one being opened
            // is answered below), and nothing about them is kept.
            for g in &dropped {
                self.visible.remove(g);
                self.sent_at.remove(g);
                self.held.remove(g);
                if g != id {
                    self.gone(g);
                }
            }
            let after = (
                self.layer.rows(),
                self.layer.newer_facts(),
                self.layer.health(),
            );
            if before != after {
                self.list();
                self.page_changed();
            }
            // The file is refused or broken now: it is no longer read here, so the conversation
            // being opened isn't "gone", it can't be shown. Say why instead of "It's gone".
            if !self.layer.is_read_only()
                && matches!(
                    self.layer.health(),
                    layer::Health::Newer | layer::Health::Broken
                )
            {
                let why = if self.layer.health() == layer::Health::Newer {
                    layer::PageWhy::Parts
                } else {
                    layer::PageWhy::Busy
                };
                let folder = seen.as_ref().map(|r| r.folder.clone()).unwrap_or_default();
                let title = seen.as_ref().map_or(String::new(), |r| {
                    shown(r.title.lines().next().unwrap_or_default(), TITLE_CHARS)
                });
                return Ok(ChildOpened {
                    child: None,
                    title: if title.is_empty() {
                        words::NEW.into()
                    } else {
                        title
                    },
                    tree: page::refused_tree(&folder, why),
                });
            }
        }
        self.layer.reload(id);
        if self.layer.open(id).is_err() {
            if let Some(why) = self.layer.page_refused(id) {
                let folder = self
                    .layer
                    .rows()
                    .into_iter()
                    .find(|r| r.id == id)
                    .map(|r| r.folder)
                    .unwrap_or_default();
                let title = self
                    .layer
                    .rows()
                    .into_iter()
                    .find(|r| r.id == id)
                    .map_or(String::new(), |r| {
                        shown(r.title.lines().next().unwrap_or_default(), TITLE_CHARS)
                    });
                return Ok(ChildOpened {
                    child: None,
                    title: if title.is_empty() {
                        words::NEW.into()
                    } else {
                        title
                    },
                    tree: page::refused_tree(&folder, why),
                });
            }
            if self.layer.is_read_only() && !self.layer.has(id) {
                // Deleted in the newer Hideout since the list was read: its tabs close and the
                // list is read again without it.
                self.gone(id);
            }
            return Err(gone());
        }
        self.visible.insert(id.to_string());
        let tree = self.layer_tree(id).ok_or_else(gone)?;
        self.sent_at.insert(id.to_string(), Instant::now());
        self.held.remove(id);
        Ok(ChildOpened {
            child: None,
            title: self.layer_title(id),
            tree,
        })
    }

    /// The row of a chat-only conversation in the list.
    pub(super) fn layer_row(&self, r: &layer::Row) -> ChildRow {
        let title = {
            let t = shown(r.title.lines().next().unwrap_or_default(), TITLE_CHARS);
            if t.is_empty() {
                words::NEW.to_string()
            } else {
                t
            }
        };
        if r.read_only {
            // (#2151 item 5) No trash can: nothing here deletes from a newer Hideout's file.
            let mut row = self.row(&r.id, title, None);
            if row.said.is_none() {
                row.said = Some(if r.copy {
                    lw::ROW_COPY_RO.to_string()
                } else {
                    lw::ROW_NOTE_RO.to_string()
                });
            }
            return row;
        }
        let (ask, confirm) = if r.copy {
            (
                lw::ask_delete_copy(&title),
                words::DELETE_FOREVER.to_string(),
            )
        } else if r.private {
            (
                lw::ask_private(&title),
                lw::DELETE_CONFIRM_PRIVATE.to_string(),
            )
        } else {
            (lw::ask_saved(&title), words::DELETE_FOREVER.to_string())
        };
        let action = Some(RowAction {
            label: words::DELETE.into(),
            ask,
            confirm,
        });
        let mut row = self.row(&r.id, title, action);
        if row.said.is_none() {
            row.said = Some(if r.copy {
                lw::ROW_COPY.to_string()
            } else if r.private {
                lw::ROW_NOTE_PRIVATE.to_string()
            } else {
                lw::ROW_NOTE.to_string()
            });
        }
        row
    }

    /// Delete forever on a chat-only conversation (the hub's confirm was pressed): the
    /// tombstone first, so it leaves the list at once, then the purge, off this thread, with the
    /// plan's progress line until it ends.
    pub(super) fn layer_delete(&mut self, id: &str) -> Result<Value, RpcError> {
        // (#2151 item 5) A newer Hideout's file is never written: the press changes nothing.
        if self.layer.is_read_only() {
            return Err(refused(lw::REFUSE_DELETE));
        }
        let title = self.layer_title_any(id);
        self.layer.ensure_read();
        // Its original's page doesn't keep saying it was copied.
        let original = self.layer.link_of_copy(id).map(|l| l.legacy_id.clone());
        if let Some(o) = original {
            self.copy_forget_said(&o);
        }
        match self.layer.delete_begin(id) {
            layer::Begun::Done(t) => {
                self.delete_status = Some((words::deleted(&shown(&t, TITLE_CHARS)), "neutral"));
            }
            layer::Begun::Purge(p) => {
                // Said at once, and kept until its own purge ends (others may run beside it).
                let line = lw::deleting(&title);
                self.purge_lines.push((p.id.clone(), line.clone()));
                self.delete_status = Some((line, "neutral"));
                self.launch_purge(p);
            }
            layer::Begun::Failed => return Err(refused(lw::DELETE_FAILED)),
            layer::Begun::Unknown => {
                self.delete_status = Some((words::deleted(&title), "neutral"));
            }
        }
        // A start still waiting for its model keeps its role until the model answers, so the turn
        // it counts is handed back under it.
        let counted = self.warm_turns.contains_key(id);
        let started = self.start_roles.get(id).cloned();
        self.warm_turn_ended(id);
        if let (false, Some(role)) = (counted, started) {
            self.start_roles.insert(id.to_string(), role);
        }
        // Its start or reply no longer holds the model: a swap waiting on it reads that now.
        self.sync_holds();
        self.forget_page(id);
        self.layer_notes.remove(id);
        self.gone(id);
        self.page_changed();
        Ok(json!({}))
    }

    /// Tests: a step a copy's write takes first on its own thread (it may wait).
    #[doc(hidden)]
    pub fn set_copy_hook(&mut self, hook: Option<layer::PurgeHook>) {
        self.layer.set_copy_hook(hook);
    }

    /// Tests: a step every purge takes first, in place of a failing disk.
    #[doc(hidden)]
    pub fn set_purge_hook(&mut self, hook: Option<layer::PurgeHook>) {
        self.layer.set_purge_hook(hook);
    }

    /// Runs a purge on its own thread (its own connection, the loop's stays idle); the end comes
    /// back as [`Input::Purged`]. With no thread to run it, it runs here.
    fn launch_purge(&mut self, p: layer::Purge) {
        let (tx, job) = (self.tx.clone(), p.clone());
        let started = live::background("workbench-purge", move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.run()))
                .unwrap_or_else(|_| {
                    Err(hideout_converse::store::StoreError::Corrupt(
                        "the purge stopped".into(),
                    ))
                });
            let _ = tx.send(Input::Purged { purge: job, result });
        });
        if !started {
            let result = p.run();
            self.layer_purged(p, result);
        }
    }

    /// A purge ended: gone, or kept and owed (its line and Try again are on the page).
    pub(super) fn layer_purged(
        &mut self,
        p: layer::Purge,
        result: Result<(), hideout_converse::store::StoreError>,
    ) {
        let title = |t: &str| {
            let t = shown(t.lines().next().unwrap_or_default(), TITLE_CHARS);
            if t.is_empty() {
                words::NEW.to_string()
            } else {
                t
            }
        };
        let done = self.layer.purged(&p, result);
        let quiet = self.silent_purges.remove(&p.id) && matches!(done, Deleted::Done(_));
        self.purge_lines.retain(|(id, _)| id != &p.id);
        if quiet {
            self.list();
            self.page_changed();
            return;
        }
        // Another delete is still going: its progress line stays; this one's end shows on the
        // page's own lines (the list, the owed line) and not over it.
        if let Some((_, line)) = self.purge_lines.last() {
            self.delete_status = Some((line.clone(), "neutral"));
            self.page_changed();
            return;
        }
        match done {
            Deleted::Done(t) if p.retry => {
                self.delete_status = Some((lw::removed(&title(&t)), "neutral"));
            }
            Deleted::Done(t) => {
                self.delete_status = Some((words::deleted(&title(&t)), "neutral"));
            }
            Deleted::Owed(_) => self.delete_status = None,
            _ => {}
        }
        self.page_changed();
    }

    fn layer_title_any(&self, id: &str) -> String {
        let t = self.layer.rows().into_iter().find(|r| r.id == id);
        let t = t.map_or(String::new(), |r| {
            shown(r.title.lines().next().unwrap_or_default(), TITLE_CHARS)
        });
        if t.is_empty() {
            words::NEW.into()
        } else {
            t
        }
    }

    /// Try again, on a conversation deleted whose saved messages are still on this PC: the purge
    /// runs off this thread and the line says "Removing…" until it ends.
    pub(super) fn layer_try_again(&mut self, node: &str) -> Result<Value, RpcError> {
        if self.layer.is_read_only() {
            return Err(refused(lw::REFUSE_DELETE));
        }
        let Some(id) = page::owed_of(node).map(str::to_string) else {
            return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
        };
        if let Some(p) = self.layer.retry_begin(&id) {
            self.launch_purge(p);
        }
        self.page_changed();
        Ok(json!({}))
    }

    /// The Workbench page's lines for saved messages still owed a purge.
    pub(super) fn layer_lines(&self) -> Vec<Value> {
        // (#2151 item 5) What a newer Hideout still owes is named on Engines, with no button.
        if self.layer.is_read_only() {
            return Vec::new();
        }
        // A copy that goes quietly is not listed as owed while its purge runs.
        let owed: Vec<layer::Owed> = self
            .layer
            .owed()
            .iter()
            .filter(|o| !self.silent_purges.contains(&o.id))
            .cloned()
            .collect();
        page::owed_rows(&owed, &self.layer.retrying())
    }

    /// Gaming mode or the reservation began: the replies that run end, and Retry waits for it.
    pub(super) fn layer_hold(&mut self) {
        self.layer.hold();
    }
}

/// Where a press of Copy to chat only on a legacy conversation is.
#[derive(Debug, Default)]
pub(super) struct CopyState {
    pub ui: Option<page::CopyUi>,
    /// Whether the page was in sight when the line was made: a line made while it was closed
    /// is shown once, to the page that opens next.
    pub seen: bool,
    /// The line the last press ended with, and its tone.
    pub said: Option<(String, &'static str)>,
    /// Set to end the read (a delete, a quit).
    pub cancel: Option<Arc<AtomicBool>>,
    /// The id of the copy being written, from the moment its write starts.
    pub writing: Option<String>,
}

const OK: &str = "ok";
const ATTENTION: &str = "attention";
const NEUTRAL: &str = "neutral";

impl Service {
    /// Whether the original `id` may be copied now, or the words that say why not, `(long, short)`.
    fn copy_blocked(&self, id: &str) -> Option<(String, &'static str)> {
        let c = self.convs.get(id)?;
        if c.thread.waiting() > 0 {
            return Some((lw::BUSY_CARD.to_string(), lw::BUSY_CARD_SHORT));
        }
        if matches!(c.phase, Phase::Starting | Phase::Working) {
            return Some((lw::BUSY_RUN.to_string(), lw::BUSY_RUN_SHORT));
        }
        None
    }

    /// The button may show: the switch is on, the conversation is saved and idle, and the
    /// chat-only conversations can be written.
    fn copy_can(&self, id: &str) -> bool {
        self.chat_only_on()
            && !self.unfinished()
            && self.layer.health() == layer::Health::Ok
            && self.store.get(id).is_some()
            && self.convs.get(id).is_some_and(|c| {
                c.thread.waiting() == 0 && matches!(c.phase, Phase::Ready | Phase::Closed)
            })
    }

    fn copying_now(&self, id: &str) -> bool {
        self.copying
            .get(id)
            .is_some_and(|s| s.ui == Some(page::CopyUi::Copying))
    }

    /// The rows of legacy conversation `id`'s page about its copy. Nothing at all with the switch
    /// off and no copy made, so such a page is as it always was.
    pub(super) fn copy_rows_of(&mut self, id: &str) -> Vec<Value> {
        self.layer.ensure_read();
        let link = self
            .layer
            .copy_of(id)
            .map(|l| (l.conversation_id.clone(), l.at));
        let can = self.copy_can(id) && !self.copying_now(id);
        let title = self.store.get(id).map(Self::row_title).unwrap_or_default();
        let ui = match self.copying.get(id).and_then(|s| s.ui.clone()) {
            Some(page::CopyUi::Ask { .. }) => Some(self.copy_ask_ui(id)),
            other => other,
        };
        let said = self
            .copying
            .get(id)
            .and_then(|s| s.said.as_ref())
            .map(|(t, tone)| (t.as_str(), *tone));
        page::legacy_rows(&page::LegacyView {
            title: &title,
            ui,
            said,
            copy: link.as_ref().map(|(c, at)| (c.as_str(), *at)),
            can,
        })
    }

    /// The confirm's variant for `id`: an unfinished step, a long record.
    fn copy_ask_ui(&self, id: &str) -> page::CopyUi {
        let unfinished = self.convs.get(id).is_some_and(|c| {
            c.thread.turns.iter().any(|t| {
                matches!(&t.end, Some(hideout_acp::model::TurnEnd::Stopped(r)) if r == hideout_acp::model::INTERRUPTED)
                    && !crate::outcome::open_steps(t).is_empty()
            })
        });
        let long = std::fs::metadata(self.store.transcript(id))
            .is_ok_and(|m| m.len() > crate::copy::LONG_FILE);
        page::CopyUi::Ask { unfinished, long }
    }

    fn copy_said(&mut self, id: &str, said: Option<(String, &'static str)>) {
        let seen = self.visible.contains(id);
        let st = self.copying.entry(id.to_string()).or_default();
        st.said = said;
        st.seen = seen;
        if st.ui.is_none() && st.said.is_none() && st.cancel.is_none() {
            self.copying.remove(id);
        }
    }

    /// A page opened: what a press said is not said again, unless it was made while the page was
    /// closed and has not been shown yet (then it is shown this once).
    pub(super) fn copy_page_opened(&mut self, id: &str) {
        if let Some(s) = self.copying.get_mut(id) {
            if s.said.is_some() && !s.seen {
                s.seen = true;
                return;
            }
        }
        self.copy_forget_said(id);
    }

    /// A copy was deleted (or a page's line is done): what a press said is not said again. A copy
    /// that is being made keeps its line.
    pub(super) fn copy_forget_said(&mut self, id: &str) {
        if self.copying_now(id) {
            return;
        }
        if let Some(s) = self.copying.get_mut(id) {
            s.said = None;
            if s.ui.is_none() && s.cancel.is_none() {
                self.copying.remove(id);
            }
        }
    }

    fn copy_draw(&mut self, id: &str) {
        self.send_page(id);
        self.page_changed();
    }

    /// A press on a legacy conversation's page about copying. `None`: not one of them.
    pub(super) fn copy_event(&mut self, id: &str, node: &str) -> Option<Result<Value, RpcError>> {
        if !matches!(node, page::COPY | page::COPY_YES | page::COPY_NO) {
            return None;
        }
        if self.store.get(id).is_none() || self.layer.has(id) {
            return Some(Err(refused(crate::long::STALE)));
        }
        Some(match node {
            page::COPY => self.copy_ask(id),
            page::COPY_NO => {
                if let Some(s) = self.copying.get_mut(id) {
                    if s.ui != Some(page::CopyUi::Copying) {
                        s.ui = None;
                    }
                }
                self.copy_draw(id);
                Ok(json!({}))
            }
            _ => self.copy_go(id),
        })
    }

    fn copy_ask(&mut self, id: &str) -> Result<Value, RpcError> {
        let title = shown_title_of(&self.store, id);
        self.layer.ensure_read();
        // One at a time: a press while a copy is being made changes nothing (and never replaces
        // the flag that can end the first).
        if self.copying_now(id) {
            return Err(refused(crate::long::STALE));
        }
        if let Some((long, short)) = self.copy_blocked(id) {
            self.copy_said(id, Some((long, ATTENTION)));
            self.copy_draw(id);
            return Err(refused(short));
        }
        if self.layer.copy_of(id).is_some() {
            self.copy_said(id, Some((lw::already(&title), NEUTRAL)));
            self.copy_draw(id);
            return Ok(json!({}));
        }
        // (#2151 item 5) A newer Hideout's file can only be read: no copy is made into it.
        if matches!(
            self.layer.health(),
            layer::Health::ReadOnly | layer::Health::NewerUnreadable
        ) {
            let busy = self.layer.health() == layer::Health::NewerUnreadable;
            self.copy_said(id, Some((lw::copy_unavailable_ro(&title, busy), ATTENTION)));
            self.copy_draw(id);
            return Err(refused(lw::REFUSE_COPY));
        }
        if !self.copy_can(id) {
            return Err(refused(crate::long::STALE));
        }
        let ui = self.copy_ask_ui(id);
        let st = self.copying.entry(id.to_string()).or_default();
        st.ui = Some(ui);
        st.said = None;
        self.copy_draw(id);
        Ok(json!({}))
    }

    /// Copy was pressed in the confirm: the transcript is read off this thread, as far as it was
    /// when this was pressed (the conversation is idle now, so nothing is half written).
    fn copy_go(&mut self, id: &str) -> Result<Value, RpcError> {
        let title = shown_title_of(&self.store, id);
        if !matches!(
            self.copying.get(id).and_then(|s| s.ui.as_ref()),
            Some(page::CopyUi::Ask { .. })
        ) {
            return Err(refused(crate::long::STALE));
        }
        if let Some((long, short)) = self.copy_blocked(id) {
            let st = self.copying.entry(id.to_string()).or_default();
            st.ui = None;
            self.copy_said(id, Some((long, ATTENTION)));
            self.copy_draw(id);
            return Err(refused(short));
        }
        let Some(entry) = self.store.get(id).cloned() else {
            return Err(refused(crate::long::STALE));
        };
        let path = self.store.transcript(id);
        let upto = std::fs::metadata(&path).ok().map(|m| m.len());
        let cancel = Arc::new(AtomicBool::new(false));
        let st = self.copying.entry(id.to_string()).or_default();
        st.ui = Some(page::CopyUi::Copying);
        st.said = Some((lw::copying(&title), NEUTRAL));
        st.cancel = Some(cancel.clone());
        let (tx, legacy, t2) = (self.tx.clone(), id.to_string(), title.clone());
        let started = live::background("workbench-copy", move || {
            let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                crate::copy::read(&path, &entry.folder, &entry.model.name, upto, &cancel)
            }))
            .unwrap_or(Err(crate::copy::Failed::Nothing));
            let _ = tx.send(Input::Copied {
                legacy,
                title: t2,
                read,
            });
        });
        if !started {
            self.copy_ended(
                id,
                Some((
                    lw::copy_failed(&title, crate::delete::Why::Other),
                    ATTENTION,
                )),
            );
            return Ok(json!({}));
        }
        self.copy_draw(id);
        Ok(json!({}))
    }

    /// A press is over: its line, and the page and list are drawn again.
    fn copy_ended(&mut self, id: &str, said: Option<(String, &'static str)>) {
        // A deleted original has no page and no state: nothing is made for it again.
        if self.store.get(id).is_none() {
            self.copying.remove(id);
            self.list();
            self.page_changed();
            return;
        }
        if let Some(s) = self.copying.get_mut(id) {
            s.ui = None;
            s.cancel = None;
            s.writing = None;
        }
        self.copy_said(id, said);
        if self.visible.contains(id) {
            self.copy_draw(id);
        }
        self.list();
        self.page_changed();
    }

    /// The transcript was read (or not): the copy is written next, off this thread too, if the
    /// original is still there.
    pub(super) fn copy_read(
        &mut self,
        legacy: &str,
        title: &str,
        read: Result<crate::copy::Read, crate::copy::Failed>,
    ) {
        use crate::copy::Failed;
        let cancelled = self
            .copying
            .get(legacy)
            .and_then(|s| s.cancel.as_ref())
            .is_none_or(|c| c.load(Ordering::SeqCst));
        let said: Option<(String, &'static str)> = if self.store.get(legacy).is_none() {
            // Deleted meanwhile: nothing is written.
            Some((lw::deleted_meanwhile(title), ATTENTION))
        } else if cancelled || matches!(read, Err(Failed::Cancelled)) {
            None
        } else {
            match read {
                Err(Failed::Unreadable(why)) => Some((lw::copy_failed(title, why), ATTENTION)),
                Err(Failed::Nothing) | Err(Failed::Cancelled) => {
                    Some((lw::unreadable(title), ATTENTION))
                }
                Err(Failed::TooLong) => Some((lw::too_long(title), ATTENTION)),
                // The switch went off while it was read: nothing is written. A settings file
                // that can't be read now is not "off".
                Ok(_) if !self.chat_only_kept() => None,
                Ok(read) => {
                    self.copy_write(legacy, title, read);
                    return;
                }
            }
        };
        self.copy_ended(legacy, said);
    }

    /// Starts the write of the copy (its own thread and connection).
    fn copy_write(&mut self, legacy: &str, title: &str, read: crate::copy::Read) {
        use crate::layer::Health;
        self.layer.ensure_read();
        let said = match self.layer.health() {
            Health::Newer => Some(lw::copy_unavailable(title, true)),
            Health::ReadOnly => Some(lw::copy_unavailable_ro(title, false)),
            Health::NewerUnreadable => Some(lw::copy_unavailable_ro(title, true)),
            Health::Broken => Some(lw::copy_unavailable(title, false)),
            Health::Ok => None,
        };
        if let Some(said) = said {
            self.copy_ended(legacy, Some((said, ATTENTION)));
            return;
        }
        let Some(entry) = self.store.get(legacy).cloned() else {
            self.copy_ended(legacy, Some((lw::deleted_meanwhile(title), ATTENTION)));
            return;
        };
        let id = store::new_id(|i| self.store.get(i).is_some() || self.layer.has(i));
        let role = entry.role.clone();
        let model = self.role_model_name(&role);
        // The last word, on the write's thread: a delete of the original or a quit (the flag), or
        // the switch going off, stops the write before it opens anything and again right before
        // the commit.
        let cancel = self.copying.get(legacy).and_then(|s| s.cancel.clone());
        let data = self.store.dir().to_path_buf();
        let go: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
            !cancel.as_ref().is_none_or(|c| c.load(Ordering::SeqCst))
                && layer::switch_still_on(&data)
        });
        // A delete of the original while this writes marks this id as deleted, durably.
        if let Some(s) = self.copying.get_mut(legacy) {
            s.writing = Some(id.clone());
        }
        let job = self.layer.import_job(
            layer::CopyIn {
                legacy_id: legacy.to_string(),
                id,
                title: entry.title.clone(),
                folder: entry.folder.clone(),
                model,
                role,
                read,
            },
            go,
        );
        let (tx, l2, t2) = (self.tx.clone(), legacy.to_string(), title.to_string());
        let spare = std::sync::Arc::new(std::sync::Mutex::new(Some(job)));
        let thread_job = spare.clone();
        let started = live::background("workbench-copy-write", move || {
            let job = thread_job.lock().ok().and_then(|mut j| j.take());
            let result = job.map(|j| {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| j.run())).unwrap_or_else(
                    |_| {
                        Err(hideout_converse::store::StoreError::Corrupt(
                            "the copy stopped".into(),
                        ))
                    },
                )
            });
            if let Some(result) = result {
                let _ = tx.send(Input::CopyWritten {
                    legacy: l2,
                    title: t2,
                    result,
                });
            }
        });
        if !started {
            // No thread: written here, as a purge is.
            let job = spare.lock().ok().and_then(|mut j| j.take());
            if let Some(job) = job {
                let result = job.run();
                self.copy_written(legacy, title, result);
            }
        }
    }

    /// The copy was written (or not).
    pub(super) fn copy_written(
        &mut self,
        legacy: &str,
        title: &str,
        result: Result<layer::Copied, hideout_converse::store::StoreError>,
    ) {
        use layer::Copied;
        let gaps = match &result {
            Ok(Copied::New(_, g)) => *g,
            _ => 0,
        };
        // Written, but the original was deleted (or the switch turned off, or the app is
        // closing) after the last check: the copy goes again, unseen, and nothing is said.
        let stale = self.store.get(legacy).is_none()
            || !self.chat_only_kept()
            || self
                .copying
                .get(legacy)
                .and_then(|s| s.cancel.as_ref())
                .is_none_or(|c| c.load(Ordering::SeqCst));
        let made = match &result {
            Ok(Copied::New(id, _)) => Some(id.clone()),
            _ => None,
        };
        let said = match self.layer.imported(result) {
            Ok(Copied::Cancelled) => {
                self.copy_ended(legacy, None);
                return;
            }
            Ok(Copied::New(..)) if stale => {
                if let Some(id) = made {
                    self.layer_forget_copy(&id, title);
                }
                self.copy_ended(legacy, None);
                return;
            }
            Ok(Copied::New(..)) if gaps == 0 => (lw::copied(title), OK),
            Ok(Copied::New(..)) => (lw::partial(title, gaps), ATTENTION),
            Ok(Copied::Already(_)) => (lw::already(title), NEUTRAL),
            Err(e) => (lw::copy_drive(title, layer::Cant::of(&e)), ATTENTION),
        };
        self.copy_ended(legacy, Some(said));
    }

    /// Deletes a copy nobody was told about (its original went, or the switch went off, while it
    /// was written): its purge runs quietly, and it is never listed.
    /// One that can't be deleted now stays owed and says so (Try again), never dropped.
    fn layer_forget_copy(&mut self, id: &str, title: &str) {
        // Quiet before anything is read, so a mark it was given earlier never draws a line.
        self.silent_purges.insert(id.to_string());
        match self.layer.forget_begin(id, title) {
            Some(p) => self.launch_purge(p),
            None => {
                self.silent_purges.remove(id);
            }
        }
    }

    /// A quit or a delete ends every read.
    pub(super) fn copy_cancel_all(&mut self) {
        for s in self.copying.values() {
            if let Some(c) = &s.cancel {
                c.store(true, Ordering::SeqCst);
            }
        }
    }

    /// Original `id` was deleted: its read, if one runs, ends and nothing is written.
    pub(super) fn copy_cancel(&mut self, id: &str) {
        if let Some(s) = self.copying.remove(id) {
            if let Some(c) = s.cancel {
                c.store(true, Ordering::SeqCst);
            }
            // Its write may commit after this: the copy's id is marked as deleted now, so a
            // restart purges it and the write itself stops when it finds the mark.
            // Off the loop (it may wait for the write); the flag already stops the write, so the
            // mark finishing later changes nothing but a restart's cleanup.
            if let Some(copy) = s.writing {
                let dir = self.layer.mark_dir();
                live::background("workbench-copy-mark", move || {
                    if let Err(e) = layer::mark_deleted(&dir, &copy) {
                        log::warn!("workbench: a copy couldn't be marked as deleted: {e}");
                    }
                });
            }
        }
    }
}

/// The title of legacy conversation `id` as a line says it.
fn shown_title_of(store: &Store, id: &str) -> String {
    store
        .get(id)
        .map(Service::row_title)
        .unwrap_or_else(|| words::NEW.to_string())
}
