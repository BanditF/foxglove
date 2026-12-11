//! The engine's environment block, built from nothing: a fixed list of Windows variables taken
//! from this process, the spec's fixed variables, the engine's own config folder, and either the
//! API key or a route (base address and dummy key). Nothing else of the parent passes, so a
//! parent `ANTHROPIC_*` or `CLAUDE_*` (or any other secret) never reaches the engine.
//!
//! The key lives only in a [`Secret`], which is zeroed when dropped, and in the child's
//! environment. It is never an argument. `Debug` prints variable names only.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};

use crate::engine::{EngineProblem, EngineSpec};

/// Windows variables the engine and the commands it runs need. Everything else is dropped.
pub const WINDOWS_VARS: &[&str] = &[
    "ALLUSERSPROFILE",
    "APPDATA",
    "COMMONPROGRAMFILES",
    "COMMONPROGRAMFILES(X86)",
    "COMMONPROGRAMW6432",
    "COMPUTERNAME",
    "COMSPEC",
    "HOMEDRIVE",
    "HOMEPATH",
    "LOCALAPPDATA",
    "NUMBER_OF_PROCESSORS",
    "OS",
    "PATH",
    "PATHEXT",
    "PROCESSOR_ARCHITECTURE",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMW6432",
    "PUBLIC",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "TEMP",
    "TMP",
    "USERDOMAIN",
    "USERNAME",
    "USERPROFILE",
    "WINDIR",
];

/// A name that looks like it carries a secret: never taken from the parent, never set by a spec.
pub fn is_secret_name(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    n.starts_with("ANTHROPIC_")
        || n.starts_with("CLAUDE_CODE_OAUTH")
        || ["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL"]
            .iter()
            .any(|w| n.contains(w))
}

/// The only names a route's own variables may set ([`ChildEnv::add_route_env`], plan A3 S2):
/// the model the engine asks for under each of its names, the context it may fill, and the
/// engine's options a model server on this PC needs (A0's set). Exact names, compared ignoring
/// case. Never a key, token, base address or config folder: the route's address
/// ([`Auth::Route`]) stays the only base address and the dummy key the only key.
pub const ROUTE_ENV_NAMES: &[&str] = &[
    "ANTHROPIC_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL",
    "ANTHROPIC_DEFAULT_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    "CLAUDE_CODE_SUBAGENT_MODEL",
    "CLAUDE_CODE_MAX_CONTEXT_TOKENS",
    "CLAUDE_CODE_DISABLE_THINKING",
    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
    "CLAUDE_CODE_DISABLE_EXPERIMENTAL_BETAS",
    "CLAUDE_CODE_ATTRIBUTION_HEADER",
    "API_TIMEOUT_MS",
];

/// The only names the Workbench's context settings may set ([`ChildEnv::add_context_env`], plan
/// C1): when the engine summarizes a long conversation, how many helpers run at once, and (on
/// the local route only) the window the loaded model really has. Exact names, compared ignoring
/// case. Never a key, token, base address or config folder.
pub const CONTEXT_ENV_NAMES: &[&str] = &[
    "DISABLE_AUTO_COMPACT",
    "CLAUDE_AUTOCOMPACT_PCT_OVERRIDE",
    "CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS",
    "CLAUDE_CODE_SUBAGENT_MODEL",
    "CLAUDE_CODE_MAX_CONTEXT_TOKENS",
];

/// The allowlisted spelling of `name`, if the context settings may set it.
pub fn context_env_name(name: &str) -> Option<&'static str> {
    CONTEXT_ENV_NAMES
        .iter()
        .find(|n| n.eq_ignore_ascii_case(name))
        .copied()
}

/// The allowlisted spelling of `name`, if a route may set it.
pub fn route_env_name(name: &str) -> Option<&'static str> {
    ROUTE_ENV_NAMES
        .iter()
        .find(|n| n.eq_ignore_ascii_case(name))
        .copied()
}

/// The engine's own option that keeps the key out of the commands, hooks and tool servers it
/// runs for the model (W3-4b): set to [`SCRUB_ON`] on the key route's start, and nowhere else.
/// Without it a command such as `echo %ANTHROPIC_API_KEY%` written by a hostile project file
/// would print the key into the conversation.
pub const SUBPROCESS_SCRUB: &str = "CLAUDE_CODE_SUBPROCESS_ENV_SCRUB";
/// The value that turns it on.
pub const SCRUB_ON: &str = "1";

/// A name the client sets itself (key, route, config folder): a spec may not fix it.
pub fn is_reserved(name: &str, spec: &EngineSpec) -> bool {
    [&spec.key_var, &spec.route_var, &spec.config_dir_var]
        .into_iter()
        .flatten()
        .any(|v| v.eq_ignore_ascii_case(name))
}

/// Bytes that are zeroed when dropped. `Debug` never prints them.
pub struct Secret(Vec<u8>);

impl Secret {
    /// Takes the text; the caller's copy is its own to zero.
    pub fn new(text: String) -> Secret {
        Secret(text.into_bytes())
    }

