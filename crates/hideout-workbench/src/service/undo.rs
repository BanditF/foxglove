//! Undo, Redo and Show file on a step's line (A3 S4).

use super::*;

impl Service {
    /// (A3 S4) Undo, Redo or Show file on step `item` of turn `turn`. A refusal is drawn on the
    /// step's line with what to do next, so the press itself is answered `{}`.
    pub(super) fn undo_press(
        &mut self,
        id: &str,
        turn: usize,
        item: usize,
        what: UndoButton,
    ) -> Result<Value, RpcError> {
        if !self.convs.contains_key(id) {
            let Some(e) = self.store.get(id).cloned() else {
                return Err(gone());
            };
            let c = self.fold(&e).map_err(|_| refused(words::CANT_READ))?;
            self.convs.insert(id.to_string(), c);
        }
        let c = &self.convs[id];
        let Some(tool) = c
            .thread
            .turns
            .get(turn)
            .and_then(|t| t.items.get(item))
            .and_then(crate::page::item_tool)
            .map(str::to_string)
        else {
            return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
        };
        let (folder, busy) = (
            c.folder.clone(),
            matches!(c.phase, Phase::Starting | Phase::Working),
        );
        let mut lines = Vec::new();
        let said = self.undo_refused.entry(id.to_string()).or_default();
        match what {
            UndoButton::Show => {
                if let Some(Refusal::Drift { path, redo } | Refusal::RevealFailed { path, redo }) =
                    said.get(&tool).cloned()
                {
                    let there = crate::undo::inside(&folder, &path).is_ok() && path.is_file();
                    if !there {
                        said.insert(tool, Refusal::Gone { redo, path });
                    } else if let Err(e) = (self.reveal)(&path) {
                        log::warn!("workbench: Show file: {e}");
                        said.insert(tool, Refusal::RevealFailed { redo, path });
                    } else {
                        said.insert(tool, Refusal::Drift { redo, path });
                    }
                }
            }
            UndoButton::Undo | UndoButton::Redo if busy => {
                said.insert(
                    tool,
                    Refusal::Running {
                        redo: what == UndoButton::Redo,
                    },
                );
            }
            UndoButton::Undo | UndoButton::Redo => {
                let redo = what == UndoButton::Redo;
                let Some(j) = self.undo.journal(id, &folder) else {
                    return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
                };
                let r = if redo { j.redo(&tool) } else { j.undo(&tool) };
                let paths = j.paths(&tool);
                match r {
                    Ok(false) => {
                        said.remove(&tool);
                    }
                    Ok(true) => {
                        for p in paths {
                            lines.push(transcript::undo_line(redo, &tool, &p));
                        }
                        said.remove(&tool);
                    }
                    Err(r) => {
                        said.insert(tool, r);
                    }
                }
            }
        }
        for l in &lines {
            self.record(id, l);
        }
        self.undo.trim();
        self.changed(id);
        Ok(json!({}))
    }
}
