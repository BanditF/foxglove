// SPDX-License-Identifier: MIT
//! The host strip on an app's page and the ribbon's In progress group, in the hub window
//! (slice 8 F15, [`crate::host_strip`]). The strip is hub-drawn above the app's own page, like
//! the crash bar, so an app cannot dress it; the rows come from the facts as they are now.

use super::*;
use crate::host_strip::{self as host, Note, Phase, StripAct, StripView};

/// The view state of the strips (not saved): open log boxes, the last Copy, and the phase each
/// row was last seen in, so a change is said once.
#[derive(Default)]
pub(super) struct HostView {
    pub(super) apps: host::HostApps,
    logs: HashSet<(String, String)>,
    copied: Option<(String, String)>,
    seen: HashMap<(String, String), u8>,
}

impl Hub {
    /// The app pages' modules in the shell's order, without repeats.
    fn page_modules(&self) -> Vec<String> {
        let mut ids: Vec<String> = Vec::new();
        for p in self.panels.in_slot(Slot::Page) {
            if !ids.contains(&p.key.module) {
                ids.push(p.key.module.clone());
            }
        }
        ids
    }

    /// Reads the saved ribbon choices (the control reads them again only on a change).
    pub(super) fn host_refresh(&mut self) {
        let ids = self.page_modules();
        if let Some(h) = self.host.as_mut() {
            self.host_view.apps = h.apps(&ids);
        }
    }

    /// The app's modules on the ribbon: (above the divider, under In progress).
    pub(super) fn ribbon_modules(&self) -> (Vec<String>, Vec<String>) {
        host::ribbon_order(&self.page_modules(), &self.host_view.apps)
    }

    /// The strip of `module`'s page as it is now.
    fn strip_view(&mut self, module: &str) -> StripView {
        let app = host::plain(&self.panels.module_name(module), 260);
        let stage = self
            .host_view
            .apps
            .in_progress(module)
            .then(|| self.host_view.apps.dev.get(module).cloned())
            .flatten();
        let mut v = StripView {
            app: app.clone(),
            stage,
            stage_saving: false,
            stage_note: None,
            rows: Vec::new(),
        };
        let Some(h) = self.host.as_mut() else {
            return v;
        };
        let notes = h.notes(module);
        v.stage_note = notes.stage;
        v.stage_saving = notes.stage_saving;
        if !h.can_start() {
            return v;
        }
        let Some(m) = self.panels.manifest(module) else {
            return v;
        };
        let off = self.panels.module_state(module) == Some("off");
        let start_with = self
            .host_view
            .apps
            .start_with
            .get(module)
            .cloned()
            .unwrap_or_default();
        for l in m.launches.iter().filter(|l| l.hosted) {
            let fact = self
                .panels
                .fact(&format!("module.{module}.launch.{}", l.id));
            let has_log = h.has_log(module, &l.id);
            let on = start_with.contains(&l.id);
            let mut r = host::row_view(l, &app, fact, off, has_log, on);
            r.saving = notes.saving.contains(&l.id);
            // The engine's own reason first (also for a start no press made: Start with
            // Hideout, a restart after a build), else the line a press left.
            r.note = h
                .refusal(module, &l.id)
                .map(|why| Note {
                    text: host::plain(&why, 600),
                    error: true,
                })
                .or_else(|| notes.rows.get(&l.id).cloned());
            let key = (module.to_string(), l.id.clone());
            if self.host_view.copied.as_ref() == Some(&key) {
                r.note = Some(Note {
                    text: host::COPIED.into(),
                    error: false,
                });
            }
            if self.host_view.logs.contains(&key) {
                r.log = Some(host::log_lines(&h.log(module, &l.id)));
            }
            v.rows.push(r);
        }
        v
    }

    /// The strip above `key`'s page, and what its presses ask for.
    pub(super) fn host_strip_ui(&mut self, ui: &mut egui::Ui, t: &Tokens, key: &PanelKey) {
        // On the app's own pages, not on the pages its lists open (§5.10).
        if self.panels.panel(key).is_some_and(|p| p.child.is_some()) {
            return;
        }
        let module = key.module.clone();
        let v = self.strip_view(&module);
        for r in &v.rows {
            let k = (module.clone(), r.entry.clone());
            let kind = r.phase.kind();
            // Said once when it changes; never on first sight, never per log line.
            if let Some(was) = self.host_view.seen.insert(k, kind) {
                if was != kind {
                    if let Some(h) = self.host.as_mut() {
                        h.phase_changed(&module, &r.entry);
                    }
                    if let Some(said) = r.phase.said(&r.label) {
                        self.say(said, Said::Main);
                    }
                }
            }
        }
        for act in host::strip_ui(ui, t, &module, &v) {
            self.host_act(ui.ctx(), &module, &v, act);
        }
    }

    fn host_act(&mut self, ctx: &egui::Context, module: &str, v: &StripView, act: StripAct) {
        let key = |entry: &str| (module.to_string(), entry.to_string());
        if !matches!(act, StripAct::CopyAddress(_) | StripAct::CopyLog(_)) {
            self.host_view.copied = None;
        }
        match act {
            StripAct::Click(c) => {
                if let Some(h) = self.host.as_mut() {
                    h.click(c);
                }
            }
            StripAct::ToggleLog(entry) => {
                let k = key(&entry);
                if !self.host_view.logs.remove(&k) {
                    self.host_view.logs.insert(k);
                }
            }
            StripAct::CopyAddress(entry) => {
                // The address of the row as drawn: only while it runs, rebuilt from its parts.
                if let Some(a) = running_address(v, &entry) {
                    ctx.copy_text(a.to_string());
                    self.host_view.copied = Some(key(&entry));
                }
            }
            StripAct::OpenAddress(entry) => {
                if let (Some(a), Some(h)) = (running_address(v, &entry), self.host.as_mut()) {
                    h.open_address(module, &entry, &a);
                }
            }
            StripAct::CopyLog(entry) => {
                let lines = v
                    .rows
                    .iter()
                    .find(|r| r.entry == entry)
                    .and_then(|r| r.log.clone())
                    .unwrap_or_default();
                ctx.copy_text(lines.join("\n"));
                self.host_view.copied = Some(key(&entry));
            }
        }
    }
}

/// The address of `entry`'s row while it runs: the parsed one the row holds, never text.
fn running_address(v: &StripView, entry: &str) -> Option<hideout_contract::module::LaunchAddress> {
    v.rows
        .iter()
        .find(|r| r.entry == entry && matches!(r.phase, Phase::Running { .. }))
        .and_then(|r| r.address.clone())
}
