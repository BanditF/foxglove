//! An engine is data: which program to start, with which fixed arguments and variables, and
//! the SHA-256 of every file it is made of. Adding another ACP engine (step 6) is a new
//! `engine.toml`, not new client code.
//!
//! The files are checked against their pins before every start: a missing program is
//! [`EngineProblem::NotInstalled`], any other difference is [`EngineProblem::Damaged`], and an
//! engine whose files were never recorded is [`EngineProblem::NotPinned`]. The engine is
//! proprietary and runs unmodified, so a file that is not the pinned one is never started.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

/// One engine, as read from its `engine.toml`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EngineSpec {
    /// Stable id, for the conversation index (`claude-agent`).
    pub id: String,
    /// What the user sees ("Claude Agent").
    pub name: String,
    /// What a conversation calls it in sentences ("Claude is working"), when shorter than
    /// [`EngineSpec::name`]. See [`EngineSpec::short`].
    #[serde(default)]
    pub short_name: Option<String>,
    /// The engine's own version.
    pub version: String,
    /// The program, relative to the install folder.
    pub program: String,
    /// Fixed arguments. Never a secret.
    #[serde(default)]
    pub args: Vec<String>,
    /// Fixed variables the engine needs (`CLAUDE_AGENT_ACP_PROTOCOL = "v1"`). Never a secret.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// The variable the API key goes in, if the engine takes one.
    #[serde(default)]
    pub key_var: Option<String>,
    /// The variable that names a route's base address (`ANTHROPIC_BASE_URL`).
    #[serde(default)]
    pub route_var: Option<String>,
    /// The variable that points the engine at its own config folder (`CLAUDE_CONFIG_DIR`).
    #[serde(default)]
    pub config_dir_var: Option<String>,
    /// The mode every session is switched to (`session/set_mode`) before its first prompt, and
    /// again after a resume or load. Claude Agent starts sessions in "auto"; "default" asks
    /// before it edits, deletes or runs anything (A0 safety finding).
    #[serde(default)]
    pub safe_mode: Option<String>,
    /// Memory cap of each engine's Job Object, in MiB (0 = none of its own; the module's job
    /// still caps it).
    #[serde(default)]
    pub memory_mib: u64,
    /// The upstream archive this install came from (recorded, never fetched by this crate).
    #[serde(default)]
    pub archive: Option<ArchivePin>,
    /// Every file of the install with its SHA-256.
    #[serde(default)]
    pub files: Vec<FilePin>,
    /// The `_meta` sent with every `session/new`, `session/load` and `session/resume`, as
    /// written (the `[session_meta]` table). For Claude Agent it carries the SDK options
    /// `settingSources = ["user"]` and `strictMcpConfig`: the engine's sessions load user
    /// settings only (S5 probe, 2026-12-07). The adapter's own `claude auth status` check still
    /// runs in the project folder with every settings source loaded, which no `_meta` reaches
    /// (`review\workbench\security-review-1752.md`, probe P2). Never a secret.
    #[serde(default)]
    pub session_meta: serde_json::Map<String, serde_json::Value>,
    /// The project notes the client reads itself, from the session's folder, first found wins
    /// (`["CLAUDE.md", "AGENTS.md"]`). Plain file names only; the text goes to the engine as
    /// appended system-prompt instructions (see [`crate::notes`]).
    #[serde(default)]
    pub notes_files: Vec<String>,
    /// What each route may offer, by route name ([`ROUTE_KEY`], [`ROUTE_LOCAL`]): the models
    /// a session may use there and whether the engine's cost figures are shown. Data, not
    /// code per vendor: a route the spec doesn't name offers every model and shows no cost.
    #[serde(default)]
    pub routes: BTreeMap<String, RouteSpec>,
}

/// The route of a start with the user's API key.
pub const ROUTE_KEY: &str = "key";
/// The route of a start with a local endpoint (`Auth::Route`): a server on this PC.
pub const ROUTE_LOCAL: &str = "local";

