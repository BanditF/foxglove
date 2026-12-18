//! Layered error codes: when something breaks under several layers, say which one it starts in.
//!
//! - The words are data: `docs/error-codes.toml`. [`Code`] is the same list for the source.
//! - A part [`raise`]s its code on the event that shows the failure and [`clear`]s it on the
//!   event that shows it works again. Each returns the log's line when something changed; the
//!   caller logs it. Nothing here polls, reads a device or writes a log.
//! - [`Board::resolve`] runs when someone reads (`health.read`, Copy diagnostics): it follows
//!   each code's `because` to the lower code that explains it.
//! - Details are short fixed words and numbers. Never a token, a ticket or a path.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, OnceLock};

/// Where a code is seen, the lowest layer first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    /// The keyboard link.
    Kbd,
    /// Foxglove.
    Fox,
    /// Hideout.
    Hub,
    /// An app in Hideout.
    Mod,
    /// A popup window.
    Pop,
}

impl Layer {
    pub fn id(self) -> &'static str {
        match self {
            Layer::Kbd => "KBD",
            Layer::Fox => "FOX",
            Layer::Hub => "HUB",
            Layer::Mod => "MOD",
            Layer::Pop => "POP",
        }
    }

    fn parse(s: &str) -> Option<Layer> {
        [Layer::Kbd, Layer::Fox, Layer::Hub, Layer::Mod, Layer::Pop]
            .into_iter()
            .find(|l| l.id() == s)
    }
}

macro_rules! codes {
    ($($name:ident = $id:literal,)*) => {
        /// Every code. A code keeps its meaning for good.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        pub enum Code {
            $($name,)*
        }

        impl Code {
            pub const ALL: &'static [Code] = &[$(Code::$name,)*];

            pub fn id(self) -> &'static str {
                match self {
                    $(Code::$name => $id,)*
                }
            }

            /// The variant's name, as the source writes it.
            pub fn name(self) -> &'static str {
                match self {
                    $(Code::$name => stringify!($name),)*
                }
            }
        }
    };
}

codes! {
    KbdRelay001 = "KBD-RELAY-001",
    FoxLamp001 = "FOX-LAMP-001",
    OutLamp002 = "OUT-LAMP-002",
    OutLamp003 = "OUT-LAMP-003",
    HubStart001 = "HUB-START-001",
    HubUi001 = "HUB-UI-001",
    PopDraw001 = "POP-DRAW-001",
    PopSkip001 = "POP-SKIP-001",
}

impl Code {
    pub fn parse(id: &str) -> Option<Code> {
        Code::ALL.iter().copied().find(|c| c.id() == id)
    }

    /// A cause outside our control (Windows, a driver, another device).
    pub fn outside(self) -> bool {
        self.id().starts_with("OUT-")
    }

    pub fn entry(self) -> &'static Entry {
        &registry()[&self]
    }
}

/// One code as `docs/error-codes.toml` has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The layer that owns the code; for an `OUT` code, the layer that saw it.
    pub layer: Layer,
    /// As designed, worth knowing: not a failure.
    pub note: bool,
    pub words: String,
    pub next: String,
}

const REGISTRY: &str = include_str!("../../../docs/error-codes.toml");

/// The registry's entries. The file is built in; a test keeps it whole.
fn parse_registry(text: &str) -> Result<BTreeMap<Code, Entry>, String> {
    let table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut out = BTreeMap::new();
    for (id, v) in &table {
        let code = Code::parse(id).ok_or_else(|| format!("{id}: not a code in the source"))?;
        let field = |k: &str| {
            v.get(k)
                .and_then(toml::Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| format!("{id}: no {k}"))
        };
        let layer = field("layer")?;
        let layer = Layer::parse(layer).ok_or_else(|| format!("{id}: layer {layer}"))?;
        if !code.outside() && !id.starts_with(layer.id()) {
            return Err(format!("{id}: its layer is not {}", layer.id()));
        }
        let note = match field("kind")? {
            "fault" => false,
            "note" => true,
            other => return Err(format!("{id}: kind {other}")),
        };
        out.insert(
            code,
            Entry {
                layer,
                note,
                words: field("words")?.to_string(),
                next: field("next")?.to_string(),
            },
        );
    }
    match Code::ALL.iter().find(|c| !out.contains_key(c)) {
        Some(c) => Err(format!("{}: not in the registry", c.id())),
        None => Ok(out),
    }
}

