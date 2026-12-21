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
        folder: bool,
    ) -> Result<Value, RpcError> {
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
