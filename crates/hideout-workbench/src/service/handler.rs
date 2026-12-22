//! The hub handler: what the hub asks of the Workbench (`ui.child.open`, `ui.event`, notifications and calls).

use super::*;

impl Handler for Service {
    fn child_open(&mut self, open: UiChildOpen) -> Result<ChildOpened, RpcError> {
        if open.new == Some(true) {
            if open.panel != PANEL {
                return Err(RpcError::new(code::INVALID_PARAMS, "no such page"));
            }
            // (G5b) New of the pictures group is the Generate page: a draft whose id is the id of
            // the job it becomes.
            if open.group.as_deref() == Some(generate::GROUP) {
                self.sync_generate(true);
                let opened = self.generate.new_draft();
                self.generate_effects();
                return opened;
            }
            // (#1774) The earlier conversation page's own button: a plain New in the folder that
            // page shows. A press from any other page or button, or with no `from` (a hub of
            // contract 1.50 or older), is the plain New it always was.
            if let Some(id) = open
                .from
                .as_ref()
                .filter(|f| f.node == earlier::NEW_NODE)
                .and_then(|f| Self::earlier_of(&f.panel))
                .map(str::to_string)
            {
                return self.new_draft_here(&id);
            }
            return self.new_draft(open.group.as_deref());
        }
        // (G5a) A job's page: its state now, its picture as it is made.
        if let Some(id) = Generate::job_of(&open.panel, PANEL) {
            self.sync_generate(false);
            let opened = self.generate.open(&id);
            if opened.is_err() {
                // A job that is no more: its tabs close.
                self.out.push(Out::Gone(UiChildGone {
                    panel: open.panel.clone(),
                }));
                self.generate_effects();
                return Err(gone());
            }
            self.generate_effects();
            return opened;
        }
        // (A3 S7) An earlier conversation: its frame now, its messages as they are read.
        if let Some(id) = Self::earlier_of(&open.panel).map(str::to_string) {
            let opened = self.earlier.open(&id);
            self.earlier_effects();
            return opened;
        }
        let Some(id) = Self::child_of(&open.panel).map(str::to_string) else {
            return Err(gone());
        };
        if let Some(tree) = self.draft_page(&id) {
            self.visible.insert(id);
            return Ok(ChildOpened {
                child: None,
                title: words::NEW.into(),
                tree,
            });
        }
        // (#2123 L3d) A chat-only conversation, read from the layer.
        if self.store.get(&id).is_none() && self.layer.has(&id) {
            return self.layer_open(&id);
        }
        let Some(entry) = self.store.get(&id).cloned() else {
            // A draft from before a restart, or a conversation that is no more.
            self.out.push(Out::Gone(UiChildGone {
                panel: open.panel.clone(),
            }));
            return Err(gone());
        };
        if !self.convs.contains_key(&id) {
            let c = self.fold(&entry).map_err(|_| refused(words::CANT_READ))?;
            self.convs.insert(id.clone(), c);
        }
        self.refresh_undo(&id);
        // (#2117) A step that was running when Hideout closed is checked, once, off this thread.
        self.start_checks(&id);
        self.sync_turn_words(&id);
        // (#1848) An opened page is in sight. Its pictures: the made ones the hub has are drawn
        // now; the rest are put, and the tree that names them follows.
        self.visible.insert(id.clone());
        self.in_sight.insert(id.clone());
        self.queue_pictures(&id);
        self.show_pictures(&id, false);
        // What a press said before is not said again to a page that opens.
        self.copy_page_opened(&id);
        let rows = self.copy_rows_of(&id);
        if let Some(c) = self.convs.get_mut(&id) {
            c.copy_rows = rows;
        }
        let tree = conversation_tree(&self.convs[&id]);
        self.sent_at.insert(id.clone(), Instant::now());
        self.held.remove(&id);
        if self.show_pictures(&id, true) {
            // The pictures just put are drawn by the next page, at once.
            self.held.insert(id.clone(), Instant::now());
        }
        Ok(ChildOpened {
            child: None,
            title: Self::row_title(&entry),
            tree,
        })
    }