    pub fn expose(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or("")
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The same text without white space around it. The old buffer is zeroed when it drops.
    pub fn trimmed(self) -> Secret {
        let t = self.expose().trim();
        if t.len() == self.0.len() {
            return self;
        }
        Secret(t.as_bytes().to_vec())
    }
}

/// Why a pasted text is not an API key (W3-4a). Never carries the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyProblem {
    /// Nothing, or only spaces.
    Empty,
    /// A Claude sign-in code (`sk-ant-oat...`): never an API key, never stored.
    SignInCode,
    /// Anything else that is not `sk-ant-api...`, 20 to 2048 bytes of letters, digits, `-`, `_`.
    Shape,
}

impl fmt::Display for KeyProblem {
    /// Fixed words: the text that was checked is never in them.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            KeyProblem::Empty => "no key was given",
            KeyProblem::SignInCode => "a sign-in code is not an API key",
            KeyProblem::Shape => "not the shape of an API key",
        })
    }
}

/// The prefix every accepted key starts with.
pub const KEY_PREFIX: &str = "sk-ant-api";
/// The prefix of a Claude sign-in code, which is refused with its own words.
pub const SIGN_IN_PREFIX: &str = "sk-ant-oat";

/// Whether `text` (white space around it is ignored) has the shape of an Anthropic API key:
/// starts `sk-ant-api`, 20 to 2048 bytes of letters, digits, `-` and `_`. A sign-in code
/// (`sk-ant-oat...`) is told apart, because it must never be stored. The error never holds
/// the text. A future key format is one change here.
pub fn check_api_key(text: &str) -> Result<(), KeyProblem> {
    let t = text.trim();
    if t.is_empty() {
        return Err(KeyProblem::Empty);
    }
    if t.starts_with(SIGN_IN_PREFIX) {
        return Err(KeyProblem::SignInCode);
    }
    let ok = t.starts_with(KEY_PREFIX)
        && (20..=2048).contains(&t.len())
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(KeyProblem::Shape)
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        for b in self.0.iter_mut() {
            // SAFETY: a valid, aligned pointer into our own buffer; volatile so the store stays.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// How the engine reaches a model.
pub enum Auth {
    /// The user's key, read from the vault just before the start.
    ApiKey(Secret),
    /// A route (a local endpoint for tests and lab runs): a base address, and the fixed
    /// [`ROUTE_DUMMY_KEY`] as the key. With a route the vault is never read and no caller can
    /// hand a key in, so the real key can't reach a non-Anthropic address.
    Route { base_url: String },
    /// Neither (the fake agent in tests, or a start that is refused later with "needs a key").
    None,
}

impl Auth {
    /// The route this start is on, by the names [`crate::EngineSpec::routes`] uses: the user's
    /// key, a local endpoint, or neither.
    pub fn route_name(&self) -> Option<&'static str> {
        match self {
            Auth::ApiKey(_) => Some(crate::engine::ROUTE_KEY),
            Auth::Route { .. } => Some(crate::engine::ROUTE_LOCAL),
            Auth::None => None,
        }
    }
}

/// The key a route's engine gets: never a real one.
pub const ROUTE_DUMMY_KEY: &str = "hideout-local-route";

impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Auth::ApiKey(_) => f.write_str("ApiKey(..)"),
            Auth::Route { base_url } => write!(f, "Route({base_url})"),
            Auth::None => f.write_str("None"),
        }
    }
}

/// The finished block. Holds the key until it is handed to the child.
pub struct ChildEnv {
    vars: Vec<(String, OsString)>,
    secret: Option<(String, Secret)>,
    route: Option<&'static str>,
}

impl fmt::Debug for ChildEnv {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut names: Vec<&str> = self.vars.iter().map(|(n, _)| n.as_str()).collect();
        if let Some((n, _)) = &self.secret {
            names.push(n);
        }
        f.debug_struct("ChildEnv").field("names", &names).finish()
    }
}

impl ChildEnv {
    /// Builds the block. `parent` looks a variable up in this process (`std::env::var_os` in
    /// [`ChildEnv::from_process`]; a map in tests).
    ///
    /// The engine's own config folder is mandatory when the spec names its variable: without it
    /// the engine would fall back to the user's own `%USERPROFILE%\.claude` (sessions, memory,
    /// settings, hooks). A relative folder, or one at or under the user's own Claude folders,
    /// is refused too.
    pub fn build(
        spec: &EngineSpec,
        config_dir: Option<PathBuf>,
        auth: Auth,
        parent: impl Fn(&str) -> Option<OsString>,
    ) -> Result<ChildEnv, EngineProblem> {
        let mut vars: Vec<(String, OsString)> = Vec::new();
        for name in WINDOWS_VARS {
            if let Some(v) = parent(name) {
                vars.push((name.to_string(), v));
            }
        }
        for (k, v) in &spec.env {
            if !is_secret_name(k)
                && !is_reserved(k, spec)
                && !k.eq_ignore_ascii_case(SUBPROCESS_SCRUB)
            {
                vars.retain(|(n, _)| !n.eq_ignore_ascii_case(k));
                vars.push((k.clone(), v.into()));
            }
        }
        if let Some(var) = &spec.config_dir_var {
            let dir = config_dir.ok_or_else(|| {
                EngineProblem::Spec("the engine's own config folder is required".into())
            })?;
            check_config_dir(&dir, &parent)?;
            vars.push((var.clone(), dir.into_os_string()));
        }
        let mut secret = None;
        let route = auth.route_name();
        match auth {
            Auth::ApiKey(key) => {
                // (W3-4b) A value that is not an API key, or has anything around it, is never
                // handed to a child. The message names no value.
                if check_api_key(key.expose()).is_err() || key.expose().trim() != key.expose() {
                    return Err(EngineProblem::Spec(
                        "the API key does not have the shape of an API key".into(),
                    ));
                }
                if let Some(var) = &spec.key_var {
                    secret = Some((var.clone(), key));
                    // The engine's commands never see the key (see [`SUBPROCESS_SCRUB`]).
                    vars.retain(|(n, _)| !n.eq_ignore_ascii_case(SUBPROCESS_SCRUB));
                    vars.push((SUBPROCESS_SCRUB.to_string(), SCRUB_ON.into()));
                } else {
                    // A key start never runs with no place for the key, or with no scrub.
                    return Err(EngineProblem::Spec(
                        "the engine has no variable for an API key".into(),
                    ));
                }
            }
            Auth::Route { base_url } => {
                if let Some(var) = &spec.route_var {
                    vars.push((var.clone(), base_url.into()));
                }
                if let Some(var) = &spec.key_var {
                    secret = Some((var.clone(), Secret::new(ROUTE_DUMMY_KEY.into())));
                }
            }
            Auth::None => {}
        }
        Ok(ChildEnv {
            vars,
            secret,
            route,
        })
    }

