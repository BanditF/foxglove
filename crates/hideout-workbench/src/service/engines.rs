//! The engine's side: a start that finished and every event an engine sends.

use super::*;

impl Service {
    pub(super) fn started(&mut self, id: &str, gen: u64, result: Result<Box<Started>, NotStarted>) {
        if !self.current(id, gen) {
            // Stopped, closed or deleted meanwhile: an engine that started anyway ends, and
            // a delete waiting for it learns its session (A3 S5).
            let stale = self.stale_starts.remove(&(id.to_string(), gen));
            if let Ok(s) = result {
                let session = Some(s.opened.session.clone());
                let deleted = self.parked.contains_key(id);
                // A key engine (no preparation) never unloads the local route's model.
                let release = s.prepared.is_some();
                self.after_close_with(Some(id), Some(s.engine), session, deleted, release);
            }
            if stale {
                self.on_closed(id, None, true);
            }
            return;
        }
        let s = match result {
            Ok(s) => s,
            Err(why) => {
                let key = self.is_key(id);
                self.runners.remove(id);
                self.lifecycle.closed(id);
                self.warm_turn_ended(id);
                match why {
                    NotStarted::Refused(f) => {
                        let mut f = self.during_hold(id, f, false);
                        // (#1848) A named load another conversation here is using isn't
                        // "another program's": the card says so.
                        if let Failure::OtherLoaded { loads, in_use, .. } = &mut f {
                            if in_use.is_none() {
                                *in_use = self.loads_in_use(id, loads);
                            }
                        }
                        if let Some(c) = self.convs.get_mut(id) {
                            c.engine_live = false;
                        }
                        self.end_turn(id, TurnEnd::Failed(f));
                    }
                    NotStarted::Stopped => {
                        self.end_turn(id, TurnEnd::Stopped("cancelled".into()));
                    }
                }
                if !key && self.local_runners_none() {
                    // A start that loaded and then failed leaves nothing loaded behind.
                    self.after_close(None, None, None, false);
                }
                self.changed(id);
                self.next_in_room();
                return;
            }
        };
        let session = s.opened.session.clone();
        // The session is in the index before any prompt: a crash still leaves delete something
        // to find (plan A3 §2.1).
        if let Some(mut e) = self.store.get(id).cloned() {
            if e.session.as_deref() != Some(session.as_str()) || e.user_mode.is_some() {
                e.session = Some(session.clone());
                // Resume and load set the safe mode again.
                e.user_mode = None;
                if let Err(err) = self.store.put(e) {
                    log::warn!("workbench: couldn't write the session to the index: {err}");
                }
            }
        }
        let mode = s.opened.modes.as_ref().map(|m| m.current.as_str());
        self.record(id, &transcript::opened_line(&session, s.how, mode));
        if let Some(c) = self.convs.get_mut(id) {
            // A new engine run: the cost of the earlier ones is kept (it never falls).
            c.thread.engine_began();
        }
        // A load replays the whole history: only what the transcript lacks is kept and drawn,
        // in the turn it belongs to (plan A3 §2.2.5; review 1764 S5).
        if !s.replayed.is_empty() {
            let lines = self.store.replay_marks(id).unwrap_or_default();
            let missing = transcript::missing(&lines, &s.replayed);
            for u in &missing {
                self.record(id, &transcript::recovered_line(u));
            }
            if let Some(c) = self.convs.get_mut(id) {
                transcript::recover(c, &missing);
            }
        }
        let text = self
            .runners
            .get(id)
            .map(|r| r.text.clone())
            .unwrap_or_default();
        let stop = self
            .runners
            .get(id)
            .is_some_and(|r| r.stop.load(Ordering::SeqCst));
        if let Some(r) = self.runners.get_mut(id) {
            r.engine = Some(s.engine.clone());
            r.prepared = s.prepared.clone();
        }
        let mut gave_up = false;
        if let Some(c) = self.convs.get_mut(id) {
            c.opened(&s.opened, s.show_cost);
            c.user_mode = None;
            // The engine opens in its safe Mode, and the user's Mode is not ours to bring back
            // after that (#2117 slice 5): what was kept for it goes.
            gave_up = c.back.take().is_some();
            c.back_name = None;
            if gave_up {
                c.clear_asks_notice();
            }
            c.engine_live = true;
            c.preparing = None;
        }
        if gave_up {
            self.record(id, &transcript::guard_line(None, None));
        }
        let now = Instant::now();
        if stop {
            self.end_turn(id, TurnEnd::Stopped("cancelled".into()));
            self.lifecycle.set(id, Activity::Idle, now);
        } else {
            let (out, noted) = self.outgoing(id, &text);
            match s.engine.prompt(&session, &out) {
                Ok(()) => {
                    self.noted(id, noted);
                    if let Some(c) = self.convs.get_mut(id) {
                        c.phase = Phase::Working;
                    }
                    self.lifecycle.set(id, Activity::Working, now);
                    self.requiet(id, now);
                }
                Err(e) => {
                    self.end_turn(id, TurnEnd::Failed(e.failure()));
                    self.lifecycle.set(id, Activity::Idle, now);
                }
            }
        }
        self.changed(id);
    }

