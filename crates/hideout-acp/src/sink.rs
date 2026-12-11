//! The one choke point for what an engine sends back (W3-4d, plan 6.6).
//!
//! Every [`EngineEvent`] the engine's connection makes goes through [`Sink::send`] before it
//! reaches the app (the page, the conversation file, the logs): assistant text, thoughts, tool
//! titles, content, raw input and output, plans, commands, titles, cards, stop reasons. Nothing
//! else holds the events' sender, so nothing bypasses it.
//!
//! What is hidden is shape-based, like the error mask ([`crate::env::mask_secrets`]) but
//! narrower, because it runs on ordinary output too: a word that holds the `sk-ant-` family
//! stem (any case, `%2D` for the hyphens, zero-width characters inside) followed by at least
//! [`MIN_AFTER`] more characters is replaced as a whole by `[hidden]`. Long hex ids, hashes and
//! paths are left alone, and so are the words `sk-ant` and `task-ant` in prose.
//!
//! Text arrives in chunks, and a key can be split across them. Each text stream (the assistant's
//! text, the thoughts, a replayed user message: one per session and kind) holds back only the
//! end of the text that could still turn into a key: the characters from where a key stem
//! (`sk-ant-`) could begin, so the verdict sees the whole word. Ordinary text holds nothing back
//! (a chunk ending in "thinking" or a space goes out whole); a chunk ending in `s` holds that
//! one character, in `sk-ant` six, and a stem with fewer than [`MIN_AFTER`] characters after it
//! about ten, for the next chunk or the stream's end. Nothing more than [`HOLD`] characters is
//! ever held (a hard cap). The stream's end (the turn ending, Stop, an error, the engine ending,
//! the end of a session load) flushes it at once, masked. Text is never reordered: before any
//! other kind of item, card or turn end, the held text of that session goes out first.

use crate::client::EngineEvent;
use crate::model::TurnEnd;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};

/// What a hidden word is replaced with (the same placeholder as the error mask).
pub const HIDDEN: &str = "[hidden]";

/// The hard cap on what a stream holds back (only text stuffed with invisible characters gets
/// near it). Past it the oldest is let out, up to the last [`KEEP`] characters.
pub const HOLD: usize = 64;
const KEEP: usize = 32;

/// How many characters must follow `sk-ant-` for a word to count as a key. A real key has
/// about ninety; four keeps "sk-ant-api" in prose and hides `sk-ant-api0` and up.
pub const MIN_AFTER: usize = 4;

/// Characters that draw as nothing (the draw's own set, [`crate::visible::hidden`]): ignored
/// inside a word, so a key with one in it is still one key. Line breaks and other control
/// characters are not (they end a word).
fn zero_width(c: char) -> bool {
    crate::visible::hidden(c) && !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}')
}

fn in_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '%') || zero_width(c)
}

/// Whether `word` is key-shaped: the stem, then at least [`MIN_AFTER`] more characters.
fn key_shaped(word: &str) -> bool {
    let mut s: String = word
        .chars()
        .filter(|c| !zero_width(*c))
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if s.contains("%2d") {
        s = s.replace("%2d", "-");
    }
    s.find("sk-ant-")
        .is_some_and(|i| s[i + "sk-ant-".len()..].chars().count() >= MIN_AFTER)
}

/// One text stream: the word it is inside, held back, and whether the current word was hidden
/// already (its rest is dropped).
#[derive(Default)]
struct Stream {
    pending: String,
    swallow: bool,
}

const STEM: &str = "sk-ant-";

