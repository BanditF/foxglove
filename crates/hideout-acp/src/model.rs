//! The Hideout-neutral conversation model (plan §2.1), in Codex's thread / turn / item /
//! approval shape. It is read from ACP's wire JSON (the `session/update` and
//! `session/request_permission` params, exactly as the transcript stores them), not from the
//! ACP crate's types, so a crate bump or a second engine changes the client, never the model
//! or the stored transcripts.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// What a tool call does (ACP `ToolKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Read,
    Edit,
    Delete,
    Move,
    Search,
    Execute,
    Think,
    Fetch,
    SwitchMode,
    Other,
}

impl ToolKind {
    fn parse(s: &str) -> ToolKind {
        match s {
            "read" => ToolKind::Read,
            "edit" => ToolKind::Edit,
            "delete" => ToolKind::Delete,
            "move" => ToolKind::Move,
            "search" => ToolKind::Search,
            "execute" => ToolKind::Execute,
            "think" => ToolKind::Think,
            "fetch" => ToolKind::Fetch,
            "switch_mode" => ToolKind::SwitchMode,
            _ => ToolKind::Other,
        }
    }

    /// Kinds that change files: their paths get a before-copy for Undo.
    pub fn changes_files(self) -> bool {
        matches!(self, ToolKind::Edit | ToolKind::Delete | ToolKind::Move)
    }
}

/// ACP `ToolCallStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
}

impl ToolStatus {
    fn parse(s: &str) -> Option<ToolStatus> {
        Some(match s {
            "pending" => ToolStatus::Pending,
            "in_progress" => ToolStatus::InProgress,
            "completed" => ToolStatus::Completed,
            "failed" => ToolStatus::Failed,
            _ => return None,
        })
    }
}

/// A `diff` content item: `old_text` absent means a new file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diff {
    pub path: String,
    pub old_text: Option<String>,
    pub new_text: String,
}

/// The kind of one line of a shown diff (the hub's `diff` node kinds).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Add,
    Del,
    Same,
    /// Unchanged lines left out.
    Gap,
}

/// Unchanged lines kept on each side of a change.
const CONTEXT: usize = 3;

/// Display accessors of a diff: plain text, bounded, control characters dropped, bidi and
/// invisible characters written out ([`crate::visible::block`]). The fields keep the engine's
/// text as received, for Undo.
impl Diff {
    pub fn shown_path(&self) -> String {
        crate::visible::cut(
            &crate::visible::one_line(&crate::sink::mask_text(&self.path)),
            SHOWN_LINE,
        )
    }

    /// The text before, or None for a new file.
    pub fn shown_old(&self) -> Option<String> {
        self.old_text
            .as_deref()
            .map(|t| crate::visible::block(&crate::sink::mask_text(t), crate::visible::BLOCK))
    }

    pub fn shown_new(&self) -> String {
        crate::visible::block(
            &crate::sink::mask_text(&self.new_text),
            crate::visible::BLOCK,
        )
    }

    /// The change as lines for the hub's `diff` node: the unchanged start and end trimmed to
    /// three lines of context around one changed run (removed lines, then added ones), with a
    /// gap where lines are left out. At most [`crate::visible::BLOCK`] lines and characters;
    /// past them the last line is a gap that says how many lines are left out.
    pub fn shown_lines(&self) -> Vec<(LineKind, String)> {
        let max = crate::visible::BLOCK;
        let split = |t: &str| -> Vec<String> {
            let t = t.replace("\r\n", "\n").replace('\r', "\n");
            let mut v: Vec<String> = t.split('\n').map(str::to_string).collect();
            if v.last().is_some_and(String::is_empty) {
                v.pop();
            }
            v
        };
        // Drawn masked: a file kept before the mask held what it held.
        let old = self
            .old_text
            .as_deref()
            .map(|t| split(&crate::sink::mask_text(t)))
            .unwrap_or_default();
        let new = split(&crate::sink::mask_text(&self.new_text));
        let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let tail = old[head..]
            .iter()
            .rev()
            .zip(new[head..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let mut all: Vec<(LineKind, &str)> = Vec::new();
        if head > CONTEXT {
            all.push((LineKind::Gap, ""));
        }
        for l in &old[head.saturating_sub(CONTEXT)..head] {
            all.push((LineKind::Same, l));
        }
        for l in &old[head..old.len() - tail] {
            all.push((LineKind::Del, l));
        }
        for l in &new[head..new.len() - tail] {
            all.push((LineKind::Add, l));
        }
        for l in old[old.len() - tail..].iter().take(CONTEXT) {
            all.push((LineKind::Same, l));
        }
        if tail > CONTEXT {
            all.push((LineKind::Gap, ""));
        }
        let mut out = Vec::new();
        let mut used = 0;
        for (i, (kind, text)) in all.iter().enumerate() {
            let line = crate::visible::plain_line(text, max.line);
            used += line.chars().count();
            if out.len() + 1 == max.lines || used > max.chars {
                let left = all.len() - i;
                let s = if left == 1 { "" } else { "s" };
                out.push((LineKind::Gap, format!("…and {left} more line{s}.")));
                break;
            }
            out.push((*kind, line));
        }
        out
    }
}

/// One entry of the engine's plan (ACP `plan` update).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanEntry {
    pub content: String,
    pub status: PlanStatus,
}

/// ACP `PlanEntryStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Pending,
    InProgress,
    Completed,
}

/// The most plan entries shown; the rest are counted.
pub const SHOWN_PLAN: usize = 50;

impl PlanEntry {
    fn read(v: &Value) -> Option<PlanEntry> {
        let status = match v.get("status").and_then(Value::as_str) {
            Some("in_progress") => PlanStatus::InProgress,
            Some("completed") => PlanStatus::Completed,
            _ => PlanStatus::Pending,
        };
        Some(PlanEntry {
            content: v.get("content")?.as_str()?.to_string(),
            status,
        })
    }

    /// The entry as one line of plain text, cut at [`SHOWN_LINE`].
    pub fn shown(&self) -> String {
        crate::visible::plain_line(
            &crate::sink::mask_text(&self.content).replace(['\r', '\n'], " "),
            SHOWN_LINE,
        )
    }
}

/// A plan's entries as shown: at most [`SHOWN_PLAN`], with the number left out.
pub fn shown_plan(entries: &[PlanEntry]) -> (Vec<(PlanStatus, String)>, usize) {
    let shown = entries
        .iter()
        .take(SHOWN_PLAN)
        .map(|e| (e.status, e.shown()))
        .collect();
    (shown, entries.len().saturating_sub(SHOWN_PLAN))
}

/// One tool call, as far as the updates so far tell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub title: String,
    pub kind: ToolKind,
    pub status: ToolStatus,
    pub diffs: Vec<Diff>,
    /// Text content items (command output and the like).
    pub text: Vec<String>,
    pub locations: Vec<String>,
    pub raw_input: Option<Value>,
    /// The engine's own name for the tool, from `_meta.<engine>.toolName` (Claude Agent:
    /// `Read`, `Bash`, `compact`).
    #[serde(default)]
    pub tool_name: Option<String>,
    /// The pictures in the step's result, in the order they came. The bytes are never kept here
    /// (see [`PictureBlock`]).
    #[serde(default)]
    pub pictures: Vec<PictureBlock>,
}

impl ToolCall {
    fn new(id: &str) -> ToolCall {
        ToolCall {
            id: id.to_string(),
            title: String::new(),
            kind: ToolKind::Other,
            status: ToolStatus::Pending,
            diffs: vec![],
            text: vec![],
            locations: vec![],
            raw_input: None,
            tool_name: None,
            pictures: vec![],
        }
    }

