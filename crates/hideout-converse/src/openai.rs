//! OpenAI-compatible chat adapter (#2123 L2), text only, LM Studio first. UI-free and
//! transport-free: it builds the request from conversation references, and turns the bytes of a
//! streamed answer into neutral events. Nothing here opens a socket; the caller moves the bytes.
//!
//! Rules this module keeps:
//! - Loopback only: an `Endpoint` is made only for `127.0.0.1`, `localhost` or `[::1]`, over
//!   plain http. Any other host is refused. There is no hosted fallback.
//! - A turn is complete only when the provider said why it stopped (a `finish_reason`). A stream
//!   that ends early, breaks, carries a malformed chunk or an error is `Incomplete`; its partial
//!   text is available for display but can never be turned into a recorded assistant turn.
//!   Cancelling is dropping the stream (or `cancel`), which records nothing.
//! - A missing reading is never zero: usage numbers and capabilities are `Option` / `Reading`,
//!   and unknown means unavailable.

use crate::convo::SentRecord;
use crate::graph::{Graph, NodeId, Role};
use serde_json::{json, Map, Value};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

// ---------------------------------------------------------------- errors

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterError {
    /// The address is not loopback http, or is not a plain `http://host[:port][/path]`.
    BadEndpoint(String),
    /// A referenced node is not in the graph.
    UnknownNode(NodeId),
    /// Text only: tool turns are not sent by this adapter.
    UnsupportedRole(NodeId),
    /// The request has no messages.
    EmptyRequest,
    /// The provider answered with an error status or an error object.
    Server {
        status: Option<u16>,
        message: String,
    },
    /// A streamed chunk could not be understood.
    Malformed(String),
    /// A line, event or answer passed a size limit.
    TooLarge(String),
}

impl std::fmt::Display for AdapterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AdapterError::BadEndpoint(s) => write!(f, "endpoint refused: {s}"),
            AdapterError::UnknownNode(n) => write!(f, "request: no node {n}"),
            AdapterError::UnsupportedRole(n) => {
                write!(f, "request: node {n} is a tool turn (text only)")
            }
            AdapterError::EmptyRequest => write!(f, "request: no messages"),
            AdapterError::Server { status, message } => match status {
                Some(s) => write!(f, "provider error {s}: {message}"),
                None => write!(f, "provider error: {message}"),
            },
            AdapterError::Malformed(s) => write!(f, "malformed stream chunk: {s}"),
            AdapterError::TooLarge(s) => write!(f, "stream too large: {s}"),
        }
    }
}

impl std::error::Error for AdapterError {}

// ---------------------------------------------------------------- endpoint (loopback only)

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    host: LoopbackHost,
    port: u16,
    base_path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoopbackHost {
    Localhost,
    V4,
    V6,
}

impl Endpoint {
    /// LM Studio's default.
    pub const DEFAULT_PORT: u16 = 1234;

    /// Accepts `http://127.0.0.1:1234`, `http://localhost:1234/v1`, `http://[::1]:1234/v1`. The
    /// port defaults to 1234 and the path to `/v1`. Anything else is refused: other hosts,
    /// other schemes, credentials, query strings, odd characters.
    pub fn parse(addr: &str) -> Result<Endpoint, AdapterError> {
        let bad = |why: &str| AdapterError::BadEndpoint(format!("{why} ({addr:?})"));
        let rest = addr
            .strip_prefix("http://")
            .ok_or_else(|| bad("only http:// to this PC"))?;
        if rest
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\' || c == '?' || c == '#')
        {
            return Err(bad("unexpected character"));
        }
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        if authority.contains('@') {
            return Err(bad("credentials are not allowed"));
        }
        let (host_s, port_s) = if let Some(r) = authority.strip_prefix('[') {
            let end = r.find(']').ok_or_else(|| bad("unclosed ["))?;
            let after = &r[end + 1..];
            let port = match after.strip_prefix(':') {
                Some(p) => Some(p),
                None if after.is_empty() => None,
                None => return Err(bad("text after ]")),
            };
            (&authority[..end + 2], port)
        } else {
            match authority.split_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (authority, None),
            }
        };
        let host = match host_s.to_ascii_lowercase().as_str() {
            "localhost" => LoopbackHost::Localhost,
            "127.0.0.1" => LoopbackHost::V4,
            "[::1]" => LoopbackHost::V6,
            _ => return Err(bad("not a loopback host")),
        };
        let port = match port_s {
            None => Self::DEFAULT_PORT,
            Some(p) => match p.parse::<u16>() {
                Ok(n) if n != 0 && !p.starts_with('+') => n,
                _ => return Err(bad("bad port")),
            },
        };
        let base_path = if path.is_empty() || path == "/" {
            "/v1".to_string()
        } else {
            // One leading `/`, then plain segments: no empty segment (so no `//host` that a
            // URL join could read as a new authority), no `.` or `..`, no `%` (encoded dots
            // or slashes), printable ASCII only. A single trailing `/` is dropped.
            let inner = path.strip_prefix('/').unwrap_or(path);
            let inner = inner.strip_suffix('/').unwrap_or(inner);
            let plain = inner
                .bytes()
                .all(|b| (0x21..=0x7e).contains(&b) && b != b'%');
            if !plain
                || inner
                    .split('/')
                    .any(|s| s.is_empty() || s == "." || s == "..")
            {
                return Err(bad("bad path"));
            }
            format!("/{inner}")
        };
        Ok(Endpoint {
            host,
            port,
            base_path,
        })
    }

    /// Where to connect. `localhost` maps to the loopback address itself, so a transport never
    /// asks DNS (or a hosts file) where it is.
    pub fn socket_addr(&self) -> SocketAddr {
        let ip = match self.host {
            LoopbackHost::Localhost | LoopbackHost::V4 => IpAddr::V4(Ipv4Addr::LOCALHOST),
            LoopbackHost::V6 => IpAddr::V6(Ipv6Addr::LOCALHOST),
        };
        SocketAddr::new(ip, self.port)
    }

    /// Request path, e.g. `/v1/chat/completions`.
    pub fn chat_path(&self) -> String {
        format!("{}/chat/completions", self.base_path)
    }

    /// Value for the `Host` header.
    pub fn host_header(&self) -> String {
        let h = match self.host {
            LoopbackHost::Localhost => "localhost",
            LoopbackHost::V4 => "127.0.0.1",
            LoopbackHost::V6 => "[::1]",
        };
        format!("{h}:{}", self.port)
    }
}

// ---------------------------------------------------------------- request