/// Where the part of `pending` that could still become a key begins (a byte index; the length
/// when nothing could): a stem with too little after it, or the longest end of the text that
/// is the start of the stem (`s`, `sk`, `sk-`...), a `%` or `%2` that could become the `-`
/// of an encoded stem counted. Characters `%2D` count as the hyphen they stand for.
fn hold_from(pending: &str) -> usize {
    let (body, partial) = match pending.len() {
        n if pending.ends_with("%2") => (&pending[..n - 2], Some(n - 2)),
        n if pending.ends_with('%') => (&pending[..n - 1], Some(n - 1)),
        _ => (pending, None),
    };
    // The text as the stem is read from it: lowercase, zero-width characters gone, `%2D` a
    // hyphen; each character with the byte index it began at.
    let mut norm = String::new();
    let mut at: Vec<usize> = Vec::new();
    let mut chars = body.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if zero_width(c) {
            continue;
        }
        // `get`, never a slice: the two bytes after `%` can be the start of a wider character.
        if c == '%'
            && body
                .get(i + 1..i + 3)
                .is_some_and(|s| s.eq_ignore_ascii_case("2d"))
        {
            chars.next();
            chars.next();
            norm.push('-');
        } else {
            norm.push(c.to_ascii_lowercase());
        }
        at.push(i);
    }
    let from_text = if let Some(i) = norm.find(STEM) {
        Some(at[i])
    } else {
        (1..STEM.len())
            .rev()
            .find(|n| norm.ends_with(&STEM[..*n]))
            .map(|n| at[norm.len() - n])
    };
    match (from_text, partial) {
        (Some(a), Some(b)) => a.min(b),
        (a, b) => a.or(b).unwrap_or(pending.len()),
    }
}

impl Stream {
    fn push(&mut self, text: &str, out: &mut String) {
        for c in text.chars() {
            if !in_word(c) {
                self.finish(out);
                out.push(c);
                continue;
            }
            if self.swallow {
                continue;
            }
            self.pending.push(c);
            if key_shaped(&self.pending) {
                out.push_str(HIDDEN);
                self.pending.clear();
                self.swallow = true;
            } else if self.pending.chars().count() > HOLD {
                let cut = self
                    .pending
                    .char_indices()
                    .rev()
                    .nth(KEEP - 1)
                    .map_or(0, |(i, _)| i);
                out.push_str(&self.pending[..cut]);
                self.pending.drain(..cut);
            }
        }
        // The chunk ends: what can't be the start of a key goes out now.
        let keep = hold_from(&self.pending);
        out.push_str(&self.pending[..keep]);
        self.pending.drain(..keep);
    }

    /// The word ends (a break, or the end of the stream): what is held goes out.
    fn finish(&mut self, out: &mut String) {
        out.push_str(&self.pending);
        self.pending.clear();
        self.swallow = false;
    }

    fn held(&self) -> usize {
        self.pending.chars().count()
    }
}