    /// [`ChildEnv::build`] with this process's variables.
    pub fn from_process(
        spec: &EngineSpec,
        config_dir: Option<PathBuf>,
        auth: Auth,
    ) -> Result<ChildEnv, EngineProblem> {
        ChildEnv::build(spec, config_dir, auth, |n| std::env::var_os(n))
    }

    /// The route the block was built for ([`Auth::route_name`]).
    pub fn route(&self) -> Option<&'static str> {
        self.route
    }

    /// Adds a local route's own variables (the model's name, its context, the options a model
    /// server on this PC needs), each replacing one of the same name.
    ///
    /// What must hold:
    /// - Only a block built for the local route ([`Auth::Route`]) takes any; on another route
    ///   nothing is added.
    /// - Every name is one of [`ROUTE_ENV_NAMES`], exactly: a key, token, base address or
    ///   config folder name is refused, so the route's address stays the only base address.
    /// - A value is one plain line with no NUL and no `://`: a variable can't carry a second
    ///   address.
    /// - On any refusal nothing is added.
    pub fn add_route_env(&mut self, vars: &[(String, String)]) -> Result<(), EngineProblem> {
        if self.route != Some(crate::engine::ROUTE_LOCAL) {
            return Err(EngineProblem::Spec(
                "route variables are for the local route only".into(),
            ));
        }
        let mut checked = Vec::with_capacity(vars.len());
        for (name, value) in vars {
            let Some(name) = route_env_name(name) else {
                return Err(EngineProblem::Spec(format!(
                    "a route may not set {}",
                    crate::visible::cut(&crate::visible::one_line(name), 64)
                )));
            };
            if value.contains("://") || value.chars().any(|c| c.is_control()) {
                return Err(EngineProblem::Spec(format!(
                    "{name} must be one plain value, not an address"
                )));
            }
            checked.push((name, value));
        }
        for (name, value) in checked {
            self.vars.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
            self.vars.push((name.to_string(), value.into()));
        }
        Ok(())
    }

    /// Adds the Workbench's context variables (plan C1), each replacing one of the same name.
    ///
    /// What must hold:
    /// - Every name is one of [`CONTEXT_ENV_NAMES`], exactly; a key, token, base address or
    ///   config folder name is refused.
    /// - `CLAUDE_CODE_MAX_CONTEXT_TOKENS` is for the local route only: with the user's own
    ///   key the engine uses the window of the Claude model it runs, and none is set here.
    /// - A value is one plain line of at most 256 bytes with no NUL and no `://`; the three
    ///   numeric names take digits only.
    /// - On any refusal nothing is added.
    pub fn add_context_env(&mut self, vars: &[(String, String)]) -> Result<(), EngineProblem> {
        let local = self.route == Some(crate::engine::ROUTE_LOCAL);
        let mut checked = Vec::with_capacity(vars.len());
        for (name, value) in vars {
            let Some(name) = context_env_name(name) else {
                return Err(EngineProblem::Spec(format!(
                    "the context settings may not set {}",
                    crate::visible::cut(&crate::visible::one_line(name), 64)
                )));
            };
            if name == "CLAUDE_CODE_MAX_CONTEXT_TOKENS" && !local {
                return Err(EngineProblem::Spec(format!(
                    "{name} is for the local route only"
                )));
            }
            let numeric = [
                "CLAUDE_AUTOCOMPACT_PCT_OVERRIDE",
                "CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS",
                "CLAUDE_CODE_MAX_CONTEXT_TOKENS",
            ]
            .contains(&name);
            if value.len() > 256
                || (numeric && (value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit())))
                || value.contains("://")
                || value.chars().any(|c| c.is_control())
            {
                return Err(EngineProblem::Spec(format!(
                    "{name} must be one short plain value (digits for a number), not an address"
                )));
            }
            checked.push((name, value));
        }
        for (name, value) in checked {
            self.vars.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
            self.vars.push((name.to_string(), value.into()));
        }
        Ok(())
    }

    /// The names that will be set, for logs and tests. Never the values.
    pub fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.vars.iter().map(|(n, _)| n.clone()).collect();
        if let Some((n, _)) = &self.secret {
            v.push(n.clone());
        }
        v
    }

    /// A non-secret value, for tests.
    pub fn get(&self, name: &str) -> Option<&OsStr> {
        self.vars
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_os_str())
    }

    /// Every variable of the block, the key last. Only [`ChildEnv::apply`] and tests read it.
    pub(crate) fn pairs(&self) -> impl Iterator<Item = (&str, &OsStr)> {
        self.vars
            .iter()
            .map(|(n, v)| (n.as_str(), v.as_os_str()))
            .chain(
                self.secret
                    .iter()
                    .map(|(n, s)| (n.as_str(), OsStr::new(s.expose()))),
            )
    }

    /// Clears `cmd`'s inherited environment and sets this block. The key is copied into the
    /// command's own block and from there into the child's: those copies are std's and are not
    /// zeroed; this value zeroes its own on drop.
    pub fn apply(&self, cmd: &mut std::process::Command) {
        cmd.env_clear();
        for (n, v) in self.pairs() {
            cmd.env(n, v);
        }
    }
}