#[derive(Debug, Clone, PartialEq)]
pub struct RequestOptions {
    pub model: String,
    /// Ask for a usage chunk at the end of the stream.
    pub include_usage: bool,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f64>,
}

impl RequestOptions {
    pub fn new(model: impl Into<String>) -> RequestOptions {
        RequestOptions {
            model: model.into(),
            include_usage: true,
            max_tokens: None,
            temperature: None,
        }
    }
}

/// The JSON body of a streaming chat request, built from node references: the ids go in order,
/// the text comes from the graph. Text only; a tool turn is refused.
pub fn request_from_refs(
    graph: &Graph,
    refs: &[NodeId],
    opts: &RequestOptions,
) -> Result<String, AdapterError> {
    if refs.is_empty() {
        return Err(AdapterError::EmptyRequest);
    }
    let mut messages = Vec::with_capacity(refs.len());
    for &id in refs {
        let n = graph.get(id).ok_or(AdapterError::UnknownNode(id))?;
        if n.role == Role::Tool {
            return Err(AdapterError::UnsupportedRole(id));
        }
        messages.push(json!({ "role": n.role.as_str(), "content": n.text }));
    }
    Ok(body_of(messages, opts))
}

/// (#2123 L3e e2) The request of a conversation that was copied from another kind: `intro` goes
/// first as one system message (said to the model, never a node of the graph), then the user's
/// messages and the replies' text in order. Messages that follow each other with the same role
/// (a copy has lost the steps between them) are joined with a blank line, so the roles alternate
/// as every model's template expects; replies before the first user message are left out. Text only: a tool node is refused, never sent.
pub fn request_joined(
    graph: &Graph,
    refs: &[NodeId],
    opts: &RequestOptions,
    intro: Option<&str>,
) -> Result<String, AdapterError> {
    if refs.is_empty() {
        return Err(AdapterError::EmptyRequest);
    }
    let mut turns: Vec<(&'static str, String)> = Vec::with_capacity(refs.len());
    for &id in refs {
        let n = graph.get(id).ok_or(AdapterError::UnknownNode(id))?;
        if n.role == Role::Tool {
            return Err(AdapterError::UnsupportedRole(id));
        }
        match turns.last_mut() {
            Some((role, text)) if *role == n.role.as_str() => {
                text.push_str("\n\n");
                text.push_str(&n.text);
            }
            _ => turns.push((n.role.as_str(), n.text.clone())),
        }
    }
    // A copy can begin with replies (the user's first message was an unreadable part of the
    // original): they are left out, so the history starts with a user turn as templates expect.
    // No text of the user is lost by it, and a request with no user turn at all keeps them.
    if let Some(first_user) = turns.iter().position(|(r, _)| *r == "user") {
        turns.drain(..first_user);
    }
    let mut messages = Vec::with_capacity(turns.len() + 1);
    if let Some(line) = intro {
        messages.push(json!({ "role": "system", "content": line }));
    }
    for (role, text) in turns {
        messages.push(json!({ "role": role, "content": text }));
    }
    Ok(body_of(messages, opts))
}

fn body_of(messages: Vec<Value>, opts: &RequestOptions) -> String {
    let mut body = Map::new();
    body.insert("model".into(), json!(opts.model));
    body.insert("messages".into(), Value::Array(messages));
    body.insert("stream".into(), json!(true));
    if opts.include_usage {
        body.insert("stream_options".into(), json!({ "include_usage": true }));
    }
    if let Some(m) = opts.max_tokens {
        body.insert("max_tokens".into(), json!(m));
    }
    if let Some(t) = opts.temperature {
        body.insert("temperature".into(), json!(t));
    }
    Value::Object(body).to_string()
}

/// The same request from a stored sent record, so a resend or a replay of a turn sends exactly
/// the nodes that turn originally sent.
pub fn request_from_sent(
    graph: &Graph,
    sent: &SentRecord,
    opts: &RequestOptions,
) -> Result<String, AdapterError> {
    request_from_refs(graph, &sent.refs, opts)
}

/// The references a new turn at `leaf` would send: the root-to-leaf path. Store them with
/// `Recorder::record_sent` when sending.
pub fn refs_for_leaf(graph: &Graph, leaf: NodeId) -> Result<Vec<NodeId>, AdapterError> {
    graph
        .path(leaf)
        .map_err(|_| AdapterError::UnknownNode(leaf))
}

// ---------------------------------------------------------------- events

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishReason {
    Stop,
    Length,
    ToolCalls,
    ContentFilter,
    /// A reason this adapter does not know. Never completes a turn.
    Other,
}

/// Token counts as the provider reported them. A count the provider left out is `None`, never 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEvent {
    /// Text to append to the assistant turn.
    Delta(String),
    Finish(FinishReason),
    Usage(Usage),
    /// The provider sent `[DONE]`.
    Done,
    /// The provider sent an error object inside the stream. The stream is over.
    Error(String),
    /// A chunk could not be understood. The stream is over; later bytes are ignored.
    Malformed(String),
    /// A size limit was passed. The stream is over.
    TooLarge(String),
}

/// Limits that keep a misbehaving server from using unbounded memory.
pub const MAX_LINE_BYTES: usize = 1 << 20;
pub const MAX_EVENT_BYTES: usize = 1 << 20;
pub const MAX_TEXT_BYTES: usize = 16 << 20;

fn finish_from(s: &str) -> FinishReason {
    match s {
        "stop" => FinishReason::Stop,
        "length" => FinishReason::Length,
        "tool_calls" | "function_call" => FinishReason::ToolCalls,
        "content_filter" => FinishReason::ContentFilter,
        _ => FinishReason::Other,
    }
}

fn count(v: &Value, key: &str) -> Option<u64> {
    v.get(key).and_then(Value::as_u64)
}

fn error_text(e: &Value) -> String {
    match e {
        Value::String(s) => clean(s),
        Value::Object(o) => match o.get("message").and_then(Value::as_str) {
            Some(m) => clean(m),
            None => clean(&e.to_string()),
        },
        other => clean(&other.to_string()),
    }
}

/// Incremental parser of a server-sent-events body. Feed it bytes as they arrive, in pieces of
/// any size (a line or a multi-byte character may be split); events come out in order. Lines end
/// in `\n`, `\r\n` or a lone `\r`; a leading UTF-8 BOM is dropped. Memory is bounded by
/// `MAX_LINE_BYTES` and `MAX_EVENT_BYTES`, and each byte is scanned once.
#[derive(Debug, Default)]
pub struct SseParser {
    buf: Vec<u8>,
    /// Bytes at the front of `buf` already known to hold no line end.
    scanned: usize,
    bom_checked: bool,
    /// Data lines of the event being read.
    data: Vec<String>,
    data_bytes: usize,
    ended: bool,
}