#[cfg(test)]
thread_local! {
    /// Makes `mask_text` panic, to test that a failure there can't take the connection down.
    static BREAK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `text` as a whole, masked (a title, a path, a tool's output: not a stream).
pub fn mask_text(text: &str) -> String {
    #[cfg(test)]
    if BREAK.with(std::cell::Cell::get) {
        panic!("test: masking broke");
    }
    let mut out = String::with_capacity(text.len());
    let mut s = Stream::default();
    s.push(text, &mut out);
    s.finish(&mut out);
    out
}

/// Masks every string in `v`, keys of objects too.
pub fn mask_value(v: &mut Value) {
    walk(v, false);
}

/// [`mask_value`] for a request's or an answer's own body: its top-level `sessionId` (our own
/// id) is left as it is; one deeper in is the engine's text and is masked.
pub fn mask_params(v: &mut Value) {
    walk(v, true);
}

fn walk(v: &mut Value, top: bool) {
    match v {
        Value::String(s) => {
            if s.chars().any(in_word) {
                *s = mask_text(s);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| walk(x, false)),
        Value::Object(m) => {
            let old = std::mem::take(m);
            for (k, mut x) in old {
                if !(top && k == "sessionId") {
                    walk(&mut x, false);
                }
                m.insert(mask_text(&k), x);
            }
        }
        _ => {}
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Agent,
    Thought,
    User,
}

impl Kind {
    fn of(update: &Value) -> Option<Kind> {
        let text = update
            .pointer("/content/text")
            .is_some_and(Value::is_string)
            && update.pointer("/content/type").and_then(Value::as_str) == Some("text");
        match update.get("sessionUpdate").and_then(Value::as_str)? {
            _ if !text => None,
            "agent_message_chunk" => Some(Kind::Agent),
            "agent_thought_chunk" => Some(Kind::Thought),
            "user_message_chunk" => Some(Kind::User),
            _ => None,
        }
    }
}

/// A session's open text stream, with the last chunk's other fields (a flush reuses them).
struct Open {
    kind: Kind,
    stream: Stream,
    template: Value,
}

#[derive(Default)]
struct Guard {
    open: HashMap<String, Open>,
}

impl Guard {
    /// The held text of `session` as an update, if any; the stream is closed.
    fn flush(&mut self, session: &str, out: &mut Vec<EngineEvent>) {
        let Some(mut o) = self.open.remove(session) else {
            return;
        };
        let mut tail = String::new();
        o.stream.finish(&mut tail);
        if !tail.is_empty() {
            o.template["content"]["text"] = Value::String(tail);
            out.push(EngineEvent::Update {
                session: session.to_string(),
                update: o.template,
            });
        }
    }

    fn flush_all(&mut self, out: &mut Vec<EngineEvent>) {
        let mut all: Vec<String> = self.open.keys().cloned().collect();
        all.sort();
        for s in all {
            self.flush(&s, out);
        }
    }

    fn update(&mut self, session: String, mut update: Value, out: &mut Vec<EngineEvent>) {
        let Some(kind) = Kind::of(&update) else {
            // Usage figures carry no text and may fall between two chunks of a word.
            if update.get("sessionUpdate").and_then(Value::as_str) != Some("usage_update") {
                self.flush(&session, out);
            }
            mask_value(&mut update);
            out.push(EngineEvent::Update { session, update });
            return;
        };
        if self.open.get(&session).is_some_and(|o| o.kind != kind) {
            self.flush(&session, out);
        }
        let text = update["content"]["text"].as_str().unwrap_or("").to_string();
        update["content"]["text"] = Value::String(String::new());
        mask_value(&mut update);
        let o = self.open.entry(session.clone()).or_insert_with(|| Open {
            kind,
            stream: Stream::default(),
            template: Value::Null,
        });
        let mut shown = String::with_capacity(text.len() + o.stream.held());
        o.stream.push(&text, &mut shown);
        o.template = update.clone();
        if shown.is_empty() && !text.is_empty() {
            // Everything is held until the word ends.
            return;
        }
        update["content"]["text"] = Value::String(shown);
        out.push(EngineEvent::Update { session, update });
    }

    fn event(&mut self, ev: EngineEvent) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        match ev {
            EngineEvent::Update { session, update } => self.update(session, update, &mut out),
            EngineEvent::Permission {
                session,
                ticket,
                mut params,
            } => {
                self.flush(&session, &mut out);
                mask_params(&mut params);
                out.push(EngineEvent::Permission {
                    session,
                    ticket,
                    params,
                });
            }
            EngineEvent::TurnEnded { session, end } => {
                self.flush(&session, &mut out);
                let end = match end {
                    TurnEnd::Stopped(r) => TurnEnd::Stopped(mask_text(&r)),
                    other => other,
                };
                out.push(EngineEvent::TurnEnded { session, end });
            }
            EngineEvent::ModeLeft { session, mode } => {
                self.flush(&session, &mut out);
                out.push(EngineEvent::ModeLeft {
                    mode: mask_text(&mode),
                    session,
                });
            }
            EngineEvent::ModelLeft { session, model } => {
                self.flush(&session, &mut out);
                out.push(EngineEvent::ModelLeft {
                    model: mask_text(&model),
                    session,
                });
            }
            EngineEvent::Ended => {
                self.flush_all(&mut out);
                out.push(EngineEvent::Ended);
            }
            // Masked where it is read (`mask_secrets`); no ordering with the items.
            e @ (EngineEvent::Stderr(_) | EngineEvent::PermissionExpired { .. }) => out.push(e),
        }
        out
    }
}

/// What stands in for `ev` if masking it fails: nothing for text; the ends and moves in a form
/// that holds no engine text.
fn failsafe(ev: &EngineEvent) -> Option<EngineEvent> {
    match ev {
        EngineEvent::TurnEnded { session, end } => Some(EngineEvent::TurnEnded {
            session: session.clone(),
            end: match end {
                TurnEnd::Stopped(_) => TurnEnd::Stopped("end_turn".into()),
                other => other.clone(),
            },
        }),
        EngineEvent::ModeLeft { session, .. } => Some(EngineEvent::ModeLeft {
            session: session.clone(),
            mode: String::new(),
        }),
        EngineEvent::ModelLeft { session, .. } => Some(EngineEvent::ModelLeft {
            session: session.clone(),
            model: String::new(),
        }),
        EngineEvent::Ended => Some(EngineEvent::Ended),
        _ => None,
    }
}

/// The engine's events on their way to the app. Clones share one guard.
#[derive(Clone)]
pub(crate) struct Sink {
    tx: mpsc::Sender<EngineEvent>,
    guard: Arc<Mutex<Guard>>,
}

impl Sink {
    pub(crate) fn new(tx: mpsc::Sender<EngineEvent>) -> Sink {
        Sink {
            tx,
            guard: Arc::default(),
        }
    }

    /// Masks `ev` and sends it, with the held text of its session before it where order needs.
    pub(crate) fn send(&self, ev: EngineEvent) -> Result<(), mpsc::SendError<()>> {
        let mut g = self.guard.lock().unwrap_or_else(|e| e.into_inner());
        // The lock is kept while sending: two threads never swap the order of two events.
        let safe = failsafe(&ev);
        // Masking must not panic (no slice by byte index, no unwrap on engine text). If it
        // ever does, the connection thread must still not die: it would skip ending the engine
        // and the app would wait forever. So: the text of that event is dropped (never shown
        // unmasked), what is held is dropped, and only the events the app needs to go on (a
        // turn's end, the engine's end) are sent in their plainest form.
        let masked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| g.event(ev)));
        let out = masked.unwrap_or_else(|_| {
            log::warn!("acp: masking an engine event failed; its text was dropped");
            *g = Guard::default();
            safe.into_iter().collect()
        });
        for e in out {
            self.tx.send(e).map_err(|_| mpsc::SendError(()))?;
        }
        Ok(())
    }

    /// Lets out what `session` holds (its load ended: its replay is whole). Other sessions'
    /// streams are not touched: a key they are in the middle of stays one.
    pub(crate) fn flush(&self, session: &str) {
        let mut g = self.guard.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::new();
        g.flush(session, &mut out);
        for e in out {
            let _ = self.tx.send(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::mpsc;

    const FAKE: &str = "sk-ant-api03-canary-0123456789abcdef";

    fn chunk(t: &str) -> EngineEvent {
        EngineEvent::Update {
            session: "s".into(),
            update: json!({"sessionUpdate": "agent_message_chunk",
                           "content": {"type": "text", "text": t}}),
        }
    }

    fn texts(evs: &[EngineEvent]) -> String {
        evs.iter()
            .filter_map(|e| match e {
                EngineEvent::Update { update, .. } => update["content"]["text"].as_str(),
                _ => None,
            })
            .collect()
    }

    fn run(chunks: &[&str]) -> String {
        let mut g = Guard::default();
        let mut all = Vec::new();
        for c in chunks {
            all.extend(g.event(chunk(c)));
        }
        all.extend(g.event(EngineEvent::TurnEnded {
            session: "s".into(),
            end: TurnEnd::Stopped("end_turn".into()),
        }));
        texts(&all)
    }

    #[test]
    fn whole_cased_encoded_and_at_the_end() {
        for t in [
            format!("key {FAKE} done"),
            format!("key {} done", FAKE.to_uppercase()),
            "key sk%2Dant%2Dapi03%2Dabcdefgh done".to_string(),
            "key sk-ant-api03-ab done".to_string(),
            "key s\u{200B}k-ant-api03-abcd done".to_string(),
        ] {
            assert_eq!(mask_text(&t), "key [hidden] done", "{t}");
        }
        // Glued to a word: the key is hidden, the word may stay.
        let out = mask_text(&format!("key Bearer-{FAKE} done"));
        assert!(out.starts_with("key ") && out.ends_with(" done"), "{out}");
        assert!(out.contains(HIDDEN) && !out.contains("sk-ant"), "{out}");
        assert_eq!(mask_text(&format!("end {FAKE}")), "end [hidden]");
        assert_eq!(run(&["end ", FAKE]), "end [hidden]");
        assert_eq!(run(&["end ", &FAKE.to_uppercase()]), "end [hidden]");
        // URL-encoded stem, split inside the encoding.
        assert_eq!(run(&["a sk%2", "Dant%2Dapi03%2Dzz", " b"]), "a [hidden] b");
        assert_eq!(run(&["a sk%", "2Dant%2Dapi03%2Dzz"]), "a [hidden]");
    }

    #[test]
    fn prose_and_ordinary_tokens_are_left_alone() {
        for t in [
            "the sk-ant prefix and sk-ant- alone, task-ant farm, sk-ant-api",
            "commit 4f9c2a7e1b3d5f6a8c0e2b4d6f8a0c1e3b5d7f9a and feature-branch-name-for-the-thing-v2",
            r"C:\Users\x\notes\file-0123456789abcdef0123456789abcdef.txt 100% done",
        ] {
            assert_eq!(mask_text(t), t);
            // And chunked at every position, the same text arrives whole and in order.
            for cut in 0..t.len() {
                if t.is_char_boundary(cut) {
                    assert_eq!(run(&[&t[..cut], &t[cut..]]), t, "cut at {cut}");
                }
            }
        }
    }

    #[test]
    fn a_key_split_across_chunks_is_hidden_in_order() {
        for cut in 1..FAKE.len() {
            let (a, b) = FAKE.split_at(cut);
            assert_eq!(
                run(&["before ", a, b, " after"]),
                "before [hidden] after",
                "{cut}"
            );
        }
        let t = FAKE.len() / 3;
        let parts = [&FAKE[..t], &FAKE[t..2 * t], &FAKE[2 * t..]];
        assert_eq!(
            run(&["a ", parts[0], parts[1], parts[2], " z"]),
            "a [hidden] z"
        );
        assert_eq!(
            run(&["sk", "-", "ant", "-api", "03-x", "y z"]),
            "[hidden] z"
        );
        let one_by_one: Vec<String> = format!("a {FAKE} z").chars().map(String::from).collect();
        let refs: Vec<&str> = one_by_one.iter().map(String::as_str).collect();
        assert_eq!(run(&refs), "a [hidden] z");
    }

    #[test]
    fn text_without_a_key_arrives_whole_in_order_and_ordinary_text_is_not_held() {
        let words: Vec<String> = (0..400).map(|i| format!("word{i} ")).collect();
        let mut chunks: Vec<&str> = words.iter().map(String::as_str).collect();
        chunks.push("last");
        let want: String = chunks.concat();
        assert_eq!(run(&chunks), want);
        let mut g = Guard::default();
        for t in ["fox ", "fo", "thinking", "x."] {
            assert_eq!(texts(&g.event(chunk(t))), t, "{t} is not held");
        }
        // Only what could still become a stem is held: one character here, six there.
        assert_eq!(texts(&g.event(chunk("see s"))), "see ");
        assert_eq!(texts(&g.event(chunk("k-ant"))), "");
        assert_eq!(g.open["s"].stream.held(), 6);
        // The end of the stream lets it out at once, masked or not.
        assert_eq!(texts(&g.event(EngineEvent::Ended)), "sk-ant");
    }

    #[test]
    fn what_is_held_is_bounded() {
        // Invisible characters inside a stem-like run can't grow the hold past the cap.
        let stuffed = format!("sk{}", "\u{200B}".repeat(1000));
        let mut g = Guard::default();
        let out = g.event(chunk(&stuffed));
        assert!(g.open["s"].stream.held() <= HOLD);
        let end = g.event(EngineEvent::Ended);
        let all = format!("{}{}", texts(&out), texts(&end));
        assert_eq!(all.replace('\u{200B}', ""), "sk");
        // A key after a long run of letters in the same word is still caught.
        let long = format!("{}{FAKE}", "a".repeat(200));
        let out = run(&[&long]);
        assert!(!out.contains("sk-ant") && out.contains(HIDDEN), "{out}");
    }

    #[test]
    fn other_items_flush_the_held_text_first() {
        let mut g = Guard::default();
        let mut all = g.event(chunk("see sk-an"));
        all.extend(g.event(EngineEvent::Update {
            session: "s".into(),
            update: json!({"sessionUpdate": "tool_call", "toolCallId": "t",
                           "title": format!("run {FAKE}")}),
        }));
        assert_eq!(texts(&all), "see sk-an");
        assert!(matches!(all.last(), Some(EngineEvent::Update{update, ..})
            if update["title"] == "run [hidden]"));
    }

    const INVISIBLE: [char; 9] = [
        '\u{200B}',
        '\u{200C}',
        '\u{200D}',
        '\u{2060}',
        '\u{FEFF}',
        '\u{200E}',
        '\u{00AD}',
        '\u{034F}',
        '\u{E0041}',
    ];

    #[test]
    fn a_percent_before_a_wide_character_never_panics() {
        for z in INVISIBLE {
            assert_eq!(mask_text(&format!("100%{z}x")), format!("100%{z}x"));
            assert_eq!(run(&["%", &z.to_string()]), format!("%{z}"));
            assert_eq!(run(&[&format!("a%{z}"), "x"]), format!("a%{z}x"));
        }
        assert_eq!(mask_text("%"), "%");
        assert_eq!(run(&["%"]), "%");
        assert_eq!(run(&["a %", "2"]), "a %2");
        // The encoded stem still works around an ignored character.
        for z in INVISIBLE {
            let t = format!("k sk%2D{z}ant%2Dapi03%2Dzz e");
            assert_eq!(mask_text(&t), "k [hidden] e", "{z:?}");
        }
    }

    #[test]
    fn no_text_made_of_stem_pieces_percent_and_wide_characters_panics_or_is_lost() {
        let pieces = [
            "%",
            "2",
            "D",
            "d",
            "-",
            "s",
            "K",
            "é",
            "日",
            "😀",
            "\u{200B}",
            "\u{FEFF}",
            "\u{E0041}",
            " ",
            "a",
            "n",
            "t",
        ];
        let mut texts: Vec<String> = pieces.iter().map(|p| p.to_string()).collect();
        for _ in 0..3 {
            let next: Vec<String> = texts
                .iter()
                .flat_map(|t| pieces.iter().map(move |p| format!("{t}{p}")))
                .collect();
            texts.extend(next);
            if texts.len() > 2000 {
                break;
            }
        }
        for t in &texts {
            let whole = mask_text(t);
            // Every cut at a character boundary: a key is hidden whatever the chunks, and
            // text that holds none arrives unchanged.
            for (cut, _) in t.char_indices() {
                let split = run(&[&t[..cut], &t[cut..]]);
                assert_eq!(
                    split.contains(HIDDEN),
                    whole.contains(HIDDEN),
                    "{t:?} at {cut}"
                );
                if !whole.contains(HIDDEN) {
                    assert_eq!(&split, t, "{t:?} cut at {cut}");
                }
            }
            if !whole.contains(HIDDEN) {
                assert_eq!(&whole, t);
            }
        }
    }

    #[test]
    fn a_key_with_any_invisible_character_inside_is_one_key() {
        for z in INVISIBLE {
            let (a, b) = FAKE.split_at(16);
            let t = format!("see {a}{z}{b} tail");
            assert_eq!(mask_text(&t), "see [hidden] tail", "{z:?}");
            assert_eq!(
                run(&["see ", a, &z.to_string(), b, " tail"]),
                "see [hidden] tail"
            );
        }
        // A line break still ends a word.
        assert_eq!(mask_text("sk-ant-\napi03-abcd"), "sk-ant-\napi03-abcd");
    }

    #[test]
    fn a_panic_in_masking_drops_the_text_and_never_the_ends() {
        let (tx, rx) = mpsc::channel();
        let sink = Sink::new(tx);
        sink.send(chunk("held sk-an")).unwrap();
        BREAK.with(|b| b.set(true));
        let r = std::panic::catch_unwind(|| {
            sink.send(chunk("this text breaks it")).unwrap();
            sink.send(EngineEvent::TurnEnded {
                session: "s".into(),
                end: TurnEnd::Stopped("max_tokens".into()),
            })
            .unwrap();
            sink.send(EngineEvent::Ended).unwrap();
        });
        BREAK.with(|b| b.set(false));
        assert!(r.is_ok(), "the sink itself must not panic");
        let got: Vec<EngineEvent> = rx.try_iter().collect();
        // What was out before the break, then the ends in plain form; the text that broke the
        // masking and the held tail were dropped, never sent as they were.
        assert_eq!(texts(&got), "held ");
        assert!(
            matches!(&got[1], EngineEvent::TurnEnded { end: TurnEnd::Stopped(r), .. } if r == "end_turn")
        );
        assert!(matches!(got.last(), Some(EngineEvent::Ended)));
        assert!(!format!("{got:?}").contains("breaks"));
        // And the sink works again after.
        sink.send(chunk("fine ")).unwrap();
        assert_eq!(texts(&rx.try_iter().collect::<Vec<_>>()), "fine ");
    }

    #[test]
    fn loading_one_session_does_not_release_another_sessions_held_key_start() {
        let (tx, rx) = mpsc::channel();
        let sink = Sink::new(tx);
        let on = |s: &str, t: &str| EngineEvent::Update {
            session: s.into(),
            update: json!({"sessionUpdate": "agent_message_chunk",
                           "content": {"type": "text", "text": t}}),
        };
        sink.send(on("a", "see sk-an")).unwrap();
        sink.flush("b");
        sink.send(on("a", "t-ant-api03-xxxx and more")).unwrap();
        sink.flush("a");
        assert_eq!(
            texts(&rx.try_iter().collect::<Vec<_>>()),
            "see [hidden] and more"
        );
    }

    #[test]
    fn a_session_id_deeper_in_is_the_engines_text_and_is_masked() {
        let mut g = Guard::default();
        let out = g.event(EngineEvent::Update {
            session: "s".into(),
            update: json!({"sessionUpdate": "tool_call", "toolCallId": "t",
                           "rawInput": {"sessionId": FAKE, "n": {"sessionId": FAKE}}}),
        });
        let all = format!("{out:?}");
        assert!(!all.contains("sk-ant"), "{all}");
        let out = g.event(EngineEvent::Permission {
            session: "s".into(),
            ticket: 1,
            params: json!({"sessionId": "own-id-1", "toolCall": {"toolCallId": "t",
                           "rawInput": {"sessionId": FAKE}}, "options": []}),
        });
        let all = format!("{out:?}");
        assert!(all.contains("own-id-1") && !all.contains("sk-ant"), "{all}");
    }
}