    /// Applies a `tool_call` or `tool_call_update` body: fields present replace, absent stay.
    pub fn apply(&mut self, v: &Value) {
        if let Some(t) = v.get("title").and_then(Value::as_str) {
            self.title = t.to_string();
        }
        if let Some(k) = v.get("kind").and_then(Value::as_str) {
            self.kind = ToolKind::parse(k);
        }
        if let Some(s) = v
            .get("status")
            .and_then(Value::as_str)
            .and_then(ToolStatus::parse)
        {
            self.status = s;
        }
        if let Some(items) = v.get("content").and_then(Value::as_array) {
            self.diffs.clear();
            self.text.clear();
            self.pictures.clear();
            for c in items {
                match c.get("type").and_then(Value::as_str) {
                    Some("diff") => self.diffs.push(Diff {
                        path: str_of(c, "path"),
                        old_text: c.get("oldText").and_then(Value::as_str).map(str::to_string),
                        new_text: str_of(c, "newText"),
                    }),
                    Some("content") => {
                        // A link to a picture file is a picture, not the words of its uri.
                        let block = c.get("content");
                        let picture =
                            block.and_then(|b| picture_block(b).or_else(|| linked_picture(b)));
                        if let Some(p) = picture {
                            if self.pictures.len() < MAX_STEP_PICTURES {
                                self.pictures.push(p);
                            } else {
                                log::info!("workbench: a step's picture is left out: too many");
                            }
                        } else if let Some(t) = block.and_then(block_text) {
                            self.text.push(t);
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(locs) = v.get("locations").and_then(Value::as_array) {
            self.locations = locs
                .iter()
                .filter_map(|l| l.get("path").and_then(Value::as_str).map(str::to_string))
                .collect();
        }
        if let Some(r) = v.get("rawInput") {
            self.raw_input = Some(r.clone());
        }
        if let Some(n) = v
            .get("_meta")
            .and_then(Value::as_object)
            .and_then(|m| m.values().find_map(|x| x.get("toolName")?.as_str()))
        {
            self.tool_name = Some(n.to_string());
        }
    }

    /// The engine compacting the conversation (A0: Claude Agent reports `/compact` and its own
    /// auto-compaction as a `think` tool call named `compact`, "Compact conversation").
    pub fn is_compact(&self) -> bool {
        self.tool_name.as_deref() == Some("compact")
            || (self.kind == ToolKind::Think && self.title == "Compact conversation")
    }

    /// Whether it still runs.
    pub fn running(&self) -> bool {
        matches!(self.status, ToolStatus::Pending | ToolStatus::InProgress)
    }

    /// The paths this call changes: its diffs' paths, else its locations.
    pub fn paths(&self) -> Vec<String> {
        let mut out: Vec<String> = self.diffs.iter().map(|d| d.path.clone()).collect();
        if out.is_empty() {
            out = self.locations.clone();
        }
        out.dedup();
        out
    }

    /// The command of an `execute` call, from its raw input (`command`, a string or a list).
    pub fn command(&self) -> Option<String> {
        let c = self.raw_input.as_ref()?.get("command")?;
        match c {
            Value::String(s) => Some(s.clone()),
            Value::Array(a) => Some(
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            _ => None,
        }
    }
}

/// The longest title or path a card shows (the rest is cut with a count).
pub const SHOWN_LINE: usize = 300;

/// Display accessors (security review S6). The fields above keep the engine's text as
/// received, for the transcript and Undo; the UI draws a tool call only through these, which
/// write out control, direction and invisible characters and cut long values.
impl ToolCall {
    pub fn shown_title(&self) -> String {
        crate::visible::cut(
            &crate::visible::one_line(&crate::sink::mask_text(&self.title)),
            SHOWN_LINE,
        )
    }

    pub fn shown_paths(&self) -> Vec<String> {
        self.paths()
            .iter()
            .map(|p| {
                crate::visible::cut(
                    &crate::visible::one_line(&crate::sink::mask_text(p)),
                    SHOWN_LINE,
                )
            })
            .collect()
    }

    /// The command as one line, cut at `max` characters.
    pub fn shown_command(&self, max: usize) -> Option<String> {
        self.command().map(|c| {
            crate::visible::cut(&crate::visible::one_line(&crate::sink::mask_text(&c)), max)
        })
    }

    /// The text content items, line breaks kept.
    pub fn shown_text(&self) -> Vec<String> {
        self.text
            .iter()
            .map(|t| crate::visible::visible(&crate::sink::mask_text(t), true))
            .collect()
    }

    /// The plan a mode switch asks to approve (Claude Agent's "Approve Plan": its text content,
    /// else `rawInput.plan`), as bounded plain text ([`crate::visible::block`]). None for other
    /// calls or no plan.
    pub fn shown_plan(&self) -> Option<String> {
        if self.kind != ToolKind::SwitchMode {
            return None;
        }
        let text = if self.text.is_empty() {
            self.raw_input.as_ref()?.get("plan")?.as_str()?.to_string()
        } else {
            self.text.join("\n\n")
        };
        (!text.trim().is_empty())
            .then(|| crate::visible::block(&crate::sink::mask_text(&text), crate::visible::BLOCK))
    }

    /// The diffs, for display through [`Diff`]'s own accessors.
    pub fn shown_diffs(&self) -> &[Diff] {
        &self.diffs
    }
}

fn str_of(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The text of a content block (`{"type":"text","text":..}`; a resource link shows its uri).
pub fn block_text(b: &Value) -> Option<String> {
    match b.get("type").and_then(Value::as_str) {
        Some("text") => b.get("text").and_then(Value::as_str).map(str::to_string),
        Some("resource_link") => b.get("uri").and_then(Value::as_str).map(str::to_string),
        // A picture that is only a web address is that address, as words: never fetched.
        Some("image") if b.get("data").is_none_or(Value::is_null) => b
            .get("uri")
            .and_then(Value::as_str)
            .filter(|u| has_scheme(u, "http:") || has_scheme(u, "https:"))
            .map(str::to_string),
        _ => None,
    }
}

/// Why a picture block that is not drawn is left out, or None for any other block: for the
/// pictures still dropped after inline pictures (a user's or a thought's, and a picture that is
/// only a link). Its kind and size, never its bytes.
pub fn skipped_picture(b: &Value) -> Option<String> {
    if b.get("type").and_then(Value::as_str) != Some("image") {
        return None;
    }
    let kind = b
        .get("mimeType")
        .and_then(Value::as_str)
        .filter(|m| m.len() <= 40 && m.bytes().all(|c| c.is_ascii_graphic()))
        .unwrap_or("unknown type");
    let size = b.get("data").and_then(Value::as_str).map_or(0, str::len);
    Some(format!("{kind}, {size} characters of data"))
}

/// The most base64 characters of one picture the model keeps: 10 MiB of picture, as text.
pub const MAX_PICTURE_BYTES: usize = 10 * 1024 * 1024;
/// Checked on the string's length before anything is decoded.
pub const MAX_PICTURE_CHARS: usize = MAX_PICTURE_BYTES.div_ceil(3) * 4 + 4;
/// The most pictures one step's result keeps.
pub const MAX_STEP_PICTURES: usize = 64;

/// The kind of picture a block says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PictureKind {
    Png,
    Jpeg,
    Gif,
    WebP,
    /// A drawing in text: never shown (it can carry scripts and links).
    Svg,
    /// Anything else, or nothing said.
    Other,
}

impl PictureKind {
    /// The kind a `mimeType` claims: lower case, parameters after `;` dropped. A missing,
    /// non-text, long (over 40 bytes) or control-character value is [`PictureKind::Other`].
    pub fn claimed(mime: Option<&Value>) -> PictureKind {
        let Some(m) = mime
            .and_then(Value::as_str)
            .filter(|m| m.len() <= 40 && m.bytes().all(|c| c.is_ascii_graphic() || c == b' '))
        else {
            return PictureKind::Other;
        };
        let m = m
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match m.as_str() {
            "image/png" => PictureKind::Png,
            "image/jpeg" | "image/jpg" => PictureKind::Jpeg,
            "image/gif" => PictureKind::Gif,
            "image/webp" => PictureKind::WebP,
            "image/svg+xml" => PictureKind::Svg,
            _ => PictureKind::Other,
        }
    }

    /// One of the four kinds that may be decoded.
    pub fn shown(self) -> bool {
        matches!(
            self,
            PictureKind::Png | PictureKind::Jpeg | PictureKind::Gif | PictureKind::WebP
        )
    }

    /// A word for the log (never a user string).
    pub fn word(self) -> &'static str {
        match self {
            PictureKind::Png => "png",
            PictureKind::Jpeg => "jpeg",
            PictureKind::Gif => "gif",
            PictureKind::WebP => "webp",
            PictureKind::Svg => "svg",
            PictureKind::Other => "other kind",
        }
    }
}

/// The longest uri of a linked picture file that is read as one; a longer one stays words.
pub const MAX_LINK_BYTES: usize = 2048;

fn has_scheme(uri: &str, scheme: &str) -> bool {
    uri.get(..scheme.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
}

/// The picture a link to a picture file is: a `resource_link`, or an `image` with a `uri` and no
/// `data`, whose uri is `file:` and whose `mimeType` or extension says it is a picture. None for
/// any other block (a web link stays words and is never fetched). Nothing is opened here: the
/// Workbench checks the path before it reads it.
pub fn linked_picture(b: &Value) -> Option<PictureBlock> {
    match b.get("type").and_then(Value::as_str)? {
        "resource_link" => {}
        "image" if b.get("data").is_none_or(Value::is_null) => {}
        _ => return None,
    }
    let uri = b.get("uri").and_then(Value::as_str)?;
    if uri.len() > MAX_LINK_BYTES || !has_scheme(uri, "file:") {
        return None;
    }
    let mime = b.get("mimeType");
    let says_picture = mime
        .and_then(Value::as_str)
        .is_some_and(|m| has_scheme(m.trim_start(), "image/"));
    let ext = uri
        .rsplit(['/', '\\'])
        .next()
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase());
    let by_name = match ext.as_deref() {
        Some("png") => Some(PictureKind::Png),
        Some("jpg" | "jpeg") => Some(PictureKind::Jpeg),
        Some("gif") => Some(PictureKind::Gif),
        Some("webp") => Some(PictureKind::WebP),
        _ => None,
    };
    let kind = if says_picture {
        PictureKind::claimed(mime)
    } else {
        by_name?
    };
    Some(PictureBlock {
        kind,
        chars: uri.len(),
        sig: sig_of(uri),
        data: None,
        ordinal: 0,
        link: Some(uri.to_string()),
    })
}

/// An inline picture of a reply or a step's result. The base64 `data` is kept only for a
/// shown kind within [`MAX_PICTURE_CHARS`], only until the Workbench takes it
/// ([`Thread::take_pictures`]); it is never serialised, so a thread holds sizes and kinds only.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct PictureBlock {
    pub kind: PictureKind,
    /// The characters of `data` as sent (0 when it was missing or not text).
    pub chars: usize,
    /// A fingerprint of `data` as sent ([`sig_of`]), 0 when no bytes were kept: another picture
    /// of the same size is told apart by it.
    #[serde(skip)]
    pub sig: u64,
    #[serde(skip)]
    pub data: Option<String>,
    /// The n-th picture of a reply in this conversation, counted in the order they came (a
    /// reply's picture only; a step's picture is named by its step and place).
    #[serde(default)]
    pub ordinal: u32,
    /// The `file:` uri of a linked picture file ([`linked_picture`]); `chars` and `sig` are then
    /// the uri's. Taken with the bytes, never serialised and never printed.
    #[serde(skip)]
    pub link: Option<String>,
}

impl std::fmt::Debug for PictureBlock {
    /// Never the bytes: their size only.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PictureBlock")
            .field("kind", &self.kind)
            .field("chars", &self.chars)
            .field("kept", &self.data.is_some())
            .field("linked", &self.link.is_some())
            .field("ordinal", &self.ordinal)
            .finish()
    }
}

/// A fingerprint of a picture's text: it tells two pictures of one size apart. Not a security
/// measure, and never logged.
pub fn sig_of(data: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut h);
    h.finish()
}

/// What names one picture of a conversation.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PictureKey {
    /// A reply's picture by its ordinal.
    Reply(u32),
    /// A step's picture: the tool call's id and its place in the result.
    Step(String, usize),
}

/// A picture the thread has just taken in, with its bytes (if kept) handed over.
#[derive(Clone, PartialEq)]
pub struct TakenPicture {
    /// The turn it was said in.
    pub turn: usize,
    pub key: PictureKey,
    pub kind: PictureKind,
    pub chars: usize,
    pub sig: u64,
    pub data: Option<String>,
    /// A linked picture file's uri, handed over once.
    pub link: Option<String>,
}

impl std::fmt::Debug for TakenPicture {
    /// Never the bytes: their size only.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TakenPicture")
            .field("turn", &self.turn)
            .field("key", &self.key)
            .field("kind", &self.kind)
            .field("chars", &self.chars)
            .field("kept", &self.data.is_some())
            .field("linked", &self.link.is_some())
            .finish()
    }
}