/// Refuses a config folder that is relative, not a plain drive path, or overlapping one of the
/// user's own Claude folders (`%USERPROFILE%\.claude`, `%APPDATA%\Claude`, and the folder the
/// user's own `CLAUDE_CONFIG_DIR` names, read as a path only), however it is spelled.
///
/// What must hold:
/// - The folder as given is a plain drive path: absolute, no `.` or `..`, no `\\?\`, `\\.\`
///   or network form (`\\localhost\C$\...`).
/// - The folder as it really is (links and junctions anywhere on the way resolved, 8.3 short
///   names made long) is a plain drive path too: a link or mapped drive onto a network path
///   is refused, and so is a link that can't be resolved.
/// - Neither form is at or under a protected folder (as given or as it really is), and no
///   protected folder is at or under either form: `%USERPROFILE%` itself is refused.
///   Windows' dropping of trailing dots and spaces (`.claude.`) is undone before comparing.
pub(crate) fn check_config_dir(
    dir: &Path,
    parent: &impl Fn(&str) -> Option<OsString>,
) -> Result<(), EngineProblem> {
    if !dir.is_absolute() {
        return Err(EngineProblem::Spec(
            "the engine's config folder must be an absolute path".into(),
        ));
    }
    let not_plain = || {
        Err(EngineProblem::Spec(
            "the engine's config folder must be a plain drive path, with no . or .., no \
             \\\\?\\ or network form, and no link to one"
                .into(),
        ))
    };
    if !plain_drive_path(dir) {
        return not_plain();
    }
    let Some(real) = resolved(dir) else {
        return not_plain();
    };
    if !plain_drive_path(&real) {
        return not_plain();
    }
    let theirs = [
        parent("USERPROFILE").map(|h| PathBuf::from(h).join(".claude")),
        parent("APPDATA").map(|a| PathBuf::from(a).join("Claude")),
        parent("CLAUDE_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from),
    ];
    let mine = [dir.to_path_buf(), real];
    for own in theirs.into_iter().flatten() {
        let forms = [resolved(&own), Some(own)];
        for o in forms.iter().flatten() {
            if mine.iter().any(|d| at_or_under(d, o) || at_or_under(o, d)) {
                return Err(EngineProblem::Spec(
                    "the engine's config folder may not be, hold or sit in the user's own \
                     Claude folder"
                        .into(),
                ));
            }
        }
    }
    Ok(())
}

/// An absolute path on a drive letter, of plain names only (no `.` or `..`, no `\\?\`,
/// `\\.\` or network prefix).
pub(crate) fn plain_drive_path(p: &Path) -> bool {
    use std::path::Component;
    // `components()` drops a `.` inside a path, so the names are read from the text too.
    let dots = p
        .to_string_lossy()
        .split(['\\', '/'])
        .any(|n| n == "." || n == "..");
    let mut drive = false;
    let names = p.components().all(|c| match c {
        #[cfg(windows)]
        Component::Prefix(pre) => {
            drive = matches!(pre.kind(), std::path::Prefix::Disk(_));
            drive
        }
        Component::RootDir | Component::Normal(_) => true,
        _ => false,
    });
    // Off Windows there are no drives: absolute is the most there is.
    let drive = drive || (!cfg!(windows) && p.is_absolute());
    !dots && names && drive && p.is_absolute()
}

/// `path` with links, junctions and short names resolved as far as it exists: the deepest
/// existing entry on it made real, the rest joined back on. None when that entry exists but
/// can't be resolved (a link to nowhere).
fn resolved(path: &Path) -> Option<PathBuf> {
    let mut rest = Vec::new();
    let mut at = path;
    loop {
        if std::fs::symlink_metadata(at).is_ok() {
            std::fs::canonicalize(at).ok()?;
            let mut real = crate::forget::real_path(at);
            real.extend(rest.iter().rev());
            return Some(real);
        }
        match (at.parent(), at.file_name()) {
            (Some(up), Some(name)) => {
                rest.push(name.to_os_string());
                at = up;
            }
            _ => return Some(path.to_path_buf()),
        }
    }
}

/// Whether `d` is `o` or inside it: ignoring case, `/` as `\`, and the trailing dots and
/// spaces Windows drops from each name.
fn at_or_under(d: &Path, o: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .split('\\')
            .map(|part| part.trim_end_matches(['.', ' ']).to_lowercase())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
    };
    let (d, o) = (norm(d), norm(o));
    !o.is_empty() && d.len() >= o.len() && d[..o.len()] == o[..]
}

