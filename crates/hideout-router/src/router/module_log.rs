//! (v1.52) `module.log`: a module's one line for the hub's own log (`hideout.log`).
//!
//! What must hold: the line is named by the sending connection's module id (never a name it
//! gives), is one line cleaned the way every other outside text the hub logs is
//! ([`hideout_contract::module::clean_line`]: control, bidirectional, zero-width and other hidden
//! characters dropped, white space runs as one space), is at most [`MODULE_LOG_CHARS`]
//! characters, and a module gets at most [`MODULE_LOG_LINES`] lines in [`MODULE_LOG_WINDOW_S`]
//! seconds, all modules together at most [`MODULE_LOG_HUB_LINES`]; past either, one line says
//! more were dropped and the rest of the window is dropped silently. Nothing is forwarded,
//! answered or shown to the user. No timer: the window is read from the clock each message
//! brings.

use std::time::{Duration, Instant};

use hideout_contract::messages::{
    MODULE_LOG_CHARS, MODULE_LOG_HUB_LINES, MODULE_LOG_LINES, MODULE_LOG_WINDOW_S,
};
use serde_json::Value;

/// One count in the current window: a module's, or all modules' together.
#[derive(Debug, Default)]
pub(crate) struct Budget {
    since: Option<Instant>,
    lines: usize,
    told: bool,
}

/// What [`Budget::admit`] says of one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Admit {
    Keep,
    /// Over the window's lines: say once that more were dropped.
    FirstDropped,
    Drop,
}

impl Budget {
    /// Counts one line against `max` lines per window.
    pub(crate) fn admit(&mut self, now: Instant, max: usize) -> Admit {
        let window = Duration::from_secs(MODULE_LOG_WINDOW_S);
        if self
            .since
            .is_none_or(|s| now.saturating_duration_since(s) >= window)
        {
            *self = Budget {
                since: Some(now),
                lines: 0,
                told: false,
            };
        }
        if self.lines < max {
            self.lines += 1;
            Admit::Keep
        } else if !self.told {
            self.told = true;
            Admit::FirstDropped
        } else {
            Admit::Drop
        }
    }
}

/// `line` as the hub keeps it ([`hideout_contract::module::clean_line`] to
/// [`MODULE_LOG_CHARS`]). None for no `line` string or nothing left.
pub(crate) fn kept(params: &Value) -> Option<String> {
    let line = params.get("line")?.as_str()?;
    hideout_contract::module::clean_line(line, MODULE_LOG_CHARS)
}

impl super::Router {
    /// `module.log` from `module` (v1.52): one warning in the hub's log, within the module's
    /// budget and the hub-wide one.
    pub(super) fn module_log(&mut self, module: &str, params: &Value) {
        let Some(line) = kept(params) else {
            log::debug!("router: {module} sent an empty module.log; dropped");
            return;
        };
        let now = self.last_now;
        let own = self
            .module_logs
            .entry(module.to_string())
            .or_default()
            .admit(now, MODULE_LOG_LINES);
        if own != Admit::Keep {
            if own == Admit::FirstDropped {
                log::warn!(
                    "{module}: more than {MODULE_LOG_LINES} log lines in {MODULE_LOG_WINDOW_S} s; \
                     the rest are dropped until the window ends"
                );
            }
            return;
        }
        match self.module_logs_all.admit(now, MODULE_LOG_HUB_LINES) {
            Admit::Keep => log::warn!("{module}: {line}"),
            Admit::FirstDropped => log::warn!(
                "router: more than {MODULE_LOG_HUB_LINES} module log lines in \
                 {MODULE_LOG_WINDOW_S} s from all apps; the rest are dropped until the window ends"
            ),
            Admit::Drop => {}
        }
    }