    pub(super) fn engine_event(&mut self, id: &str, gen: u64, ev: EngineEvent) {
        if !self.current(id, gen) {
            return;
        }
        let Some(engine) = self.runners.get(id).and_then(|r| r.engine.clone()) else {
            return;
        };
        if !self.refold(id) {
            return;
        }
        let now = Instant::now();
        // A reply's failure while the GPU is set aside is the reservation's (Thicket's Free GPU
        // unloaded the model under it).
        let ev = match ev {
            EngineEvent::TurnEnded {
                session,
                end: TurnEnd::Failed(f),
            } => EngineEvent::TurnEnded {
                session,
                end: TurnEnd::Failed(self.during_hold(id, f, self.reserved)),
            },
            // (#2117 slice 6) A reply Hideout stopped for a step started with no card ends as
            // one that stopped when Hideout closed would: its steps read the same, and get the
            // same check.
            EngineEvent::TurnEnded { session, .. }
                if self.backstop.get(id).is_some_and(|b| b.fired) =>
            {
                EngineEvent::TurnEnded {
                    session,
                    end: TurnEnd::Stopped(INTERRUPTED.into()),
                }
            }
            ev => ev,
        };
        match &ev {
            EngineEvent::Stderr(line) => {
                log::debug!("workbench: engine of {id}: {line}");
                return;
            }
            EngineEvent::Ended => {
                self.engine_ended(id, &ev, engine, now);
                return;
            }
            _ => {}
        }
        // (A3 S4) A card's files are copied before the card is drawn, so before any answer can
        // go: in Manual mode the engine writes only after the answer.
        if let EngineEvent::Permission { params, .. } = &ev {
            self.copy_for_card(id, params);
        }
        if let Some(line) = transcript::event_line(&ev) {
            self.record(id, &line);
        }
        if let Some(c) = self.convs.get_mut(id) {
            c.on_event(&ev, &*engine);
        }
        // (A3 S4) An edit announced (copied now, racing the write) or ended (its mark).
        if let EngineEvent::Update { update, .. } = &ev {
            self.journal_step(id, update);
            self.backstop_update(id, update);
        }
        match &ev {
            EngineEvent::Permission { .. } => self.lifecycle.set(id, Activity::Waiting, now),
            EngineEvent::PermissionExpired { .. } => {
                let waiting = self.convs.get(id).is_some_and(|c| c.thread.waiting() > 0);
                if !waiting {
                    self.lifecycle.set(id, Activity::Working, now);
                }
            }
            EngineEvent::TurnEnded { end, .. } => {
                self.key_news(id, end);
                let backstopped = self.backstop.remove(id).is_some_and(|b| b.fired);
                if let Some(r) = self.runners.get_mut(id) {
                    r.text.clear();
                }
                self.lifecycle.set(id, Activity::Idle, now);
                // (#2117 slice 5) The reply ended: the user's Mode comes back, and the next
                // message asks again if nothing answered it.
                self.give_back(id);
                // (#2117 slice 6) The steps of a reply Hideout stopped are read once, as after
                // a close.
                if backstopped {
                    self.start_checks(id);
                }
                // (A3 S2b) Idle on the warm-up's model counts from here.
                self.warm_turn_ended(id);
                self.next_in_room();
                // (W3-4b) The key changed during the reply: this engine goes now.
                if self.runners.get(id).is_some_and(|r| r.retire) {
                    self.requiet(id, now);
                    self.close_engine_with(id, false);
                    return;
                }
            }
            EngineEvent::Update { update, .. }
                if update["sessionUpdate"] == "session_info_update" =>
            {
                if let Some(t) = update["title"].as_str() {
                    self.engine_title(id, t);
                }
            }
            _ => {}
        }
        // (W3-4e) Anything the engine said (not its stderr, which returned above) is news.
        self.requiet(id, now);
        self.changed(id);
    }

    /// The engine ended: its reply (if one was open) fails, and its runner and process go.
    fn engine_ended(
        &mut self,
        id: &str,
        ev: &EngineEvent,
        engine: Arc<hideout_acp::Engine>,
        now: Instant,
    ) {
        self.record(id, &transcript::event_line(ev).expect("kept"));
        let failure = self.during_hold(id, Failure::EngineStopped, self.reserved);
        let backstopped = self.backstop.get(id).is_some_and(|b| b.fired);
        if self.convs.get(id).is_some_and(transcript::open_turn) {
            self.end_turn(id, TurnEnd::Failed(failure));
            // (#2117 slice 6) A reply Hideout stopped keeps its steps' check, whatever ended it.
            if backstopped {
                self.start_checks(id);
            }
        }
        self.backstop.remove(id);
        if let Some(c) = self.convs.get_mut(id) {
            c.on_event(ev, &*engine);
            c.engine_live = false;
            if c.session.is_some()
                && c.thread
                    .turns
                    .last()
                    .is_some_and(|t| !matches!(t.end, Some(TurnEnd::Failed(_))))
            {
                c.phase = Phase::Closed;
            }
        }
        let key = self.is_key(id);
        self.runners.remove(id);
        self.requiet(id, now);
        self.lifecycle.closed(id);
        self.after_close_with(Some(id), Some(engine), None, false, !key);
        self.changed(id);
        self.next_in_room();
    }

    /// A live conversation is always folded; one dropped meanwhile is folded again. False when
    /// it can't be (the event is then dropped).
    fn refold(&mut self, id: &str) -> bool {
        if self.convs.contains_key(id) {
            return true;
        }
        let Some(e) = self.store.get(id).cloned() else {
            return false;
        };
        match self.fold(&e) {
            Ok(mut c) => {
                c.phase = Phase::Working;
                c.engine_live = true;
                self.convs.insert(id.to_string(), c);
                true
            }
            Err(_) => false,
        }
    }
}
