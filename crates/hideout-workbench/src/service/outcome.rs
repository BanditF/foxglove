//! Show file and Show folder on a step that was running when Hideout closed (#2117 slice 2).
//! Neither runs the step again or writes anything: they only open Explorer.

use super::*;
use crate::conversation::Notice;
use crate::outcome;
use hideout_acp::visible;

/// (#2117 slice 6) The backstop Stop's memory of the reply that runs: whether it stopped the
/// reply already (once for one reply).
#[derive(Default)]
pub(super) struct Backstop {
    pub(super) fired: bool,
}

impl Service {
    /// (#2117 slice 6, plan section 3.4) A tool call's update of the reply that runs. A step
    /// Claude is asked about again that goes ahead with no card for it (the engine kept a rule,
    /// or ignored the Mode) stops the reply, by the way Stop does: cards answered no, the step's
    /// copy taken (the journal saw this update first). In progress, or already completed, with
    /// no card, stops it. One only announced pending waits: its card follows (which the card
    /// path asks again about), or its next update decides; one that fails was refused before it
    /// was asked and changed nothing. Never after the user pressed Stop first. The guard
    /// stays; the Mode comes back as after a Stop.
    pub(super) fn backstop_update(&mut self, id: &str, update: &Value) {
        if !matches!(
            update["sessionUpdate"].as_str(),
            Some("tool_call" | "tool_call_update")
        ) {
            return;
        }
        let (Some(tool), Some(c)) = (update["toolCallId"].as_str(), self.convs.get(id)) else {
            return;
        };
        if self.backstop.get(id).is_some_and(|b| b.fired)
            || self
                .runners
                .get(id)
                .is_some_and(|r| r.stop.load(Ordering::SeqCst))
        {
            return;
        }
        let completed = match c.thread.tool(tool).map(|t| t.status) {
            Some(ToolStatus::InProgress) => false,
            Some(ToolStatus::Completed) => true,
            _ => return,
        };
        if outcome::unasked(c, tool, completed).is_some() {
            let guards = outcome::unasked_guards(c, tool);
            self.backstop_fire(id, tool, guards);
        }
    }

    fn backstop_fire(&mut self, id: &str, tool: &str, guards: Vec<String>) {
        self.backstop.entry(id.to_string()).or_default().fired = true;
        if let Some(c) = self.convs.get_mut(id) {
            c.unasked.insert(tool.to_string());
            c.stopped_guards.extend(guards.iter().cloned());
        }
        self.record(id, &transcript::unasked_line(tool, &guards));
        let _ = self.stop(id);
        // A stop that ended the turn itself (the engine would not cancel) leaves the same trace.
        let ended = self
            .convs
            .get(id)
            .and_then(|c| c.thread.turns.last())
            .is_some_and(|t| t.end.is_some());
        if ended {
            self.give_back(id);
            self.start_checks(id);
        }
    }

