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
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

/// One engine, as read from its `engine.toml`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EngineSpec {
    /// Stable id, for the conversation index (`claude-agent`).
    pub id: String,
    /// What the user sees ("Claude Agent").
    pub name: String,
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

/// SHA-256 of a file, as lowercase hex.
pub fn file_sha256(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl EngineSpec {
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
        if self.memory_mib > 1 << 20 {
            return spec("memory_mib above 1 TiB".into());
        }
        Ok(())
    }

    /// The program's full path under `install`.
    pub fn program_path(&self, install: &Path) -> Result<PathBuf, EngineProblem> {
        inside(install, &self.program)
    }

    /// Checks the install against the pins: the program must be pinned too, and every pinned
    /// file must be there with its digest. Reads every file once; run before each start.
    pub fn verify(&self, install: &Path) -> Result<PathBuf, EngineProblem> {
        self.check()?;
        if self.files.is_empty() {
            return Err(EngineProblem::NotPinned);
        }
        let program = self.program_path(install)?;
        let norm = |s: &str| s.replace('\\', "/").to_ascii_lowercase();
        if !self
            .files
            .iter()
            .any(|f| norm(&f.path) == norm(&self.program))
        {
            return Err(EngineProblem::Spec("the program has no pin".into()));
        }
        if !program.is_file() {
            return Err(EngineProblem::NotInstalled);
        }
        for f in &self.files {
            let path = inside(install, &f.path)?;
            match file_sha256(&path) {
                Ok(d) if d == f.sha256 => {}
                _ => {
                    return Err(EngineProblem::Damaged {
                        path: f.path.clone(),
                    })
                }
            }
        }
        Ok(program)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    fn spec(files: Vec<FilePin>) -> EngineSpec {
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
            safe_mode: None,
            memory_mib: 0,
            archive: None,
            files,
        }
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
    fn verify_needs_pins_program_and_matching_bytes() {
        // Scratch next to the test binary, inside the target folder.
        let exe = std::env::current_exe().unwrap();
        let dir = exe
            .parent()
            .unwrap()
            .join(format!("hideout-acp-verify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        assert_eq!(spec(vec![]).verify(&dir), Err(EngineProblem::NotPinned));
        let pin = |sha: &str| FilePin {
            path: "bin/agent.exe".into(),
            sha256: sha.into(),
        };
        assert_eq!(
            spec(vec![pin(D)]).verify(&dir),
            Err(EngineProblem::NotInstalled)
        );
        std::fs::write(dir.join("bin/agent.exe"), b"engine").unwrap();
        assert!(matches!(
            spec(vec![pin(D)]).verify(&dir),
            Err(EngineProblem::Damaged { .. })
        ));
        let real = file_sha256(&dir.join("bin/agent.exe")).unwrap();
        assert!(spec(vec![pin(&real)]).verify(&dir).is_ok());
        let other = FilePin {
            path: "bin/other.dll".into(),
            sha256: D.into(),
        };
        assert!(matches!(
            spec(vec![pin(&real), other]).verify(&dir),
            Err(EngineProblem::Damaged { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
