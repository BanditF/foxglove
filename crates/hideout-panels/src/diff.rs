// SPDX-License-Identifier: MIT
//! The `diff` node (§5.2, v1.34): lines of a change, in mono, each one line high. A `+` or `−`
//! gutter says what the colour says. The text comes from files, so nothing in it is drawn as
//! itself when it could hide or reorder what is read: it shows as an escape.

use egui::text::{LayoutJob, TextWrapping};
use egui::{Color32, FontId, RichText, Sense, TextStyle, Ui, Vec2, WidgetInfo, WidgetType};
use hideout_contract::module::{clean_line, hidden_in_name};
use hideout_contract::panel::DIFF_LINES;
use serde_json::{Map, Value};

/// The most characters of one line that are drawn; a longer one is cut with "…".
pub const LINE_CHARS: usize = 400;
/// What a tab draws as.
const TAB: &str = "    ";

/// Whether `c` is a character a diff never draws as itself: a control, format or bidi character,
/// a line or paragraph separator, or a space that isn't the plain one.
fn escaped(c: char) -> bool {
    hidden_in_name(c)
        || (c != ' ' && c.is_whitespace())
        || matches!(c,
            '\u{034F}' | '\u{0600}'..='\u{0605}' | '\u{06DD}' | '\u{070F}' | '\u{0890}'..='\u{0891}'
            | '\u{08E2}' | '\u{115F}'..='\u{1160}' | '\u{17B4}'..='\u{17B5}' | '\u{180B}'..='\u{180F}'
            | '\u{206A}'..='\u{206F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFF8}' | '\u{110BD}' | '\u{110CD}' | '\u{13430}'..='\u{1345F}'
            | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}' | '\u{E0000}'..='\u{E0FFF}')
}

/// One line as it is drawn: tabs as spaces, hidden characters as `⟨U+202E⟩`, and at most
/// [`LINE_CHARS`] characters, the last one "…" when cut.
pub fn visible(text: &str) -> String {
    let mut out = String::new();
    let mut count = 0;
    for c in text.chars() {
        let piece = match c {
            '\t' => TAB.to_string(),
            c if escaped(c) => format!("\u{27e8}U+{:04X}\u{27e9}", u32::from(c)),
            c => c.to_string(),
        };
        let long = piece.chars().count();
        if count + long > LINE_CHARS {
            while count > LINE_CHARS - 1 {
                out.pop();
                count -= 1;
            }
            out.push('\u{2026}');
            return out;
        }
        count += long;
        out.push_str(&piece);
    }
    out
}

/// A line's kind (§5.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Add,
    Del,
    Same,
    Gap,
}

fn lines(p: &Map<String, Value>) -> Vec<(Kind, String)> {
    let list = p.get("lines").and_then(Value::as_array);
    list.into_iter()
        .flatten()
        .take(DIFF_LINES)
        .filter_map(|l| {
            let kind = match l.get(0)?.as_str()? {
                "add" => Kind::Add,
                "del" => Kind::Del,
                "same" => Kind::Same,
                "gap" => Kind::Gap,
                _ => return None,
            };
            Some((kind, visible(l.get(1)?.as_str()?)))
        })
        .collect()
}

/// The header over the lines before the first gap, from `start`: their numbers in the new file,
/// or in the old one when they are only taken out.
fn header(p: &Map<String, Value>, lines: &[(Kind, String)]) -> Option<String> {
    let start = p.get("start")?.as_array()?;
    let (old, new) = (start.first()?.as_u64()?, start.get(1)?.as_u64()?);
    let run = lines.iter().take_while(|(k, _)| *k != Kind::Gap);
    let count = |not: Kind| run.clone().filter(|(k, _)| *k != not).count() as u64;
    let (first, many) = match count(Kind::Del) {
        0 => (old, count(Kind::Add)),
        many => (new, many),
    };
    let first = first.max(1);
    match many {
        0 => None,
        1 => Some(format!("line {first}")),
        n => Some(format!("lines {first} to {}", first + n - 1)),
    }
}

/// The fill behind an added or a removed line, and the text on it (at least 4.5:1).
pub fn colors(kind_added: bool, dark: bool) -> (Color32, Color32) {
    let text = if dark {
        Color32::from_rgb(236, 236, 236)
    } else {
        Color32::from_rgb(24, 24, 24)
    };
    let fill = match (kind_added, dark) {
        (true, true) => Color32::from_rgb(25, 66, 40),
        (false, true) => Color32::from_rgb(86, 34, 38),
        (true, false) => Color32::from_rgb(216, 242, 221),
        (false, false) => Color32::from_rgb(253, 224, 224),
    };
    (fill, text)
}

