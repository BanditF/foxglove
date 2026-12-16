//! Context settings per engine (plan C1, `review\workbench\context-management-plan.md`): what the
//! engine does as a conversation grows long, and the engine variables that follow from them.
//! Plumbing only: no page, no words. A later step (C4) draws the settings.
//!
//! They live in the Workbench's own file, `<data>\workbench.toml`, one table per engine id:
//!
//! ```toml
//! [context.claude-agent]
//! auto_compact = false          # default true: the engine summarizes near the limit itself
//! compact_pct = 70              # 10 to 100: summarize at this share of the window
//! subagent_model = "claude-haiku-4-5"   # a model for helpers (not used on the local route)
//! max_subagents = 2             # helpers at once; on the local route the default is 1
//! ```
//!
//! What the engine gets ([`ContextSettings::vars`], added by [`ContextSettings::apply`]):
//!
//! | Variable | When |
//! |---|---|
//! | `DISABLE_AUTO_COMPACT=1` | only when `auto_compact` is off |
//! | `CLAUDE_AUTOCOMPACT_PCT_OVERRIDE` | when `compact_pct` is set |
//! | `CLAUDE_CODE_MAX_CONTEXT_TOKENS` | local route only: the context the server reports as loaded |
//! | `CLAUDE_CODE_SUBAGENT_MODEL` | local route: the loaded model; else `subagent_model`, when set |
//! | `CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS` | `max_subagents`; on the local route 1 when unset |
//!
//! With the user's own key no window variable is set: the engine knows the window of the Claude
//! model it runs.
//!
//! What must hold:
//! - A missing file, an unreadable or broken one, or a table for another engine means the
//!   defaults. A wrong field takes its own default and the rest of the record stays. One log
//!   line says so (naming the key, never a value), once per kind of problem, not at every
//!   start; none for a missing file. Nothing here ever stops an engine from starting.
//! - The file is read at most [`FILE_CAP`] bytes, and only if it is a regular file, not a link.
//! - The file is read when an engine starts, so a change takes effect on the next conversation.
//! - Only the names in [`hideout_acp::env::CONTEXT_ENV_NAMES`] are ever set, and never a key.

use std::path::Path;

use hideout_acp::{ChildEnv, EngineProblem};

use crate::route_local::Prepared;
use crate::settings::Damage;

/// The most helpers at once a setting may ask for.
pub const MAX_SUBAGENTS: u32 = 64;
/// Helpers at once on the local route when `max_subagents` is not set: one model, one GPU.
pub const LOCAL_SUBAGENTS: u32 = 1;

/// One engine's context settings. `Default` is the plan's section 1 defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextSettings {
    /// The engine summarizes by itself near the limit.
    pub auto_compact: bool,
    /// Summarize at this share (10 to 100) of the window; None is the engine's own point.
    pub compact_pct: Option<u8>,
    /// The model helpers use (not on the local route, where the loaded model is the only one).
    pub subagent_model: Option<String>,
    /// Helpers at once; None is the engine's own, and 1 on the local route.
    pub max_subagents: Option<u32>,
}

impl Default for ContextSettings {
    fn default() -> Self {
        ContextSettings {
            auto_compact: true,
            compact_pct: None,
            subagent_model: None,
            max_subagents: None,
        }
    }
}

/// The most of `workbench.toml` that is read. The file is a few lines; a bigger one is not ours.
pub const FILE_CAP: u64 = 64 * 1024;
/// The lowest summarize point a setting may ask for: below it the engine would summarize
/// constantly.
pub const MIN_COMPACT_PCT: u8 = 10;

/// A plain model name: one short line, no address.
fn plain(v: &str) -> bool {
    !v.trim().is_empty() && v.len() <= 200 && !v.contains("://") && !v.chars().any(char::is_control)
}

/// The last problem logged, so a damaged file is told once, not at every start. A read with no
/// problem clears it, so a file damaged again is told again.
static LAST_PROBLEM: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

fn tell(problem: Option<String>) {
    let mut last = LAST_PROBLEM.lock().unwrap_or_else(|e| e.into_inner());
    match problem {
        None => last.clear(),
        Some(p) if *last != p => {
            log::warn!("workbench: context settings: {p}; using the defaults for it");
            *last = p;
        }
        Some(_) => {}
    }
}