/// One route's rules (A0 MUST, 2026-12-07: a no-key local engine offered "Fable 5.2", a model
/// the route can't serve).
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RouteSpec {
    /// The engine's model choices (config option values of category `model`) this route may
    /// offer. Empty: every model the engine lists.
    #[serde(default)]
    pub models: Vec<String>,
    /// The model every session on this route is set to before its first prompt. Must be one
    /// of `models` when those are named.
    #[serde(default)]
    pub pin: Option<String>,
    /// Whether the engine's cost figures (`usage_update.cost`) mean anything on this route.
    /// A local model's are priced at Anthropic's rates (A0: $6.94 for a local run), so false.
    #[serde(default)]
    pub cost: bool,
    /// Which field of the engine's model choice names the model on this route: `"name"` (when
    /// not set) or `"description"`. Local: the engine calls the server's model "Default
    /// (recommended)" and puts its real name ("qwen/qwen4-35b-a3b[1m]", see `model_name_drop`)
    /// in the description.
    #[serde(default)]
    pub model_name: Option<String>,
    /// Endings dropped from a model's shown name, as written (not patterns). Claude Agent:
    /// `"[1m]"`, the SDK's context-window hint (the 1M-token lane; claude-agent-acp
    /// `src/context-window.ts` spells ids `claude-sonnet-5[1m]`), which it appends to the
    /// model in the description. Literal text, not a terminal code: A0's bytes hold no ESC.
    #[serde(default)]
    pub model_name_drop: Vec<String>,
}

/// The engine offers no model a route serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoModel;

impl RouteSpec {
    /// Whether this route may offer model `id`.
    pub fn allows(&self, id: &str) -> bool {
        self.models.is_empty() || self.models.iter().any(|m| m == id)
    }

    /// Whether this route restricts models at all (a list or a pin). A route with a rule
    /// fails closed: a session with no model choice to check gets no prompt.
    pub fn has_rule(&self) -> bool {
        !self.models.is_empty() || self.pin.is_some()
    }

    /// The model a session showing `available` (ids) with `current` must be switched to, if
    /// any: the pin, else the current one when allowed, else the first allowed one. `Err` when
    /// the engine offers nothing this route serves.
    pub fn target<'a>(
        &self,
        current: &str,
        available: impl IntoIterator<Item = &'a str> + Clone,
    ) -> Result<Option<String>, NoModel> {
        let offered = |id: &str| available.clone().into_iter().any(|a| a == id);
        if let Some(pin) = &self.pin {
            if !offered(pin) {
                return Err(NoModel);
            }
            return Ok((current != pin).then(|| pin.clone()));
        }
        if self.allows(current) && offered(current) {
            return Ok(None);
        }
        available
            .into_iter()
            .find(|a| self.allows(a))
            .map(|a| Some(a.to_string()))
            .ok_or(NoModel)
    }
}

/// The upstream release archive.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArchivePin {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// One file of an install.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FilePin {
    /// Relative to the install folder, `/` or `\` separated.
    pub path: String,
    /// 64 lowercase hex characters.
    pub sha256: String,
}

/// Why an engine can't start. Each maps to one refusal on the page (plan §5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineProblem {
    /// The spec itself is wrong (bad path, bad digest).
    Spec(String),
    /// No file list was recorded for this engine yet.
    NotPinned,
    /// The program is not there.
    NotInstalled,
    /// A file is missing or differs from its pin.
    Damaged { path: String },
    /// Windows refused to open a pinned file (access denied: security software, or the file's
    /// permissions), so it couldn't be checked.
    Denied { path: String },
}

impl fmt::Display for EngineProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineProblem::Spec(why) => write!(f, "engine spec: {why}"),
            EngineProblem::NotPinned => f.write_str("engine files are not pinned"),
            EngineProblem::NotInstalled => f.write_str("engine is not installed"),
            EngineProblem::Damaged { path } => {
                write!(f, "engine file differs from its pin: {path}")
            }
            EngineProblem::Denied { path } => {
                write!(f, "engine file can't be opened (access denied): {path}")
            }
        }
    }
}

impl std::error::Error for EngineProblem {}