/// The picture a content block is, or None for any other block (a linked picture file, a
/// `resource_link` or an `image` with a `uri` and no `data`, is not an inline picture).
pub fn picture_block(b: &Value) -> Option<PictureBlock> {
    let (mime, data) = match b.get("type").and_then(Value::as_str)? {
        "image" => {
            let data = b.get("data");
            if data.is_none_or(Value::is_null) && b.get("uri").is_some() {
                return None;
            }
            (b.get("mimeType"), data)
        }
        "resource" => {
            let r = b.get("resource")?;
            let blob = r.get("blob")?;
            let m = r.get("mimeType")?;
            let says = m.as_str()?.trim().to_ascii_lowercase();
            says.starts_with("image/").then_some(())?;
            (Some(m), Some(blob))
        }
        _ => return None,
    };
    let kind = PictureKind::claimed(mime);
    let text = data.and_then(Value::as_str);
    let chars = text.map_or(0, str::len);
    let data = text
        .filter(|_| kind.shown() && chars > 0 && chars <= MAX_PICTURE_CHARS)
        .map(str::to_string);
    Some(PictureBlock {
        kind,
        chars,
        sig: data.as_deref().map_or(0, sig_of),
        data,
        ordinal: 0,
        link: None,
    })
}

/// One `session/update`, read.
#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    UserText(String),
    AgentText(String),
    /// A picture in the reply (an `image` block of an `agent_message_chunk`).
    AgentPicture(PictureBlock),
    Thought(String),
    /// A new tool call (full body).
    ToolCall(Value),
    /// An update to a tool call by id (partial body).
    ToolUpdate(Value),
    Plan(Vec<PlanEntry>),
    /// Context use (`usage_update`).
    Usage(Usage),
    /// The engine switched mode by itself (`current_mode_update`).
    Mode(String),
    /// Config options changed (the mode list may live there).
    ConfigOptions(Value),
    /// Anything this model does not draw (commands list, session info...). Kept in the
    /// transcript as received.
    Other(String),
}

impl Update {
    /// Reads the `update` object of `session/update` params.
    pub fn parse(update: &Value) -> Update {
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or("");
        let text = || {
            let block = update.get("content");
            if let Some(why) = block.and_then(skipped_picture) {
                log::info!("workbench: a picture in a {kind} is not shown: {why}");
            }
            block.and_then(block_text).unwrap_or_default()
        };
        match kind {
            "user_message_chunk" => Update::UserText(text()),
            "agent_message_chunk" => match update
                .get("content")
                .and_then(|b| picture_block(b).or_else(|| linked_picture(b)))
            {
                Some(p) => Update::AgentPicture(p),
                None => Update::AgentText(text()),
            },
            "agent_thought_chunk" => Update::Thought(text()),
            "tool_call" => Update::ToolCall(update.clone()),
            "tool_call_update" => Update::ToolUpdate(update.clone()),
            "plan" => Update::Plan(
                update
                    .get("entries")
                    .and_then(Value::as_array)
                    .map(|e| e.iter().filter_map(PlanEntry::read).collect())
                    .unwrap_or_default(),
            ),
            "usage_update" => Update::Usage(Usage::read(update)),
            "current_mode_update" => Update::Mode(str_of(update, "currentModeId")),
            "config_option_update" => {
                Update::ConfigOptions(update.get("configOptions").cloned().unwrap_or(Value::Null))
            }
            other => Update::Other(other.to_string()),
        }
    }
}

/// How much of its context the engine uses (`usage_update`). A field the engine didn't send
/// is None, never 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Usage {
    /// Tokens in the context now.
    pub used: Option<u64>,
    /// The context's size.
    pub size: Option<u64>,
    /// The engine's own cost figure for the session so far.
    pub cost: Option<Cost>,
}

/// An amount the engine reported.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cost {
    pub amount: f64,
    pub currency: String,
}

impl Usage {
    fn read(u: &Value) -> Usage {
        let cost = u.get("cost").and_then(|c| {
            Some(Cost {
                amount: c
                    .get("amount")?
                    .as_f64()
                    .filter(|a| a.is_finite() && *a >= 0.0)?,
                currency: crate::visible::plain_line(c.get("currency")?.as_str()?, 8),
            })
        });
        Usage {
            used: u.get("used").and_then(Value::as_u64),
            size: u.get("size").and_then(Value::as_u64).filter(|s| *s > 0),
            cost,
        }
    }

    /// Takes a newer report: what it has replaces, what it lacks stays.
    pub fn merge(&mut self, newer: &Usage) {
        if newer.used.is_some() {
            self.used = newer.used;
        }
        if newer.size.is_some() {
            self.size = newer.size;
        }
        if newer.cost.is_some() {
            self.cost = newer.cost.clone();
        }
    }
}

/// ACP `PermissionOptionKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
}

/// One button of a card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalOption {
    pub id: String,
    /// The engine's own name for it.
    pub name: String,
    pub kind: OptionKind,
}

impl ApprovalOption {
    /// The button's words (plan §2.4): "Allow" and "Deny" for the once kinds; the engine's own
    /// name, which states the scope, for the always kinds.
    pub fn label(&self) -> String {
        match self.kind {
            OptionKind::AllowOnce => "Allow".into(),
            OptionKind::RejectOnce => "Deny".into(),
            _ => self.engine_label(),
        }
    }

    /// The engine's own name for the option, as one line (a plan card: "Yes, and manually
    /// approve edits", "No, keep planning"). An empty name falls back to [`Self::label`]'s.
    pub fn engine_label(&self) -> String {
        let name = crate::visible::cut(&crate::visible::one_line(self.name.trim()), SHOWN_LINE);
        if !name.is_empty() {
            return name;
        }
        match self.kind {
            OptionKind::AllowOnce | OptionKind::AllowAlways => "Allow".into(),
            _ => "Deny".into(),
        }
    }
}

/// A permission request, read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Approval {
    pub tool: ToolCall,
    pub options: Vec<ApprovalOption>,
}

impl Approval {
    /// Reads `session/request_permission` params. `known` is the tool call as the updates so
    /// far drew it (the request's `toolCall` is an update to it).
    pub fn parse(params: &Value, known: Option<&ToolCall>) -> Option<Approval> {
        let tc = params.get("toolCall")?;
        let id = tc.get("toolCallId").and_then(Value::as_str)?;
        let mut tool = known.cloned().unwrap_or_else(|| ToolCall::new(id));
        tool.apply(tc);
        // A card holds no picture's bytes: the step's own result is drawn from the thread.
        for p in &mut tool.pictures {
            p.data = None;
            p.link = None;
        }
        let options = params
            .get("options")?
            .as_array()?
            .iter()
            .filter_map(|o| {
                let kind = match o.get("kind")?.as_str()? {
                    "allow_once" => OptionKind::AllowOnce,
                    "allow_always" => OptionKind::AllowAlways,
                    "reject_once" => OptionKind::RejectOnce,
                    "reject_always" => OptionKind::RejectAlways,
                    _ => return None,
                };
                Some(ApprovalOption {
                    id: o.get("optionId")?.as_str()?.to_string(),
                    name: str_of(o, "name"),
                    kind,
                })
            })
            .collect::<Vec<_>>();
        if options.is_empty() {
            return None;
        }
        Some(Approval { tool, options })
    }

    /// Which card draws it.
    pub fn card(&self) -> Card {
        match self.tool.kind {
            k if k.changes_files() && !self.tool.diffs.is_empty() => Card::File,
            ToolKind::Execute => Card::Command,
            _ => Card::Plain,
        }
    }
}

/// The card shapes of plan §2.4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Card {
    File,
    Command,
    Plain,
}

/// The answer to a permission request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Answer {
    Selected(String),
    /// The turn was cancelled or Stop pressed: ACP requires this answer for a waiting card.
    Cancelled,
    /// Nobody answered before the card's deadline, so the client answered `cancelled`
    /// ([`crate::EngineEvent::PermissionExpired`]).
    Expired,
}

impl Answer {
    /// The `session/request_permission` result.
    pub fn to_json(&self) -> Value {
        match self {
            Answer::Selected(id) => json!({"outcome": {"outcome": "selected", "optionId": id}}),
            Answer::Cancelled | Answer::Expired => json!({"outcome": {"outcome": "cancelled"}}),
        }
    }
}

/// The engine's modes, from config options of category `mode` first, legacy modes second
/// (session modes are slated for removal).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modes {
    pub current: String,
    /// (id, name)
    pub available: Vec<(String, String)>,
    /// The config option id when the list came from config options; None for legacy modes.
    pub config_id: Option<String>,
}

impl Modes {
    /// Reads a `session/new`, `session/load` or `session/resume` result.
    pub fn from_session(result: &Value) -> Option<Modes> {
        result
            .get("configOptions")
            .and_then(Modes::from_config_options)
            .or_else(|| result.get("modes").and_then(Modes::from_legacy))
    }

    pub fn from_config_options(opts: &Value) -> Option<Modes> {
        Modes::from_category(opts, "mode")
    }

    /// The session's model choice, from its config option of category `model` (the same
    /// shape as the mode list; ACP v1 has no other model list).
    pub fn models_of(result: &Value) -> Option<Modes> {
        Modes::from_category(result.get("configOptions")?, "model")
    }

