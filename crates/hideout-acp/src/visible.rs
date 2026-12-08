//! Engine text is untrusted: titles, paths, commands and diffs are shown as text only, with
//! control, direction and invisible characters written out so what the user reads is what the
//! engine sent (plan §2.4). Written from the rule, not ported.

/// `s` with every control, bidi and invisible character written as `\u{XXXX}` (and `\n`, `\t`
/// as themselves when `keep_lines` is on).
pub fn visible(s: &str, keep_lines: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if keep_lines && (c == '\n' || c == '\t') {
            out.push(c);
        } else if hidden(c) {
            out.push_str(&format!("\\u{{{:04X}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// One line: no line breaks either.
pub fn one_line(s: &str) -> String {
    visible(s, false)
}

/// Control characters, bidi marks and controls, zero-width and invisible characters, the
/// interlinear annotation marks and tag characters.
pub fn hidden(c: char) -> bool {
    let u = c as u32;
    c.is_control()
        || matches!(u,
            0x00AD | 0x061C | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064
            | 0x2066..=0x2069 | 0xFEFF | 0xFFF9..=0xFFFB | 0xE0000..=0xE007F)
}

/// `s` cut to `max` characters, with "…and N more characters." when cut (the command card).
pub fn cut(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max).collect();
    format!("{head}…and {} more characters.", n - max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_out_hidden_characters() {
        assert_eq!(one_line("a\u{202E}b"), "a\\u{202E}b");
        assert_eq!(one_line("x\ny"), "x\\u{000A}y");
        assert_eq!(visible("x\ny\u{1b}", true), "x\ny\\u{001B}");
        assert_eq!(one_line("tag\u{E0041}"), "tag\\u{E0041}");
        assert_eq!(one_line("plain é"), "plain é");
    }

    #[test]
    fn cuts_long_text() {
        assert_eq!(cut("abcdef", 10), "abcdef");
        assert_eq!(cut("abcdef", 2), "ab…and 4 more characters.");
    }
}