    fn ui_event(&mut self, event: UiEvent) -> Result<Value, RpcError> {
        // (A3 S2b) The local route's Retry, on the Workbench page or a new conversation's.
        if event.node == warm::RETRY
            && (event.panel == PANEL || Self::child_of(&event.panel).is_some())
        {
            let role = self.panel_role(&event.panel);
            if let Some(w) = self.warm() {
                w.begin_for(role.as_deref());
            }
            return Ok(json!({}));
        }
        // (W3-4a) The key row. The event is moved in whole: a pasted key is dropped by the row and
        // is never logged or kept here.
        if event.panel == PANEL && event.node.starts_with(crate::key::PREFIX) {
            let UiEvent {
                node, kind, value, ..
            } = event;
            let had = self.key.has_key();
            self.key.event(&node, &kind, value);
            self.key_changed(had);
            self.page_changed();
            return Ok(json!({}));
        }
        // (G5a) The pictures section of the Workbench page, and a job's page.
        if event.panel == PANEL && event.node.starts_with("wb-gen-") {
            let answered = self.generate.event(&event.node, &event.kind, &event.value);
            self.generate_effects();
            return answered;
        }
        // (G4f) The Engines block for the picture and video maker, and its parts question.
        if event.panel == PANEL
            && (event.node.starts_with(crate::maker::BLOCK)
                || event.node.starts_with(crate::maker::PARTS)
                || event.node.starts_with("wb-dl-"))
        {
            return self.maker_event(&event.node, &event.kind);
        }
        // (G5c) The Models section of the Workbench page.
        if event.panel == PANEL && event.node.starts_with(crate::library::PREFIX) {
            return self.library_event(&event.node, &event.kind);
        }
        if let Some(id) = Generate::job_of(&event.panel, PANEL) {
            // The files of the models are looked at again when something is about to be started.
            let again = event.kind == "submit"
                || [
                    generate::page::JOB_RETRY,
                    generate::page::JOB_AGAIN,
                    generate::page::JOB_ANOTHER,
                    generate::page::JOB_FASTER,
                    generate::page::JOB_GO_YES,
                    generate::page::JOB_GO_FASTER,
                ]
                .contains(&event.node.as_str());
            self.sync_generate(again);
            let answered = self
                .generate
                .job_event(&id, &event.node, &event.kind, &event.value);
            self.generate_effects();
            return answered;
        }
        if event.panel == PANEL {
            return match (event.node.as_str(), event.kind.as_str()) {
                (crate::engines::TEST, "click") => self.test(),
                // A hub of contract 1.39 or older draws the New button plainly and sends this.
                ("wb-new", "click") => {
                    self.new_pressed = true;
                    self.page_changed();
                    Ok(json!({}))
                }
                (crate::sleep::CHOICE, "change") => self.sleep_changed(&event.value),
                (crate::layer_page::SWITCH, "change") => self.chatonly_changed(&event.value),
                (n, "click") if crate::layer_page::owed_of(n).is_some() => self.layer_try_again(n),
                (n, "change") if n.starts_with(memory::CHOICE) => {
                    self.memory_default_changed(n, &event.value)
                }
                (n, "change") if n.starts_with("wb-lc-") => self.long_changed(n, &event.value),
                (n, "click") if n.starts_with("wb-kept-") => self.kept_pressed(n),
                (n, "click") if self.earlier.try_again(n, Instant::now()) => {
                    self.earlier_effects();
                    Ok(json!({}))
                }
                _ => Err(RpcError::new(code::UNSUPPORTED, "no such control")),
            };
        }
        if let Some(id) = Self::earlier_of(&event.panel).map(str::to_string) {
            let answered = self.earlier.event(&id, &event.node, &event.kind);
            self.earlier_effects();
            return answered;
        }
        let Some(id) = Self::child_of(&event.panel).map(str::to_string) else {
            return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
        };
        let answered = self.child_event(&id, &event);
        // What the user just did shows at once: the patch rate holds back the engine's
        // stream, never the answer to a press.
        if self.held.contains_key(&id) {
            self.send_page(&id);
        }
        answered
    }

