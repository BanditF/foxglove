//! The engine's environment block, built from nothing: a fixed list of Windows variables taken
//! from this process, the spec's fixed variables, the engine's own config folder, and either the
//! API key or a route (base address and dummy key). Nothing else of the parent passes, so a
//! parent `ANTHROPIC_*` or `CLAUDE_*` (or any other secret) never reaches the engine.
//!
//! The key lives only in a [`Secret`], which is zeroed when dropped, and in the child's
//! environment. It is never an argument. `Debug` prints variable names only.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::PathBuf;

use crate::engine::EngineSpec;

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
    /// A route (a local endpoint for tests and lab runs): a base address and a dummy key. With a
    /// route the vault is never read, so the real key can't reach a non-Anthropic address.
    Route { base_url: String, dummy_key: String },
    /// Neither (the fake agent in tests, or a start that is refused later with "needs a key").
    None,
}

impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Auth::ApiKey(_) => f.write_str("ApiKey(..)"),
            Auth::Route { base_url, .. } => write!(f, "Route({base_url})"),
            Auth::None => f.write_str("None"),
        }
    }
}

/// The finished block. Holds the key until it is handed to the child.
pub struct ChildEnv {
    vars: Vec<(String, OsString)>,
    secret: Option<(String, Secret)>,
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
    pub fn build(
        spec: &EngineSpec,
        config_dir: Option<PathBuf>,
        auth: Auth,
        parent: impl Fn(&str) -> Option<OsString>,
    ) -> ChildEnv {
        let mut vars: Vec<(String, OsString)> = Vec::new();
        for name in WINDOWS_VARS {
            if let Some(v) = parent(name) {
                vars.push((name.to_string(), v));
            }
        }
        for (k, v) in &spec.env {
            if !is_secret_name(k) && !is_reserved(k, spec) {
                vars.retain(|(n, _)| !n.eq_ignore_ascii_case(k));
                vars.push((k.clone(), v.into()));
            }
        }
        if let (Some(var), Some(dir)) = (&spec.config_dir_var, config_dir) {
            vars.push((var.clone(), dir.into_os_string()));
        }
        let mut secret = None;
        match auth {
            Auth::ApiKey(key) => {
                if let Some(var) = &spec.key_var {
                    secret = Some((var.clone(), key));
                }
            }
            Auth::Route {
                base_url,
                dummy_key,
            } => {
                if let Some(var) = &spec.route_var {
                    vars.push((var.clone(), base_url.into()));
                }
                if let Some(var) = &spec.key_var {
                    secret = Some((var.clone(), Secret::new(dummy_key)));
                }
            }
            Auth::None => {}
        }
        ChildEnv { vars, secret }
    }

    /// [`ChildEnv::build`] with this process's variables.
    pub fn from_process(spec: &EngineSpec, config_dir: Option<PathBuf>, auth: Auth) -> ChildEnv {
        ChildEnv::build(spec, config_dir, auth, |n| std::env::var_os(n))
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

    /// Clears `cmd`'s inherited environment and sets this block. The key is copied into the
    /// command's own block (the child's); this value keeps zeroing its copy on drop.
    pub fn apply(&self, cmd: &mut std::process::Command) {
        cmd.env_clear();
        for (n, v) in &self.vars {
            cmd.env(n, v);
        }
        if let Some((n, s)) = &self.secret {
            cmd.env(n, s.expose());
        }
    }
}

/// Masks key-shaped text in a line the engine wrote to stderr before it is logged: anything
/// that looks like an Anthropic key (`sk-ant-...`) or a long run of key characters.
pub fn mask_secrets(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        let keyish = word.starts_with("sk-")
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

    #[test]
    fn only_the_fixed_list_passes_from_the_parent() {
        let e = ChildEnv::build(&spec(), None, Auth::None, parent);
        let names = e.names();
        assert!(names.contains(&"PATH".to_string()));
        assert!(names.contains(&"CLAUDE_AGENT_ACP_PROTOCOL".to_string()));
        for gone in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_BASE_URL",
            "CLAUDE_CONFIG_DIR",
            "GITHUB_TOKEN",
            "RANDOM_THING",
        ] {
            assert!(!names.iter().any(|n| n == gone), "{gone} leaked");
        }
    }

    #[test]
    fn key_goes_in_its_variable_and_never_in_debug() {
        let e = ChildEnv::build(
            &spec(),
            Some("C:\\cfg".into()),
            Auth::ApiKey(Secret::new("sk-ant-canary-123".into())),
            parent,
        );
        assert!(e.names().contains(&"ANTHROPIC_API_KEY".to_string()));
        assert_eq!(e.get("CLAUDE_CONFIG_DIR"), Some(OsStr::new("C:\\cfg")));
        assert!(!format!("{e:?}").contains("canary"));
        assert!(!format!("{:?}", Auth::ApiKey(Secret::new("canary".into()))).contains("canary"));
        // Never started: only its environment block is read back.
        let mut cmd = std::process::Command::new("unused");
        crate::job::no_window(&mut cmd);
        e.apply(&mut cmd);
        let set: Vec<_> = cmd.get_envs().collect();
        assert!(
            set.iter()
                .any(|(k, v)| *k == "ANTHROPIC_API_KEY"
                    && *v == Some(OsStr::new("sk-ant-canary-123")))
        );
        assert!(!cmd
            .get_args()
            .any(|a| a.to_string_lossy().contains("canary")));
    }

    #[test]
    fn a_route_sets_base_and_dummy_key() {
        let e = ChildEnv::build(
            &spec(),
            None,
            Auth::Route {
                base_url: "http://127.0.0.1:1234".into(),
                dummy_key: "dummy".into(),
            },
            parent,
        );
        assert_eq!(
            e.get("ANTHROPIC_BASE_URL"),
            Some(OsStr::new("http://127.0.0.1:1234"))
        );
        assert!(e.names().contains(&"ANTHROPIC_API_KEY".to_string()));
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
}