    /// Show file (`folder` false) or Show folder under step `item` of turn `turn`. A press that
    /// could not open Explorer says so on the step's line, with the path to open by hand.
    pub(super) fn open_press(
        &mut self,
        id: &str,
        turn: usize,
        item: usize,
        what: OpenPress,
    ) -> Result<Value, RpcError> {
        let folder = what == OpenPress::Folder;
        // Don't ask about this again: an answer of the user's own, for the step.
        if what == OpenPress::Dismiss {
            return self.dismiss(id, turn, item);
        }
        if !self.convs.contains_key(id) {
            let Some(e) = self.store.get(id).cloned() else {
                return Err(gone());
            };
            let c = self.fold(&e).map_err(|_| refused(words::CANT_READ))?;
            self.convs.insert(id.to_string(), c);
        }
        let c = &self.convs[id];
        let Some(open) = c
            .thread
            .turns
            .get(turn)
            .filter(|t| matches!(t.end.as_ref(), Some(TurnEnd::Stopped(r)) if r == hideout_acp::model::INTERRUPTED))
            .map(crate::outcome::open_steps)
            .and_then(|o| o.into_iter().find(|o| o.last == item))
        else {
            return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
        };
        if folder != (open.class == outcome::Class::Command)
            || (!folder && !outcome::has_files(&open))
        {
            return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
        }
        let tool = open.tool.id.clone();
        if what == OpenPress::Check {
            // Only the newest turn's steps, with no reply running: a later message may have
            // changed the files.
            let latest = turn + 1 == c.thread.turns.len() || outcome::guarded(c, &tool);
            let busy = matches!(c.phase, Phase::Starting | Phase::Working);
            // A result that settled the step has no Check again (a press of the button that
            // went is stale), and nor has one that read nothing.
            let settled = c.outcomes.get(&tool).is_some_and(|k| {
                matches!(
                    k.verdict,
                    outcome::Verdict::Done | outcome::Verdict::NotDone
                ) || k.why == outcome::Why::NotRead
            });
            let checkable = matches!(
                open.class,
                outcome::Class::File | outcome::Class::Move | outcome::Class::Delete
            );
            if !latest || busy || settled || !checkable {
                return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
            }
            if !c.checking.contains(&tool) {
                if let Some(c) = self.convs.get_mut(id) {
                    c.pressed.insert(tool.clone());
                }
                self.run_checks(id, vec![tool], true);
                // "Checking ...", at once: the press is announced even when the result is
                // the one said before.
                self.changed(id);
            }
            return Ok(json!({}));
        }
        let folder_path = c.folder.clone();
        let project = visible::cut(
            &visible::one_line(&crate::page::file_name(&c.folder.display().to_string())),
            120,
        );
        if folder {
            let (show, tx, conv) = (self.show_folder.clone(), self.tx.clone(), id.to_string());
            let at = folder_path.clone();
            let (failed, gone) = (
                outcome::words::no_explorer(&outcome::shown_path(&at)),
                outcome::words::folder_gone(&project),
            );
            let started = live::background("workbench-show", move || {
                let shown = show(&at);
                let _ = tx.send(Input::StepShown {
                    id: conv,
                    tool,
                    shown,
                    failed,
                    gone,
                });
            });
            if !started {
                let line = outcome::words::no_explorer(&outcome::shown_path(&folder_path));
                self.step_said(id, &open.tool.id, Some(line));
            }
            return Ok(json!({}));
        }
        // Show file: only paths on a drive of this PC; Claude's relative paths are the
        // conversation's own folder's. Nothing of the disk is read on this thread.
        let raw = open.tool.paths();
        let mut paths = Vec::new();
        for r in &raw {
            match outcome::local_path(&folder_path, r) {
                Some(p) => paths.push(p),
                None => {
                    let line = outcome::words::not_local(&outcome::shown_path(Path::new(r)));
                    self.step_said(id, &tool, Some(line));
                    return Ok(json!({}));
                }
            }
        }
        let is_move = open.class == outcome::Class::Move && paths.len() == 2;
        let (reveal, tx, conv) = (self.reveal.clone(), self.tx.clone(), id.to_string());
        let started = live::background("workbench-show", {
            let (paths, tool) = (paths.clone(), tool.clone());
            move || {
                // A move shows where it went if it is there, else where it was.
                let path = if is_move && paths[1].exists() {
                    paths[1].clone()
                } else {
                    paths[0].clone()
                };
                let at = if path.exists() {
                    Some(path.clone())
                } else {
                    path.parent().filter(|p| p.is_dir()).map(Path::to_path_buf)
                };
                let shown = match at.map(|p| reveal(&p)) {
                    Some(Ok(())) => Shown::Opened,
                    Some(Err(e)) => {
                        log::warn!("workbench: Show file: {e}");
                        Shown::Failed
                    }
                    None => Shown::Gone,
                };
                let name = crate::undo::names(std::slice::from_ref(&path));
                let _ = tx.send(Input::StepShown {
                    id: conv,
                    tool,
                    shown,
                    failed: outcome::words::no_explorer(&outcome::shown_path(&path)),
                    gone: outcome::words::file_gone(&name),
                });
            }
        });
        if !started {
            let line = outcome::words::no_explorer(&outcome::shown_path(&paths[0]));
            self.step_said(id, &tool, Some(line));
        }
        Ok(json!({}))
    }

