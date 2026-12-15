// SPDX-License-Identifier: MIT
//! Windows paths compared as text. Nothing here reads a disk: a caller that needs links and short
//! names resolved does that first.

/// `\\?\C:\x` becomes `C:\x`, `\\?\UNC\h\s` becomes `\\h\s` (the prefix in any case, so a
/// path that was lower-cased first still cleans). This is the one place that drops the verbatim
/// prefix: callers use it instead of a hand-rolled `strip_prefix`, which misses the `UNC` form.
/// Device paths (`\\.\pipe\x`), `\\?\Volume{..}` forms, clean paths and anything that is not a
/// Windows path come back as they are, apart from `\\?\` itself being dropped.
pub fn strip_verbatim(p: &str) -> String {
    if let Some(rest) = p.get(8..).filter(|_| {
        p.get(..8)
            .is_some_and(|h| h.eq_ignore_ascii_case(r"\\?\UNC\"))
    }) {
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

#[cfg(test)]
mod tests {
    use super::strip_verbatim;

    #[test]
    fn strip_verbatim_table() {
        for (input, want) in [
            (r"\\?\C:\x\y.exe", r"C:\x\y.exe"),
            (r"\\?\c:\", r"c:\"),
            (r"\\?\UNC\server\share\f.txt", r"\\server\share\f.txt"),
            (r"\\?\UNC\h\s", r"\\h\s"),
            (r"\\?\unc\server\share", r"\\server\share"),
            (r"\\?\Volume{0000-1111}\f", r"Volume{0000-1111}\f"),
            // Device paths and plain network paths have no verbatim prefix: unchanged.
            (r"\\.\pipe\x", r"\\.\pipe\x"),
            (r"\\server\share\f", r"\\server\share\f"),
            // Already clean.
            (r"C:\x", r"C:\x"),
            ("C:/x/y", "C:/x/y"),
            // Not Windows-looking at all, including short and multi-byte text.
            ("/usr/bin/env", "/usr/bin/env"),
            ("relative/path", "relative/path"),
            ("", ""),
            (r"\\?\", ""),
            (r"\\?\UNC", "UNC"),
            (
                "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}",
                "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}",
            ),
        ] {
            assert_eq!(strip_verbatim(input), want, "{input}");
        }
    }
}