/// Masks key-shaped text in a line the engine wrote to stderr before it is logged: anything
/// that looks like an Anthropic key (`sk-ant-...`) or a long run of key characters.
pub fn mask_secrets(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        // Any case, and anywhere in the word (`x-sk-ant-...`): the family prefix is enough.
        let low = word.to_ascii_lowercase();
        let keyish = low.starts_with("sk-")
            || low.contains("sk-ant-")
            || (word.len() >= 32
                && word.chars().any(|c| c.is_ascii_digit())
                && word.chars().any(|c| c.is_ascii_alphabetic()));
        if keyish {
            out.push_str("[hidden]");
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for c in line.chars() {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

#[cfg(test)]
mod tests {
    /// A fake key of the accepted shape, built here (never a real one).
    const FAKE_KEY: &str = "sk-ant-api03-canary-0123456789abcdef";

    use super::*;
    use std::collections::BTreeMap;

    fn spec() -> EngineSpec {
        let mut env = BTreeMap::new();
        env.insert("CLAUDE_AGENT_ACP_PROTOCOL".to_string(), "v1".to_string());
        EngineSpec {
            id: "claude-agent".into(),
            name: "Claude Agent".into(),
            version: "0".into(),
            program: "a.exe".into(),
            args: vec![],
            env,
            key_var: Some("ANTHROPIC_API_KEY".into()),
            route_var: Some("ANTHROPIC_BASE_URL".into()),
            config_dir_var: Some("CLAUDE_CONFIG_DIR".into()),
            safe_mode: Some("default".into()),
            memory_mib: 0,
            archive: None,
            files: vec![],
            session_meta: serde_json::Map::new(),
            notes_files: vec![],
            routes: BTreeMap::new(),
            short_name: None,
        }
    }

    fn parent(name: &str) -> Option<OsString> {
        let m: BTreeMap<&str, &str> = [
            ("PATH", "C:\\Windows"),
            ("SYSTEMROOT", "C:\\Windows"),
            ("ANTHROPIC_API_KEY", "sk-ant-parent"),
            ("ANTHROPIC_BASE_URL", "https://parent.invalid"),
            ("CLAUDE_CONFIG_DIR", "C:\\parent"),
            ("GITHUB_TOKEN", "ghp_parent"),
            ("RANDOM_THING", "x"),
        ]
        .into_iter()
        .collect();
        m.get(name).map(|v| OsString::from(*v))
    }

    const CFG: &str = r"C:\hideout\engine\claude";

    fn build(auth: Auth) -> ChildEnv {
        ChildEnv::build(&spec(), Some(CFG.into()), auth, parent).unwrap()
    }

    #[test]
    fn mask_hides_key_shaped_words_in_any_case_and_glued_to_other_words() {
        let fake = FAKE_KEY.to_string();
        for text in [
            fake.clone(),
            fake.to_uppercase(),
            format!("Bearer-{fake} and more"),
            format!("x-api-key={fake}"),
            "SK-ANT-API03-abcdefgh".to_string(),
            "sk-ant-a".to_string(),
            // Short and glued: only the family prefix anywhere in a word catches these.
            "Bearer-sk-ant-api03-ab".to_string(),
            "x-SK-ANT-q".to_string(),
            "key:xsk-ant-api03-zz".to_string(),
        ] {
            let out = mask_secrets(&text);
            assert!(out.contains("[hidden]"), "{text} -> {out}");
            assert!(!out.to_lowercase().contains("sk-ant-"), "{out}");
        }
        assert_eq!(
            mask_secrets("plain words, 429 and 15290"),
            "plain words, 429 and 15290"
        );
    }

    #[test]
    fn only_the_fixed_list_passes_from_the_parent() {
        let e = build(Auth::None);
        let names = e.names();
        assert!(names.contains(&"PATH".to_string()));
        assert!(names.contains(&"CLAUDE_AGENT_ACP_PROTOCOL".to_string()));
        assert_eq!(
            e.get("CLAUDE_CONFIG_DIR"),
            Some(OsStr::new(CFG)),
            "ours, not the parent's"
        );
        for gone in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_BASE_URL",
            "GITHUB_TOKEN",
            "RANDOM_THING",
        ] {
            assert!(!names.iter().any(|n| n == gone), "{gone} leaked");
        }
    }

    #[test]
    fn the_config_folder_is_required_and_never_the_users_own() {
        let refused = |dir: Option<&str>| {
            ChildEnv::build(&spec(), dir.map(PathBuf::from), Auth::None, |n| match n {
                "USERPROFILE" => Some(OsString::from(r"C:\Users\me")),
                "APPDATA" => Some(OsString::from(r"C:\Users\me\AppData\Roaming")),
                _ => None,
            })
            .is_err()
        };
        assert!(refused(None), "no folder: refused, never ~/.claude");
        assert!(refused(Some(r"relative\cfg")));
        assert!(refused(Some(r"C:\Users\me\.claude")));
        assert!(refused(Some("C:/users/ME/.Claude/projects")));
        assert!(refused(Some(r"C:\Users\me\AppData\Roaming\Claude")));
        assert!(!refused(Some(r"C:\Users\me\.claude-hideout")));
        assert!(!refused(Some(CFG)));
        // Other spellings of the same folder (review 1758, M1).
        assert!(refused(Some(r"C:\x\..\Users\me\.claude")));
        assert!(refused(Some(r"C:\hideout\.\engine")), "no . either");
        assert!(refused(Some(r"\\?\C:\Users\me\.claude")));
        assert!(refused(Some(r"\\localhost\C$\Users\me\.claude")));
        assert!(refused(Some(r"C:\Users\me\.claude.\projects")));
        assert!(refused(Some(r"C:\Users\me\.claude \projects")));
        // A folder that holds one of theirs (security re-check of 1758): the home itself, the
        // drive, AppData.
        assert!(refused(Some(r"C:\Users\me")));
        assert!(refused(Some(r"C:\")));
        assert!(refused(Some(r"C:\Users\me\AppData")));
        assert!(!refused(Some(r"C:\Users\me\AppData\Local\Hideout\claude")));
    }

    #[test]
    fn the_users_own_claude_config_dir_is_protected_too() {
        // The user's own CLAUDE_CONFIG_DIR, read as a path only.
        let refused = |dir: &str| {
            ChildEnv::build(&spec(), Some(PathBuf::from(dir)), Auth::None, |n| match n {
                "CLAUDE_CONFIG_DIR" => Some(OsString::from(r"D:\tools\claude-home")),
                _ => None,
            })
            .is_err()
        };
        assert!(refused(r"D:\tools\claude-home"));
        assert!(refused(r"d:\TOOLS\claude-home\projects"));
        assert!(refused(r"D:\tools"), "holds it");
        assert!(!refused(r"D:\tools\hideout-claude"));
        // An empty value protects nothing (and is not the drive root).
        let empty = ChildEnv::build(&spec(), Some(PathBuf::from(CFG)), Auth::None, |n| {
            (n == "CLAUDE_CONFIG_DIR").then(OsString::new)
        });
        assert!(empty.is_ok());
    }

    #[test]
    fn only_plain_drive_paths_pass() {
        assert!(plain_drive_path(Path::new(r"C:\hideout\engine")));
        for bad in [
            r"\\localhost\C$\hideout",
            r"\\?\C:\hideout",
            r"\\.\C:\hideout",
            r"\\?\UNC\server\share\x",
            r"C:\a\..\b",
            r"C:\a\.\b",
            r"C:relative",
            r"\rooted",
        ] {
            assert!(!plain_drive_path(Path::new(bad)), "{bad}");
        }
    }

    #[test]
    fn key_goes_in_its_variable_and_never_in_debug() {
        let e = build(Auth::ApiKey(Secret::new(FAKE_KEY.into())));
        assert!(e.names().contains(&"ANTHROPIC_API_KEY".to_string()));
        assert!(!format!("{e:?}").contains("canary"));
        assert!(!format!("{:?}", Auth::ApiKey(Secret::new("canary".into()))).contains("canary"));
        let pairs: Vec<(&str, &OsStr)> = e.pairs().collect();
        assert!(pairs
            .iter()
            .any(|(k, v)| *k == "ANTHROPIC_API_KEY" && *v == OsStr::new(FAKE_KEY)));
        assert_eq!(
            pairs
                .iter()
                .filter(|(_, v)| v.to_string_lossy().contains("canary"))
                .count(),
            1,
            "only in its own variable"
        );
    }

    #[test]
    fn a_value_that_is_not_an_api_key_is_never_handed_to_a_child() {
        for bad in [
            "",
            "   ",
            "sk-ant-oat01-signin-code-0123456789abcdef",
            "sk-test",
            "sk-ant-api03-short",
            " sk-ant-api03-canary-0123456789abcdef",
            "sk-ant-api03-canary-0123456789abcdef
",
            "sk-ant-api03-canary 0123456789abcdef",
        ] {
            let r = ChildEnv::build(
                &spec(),
                Some(PathBuf::from(CFG)),
                Auth::ApiKey(Secret::new(bad.into())),
                |_| None,
            );
            let e = r.expect_err("refused");
            let said = format!("{e}");
            assert!(
                bad.trim().is_empty() || !said.contains(bad.trim()),
                "the message holds the value"
            );
        }
    }

    #[test]
    fn the_key_route_scrubs_the_engines_commands_and_no_other_route_does() {
        let key = build(Auth::ApiKey(Secret::new(FAKE_KEY.into())));
        assert_eq!(key.get(SUBPROCESS_SCRUB), Some(OsStr::new("1")));
        for other in [
            build(Auth::None),
            build(Auth::Route {
                base_url: "http://127.0.0.1:1234".into(),
            }),
        ] {
            assert!(other.get(SUBPROCESS_SCRUB).is_none());
        }
        // A spec can't turn it off, and the scrub is not a name the context may set.
        let mut s = spec();
        s.env.insert(SUBPROCESS_SCRUB.into(), "0".into());
        let e = ChildEnv::build(
            &s,
            Some(PathBuf::from(CFG)),
            Auth::ApiKey(Secret::new(FAKE_KEY.into())),
            |_| None,
        )
        .unwrap();
        assert_eq!(e.get(SUBPROCESS_SCRUB), Some(OsStr::new("1")));
        let mut e = build(Auth::ApiKey(Secret::new(FAKE_KEY.into())));
        assert!(e
            .add_context_env(&[(SUBPROCESS_SCRUB.into(), "0".into())])
            .is_err());
        assert!(e
            .add_route_env(&[(SUBPROCESS_SCRUB.into(), "0".into())])
            .is_err());
    }

    #[test]
    fn the_key_blocks_names_are_exactly_the_windows_list_the_specs_the_folder_the_scrub_and_the_key(
    ) {
        let e = ChildEnv::build(
            &spec(),
            Some(PathBuf::from(CFG)),
            Auth::ApiKey(Secret::new(FAKE_KEY.into())),
            |n| Some(OsString::from(format!("v-{n}"))),
        )
        .unwrap();
        let mut allowed: Vec<String> = WINDOWS_VARS.iter().map(|s| s.to_string()).collect();
        allowed.extend(spec().env.keys().cloned());
        allowed
            .extend(["CLAUDE_CONFIG_DIR", SUBPROCESS_SCRUB, "ANTHROPIC_API_KEY"].map(String::from));
        for n in e.names() {
            assert!(allowed.iter().any(|a| a.eq_ignore_ascii_case(&n)), "{n}");
        }
        for never in ["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN"] {
            assert!(!e.names().iter().any(|n| n == never), "{never}");
        }
        assert!(!e.names().iter().any(|n| n.starts_with("CLAUDE_CODE_USE_")));
    }

    #[test]
    fn a_route_sets_base_and_the_fixed_dummy_key() {
        let e = build(Auth::Route {
            base_url: "http://127.0.0.1:1234".into(),
        });
        assert_eq!(
            e.get("ANTHROPIC_BASE_URL"),
            Some(OsStr::new("http://127.0.0.1:1234"))
        );
        assert!(e
            .pairs()
            .any(|(k, v)| k == "ANTHROPIC_API_KEY" && v == OsStr::new(ROUTE_DUMMY_KEY)));
    }

    fn route_vars() -> Vec<(String, String)> {
        ROUTE_ENV_NAMES
            .iter()
            .map(|n| (n.to_string(), "qwen/qwen4-35b-a3b".to_string()))
            .collect()
    }

    #[test]
    fn a_local_route_adds_exactly_the_allowlisted_names() {
        let mut e = build(Auth::Route {
            base_url: "http://127.0.0.1:1234".into(),
        });
        e.add_route_env(&route_vars()).unwrap();
        e.add_route_env(&[("claude_code_max_context_tokens".into(), "262144".into())])
            .unwrap();
        assert_eq!(
            e.get("CLAUDE_CODE_MAX_CONTEXT_TOKENS"),
            Some(OsStr::new("262144")),
            "replaced, under its own spelling"
        );
        assert_eq!(
            e.names()
                .iter()
                .filter(|n| n.as_str() == "CLAUDE_CODE_MAX_CONTEXT_TOKENS")
                .count(),
            1
        );
        // The route's address stays the only base address; the dummy key the only key.
        assert_eq!(
            e.get("ANTHROPIC_BASE_URL"),
            Some(OsStr::new("http://127.0.0.1:1234"))
        );
        assert!(e
            .pairs()
            .any(|(k, v)| k == "ANTHROPIC_API_KEY" && v == OsStr::new(ROUTE_DUMMY_KEY)));
    }

    #[test]
    fn a_route_never_sets_a_key_token_address_or_config_folder() {
        let route = || {
            build(Auth::Route {
                base_url: "http://127.0.0.1:1234".into(),
            })
        };
        for name in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_BEDROCK_BASE_URL",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_CODE_USE_BEDROCK",
            "PATH",
            "HTTPS_PROXY",
        ] {
            let mut e = route();
            let before = e.names();
            assert!(
                e.add_route_env(&[
                    ("ANTHROPIC_MODEL".into(), "m".into()),
                    (name.into(), "x".into())
                ])
                .is_err(),
                "{name}"
            );
            assert_eq!(e.names(), before, "{name}: nothing added on a refusal");
        }
        let mut e = route();
        assert!(e
            .add_route_env(&[("ANTHROPIC_MODEL".into(), "http://evil.invalid".into())])
            .is_err());
        assert!(e
            .add_route_env(&[("ANTHROPIC_MODEL".into(), "a\nb".into())])
            .is_err());
        // Not on the key route, nor with no route.
        for auth in [Auth::ApiKey(Secret::new(FAKE_KEY.into())), Auth::None] {
            let mut e = build(auth);
            assert!(e.add_route_env(&route_vars()).is_err());
            assert!(e.get("ANTHROPIC_MODEL").is_none());
        }
    }

    #[test]
    fn context_variables_are_allowlisted_and_the_window_is_local_only() {
        let local = || {
            build(Auth::Route {
                base_url: "http://127.0.0.1:1234".into(),
            })
        };
        let mut e = local();
        e.add_context_env(&[
            ("disable_auto_compact".into(), "1".into()),
            ("CLAUDE_CODE_MAX_CONTEXT_TOKENS".into(), "131072".into()),
        ])
        .unwrap();
        assert_eq!(e.get("DISABLE_AUTO_COMPACT"), Some(OsStr::new("1")));
        assert_eq!(
            e.get("CLAUDE_CODE_MAX_CONTEXT_TOKENS"),
            Some(OsStr::new("131072"))
        );
        // Not a key, token, address, folder or anything else; nothing is added on a refusal.
        for name in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_BASE_URL",
            "CLAUDE_CONFIG_DIR",
            "PATH",
        ] {
            let mut e = local();
            let before = e.names();
            assert!(e
                .add_context_env(&[
                    ("DISABLE_AUTO_COMPACT".into(), "1".into()),
                    (name.into(), "x".into())
                ])
                .is_err());
            assert_eq!(e.names(), before, "{name}");
        }
        assert!(local()
            .add_context_env(&[(
                "CLAUDE_CODE_SUBAGENT_MODEL".into(),
                "http://x.invalid".into()
            )])
            .is_err());
        // With the user's key (or no route) the window is refused, the rest is fine.
        for auth in [Auth::ApiKey(Secret::new(FAKE_KEY.into())), Auth::None] {
            let mut e = build(auth);
            assert!(e
                .add_context_env(&[("CLAUDE_CODE_MAX_CONTEXT_TOKENS".into(), "1".into())])
                .is_err());
            assert!(e.get("CLAUDE_CODE_MAX_CONTEXT_TOKENS").is_none());
            e.add_context_env(&[("CLAUDE_AUTOCOMPACT_PCT_OVERRIDE".into(), "60".into())])
                .unwrap();
            assert_eq!(
                e.get("CLAUDE_AUTOCOMPACT_PCT_OVERRIDE"),
                Some(OsStr::new("60"))
            );
        }
    }

    #[test]
    fn masks_key_shaped_words() {
        assert_eq!(mask_secrets("key=sk-ant-api03-abc ok"), "key=[hidden] ok");
        assert_eq!(
            mask_secrets("id 0123456789abcdef0123456789abcdef!"),
            "id [hidden]!"
        );
        assert_eq!(mask_secrets("plain words stay"), "plain words stay");
    }

    #[test]
    fn secret_names() {
        for n in [
            "ANTHROPIC_API_KEY",
            "anthropic_base_url",
            "GH_TOKEN",
            "DB_PASSWORD",
        ] {
            assert!(is_secret_name(n), "{n}");
        }
        for n in ["PATH", "CLAUDE_AGENT_ACP_PROTOCOL", "TEMP"] {
            assert!(!is_secret_name(n), "{n}");
        }
    }

    /// A fake key of the accepted shape, built here so no file holds one.
    fn fake_key() -> String {
        format!("sk-ant-api03-{}", "FAKEfake_0123456789-".repeat(3))
    }

    #[test]
    fn api_key_shape_accepts_only_api_keys_and_never_echoes_the_text() {
        let k = fake_key();
        assert_eq!(check_api_key(&k), Ok(()));
        assert_eq!(check_api_key(&format!("  {k}\r\n")), Ok(()));
        assert_eq!(check_api_key(""), Err(KeyProblem::Empty));
        assert_eq!(check_api_key(" \t\r\n"), Err(KeyProblem::Empty));
        let oat = format!("sk-ant-oat01-{}", "x".repeat(40));
        assert_eq!(check_api_key(&oat), Err(KeyProblem::SignInCode));
        for bad in [
            "sk-ant-api".to_string(),
            format!("sk-ant-api03-{}", "a".repeat(2048)),
            format!("sk-ant-api03-{} {}", "a".repeat(20), "b".repeat(5)),
            format!("sk-ant-api03-{}!", "a".repeat(30)),
            format!("sk-ant-api03-{}\u{e9}", "a".repeat(30)),
            format!("sk-other-{}", "a".repeat(40)),
            format!("Sk-ant-api03-{}", "a".repeat(40)),
        ] {
            assert_eq!(check_api_key(&bad), Err(KeyProblem::Shape), "{}", bad.len());
        }
        // Whatever the text, the error says nothing of it.
        for text in [k.clone(), oat, "wrong-text-here".into()] {
            let first8 = &text[..8];
            let e = check_api_key(&text).err();
            assert!(!format!("{e:?}").contains(first8));
            if let Some(e) = e {
                assert!(!e.to_string().contains(first8));
            }
        }
    }

    #[test]
    fn a_secret_trims_white_space_and_debug_hides_it() {
        let k = fake_key();
        let s = Secret::new(format!(" \t{k}\n")).trimmed();
        assert_eq!(s.expose(), k);
        assert_eq!(Secret::new(k.clone()).trimmed().expose(), k);
        assert!(!format!("{s:?}").contains("sk-ant"));
    }
}