    /// (tests) How many lines the hub-wide window has kept.
    #[cfg(test)]
    pub(crate) fn module_log_lines_kept(&self) -> usize {
        self.module_logs_all.lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_line_is_one_bounded_line_with_nothing_hidden() {
        assert_eq!(
            kept(&json!({"line": "a\nfake: line\r\u{2028}b\u{202E}c\u{200F}d\u{200B}e\u{E0041}f"}))
                .as_deref(),
            Some("a fake: line bcdef")
        );
        let long = kept(&json!({"line": "x".repeat(5000)})).unwrap();
        assert_eq!(long.chars().count(), MODULE_LOG_CHARS);
        assert!(long.ends_with('…'));
        assert_eq!(kept(&json!({"line": " \n "})), None);
        assert_eq!(kept(&json!({"line": 3})), None);
        assert_eq!(kept(&json!({})), None);
    }

    /// Through `receive`: a registered module's `module.log` is kept (counted, not dropped as a
    /// hub-owned name), named by its connection and never sent anywhere; a tool's and a not yet
    /// initialized connection's do nothing; the module's 21st line in a window is not kept, and a
    /// line after the window is.
    #[test]
    fn module_log_through_the_router() {
        use crate::{ConnId, ModuleEntry, Origin, Out, Router, Settings, ToolId};
        use hideout_contract::capability::Holder;
        use std::collections::BTreeMap;

        const M: &str = "hideout.workbench";
        let t0 = Instant::now();
        let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
        r.add_module(ModuleEntry {
            id: M.into(),
            name: M.into(),
            holder: Holder::FirstParty,
            granted: vec![],
            catalog_provide: Some(vec![]),
            channel_risk: BTreeMap::new(),
            activate_on_call: false,
            panels: None,
            settings_dir: String::new(),
            data_dir: String::new(),
            registered_version: None,
        });
        r.set_token(M, "tok");
        let m = r.connect(Origin::Pipe);
        let init = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
            "id":M,"version":"0.1.0","instance":"i","token":"tok","hub":"1.3","api":{}}});
        let out = r.receive(m, &init.to_string(), t0);
        assert!(
            out.iter()
                .any(|o| matches!(o, Out::Send(c, v) if *c == m && v.get("result").is_some())),
            "{out:?}"
        );
        let log = |line: &str| {
            json!({"jsonrpc":"2.0","method":"module.log","params":{"line": line}}).to_string()
        };
        let no_out = |out: &[Out], what: &str| {
            // Nothing forwarded, broadcast, answered or faulted.
            assert!(
                !out.iter().any(|o| matches!(o, Out::Send(..))),
                "{what}: {out:?}"
            );
        };
        no_out(&r.receive(m, &log("engine: one"), t0), "module");
        assert_eq!(r.module_log_lines_kept(), 1, "kept, not a hub-owned drop");
        assert_eq!(r.module_logs.get(M).map(|b| b.lines), Some(1));
        // The name comes from the connection: a line can't name another module.
        no_out(&r.receive(m, &log("other.module: forged"), t0), "forged");
        assert!(
            r.module_logs.keys().all(|k| k == M),
            "{:?}",
            r.module_logs.keys()
        );

        // A connection that never initialized, and an outside tool: nothing at all.
        let new = r.connect(Origin::Pipe);
        no_out(&r.receive(new, &log("x"), t0), "new");
        let tool: ConnId = r.connect(Origin::Pipe);
        r.set_peer_pid(tool, 4242);
        r.set_peer_identity(
            tool,
            Some(ToolId {
                image_path: r"C:\Tools\t.exe".into(),
                image_sha256: "aa".into(),
            }),
        );
        let hello = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
            "client":{"name":"t","version":"1"},"hub":"1.4","api":{},"permissions":[]}});
        r.receive(tool, &hello.to_string(), t0);
        no_out(&r.receive(tool, &log("x"), t0), "tool");
        assert_eq!(
            r.module_log_lines_kept(),
            2,
            "only the module's lines count"
        );

        // The module's budget: 20 kept in the window, then not; a new window keeps again.
        for i in 2..MODULE_LOG_LINES {
            r.receive(m, &log(&format!("line {i}")), t0);
        }
        assert_eq!(r.module_log_lines_kept(), MODULE_LOG_LINES);
        no_out(&r.receive(m, &log("21st"), t0), "21st");
        assert_eq!(
            r.module_log_lines_kept(),
            MODULE_LOG_LINES,
            "the 21st isn't kept"
        );
        let later = t0 + Duration::from_secs(MODULE_LOG_WINDOW_S);
        r.receive(m, &log("next window"), later);
        assert_eq!(r.module_log_lines_kept(), 1, "a new window");
    }

    #[test]
    fn a_count_keeps_its_lines_per_window_then_one_note() {
        let t0 = Instant::now();
        let mut b = Budget::default();
        for _ in 0..MODULE_LOG_LINES {
            assert_eq!(b.admit(t0, MODULE_LOG_LINES), Admit::Keep);
        }
        assert_eq!(b.admit(t0, MODULE_LOG_LINES), Admit::FirstDropped);
        assert_eq!(
            b.admit(t0 + Duration::from_secs(1), MODULE_LOG_LINES),
            Admit::Drop
        );
        let later = t0 + Duration::from_secs(MODULE_LOG_WINDOW_S);
        assert_eq!(
            b.admit(later, MODULE_LOG_LINES),
            Admit::Keep,
            "a new window"
        );
    }
}