    /// The config option of `category` (`mode`, `model`) as a choice.
    pub fn from_category(opts: &Value, category: &str) -> Option<Modes> {
        let o = opts
            .as_array()?
            .iter()
            .find(|o| o.get("category").and_then(Value::as_str) == Some(category))?;
        let available = o
            .get("options")?
            .as_array()?
            .iter()
            .filter_map(|x| Some((x.get("value")?.as_str()?.to_string(), str_of(x, "name"))))
            .collect();
        Some(Modes {
            current: str_of(o, "currentValue"),
            available,
            config_id: Some(str_of(o, "id")),
        })
    }

    pub fn from_legacy(m: &Value) -> Option<Modes> {
        let available = m
            .get("availableModes")?
            .as_array()?
            .iter()
            .filter_map(|x| Some((x.get("id")?.as_str()?.to_string(), str_of(x, "name"))))
            .collect();
        Some(Modes {
            current: str_of(m, "currentModeId"),
            available,
            config_id: None,
        })
    }

    /// The chip's words: "Mode: {name}".
    pub fn chip(&self) -> String {
        let name = self
            .available
            .iter()
            .find(|(id, _)| *id == self.current)
            .map(|(_, n)| n.as_str())
            .unwrap_or(self.current.as_str());
        format!("Mode: {}", crate::visible::one_line(name))
    }

    /// The shown name of choice `id` (its id when the engine named none).
    pub fn name_of(&self, id: &str) -> String {
        let name = self
            .available
            .iter()
            .find(|(i, n)| i == id && !n.is_empty())
            .map(|(_, n)| n.as_str())
            .unwrap_or(id);
        crate::visible::cut(&crate::visible::one_line(name), SHOWN_LINE)
    }

    /// The choices of `category` renamed by their `field` (`description`) where they have one,
    /// from the same config options (a route's [`crate::engine::RouteSpec::model_name`]).
    pub fn named_by(&mut self, opts: &Value, category: &str, field: &str) {
        let Some(o) = opts.as_array().and_then(|a| {
            a.iter()
                .find(|o| o.get("category").and_then(Value::as_str) == Some(category))
        }) else {
            return;
        };
        let Some(options) = o.get("options").and_then(Value::as_array) else {
            return;
        };
        for (id, name) in self.available.iter_mut() {
            let named = options
                .iter()
                .find(|x| x.get("value").and_then(Value::as_str) == Some(id.as_str()))
                .map(|x| str_of(x, field))
                .filter(|n| !n.trim().is_empty());
            if let Some(n) = named {
                *name = n;
            }
        }
    }

    /// A route's models named as the route says ([`crate::engine::RouteSpec::model_name`],
    /// [`crate::engine::RouteSpec::model_name_drop`]), from the session's config options.
    pub fn named_for(&mut self, rule: &crate::engine::RouteSpec, opts: &Value) {
        if let Some(field) = &rule.model_name {
            self.named_by(opts, "model", field);
        }
        for (_, name) in self.available.iter_mut() {
            for end in &rule.model_name_drop {
                if let Some(head) = name.trim_end().strip_suffix(end.as_str()) {
                    if !head.trim().is_empty() {
                        *name = head.trim_end().to_string();
                    }
                }
            }
        }
    }

    /// Only the choices `rule` allows (a route's models).
    pub fn only(&self, rule: &crate::engine::RouteSpec) -> Modes {
        Modes {
            current: self.current.clone(),
            available: self
                .available
                .iter()
                .filter(|(id, _)| rule.allows(id))
                .cloned()
                .collect(),
            config_id: self.config_id.clone(),
        }
    }
}

/// The stop reason the Workbench records for a turn that was still running when Hideout (or
/// the PC) stopped: no engine said how it ended.
pub const INTERRUPTED: &str = "interrupted";

/// How a turn ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TurnEnd {
    /// ACP `stopReason` (`end_turn`, `max_tokens`, `refusal`, `cancelled`...).
    Stopped(String),
    Failed(Failure),
}

/// (#2015) Why the engine's files couldn't be used to start it. Kept in the turn's failure, so
/// the page line and the transcript say which check failed, not only "not installed".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EngineFilesWhy {
    /// No folder to look in: no setting, and no runtime folder known.
    NoFolder,
    /// The program is not in the folder Hideout looks in by default (the hub's runtime folder):
    /// Claude's program isn't set up on this PC.
    NoProgram,
    /// The folder saved in `engine_install` no longer holds the program (moved, deleted, or the
    /// drive is gone).
    SavedGone,
    /// Windows refused access to the program or its folder (access denied), so it can't
    /// be checked or started.
    Blocked,
    /// This build has no list of the engine's files to check against.
    NotPinned,
    /// A file is missing or differs from its pin; `file` is its name inside the folder.
    Changed { file: String },
    /// The files passed but the engine would not start (the spec, or the system said no).
    CantStart,
}

/// Why a turn or a start failed, one per refusal of plan §5.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Failure {
    /// Auth required, or no key saved.
    NeedsKey,
    /// The key was refused (401).
    KeyRefused,
    /// (W3-4b) A key start: the hub says the app may not read its API key yet (the user hasn't
    /// pressed Allow on the app's card on Hideout's Apps page).
    KeyNotAllowed,
    /// (W3-4b) A key start: the hub couldn't give the saved key (a failure, an answer the app
    /// can't read, a hub with no such call).
    KeyUnreadable,
    /// (W3-4b) A key start: what is saved is not an API key (a sign-in code, say, saved on
    /// Hideout's Apps page). Nothing was started.
    KeyNotApiKey,
    /// Out of credit (402 / credit balance).
    OutOfCredit,
    /// Anthropic could not be reached (a connect failure, a dropped link or a request that
    /// timed out: one next step for all three).
    Offline,
    /// (W3-4c) The account, not the key, is refused (a disabled organization, a permission
    /// error, a 403): a new key from the same account would fail the same way, so Engines'
    /// "didn't accept this key" is not set for it.
    AccountRefused,
    /// (W3-4c) Anthropic is limiting how fast the account can send (429).
    RateLimited,
    /// (W3-4c) Anthropic's service is busy (529, overloaded).
    Overloaded,
    /// The engine is missing or differs from its pins.
    NotInstalled,
    /// (#2015) The engine can't start, and which of its checks said so. The page tells the
    /// cases apart (what to do next differs); the log line has the folder and the file.
    EngineFiles(EngineFilesWhy),
    /// The engine process ended mid-turn.
    EngineStopped,
    /// The engine refused to pick the conversation up.
    ResumeRefused,
    /// The engine would not switch the session to its safe mode, so nothing was sent. Words
    /// (plan §5 style): "Claude couldn't switch this conversation to ask before it acts, so
    /// your message wasn't sent. Press Retry. If it fails again, open Engines and press Test."
    ModeNotSet,
    /// The engine would not use a model this route serves (a route's pin or filter, or it
    /// lists no model to check), so nothing was sent. Words: "Claude wouldn't switch to the
    /// model this conversation runs on, so your message wasn't sent. Press Retry. If it fails
    /// again, open Engines and press Test."
    ModelNotSet,
    /// The local route (plan A3 §4.2 F): the GPU is set aside for a game. At Send nothing
    /// started; `during_reply` when a reply stopped because the reservation began.
    GpuReserved { during_reply: bool },
    /// The local route (gaming fact, slice 2): the hub's `hub.gaming` is on, so no model is
    /// loaded and nothing starts, at Send, Retry, the queue or the warm-up. Words on a failed
    /// turn: "Paused while you're gaming. Turn off Gaming mode in the tray menu, then press
    /// Retry." (the status line and the Engines section say "... to continue.").
    Gaming,
    /// The local route: no model server answers and its command-line tool isn't on this PC.
    /// `server` is the server's name from the route's data.
    ServerMissing { server: String },
    /// The local route: the server's tool is here but nothing answers. The Workbench never
    /// starts the shared server (#1762 parks a hub-side start).
    ServerDown { server: String },
    /// The local route: the server answers, but the tool that loads a model isn't on this PC.
    ToolMissing { server: String },
    /// The local route: none of the route's models is on this PC; `model` is the first's name.
    ModelMissing { model: String, server: String },
    /// The local route: no model on this PC fits the free graphics memory, a known reading
    /// (an unknown one counts as fitting). Sizes in MiB.
    NoFit {
        model: String,
        need_mib: u64,
        free_mib: u64,
    },
    /// The local route: another program's models are loaded and ours doesn't fit beside them (or
    /// the free reading is unknown). `models`: listed ids, for the words; `loads`: what the
    /// user's press may unload, as (model, instance id) pairs with checked ids; `can_unload`:
    /// the server's tool was on this PC; `server`: the server's name from the route's data (said
    /// only where the user must act); `in_use`: the named model another conversation of this app
    /// is starting or replying with, so the press unloads nothing until that ends.
    OtherLoaded {
        models: Vec<String>,
        loads: Vec<(String, String)>,
        can_unload: bool,
        server: String,
        in_use: Option<String>,
    },
    /// The local route: the user's press to unload another program's model failed; `unloaded`:
    /// the models that press had already unloaded.
    UnloadFailed {
        model: String,
        server: String,
        unloaded: Vec<String>,
    },
    /// The local route: the server refused to load the model.
    LoadFailed { model: String, server: String },
    /// The local route: the load didn't finish within its time limit.
    LoadTimedOut {
        model: String,
        server: String,
        limit_s: u64,
    },
    /// The local route: another AI job held the GPU lock past the wait.
    GpuBusy,
    /// The local route (G2a): the model this conversation wants is not the one loaded, the
    /// loaded one is answering in another conversation, and both can't be loaded at once. Nothing
    /// was unloaded or loaded. `busy` and `wanted` are how a sentence names the two ("deep
    /// thinker", "quick helper"; a model's name when it has no role words). Words: "Claude on
    /// this PC is answering in another conversation with the {busy}, and the {wanted} can't run
    /// beside it. Press Retry when that reply is done."
    OtherModelBusy { busy: String, wanted: String },
    /// The local route (SD3): the app's own check of the model before a Send went wrong (a
    /// bug in the check, or its thread couldn't start). The engine is live and nothing was
    /// sent. Words: "The app hit a problem while getting Claude on this PC ready, so your
    /// message wasn't sent. Nothing was lost. Press Retry. If it happens again, open Engines
    /// and press Test."
    ReadyCheck,
    /// (SD3) The app couldn't start the thread that starts Claude, so nothing was sent. Words:
    /// "The app hit a problem while starting Claude, so your message wasn't sent. Nothing was
    /// lost. Press Retry."
    StartProblem,
    /// (#2123 L3e e2) The local model's window can't hold this conversation: its server said the
    /// context size was exceeded. Retrying can't help, so the page offers no Retry.
    ContextFull,
    /// Anything else, with the engine's message (shown as text only).
    Other(String),
}