fn registry() -> &'static BTreeMap<Code, Entry> {
    static R: OnceLock<BTreeMap<Code, Entry>> = OnceLock::new();
    R.get_or_init(|| parse_registry(REGISTRY).expect("docs/error-codes.toml"))
}

/// What a layer checked and found bad.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Because {
    /// A lower layer's code explains this one.
    Code(Code),
    /// No code below it: the input that was bad.
    Input(&'static str),
}

impl Because {
    fn words(self) -> String {
        match self {
            Because::Code(c) => c.id().to_string(),
            Because::Input(name) => format!("input:{name}"),
        }
    }
}

/// A code whose failure was seen and whose recovery wasn't yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Active {
    pub code: Code,
    pub because: Because,
    pub detail: String,
}

impl Active {
    /// The log's line: one line of `key=value`.
    pub fn log_line(&self) -> String {
        format!(
            "code={} layer={} because={} detail=\"{}\"",
            self.code.id(),
            self.code.entry().layer.id(),
            self.because.words(),
            self.detail
        )
    }
}

/// A code nothing live explains, and the active codes that follow from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub root: Active,
    pub symptoms: Vec<Active>,
}

/// A word that must never reach a log or a report: a path, a secret's name, or a long run
/// of characters that could be one.
fn private(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    let path = word.contains('\\') || word.contains(":/") || word.starts_with('/');
    let named = ["token", "ticket", "secret", "password", "bearer"]
        .iter()
        .any(|w| lower.contains(w));
    let opaque = word.len() >= 24
        && word.chars().any(|c| c.is_ascii_digit())
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_+=.".contains(c));
    path || named || opaque
}

/// One line of text: no line breaks or quotes, and not long. Nothing from the first private
/// word on.
fn one_line(detail: &str) -> String {
    let mut words = Vec::new();
    for w in detail.split_whitespace() {
        if private(w) {
            words.push("(removed)");
            break;
        }
        words.push(w);
    }
    words
        .join(" ")
        .chars()
        .map(|c| match c {
            '"' => '\'',
            c if c.is_control() => ' ',
            c => c,
        })
        .take(200)
        .collect()
}

/// The active codes of one process.
#[derive(Clone, Debug, Default)]
pub struct Board(Vec<Active>);

impl Board {
    pub const fn new() -> Board {
        Board(Vec::new())
    }

    /// A failure event. The log's line when the code wasn't active or what explains it changed;
    /// `None` for a repeat (the newest detail is kept).
    pub fn raise(&mut self, code: Code, because: Because, detail: &str) -> Option<String> {
        let now = Active {
            code,
            because,
            detail: one_line(detail),
        };
        let line = now.log_line();
        match self.0.iter_mut().find(|a| a.code == code) {
            Some(a) => {
                let same = a.because == because;
                *a = now;
                (!same).then_some(line)
            }
            None => {
                self.0.push(now);
                Some(line)
            }
        }
    }

    /// A recovery event. The log's line when the code was active.
    pub fn clear(&mut self, code: Code) -> Option<String> {
        let before = self.0.len();
        self.0.retain(|a| a.code != code);
        (self.0.len() != before).then(|| {
            format!(
                "code={} layer={} cleared=yes",
                code.id(),
                code.entry().layer.id()
            )
        })
    }

    pub fn is_active(&self, code: Code) -> bool {
        self.0.iter().any(|a| a.code == code)
    }

    /// The active codes with no live `because`, the lowest layer first, each with what follows
    /// from it. Codes that only explain each other are each listed on their own.
    pub fn resolve(&self) -> Vec<Found> {
        let order = |a: &Active| (a.code.entry().note, a.code.entry().layer, a.code);
        let mut all: Vec<&Active> = self.0.iter().collect();
        all.sort_by_key(|a| order(a));
        // The code at the bottom of `a`'s chain; `a`'s own for a chain that runs in a circle.
        let root_of = |a: &Active| {
            let mut at = a;
            for _ in 0..=all.len() {
                let Because::Code(under) = at.because else {
                    return at.code;
                };
                match all.iter().find(|x| x.code == under) {
                    Some(x) => at = x,
                    None => return at.code,
                }
            }
            a.code
        };
        all.iter()
            .filter(|a| root_of(a) == a.code)
            .map(|root| Found {
                root: (*root).clone(),
                symptoms: all
                    .iter()
                    .filter(|a| a.code != root.code && root_of(a) == root.code)
                    .map(|a| (*a).clone())
                    .collect(),
            })
            .collect()
    }