/// True for 64 lowercase hex characters.
pub fn is_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `rel` as a path inside `root`: relative, no `..`, no root, no drive, no empty name.
pub fn inside(root: &Path, rel: &str) -> Result<PathBuf, EngineProblem> {
    let bad = || EngineProblem::Spec(format!("path {rel:?} must stay inside the install folder"));
    if rel.is_empty() || rel.contains(':') {
        return Err(bad());
    }
    let norm = rel.replace('\\', "/");
    let mut out = root.to_path_buf();
    for part in norm.split('/') {
        let c = Path::new(part).components().next();
        match c {
            Some(Component::Normal(_)) if Path::new(part).components().count() == 1 => {
                out.push(part)
            }
            _ => return Err(bad()),
        }
    }
    Ok(out)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl EngineSpec {
    /// The name a conversation uses in its sentences: `short_name`, else `name`.
    pub fn short(&self) -> &str {
        self.short_name.as_deref().unwrap_or(&self.name)
    }

    /// Reads and checks an `engine.toml`.
    pub fn parse(text: &str) -> Result<EngineSpec, EngineProblem> {
        let spec: EngineSpec =
            toml::from_str(text).map_err(|e| EngineProblem::Spec(e.message().to_string()))?;
        spec.check()?;
        Ok(spec)
    }

    /// The checks that need no files: ids, paths and digests well formed, no secret-shaped
    /// variable in the fixed list.
    pub fn check(&self) -> Result<(), EngineProblem> {
        let spec = |m: String| Err(EngineProblem::Spec(m));
        if self.id.is_empty()
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return spec(format!("id {:?}: a-z, 0-9 and -", self.id));
        }
        inside(Path::new("."), &self.program)?;
        // A program is started directly, never through cmd.exe (no .cmd or .bat).
        if !self.program.to_ascii_lowercase().ends_with(".exe") {
            return spec(format!("program {:?} must be an .exe", self.program));
        }
        // Every engine names the mode its sessions are put in before any prompt (A0: Claude
        // Agent starts sessions in "auto"). No safe mode, no start.
        if self.safe_mode.as_deref().is_none_or(str::is_empty) {
            return spec("safe_mode is required".into());
        }
        for f in &self.files {
            inside(Path::new("."), &f.path)?;
            if !is_sha256(&f.sha256) {
                return spec(format!(
                    "file {:?}: sha256 must be 64 lowercase hex",
                    f.path
                ));
            }
        }
        if let Some(a) = &self.archive {
            if !is_sha256(&a.sha256) || !a.url.starts_with("https://") {
                return spec("archive: https url and 64 lowercase hex sha256".into());
            }
        }
        for name in self.env.keys() {
            if crate::env::is_secret_name(name) || crate::env::is_reserved(name, self) {
                return spec(format!("env {name}: set by the client, not by the spec"));
            }
        }
        if let Some(name) = secret_key_in(&self.session_meta) {
            return spec(format!("session_meta {name}: no secrets in the spec"));
        }
        for name in &self.notes_files {
            if !crate::notes::is_plain_name(name) {
                return spec(format!(
                    "notes_files {name:?}: a plain file name in the session's folder"
                ));
            }
        }
        if self.memory_mib > 1 << 20 {
            return spec("memory_mib above 1 TiB".into());
        }
        for (name, r) in &self.routes {
            if ![ROUTE_KEY, ROUTE_LOCAL].contains(&name.as_str()) {
                return spec(format!(
                    "routes.{name}: \"{ROUTE_KEY}\" or \"{ROUTE_LOCAL}\""
                ));
            }
            if !matches!(r.model_name.as_deref(), None | Some("name" | "description")) {
                return spec(format!(
                    "routes.{name}: model_name is \"name\" or \"description\""
                ));
            }
            if r.model_name_drop.iter().any(|d| d.trim().is_empty()) {
                return spec(format!(
                    "routes.{name}: model_name_drop holds endings with something in them"
                ));
            }
            if let Some(pin) = &r.pin {
                if !r.allows(pin) {
                    return spec(format!(
                        "routes.{name}: pin {pin:?} is not one of its models"
                    ));
                }
            }
        }
        Ok(())
    }
}

/// The first secret-shaped key name anywhere in `meta`, if any.
fn secret_key_in(meta: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
    fn walk(v: &serde_json::Value) -> Option<String> {
        match v {
            serde_json::Value::Object(m) => secret_key_in(m),
            serde_json::Value::Array(a) => a.iter().find_map(walk),
            _ => None,
        }
    }
    meta.iter().find_map(|(k, v)| {
        if crate::env::is_secret_name(k) {
            Some(k.clone())
        } else {
            walk(v)
        }
    })
}

