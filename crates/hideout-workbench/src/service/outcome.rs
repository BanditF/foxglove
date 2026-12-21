//! Show file and Show folder on a step that was running when Hideout closed (#2117 slice 2).
//! Neither runs the step again or writes anything: they only open Explorer.

use super::*;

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
        let tool = open.tool.id.clone();
        let target = if folder {
            Some(c.folder.clone())
        } else {
            crate::outcome::show_path(&open)
        };
        let Some(path) = target else {
            return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
        };
        if folder {
            let (show, tx, conv) = (self.show_folder.clone(), self.tx.clone(), id.to_string());
            let at = path.clone();
            let started = live::background("workbench-show", move || {
                let shown = show(&at);
                let _ = tx.send(Input::StepShown {
                    id: conv,
                    tool,
                    path: at,
                    shown,
                });
            });
            if !started {
                self.step_shown(id, &open.tool.id, &path, Shown::Failed);
            }
            return Ok(json!({}));
        }
        // A file that is gone: its folder, if that is there, else the words.
        let at = if path.exists() {
            Some(path.clone())
        } else {
            path.parent().filter(|p| p.is_dir()).map(Path::to_path_buf)
        };
        let opened = at.map(|p| (self.reveal)(&p));
        let shown = match opened {
            Some(Ok(())) => Shown::Opened,
            Some(Err(e)) => {
                log::warn!("workbench: Show file: {e}");
                Shown::Failed
            }
            None => Shown::Failed,
        };
        self.step_shown(id, &tool, &path, shown);
        Ok(json!({}))
    }

    /// A Show file or Show folder ended: Explorer opened and nothing more is said, or the line
    /// names the path.
    pub(super) fn step_shown(&mut self, id: &str, tool: &str, path: &Path, shown: Shown) {
        let Some(c) = self.convs.get_mut(id) else {
            return;
        };
        match shown {
            Shown::Opened => {
                c.open_said.remove(tool);
            }
            Shown::Gone | Shown::Failed => {
                let at = shown_path(path);
                c.open_said
                    .insert(tool.to_string(), crate::outcome::words::no_explorer(&at));
            }
        }
        self.changed(id);
    }
}
