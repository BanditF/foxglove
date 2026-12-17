//! The environment tool (uv) as the Workbench's own child (G4f), with the same arguments the
//! script gives it (`tools\comfyui-install.ps1`: `Install-Environment`).
//!
//! What must hold:
//! - **argv, never a shell.** [`Call`] is a list of arguments built here from the pin and from
//!   paths this install made; nothing from the network or the archive is an argument, except the
//!   interpreter path the registry names (read, never run), which [`python_path`] checks and the
//!   judgement accepts first.
//! - **Pinned arguments.** Every `pip install` carries `--require-hashes` and `--only-binary :all:`
//!   (no build step runs, so no unhashed build requirement is fetched; the lock's hashes judge every
//!   part). `--index-strategy unsafe-best-match` with the extra torch index is safe only with them.
//!   Python is never downloaded (`--no-python-downloads`, `UV_PYTHON_PREFERENCE=only-system`, an empty
//!   `UV_PYTHON_INSTALL_DIR` under the install folder). The first install is `--offline`.
//! - **Nothing outside the judged folders is run or trusted.** uv runs Python interpreters (to read
//!   their version) and installs what its cache holds, so: its `PATH` is only the Windows folders
//!   (never the user's, which holds folders other accounts can write), it is never asked to search
//!   for a Python (`uv python find` runs every candidate it meets), the interpreter is chosen from
//!   the registry without running it and, like uv itself, judged first ([`super::root::judge_tool`])
//!   and again before every start, and its
//!   cache and temporary folders are under the install folder (`UV_CACHE_DIR`, `TEMP`, `TMP`), so
//!   what `--offline` finds was put there by this install.
//! - **The child's own world.** [`ProcRunner`] starts it hidden, below normal priority, in its own
//!   Job Object (kill on close, 6 GiB of memory), with a scrubbed environment: only the Windows
//!   variables an ordinary program needs plus `UV_NO_CONFIG=1`, `UV_PYTHON_DOWNLOADS=never`, no
//!   progress bars and no colour. No variable of the Workbench, no key or token, no proxy setting
//!   and no pip or uv setting is passed on. Its input is empty.
//! - **Bounded.** Its output is read through two pipes into a tail of at most [`OUT_CAP`] bytes each
//!   (the rest is read and dropped), and it ends at its time limit with its whole tree.
//! - Tests use a fake [`Runner`]: no test starts a process.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::route_comfy::pin::Pin;

/// The most output kept from each pipe, the tail.
pub const OUT_CAP: usize = 64 * 1024;
/// One uv call's limit (the script's `-ChildTimeoutSec`).
pub const CALL_LIMIT: Duration = Duration::from_secs(1800);
/// The child's job: memory in MiB.
pub const JOB_MIB: u64 = 6144;

/// What a run gave.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ran {
    /// `None` when it was ended at its limit.
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}

/// Why it could not run at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunError {
    /// The program did not start.
    NotStarted,
}

/// One start of uv: the program and its arguments, as data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub args: Vec<String>,
    /// The folder it runs in (the install folder).
    pub cwd: PathBuf,
    /// uv's cache folder, under the install folder (`UV_CACHE_DIR`); its `tmp` inside is `TEMP`.
    pub cache: PathBuf,
    /// uv's own Python folder (`UV_PYTHON_INSTALL_DIR`): empty, under the install folder, so no
    /// interpreter is ever found in a folder of the user's profile.
    pub pythons: PathBuf,
}

/// Starts uv. The real one is [`ProcRunner`]; tests supply a fake.
pub trait Runner {
    fn run(&self, uv: &Path, call: &Call, limit: Duration) -> Result<Ran, RunError>;
}

/// `uv --version`.
pub fn args_version() -> Vec<String> {
    vec!["--version".into()]
}

/// `uv venv --python <found> --no-python-downloads --quiet <venv>`.
pub fn args_venv(found: &Path, venv: &Path) -> Option<Vec<String>> {
    Some(vec![
        "venv".into(),
        "--python".into(),
        found.to_str()?.into(),
        "--no-python-downloads".into(),
        "--quiet".into(),
        venv.to_str()?.into(),
    ])
}