    /// A Show file or Show folder ended: Explorer opened and nothing more is said, or the line
    /// says what is wrong and what to do.
    pub(super) fn step_shown(
        &mut self,
        id: &str,
        tool: &str,
        shown: Shown,
        failed: String,
        gone: String,
    ) {
        let line = match shown {
            Shown::Opened => None,
            Shown::Gone => Some(gone),
            Shown::Failed => Some(failed),
        };
        self.step_said(id, tool, line);
    }

    fn step_said(&mut self, id: &str, tool: &str, line: Option<String>) {
        let Some(c) = self.convs.get_mut(id) else {
            return;
        };
        match line {
            None => {
                c.open_said.remove(tool);
            }
            Some(l) => {
                c.open_said.insert(tool.to_string(), l);
            }
        }
        self.changed(id);
    }
}

impl Service {
    /// The steps of the newest turn that were running when Hideout closed and have no result
    /// yet (nothing in the transcript, no check on the way) are checked, each on a thread of its
    /// own. Opening a conversation again finds a result and starts nothing.
    pub(super) fn start_checks(&mut self, id: &str) {
        let Some(c) = self.convs.get(id) else {
            return;
        };
        if matches!(c.phase, Phase::Starting | Phase::Working) {
            return;
        }
        let todo: Vec<String> = c
            .thread
            .turns
            .last()
            .filter(|t| matches!(t.end.as_ref(), Some(TurnEnd::Stopped(r)) if r == hideout_acp::model::INTERRUPTED))
            .map(crate::outcome::open_steps)
            .into_iter()
            .flatten()
            .filter(|o| {
                matches!(
                    o.class,
                    outcome::Class::File | outcome::Class::Move | outcome::Class::Delete
                ) && !c.outcomes.contains_key(&o.tool.id)
                    && !c.checking.contains(&o.tool.id)
            })
            .map(|o| o.tool.id)
            .collect();
        if !todo.is_empty() {
            self.run_checks(id, todo, false);
        }
    }

    /// Starts the file checks of the open steps `tools` of `id`'s newest turn: one thread for
    /// the conversation, checking them in order. False when it could not start (the page then
    /// keeps the words that say it may not have finished).
    pub(super) fn run_checks(&mut self, id: &str, tools: Vec<String>, again: bool) -> bool {
        let Some(c) = self.convs.get(id) else {
            return false;
        };
        // The newest turn's steps, and any step still asked about again.
        let mut open = c
            .thread
            .turns
            .last()
            .map(crate::outcome::open_steps)
            .unwrap_or_default();
        open.extend(outcome::guards(c).into_iter().map(|g| g.open));
        let folder = c.folder.clone();
        let mut specs = Vec::new();
        for tool in &tools {
            let Some(o) = open.iter().find(|o| &o.tool.id == tool) else {
                continue;
            };
            let kept = self
                .undo
                .journal(id, &folder)
                .map(|j| j.kept(tool))
                .unwrap_or_default();
            specs.push(outcome::Spec {
                tool: o.tool.clone(),
                class: o.class,
                folder: folder.clone(),
                kept,
                fixed: crate::pictures::fixed_drive,
            });
        }
        if specs.is_empty() {
            return false;
        }
        let names: Vec<String> = specs.iter().map(|s| s.tool.id.clone()).collect();
        let (tx, conv) = (self.tx.clone(), id.to_string());
        let started = live::background("workbench-check", move || {
            for spec in specs {
                let report = outcome::check(&spec);
                let _ = tx.send(Input::StepChecked {
                    id: conv.clone(),
                    tool: spec.tool.id,
                    report: Box::new(report),
                    again,
                });
            }
        });
        if started {
            if let Some(c) = self.convs.get_mut(id) {
                c.checking.extend(names);
            }
        }
        started
    }