/// ACP's auth-required error code.
pub const AUTH_REQUIRED: i64 = -32000;
/// ACP's resource-not-found error code (a `session/close` or `session/load` of an unknown id).
pub const NOT_FOUND: i64 = -32002;

impl Failure {
    /// Reads a JSON-RPC error the engine answered a prompt with. The text is sorted by what it
    /// says (the engine's own wording varies), and `Other` keeps it as one plain line with
    /// key-shaped words hidden, so no key the engine echoes is ever shown, logged or kept.
    pub fn classify(code: i64, message: &str) -> Failure {
        let m = message.to_ascii_lowercase();
        let has = |w: &[&str]| w.iter().any(|x| m.contains(x));
        let status = |n: &str| has_status(&m, n);
        if code == AUTH_REQUIRED {
            Failure::NeedsKey
        } else if has(&[
            "disabled organization",
            "organization has been disabled",
            "disabled api key authentication",
        ]) {
            Failure::AccountRefused
        } else if has(&[
            "credit balance",
            "billing",
            "insufficient credit",
            "insufficient_quota",
        ]) || status("402")
        {
            Failure::OutOfCredit
        } else if has(&["permission_error"]) || status("403") {
            Failure::AccountRefused
        } else if has(&[
            "invalid x-api-key",
            "authentication_error",
            "invalid api key",
        ]) || status("401")
        {
            Failure::KeyRefused
        } else if has(&[
            "rate_limit",
            "rate limit",
            "too many requests",
            "request rejected (429)",
        ]) || status("429")
        {
            Failure::RateLimited
        } else if has(&["overloaded"]) || status("529") {
            Failure::Overloaded
        } else if has(&[
            "econnrefused",
            "enotfound",
            "etimedout",
            "econnreset",
            "fetch failed",
            "network",
            "connection error",
            "unable to connect to api",
            "can't reach the api server",
            "no internet route",
            "connection dropped",
            "request timed out",
        ]) {
            Failure::Offline
        } else {
            Failure::Other(crate::env::mask_secrets(&crate::visible::one_line(message)))
        }
    }
}

/// Whether `m` (lower case) holds the HTTP status `n` as a number of its own: not part of a
/// longer run of digits, not glued to letters or an underscore (a request id such as
/// `req_401abc`, a UUID group `a401`), and not a file name or path piece (`C:\x\429.txt`).
fn has_status(m: &str, n: &str) -> bool {
    let b = m.as_bytes();
    let glued = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    m.match_indices(n).any(|(i, _)| {
        let end = i + n.len();
        let before = i == 0 || !(glued(b[i - 1]) || matches!(b[i - 1], b'\\' | b'/'));
        let after = end >= b.len()
            || !(glued(b[end]) || (b[end] == b'.' && b.get(end + 1).is_some_and(|c| glued(*c))));
        before && after
    })
}

/// One item of a turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Item {
    Text(String),
    /// A picture in the reply, between the words before and after it.
    Picture(PictureBlock),
    Thought(String),
    Tool(ToolCall),
    Plan(Vec<PlanEntry>),
    /// A card, with the answer once given.
    Approval {
        approval: Approval,
        answer: Option<Answer>,
    },
    /// The mode changed (by the engine or the user).
    Mode(String),
}

/// One turn: the user's message and what came back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Turn {
    pub user: String,
    pub items: Vec<Item>,
    pub end: Option<TurnEnd>,
}

/// A conversation as drawn: the fold of its transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Thread {
    pub turns: Vec<Turn>,
    pub mode: Option<String>,
    /// The engine's latest context use; None until it reports.
    #[serde(default)]
    pub usage: Option<Usage>,
    /// What the engine runs before the current one reported as their cost, each run's last
    /// figure added (W3-4b): the cost shown for the conversation never falls when an engine
    /// closes and a new one picks the conversation up.
    #[serde(default)]
    pub cost_before: f64,
    /// The current engine run's own latest cost figure.
    #[serde(default)]
    pub cost_run: f64,
    /// The reply pictures met so far: the next one's ordinal.
    #[serde(default)]
    pub pictures_seen: u32,
}

impl Thread {
    /// A new engine run picks the conversation up: what the last one reported is kept.
    pub fn engine_began(&mut self) {
        self.cost_before += self.cost_run;
        self.cost_run = 0.0;
    }

    fn turn(&mut self) -> &mut Turn {
        if self.turns.last().is_none_or(|t| t.end.is_some()) {
            self.turns.push(Turn::default());
        }
        self.turns.last_mut().expect("pushed above")
    }

    /// The user sent `text`: a new turn.
    pub fn send(&mut self, text: &str) {
        self.turns.push(Turn {
            user: text.to_string(),
            ..Turn::default()
        });
    }

    /// The tool call `id` as drawn so far, newest first.
    pub fn tool(&self, id: &str) -> Option<&ToolCall> {
        self.turns
            .iter()
            .rev()
            .flat_map(|t| t.items.iter().rev())
            .find_map(|i| match i {
                Item::Tool(t) if t.id == id => Some(t),
                _ => None,
            })
    }

    /// The pictures update `u` brought in, each with its bytes handed over (the thread keeps
    /// sizes and kinds only). Call right after [`Thread::update`] with the same update. A step's
    /// pictures are all named again whenever its result is, those already taken with no bytes.
    pub fn take_pictures(&mut self, u: &Update) -> Vec<TakenPicture> {
        match u {
            Update::AgentPicture(_) => {
                let turn = self.turns.len().saturating_sub(1);
                match self.turns.last_mut().and_then(|t| t.items.last_mut()) {
                    Some(Item::Picture(p)) => vec![TakenPicture {
                        turn,
                        key: PictureKey::Reply(p.ordinal),
                        kind: p.kind,
                        chars: p.chars,
                        sig: p.sig,
                        data: p.data.take(),
                        link: p.link.take(),
                    }],
                    _ => vec![],
                }
            }
            Update::ToolCall(v) | Update::ToolUpdate(v) => {
                let Some(id) = v.get("toolCallId").and_then(Value::as_str) else {
                    return vec![];
                };
                let found = self.turns.iter_mut().enumerate().rev().find_map(|(n, t)| {
                    t.items.iter_mut().rev().find_map(|i| match i {
                        Item::Tool(c) if c.id == id => Some((n, c)),
                        _ => None,
                    })
                });
                let Some((turn, tool)) = found else {
                    return vec![];
                };
                let id = tool.id.clone();
                tool.pictures
                    .iter_mut()
                    .enumerate()
                    .map(|(k, p)| TakenPicture {
                        turn,
                        key: PictureKey::Step(id.clone(), k),
                        kind: p.kind,
                        chars: p.chars,
                        sig: p.sig,
                        data: p.data.take(),
                        link: p.link.take(),
                    })
                    .collect()
            }
            _ => vec![],
        }
    }

    fn tool_mut(&mut self, id: &str) -> Option<&mut ToolCall> {
        self.turns
            .iter_mut()
            .rev()
            .flat_map(|t| t.items.iter_mut().rev())
            .find_map(|i| match i {
                Item::Tool(t) if t.id == id => Some(t),
                _ => None,
            })
    }

    /// Folds one update in. Text chunks join the item before them when it is the same kind.
    pub fn update(&mut self, u: &Update) {
        match u {
            Update::UserText(t) => {
                let turn = self.turn();
                turn.user.push_str(t);
            }
            Update::AgentText(t) => {
                let turn = self.turn();
                match turn.items.last_mut() {
                    Some(Item::Text(s)) => s.push_str(t),
                    _ => turn.items.push(Item::Text(t.clone())),
                }
            }
            Update::AgentPicture(p) => {
                let n = self.pictures_seen;
                self.pictures_seen = n.saturating_add(1);
                let mut p = p.clone();
                p.ordinal = n;
                self.turn().items.push(Item::Picture(p));
            }
            Update::Thought(t) => {
                let turn = self.turn();
                match turn.items.last_mut() {
                    Some(Item::Thought(s)) => s.push_str(t),
                    _ => turn.items.push(Item::Thought(t.clone())),
                }
            }
            Update::ToolCall(v) | Update::ToolUpdate(v) => {
                let Some(id) = v.get("toolCallId").and_then(Value::as_str) else {
                    return;
                };
                if let Some(t) = self.tool_mut(id) {
                    t.apply(v);
                } else {
                    let mut t = ToolCall::new(id);
                    t.apply(v);
                    self.turn().items.push(Item::Tool(t));
                }
            }
            Update::Plan(p) => self.turn().items.push(Item::Plan(p.clone())),
            Update::Usage(u) => {
                let usage = self.usage.get_or_insert_with(Usage::default);
                usage.merge(u);
                if let (Some(new), Some(shown)) = (&u.cost, usage.cost.as_mut()) {
                    // The figure is the engine run's own; the conversation's is the sum.
                    self.cost_run = new.amount;
                    shown.amount = self.cost_before + self.cost_run;
                }
            }
            Update::Mode(m) => {
                self.mode = Some(m.clone());
                self.turn().items.push(Item::Mode(m.clone()));
            }
            Update::ConfigOptions(v) => {
                if let Some(m) = Modes::from_config_options(v) {
                    self.mode = Some(m.current);
                }
            }
            Update::Other(_) => {}
        }
    }