impl SseParser {
    pub fn new() -> SseParser {
        SseParser::default()
    }

    /// True after `[DONE]`, an in-stream error, a malformed chunk or a size limit.
    pub fn is_over(&self) -> bool {
        self.ended
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<StreamEvent> {
        self.run(bytes, false)
    }

    /// The input ended. A held-back lone `\r` is a line end now. An event still open is
    /// discarded, as SSE says.
    pub fn end_of_input(&mut self) -> Vec<StreamEvent> {
        self.run(&[], true)
    }

    fn run(&mut self, bytes: &[u8], eof: bool) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        if self.ended {
            return out;
        }
        self.buf.extend_from_slice(bytes);
        if !self.bom_checked {
            const BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
            let n = self.buf.len().min(3);
            if self.buf[..n] == BOM[..n] && n < 3 && !eof {
                return out; // might still become a BOM
            }
            if self.buf.starts_with(BOM) {
                self.buf.drain(..3);
            }
            self.bom_checked = true;
        }
        let buf = std::mem::take(&mut self.buf);
        let mut pos = 0;
        let mut search = self.scanned;
        while !self.ended {
            let Some(rel) = buf[search.max(pos)..]
                .iter()
                .position(|&b| b == b'\n' || b == b'\r')
            else {
                search = buf.len();
                break;
            };
            let i = search.max(pos) + rel;
            let mut next = i + 1;
            if buf[i] == b'\r' {
                match buf.get(i + 1) {
                    Some(b'\n') => next = i + 2,
                    Some(_) => {}
                    None if !eof => {
                        search = i; // wait to see whether a \n follows
                        break;
                    }
                    None => {}
                }
            }
            if i - pos > MAX_LINE_BYTES {
                self.too_large(&mut out, "line");
                break;
            }
            self.line(&buf[pos..i], &mut out);
            pos = next;
            search = pos;
        }
        if !self.ended && buf.len() - pos > MAX_LINE_BYTES {
            self.too_large(&mut out, "line");
        }
        if self.ended {
            self.buf = Vec::new();
            self.scanned = 0;
        } else {
            let mut rest = buf;
            rest.drain(..pos);
            self.scanned = search.saturating_sub(pos);
            self.buf = rest;
        }
        out
    }

    fn too_large(&mut self, out: &mut Vec<StreamEvent>, what: &str) {
        self.ended = true;
        self.data.clear();
        out.push(StreamEvent::TooLarge(format!("{what} over the limit")));
    }

    fn line(&mut self, line: &[u8], out: &mut Vec<StreamEvent>) {
        if line.is_empty() {
            self.dispatch(out);
            return;
        }
        if line[0] == b':' {
            return; // comment / keep-alive
        }
        let (field, value) = match line.iter().position(|&b| b == b':') {
            Some(i) => {
                let v = &line[i + 1..];
                (&line[..i], v.strip_prefix(b" ").unwrap_or(v))
            }
            None => (line, &line[line.len()..]),
        };
        if field == b"data" {
            match std::str::from_utf8(value) {
                Ok(s) => {
                    self.data_bytes += s.len() + 1;
                    if self.data_bytes > MAX_EVENT_BYTES {
                        self.too_large(out, "event");
                        return;
                    }
                    self.data.push(s.to_string());
                }
                Err(_) => {
                    self.ended = true;
                    self.data.clear();
                    out.push(StreamEvent::Malformed("data line is not UTF-8".into()));
                }
            }
        }
        // event:, id:, retry: carry nothing this adapter uses.
    }

    fn fail(&mut self, out: &mut Vec<StreamEvent>, why: &str) {
        self.ended = true;
        out.push(StreamEvent::Malformed(why.into()));
    }

    fn dispatch(&mut self, out: &mut Vec<StreamEvent>) {
        if self.data.is_empty() {
            return;
        }
        let payload = self.data.join("\n");
        self.data.clear();
        self.data_bytes = 0;
        if payload.trim() == "[DONE]" {
            self.ended = true;
            out.push(StreamEvent::Done);
            return;
        }
        let v: Value = match serde_json::from_str(&payload) {
            Ok(v) => v,
            Err(e) => {
                self.fail(out, &format!("not JSON: {e}"));
                return;
            }
        };
        if !v.is_object() {
            self.fail(out, "chunk is not an object");
            return;
        }
        if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
            self.ended = true;
            out.push(StreamEvent::Error(error_text(e)));
            return;
        }
        match v.get("choices") {
            Some(Value::Array(choices)) => {
                // Only choice 0: this adapter asks for one answer.
                let first = choices
                    .iter()
                    .find(|c| c.get("index").and_then(Value::as_u64).unwrap_or(0) == 0);
                if let Some(c) = first {
                    match c.get("delta").and_then(|d| d.get("content")) {
                        None | Some(Value::Null) => {}
                        Some(Value::String(s)) => {
                            if !s.is_empty() {
                                out.push(StreamEvent::Delta(s.clone()));
                            }
                        }
                        Some(_) => {
                            self.fail(out, "delta.content is not text");
                            return;
                        }
                    }
                    match c.get("finish_reason") {
                        None | Some(Value::Null) => {}
                        Some(Value::String(s)) if s.is_empty() => {}
                        Some(Value::String(s)) => out.push(StreamEvent::Finish(finish_from(s))),
                        Some(_) => {
                            self.fail(out, "finish_reason is not text");
                            return;
                        }
                    }
                }
            }
            None | Some(Value::Null) => {}
            Some(_) => {
                self.fail(out, "choices is not a list");
                return;
            }
        }
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            out.push(StreamEvent::Usage(Usage {
                prompt_tokens: count(u, "prompt_tokens"),
                completion_tokens: count(u, "completion_tokens"),
                total_tokens: count(u, "total_tokens"),
            }));
        }
    }
}

// ---------------------------------------------------------------- turn assembly

/// Why a turn did not complete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incomplete {
    /// The stream ended, or the connection broke, before the provider said why it stopped.
    Disconnected,
    Failed(AdapterError),
    /// The provider stopped for a reason that does not make a text turn: `tool_calls` (the
    /// calls were dropped, text only) or a reason this adapter does not know.
    UnsupportedFinish(FinishReason),
}

/// The state of one assistant turn being streamed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Turn {
    Complete {
        text: String,
        finish: FinishReason,
        /// `None` when the provider reported no usage. Not zero.
        usage: Option<Usage>,
    },
    /// Never recorded as an assistant turn. `partial` is for showing the user, nothing else.
    Incomplete { partial: String, why: Incomplete },
}