/// Draws one line, a single row however long. `said` is what a screen reader hears.
fn line(ui: &mut Ui, font: &FontId, gutter: &str, text: &str, said: &str, kind: Kind) {
    let v = ui.visuals();
    let (fill, color) = match kind {
        Kind::Add | Kind::Del => {
            let (fill, text) = colors(kind == Kind::Add, v.dark_mode);
            (Some(fill), text)
        }
        Kind::Same => (None, v.text_color()),
        Kind::Gap => (None, v.weak_text_color()),
    };
    let width = ui.available_width();
    let mut job = LayoutJob::simple_singleline(format!("{gutter} {text}"), font.clone(), color);
    job.wrap = TextWrapping {
        max_width: width,
        max_rows: 1,
        break_anywhere: true,
        ..Default::default()
    };
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let height = galley
        .size()
        .y
        .max(ui.text_style_height(&TextStyle::Monospace));
    let (rect, r) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let enabled = ui.is_enabled();
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Label, enabled, said));
    if ui.is_rect_visible(rect) {
        if let Some(fill) = fill {
            ui.painter().rect_filled(rect, 0.0, fill);
        }
        ui.painter().galley(rect.min, galley, color);
    }
}

/// Draws a `diff` node.
pub(crate) fn draw(ui: &mut Ui, p: &Map<String, Value>) {
    let lines = lines(p);
    let name = p
        .get("name")
        .and_then(Value::as_str)
        .and_then(|n| clean_line(n, 120));
    let font = TextStyle::Monospace.resolve(ui.style());
    let r = ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if let Some(words) = header(p, &lines) {
            ui.label(RichText::new(words).monospace().weak());
        }
        for (kind, text) in &lines {
            let (gutter, read) = match kind {
                Kind::Add => ("+", "added"),
                Kind::Del => ("\u{2212}", "removed"),
                Kind::Same => (" ", "unchanged"),
                Kind::Gap => (" ", ""),
            };
            let (text, said) = match kind {
                Kind::Gap if text.is_empty() => ("\u{2026}".to_string(), "lines left out".into()),
                Kind::Gap => (text.clone(), text.clone()),
                _ => (text.clone(), format!("{read}: {text}")),
            };
            line(ui, &font, gutter, &text, &said, *kind);
        }
    });
    if let Some(name) = name {
        ui.ctx().accesskit_node_builder(r.response.id, |a| {
            a.set_role(egui::accesskit::Role::Group);
            a.set_label(name);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_line_shows_what_it_holds() {
        assert_eq!(visible("a\tb"), "a    b");
        assert_eq!(
            visible("x\u{202e}\u{200b}\r\u{a0}y"),
            "x\u{27e8}U+202E\u{27e9}\u{27e8}U+200B\u{27e9}\u{27e8}U+000D\u{27e9}\u{27e8}U+00A0\u{27e9}y"
        );
        let cut = visible(&"y".repeat(LINE_CHARS + 20));
        assert_eq!(cut.chars().count(), LINE_CHARS);
        assert!(cut.ends_with('\u{2026}'));
        assert_eq!(visible(&"y".repeat(LINE_CHARS)).chars().count(), LINE_CHARS);
        // A tab or an escape is never cut in half.
        let tabbed = visible(&format!("{}\tz", "y".repeat(LINE_CHARS - 2)));
        assert!(tabbed.chars().count() <= LINE_CHARS && tabbed.ends_with('\u{2026}'));
    }

    #[test]
    fn the_header_counts_the_lines_before_a_gap() {
        let of = |v: Value| {
            let p = v.as_object().unwrap().clone();
            header(&p, &lines(&p))
        };
        let hunk = json!([["same", "a"], ["del", "b"], ["add", "c"], ["add", "d"]]);
        assert_eq!(
            of(json!({"start": [40, 41], "lines": hunk})).as_deref(),
            Some("lines 41 to 43")
        );
        let gone = json!([["del", "b"], ["gap", ""], ["add", "c"]]);
        assert_eq!(
            of(json!({"start": [7, 6], "lines": gone})).as_deref(),
            Some("line 7")
        );
        assert_eq!(of(json!({"lines": [["add", "c"]]})), None);
    }

    #[test]
    fn text_on_a_changed_line_has_4_5_contrast() {
        for (added, dark) in [(true, true), (false, true), (true, false), (false, false)] {
            let (fill, text) = colors(added, dark);
            assert!(crate::render::contrast(text, fill) >= 4.5);
        }
    }
}