/// The fixed words of `pip install` after the interpreter (offline adds `--offline` before them).
pub const PIP_FIXED: [&str; 4] = ["--quiet", "--require-hashes", "--only-binary", ":all:"];
/// The fixed words after the lock file.
pub const PIP_AFTER_LOCK: [&str; 3] =
    ["--extra-index-url", "--index-strategy", "unsafe-best-match"];

/// `uv pip install --python <py> [--offline] --quiet --require-hashes --only-binary :all: -r <lock>
/// --extra-index-url <torch> --index-strategy unsafe-best-match`.
pub fn args_pip(pin: &Pin, py: &Path, lock: &Path, online: bool) -> Option<Vec<String>> {
    let mut a: Vec<String> = vec![
        "pip".into(),
        "install".into(),
        "--python".into(),
        py.to_str()?.into(),
    ];
    if !online {
        a.push("--offline".into());
    }
    a.extend(PIP_FIXED.map(String::from));
    a.push("-r".into());
    a.push(lock.to_str()?.into());
    a.push(PIP_AFTER_LOCK[0].into());
    a.push(pin.torch_index.clone());
    a.push(PIP_AFTER_LOCK[1].into());
    a.push(PIP_AFTER_LOCK[2].into());
    Some(a)
}

/// `major.minor.patch` of `uv --version` output (`uv 0.12.15 (abc 2026-01-01)`).
pub fn parse_version(out: &str) -> Option<(u64, u64, u64)> {
    let word = out.split_whitespace().nth(1)?;
    let mut it = word.split('.');
    let major = it.next()?.parse().ok()?;
    let minor = it.next()?.parse().ok()?;
    let patch_text = it.next()?;
    let digits: String = patch_text
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    Some((major, minor, digits.parse().ok()?))
}

/// Whether `found` is at least the pin's `uv_min` (`0.12`: major and minor).
pub fn at_least(found: (u64, u64, u64), min: &str) -> bool {
    let mut it = min.split('.');
    let (Some(a), Some(b)) = (
        it.next().and_then(|v| v.parse::<u64>().ok()),
        it.next().and_then(|v| v.parse::<u64>().ok()),
    ) else {
        return false;
    };
    (found.0, found.1) >= (a, b)
}

/// The interpreter `uv python find` printed: its first line, which must be an absolute path to a
/// `python.exe` that is a plain file (no `..`, no control character, not a link).
pub fn python_path(out: &str) -> Option<PathBuf> {
    python_path_with(out, &|p| {
        std::fs::symlink_metadata(p)
            .is_ok_and(|m| m.is_file() && !crate::download::disk::is_reparse(&m))
    })
}

/// [`python_path`] with the "is a plain file" look given (the read-only pre-check's fakes).
pub fn python_path_with(out: &str, is_file: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let line = out.lines().next()?.trim();
    if line.is_empty() || line.chars().any(char::is_control) || line.contains("..") {
        return None;
    }
    let p = PathBuf::from(line);
    let name_ok = p
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("python.exe"));
    let b = line.as_bytes();
    let abs = b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    if !name_ok || !abs {
        return None;
    }
    is_file(&p).then_some(p)
}