impl Turn {
    /// The text to append to the graph as the assistant turn: only for a complete turn.
    pub fn assistant_text(&self) -> Option<&str> {
        match self {
            Turn::Complete { text, .. } => Some(text),
            Turn::Incomplete { .. } => None,
        }
    }
}

/// Collects events into a turn. Dropping it (or `cancel`) discards everything and records nothing.
#[derive(Debug, Default)]
pub struct TurnBuilder {
    text: String,
    finish: Option<FinishReason>,
    usage: Option<Usage>,
    failed: Option<AdapterError>,
}

impl TurnBuilder {
    pub fn new() -> TurnBuilder {
        TurnBuilder::default()
    }

    /// The builder freezes at the first `Finish`: text or a second `Finish` after it is a
    /// malformed stream (the turn fails and is not recordable). A usage chunk and `[DONE]`
    /// after it are the normal ending. The answer is capped at `MAX_TEXT_BYTES`.
    pub fn apply(&mut self, ev: &StreamEvent) {
        if self.failed.is_some() {
            return;
        }
        let fail = |this: &mut TurnBuilder, e: AdapterError| this.failed = Some(e);
        match ev {
            StreamEvent::Delta(s) => {
                if self.finish.is_some() {
                    fail(
                        self,
                        AdapterError::Malformed("text after finish_reason".into()),
                    );
                } else if self.text.len() + s.len() > MAX_TEXT_BYTES {
                    fail(self, AdapterError::TooLarge("answer over the limit".into()));
                } else {
                    self.text.push_str(s);
                }
            }
            StreamEvent::Finish(f) => {
                if self.finish.is_some() {
                    fail(self, AdapterError::Malformed("second finish_reason".into()));
                } else {
                    self.finish = Some(*f);
                }
            }
            StreamEvent::Usage(u) => self.usage = Some(*u),
            StreamEvent::Done => {}
            StreamEvent::Error(m) => {
                fail(
                    self,
                    AdapterError::Server {
                        status: None,
                        message: m.clone(),
                    },
                );
            }
            StreamEvent::Malformed(m) => fail(self, AdapterError::Malformed(m.clone())),
            StreamEvent::TooLarge(m) => fail(self, AdapterError::TooLarge(m.clone())),
        }
    }

    /// Text so far, for display while streaming.
    pub fn partial(&self) -> &str {
        &self.text
    }

    /// End of the stream (EOF or a broken connection): the verdict.
    pub fn finish(self) -> Turn {
        if let Some(e) = self.failed {
            return Turn::Incomplete {
                partial: self.text,
                why: Incomplete::Failed(e),
            };
        }
        match self.finish {
            Some(f @ (FinishReason::ToolCalls | FinishReason::Other)) => Turn::Incomplete {
                partial: self.text,
                why: Incomplete::UnsupportedFinish(f),
            },
            Some(finish) => Turn::Complete {
                text: self.text,
                finish,
                usage: self.usage,
            },
            None => Turn::Incomplete {
                partial: self.text,
                why: Incomplete::Disconnected,
            },
        }
    }

    /// Cancelled by the user: nothing is kept, nothing is recorded.
    pub fn cancel(self) {}
}

/// Drive a whole recorded or live byte stream. Each item is a piece of the body, or the error
/// that broke the connection (which ends the turn as `Disconnected`). `on_event` sees every event
/// as it happens, for live display; `keep_going` is asked before each piece, and returning
/// `false` cancels: the turn is dropped and `None` is returned.
pub fn read_stream<I, E, F, K>(chunks: I, mut on_event: F, mut keep_going: K) -> Option<Turn>
where
    I: IntoIterator<Item = Result<Vec<u8>, E>>,
    F: FnMut(&StreamEvent),
    K: FnMut() -> bool,
{
    let mut parser = SseParser::new();
    let mut turn = TurnBuilder::new();
    let mut broke = false;
    for piece in chunks {
        if !keep_going() {
            turn.cancel();
            return None;
        }
        let Ok(bytes) = piece else {
            broke = true;
            break;
        };
        for ev in parser.feed(&bytes) {
            on_event(&ev);
            turn.apply(&ev);
        }
        if parser.is_over() {
            break;
        }
    }
    if !broke {
        for ev in parser.end_of_input() {
            on_event(&ev);
            turn.apply(&ev);
        }
    }
    Some(turn.finish())
}

// ---------------------------------------------------------------- error body

/// A non-2xx response body as an error. Understands `{"error":{"message":..}}`, `{"error":".."}`
/// and plain text (truncated), so a provider's own words reach the user without being guessed at.
pub fn error_from_body(status: u16, body: &[u8]) -> AdapterError {
    let text = String::from_utf8_lossy(body);
    let message = match serde_json::from_str::<Value>(&text) {
        Ok(v) => match v.get("error").filter(|e| !e.is_null()) {
            Some(e) => error_text(e),
            None => clean(&text),
        },
        Err(_) => clean(&text),
    };
    let message = if message.is_empty() {
        "no message".to_string()
    } else {
        message
    };
    AdapterError::Server {
        status: Some(status),
        message,
    }
}

/// Provider words shown to the user: control characters stripped, at most 300 characters.
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(300)
        .collect::<String>()
        .trim()
        .to_string()
}

// ---------------------------------------------------------------- capability flags (data)

/// One reading of a backend. `Unknown` means nobody has measured or declared it: treated as
/// unavailable, never as a default value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Reading<T> {
    #[default]
    Unknown,
    Known(T),
}

impl<T: Copy> Reading<T> {
    pub fn known(self) -> Option<T> {
        match self {
            Reading::Known(v) => Some(v),
            Reading::Unknown => None,
        }
    }
}

impl Reading<bool> {
    /// Only a known yes counts.
    pub fn is_available(self) -> bool {
        self == Reading::Known(true)
    }
}

/// What a backend can do, as data. Profiles resolve against this; nothing assumes parity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Capabilities {
    pub streaming: Reading<bool>,
    /// The backend reports token usage in the stream.
    pub usage_reported: Reading<bool>,
    pub kv_quant: Reading<bool>,
    pub expert_offload: Reading<bool>,
    pub slot_save_restore: Reading<bool>,
    pub context_max: Reading<u64>,
}

fn rd_bool(o: &Map<String, Value>, k: &str) -> Reading<bool> {
    o.get(k)
        .and_then(Value::as_bool)
        .map_or(Reading::Unknown, Reading::Known)
}

fn put_bool(o: &mut Map<String, Value>, k: &str, r: Reading<bool>) {
    if let Reading::Known(v) = r {
        o.insert(k.into(), json!(v));
    }
}