    /// What diagnostics print: the words first, the code last. Empty with nothing active.
    pub fn report_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for f in self.resolve() {
            let e = f.root.code.entry();
            let lead = match (e.note, f.root.code.outside(), f.symptoms.is_empty()) {
                (true, ..) => "Note",
                (false, true, _) => "Cause outside our control",
                (false, false, false) => "Starts here",
                (false, false, true) => "Problem",
            };
            out.push(format!(
                "{lead}: {} {} [{}; {}]",
                e.words,
                e.next,
                f.root.code.id(),
                f.root.detail
            ));
            for s in &f.symptoms {
                out.push(format!(
                    "  Follows from it: {} [{}; {}]",
                    s.code.entry().words,
                    s.code.id(),
                    s.detail
                ));
            }
        }
        out
    }
}

static BOARD: Mutex<Board> = Mutex::new(Board::new());

fn board() -> MutexGuard<'static, Board> {
    BOARD.lock().unwrap_or_else(|e| e.into_inner())
}

/// [`Board::raise`] on this process's board.
pub fn raise(code: Code, because: Because, detail: &str) -> Option<String> {
    board().raise(code, because, detail)
}

/// [`Board::clear`] on this process's board.
pub fn clear(code: Code) -> Option<String> {
    board().clear(code)
}

pub fn is_active(code: Code) -> bool {
    board().is_active(code)
}