impl ContextSettings {
    /// Reads engine `engine`'s record from `file` (`<data>\workbench.toml`). Defaults for
    /// anything missing or damaged, with one log line (once per kind of problem, naming the
    /// key, never a value). Nothing here stops an engine from starting.
    pub fn load(file: Option<&Path>, engine: &str) -> ContextSettings {
        let Some(file) = file else {
            return ContextSettings::default();
        };
        match read_capped(file) {
            Ok(None) => ContextSettings::default(),
            Ok(Some(bytes)) => {
                let (s, problems) = parse(&bytes, engine);
                tell((!problems.is_empty()).then(|| problems.join(", ")));
                s
            }
            Err(why) => {
                tell(Some(why.to_string()));
                ContextSettings::default()
            }
        }
    }

    /// [`load`](Self::load) for the settings page (C4a): the same reading, and whether the file
    /// or a field of the record was damaged. It logs nothing: the page draws often, the engine's
    /// start tells the log.
    pub fn read(file: Option<&Path>, engine: &str) -> (ContextSettings, Damage) {
        let Some(file) = file else {
            return (ContextSettings::default(), Damage::None);
        };
        match read_capped(file) {
            Ok(None) => (ContextSettings::default(), Damage::None),
            Ok(Some(bytes)) => {
                let (s, problems) = parse(&bytes, engine);
                (s, damage_of(&problems))
            }
            Err(_) => (ContextSettings::default(), Damage::File),
        }
    }

    /// The engine variables for these settings. `local` is the route's preparation (the model
    /// and context the server reports as loaded), None for the user's own key.
    pub fn vars(&self, local: Option<&Prepared>) -> Vec<(String, String)> {
        let mut v = Vec::new();
        let mut put = |n: &str, val: String| v.push((n.to_string(), val));
        if !self.auto_compact {
            put("DISABLE_AUTO_COMPACT", "1".into());
        }
        if let Some(p) = self.compact_pct {
            put("CLAUDE_AUTOCOMPACT_PCT_OVERRIDE", p.to_string());
        }
        match local {
            Some(p) => {
                // The window the server reports as loaded (`Prepared::context`), not the one
                // the load asked for; only a server that says nothing falls back to the ask.
                if p.context_known {
                    put("CLAUDE_CODE_MAX_CONTEXT_TOKENS", p.context.to_string());
                }
                put("CLAUDE_CODE_SUBAGENT_MODEL", p.api_id.clone());
                let n = self.max_subagents.unwrap_or(LOCAL_SUBAGENTS);
                put("CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS", n.to_string());
            }
            None => {
                if let Some(m) = &self.subagent_model {
                    put("CLAUDE_CODE_SUBAGENT_MODEL", m.trim().to_string());
                }
                if let Some(n) = self.max_subagents {
                    put("CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS", n.to_string());
                }
            }
        }
        v
    }

    /// Adds [`ContextSettings::vars`] to the engine's block. The block is left as it was when
    /// the engine's block refuses them (the caller logs it and goes on).
    pub fn apply(&self, env: &mut ChildEnv, local: Option<&Prepared>) -> Result<(), EngineProblem> {
        env.add_context_env(&self.vars(local))
    }
}

/// The two problems that mean the whole file can't be read, as [`parse`] words them.
const FILE_PROBLEMS: [&str; 2] = ["the file isn't text", "the file doesn't read"];

/// What `problems` (from [`parse`]) say about the file.
fn damage_of(problems: &[String]) -> Damage {
    if problems.iter().any(|p| FILE_PROBLEMS.contains(&p.as_str())) {
        Damage::File
    } else if problems.is_empty() {
        Damage::None
    } else {
        Damage::Fields
    }
}

/// The file's bytes: None when there is no file. A link, anything but a regular file, or one
/// over [`FILE_CAP`] is refused, and the read never takes more than the cap.
pub(crate) fn read_capped(file: &Path) -> Result<Option<Vec<u8>>, Unreadable> {
    read_capped_to(file, FILE_CAP)
}

/// [`read_capped`] with the cap given (the graphics-card files have their own, from data).
pub(crate) fn read_capped_to(file: &Path, cap: u64) -> Result<Option<Vec<u8>>, Unreadable> {
    use std::io::Read;
    let meta = match std::fs::symlink_metadata(file) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Unreadable::io(&e)),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(Unreadable::damaged("the file isn't a plain file"));
    }
    if meta.len() > cap {
        return Err(Unreadable::damaged("the file is too big"));
    }
    let f = std::fs::File::open(file).map_err(|e| Unreadable::io(&e))?;
    // The opened file is checked too, so a swap after the look above changes nothing.
    match f.metadata() {
        Ok(m) if m.is_file() && m.len() <= cap => {}
        _ => return Err(Unreadable::damaged("the file isn't a plain file")),
    }
    let mut bytes = Vec::new();
    f.take(cap + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Unreadable::io(&e))?;
    if bytes.len() as u64 > cap {
        return Err(Unreadable::damaged("the file is too big"));
    }
    Ok(Some(bytes))
}