impl Capabilities {
    /// Nothing known.
    pub fn unknown() -> Capabilities {
        Capabilities::default()
    }

    /// What is true of any OpenAI-compatible server this adapter talks to, and nothing more:
    /// the adapter requests a stream, so streaming is declared. Usage, KV quantisation, expert
    /// offload, slot save/restore and context size stay unknown until measured or observed (S1).
    pub fn lm_studio_declared() -> Capabilities {
        Capabilities {
            streaming: Reading::Known(true),
            ..Capabilities::default()
        }
    }

    /// A completed stream proves what it carried. A stream without usage proves nothing about
    /// the backend (the request may not have asked), so it leaves the reading as it was.
    pub fn observe(mut self, turn: &Turn) -> Capabilities {
        if let Turn::Complete { usage: Some(_), .. } = turn {
            self.usage_reported = Reading::Known(true);
        }
        self
    }

    pub fn to_json(&self) -> Value {
        let mut o = Map::new();
        put_bool(&mut o, "streaming", self.streaming);
        put_bool(&mut o, "usage_reported", self.usage_reported);
        put_bool(&mut o, "kv_quant", self.kv_quant);
        put_bool(&mut o, "expert_offload", self.expert_offload);
        put_bool(&mut o, "slot_save_restore", self.slot_save_restore);
        if let Reading::Known(n) = self.context_max {
            o.insert("context_max".into(), json!(n));
        }
        Value::Object(o)
    }