/// [`Board::report_lines`] of this process's board.
pub fn report_lines() -> Vec<String> {
    board().report_lines()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    #[test]
    fn a_stack_is_reported_at_its_lowest_layer() {
        let mut b = Board::new();
        b.raise(
            Code::PopDraw001,
            Because::Code(Code::FoxLamp001),
            "popup knob",
        );
        b.raise(
            Code::FoxLamp001,
            Because::Code(Code::KbdRelay001),
            "opening",
        );
        b.raise(Code::KbdRelay001, Because::Input("right_half"), "no reply");
        let found = b.resolve();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].root.code, Code::KbdRelay001);
        let symptoms: Vec<Code> = found[0].symptoms.iter().map(|a| a.code).collect();
        assert_eq!(symptoms, [Code::FoxLamp001, Code::PopDraw001]);
        let lines = b.report_lines();
        assert!(
            lines[0].starts_with("Starts here: Requests to the right half"),
            "{lines:?}"
        );
        assert!(lines[0].ends_with("[KBD-RELAY-001; no reply]"), "{lines:?}");
        assert!(lines[1].contains("[FOX-LAMP-001; opening]"), "{lines:?}");
        assert!(lines[2].contains("[POP-DRAW-001; popup knob]"), "{lines:?}");
        // The root recovers: what it explained now stands at its own lowest code.
        b.clear(Code::KbdRelay001);
        assert_eq!(b.resolve()[0].root.code, Code::FoxLamp001);
    }

    #[test]
    fn unrelated_codes_are_listed_lowest_layer_first_and_notes_last() {
        let mut b = Board::new();
        b.raise(Code::PopSkip001, Because::Input("away"), "");
        b.raise(Code::PopDraw001, Because::Input("window"), "");
        b.raise(Code::OutLamp002, Because::Input("windows"), "");
        let roots: Vec<Code> = b.resolve().iter().map(|f| f.root.code).collect();
        assert_eq!(
            roots,
            [Code::OutLamp002, Code::PopDraw001, Code::PopSkip001]
        );
        let lines = b.report_lines();
        assert!(lines[0].starts_with("Cause outside our control: Windows refused"));
        assert!(lines[1].starts_with("Problem: "));
        assert!(lines[2].starts_with("Note: "));
    }

    #[test]
    fn codes_in_a_circle_are_still_listed() {
        let mut b = Board::new();
        b.raise(Code::FoxLamp001, Because::Code(Code::PopDraw001), "");
        b.raise(Code::PopDraw001, Because::Code(Code::FoxLamp001), "");
        assert_eq!(b.resolve().len(), 2);
    }

    #[test]
    fn a_log_line_is_one_line_and_is_given_once() {
        let mut b = Board::new();
        let line = b.raise(
            Code::OutLamp002,
            Because::Input("windows"),
            "two\nlines \"quoted\"",
        );
        assert_eq!(
            line.as_deref(),
            Some("code=OUT-LAMP-002 layer=FOX because=input:windows detail=\"two lines 'quoted'\"")
        );
        assert_eq!(
            b.raise(Code::OutLamp002, Because::Input("windows"), "again"),
            None
        );
        assert_eq!(
            b.clear(Code::OutLamp002).as_deref(),
            Some("code=OUT-LAMP-002 layer=FOX cleared=yes")
        );
        assert_eq!(b.clear(Code::OutLamp002), None);
        assert!(b.report_lines().is_empty());
    }

    #[test]
    fn a_detail_never_carries_a_secret_or_a_path() {
        for (given, kept) in [
            (
                r"open of C:\Users\Some Name\AppData\x failed",
                "open of (removed)",
            ),
            ("sent pairing token abc123", "sent pairing (removed)"),
            ("ticket=Zm9vYmFy refused", "(removed)"),
            ("got 0123456789abcdef0123456789abcdef", "got (removed)"),
            ("file:///c:/users/name", "(removed)"),
            ("Windows said 0x80070490", "Windows said 0x80070490"),
        ] {
            let mut b = Board::new();
            b.raise(Code::OutLamp002, Because::Input("windows"), given);
            assert_eq!(b.resolve()[0].root.detail, kept, "{given}");
        }
    }

    /// Every `.rs` file under `dir`.
    fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).expect("a source folder") {
            let p = e.expect("an entry").path();
            if p.is_dir() {
                sources(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// Every `LAYER-AREA-NNN` in `text`.
    fn code_ids(text: &str) -> Vec<&str> {
        let mut out = Vec::new();
        for prefix in ["KBD-", "FOX-", "HUB-", "MOD-", "POP-", "OUT-"] {
            for (at, _) in text.match_indices(prefix) {
                let rest = &text.as_bytes()[at + prefix.len()..];
                let area = rest.iter().take_while(|c| c.is_ascii_uppercase()).count();
                let number = rest.get(area + 1..area + 4);
                if area > 0
                    && rest.get(area) == Some(&b'-')
                    && number.is_some_and(|n| n.iter().all(u8::is_ascii_digit))
                {
                    out.push(&text[at..at + prefix.len() + area + 4]);
                }
            }
        }
        out
    }

    #[test]
    fn the_registry_and_the_source_name_the_same_codes() {
        // Both ways between the file and `Code`.
        let registry = parse_registry(REGISTRY).expect("docs/error-codes.toml");
        assert_eq!(registry.len(), Code::ALL.len());
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = Vec::new();
        sources(&root.join("app/src"), &mut files);
        for c in std::fs::read_dir(root.join("crates")).expect("crates") {
            let src = c.expect("a crate").path().join("src");
            if src.is_dir() {
                sources(&src, &mut files);
            }
        }
        let own = Path::new("hideout-diag").join("src").join("lib.rs");
        let mut text = String::new();
        for f in files.iter().filter(|f| !f.ends_with(&own)) {
            let s = std::fs::read_to_string(f).expect("source");
            // A code written out anywhere must be in the registry.
            for id in code_ids(&s) {
                assert!(Code::parse(id).is_some(), "{}: {id}", f.display());
            }
            text.push_str(&s);
        }
        // A code in the registry must have a place in the source that reports it.
        for c in Code::ALL {
            let used = format!("Code::{}", c.name());
            assert!(text.contains(&used), "{} is reported nowhere", c.id());
        }
    }

    /// Logs, reports and the local API carry these: a code is added at the end of this list,
    /// never renamed or renumbered.
    #[test]
    fn the_code_ids_are_fixed() {
        let ids: Vec<&str> = Code::ALL.iter().map(|c| c.id()).collect();
        assert_eq!(
            ids,
            [
                "KBD-RELAY-001",
                "FOX-LAMP-001",
                "OUT-LAMP-002",
                "OUT-LAMP-003",
                "HUB-START-001",
                "HUB-UI-001",
                "POP-DRAW-001",
                "POP-SKIP-001",
            ]
        );
    }

    #[test]
    fn a_registry_that_does_not_match_is_refused() {
        let extra = format!("{REGISTRY}\n[FOX-NONE-999]\nlayer = \"FOX\"\n");
        assert!(parse_registry(&extra).is_err());
        assert!(parse_registry("").is_err());
        assert_eq!(code_ids("x FOX-NONE-999, FOX- y"), ["FOX-NONE-999"]);
    }

    #[test]
    fn every_entry_says_what_to_do_in_plain_words() {
        for c in Code::ALL {
            let e = c.entry();
            let said = format!("{} {}", e.words, e.next).to_lowercase();
            assert!(
                e.next.ends_with('.') && e.words.ends_with('.'),
                "{}",
                c.id()
            );
            for banned in ["module", "hash", "grant", "lamparray"] {
                assert!(!said.contains(banned), "{}: {banned}", c.id());
            }
        }
    }
}