    /// A card came.
    pub fn approval(&mut self, a: Approval) {
        if let Some(t) = self.tool_mut(&a.tool.id) {
            *t = a.tool.clone();
        }
        self.turn().items.push(Item::Approval {
            approval: a,
            answer: None,
        });
    }

    /// The card for tool call `tool_id` was answered.
    pub fn answered(&mut self, tool_id: &str, answer: Answer) {
        for t in self.turns.iter_mut().rev() {
            for i in t.items.iter_mut().rev() {
                if let Item::Approval {
                    approval,
                    answer: a @ None,
                } = i
                {
                    if approval.tool.id == tool_id {
                        *a = Some(answer);
                        return;
                    }
                }
            }
        }
    }

    /// Whether the engine is compacting the conversation now: a compact call still running in
    /// a turn that hasn't ended.
    pub fn compacting(&self) -> bool {
        self.turns.last().is_some_and(|t| {
            t.end.is_none()
                && t.items
                    .iter()
                    .any(|i| matches!(i, Item::Tool(c) if c.is_compact() && c.running()))
        })
    }

    /// The card for tool call `tool_id` expired unanswered.
    pub fn expired(&mut self, tool_id: &str) {
        self.answered(tool_id, Answer::Expired);
    }

    /// The cards still waiting.
    pub fn waiting(&self) -> usize {
        self.turns
            .iter()
            .flat_map(|t| &t.items)
            .filter(|i| matches!(i, Item::Approval { answer: None, .. }))
            .count()
    }

