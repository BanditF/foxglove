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

/// Control characters (Cc), every format character (Cf: bidi marks and controls, zero-width
/// characters, the interlinear annotation marks, tag characters and the rest), the line and
/// paragraph separators (Zl, Zp, which break "one line"), and characters that draw as nothing
/// although not Cf: the Hangul fillers, the combining grapheme joiner, the Khmer inherent
/// vowels, the Mongolian variation selectors and the musical formatting marks.
pub fn hidden(c: char) -> bool {
    let u = c as u32;
    c.is_control()
        || matches!(u,
            // Cf
            0x00AD | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2
            | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFEFF
            | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A | 0xE0000..=0xE007F
            // Zl, Zp
            | 0x2028 | 0x2029
            // Invisible, not Cf
            | 0x034F | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F | 0x3164 | 0xFFA0)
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

/// Limits of one block of engine text drawn as plain text (a diff side, a plan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    pub lines: usize,
    /// Characters per line; a longer line is cut with "…".
    pub line: usize,
    /// Characters in all.
    pub chars: usize,
}

/// A diff side or a plan: at most 400 lines (the hub's `diff` node cap), 400 characters a line
/// (where the hub cuts a diff line), 12,000 characters (under the hub's 16 KiB node text cap).
pub const BLOCK: Block = Block {
    lines: 400,
    line: 400,
    chars: 12_000,
};

/// Multi-line engine text as plain text, bounded: line ends made `\n` (`\r\n` and a lone `\r`
/// both end a line), a tab as four spaces, every other control character dropped, bidi and
/// invisible characters written out (as [`visible`] does: dropping those would hide what the
/// engine sent). A line past `max.line` characters ends in "…"; past `max.lines` lines or
/// `max.chars` characters the rest is left out and the last line says "…and N more lines.".
pub fn block(s: &str, max: Block) -> String {
    let text = s.replace("\r\n", "\n").replace('\r', "\n");
    let all: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<String> = Vec::new();
    let mut used = 0usize;
    for (i, raw) in all.iter().enumerate() {
        let line = plain_line(raw, max.line);
        let n = line.chars().count();
        if out.len() == max.lines || used + n > max.chars {
            let left = all.len() - i;
            let s = if left == 1 { "" } else { "s" };
            out.push(format!("…and {left} more line{s}."));
            break;
        }
        used += n;
        out.push(line);
    }
    out.join("\n")
}

/// One line of engine text as [`block`] draws it: a tab as four spaces, other control
/// characters (line ends too) dropped, bidi and invisible characters written out, cut at `max`
/// characters with "…".
pub fn plain_line(raw: &str, max: usize) -> String {
    let mut line = String::new();
    for c in raw.chars() {
        if c == '\t' {
            line.push_str("    ");
        } else if c.is_control() {
            // Dropped: no terminal codes, no form feeds, no bells.
        } else if hidden(c) {
            line.push_str(&format!("\\u{{{:04X}}}", c as u32));
        } else {
            line.push(c);
        }
    }
    if line.chars().count() > max {
        line = line.chars().take(max).collect::<String>() + "…";
    }
    line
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
        for c in [
            '\u{2028}',
            '\u{2029}',
            '\u{115F}',
            '\u{1160}',
            '\u{3164}',
            '\u{FFA0}',
            '\u{034F}',
            '\u{17B4}',
            '\u{180B}',
            '\u{1D173}',
            '\u{2066}',
            '\u{0600}',
            '\u{E0001}',
        ] {
            assert!(hidden(c), "{:04X}", c as u32);
        }
        assert_eq!(one_line("a\u{2028}b"), "a\\u{2028}b");
        for c in ['a', 'é', '漢', '\u{1F98A}', '\u{AC00}'] {
            assert!(!hidden(c));
        }
    }

    #[test]
    fn blocks_drop_controls_write_out_bidi_and_stay_bounded() {
        let b = block("a\r\nb\rc\u{1b}[31m\td\u{202E}e\u{7}", BLOCK);
        assert_eq!(b, "a\nb\nc[31m    d\\u{202E}e");
        let small = Block {
            lines: 2,
            line: 3,
            chars: 100,
        };
        assert_eq!(
            block("abcdef\nx\ny\nz", small),
            "abc…\nx\n…and 2 more lines."
        );
        let tight = Block {
            lines: 10,
            line: 10,
            chars: 4,
        };
        assert_eq!(block("ab\ncd\ne", tight), "ab\ncd\n…and 1 more line.");
        let long = "x\n".repeat(1000);
        let b = block(&long, BLOCK);
        assert_eq!(b.lines().count(), 401);
        assert!(b.ends_with("…and 601 more lines."), "{b:?}");
    }

    #[test]
    fn cuts_long_text() {
        assert_eq!(cut("abcdef", 10), "abcdef");
        assert_eq!(cut("abcdef", 2), "ab…and 4 more characters.");
    }
}
