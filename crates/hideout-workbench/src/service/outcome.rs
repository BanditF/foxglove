//! Show file and Show folder on a step that was running when Hideout closed (#2117 slice 2).
//! Neither runs the step again or writes anything: they only open Explorer.

use super::*;
use crate::outcome;
use hideout_acp::visible;

impl Service {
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
            let latest = turn + 1 == c.thread.turns.len();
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
        let open = c
            .thread
            .turns
            .last()
            .map(crate::outcome::open_steps)
            .unwrap_or_default();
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
        if !open {
            self.changed(id);
            return;
        }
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
        self.changed(id);
    }
}