    /// The running turn ended. A cancelled, failed or interrupted turn ([`INTERRUPTED`]: Hideout
    /// closed during it) leaves no card waiting: each is answered `cancelled`.
    pub fn end(&mut self, end: TurnEnd) {
        let cancelled = matches!(&end, TurnEnd::Stopped(r) if r == "cancelled" || r == INTERRUPTED)
            || matches!(end, TurnEnd::Failed(_));
        let turn = self.turn();
        if cancelled {
            for i in turn.items.iter_mut() {
                if let Item::Approval {
                    answer: a @ None, ..
                } = i
                {
                    *a = Some(Answer::Cancelled);
                }
            }
        }
        turn.end = Some(end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_values_write_hidden_characters_out_and_cut() {
        let mut t = ToolCall::new("t");
        t.apply(&json!({
            "title": "Edit a\u{202E}txt.exe",
            "locations": [{"path": "C:\\w\\a\u{200B}.rs"}],
            "rawInput": {"command": format!("echo hi\nrm -rf {}", "x".repeat(50))}
        }));
        assert_eq!(t.title, "Edit a\u{202E}txt.exe", "stored as received");
        assert_eq!(t.shown_title(), "Edit a\\u{202E}txt.exe");
        assert_eq!(t.shown_paths(), ["C:\\w\\a\\u{200B}.rs"]);
        let c = t.shown_command(20).unwrap();
        assert!(c.starts_with("echo hi\\u{000A}rm -r"), "{c}");
        assert!(c.ends_with("more characters."), "{c}");
    }

    fn upd(v: Value) -> Update {
        Update::parse(&v)
    }

    #[test]
    fn folds_text_tools_and_modes() {
        let mut th = Thread::default();
        th.send("make hello.txt");
        th.update(&upd(
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"On "}}),
        ));
        th.update(&upd(
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"it."}}),
        ));
        th.update(&upd(json!({"sessionUpdate":"tool_call","toolCallId":"t1","title":"Write hello.txt","kind":"edit","status":"pending",
            "content":[{"type":"diff","path":"C:\\w\\hello.txt","oldText":null,"newText":"hi"}]})));
        th.update(&upd(
            json!({"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed"}),
        ));
        th.update(&upd(
            json!({"sessionUpdate":"current_mode_update","currentModeId":"plan"}),
        ));
        th.end(TurnEnd::Stopped("end_turn".into()));
        let t = &th.turns[0];
        assert_eq!(t.user, "make hello.txt");
        assert_eq!(t.items[0], Item::Text("On it.".into()));
        let tool = th.tool("t1").unwrap();
        assert_eq!(tool.status, ToolStatus::Completed);
        assert_eq!(tool.kind, ToolKind::Edit);
        assert_eq!(tool.diffs[0].old_text, None);
        assert_eq!(tool.paths(), vec!["C:\\w\\hello.txt".to_string()]);
        assert_eq!(th.mode.as_deref(), Some("plan"));
    }

    #[test]
    fn approval_labels_and_answers() {
        let p = json!({"sessionId":"s","toolCall":{"toolCallId":"t2","title":"dir","kind":"execute","rawInput":{"command":"dir"}},
            "options":[{"optionId":"a1","name":"Allow","kind":"allow_once"},
                       {"optionId":"a2","name":"Always allow dir in this folder","kind":"allow_always"},
                       {"optionId":"r1","name":"Reject","kind":"reject_once"},
                       {"optionId":"r2","name":"Never allow dir","kind":"reject_always"}]});
        let a = Approval::parse(&p, None).unwrap();
        assert_eq!(a.card(), Card::Command);
        assert_eq!(a.tool.command().as_deref(), Some("dir"));
        let labels: Vec<String> = a.options.iter().map(ApprovalOption::label).collect();
        assert_eq!(
            labels,
            [
                "Allow",
                "Always allow dir in this folder",
                "Deny",
                "Never allow dir"
            ]
        );
        assert_eq!(
            Answer::Selected("a1".into()).to_json(),
            json!({"outcome":{"outcome":"selected","optionId":"a1"}})
        );
        let mut th = Thread::default();
        th.send("x");
        th.approval(a);
        assert_eq!(th.waiting(), 1);
        th.end(TurnEnd::Stopped("cancelled".into()));
        assert_eq!(
            th.waiting(),
            0,
            "a cancelled turn answers its cards cancelled"
        );
    }

    #[test]
    fn modes_prefer_config_options() {
        let r = json!({"sessionId":"s",
            "modes":{"currentModeId":"default","availableModes":[{"id":"default","name":"Manual"}]},
            "configOptions":[{"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":"acceptEdits",
                "options":[{"value":"default","name":"Manual"},{"value":"acceptEdits","name":"Accept edits"}]}]});
        let m = Modes::from_session(&r).unwrap();
        assert_eq!(m.config_id.as_deref(), Some("mode"));
        assert_eq!(m.chip(), "Mode: Accept edits");
        let legacy = json!({"modes":{"currentModeId":"plan","availableModes":[{"id":"plan","name":"Plan"}]}});
        let m = Modes::from_session(&legacy).unwrap();
        assert_eq!(m.config_id, None);
        assert_eq!(m.chip(), "Mode: Plan");
    }

    #[test]
    fn diffs_are_shown_as_bounded_plain_lines_with_context() {
        let old: String = (1..=10).map(|i| format!("line {i}\n")).collect();
        let new = old.replace("line 5\n", "line five\u{1b}[2J\u{202E}\n");
        let d = Diff {
            path: "C:\\w\\a\u{200B}.txt".into(),
            old_text: Some(old),
            new_text: new,
        };
        assert_eq!(d.shown_path(), "C:\\w\\a\\u{200B}.txt");
        let lines = d.shown_lines();
        use LineKind::*;
        let kinds: Vec<LineKind> = lines.iter().map(|(k, _)| *k).collect();
        assert_eq!(
            kinds,
            [Gap, Same, Same, Same, Del, Add, Same, Same, Same, Gap]
        );
        assert_eq!(lines[1].1, "line 2");
        assert_eq!(lines[4].1, "line 5");
        assert_eq!(
            lines[5].1, "line five[2J\\u{202E}",
            "controls dropped, bidi written"
        );
        // A new file: every line added; a huge one is cut with a count.
        let big = Diff {
            path: "n".into(),
            old_text: None,
            new_text: "x\n".repeat(5000),
        };
        let lines = big.shown_lines();
        assert_eq!(lines.len(), crate::visible::BLOCK.lines);
        assert!(lines[..399].iter().all(|(k, _)| *k == Add));
        assert_eq!(lines[399], (Gap, "…and 4601 more lines.".into()));
        assert_eq!(big.shown_old(), None);
        assert!(big.shown_new().ends_with("more lines."));
    }

    #[test]
    fn plans_usage_and_compaction_are_read() {
        let mut th = Thread::default();
        th.send("/compact keep the file list");
        assert!(th.usage.is_none(), "no reading is None, never 0");
        th.update(&upd(json!({"sessionUpdate": "plan", "entries": [
            {"content": "Read a\nfile", "status": "completed", "priority": "high"},
            {"content": "Edit it", "status": "in_progress", "priority": "medium"}]})));
        // A0 S1: the compact call, then usage with and without cost.
        th.update(&upd(
            json!({"sessionUpdate": "tool_call", "toolCallId": "c1",
            "title": "Compact conversation", "kind": "think", "status": "in_progress",
            "_meta": {"claudeCode": {"toolName": "compact"}}}),
        ));
        assert!(th.compacting());
        th.update(&upd(
            json!({"sessionUpdate": "usage_update", "used": 3753, "size": 262144,
            "cost": {"amount": 0.51, "currency": "USD"}}),
        ));
        th.update(&upd(
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed"}),
        ));
        th.update(&upd(
            json!({"sessionUpdate": "usage_update", "used": 3186, "size": 262144}),
        ));
        assert!(!th.compacting());
        let u = th.usage.clone().unwrap();
        assert_eq!((u.used, u.size), (Some(3186), Some(262144)));
        assert_eq!(
            u.cost.unwrap().amount,
            0.51,
            "a report without cost keeps the last"
        );
        let Item::Plan(p) = &th.turns[0].items[0] else {
            panic!("{:?}", th.turns[0].items)
        };
        let (shown, more) = shown_plan(p);
        assert_eq!(
            shown,
            [
                (PlanStatus::Completed, "Read a file".to_string()),
                (PlanStatus::InProgress, "Edit it".to_string())
            ]
        );
        assert_eq!(more, 0);
        assert!(th.tool("c1").unwrap().is_compact());
        th.update(&upd(
            json!({"sessionUpdate": "tool_call", "toolCallId": "c2",
            "title": "Compact conversation", "kind": "think", "status": "in_progress"}),
        ));
        assert!(th.compacting(), "by title and kind, with no _meta");
        th.end(TurnEnd::Stopped("end_turn".into()));
        assert!(!th.compacting(), "an ended turn compacts no more");
    }

    fn img(mime: &str, data: &str) -> Value {
        json!({"type": "image", "mimeType": mime, "data": data})
    }

    #[test]
    fn a_picture_block_is_read_by_its_claimed_kind_and_keeps_its_bytes_only_when_shown() {
        let p = picture_block(&img("image/png", "iVBORw0KGgo=")).unwrap();
        assert_eq!(p.kind, PictureKind::Png);
        assert_eq!((p.chars, p.data.as_deref()), (12, Some("iVBORw0KGgo=")));
        // Case and parameters of the claim are dropped; jpg is jpeg.
        let j = picture_block(&img(" IMAGE/JPG ; q=1", "AAAA")).unwrap();
        assert_eq!(j.kind, PictureKind::Jpeg);
        // A drawing in text is never kept for decoding; its size is.
        let svg = picture_block(&img("image/svg+xml", "PHN2Zz48L3N2Zz4=")).unwrap();
        assert_eq!(
            (svg.kind, svg.chars, svg.data),
            (PictureKind::Svg, 16, None)
        );
        // Other kinds, a missing claim, a long or control-character claim.
        for m in [
            "image/bmp",
            "",
            "text/plain",
            "image/png\u{1b}[31m",
            &"image/png".repeat(9),
        ] {
            assert_eq!(
                picture_block(&img(m, "AAAA")).unwrap().kind,
                PictureKind::Other,
                "{m:?}"
            );
        }
        let none = picture_block(&json!({"type": "image", "data": "AAAA"})).unwrap();
        assert_eq!((none.kind, none.data), (PictureKind::Other, None));
        // Data that is not text is a picture with no bytes and no size.
        for d in [json!(7), json!({"a": 1}), json!(null), json!("")] {
            let b = json!({"type": "image", "mimeType": "image/png", "data": d});
            let p = picture_block(&b).unwrap();
            assert_eq!((p.chars, p.data), (0, None), "{d}");
        }
        // Over the limit: the size is said, the bytes are not kept.
        let big = "A".repeat(MAX_PICTURE_CHARS + 1);
        let p = picture_block(&img("image/png", &big)).unwrap();
        assert_eq!((p.chars, p.data), (MAX_PICTURE_CHARS + 1, None));
        let edge = "A".repeat(MAX_PICTURE_CHARS);
        assert!(picture_block(&img("image/png", &edge))
            .unwrap()
            .data
            .is_some());
        // An embedded picture file, and not an embedded text one.
        let r = json!({"type": "resource", "resource": {"uri": "file:///x.png",
            "mimeType": "image/png", "blob": "iVBORw0KGgo="}});
        assert_eq!(picture_block(&r).unwrap().kind, PictureKind::Png);
        let t = json!({"type": "resource", "resource": {"uri": "file:///x.txt",
            "mimeType": "text/plain", "text": "hi"}});
        assert_eq!(picture_block(&t), None);
        let blob_text = json!({"type": "resource", "resource": {"mimeType": "text/plain",
            "blob": "AAAA"}});
        assert_eq!(picture_block(&blob_text), None);
        // Words and linked files are not inline pictures.
        assert_eq!(picture_block(&json!({"type": "text", "text": "hi"})), None);
        let link = json!({"type": "resource_link", "uri": "file:///C:/x.png"});
        assert_eq!(picture_block(&link), None);
        assert_eq!(block_text(&link).as_deref(), Some("file:///C:/x.png"));
        let by_uri = json!({"type": "image", "mimeType": "image/png", "uri": "file:///C:/x.png"});
        assert_eq!(picture_block(&by_uri), None);
        assert_eq!(block_text(&img("image/png", "AAAA")), None);
    }

    #[test]
    fn a_reply_picture_keeps_its_place_between_the_words_and_never_serialises_its_bytes() {
        let chunk = |c: Value| {
            Update::parse(&json!({"sessionUpdate": "agent_message_chunk", "content": c}))
        };
        let words = |t: &str| chunk(json!({"type": "text", "text": t}));
        let mut th = Thread::default();
        th.send("look");
        th.update(&words("Here it is."));
        let pic = chunk(img("image/png", "iVBORw0KGgo="));
        assert!(matches!(pic, Update::AgentPicture(_)));
        th.update(&pic);
        th.update(&words("And another."));
        th.update(&pic);
        let items = &th.turns[0].items;
        assert_eq!(items.len(), 4);
        assert_eq!(items[0], Item::Text("Here it is.".into()));
        assert!(matches!(&items[1], Item::Picture(p) if p.ordinal == 0));
        assert_eq!(items[2], Item::Text("And another.".into()));
        assert!(matches!(&items[3], Item::Picture(p) if p.ordinal == 1));
        // The bytes go to the one that takes them, once.
        let got = th.take_pictures(&pic);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].key, PictureKey::Reply(1));
        assert_eq!(got[0].data.as_deref(), Some("iVBORw0KGgo="));
        assert_eq!(th.take_pictures(&pic)[0].data, None);
        let text = serde_json::to_string(&th).unwrap();
        assert!(!text.contains("iVBOR"), "{text}");
    }

    #[test]
    fn a_steps_pictures_are_replaced_with_its_result_and_named_by_place() {
        let mut th = Thread::default();
        th.send("read it");
        let step = |content: Value| {
            Update::ToolCall(
                json!({"toolCallId": "r1", "title": "Read fox.png", "kind": "read",
                "status": "completed", "content": content}),
            )
        };
        let words = json!({"type": "content", "content": {"type": "text", "text": "ok"}});
        let one = json!({"type": "content", "content": img("image/png", "iVBORw0KGgo=")});
        let two = json!({"type": "content", "content": img("image/jpeg", "/9j/4AAQ")});
        let u = step(json!([words, one, two]));
        th.update(&u);
        let t = th.tool("r1").unwrap();
        assert_eq!(t.text, ["ok"]);
        assert_eq!(t.pictures.len(), 2);
        let got = th.take_pictures(&u);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].key, PictureKey::Step("r1".into(), 0));
        assert_eq!(got[1].key, PictureKey::Step("r1".into(), 1));
        assert_eq!(got[1].kind, PictureKind::Jpeg);
        assert!(got.iter().all(|g| g.data.is_some() && g.turn == 0));
        // An update with no content leaves the pictures (and their taken bytes) alone.
        let status = Update::ToolUpdate(json!({"toolCallId": "r1", "status": "completed"}));
        th.update(&status);
        let again = th.take_pictures(&status);
        assert_eq!(again.len(), 2);
        assert!(again.iter().all(|g| g.data.is_none()));
        // A new result replaces the list.
        let u = Update::ToolUpdate(json!({"toolCallId": "r1", "content": [one]}));
        th.update(&u);
        assert_eq!(th.tool("r1").unwrap().pictures.len(), 1);
        // No more than the model keeps.
        let many: Vec<Value> = (0..MAX_STEP_PICTURES + 5).map(|_| one.clone()).collect();
        th.update(&Update::ToolUpdate(
            json!({"toolCallId": "r1", "content": many}),
        ));
        assert_eq!(th.tool("r1").unwrap().pictures.len(), MAX_STEP_PICTURES);
        // Pictures in thoughts and the user's words stay out of the words.
        let thought = Update::parse(&json!({"sessionUpdate": "agent_thought_chunk",
            "content": img("image/png", "AAAA")}));
        assert_eq!(thought, Update::Thought(String::new()));
    }

    #[test]
    fn a_card_holds_no_picture_bytes() {
        let params = json!({"sessionId": "s", "toolCall": {"toolCallId": "t1", "title": "Write a.png",
            "kind": "edit", "content": [{"type": "content",
                "content": img("image/png", "iVBORw0KGgo=")}]},
            "options": [{"optionId": "a", "name": "Allow", "kind": "allow_once"}]});
        let a = Approval::parse(&params, None).unwrap();
        assert_eq!(a.tool.pictures.len(), 1);
        assert_eq!(
            (a.tool.pictures[0].chars, a.tool.pictures[0].data.as_deref()),
            (12, None)
        );
        let text = format!("{a:?}");
        assert!(!text.contains("iVBOR"), "{text}");
    }

    #[test]
    fn a_picture_block_names_its_size_and_never_its_bytes_when_printed() {
        let p = picture_block(&img("image/png", "iVBORw0KGgo=")).unwrap();
        let text = format!("{p:?}");
        assert!(
            text.contains("chars: 12") && !text.contains("iVBOR"),
            "{text}"
        );
        let q = picture_block(&img("image/png", "iVBORw0KGgp=")).unwrap();
        assert_ne!(p.sig, q.sig, "the same size, another picture");
        assert_eq!(
            p.sig,
            picture_block(&img("image/png", "iVBORw0KGgo="))
                .unwrap()
                .sig
        );
    }

    #[test]
    fn a_picture_block_is_left_out_of_the_words_and_named_without_its_bytes() {
        let img = json!({"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="});
        assert_eq!(block_text(&img), None);
        let why = skipped_picture(&img).unwrap();
        assert!(why.starts_with("image/png, 12 characters"), "{why}");
        assert!(!why.contains("iVBOR"), "the bytes are never logged");
        assert_eq!(
            skipped_picture(&json!({"type": "text", "text": "hi"})),
            None
        );
        let odd = json!({"type": "image", "mimeType": "x\u{1b}[31m"});
        assert!(skipped_picture(&odd).unwrap().starts_with("unknown type"));
        // A reply's picture is a picture now; one in a thought is still left out (and logged).
        let u = Update::parse(&json!({"sessionUpdate": "agent_message_chunk", "content": img}));
        assert!(matches!(u, Update::AgentPicture(_)), "{u:?}");
        let u = Update::parse(&json!({"sessionUpdate": "agent_thought_chunk", "content": img}));
        assert_eq!(u, Update::Thought(String::new()));
        let u = Update::parse(&json!({"sessionUpdate": "user_message_chunk", "content": img}));
        assert_eq!(u, Update::UserText(String::new()));
        // A link to a picture file is a picture; the Workbench checks its path.
        let linked = json!({"type": "image", "mimeType": "image/png", "uri": "file:///a.png"});
        let u = Update::parse(&json!({"sessionUpdate": "agent_message_chunk", "content": linked}));
        assert!(matches!(u, Update::AgentPicture(_)), "{u:?}");
        assert!(skipped_picture(&linked)
            .unwrap()
            .starts_with("image/png, 0 characters"));
        // A step's picture is kept on the step, and is no words.
        let mut t = ToolCall::new("r");
        t.apply(&json!({"content": [{"type": "content", "content": img}]}));
        assert!(t.shown_text().is_empty());
        assert_eq!(t.pictures.len(), 1);
    }

    #[test]
    fn only_a_file_link_to_a_picture_is_a_linked_picture() {
        let link = |uri: &str, mime: Option<&str>| {
            let mut b = json!({"type": "resource_link", "uri": uri});
            if let Some(m) = mime {
                b["mimeType"] = json!(m);
            }
            b
        };
        for (uri, mime, kind) in [
            ("file:///C:/a/fox.png", None, PictureKind::Png),
            ("FILE:///C:/a/fox.JPG", None, PictureKind::Jpeg),
            ("file:///C:/a/fox", Some("image/webp"), PictureKind::WebP),
            (
                "file:///C:/a/fox.svg",
                Some("image/svg+xml"),
                PictureKind::Svg,
            ),
            ("file://server/share/fox.gif", None, PictureKind::Gif),
        ] {
            let p = linked_picture(&link(uri, mime)).unwrap_or_else(|| panic!("{uri}"));
            assert_eq!((p.kind, p.chars), (kind, uri.len()), "{uri}");
            assert_eq!(p.link.as_deref(), Some(uri));
            assert!(!format!("{p:?}").contains("fox"));
            assert!(!serde_json::to_string(&p).unwrap().contains("fox"));
        }
        let long = format!("file:///C:/{}.png", "a".repeat(MAX_LINK_BYTES));
        for (uri, mime) in [
            ("https://example.invalid/fox.png", Some("image/png")),
            ("http://example.invalid/fox.png", None),
            ("data:image/png;base64,AAAA", Some("image/png")),
            ("C:\\a\\fox.png", None),
            ("file:///C:/a/notes.txt", None),
            ("file:///C:/a/fox.svg", None),
            (long.as_str(), None),
        ] {
            assert_eq!(linked_picture(&link(uri, mime)), None, "{uri}");
            assert_eq!(block_text(&link(uri, mime)).as_deref(), Some(uri));
        }
        // A picture that is only a web address is that address as words, not an empty gap.
        let web = json!({"type": "image", "mimeType": "image/png",
            "uri": "https://example.invalid/fox.png"});
        assert_eq!(
            block_text(&web).as_deref(),
            Some("https://example.invalid/fox.png")
        );
        // In a step's result a picture link is a picture; another link stays words.
        let mut t = ToolCall::new("r");
        t.apply(&json!({"content": [
            {"type": "content", "content": link("file:///C:/a/fox.png", None)},
            {"type": "content", "content": link("https://example.invalid/a.png", None)}]}));
        assert_eq!(t.pictures.len(), 1);
        assert_eq!(t.text, ["https://example.invalid/a.png"]);
    }

    #[test]
    fn a_plan_to_approve_is_bounded_plain_text() {
        let mut t = ToolCall::new("p");
        t.apply(&json!({"title": "Approve Plan", "kind": "switch_mode",
            "content": [{"type": "content", "content": {"type": "text",
                "text": "1. Read\r\n2. Edit\u{1b}[31m\u{202E}"}}]}));
        assert_eq!(
            t.shown_plan().as_deref(),
            Some("1. Read\n2. Edit[31m\\u{202E}")
        );
        let mut t = ToolCall::new("q");
        t.apply(&json!({"kind": "switch_mode", "rawInput": {"plan": "Only this"}}));
        assert_eq!(t.shown_plan().as_deref(), Some("Only this"));
        let mut t = ToolCall::new("r");
        t.apply(&json!({"kind": "edit", "rawInput": {"plan": "not a plan"}}));
        assert_eq!(t.shown_plan(), None);
    }

    #[test]
    fn a_routes_models_are_its_own() {
        let r = json!({"configOptions": [
            {"id": "model", "category": "model", "currentValue": "opus", "options": [
                {"value": "default", "name": "Default (recommended)"},
                {"value": "opus", "name": "qwen (opus)"},
                {"value": "fable", "name": "Fable 5.2"}]}]});
        let m = Modes::models_of(&r).unwrap();
        assert_eq!(m.config_id.as_deref(), Some("model"));
        let local = &crate::claude_agent().routes[crate::ROUTE_LOCAL];
        let only = m.only(local);
        assert_eq!(
            only.available,
            [("default".into(), "Default (recommended)".into())]
        );
        assert_eq!(only.name_of("default"), "Default (recommended)");
        assert_eq!(
            m.only(&crate::claude_agent().routes[crate::ROUTE_KEY])
                .available
                .len(),
            3
        );
        assert_eq!(Answer::Expired.to_json(), Answer::Cancelled.to_json());
    }

    #[test]
    fn a_routes_models_are_named_as_its_data_says() {
        // A0's local model choice: the server's model in the description, with the SDK's
        // context-window hint "[1m]" on the end.
        let opts = json!([{"id": "model", "category": "model", "currentValue": "default",
            "options": [
                {"value": "default", "name": "Default (recommended)",
                    "description": "qwen/qwen4-35b-a3b[1m]"},
                {"value": "fable", "name": "Fable 5.2", "description": "Fable 5.2 · Most capable"}]}]);
        let local = &crate::claude_agent().routes[crate::ROUTE_LOCAL];
        let mut m = Modes::from_category(&opts, "model").unwrap().only(local);
        m.named_for(local, &opts);
        assert_eq!(m.name_of("default"), "qwen/qwen4-35b-a3b");
        // Only the route's endings, only at the end, never the whole name.
        let rule = crate::engine::RouteSpec {
            model_name_drop: vec!["[1m]".into()],
            ..Default::default()
        };
        let named = |name: &str| {
            let mut m = Modes {
                current: "x".into(),
                available: vec![("x".into(), name.into())],
                config_id: None,
            };
            m.named_for(&rule, &json!([]));
            m.available[0].1.clone()
        };
        assert_eq!(named("model[1m] "), "model");
        assert_eq!(named("a[1m]b"), "a[1m]b");
        assert_eq!(named("[1m]"), "[1m]");
        assert_eq!(named("model[2m]"), "model[2m]");
        // The key route names models by their names and drops nothing.
        let key = &crate::claude_agent().routes[crate::ROUTE_KEY];
        let mut all = Modes::from_category(&opts, "model").unwrap();
        all.named_for(key, &opts);
        assert_eq!(all.name_of("default"), "Default (recommended)");
    }

    #[test]
    fn classifies_errors() {
        assert_eq!(
            Failure::classify(AUTH_REQUIRED, "Authentication required"),
            Failure::NeedsKey
        );
        assert_eq!(
            Failure::classify(-32603, "API Error: 401 invalid x-api-key"),
            Failure::KeyRefused
        );
        assert_eq!(
            Failure::classify(-32603, "Your credit balance is too low"),
            Failure::OutOfCredit
        );
        assert_eq!(
            Failure::classify(-32603, "fetch failed: ECONNREFUSED"),
            Failure::Offline
        );
        for (text, want) in [
            ("API Error: 429 rate_limit_error", Failure::RateLimited),
            ("Request rejected (429)", Failure::RateLimited),
            ("API Error: 529 overloaded_error", Failure::Overloaded),
            (
                "Unable to connect to API (ConnectionRefused)",
                Failure::Offline,
            ),
            ("Request timed out.", Failure::Offline),
            (
                "This organization has been disabled.",
                Failure::AccountRefused,
            ),
            ("disabled organization", Failure::AccountRefused),
            ("API Error: 403 forbidden", Failure::AccountRefused),
            ("permission_error: not allowed", Failure::AccountRefused),
            ("API Error: 401 invalid x-api-key", Failure::KeyRefused),
            // The first match wins: a disabled organization that mentions billing.
            (
                "disabled organization, see billing",
                Failure::AccountRefused,
            ),
            (
                "Your credit balance is too low to access the API",
                Failure::OutOfCredit,
            ),
        ] {
            assert_eq!(Failure::classify(-32603, text), want, "{text}");
        }
        // A number glued to letters, an underscore, a path or a file name is not a status.
        for text in [
            r"ENOENT: C:\notes\429.txt",
            "no such file /tmp/403.log",
            "req_401abc failed",
            "request id req_01a403bc",
            "id 3f2a1c9e-a401-4b3d-8c5e-0123456789ab",
            "x529 and 529x",
        ] {
            assert!(
                matches!(Failure::classify(-32603, text), Failure::Other(_)),
                "{text}"
            );
        }
        // A real status next to punctuation still is one.
        assert_eq!(
            Failure::classify(-32603, "API Error: 429."),
            Failure::RateLimited
        );
        // A number inside a longer one is not a status.
        assert!(matches!(
            Failure::classify(-32603, "port 15290 and id 4290"),
            Failure::Other(_)
        ));
        assert_eq!(
            Failure::classify(-32603, "odd\u{202E}"),
            Failure::Other("odd\\u{202E}".into())
        );
    }
}
