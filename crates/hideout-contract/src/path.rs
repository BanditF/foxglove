// SPDX-License-Identifier: MIT
//! Windows paths compared as text. Nothing here reads a disk: a caller that needs links and short
//! names resolved does that first.

/// `\\?\C:\x` becomes `C:\x`, `\\?\UNC\h\s` becomes `\\h\s`.
pub fn strip_verbatim(p: &str) -> String {
    if let Some(rest) = p.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = p.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        p.to_string()
    }
}

/// Whether `path` is strictly inside `folder`, compared by whole components (case folded, either
/// slash). `C:\Dev` does not contain `C:\Dev2\x.exe`, and a folder does not contain itself.
pub fn path_within(folder: &str, path: &str) -> bool {
    let norm = |p: &str| strip_verbatim(p).replace('/', "\\").to_lowercase();
    let f = norm(folder);
    let f = f.trim_end_matches('\\');
    let p = norm(path);
    !f.is_empty() && p.len() > f.len() + 1 && p.starts_with(f) && p.as_bytes()[f.len()] == b'\\'
}