    /// A missing key, or a value of the wrong type, reads as unknown.
    pub fn from_json(v: &Value) -> Capabilities {
        let Some(o) = v.as_object() else {
            return Capabilities::unknown();
        };
        Capabilities {
            streaming: rd_bool(o, "streaming"),
            usage_reported: rd_bool(o, "usage_reported"),
            kv_quant: rd_bool(o, "kv_quant"),
            expert_offload: rd_bool(o, "expert_offload"),
            slot_save_restore: rd_bool(o, "slot_save_restore"),
            context_max: o
                .get("context_max")
                .and_then(Value::as_u64)
                .map_or(Reading::Unknown, Reading::Known),
        }
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convo::{Delivery, Recorder};

    const NORMAL: &[u8] = include_bytes!("../fixtures/normal.sse");
    const NO_USAGE: &[u8] = include_bytes!("../fixtures/no_usage.sse");
    const DISCONNECT: &[u8] = include_bytes!("../fixtures/disconnect.sse");
    const MALFORMED: &[u8] = include_bytes!("../fixtures/malformed.sse");
    const MID_ERROR: &[u8] = include_bytes!("../fixtures/midstream_error.sse");
    const ERROR_BODY: &[u8] = include_bytes!("../fixtures/error_body.json");

    type Piece = Result<Vec<u8>, ()>;

    fn pieces(bytes: &[u8], size: usize) -> Vec<Piece> {
        bytes.chunks(size).map(|c| Ok(c.to_vec())).collect()
    }

    fn run(chunks: Vec<Piece>) -> Turn {
        read_stream(chunks, |_| {}, || true).unwrap()
    }

    #[test]
    fn normal_stream_completes_with_usage_at_any_chunk_size() {
        for size in [1, 2, 7, 64, 100_000] {
            let turn = run(pieces(NORMAL, size));
            assert_eq!(
                turn,
                Turn::Complete {
                    text: "Hello wörld!".into(),
                    finish: FinishReason::Stop,
                    usage: Some(Usage {
                        prompt_tokens: Some(21),
                        completion_tokens: Some(4),
                        total_tokens: Some(25)
                    }),
                },
                "chunk size {size}"
            );
        }
    }

    #[test]
    fn normal_stream_events_in_order() {
        let mut evs = Vec::new();
        read_stream(pieces(NORMAL, 50), |e| evs.push(e.clone()), || true).unwrap();
        assert_eq!(evs.first(), Some(&StreamEvent::Delta("Hel".into())));
        assert_eq!(evs.last(), Some(&StreamEvent::Done));
        assert!(evs.contains(&StreamEvent::Finish(FinishReason::Stop)));
    }

    #[test]
    fn usage_absent_is_none_not_zero() {
        let turn = run(pieces(NO_USAGE, 33));
        match &turn {
            Turn::Complete { text, usage, .. } => {
                assert_eq!(text, "Hello wörld!");
                assert_eq!(*usage, None);
            }
            other => panic!("{other:?}"),
        }
        // A partly reported usage keeps the missing parts missing.
        let mut p = SseParser::new();
        let evs = p.feed(b"data: {\"choices\":[],\"usage\":{\"completion_tokens\":9}}\n\n");
        assert_eq!(
            evs,
            vec![StreamEvent::Usage(Usage {
                prompt_tokens: None,
                completion_tokens: Some(9),
                total_tokens: None
            })]
        );
        // "usage": null on ordinary chunks is no reading.
        let evs = p.feed(
            b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"a\"}}],\"usage\":null}\n\n",
        );
        assert_eq!(evs, vec![StreamEvent::Delta("a".into())]);
    }

    #[test]
    fn mid_stream_disconnect_is_incomplete_and_unrecordable() {
        // The stream just stops.
        let turn = run(pieces(DISCONNECT, 40));
        assert_eq!(
            turn,
            Turn::Incomplete {
                partial: "Hello wörld!".into(),
                why: Incomplete::Disconnected
            }
        );
        assert_eq!(turn.assistant_text(), None);
        // The connection breaks with an I/O error half way through.
        let half = NORMAL.len() / 2;
        let mut chunks = pieces(&NORMAL[..half], 30);
        chunks.push(Err(()));
        chunks.extend(pieces(&NORMAL[half..], 30)); // never read
        let turn = run(chunks);
        assert_eq!(turn.assistant_text(), None);
        assert!(matches!(
            turn,
            Turn::Incomplete {
                why: Incomplete::Disconnected,
                ..
            }
        ));
    }

    #[test]
    fn malformed_chunk_ends_the_turn_incomplete() {
        let turn = run(pieces(MALFORMED, 25));
        match turn {
            Turn::Incomplete {
                partial,
                why: Incomplete::Failed(AdapterError::Malformed(_)),
            } => assert_eq!(partial, "Hel"), // "never seen" came after the bad chunk
            other => panic!("{other:?}"),
        }
        for bad in [
            &b"data: [1,2]\n\n"[..],
            b"data: {\"choices\":{}}\n\n",
            b"data: {\"choices\":[{\"delta\":{\"content\":5}}]}\n\n",
            b"data: \xff\xfe\n\n",
        ] {
            let evs = SseParser::new().feed(bad);
            assert!(
                matches!(evs.as_slice(), [StreamEvent::Malformed(_)]),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn error_inside_stream_and_error_body() {
        let turn = run(pieces(MID_ERROR, 64));
        match turn {
            Turn::Incomplete {
                partial,
                why:
                    Incomplete::Failed(AdapterError::Server {
                        status: None,
                        message,
                    }),
            } => {
                assert_eq!(partial, "Hel");
                assert_eq!(message, "Model unloaded.");
            }
            other => panic!("{other:?}"),
        }
        let server = |status, message: &str| AdapterError::Server {
            status: Some(status),
            message: message.into(),
        };
        assert_eq!(
            error_from_body(400, ERROR_BODY),
            server(400, "Context size has been exceeded.")
        );
        assert_eq!(
            error_from_body(500, br#"{"error":"boom"}"#),
            server(500, "boom")
        );
        assert_eq!(
            error_from_body(502, b"  Bad gateway \n"),
            server(502, "Bad gateway")
        );
        assert_eq!(error_from_body(500, b""), server(500, "no message"));
    }

    #[test]
    fn cancel_records_nothing() {
        let mut seen = 0;
        let mut calls = 0;
        let turn = read_stream(
            pieces(NORMAL, 200),
            |_| seen += 1,
            || {
                calls += 1;
                calls < 4
            },
        );
        assert_eq!(turn, None);
        assert!(seen > 0);
        // A builder dropped half way is just gone.
        let mut b = TurnBuilder::new();
        b.apply(&StreamEvent::Delta("half".into()));
        assert_eq!(b.partial(), "half");
        b.cancel();
        // A builder that saw text but no finish is not complete either.
        let mut b = TurnBuilder::new();
        b.apply(&StreamEvent::Delta("half".into()));
        assert_eq!(b.finish().assistant_text(), None);
    }

    #[test]
    fn crlf_comments_and_split_lines() {
        let mut p = SseParser::new();
        let raw = b": ping\r\n\r\ndata: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"x\"}}]}\r\n\r\ndata: [DONE]\r\n\r\n";
        let mut evs = Vec::new();
        for b in raw.chunks(1) {
            evs.extend(p.feed(b));
        }
        assert_eq!(evs, vec![StreamEvent::Delta("x".into()), StreamEvent::Done]);
        assert!(p.is_over());
        assert!(p
            .feed(b"data: {\"choices\":[{\"delta\":{\"content\":\"late\"}}]}\n\n")
            .is_empty());
    }

    #[test]
    fn request_is_built_from_sent_refs() {
        let mut g = Graph::new();
        let s = g.push(None, Role::System, "be brief").unwrap();
        let u1 = g.push(Some(s), Role::User, "hi \"there\"").unwrap();
        let a1 = g.push(Some(u1), Role::Assistant, "hello").unwrap();
        let fork = g.push(Some(u1), Role::Assistant, "hey").unwrap();
        let u2 = g.push(Some(a1), Role::User, "and?").unwrap();
        let opts = RequestOptions::new("qwen-local");
        let refs = refs_for_leaf(&g, u2).unwrap();
        assert_eq!(refs, vec![s, u1, a1, u2]);
        let v: Value = serde_json::from_str(&request_from_refs(&g, &refs, &opts).unwrap()).unwrap();
        assert_eq!(v["model"], "qwen-local");
        assert_eq!(v["stream"], true);
        assert_eq!(v["stream_options"]["include_usage"], true);
        assert!(v.get("max_tokens").is_none() && v.get("temperature").is_none());
        let m = v["messages"].as_array().unwrap();
        assert_eq!(m.len(), 4);
        assert_eq!(m[1], json!({"role": "user", "content": "hi \"there\""}));
        assert_eq!(m[2]["content"], "hello");
        // The fork's request carries its own branch only.
        let fr = refs_for_leaf(&g, fork).unwrap();
        let v: Value = serde_json::from_str(&request_from_refs(&g, &fr, &opts).unwrap()).unwrap();
        assert_eq!(v["messages"].as_array().unwrap().len(), 3);
        assert_eq!(v["messages"][2]["content"], "hey");
        // Optional fields appear only when set.
        let mut o2 = opts.clone();
        o2.include_usage = false;
        o2.max_tokens = Some(64);
        o2.temperature = Some(0.5);
        let v: Value = serde_json::from_str(&request_from_refs(&g, &refs, &o2).unwrap()).unwrap();
        assert!(v.get("stream_options").is_none());
        assert_eq!(v["max_tokens"], json!(64));
        assert_eq!(v["temperature"], json!(0.5));
        // Refusals.
        assert_eq!(
            request_from_refs(&g, &[], &opts),
            Err(AdapterError::EmptyRequest)
        );
        assert_eq!(
            request_from_refs(&g, &[99], &opts),
            Err(AdapterError::UnknownNode(99))
        );
        let t = g.push(Some(u2), Role::Tool, "result").unwrap();
        assert_eq!(
            request_from_refs(&g, &[u2, t], &opts),
            Err(AdapterError::UnsupportedRole(t))
        );
    }

    #[test]
    fn a_joined_request_has_the_intro_first_and_alternating_roles() {
        let mut g = Graph::new();
        let u1 = g.push(None, Role::User, "one").unwrap();
        let step = g.push(Some(u1), Role::Tool, "step\nSECRET-STEP").unwrap();
        let a1 = g.push(Some(step), Role::Assistant, "two").unwrap();
        let a2 = g.push(Some(a1), Role::Assistant, "two more").unwrap();
        let u2 = g.push(Some(a2), Role::User, "three").unwrap();
        let u3 = g.push(Some(u2), Role::User, "four").unwrap();
        let opts = RequestOptions::new("m");
        let body = request_joined(&g, &[u1, a1, a2, u2, u3], &opts, Some("INTRO-LINE")).unwrap();
        assert!(!body.contains("SECRET-STEP"));
        assert!(!body.contains("\"tools\""));
        let v: Value = serde_json::from_str(&body).unwrap();
        let m = v["messages"].as_array().unwrap();
        let shape: Vec<(&str, &str)> = m
            .iter()
            .map(|x| (x["role"].as_str().unwrap(), x["content"].as_str().unwrap()))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("system", "INTRO-LINE"),
                ("user", "one"),
                ("assistant", "two\n\ntwo more"),
                ("user", "three\n\nfour"),
            ]
        );
        // Replies before the first user message are left out (no user text is lost by it).
        let mut g2 = Graph::new();
        let r0 = g2.push(None, Role::Assistant, "orphan").unwrap();
        let r1 = g2.push(Some(r0), Role::Assistant, "orphan two").unwrap();
        let v1 = g2.push(Some(r1), Role::User, "first").unwrap();
        let lead = request_joined(&g2, &[r0, r1, v1], &opts, Some("INTRO-LINE")).unwrap();
        assert!(!lead.contains("orphan"));
        let m: Value = serde_json::from_str(&lead).unwrap();
        assert_eq!(m["messages"][1]["role"], "user");
        // With no user turn at all they are kept.
        let only = request_joined(&g2, &[r0, r1], &opts, None).unwrap();
        assert!(only.contains("orphan"));
        // No intro, no system message; a tool node is refused, never sent.
        let plain = request_joined(&g, &[u1], &opts, None).unwrap();
        assert!(!plain.contains("system"));
        assert_eq!(
            request_joined(&g, &[u1, step], &opts, None),
            Err(AdapterError::UnsupportedRole(step))
        );
    }

    #[test]
    fn request_from_a_stored_sent_record() {
        let dir = crate::scratch::temp_dir().join("hideout-converse-l2-sent");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut r = Recorder::new(&dir, true);
        let mut c = r.start("l2", None).unwrap();
        let u1 = r.append(&mut c, None, Role::User, "one").unwrap();
        let a1 = r.append(&mut c, Some(u1), Role::Assistant, "two").unwrap();
        let u2 = r.append(&mut c, Some(a1), Role::User, "three").unwrap();
        let refs = refs_for_leaf(c.graph(), u2).unwrap();
        r.record_sent(&mut c, u2, &refs, Delivery::HubSent).unwrap();
        let opts = RequestOptions::new("m");
        let direct = request_from_refs(c.graph(), &refs, &opts).unwrap();
        let stored = request_from_sent(c.graph(), &c.sent()[0], &opts).unwrap();
        assert_eq!(direct, stored);
        drop(r);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loopback_only() {
        let e = Endpoint::parse("http://127.0.0.1:1234").unwrap();
        assert_eq!(e.socket_addr(), "127.0.0.1:1234".parse().unwrap());
        assert_eq!(e.chat_path(), "/v1/chat/completions");
        assert_eq!(e.host_header(), "127.0.0.1:1234");
        let e = Endpoint::parse("http://LocalHost/v1/").unwrap();
        assert_eq!(e.socket_addr(), "127.0.0.1:1234".parse().unwrap());
        let e = Endpoint::parse("http://[::1]:8080/api/v1").unwrap();
        assert_eq!(e.socket_addr(), "[::1]:8080".parse().unwrap());
        assert_eq!(e.chat_path(), "/api/v1/chat/completions");
        for bad in [
            "http://lan-box.test:1234",
            "http://example.test",
            "http://127.0.0.1.evil.test:1234",
            "http://localhost.evil.invalid",
            "http://localhost@evil.test",
            "http://evil.test@127.0.0.1",
            "http://127.0.0.1@evil.test:1234/",
            "http://0.0.0.0:1234",
            "http://127.0.0.2:1234",
            "http://[::1]x",
            "https://127.0.0.1:1234",
            "ftp://127.0.0.1",
            "127.0.0.1:1234",
            "http://127.0.0.1:0",
            "http://127.0.0.1:99999",
            "http://127.0.0.1:12a",
            "http://127.0.0.1:1234/../x",
            "http://127.0.0.1:1234/v1?x=1",
            "http://127.0.0.1:1234\\@evil.test",
            "http://127.0.0.1 :1234",
            "",
        ] {
            assert!(
                matches!(Endpoint::parse(bad), Err(AdapterError::BadEndpoint(_))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn capabilities_are_data_and_unknown_is_unavailable() {
        let none = Capabilities::unknown();
        assert!(!none.streaming.is_available());
        assert!(!none.kv_quant.is_available());
        assert_eq!(none.context_max.known(), None);
        assert_eq!(none.to_json(), json!({})); // nothing invented

        let lm = Capabilities::lm_studio_declared();
        assert!(lm.streaming.is_available());
        assert_eq!(lm.usage_reported, Reading::Unknown);
        assert!(!lm.slot_save_restore.is_available());

        // A usage chunk proves usage; its absence proves nothing.
        let with = run(pieces(NORMAL, 99));
        let without = run(pieces(NO_USAGE, 99));
        assert!(lm.observe(&with).usage_reported.is_available());
        assert_eq!(lm.observe(&without).usage_reported, Reading::Unknown);
        let broken = run(pieces(DISCONNECT, 99));
        assert_eq!(lm.observe(&broken), lm);

        // JSON round trip; wrong types and missing keys read as unknown.
        let mut c = lm.observe(&with);
        c.context_max = Reading::Known(32768);
        c.kv_quant = Reading::Known(false);
        assert_eq!(Capabilities::from_json(&c.to_json()), c);
        let odd = Capabilities::from_json(
            &json!({"streaming": "yes", "context_max": -1, "kv_quant": true}),
        );
        assert_eq!(odd.streaming, Reading::Unknown);
        assert_eq!(odd.context_max, Reading::Unknown);
        assert!(odd.kv_quant.is_available());
        assert_eq!(Capabilities::from_json(&json!(7)), Capabilities::unknown());
    }

    fn delta(t: &str) -> String {
        format!("data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"{t}\"}}}}]}}\n\n")
    }

    fn fin(r: &str) -> String {
        format!(
            "data: {{\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"{r}\"}}]}}\n\n"
        )
    }

    fn run_str(s: &str) -> Turn {
        run(pieces(s.as_bytes(), 17))
    }

    #[test]
    fn review1_endpoint_path_is_plain() {
        for bad in [
            "http://127.0.0.1:1234//evil.test/v1",
            "http://127.0.0.1:1234///v1",
            "http://127.0.0.1:1234/v1//x",
            "http://127.0.0.1:1234/a/./b",
            "http://127.0.0.1:1234/a/..",
            "http://127.0.0.1:1234/%2e%2e/x",
            "http://127.0.0.1:1234/v1%2Fx",
            "http://127.0.0.1:1234/v\u{e9}1",
            "http://127.0.0.1:1234/v1//",
        ] {
            assert!(
                matches!(Endpoint::parse(bad), Err(AdapterError::BadEndpoint(_))),
                "{bad:?}"
            );
        }
        let e = Endpoint::parse("http://127.0.0.1:1234/api/v1/").unwrap();
        assert_eq!(e.chat_path(), "/api/v1/chat/completions");
        assert_eq!(
            Endpoint::parse("http://127.0.0.1:1234/")
                .unwrap()
                .chat_path(),
            "/v1/chat/completions"
        );
    }

    #[test]
    fn review2_empty_or_unknown_finish_does_not_complete() {
        // "" reads like null: the stream is then just cut off.
        let t = run_str(&(delta("hi") + &fin("")));
        assert!(matches!(
            t,
            Turn::Incomplete {
                why: Incomplete::Disconnected,
                ..
            }
        ));
        let t = run_str(&(delta("hi") + &fin("weird") + "data: [DONE]\n\n"));
        assert_eq!(t.assistant_text(), None);
        assert!(matches!(
            t,
            Turn::Incomplete {
                why: Incomplete::UnsupportedFinish(FinishReason::Other),
                ..
            }
        ));
        for r in ["stop", "length", "content_filter"] {
            assert!(
                run_str(&(delta("hi") + &fin(r))).assistant_text().is_some(),
                "{r}"
            );
        }
    }

    #[test]
    fn review3_builder_freezes_at_first_finish_and_tool_calls_is_not_text() {
        let t = run_str(&(delta("a") + &fin("stop") + &delta("b")));
        assert_eq!(t.assistant_text(), None);
        assert!(matches!(
            t,
            Turn::Incomplete { partial, why: Incomplete::Failed(AdapterError::Malformed(_)) } if partial == "a"
        ));
        let t = run_str(&(delta("a") + &fin("stop") + &fin("length")));
        assert_eq!(t.assistant_text(), None);
        // Usage and [DONE] after the finish are the normal ending.
        assert_eq!(
            run(pieces(NORMAL, 9)).assistant_text(),
            Some("Hello wörld!")
        );
        let t = run_str(&(delta("calling") + &fin("tool_calls")));
        assert_eq!(t.assistant_text(), None);
        assert!(matches!(
            t,
            Turn::Incomplete {
                why: Incomplete::UnsupportedFinish(FinishReason::ToolCalls),
                ..
            }
        ));
    }

    #[test]
    fn review4_limits_and_linear_parsing() {
        // One huge line, fed in pieces: ends TooLarge, memory stays bounded.
        let mut p = SseParser::new();
        let piece = vec![b'x'; 64 * 1024];
        let mut evs = Vec::new();
        for _ in 0..40 {
            evs.extend(p.feed(&piece));
            assert!(p.buf.len() <= MAX_LINE_BYTES + piece.len());
        }
        assert!(matches!(evs.as_slice(), [StreamEvent::TooLarge(_)]));
        assert!(p.is_over() && p.buf.is_empty());
        // A huge event built of small lines.
        let mut p = SseParser::new();
        let line = format!("data: {}\n", "y".repeat(1000));
        let many = line.repeat(1200);
        let evs = p.feed(many.as_bytes());
        assert!(matches!(evs.as_slice(), [StreamEvent::TooLarge(_)]));
        // Total text over the cap: Incomplete, partial kept.
        let mut b = TurnBuilder::new();
        let chunk = "z".repeat(1 << 20);
        for _ in 0..17 {
            b.apply(&StreamEvent::Delta(chunk.clone()));
        }
        b.apply(&StreamEvent::Finish(FinishReason::Stop));
        let t = b.finish();
        assert_eq!(t.assistant_text(), None);
        match t {
            Turn::Incomplete {
                partial,
                why: Incomplete::Failed(AdapterError::TooLarge(_)),
            } => {
                assert_eq!(partial.len(), 16 << 20)
            }
            other => panic!("{:?}", matches!(other, Turn::Complete { .. })),
        }
        // Many lines in one chunk: one pass (200k tiny events in well under a second of work).
        let mut raw = String::new();
        for _ in 0..200_000 {
            raw.push_str(&delta("a"));
        }
        let start = std::time::Instant::now();
        let evs = SseParser::new().feed(raw.as_bytes());
        assert_eq!(evs.len(), 200_000);
        assert!(start.elapsed().as_secs() < 10);
        // A long line fed a byte at a time is not rescanned from the start each time.
        let mut p = SseParser::new();
        for _ in 0..200_000 {
            p.feed(b"a");
        }
        assert_eq!(p.scanned, p.buf.len());
    }

    #[test]
    fn review5_bom_lone_cr_and_clean_error_text() {
        let mut raw = vec![0xEF, 0xBB, 0xBF];
        raw.extend_from_slice(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"b\"}}]}\r\rdata: [DONE]\r\r",
        );
        for size in [1, 2, 5, 1000] {
            let evs = read_events(&raw, size);
            assert_eq!(
                evs,
                vec![StreamEvent::Delta("b".into()), StreamEvent::Done],
                "{size}"
            );
        }
        // A lone \r at the very end of input is a line end at end_of_input.
        let mut p = SseParser::new();
        let mut evs = p.feed(b"data: [DONE]\r\r");
        assert!(evs.is_empty());
        evs.extend(p.end_of_input());
        assert_eq!(evs, vec![StreamEvent::Done]);
        // \r\n split across feeds is one line end, not two.
        let mut p = SseParser::new();
        let mut evs = p.feed(b"data: {\"choices\":[{\"delta\":{\"content\":\"q\"}}]}\r");
        evs.extend(p.feed(b"\n\r\n"));
        assert_eq!(evs, vec![StreamEvent::Delta("q".into())]);
        // Error text: control characters gone, length capped, every shape.
        let long = "m".repeat(1000);
        for body in [
            format!("{{\"error\":{{\"message\":\"a\\u001b[31mb\\nc{long}\"}}}}"),
            format!("{{\"error\":\"a\\u001b[31mb\\nc{long}\"}}"),
            format!("{{\"error\":{{\"code\":\"a\\u001bb\\n{long}\"}}}}"),
            format!("a\u{1b}[31mb\nc{long}"),
        ] {
            let AdapterError::Server { message, .. } = error_from_body(500, body.as_bytes()) else {
                panic!()
            };
            assert!(message.chars().count() <= 300, "{}", message.len());
            assert!(!message.chars().any(|c| c.is_control()), "{message:?}");
            assert!(
                message.starts_with('{') || message.starts_with("a"),
                "{message:?}"
            );
        }
        let mut p = SseParser::new();
        let evs = p.feed(b"data: {\"error\":\"x\\u0007y\"}\n\n");
        assert_eq!(evs, vec![StreamEvent::Error("xy".into())]);
    }

    fn read_events(raw: &[u8], size: usize) -> Vec<StreamEvent> {
        let mut evs = Vec::new();
        read_stream(pieces(raw, size), |e| evs.push(e.clone()), || true).unwrap();
        evs
    }
}