    /// A check ended. A result for a conversation that went on meanwhile (a reply runs, or the
    /// step is no longer in the newest turn) is dropped: the files may have changed since.
    pub(super) fn step_checked(
        &mut self,
        id: &str,
        tool: &str,
        report: outcome::Report,
        again: bool,
    ) {
        let Some(c) = self.convs.get_mut(id) else {
            return;
        };
        c.checking.remove(tool);
        let open = !matches!(c.phase, Phase::Starting | Phase::Working)
            && c.thread
                .turns
                .last()
                .filter(|t| matches!(t.end.as_ref(), Some(TurnEnd::Stopped(r)) if r == hideout_acp::model::INTERRUPTED))
                .map(crate::outcome::open_steps)
                .is_some_and(|o| o.iter().any(|o| o.tool.id == tool));
        let open = (open
            || (!matches!(c.phase, Phase::Starting | Phase::Working) && outcome::guarded(c, tool)))
            && c.send_checking.is_none();
        if !open {
            self.changed(id);
            return;
        }
        self.settle_check(id, tool, report, again);
        self.changed(id);
    }
}

/// How long a message waits for the files it asks Claude about again to be read.
pub(super) const SEND_CHECK_LIMIT: Duration = Duration::from_secs(10);

/// The results of the check before a message: the token it was started with, and each step's.
pub(super) type SendChecked = (u64, Vec<(String, Box<outcome::Report>)>);

/// The most steps read just before a message goes.
const SEND_CHECK_STEPS: usize = 8;

/// A message waiting for the check of the steps it asks about again (#2117 slice 5).
pub(super) struct SendWait {
    token: u64,
    text: String,
    pub(super) deadline: Instant,
}

impl Service {
    /// What a check found is kept: in the conversation, in the transcript when it changed, and
    /// in Undo's journal when the change is there. A result that settles the step ends the
    /// asking again about it. (Whether the result is still for the newest turn is the caller's.)
    pub(super) fn settle_check(
        &mut self,
        id: &str,
        tool: &str,
        report: outcome::Report,
        again: bool,
    ) {
        let Some(c) = self.convs.get_mut(id) else {
            return;
        };
        let found = report.checked;
        let was = c.outcomes.insert(tool.to_string(), found);
        // The press's own line (Explorer didn't open) gives way to what was found.
        c.open_said.remove(tool);
        let changed = was != Some(found);
        if changed {
            c.rechecked.remove(tool);
        } else if again {
            c.rechecked.insert(tool.to_string());
        }
        let folder = c.folder.clone();
        // The journal's mark first, then the line that says it: a close between the two leaves
        // a mark with no line, and the next opening checks again and finds the mark in place.
        if found.verdict == outcome::Verdict::Done {
            if let Some(j) = self.undo.journal(id, &folder) {
                for (p, after) in report.after {
                    j.set_after(tool, &p, after);
                }
            }
        }
        if changed {
            self.record(id, &found.line(tool));
        }
        match found.verdict {
            outcome::Verdict::Done => self.clear_guard(id, tool, "done"),
            outcome::Verdict::NotDone => self.clear_guard(id, tool, "not_done"),
            _ => {}
        }
        self.give_back_if_clear(id);
    }

    /// Hideout stops asking again about step `tool` (written once).
    pub(super) fn clear_guard(&mut self, id: &str, tool: &str, why: &str) {
        let Some(c) = self.convs.get_mut(id) else {
            return;
        };
        if c.cleared.insert(tool.to_string()) {
            self.record(id, &transcript::guard_clear_line(tool, why));
        }
    }