/// Where uv is: `<profile>\.local\bin\uv.exe`, else `uv.exe` in a folder of `PATH` (the script's
/// `Find-Uv`). `var` reads the environment; `is_file` says whether a plain file is there.
pub fn find(
    var: &dyn Fn(&str) -> Option<OsString>,
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(profile) = var("USERPROFILE") {
        let c = Path::new(&profile)
            .join(".local")
            .join("bin")
            .join("uv.exe");
        if is_file(&c) {
            return Some(c);
        }
    }
    let path = var("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join("uv.exe"))
        .find(|c| c.is_absolute() && is_file(c))
}

/// The environment the child gets: names and values, nothing else. `PATH` is the Windows folders
/// only (`SYSTEMROOT\System32;SYSTEMROOT`), never the user's; the cache and temporary folders are
/// the install's own.
pub fn child_env(
    parent: &dyn Fn(&str) -> Option<OsString>,
    cache: &Path,
    pythons: &Path,
) -> Vec<(String, OsString)> {
    let mut v: Vec<(String, OsString)> = Vec::new();
    let root = parent("SYSTEMROOT")
        .or_else(|| parent("WINDIR"))
        .unwrap_or_else(|| OsString::from(r"C:\Windows"));
    for name in hideout_acp::env::WINDOWS_VARS {
        if matches!(*name, "PATH" | "TEMP" | "TMP") {
            continue;
        }
        if let Some(val) = parent(name) {
            v.push(((*name).to_string(), val));
        }
    }
    let r = Path::new(&root);
    let path = std::env::join_paths([r.join("System32"), r.to_path_buf()])
        .unwrap_or_else(|_| OsString::from(r"C:\Windows\System32"));
    v.push(("PATH".to_string(), path));
    let tmp = cache.join("tmp");
    for (k, val) in [
        ("TEMP", tmp.clone().into_os_string()),
        ("TMP", tmp.into_os_string()),
        ("UV_CACHE_DIR", cache.as_os_str().to_owned()),
        ("UV_PYTHON_INSTALL_DIR", pythons.as_os_str().to_owned()),
    ] {
        v.push((k.to_string(), val));
    }
    for (k, val) in [
        ("UV_PYTHON_PREFERENCE", "only-system"),
        ("UV_NO_CONFIG", "1"),
        ("UV_PYTHON_DOWNLOADS", "never"),
        ("UV_NO_PROGRESS", "1"),
        ("NO_COLOR", "1"),
    ] {
        v.push((k.to_string(), OsString::from(val)));
    }
    v
}

/// The tail of a pipe, kept to [`OUT_CAP`] bytes.
pub fn tail_of(mut r: impl std::io::Read) -> String {
    let mut keep: Vec<u8> = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match r.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                keep.extend_from_slice(&buf[..n]);
                if keep.len() > OUT_CAP {
                    let cut = keep.len() - OUT_CAP;
                    keep.drain(..cut);
                }
            }
        }
    }
    String::from_utf8_lossy(&keep).into_owned()
}

/// The last `n` non-empty lines of `text`, joined with ` | ` (the script's failure tail), cut to
/// 600 characters. Only for the log: a line of uv's may name a path or an address.
pub fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let from = lines.len().saturating_sub(n);
    let joined = lines[from..].join(" | ");
    joined
        .chars()
        .filter(|c| !c.is_control())
        .take(600)
        .collect()
}

/// The real runner: a child in its own job.
pub struct ProcRunner;

#[cfg(windows)]
impl Runner for ProcRunner {
    fn run(&self, uv: &Path, call: &Call, limit: Duration) -> Result<Ran, RunError> {
        use std::process::{Command, Stdio};
        // The cache and its temporary folder are the install's own, made before uv starts.
        std::fs::create_dir_all(call.cache.join("tmp")).map_err(|_| RunError::NotStarted)?;
        std::fs::create_dir_all(&call.pythons).map_err(|_| RunError::NotStarted)?;
        let job = hideout_acp::job::EngineJob::create(JOB_MIB).map_err(|_| RunError::NotStarted)?;
        let mut cmd = Command::new(uv);
        cmd.args(&call.args)
            .current_dir(&call.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_clear();
        for (k, v) in child_env(&|n| std::env::var_os(n), &call.cache, &call.pythons) {
            cmd.env(k, v);
        }
        let mut child = job.spawn(cmd).map_err(|_| RunError::NotStarted)?;
        let out = child
            .stdout
            .take()
            .map(|p| std::thread::spawn(move || tail_of(p)));
        let err = child
            .stderr
            .take()
            .map(|p| std::thread::spawn(move || tail_of(p)));
        let ms = limit.as_millis().min(u128::from(u32::MAX) - 1) as u32;
        let ended = hideout_acp::job::wait_exit(&child, ms);
        // At the limit, or once it has ended, whatever is left in the job goes with it, so the
        // pipes close and the readers return.
        job.kill();
        let status = child.wait().ok();
        let out = out.and_then(|h| h.join().ok()).unwrap_or_default();
        let err = err.and_then(|h| h.join().ok()).unwrap_or_default();
        Ok(Ran {
            code: if ended {
                status.and_then(|s| s.code())
            } else {
                None
            },
            out,
            err,
        })
    }
}

#[cfg(not(windows))]
impl Runner for ProcRunner {
    fn run(&self, _uv: &Path, _call: &Call, _limit: Duration) -> Result<Ran, RunError> {
        Err(RunError::NotStarted)
    }
}