#[cfg(test)]
pub(crate) mod tests_support {
    /// A valid spec for tests, with no files.
    pub fn spec() -> super::EngineSpec {
        super::tests::spec(vec![])
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const D: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    pub(crate) fn spec(files: Vec<FilePin>) -> EngineSpec {
        EngineSpec {
            id: "fake".into(),
            name: "Fake".into(),
            version: "1".into(),
            program: "bin/agent.exe".into(),
            args: vec![],
            env: BTreeMap::new(),
            key_var: Some("ANTHROPIC_API_KEY".into()),
            route_var: None,
            config_dir_var: None,
            safe_mode: Some("default".into()),
            memory_mib: 0,
            archive: None,
            files,
            session_meta: serde_json::Map::new(),
            notes_files: vec![],
            routes: BTreeMap::new(),
            short_name: None,
        }
    }

    #[test]
    fn routes_are_data_and_a_pin_is_one_of_its_models() {
        let s = EngineSpec::parse(
            r#"id = "x"
name = "X"
version = "1"
program = "a.exe"
safe_mode = "default"
[routes.key]
cost = true
[routes.local]
models = ["default"]
pin = "default"
"#,
        )
        .unwrap();
        let (key, local) = (&s.routes[ROUTE_KEY], &s.routes[ROUTE_LOCAL]);
        assert!(key.cost && !local.cost);
        assert!(key.allows("fable") && !local.allows("fable"));
        let offered = ["default", "opus", "fable"];
        assert_eq!(local.target("opus", offered), Ok(Some("default".into())));
        assert_eq!(local.target("default", offered), Ok(None));
        assert_eq!(local.target("x", ["opus"]), Err(NoModel), "pin not offered");
        assert_eq!(key.target("fable", offered), Ok(None));
        let filter = RouteSpec {
            models: vec!["sonnet".into(), "opus".into()],
            ..RouteSpec::default()
        };
        assert_eq!(filter.target("fable", offered), Ok(Some("opus".into())));
        assert_eq!(filter.target("fable", ["fable"]), Err(NoModel));
        let mut bad = spec(vec![]);
        bad.routes.insert(
            ROUTE_LOCAL.into(),
            RouteSpec {
                models: vec!["default".into()],
                pin: Some("fable".into()),
                ..RouteSpec::default()
            },
        );
        assert!(bad.check().is_err());
        let mut bad = spec(vec![]);
        bad.routes.insert("cloud".into(), RouteSpec::default());
        assert!(bad.check().is_err());
        let mut bad = spec(vec![]);
        bad.routes.insert(
            ROUTE_LOCAL.into(),
            RouteSpec {
                model_name: Some("title".into()),
                ..RouteSpec::default()
            },
        );
        assert!(bad.check().is_err());
        assert!(local.has_rule() && !key.has_rule());
    }

    #[test]
    fn paths_stay_inside() {
        let r = Path::new("C:/x");
        assert!(inside(r, "a/b.exe").is_ok());
        assert!(inside(r, "a\\b.exe").is_ok());
        for bad in ["", "../a", "a/../b", "/a", "C:/a", "C:a", "a//b", "a/./b"] {
            assert!(inside(r, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn digests_are_lowercase_hex() {
        assert!(is_sha256(D));
        assert!(!is_sha256(&D.to_uppercase().replace('0', "A")));
        assert!(!is_sha256("00"));
    }

    #[test]
    fn spec_refuses_secret_and_reserved_variables() {
        let mut s = spec(vec![]);
        s.env.insert("ANTHROPIC_API_KEY".into(), "x".into());
        assert!(s.check().is_err());
        let mut s = spec(vec![]);
        s.env.insert("MY_TOKEN".into(), "x".into());
        assert!(s.check().is_err());
        let mut s = spec(vec![]);
        s.env
            .insert("CLAUDE_AGENT_ACP_PROTOCOL".into(), "v1".into());
        assert!(s.check().is_ok());
    }

    #[test]
    fn session_meta_holds_no_secret_and_notes_are_plain_names() {
        let ok = EngineSpec::parse(
            r#"id = "x"
name = "X"
version = "1"
program = "a.exe"
safe_mode = "default"
notes_files = ["CLAUDE.md", "AGENTS.md"]
[session_meta.claudeCode.options]
settingSources = ["user"]
"#,
        )
        .unwrap();
        assert_eq!(
            ok.session_meta["claudeCode"]["options"]["settingSources"],
            serde_json::json!(["user"])
        );
        let mut s = spec(vec![]);
        s.session_meta = serde_json::from_value(
            serde_json::json!({"claudeCode": {"options": {"env": {"ANTHROPIC_API_KEY": "x"}}}}),
        )
        .unwrap();
        assert!(s.check().is_err());
        for bad in [
            "",
            ".claude",
            ".claude/settings.json",
            "..\\CLAUDE.md",
            "a/CLAUDE.md",
            "C:CLAUDE.md",
        ] {
            let mut s = spec(vec![]);
            s.notes_files = vec![bad.into()];
            assert!(s.check().is_err(), "{bad}");
        }
    }

    #[test]
    fn spec_needs_an_exe_and_a_safe_mode() {
        let mut s = spec(vec![]);
        s.program = "bin/agent.cmd".into();
        assert!(s.check().is_err());
        let mut s = spec(vec![]);
        s.safe_mode = None;
        assert!(s.check().is_err());
        let mut s = spec(vec![]);
        s.safe_mode = Some(String::new());
        assert!(s.check().is_err());
    }
}