    /// The message of `id` is about to be written and Claude must ask before it does a step
    /// again: with the engine running in a Mode that asks nothing, it is set to Manual first
    /// (the user's Mode kept to give back, with the conversation); if the engine won't, the
    /// message is not sent and the words say so.
    pub(super) fn ask_first(
        &mut self,
        id: &str,
        guards: &[outcome::Guard],
    ) -> Result<(), RpcError> {
        let Some(c) = self.convs.get(id) else {
            return Ok(());
        };
        let safe = c.safe_mode.clone();
        let live = self
            .runners
            .get(id)
            .and_then(|r| r.engine.clone())
            .zip(c.session.clone());
        let current = c.modes.as_ref().map(|m| m.current.clone());
        let (Some((engine, session)), Some(cur)) = (live, current) else {
            // No engine runs: the next one opens in its safe Mode, and the Mode kept for the
            // one that ran is not given back after that.
            if c.back.is_some() {
                self.record(id, &transcript::guard_line(None, None));
                if let Some(c) = self.convs.get_mut(id) {
                    c.back = None;
                    c.back_name = None;
                }
            }
            return Ok(());
        };
        // Only a Mode that lets Claude change things without asking is switched: Manual asks
        // already, and planning changes nothing.
        if !c.changes_without_asking(&cur) {
            return Ok(());
        }
        let name = c.mode_name(&cur);
        let manual = c.mode_name(&safe);
        if let Err(e) = engine.reapply_safe(&session) {
            log::warn!("workbench: the engine would not switch to Manual before a message: {e}");
            let (because, about) = outcome::because(guards);
            if let Some(c) = self.convs.get_mut(id) {
                c.notice = Some(Notice::AskFailed {
                    because,
                    about,
                    manual: manual.clone(),
                });
            }
            self.changed(id);
            return Err(refused(&outcome::words::not_manual(
                &self.engine.short,
                &manual,
            )));
        }
        self.record(id, &transcript::mode_line(&safe));
        self.record(id, &transcript::guard_line(Some(&cur), Some(&name)));
        if let Some(c) = self.convs.get_mut(id) {
            c.picked_mode(&safe);
            c.back = Some(cur);
            c.back_name = Some(name);
        }
        self.keep_user_mode(id, None);
        Ok(())
    }

    /// Don't ask about this again, pressed under step `item` of turn `turn`: it counts as an
    /// answer (written, with the reason `dismissed`), and the Mode comes back if nothing else
    /// is asked about.
    fn dismiss(&mut self, id: &str, turn: usize, item: usize) -> Result<Value, RpcError> {
        let no = || RpcError::new(code::UNSUPPORTED, "no such control");
        let Some(c) = self.convs.get(id) else {
            return Err(no());
        };
        let Some(g) = outcome::guards(c)
            .into_iter()
            .find(|g| g.turn == turn && g.open.last == item)
        else {
            return Err(no());
        };
        self.clear_guard(id, &g.open.tool.id, "dismissed");
        self.give_back_if_clear(id);
        self.changed(id);
        Ok(json!({}))
    }

    /// The index keeps the Mode the user picked (None: the safe mode).
    fn keep_user_mode(&mut self, id: &str, mode: Option<String>) {
        if let Some(mut e) = self.store.get(id).cloned() {
            e.user_mode = mode.filter(|m| *m != self.engine.safe_mode);
            let _ = self.store.put(e);
        }
    }

    /// The notice above the composer: Claude asks first, and the Mode comes back after.
    pub(super) fn asks_first_notice(&mut self, id: &str, guards: &[outcome::Guard]) {
        let (because, about) = outcome::because(guards);
        let Some(c) = self.convs.get_mut(id) else {
            return;
        };
        if let Some(back) = c.back.clone() {
            c.notice = Some(Notice::AsksFirst {
                because,
                about,
                back,
            });
        }
    }

