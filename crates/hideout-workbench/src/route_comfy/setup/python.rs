//! Which Python the environment is made from, found **without running anything**.
//!
//! `uv python find` runs every interpreter it discovers (in uv's managed folder under `%APPDATA%`,
//! on `PATH`, and in the registry) to read its version, before anything could judge it. So the
//! install reads where the registry says Python is installed (PEP 514: `ExecutablePath`, else the
//! install folder's `python.exe`), judges each candidate (the file, its library, its whole folder
//! and every folder above, see `root::judge_tool` and `root::judge_inside`), and only then hands the
//! one it accepts to `uv venv --python <path>`, where uv queries just that file.

/// Where a registry value is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hive {
    /// `HKEY_LOCAL_MACHINE\Software\Python` (for all users).
    Machine,
    /// `HKEY_LOCAL_MACHINE\Software\WOW6432Node\Python`.
    MachineWow,
    /// `HKEY_CURRENT_USER\Software\Python` (this user only).
    User,
}

/// Reads one string value (`None` name is the key's default value); `None` when it is not there.
pub trait Registry {
    fn string(&self, hive: Hive, subkey: &str, value: Option<&str>) -> Option<String>;
}

/// The registry keys of a pinned request `3.12`: only digits and one dot, else nothing.
fn key(request: &str) -> Option<String> {
    let (a, b) = request.split_once('.')?;
    let digits = |s: &str| !s.is_empty() && s.len() <= 3 && s.bytes().all(|c| c.is_ascii_digit());
    (digits(a) && digits(b)).then(|| format!(r"PythonCore\{request}\InstallPath"))
}

/// Pure: the interpreters the registry names for `request`, machine-wide first, as text (not yet
/// checked to be anything: [`super::uv::python_path`] and the judgement come next). Nothing is run.
pub fn candidates(reg: &dyn Registry, request: &str) -> Vec<String> {
    let Some(k) = key(request) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for hive in [Hive::Machine, Hive::MachineWow, Hive::User] {
        let sub = format!(r"Software\Python\{k}");
        let exe = reg.string(hive, &sub, Some("ExecutablePath")).or_else(|| {
            reg.string(hive, &sub, None)
                .map(|d| format!(r"{}\python.exe", d.trim_end_matches('\\')))
        });
        if let Some(e) = exe.filter(|e| !e.is_empty() && !out.contains(e)) {
            out.push(e);
        }
    }
    out
}

/// The real registry, read only.
pub struct RealRegistry;

#[cfg(windows)]
impl Registry for RealRegistry {
    fn string(&self, hive: Hive, subkey: &str, value: Option<&str>) -> Option<String> {
        use windows_sys::Win32::System::Registry::{
            RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
        };
        let (root, sub) = match hive {
            Hive::Machine => (HKEY_LOCAL_MACHINE, subkey.to_string()),
            Hive::MachineWow => (
                HKEY_LOCAL_MACHINE,
                subkey.replacen(r"Software\Python", r"Software\WOW6432Node\Python", 1),
            ),
            Hive::User => (HKEY_CURRENT_USER, subkey.to_string()),
        };
        let w = |s: &str| -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() };
        let (sub, val) = (w(&sub), value.map(w));
        let val_ptr = val.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        let mut bytes = 0u32;
        // SAFETY: a read-only query; the pointers outlive the calls and the buffer is `bytes` long.
        let err = unsafe {
            RegGetValueW(
                root,
                sub.as_ptr(),
                val_ptr,
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut bytes,
            )
        };
        if err != 0 || bytes == 0 || bytes > 64 * 1024 {
            return None;
        }
        let mut buf = vec![0u16; (bytes as usize).div_ceil(2) + 1];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: as above.
        let err = unsafe {
            RegGetValueW(
                root,
                sub.as_ptr(),
                val_ptr,
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if err != 0 {
            return None;
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let s = String::from_utf16(&buf[..n]).ok()?;
        (!s.is_empty()).then_some(s)
    }
}

#[cfg(not(windows))]
impl Registry for RealRegistry {
    fn string(&self, _: Hive, _: &str, _: Option<&str>) -> Option<String> {
        None
    }
}
