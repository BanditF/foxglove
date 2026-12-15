// SPDX-License-Identifier: MIT
//! Windows paths compared as text. Nothing here reads a disk: a caller that needs links and short
//! names resolved does that first.

/// `\\?\C:\x` becomes `C:\x`, `\\?\UNC\h\s` becomes `\\h\s` (the `UNC` in any case, so a path
/// that was lower-cased first still cleans). This is the one place that drops the verbatim
/// prefix: callers use it instead of a hand-rolled `strip_prefix`, which misses the `UNC` form.
/// Only those two forms are stripped. Every other input comes back unchanged (clean paths,
/// device paths such as `\\.\pipe\x`, `\\?\Volume{..}\`, `\\?\GLOBALROOT\..`, a doubled
/// prefix, anything that is not a Windows path), so a device-ish path never turns into a string
/// that reads as a relative path.
pub fn strip_verbatim(p: &str) -> String {
    if let Some(head) = p.get(..8) {
        if head.eq_ignore_ascii_case(r"\\?\UNC\") {
            return format!(r"\\{}", &p[8..]);
        }
    }
    if let Some(rest) = p.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            return rest.to_string();
        }
    }
    p.to_string()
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
            (r"\\?\Unc\server\share", r"\\server\share"),
            (r"\\?\UNC\\h\s", r"\\\h\s"),
            (r"\\?\Volume{0000-1111}\f", r"\\?\Volume{0000-1111}\f"),
            (r"\\?\GLOBALROOT\Device\x", r"\\?\GLOBALROOT\Device\x"),
            (r"\\?\", r"\\?\"),
            (r"\\?\UNC", r"\\?\UNC"),
            (r"\\?\1:\x", r"\\?\1:\x"),
            (r"\\?\C", r"\\?\C"),
            (r"\\?\\\?\C:\x", r"\\?\\\?\C:\x"),
            (r"\\.\pipe\x", r"\\.\pipe\x"),
            (r"\\.\C:\x", r"\\.\C:\x"),
            (r"\\server\share\f", r"\\server\share\f"),
            (r"C:\x", r"C:\x"),
            (r"\\?\C:", "C:"),
            ("C:/x/y", "C:/x/y"),
            ("/usr/bin/env", "/usr/bin/env"),
            ("relative/path", "relative/path"),
            ("", ""),
            (
                "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}",
                "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}",
            ),
        ] {
            assert_eq!(strip_verbatim(input), want, "{input}");
        }
    }
}