    /// The files the message asks Claude about again are read once more before it goes, on a
    /// thread of its own. False when nothing is read or the thread could not start: the message
    /// then goes with the asking in place and nothing said about what the files hold.
    pub(super) fn hold_for_check(
        &mut self,
        id: &str,
        text: &str,
        open: Vec<outcome::Open>,
    ) -> bool {
        let Some(folder) = self.convs.get(id).map(|c| c.folder.clone()) else {
            return false;
        };
        let mut specs = Vec::new();
        for o in open.iter().take(SEND_CHECK_STEPS) {
            let kept = self
                .undo
                .journal(id, &folder)
                .map(|j| j.kept(&o.tool.id))
                .unwrap_or_default();
            specs.push(outcome::Spec {
                tool: o.tool.clone(),
                class: o.class,
                folder: folder.clone(),
                kept,
                fixed: crate::pictures::fixed_drive,
            });
        }
        if specs.is_empty() {
            return false;
        }
        self.send_seq += 1;
        let token = self.send_seq;
        let (tx, conv) = (self.tx.clone(), id.to_string());
        let started = live::background("workbench-check", move || {
            let reports = specs
                .into_iter()
                .map(|s| {
                    let r = outcome::check(&s);
                    (s.tool.id, Box::new(r))
                })
                .collect();
            let _ = tx.send(Input::SendChecked {
                id: conv,
                token,
                reports,
            });
        });
        if started {
            self.send_wait.insert(
                id.to_string(),
                SendWait {
                    token,
                    text: text.to_string(),
                    deadline: Instant::now() + self.send_limit,
                },
            );
            // Said quietly while the files are read.
            let files: Vec<PathBuf> = open
                .iter()
                .take(SEND_CHECK_STEPS)
                .flat_map(|o| o.tool.paths())
                .map(PathBuf::from)
                .collect();
            if let Some(c) = self.convs.get_mut(id) {
                c.send_checking = Some(crate::undo::names(&files));
            }
        }
        started
    }

    /// The check before a message ended (`done`), or ran out of time (None): what it found is
    /// kept, then the message goes, asking again about what is still unknown.
    pub(super) fn send_check_ended(&mut self, id: &str, done: Option<SendChecked>) {
        let Some(w) = self.send_wait.get(id) else {
            return;
        };
        if let Some((token, _)) = &done {
            if *token != w.token {
                return;
            }
        }
        let Some(w) = self.send_wait.remove(id) else {
            return;
        };
        let Some(c) = self.convs.get_mut(id) else {
            return;
        };
        c.send_checking = None;
        for (tool, report) in done.map(|d| d.1).unwrap_or_default() {
            self.settle_check(id, &tool, *report, false);
        }
        self.give_back_if_clear(id);
        self.go(id, &w.text);
        self.list();
        self.changed(id);
    }

    /// Gives the user's Mode back when no step is asked about again any more.
    pub(super) fn give_back_if_clear(&mut self, id: &str) {
        if self
            .convs
            .get(id)
            .is_some_and(|c| outcome::guards(c).is_empty())
        {
            self.give_back(id);
            // With no engine to give the Mode back to, the line about asking first goes: nothing
            // is asked about any more.
            if let Some(c) = self.convs.get_mut(id) {
                if matches!(c.notice, Some(Notice::AsksFirst { .. })) {
                    c.notice = None;
                }
            }
        }
    }

    /// Sets the Mode the message's Manual took the place of: once the card that asks again was
    /// answered, or when the reply ends. With no engine running it stays kept for later.
    pub(super) fn give_back(&mut self, id: &str) {
        let Some(c) = self.convs.get(id) else {
            return;
        };
        let Some(back) = c.back.clone() else {
            return;
        };
        let (Some(engine), Some(session)) = (
            self.runners.get(id).and_then(|r| r.engine.clone()),
            c.session.clone(),
        ) else {
            return;
        };
        match engine.set_mode(&session, &back) {
            Ok(_) => {
                self.record(id, &transcript::mode_line(&back));
                if let Some(c) = self.convs.get_mut(id) {
                    c.picked_mode(&back);
                    c.notice = Some(Notice::ModeBack { back: back.clone() });
                }
                self.keep_user_mode(id, Some(back));
            }
            Err(e) => {
                log::warn!("workbench: the engine would not go back to {back:?}: {e}");
                // It stays in Manual, said once; nothing is tried again by itself.
                self.record(id, &transcript::guard_line(None, None));
                if let Some(c) = self.convs.get_mut(id) {
                    c.back = None;
                    c.back_name = None;
                    c.notice = Some(Notice::BackFailed { back: back.clone() });
                }
            }
        }
    }
}