    fn notification(&mut self, method: &str, params: Value) {
        // (A3 S2b) A Workbench page in sight warms the local route; the hub's word on the
        // server and the reservation reach the warm-up.
        let role = self.panel_role(params["panel"].as_str().unwrap_or_default());
        if let Some(w) = self.warm() {
            match method {
                "ui.visibility" => {
                    let panel = params["panel"].as_str().unwrap_or_default();
                    let state = params["state"].as_str().unwrap_or_default();
                    // (W3-4b) A page of a conversation with the user's own key coming into sight
                    // wakes nothing on this PC; one going away is let go either way.
                    let wakes = state != "visible" || self.wakes_local(panel);
                    if (panel == PANEL || Self::child_of(panel).is_some()) && wakes {
                        w.visibility_for(panel, state, role.as_deref());
                    }
                }
                // (SD4) The composer's text changed: a head start for the wake. Only the
                // composer of a Workbench page; anything else is ignored. (#1946) Taking the
                // focus is not typing: the page may focus its composer by itself when it opens,
                // and opening a page loads no model.
                "ui.activity" => {
                    let panel = params["panel"].as_str().unwrap_or_default();
                    let known = panel == PANEL
                        || Self::child_of(panel).is_some_and(|id| {
                            self.convs.contains_key(id) || self.drafts.contains_key(id)
                        });
                    let kind = params["kind"].as_str();
                    if known
                        && params["node"] == COMPOSER
                        && kind == Some("typing")
                        && self.wakes_local(panel)
                    {
                        w.activity_for(role.as_deref());
                    }
                }
                warm::STATE => {
                    if let Some((state, ours)) = Server::read(&params, w.service()) {
                        Self::say_server(w, state, &params);
                        w.on_server(state, ours);
                    }
                }
                "facts.changed" if params["key"] == warm::RESERVED_FACT => {
                    w.on_reserved(params["value"] == true);
                }
                _ => {}
            }
        }
        // (#1848) A conversation page in sight is put its pictures; out of sight, nothing.
        if method == "ui.visibility" {
            if let Some(id) = params["panel"].as_str().and_then(Self::child_of) {
                let id = id.to_string();
                self.pictures_sight(&id, params["state"].as_str().unwrap_or_default());
            }
        }
        // (G5a) What is in sight is sent thumbnails; a page closed lets go of its own.
        if method == "ui.visibility" {
            let panel = params["panel"].as_str().unwrap_or_default();
            let state = params["state"].as_str().unwrap_or_default();
            if panel == PANEL {
                // (G4f) This PC is read once, the first time the page is in sight.
                self.maker
                    .set_pick(crate::library::read_pick(self.store.dir()));
                if self.maker.set_in_sight(state) {
                    self.page_changed();
                }
                self.generate.set_in_sight(state);
                self.generate_effects();
                // (G5c) The disk is read again each time the page comes into sight.
                if self.library.set_in_sight(state, self.generate.shown()) {
                    self.page_changed();
                }
            } else if let Some(id) = Generate::job_of(panel, PANEL) {
                self.generate.job_visibility(&id, state);
                self.generate_effects();
            }
        }
        // (A3 S7) The Workbench page in sight: the earlier Workbench is asked for its list
        // (at most once per earlier::ASK_EVERY). An earlier conversation's page closed: what it
        // held goes.
        if method == "ui.visibility" {
            let panel = params["panel"].as_str().unwrap_or_default();
            if panel == PANEL && params["state"] == "visible" {
                self.earlier.ask_list(Instant::now(), false);
                self.earlier_effects();
            } else if params["state"] == "closed" {
                if let Some(id) = Self::earlier_of(panel) {
                    self.earlier.close(id);
                }
            } else if params["state"] == "visible" {
                if let Some(id) = Self::earlier_of(panel) {
                    self.earlier.visible(id);
                    self.earlier_effects();
                }
            }
        }
        // (W3-4a) Whether a key is saved: asked again when the Workbench page comes into sight and
        // when an Allow reached the running app. Events, no timer.
        if (method == "ui.visibility" && params["panel"] == PANEL && params["state"] == "visible")
            || method == foxglove_plugin::hideout::MODULE_GRANTS
        {
            self.key.want_read();
        }
        // A closed page: a draft goes (it was never sent), a conversation's fold is let go
        // unless its engine runs.
        if method == "ui.visibility" && params["state"] == "closed" {
            if let Some(id) = params["panel"].as_str().and_then(Self::child_of) {
                let id = id.to_string();
                self.visible.remove(&id);
                self.held.remove(&id);
                if !self.runners.contains_key(&id)
                    && !self.room.contains(&id)
                    && !self.send_wait.contains_key(&id)
                {
                    self.convs.remove(&id);
                }
                if self.drafts.remove(&id).is_some() {
                    self.list();
                }
            }
        }
        if method == "facts.changed" && params["key"] == RESERVED_FACT {
            self.set_reserved(params["value"] == true);
        }
        if method == "facts.changed" && params["key"] == GAMING_FACT {
            self.set_gaming(params["value"] == true);
        }
        // (Gaming v2) Words only: a value not known is no reading.
        if method == "facts.changed" && params["key"] == crate::gaming::WHY_FACT {
            self.set_why(params["value"].as_str().map(str::to_string));
        }
        if method == "facts.changed" && params["key"] == crate::gaming::GAMES_FACT {
            self.set_games(crate::gaming::Games::from_value(&params["value"]));
        }
    }

    fn exit(&mut self) {
        self.exit = true;
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            // (A3 S5, contract 1.38) The user confirmed a row's Delete.
            "ui.child.action" => {
                let a: UiChildAction = serde_json::from_value(params)
                    .map_err(|e| RpcError::new(code::INVALID_PARAMS, e.to_string()))?;
                // (A3 S7) An earlier conversation's is answered once the earlier Workbench has
                // answered (`hub_line`); one reaching here can't wait for that.
                if Self::earlier_of(&a.panel).is_some() {
                    return Err(refused(earlier::words::DELETE_BROKEN));
                }
                // (G5a) A picture's or video's row.
                if let Some(id) = Generate::job_of(&a.panel, PANEL) {
                    let answered = self.generate.delete_row(&id);
                    self.generate_effects();
                    return answered;
                }
                self.delete(&a.panel)
            }
            _ => Err(RpcError::new(
                code::METHOD_NOT_FOUND,
                format!("no method {method}"),
            )),
        }
    }
}