/// Why the settings file wasn't read. Definite damage (not a plain file, over the cap) and a read
/// that failed (a lock, a permission) are told apart: only the first may be set aside by a save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unreadable {
    msg: String,
    /// Set when the OS refused the read: the file may be fine.
    pub io: Option<IoFault>,
}

/// An I/O error's kind and OS code (no text of the file).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct IoFault {
    pub kind: std::io::ErrorKind,
    pub os: Option<i32>,
}

impl IoFault {
    pub fn of(e: &std::io::Error) -> IoFault {
        IoFault {
            kind: e.kind(),
            os: e.raw_os_error(),
        }
    }

    /// Read-only, no permission, or open in another program (Windows 32 and 33).
    pub fn locked(self) -> bool {
        self.kind == std::io::ErrorKind::PermissionDenied || matches!(self.os, Some(32 | 33))
    }
}

impl Unreadable {
    fn damaged(msg: &str) -> Unreadable {
        Unreadable {
            msg: msg.into(),
            io: None,
        }
    }

    fn io(e: &std::io::Error) -> Unreadable {
        Unreadable {
            msg: format!("couldn't read the file ({})", e.kind()),
            io: Some(IoFault::of(e)),
        }
    }
}

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

/// Engine `engine`'s record in the file's bytes, and the problems met (key names, no values).
/// No `[context.<engine>]` table is the defaults, silently. A wrong field takes its own default
/// and the rest of the record stays: a valid `auto_compact = false` survives a bad `compact_pct`.
fn parse(bytes: &[u8], engine: &str) -> (ContextSettings, Vec<String>) {
    let s = ContextSettings::default();
    let Ok(text) = std::str::from_utf8(bytes) else {
        return (s, vec!["the file isn't text".into()]);
    };
    let Ok(table) = toml::from_str::<toml::Table>(text) else {
        return (s, vec!["the file doesn't read".into()]);
    };
    let Some(context) = table.get("context") else {
        return (s, vec![]);
    };
    let Some(context) = context.as_table() else {
        return (s, vec!["context isn't a table".into()]);
    };
    let Some(record) = context.get(engine) else {
        return (s, vec![]);
    };
    let Some(record) = record.as_table() else {
        return (s, vec!["the engine's record isn't a table".into()]);
    };
    let (s, bad) = read_record(record);
    (s, bad.iter().map(|k| format!("{k} is wrong")).collect())
}

/// The names of the record's fields that are wrong (they take their defaults).
pub(crate) fn bad_fields(record: &toml::Table) -> Vec<&'static str> {
    read_record(record).1
}

/// A record's fields, and the names of the wrong ones.
fn read_record(record: &toml::Table) -> (ContextSettings, Vec<&'static str>) {
    let mut s = ContextSettings::default();
    let mut problems = Vec::new();
    let mut bad = |k: &'static str| problems.push(k);
    if let Some(v) = record.get("auto_compact") {
        match v.as_bool() {
            Some(b) => s.auto_compact = b,
            None => bad("auto_compact"),
        }
    }
    if let Some(v) = record.get("compact_pct") {
        match v
            .as_integer()
            .and_then(|n| u8::try_from(n).ok())
            .filter(|n| (MIN_COMPACT_PCT..=100).contains(n))
        {
            Some(n) => s.compact_pct = Some(n),
            None => bad("compact_pct"),
        }
    }
    if let Some(v) = record.get("subagent_model") {
        match v.as_str().filter(|m| plain(m)) {
            Some(m) => s.subagent_model = Some(m.trim().to_string()),
            None => bad("subagent_model"),
        }
    }
    if let Some(v) = record.get("max_subagents") {
        match v
            .as_integer()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| (1..=MAX_SUBAGENTS).contains(n))
        {
            Some(n) => s.max_subagents = Some(n),
            None => bad("max_subagents"),
        }
    }
    (s, problems)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hideout_acp::Auth;

    const CFG: &str = r"C:\hideout\engine\claude";

    fn local(context: u64) -> Prepared {
        Prepared {
            model: "qwen/qwen4-35b-a3b".into(),
            api_id: "hideout-wb-1".into(),
            context,
            context_known: true,
            load: context,
            everyday: context,
            long: None,
            own: true,
            note: None,
            short: None,
            address: "http://127.0.0.1:1234".into(),
        }
    }

    fn get(v: &[(String, String)], n: &str) -> Option<String> {
        v.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone())
    }

    #[test]
    fn the_defaults_are_the_plans() {
        let s = ContextSettings::default();
        assert!(s.auto_compact);
        assert_eq!(
            (s.compact_pct, s.subagent_model.clone(), s.max_subagents),
            (None, None, None)
        );
        // With the user's own key: nothing at all.
        assert!(s.vars(None).is_empty());
        // Local: the loaded window, the loaded model, one helper at a time; no compaction var.
        let v = s.vars(Some(&local(262_144)));
        assert_eq!(
            get(&v, "CLAUDE_CODE_MAX_CONTEXT_TOKENS").as_deref(),
            Some("262144")
        );
        assert_eq!(
            get(&v, "CLAUDE_CODE_SUBAGENT_MODEL").as_deref(),
            Some("hideout-wb-1")
        );
        assert_eq!(
            get(&v, "CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS").as_deref(),
            Some("1")
        );
        assert!(get(&v, "DISABLE_AUTO_COMPACT").is_none());
        assert!(get(&v, "CLAUDE_AUTOCOMPACT_PCT_OVERRIDE").is_none());
    }

    #[test]
    fn each_setting_reaches_its_variable() {
        let s = ContextSettings {
            auto_compact: false,
            compact_pct: Some(70),
            subagent_model: Some("claude-haiku-4-5".into()),
            max_subagents: Some(3),
        };
        let api = s.vars(None);
        assert_eq!(get(&api, "DISABLE_AUTO_COMPACT").as_deref(), Some("1"));
        assert_eq!(
            get(&api, "CLAUDE_AUTOCOMPACT_PCT_OVERRIDE").as_deref(),
            Some("70")
        );
        assert_eq!(
            get(&api, "CLAUDE_CODE_SUBAGENT_MODEL").as_deref(),
            Some("claude-haiku-4-5")
        );
        assert_eq!(
            get(&api, "CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS").as_deref(),
            Some("3")
        );
        assert!(
            get(&api, "CLAUDE_CODE_MAX_CONTEXT_TOKENS").is_none(),
            "no window on the key route"
        );
        // Local: the model is the loaded one whatever subagent_model says.
        let loc = s.vars(Some(&local(131_072)));
        assert_eq!(
            get(&loc, "CLAUDE_CODE_SUBAGENT_MODEL").as_deref(),
            Some("hideout-wb-1")
        );
        assert_eq!(
            get(&loc, "CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS").as_deref(),
            Some("3")
        );
        assert_eq!(
            get(&loc, "CLAUDE_CODE_MAX_CONTEXT_TOKENS").as_deref(),
            Some("131072")
        );
    }

    #[test]
    fn apply_adds_them_to_the_block_and_the_key_route_has_no_window() {
        let spec = hideout_acp::claude_agent();
        let parent = |_: &str| None;
        let s = ContextSettings::default();
        let p = local(98_304);
        let mut e = ChildEnv::build(&spec, Some(CFG.into()), p.auth(), parent).unwrap();
        s.apply(&mut e, Some(&p)).unwrap();
        assert_eq!(
            e.get("CLAUDE_CODE_MAX_CONTEXT_TOKENS")
                .and_then(|v| v.to_str()),
            Some("98304")
        );
        let mut e = ChildEnv::build(&spec, Some(CFG.into()), Auth::None, parent).unwrap();
        s.apply(&mut e, None).unwrap();
        assert!(e.get("CLAUDE_CODE_MAX_CONTEXT_TOKENS").is_none());
        assert!(e.get("DISABLE_AUTO_COMPACT").is_none());
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let exe = std::env::current_exe().unwrap();
        let dir = exe
            .parent()
            .unwrap()
            .join(format!("wb-context-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_record_reads_and_everything_else_is_the_defaults() {
        let dir = scratch("read");
        let f = dir.join(crate::settings::FILE);
        let d = ContextSettings::default();
        assert_eq!(
            ContextSettings::load(Some(&f), "claude-agent"),
            d,
            "no file"
        );
        assert_eq!(ContextSettings::load(None, "claude-agent"), d, "no folder");
        std::fs::write(
            &f,
            "engine_install = 'C:\\x'\n[context.claude-agent]\nauto_compact = false\ncompact_pct = 60\nmax_subagents = 2\n",
        )
        .unwrap();
        let s = ContextSettings::load(Some(&f), "claude-agent");
        assert_eq!(
            s,
            ContextSettings {
                auto_compact: false,
                compact_pct: Some(60),
                subagent_model: None,
                max_subagents: Some(2)
            }
        );
        assert_eq!(
            ContextSettings::load(Some(&f), "other"),
            d,
            "another engine's table"
        );
        // A record with only some keys keeps the defaults for the rest.
        std::fs::write(&f, "[context.claude-agent]\ncompact_pct = 80\n").unwrap();
        let s = ContextSettings::load(Some(&f), "claude-agent");
        assert!(s.auto_compact);
        assert_eq!(s.compact_pct, Some(80));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wrong_field_takes_its_own_default_and_the_rest_stays() {
        let (s, problems) = parse(
            b"[context.claude-agent]\nauto_compact = false\ncompact_pct = 900\nmax_subagents = 2\n",
            "claude-agent",
        );
        assert!(!s.auto_compact, "the valid choice survives");
        assert_eq!(s.compact_pct, None);
        assert_eq!(s.max_subagents, Some(2));
        assert_eq!(
            problems,
            ["compact_pct is wrong"],
            "the key, never the value"
        );
        for text in [
            "compact_pct = 9",
            "compact_pct = 0",
            "compact_pct = -5",
            "compact_pct = \"60\"",
            "max_subagents = 0",
            "max_subagents = 65",
            "max_subagents = -1",
            "max_subagents = 1.5",
            "subagent_model = \"http://evil.invalid\"",
            "subagent_model = \"\"",
            "subagent_model = 7",
            "auto_compact = \"yes\"",
        ] {
            let file = format!("[context.claude-agent]\n{text}\n");
            let (s, problems) = parse(file.as_bytes(), "claude-agent");
            assert_eq!(s, ContextSettings::default(), "{text}");
            assert_eq!(problems.len(), 1, "{text}");
        }
        let (s, problems) = parse(
            b"[context.claude-agent]\ncompact_pct = 10\n",
            "claude-agent",
        );
        assert_eq!(
            (s.compact_pct, problems.len()),
            (Some(10), 0),
            "10 is the floor"
        );
    }

    #[test]
    fn a_damaged_file_is_the_defaults_with_a_reason() {
        let d = ContextSettings::default();
        let cases: [(&[u8], &str); 5] = [
            (b"[context.claude-agent", "the file doesn't read"),
            (b"\xff\xfe\x00 not text", "the file isn't text"),
            (b"context = 5\n", "context isn't a table"),
            (
                b"[context]\nclaude-agent = 3\n",
                "the engine's record isn't a table",
            ),
            (b"context = []\n", "context isn't a table"),
        ];
        for (text, why) in cases {
            let (s, problems) = parse(text, "claude-agent");
            assert_eq!(s, d);
            assert_eq!(problems, [why], "{}", String::from_utf8_lossy(text));
        }
        // Another engine's table, or none: the defaults and nothing to tell.
        let other = parse(b"[context.other]\nauto_compact = false\n", "claude-agent");
        assert_eq!(other, (d.clone(), vec![]));
        assert_eq!(parse(b"", "claude-agent"), (d, vec![]));
    }

    #[test]
    fn the_file_is_read_small_plain_and_never_through_a_link() {
        let dir = scratch("cap");
        let f = dir.join(crate::settings::FILE);
        let d = ContextSettings::default();
        // A folder where the file should be.
        std::fs::create_dir_all(&f).unwrap();
        assert_eq!(ContextSettings::load(Some(&f), "claude-agent"), d);
        assert!(read_capped(&f).is_err());
        std::fs::remove_dir_all(&f).unwrap();
        // Exactly at the cap reads; one byte over is refused, and the setting inside is not used.
        let head = b"[context.claude-agent]\nauto_compact = false\n";
        let mut at_cap = head.to_vec();
        at_cap.resize(FILE_CAP as usize, b'\n');
        std::fs::write(&f, &at_cap).unwrap();
        assert!(!ContextSettings::load(Some(&f), "claude-agent").auto_compact);
        at_cap.push(b'\n');
        std::fs::write(&f, &at_cap).unwrap();
        assert!(read_capped(&f).is_err());
        assert_eq!(ContextSettings::load(Some(&f), "claude-agent"), d);
        let mut big = head.to_vec();
        big.resize(2 << 20, b'#');
        std::fs::write(&f, &big).unwrap();
        assert_eq!(ContextSettings::load(Some(&f), "claude-agent"), d);
        // A link to a good file is refused (where this account may make one).
        std::fs::remove_file(&f).unwrap();
        let real = dir.join("real.toml");
        std::fs::write(&real, head).unwrap();
        if std::os::windows::fs::symlink_file(&real, &f).is_ok() {
            assert!(read_capped(&f).is_err());
            assert_eq!(ContextSettings::load(Some(&f), "claude-agent"), d);
        }
        assert!(read_capped(&real).unwrap().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
