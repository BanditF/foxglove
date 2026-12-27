//! One bounded HTTP request (a GET or POST, or a streamed chat POST) to a server on this PC: plain HTTP/1.1 over a loopback socket, no
//! proxy, no name lookup, no key or header of the user's. Only the route's own address is ever
//! asked.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

/// The most bytes of an answer read.
pub const MAX_BODY: usize = 4 * 1024 * 1024;

/// The socket address of `http://127.0.0.1:<port>` (or `localhost`, `[::1]`), with no path,
/// or None. No name is looked up.
pub fn loopback(address: &str) -> Option<SocketAddr> {
    let rest = address.strip_prefix("http://")?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let (host, port) = rest.rsplit_once(':')?;
    if port.is_empty() || port.starts_with('0') || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port: u16 = port.parse().ok().filter(|p| *p > 0)?;
    let ip = match host.to_ascii_lowercase().as_str() {
        "127.0.0.1" | "localhost" => IpAddr::V4(Ipv4Addr::LOCALHOST),
        "[::1]" => IpAddr::V6(Ipv6Addr::LOCALHOST),
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

/// GETs `path` at `address`. The body as JSON when the answer is 200 and JSON, else None.
/// Connecting, sending and reading all end by `limit` from the call.
pub fn get_json(address: &str, path: &str, limit: Duration) -> Option<serde_json::Value> {
    let addr = loopback(address)?;
    if !path.starts_with('/') || path.starts_with("//") || path.contains(['\r', '\n', ' ']) {
        return None;
    }
    let end = Instant::now() + limit;
    let left = || {
        end.checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
    };
    let mut s = TcpStream::connect_timeout(&addr, left()?).ok()?;
    s.set_write_timeout(left()).ok()?;
    let host = match addr.ip() {
        IpAddr::V4(_) => format!("127.0.0.1:{}", addr.port()),
        IpAddr::V6(_) => format!("[::1]:{}", addr.port()),
    };
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
    s.write_all(req.as_bytes()).ok()?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        s.set_read_timeout(Some(left()?)).ok()?;
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.len() > MAX_BODY + 64 * 1024 {
                    return None;
                }
                if let Some(body) = complete(&raw) {
                    return parse(body?);
                }
            }
            Err(_) => return None,
        }
    }
    complete(&raw)
        .flatten()
        .or_else(|| until_close(&raw))
        .and_then(parse)
}

/// The most bytes of a request body sent (a job's graph).
pub const MAX_REQUEST: usize = 1024 * 1024;

/// What one request got back: the status, and the body when it was JSON (None for an empty or
/// any other body: ComfyUI answers `/interrupt` and `/free` with nothing).
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub status: u16,
    pub body: Option<serde_json::Value>,
}

/// Why a request got no reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetFail {
    /// Not a loopback address or not a plain path, or the body is over [`MAX_REQUEST`].
    Refused,
    /// Nothing answered (refused, reset, closed before the head).
    NoAnswer,
    /// The limit passed.
    Timeout,
    /// The answer was not HTTP, or its body was over [`MAX_BODY`].
    Garbled,
}

/// POSTs `body` as JSON to `path` at `address`: loopback only, no proxy, no name lookup, no
/// `Origin` header (ComfyUI's origin check then has nothing to judge). At most [`MAX_REQUEST`]
/// bytes out and [`MAX_BODY`] in, all of it by `limit` from the call.
pub fn post_json(
    address: &str,
    path: &str,
    body: &serde_json::Value,
    limit: Duration,
) -> Result<Reply, NetFail> {
    let bytes = serde_json::to_vec(body).map_err(|_| NetFail::Refused)?;
    if bytes.len() > MAX_REQUEST {
        return Err(NetFail::Refused);
    }
    exchange("POST", address, path, Some(&bytes), limit)
}

/// GETs `path` and gives the status whatever it is (unlike [`get_json`], which wants a 200).
pub fn get_reply(address: &str, path: &str, limit: Duration) -> Result<Reply, NetFail> {
    exchange("GET", address, path, None, limit)
}

fn timed_out(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    )
}

fn exchange(
    method: &str,
    address: &str,
    path: &str,
    body: Option<&[u8]>,
    limit: Duration,
) -> Result<Reply, NetFail> {
    let addr = loopback(address).ok_or(NetFail::Refused)?;
    if !path.starts_with('/') || path.starts_with("//") || path.contains(['\r', '\n', ' ']) {
        return Err(NetFail::Refused);
    }
    let end = Instant::now() + limit;
    let left = || {
        end.checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(NetFail::Timeout)
    };
    let mut s = TcpStream::connect_timeout(&addr, left()?).map_err(|e| {
        if timed_out(&e) {
            NetFail::Timeout
        } else {
            NetFail::NoAnswer
        }
    })?;
    s.set_write_timeout(Some(left()?))
        .map_err(|_| NetFail::NoAnswer)?;
    let host = match addr.ip() {
        IpAddr::V4(_) => format!("127.0.0.1:{}", addr.port()),
        IpAddr::V6(_) => format!("[::1]:{}", addr.port()),
    };
    let mut req =
        format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nAccept: application/json\r\n");
    if let Some(b) = body {
        req.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            b.len()
        ));
    }
    req.push_str("Connection: close\r\n\r\n");
    s.write_all(req.as_bytes()).map_err(|_| NetFail::NoAnswer)?;
    if let Some(b) = body {
        s.write_all(b).map_err(|_| NetFail::NoAnswer)?;
    }
    let mut raw = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        s.set_read_timeout(Some(left()?))
            .map_err(|_| NetFail::NoAnswer)?;
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.len() > MAX_BODY + 64 * 1024 {
                    return Err(NetFail::Garbled);
                }
                if let Some(done) = reply_complete(&raw) {
                    return done;
                }
            }
            Err(e) if timed_out(&e) => return Err(NetFail::Timeout),
            Err(_) => return Err(NetFail::NoAnswer),
        }
    }
    // Closed: a head with no length is complete at the close.
    if raw.is_empty() {
        return Err(NetFail::NoAnswer);
    }
    let (head, body) = head(&raw).ok_or(NetFail::Garbled)?;
    let status = status_of(head).ok_or(NetFail::Garbled)?;
    if body.len() > MAX_BODY {
        return Err(NetFail::Garbled);
    }
    Ok(reply(status, body))
}

/// The status code of a response head.
fn status_of(head: &str) -> Option<u16> {
    let line = head.lines().next()?;
    let mut w = line.split_whitespace();
    w.next().filter(|v| v.starts_with("HTTP/1."))?;
    w.next()?.parse().ok().filter(|s| (100..600).contains(s))
}

fn reply(status: u16, body: &[u8]) -> Reply {
    Reply {
        status,
        body: serde_json::from_slice(body).ok(),
    }
}

/// The reply once the answer is complete by its length or its chunks; None while more is to come.
fn reply_complete(raw: &[u8]) -> Option<Result<Reply, NetFail>> {
    let (head, body) = head(raw)?;
    let Some(status) = status_of(head) else {
        return Some(Err(NetFail::Garbled));
    };
    if let Some(len) = header(head, "content-length") {
        let len: usize = match len.parse() {
            Ok(l) if l <= MAX_BODY => l,
            _ => return Some(Err(NetFail::Garbled)),
        };
        return (body.len() >= len).then(|| Ok(reply(status, &body[..len])));
    }
    if header(head, "transfer-encoding").is_some_and(|t| t.eq_ignore_ascii_case("chunked")) {
        return dechunk(body).map(|d| match d {
            Some(b) => Ok(reply(status, &b)),
            None => Err(NetFail::Garbled),
        });
    }
    // No length and not chunked: a status that has no body is complete now, any other waits for the close.
    matches!(status, 204 | 304).then(|| Ok(reply(status, &[])))
}

fn parse(body: Vec<u8>) -> Option<serde_json::Value> {
    serde_json::from_slice(&body).ok()
}

/// Splits head and body; None while the head isn't all there.
fn head(raw: &[u8]) -> Option<(&str, &[u8])> {
    let at = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..at]).ok()?;
    Some((head, &raw[at + 4..]))
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

fn ok_status(head: &str) -> bool {
    head.lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        == Some("200")
}

/// The body once the answer is complete by its length or its chunks: `Some(None)` when it is
/// complete and unusable (not 200, too big), None while more is to come.
fn complete(raw: &[u8]) -> Option<Option<Vec<u8>>> {
    let (head, body) = head(raw)?;
    if !ok_status(head) {
        return Some(None);
    }
    if let Some(len) = header(head, "content-length") {
        let len: usize = match len.parse() {
            Ok(l) if l <= MAX_BODY => l,
            _ => return Some(None),
        };
        return (body.len() >= len).then(|| Some(body[..len].to_vec()));
    }
    if header(head, "transfer-encoding").is_some_and(|t| t.eq_ignore_ascii_case("chunked")) {
        return dechunk(body);
    }
    None
}

/// A body with neither length nor chunks, read until the server closed.
fn until_close(raw: &[u8]) -> Option<Vec<u8>> {
    let (head, body) = head(raw)?;
    (ok_status(head) && body.len() <= MAX_BODY).then(|| body.to_vec())
}

/// Chunked transfer: `Some(Some(body))` at the last chunk, None while more is to come.
fn dechunk(mut b: &[u8]) -> Option<Option<Vec<u8>>> {
    let mut out = Vec::new();
    loop {
        let at = b.windows(2).position(|w| w == b"\r\n")?;
        let size = std::str::from_utf8(&b[..at])
            .ok()
            .and_then(|l| usize::from_str_radix(l.split(';').next().unwrap_or("").trim(), 16).ok());
        let Some(size) = size else {
            return Some(None);
        };
        b = &b[at + 2..];
        if size == 0 {
            return Some(Some(out));
        }
        // A size the server made up must not overflow or reach past what is held.
        if size > MAX_BODY {
            return Some(None);
        }
        if b.len() < size + 2 {
            return None;
        }
        out.extend_from_slice(&b[..size]);
        if out.len() > MAX_BODY {
            return Some(None);
        }
        b = &b[size + 2..];
    }
}

// ---------------------------------------------------------------- streaming chat POST (#2123 L3c)

/// Limits of one streamed chat request. Every wait is bounded; none is infinite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamLimits {
    /// Connecting and sending the request.
    pub connect: Duration,
    /// From the sent request to the answer's head (the model may be reading a long prompt).
    pub first_byte: Duration,
    /// The longest gap between two pieces of the answer's body.
    pub idle: Duration,
    /// The whole call, from connecting to the last byte.
    pub total: Duration,
    /// The most bytes read off the wire after the head (chunk framing included).
    pub max_body: usize,
    /// The most bytes of the request body.
    pub max_request: usize,
}

impl Default for StreamLimits {
    fn default() -> Self {
        StreamLimits {
            connect: Duration::from_secs(3),
            first_byte: Duration::from_secs(300),
            idle: Duration::from_secs(120),
            total: Duration::from_secs(60 * 60),
            max_body: 32 * 1024 * 1024,
            max_request: 8 * 1024 * 1024,
        }
    }
}

/// How often a blocked read wakes to look at the cancel flag and the clocks.
const POLL: Duration = Duration::from_millis(50);
/// The most bytes of an answer's head.
const MAX_HEAD: usize = 64 * 1024;
/// The most bytes of a non-2xx answer's body that are read and shown.
const MAX_ERROR_BODY: usize = 64 * 1024;

/// Why a streamed chat request produced no turn. A stream that starts and then breaks is not
/// one of these: its turn is `Incomplete` (or `Complete` when it had already finished).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamError {
    /// The address is not loopback http (the converse endpoint's own refusal), or the request
    /// is over [`StreamLimits::max_request`]. Nothing was sent.
    Refused(hideout_converse::openai::AdapterError),
    /// Nothing answered: not connected (refused or no answer to the connect), reset, or closed
    /// before the head.
    NoAnswer,
    /// The first-byte or total limit passed before the stream began, or the request could not
    /// be written in time.
    Timeout,
    /// The answer was not HTTP.
    Garbled,
    /// The server answered with a non-2xx status: its own words, from `error_from_body`.
    Server(hideout_converse::openai::AdapterError),
}

/// How the body ended, when it did not end cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// The framing said it was whole (or a close-delimited body closed).
    Clean,
    /// The connection closed or broke inside the framing.
    Broken,
    Timeout,
    TooLarge,
    Garbled,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Frame {
    Length(usize),
    Chunked(ChunkAt),
    /// No length and not chunked: the body is whatever comes until the server closes.
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChunkAt {
    Size,
    Data(usize),
    DataEnd,
    Trailer,
    Done,
}

/// The body of one answer, decoded as it arrives (chunked, Content-Length or until close), as
/// an iterator of pieces for [`hideout_converse::openai::read_stream`].
struct Body<'a> {
    sock: TcpStream,
    raw: Vec<u8>,
    frame: Frame,
    finished: bool,
    ended: Option<Ended>,
    /// A framing error found after data that was already decoded: the data goes out first.
    deferred: Option<Ended>,
    wire: usize,
    limits: StreamLimits,
    call_end: Instant,
    last_data: Instant,
    keep_going: &'a dyn Fn() -> bool,
}

impl Body<'_> {
    /// Decodes what `raw` holds into `out`. Err when the framing is broken.
    fn decode(&mut self, out: &mut Vec<u8>) -> Result<(), Ended> {
        match &mut self.frame {
            Frame::Length(left) => {
                let take = (*left).min(self.raw.len());
                out.extend(self.raw.drain(..take));
                *left -= take;
                self.finished = *left == 0;
            }
            Frame::Close => out.append(&mut self.raw),
            Frame::Chunked(at) => loop {
                match *at {
                    ChunkAt::Size => {
                        let Some(i) = self.raw.windows(2).position(|w| w == b"\r\n") else {
                            if self.raw.len() > 1024 {
                                return Err(Ended::Garbled);
                            }
                            break;
                        };
                        let size = std::str::from_utf8(&self.raw[..i])
                            .ok()
                            .and_then(|l| {
                                usize::from_str_radix(l.split(';').next().unwrap_or("").trim(), 16)
                                    .ok()
                            })
                            .ok_or(Ended::Garbled)?;
                        if size > self.limits.max_body {
                            return Err(Ended::TooLarge);
                        }
                        self.raw.drain(..i + 2);
                        *at = if size == 0 {
                            ChunkAt::Trailer
                        } else {
                            ChunkAt::Data(size)
                        };
                    }
                    ChunkAt::Data(left) => {
                        let take = left.min(self.raw.len());
                        out.extend(self.raw.drain(..take));
                        *at = if take == left {
                            ChunkAt::DataEnd
                        } else {
                            ChunkAt::Data(left - take)
                        };
                        if take < left {
                            break;
                        }
                    }
                    ChunkAt::DataEnd => {
                        if self.raw.len() < 2 {
                            break;
                        }
                        if &self.raw[..2] != b"\r\n" {
                            return Err(Ended::Garbled);
                        }
                        self.raw.drain(..2);
                        *at = ChunkAt::Size;
                    }
                    ChunkAt::Trailer => {
                        let Some(i) = self.raw.windows(2).position(|w| w == b"\r\n") else {
                            if self.raw.len() > 8 * 1024 {
                                return Err(Ended::Garbled);
                            }
                            break;
                        };
                        let blank = i == 0;
                        self.raw.drain(..i + 2);
                        if blank {
                            *at = ChunkAt::Done;
                        }
                    }
                    ChunkAt::Done => {
                        self.finished = true;
                        break;
                    }
                }
            },
        }
        Ok(())
    }

    /// Why the next read must stop, if it must: cancel first, then the clocks.
    fn must_stop(&self) -> Option<Ended> {
        let now = Instant::now();
        if !(self.keep_going)() {
            Some(Ended::Cancelled)
        } else if now >= self.call_end || now.duration_since(self.last_data) >= self.limits.idle {
            Some(Ended::Timeout)
        } else {
            None
        }
    }
}

impl Iterator for Body<'_> {
    type Item = Result<Vec<u8>, ()>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut buf = [0u8; 16 * 1024];
        loop {
            if self.ended.is_some() {
                return None;
            }
            if let Some(why) = self.deferred.take() {
                self.ended = Some(why);
                return Some(Err(()));
            }
            let mut out = Vec::new();
            if let Err(why) = self.decode(&mut out) {
                if out.is_empty() {
                    self.ended = Some(why);
                } else {
                    self.deferred = Some(why);
                    return Some(Ok(out));
                }
                return Some(Err(()));
            }
            if !out.is_empty() {
                return Some(Ok(out));
            }
            if self.finished {
                self.ended = Some(Ended::Clean);
                return None;
            }
            if let Some(why) = self.must_stop() {
                self.ended = Some(why);
                return if why == Ended::Cancelled {
                    None
                } else {
                    Some(Err(()))
                };
            }
            let until_end = self.call_end.saturating_duration_since(Instant::now());
            let wait = POLL.min(until_end).max(Duration::from_millis(1));
            if self.sock.set_read_timeout(Some(wait)).is_err() {
                self.ended = Some(Ended::Broken);
                return Some(Err(()));
            }
            match self.sock.read(&mut buf) {
                Ok(0) => {
                    // A close ends a close-delimited body; anywhere else it broke the framing.
                    if self.frame == Frame::Close {
                        self.finished = true;
                    } else {
                        self.ended = Some(Ended::Broken);
                        return Some(Err(()));
                    }
                }
                Ok(n) => {
                    self.last_data = Instant::now();
                    self.wire += n;
                    if self.wire > self.limits.max_body {
                        self.ended = Some(Ended::TooLarge);
                        return Some(Err(()));
                    }
                    self.raw.extend_from_slice(&buf[..n]);
                }
                Err(e) if timed_out(&e) => {}
                Err(_) => {
                    self.ended = Some(Ended::Broken);
                    return Some(Err(()));
                }
            }
        }
    }
}

/// POSTs a chat-completions request (`body`, built by the converse adapter) to the loopback
/// server at `address` and feeds the answer's bytes, as they arrive, to the converse stream
/// reader. Loopback only (the converse endpoint's own refusal rules), no proxy, no name lookup,
/// no key, no redirect, no retry; every wait is bounded by `limits`.
///
/// - `Ok(Some(turn))`: the stream was read to its end. The converse rule decides the verdict: a
///   turn is `Complete` once the provider has said why it stopped (a `finish_reason`), even if
///   the connection then closes, times out or breaks its framing before `[DONE]`; its text is
///   intact. A stream cut, timed out or broken before that, or one that carried an error, is
///   `Incomplete`, never complete. A response over [`StreamLimits::max_body`] is always
///   `Incomplete` (`Failed(TooLarge)`), even after a finish.
/// - `Ok(None)`: `keep_going` said stop. The connection is dropped and nothing is recorded.
///   It is asked before every read and about every [`POLL`], so a quiet server is left in
///   well under a second.
/// - `Err(Server)`: the status was not 2xx; the body went through `error_from_body`.
pub fn post_chat_stream(
    address: &str,
    body: &str,
    limits: StreamLimits,
    on_event: impl FnMut(&hideout_converse::openai::StreamEvent),
    keep_going: &dyn Fn() -> bool,
) -> Result<Option<hideout_converse::openai::Turn>, StreamError> {
    use hideout_converse::openai as ai;
    let endpoint = ai::Endpoint::parse(address).map_err(StreamError::Refused)?;
    if body.len() > limits.max_request {
        return Err(StreamError::Refused(ai::AdapterError::TooLarge(
            "request over the limit".into(),
        )));
    }
    let started = Instant::now();
    let call_end = started + limits.total;
    let mut s =
        TcpStream::connect_timeout(&endpoint.socket_addr(), limits.connect.min(limits.total))
            .map_err(|_| StreamError::NoAnswer)?;
    let _ = s.set_nodelay(true);
    let req = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nAccept: text/event-stream\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        endpoint.chat_path(),
        endpoint.host_header(),
        body.len()
    );
    // Sent in pieces: the cancel flag and the total limit are looked at between them, and a
    // server that stops reading ends the call after `connect` without progress.
    let mut last_progress = Instant::now();
    for part in [req.as_bytes(), body.as_bytes()] {
        let mut sent = 0;
        while sent < part.len() {
            if !keep_going() {
                return Ok(None);
            }
            let now = Instant::now();
            if now >= call_end || now.duration_since(last_progress) >= limits.connect {
                return Err(StreamError::Timeout);
            }
            s.set_write_timeout(Some(POLL.min(call_end - now)))
                .map_err(|_| StreamError::NoAnswer)?;
            let end = (sent + 16 * 1024).min(part.len());
            match s.write(&part[sent..end]) {
                Ok(0) => return Err(StreamError::NoAnswer),
                Ok(n) => {
                    sent += n;
                    last_progress = Instant::now();
                }
                Err(e) if timed_out(&e) => {}
                Err(_) => return Err(StreamError::NoAnswer),
            }
        }
    }

    // The head.
    let head_end = (Instant::now() + limits.first_byte).min(call_end);
    let mut raw = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    let (status, frame, rest) = loop {
        if !keep_going() {
            return Ok(None);
        }
        if let Some((head, rest)) = head(&raw) {
            let status = status_of(head).ok_or(StreamError::Garbled)?;
            let frame = if header(head, "transfer-encoding")
                .is_some_and(|t| t.eq_ignore_ascii_case("chunked"))
            {
                Frame::Chunked(ChunkAt::Size)
            } else if let Some(len) = header(head, "content-length") {
                Frame::Length(len.parse().map_err(|_| StreamError::Garbled)?)
            } else {
                Frame::Close
            };
            let rest = rest.to_vec();
            break (status, frame, rest);
        }
        if raw.len() > MAX_HEAD {
            return Err(StreamError::Garbled);
        }
        let now = Instant::now();
        if now >= head_end {
            return Err(StreamError::Timeout);
        }
        let wait = POLL.min(head_end - now).max(Duration::from_millis(1));
        s.set_read_timeout(Some(wait))
            .map_err(|_| StreamError::NoAnswer)?;
        match s.read(&mut buf) {
            Ok(0) => return Err(StreamError::NoAnswer),
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            Err(e) if timed_out(&e) => {}
            Err(_) => return Err(StreamError::NoAnswer),
        }
    };

    let mut body = Body {
        sock: s,
        raw: rest,
        frame,
        finished: false,
        ended: None,
        deferred: None,
        wire: 0,
        limits,
        call_end,
        last_data: Instant::now(),
        keep_going,
    };
    if !(200..300).contains(&status) {
        // The server's own words, a bounded amount of them.
        let mut text = Vec::new();
        for piece in body.by_ref() {
            let Ok(p) = piece else { break };
            let room = MAX_ERROR_BODY - text.len();
            text.extend_from_slice(&p[..p.len().min(room)]);
            if text.len() >= MAX_ERROR_BODY {
                break;
            }
        }
        if body.ended == Some(Ended::Cancelled) {
            return Ok(None);
        }
        return Err(StreamError::Server(ai::error_from_body(status, &text)));
    }
    let turn = ai::read_stream(body.by_ref(), on_event, keep_going);
    // Dropping `body` closes the socket: a cancelled stream's connection ends here.
    let Some(turn) = turn else { return Ok(None) };
    if body.ended == Some(Ended::Cancelled) {
        return Ok(None);
    }
    Ok(Some(match (body.ended, turn) {
        (Some(Ended::TooLarge), ai::Turn::Complete { text, .. }) => ai::Turn::Incomplete {
            partial: text,
            why: ai::Incomplete::Failed(ai::AdapterError::TooLarge(
                "response over the limit".into(),
            )),
        },
        (
            Some(Ended::TooLarge),
            ai::Turn::Incomplete {
                partial,
                why: ai::Incomplete::Disconnected,
            },
        ) => ai::Turn::Incomplete {
            partial,
            why: ai::Incomplete::Failed(ai::AdapterError::TooLarge(
                "response over the limit".into(),
            )),
        },
        (_, turn) => turn,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_pc_with_a_port() {
        assert!(loopback("http://127.0.0.1:1234").is_some());
        assert!(loopback("http://localhost:1234/").is_some());
        assert!(loopback("http://[::1]:1234").is_some());
        for bad in [
            "https://127.0.0.1:1234",
            "http://127.0.0.2:1234",
            "http://example.com:1234",
            "http://127.0.0.1",
            "http://127.0.0.1:0",
            "http://127.0.0.1:01234",
            "http://127.0.0.1:1234/v1",
            "http://user@127.0.0.1:1234",
        ] {
            assert!(loopback(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_made_up_chunk_size_is_refused_not_a_panic() {
        for size in [
            "ffffffffffffffff",
            "fffffffffffffffe",
            "7fffffffffffffff",
            "400001",
        ] {
            let r = format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{size}\r\nx");
            assert_eq!(complete(r.as_bytes()), Some(None), "{size}");
            assert!(matches!(
                reply_complete(r.as_bytes()),
                Some(Err(NetFail::Garbled))
            ));
        }
    }

    #[test]
    fn reads_length_and_chunked_bodies() {
        let r = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(complete(r), Some(Some(b"{}".to_vec())));
        let r = b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\n{}";
        assert_eq!(complete(r), None, "more to come");
        let r =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\n{\r\n1\r\n}\r\n0\r\n\r\n";
        assert_eq!(complete(r), Some(Some(b"{}".to_vec())));
        let r = b"HTTP/1.1 500 Oops\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(complete(r), Some(None));
    }

    // ------------------------------------------------ streamed chat POST (#2123 L3c)

    use hideout_converse::openai::{read_stream, AdapterError, Incomplete, StreamEvent, Turn};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::thread::{self, JoinHandle};

    const NORMAL: &[u8] = include_bytes!("../../../hideout-converse/fixtures/normal.sse");
    const DISCONNECT: &[u8] = include_bytes!("../../../hideout-converse/fixtures/disconnect.sse");
    const ERROR_BODY: &[u8] = include_bytes!("../../../hideout-converse/fixtures/error_body.json");

    /// A fake server on 127.0.0.1 that takes one request, hands it to the test, and then runs
    /// `act` on the connection.
    struct Fake {
        address: String,
        request: mpsc::Receiver<(String, Vec<u8>)>,
        thread: JoinHandle<()>,
    }

    fn fake(act: impl FnOnce(&mut TcpStream) + Send + 'static) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (tx, request) = mpsc::channel();
        let thread = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_nodelay(true).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                if let Some((h, b)) = head(&raw) {
                    let len: usize = header(h, "content-length")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    if b.len() >= len {
                        let _ = tx.send((h.to_string(), b[..len].to_vec()));
                        break;
                    }
                }
                match s.read(&mut buf) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => raw.extend_from_slice(&buf[..n]),
                }
            }
            act(&mut s);
        });
        Fake {
            address,
            request,
            thread,
        }
    }

    fn chunked(parts: &[&[u8]]) -> Vec<u8> {
        let mut out = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for p in parts {
            out.extend_from_slice(format!("{:x}\r\n", p.len()).as_bytes());
            out.extend_from_slice(p);
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(b"0\r\n\r\n");
        out
    }

    fn quick() -> StreamLimits {
        StreamLimits {
            connect: Duration::from_secs(2),
            first_byte: Duration::from_secs(5),
            idle: Duration::from_secs(5),
            total: Duration::from_secs(20),
            ..StreamLimits::default()
        }
    }

    fn run(f: &Fake, limits: StreamLimits) -> Result<Option<Turn>, StreamError> {
        post_chat_stream(&f.address, "{\"stream\":true}", limits, |_| {}, &|| true)
    }

    fn fixture_turn(bytes: &[u8]) -> Turn {
        read_stream(vec![Ok::<_, ()>(bytes.to_vec())], |_| {}, || true).unwrap()
    }

    #[test]
    fn stream_refuses_non_loopback() {
        for bad in [
            "http://example.test:1234",
            "http://api.invalid",
            "https://127.0.0.1:1234",
            "http://127.0.0.2:1234",
            "http://user@127.0.0.1:1234",
        ] {
            let r = post_chat_stream(bad, "{}", quick(), |_| {}, &|| true);
            assert!(
                matches!(r, Err(StreamError::Refused(AdapterError::BadEndpoint(_)))),
                "{bad}: {r:?}"
            );
        }
        let big = "x".repeat(33);
        let limits = StreamLimits {
            max_request: 32,
            ..quick()
        };
        let r = post_chat_stream("http://127.0.0.1:9", &big, limits, |_| {}, &|| true);
        assert!(matches!(
            r,
            Err(StreamError::Refused(AdapterError::TooLarge(_)))
        ));
    }

    #[test]
    fn nothing_listening_is_no_answer() {
        // A freed port can be taken again at once by a fake server of a test running in
        // parallel (Windows hands ports out again quickly), which then answers. So try a few
        // fresh ports: a real regression fails on every one, a lost race only on some.
        let mut last = None;
        for _ in 0..5 {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            drop(l);
            let r = post_chat_stream(
                &format!("http://127.0.0.1:{port}"),
                "{}",
                quick(),
                |_| {},
                &|| true,
            );
            if r == Err(StreamError::NoAnswer) {
                return;
            }
            last = Some(r);
        }
        panic!("no port gave NoAnswer; last: {last:?}");
    }

    #[test]
    fn request_json_equal_under_preserve_order() {
        let sent = r#"{"model":"qwen-local","messages":[{"role":"user","content":"hi"}],"stream":true,"stream_options":{"include_usage":true}}"#;
        let f = fake(|s| {
            s.write_all(&chunked(&[NORMAL])).unwrap();
        });
        let turn = post_chat_stream(&f.address, sent, quick(), |_| {}, &|| true)
            .unwrap()
            .unwrap();
        assert_eq!(turn, fixture_turn(NORMAL));
        let (head, body) = f.request.recv().unwrap();
        let first = head.lines().next().unwrap();
        assert_eq!(first, "POST /v1/chat/completions HTTP/1.1");
        assert!(header(&head, "host").unwrap().starts_with("127.0.0.1:"));
        assert_eq!(header(&head, "content-type"), Some("application/json"));
        assert!(header(&head, "authorization").is_none());
        assert!(header(&head, "origin").is_none());
        // Parsed, not bytes: the workspace's serde_json keeps key order, converse's tests do not.
        let a: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let b: serde_json::Value = serde_json::from_str(sent).unwrap();
        assert_eq!(a, b);
        f.thread.join().unwrap();
    }

    #[test]
    fn chunked_split_at_every_byte_matches_fixture() {
        // The whole response goes out one byte per write, so every chunk header, chunk end
        // and event boundary is cut at every possible place.
        let wire = chunked(&[&NORMAL[..100], &NORMAL[100..101], &NORMAL[101..]]);
        let f = fake(move |s| {
            for b in wire.chunks(1) {
                // The reader leaves at [DONE], before the closing chunk is out.
                if s.write_all(b).is_err() {
                    return;
                }
            }
        });
        let mut events = 0;
        let turn = post_chat_stream(&f.address, "{}", quick(), |_| events += 1, &|| true)
            .unwrap()
            .unwrap();
        assert_eq!(turn, fixture_turn(NORMAL));
        assert!(events > 4);
        assert!(matches!(turn, Turn::Complete { .. }));
        f.thread.join().unwrap();
    }

    #[test]
    fn length_and_close_framed_streams_match_fixture() {
        let with_length = fake(|s| {
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                NORMAL.len()
            );
            s.write_all(head.as_bytes()).unwrap();
            s.write_all(NORMAL).unwrap();
        });
        assert_eq!(
            run(&with_length, quick()).unwrap().unwrap(),
            fixture_turn(NORMAL)
        );
        let until_close = fake(|s| {
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .unwrap();
            s.write_all(NORMAL).unwrap();
        });
        assert_eq!(
            run(&until_close, quick()).unwrap().unwrap(),
            fixture_turn(NORMAL)
        );
    }

    #[test]
    fn close_mid_event_is_incomplete_never_complete() {
        // A close-delimited answer cut inside an event.
        let f = fake(|s| {
            s.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
            s.write_all(&NORMAL[..NORMAL.len() / 2]).unwrap();
        });
        let t = run(&f, quick()).unwrap().unwrap();
        assert!(t.assistant_text().is_none(), "{t:?}");
        // A chunked answer cut inside a chunk, and one cut on a promise of more.
        let cut = fake(|s| {
            let full = chunked(&[DISCONNECT]);
            s.write_all(&full[..full.len() - 40]).unwrap();
        });
        let t = run(&cut, quick()).unwrap().unwrap();
        assert!(
            matches!(
                t,
                Turn::Incomplete {
                    why: Incomplete::Disconnected,
                    ..
                }
            ),
            "{t:?}"
        );
        let short = fake(|s| {
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\n")
                .unwrap();
            s.write_all(DISCONNECT).unwrap();
        });
        let t = run(&short, quick()).unwrap().unwrap();
        assert!(t.assistant_text().is_none(), "{t:?}");
    }

    #[test]
    fn non_200_maps_error_from_body() {
        let f = fake(|s| {
            let head = format!(
                "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                ERROR_BODY.len()
            );
            s.write_all(head.as_bytes()).unwrap();
            s.write_all(ERROR_BODY).unwrap();
        });
        assert_eq!(
            run(&f, quick()),
            Err(StreamError::Server(AdapterError::Server {
                status: Some(400),
                message: "Context size has been exceeded.".into()
            }))
        );
        // An error with a chunked plain-text body.
        let g = fake(|s| {
            let mut out =
                b"HTTP/1.1 503 Service Unavailable\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
            out.extend_from_slice(b"c\r\nno model yet\r\n0\r\n\r\n");
            s.write_all(&out).unwrap();
        });
        assert_eq!(
            run(&g, quick()),
            Err(StreamError::Server(AdapterError::Server {
                status: Some(503),
                message: "no model yet".into()
            }))
        );
    }

    #[test]
    fn cancel_stops_without_retry() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (closed_tx, closed_rx) = mpsc::channel();
        let over = std::sync::Arc::new(AtomicBool::new(false));
        let seen_over = over.clone();
        let acceptor = thread::spawn(move || {
            let mut connections = 0;
            let mut handlers = Vec::new();
            while !seen_over.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut s, _)) => {
                        connections += 1;
                        let tx = closed_tx.clone();
                        handlers.push(thread::spawn(move || {
                            s.set_nonblocking(false).unwrap();
                            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                            let mut raw = [0u8; 4096];
                            let _ = s.read(&mut raw);
                            let mut head =
                                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
                            let first = &NORMAL[..700];
                            head.extend_from_slice(format!("{:x}\r\n", first.len()).as_bytes());
                            head.extend_from_slice(first);
                            head.extend_from_slice(b"\r\n");
                            s.write_all(&head).unwrap();
                            // Then say nothing and wait for the client to drop the connection.
                            let gone = matches!(s.read(&mut raw), Ok(0) | Err(_));
                            tx.send(gone).unwrap();
                        }));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(10)),
                }
            }
            for h in handlers {
                h.join().unwrap();
            }
            connections
        });
        let stop = AtomicBool::new(false);
        let mut seen = 0;
        let started = Instant::now();
        let r = post_chat_stream(
            &address,
            "{}",
            quick(),
            |_: &StreamEvent| {
                seen += 1;
                stop.store(true, Ordering::SeqCst);
            },
            &|| !stop.load(Ordering::SeqCst),
        );
        assert_eq!(r, Ok(None), "nothing is recorded");
        assert!(seen >= 1);
        assert!(started.elapsed() < Duration::from_secs(3), "left at once");
        assert!(
            closed_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            "the connection was dropped"
        );
        // Room for a retry to show up, then count.
        thread::sleep(Duration::from_millis(400));
        over.store(true, Ordering::SeqCst);
        assert_eq!(acceptor.join().unwrap(), 1, "no second connection");
    }

    #[test]
    fn cancel_while_the_server_is_silent_leaves_within_a_poll() {
        let f = fake(|s| {
            s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                .unwrap();
            thread::sleep(Duration::from_millis(1500));
        });
        let flag = AtomicBool::new(true);
        let started = Instant::now();
        let r = thread::scope(|sc| {
            sc.spawn(|| {
                thread::sleep(Duration::from_millis(200));
                flag.store(false, Ordering::SeqCst);
            });
            post_chat_stream(&f.address, "{}", quick(), |_| {}, &|| {
                flag.load(Ordering::SeqCst)
            })
        });
        assert_eq!(r, Ok(None));
        assert!(started.elapsed() < Duration::from_millis(1200));
        f.thread.join().unwrap();
    }

    #[test]
    fn idle_gap_timeout_is_incomplete() {
        let f = fake(|s| {
            let mut out = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
            let first = &NORMAL[..400];
            out.extend_from_slice(format!("{:x}\r\n", first.len()).as_bytes());
            out.extend_from_slice(first);
            out.extend_from_slice(b"\r\n");
            s.write_all(&out).unwrap();
            thread::sleep(Duration::from_secs(3));
        });
        let limits = StreamLimits {
            idle: Duration::from_millis(300),
            ..quick()
        };
        let started = Instant::now();
        let t = run(&f, limits).unwrap().unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(
            matches!(
                t,
                Turn::Incomplete {
                    why: Incomplete::Disconnected,
                    ..
                }
            ),
            "{t:?}"
        );
        f.thread.join().unwrap();
    }

    #[test]
    fn a_server_that_never_answers_is_a_timeout() {
        let f = fake(|_s| thread::sleep(Duration::from_secs(2)));
        let limits = StreamLimits {
            first_byte: Duration::from_millis(300),
            ..quick()
        };
        let started = Instant::now();
        assert_eq!(run(&f, limits), Err(StreamError::Timeout));
        assert!(started.elapsed() < Duration::from_millis(1800));
        f.thread.join().unwrap();
    }

    #[test]
    fn total_limit_ends_a_stream_that_keeps_dribbling() {
        let f = fake(|s| {
            s.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
            for _ in 0..40 {
                if s.write_all(b": ping\n\n").is_err() {
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
        });
        let limits = StreamLimits {
            total: Duration::from_millis(400),
            ..quick()
        };
        let started = Instant::now();
        let t = run(&f, limits).unwrap().unwrap();
        // The server would end the stream itself at about 2 s.
        assert!(started.elapsed() < Duration::from_millis(1500));
        assert!(t.assistant_text().is_none());
        let _ = f.thread.join();
    }

    #[test]
    fn oversized_response_is_incomplete_too_large() {
        let f = fake(|s| {
            s.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
            let delta = b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"aaaaaaaaaaaaaaaaaaaaaaaa\"}}]}\n\n";
            for _ in 0..400 {
                if s.write_all(delta).is_err() {
                    return;
                }
            }
        });
        let limits = StreamLimits {
            max_body: 8 * 1024,
            ..quick()
        };
        let t = run(&f, limits).unwrap().unwrap();
        match t {
            Turn::Incomplete {
                partial,
                why: Incomplete::Failed(AdapterError::TooLarge(_)),
            } => assert!(!partial.is_empty()),
            other => panic!("{other:?}"),
        }
        let _ = f.thread.join();
    }

    #[test]
    fn oversized_chunk_size_is_refused_not_allocated() {
        let f = fake(|s| {
            s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffff\r\nx")
                .unwrap();
        });
        let t = run(&f, quick()).unwrap().unwrap();
        assert!(
            matches!(
                t,
                Turn::Incomplete {
                    why: Incomplete::Failed(AdapterError::TooLarge(_)),
                    ..
                }
            ),
            "{t:?}"
        );
        f.thread.join().unwrap();
    }

    /// The fixture up to the end of the event that carries `finish_reason`, before usage and
    /// `[DONE]`.
    fn up_to_finish() -> &'static [u8] {
        let text = std::str::from_utf8(NORMAL).unwrap();
        let usage = text.find("\"choices\": [], \"usage\"").unwrap();
        let at = text[..usage].rfind("data: ").unwrap();
        &NORMAL[..at]
    }

    #[test]
    fn a_stream_that_finished_stays_complete_when_it_then_breaks() {
        let want = "Hello w\u{f6}rld!";
        // Closed before [DONE], inside the next chunk's framing.
        let cut = fake(|s| {
            let mut out = chunked(&[up_to_finish()]);
            out.truncate(out.len() - 5);
            out.extend_from_slice(b"5\r\nda");
            s.write_all(&out).unwrap();
        });
        // Silent after the finish until the idle limit.
        let quiet = fake(|s| {
            let full = chunked(&[up_to_finish()]);
            s.write_all(&full[..full.len() - 5]).unwrap();
            thread::sleep(Duration::from_secs(2));
        });
        let idle = StreamLimits {
            idle: Duration::from_millis(300),
            ..quick()
        };
        // Garbage framing after the finish.
        let garbled = fake(|s| {
            let mut out = chunked(&[up_to_finish()]);
            out.truncate(out.len() - 5);
            out.extend_from_slice(b"zz\r\n");
            s.write_all(&out).unwrap();
        });
        for (f, limits) in [(&cut, quick()), (&quiet, idle), (&garbled, quick())] {
            match run(f, limits).unwrap().unwrap() {
                Turn::Complete { text, .. } => assert_eq!(text, want),
                other => panic!("{other:?}"),
            }
        }
        // But over the size limit it is Incomplete even after a finish.
        let big = fake(|s| {
            let _ = s.write_all(&chunked(&[up_to_finish()]));
        });
        let small = StreamLimits {
            max_body: 256,
            ..quick()
        };
        assert!(matches!(
            run(&big, small).unwrap().unwrap(),
            Turn::Incomplete {
                why: Incomplete::Failed(AdapterError::TooLarge(_)),
                ..
            }
        ));
    }

    /// A server that takes the connection and then does not read for a while.
    fn stalled_server() -> (String, JoinHandle<()>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let t = thread::spawn(move || {
            let (_s, _) = l.accept().unwrap();
            thread::sleep(Duration::from_millis(2500));
        });
        (address, t)
    }

    fn huge_request() -> (String, StreamLimits) {
        // Far more than the socket buffers hold, so the send blocks.
        let body = format!("{{\"x\":\"{}\"}}", "a".repeat(96 * 1024 * 1024));
        let limits = StreamLimits {
            max_request: 128 * 1024 * 1024,
            total: Duration::from_millis(600),
            ..quick()
        };
        (body, limits)
    }

    #[test]
    fn a_server_that_stops_reading_ends_the_send_by_the_total_limit() {
        let (address, t) = stalled_server();
        let (body, limits) = huge_request();
        let started = Instant::now();
        let r = post_chat_stream(&address, &body, limits, |_| {}, &|| true);
        assert_eq!(r, Err(StreamError::Timeout));
        assert!(started.elapsed() < Duration::from_millis(1800));
        t.join().unwrap();
    }

    #[test]
    fn cancel_during_the_send_leaves_at_once_and_records_nothing() {
        let (address, t) = stalled_server();
        let (body, limits) = huge_request();
        let limits = StreamLimits {
            total: Duration::from_secs(20),
            connect: Duration::from_secs(20),
            ..limits
        };
        let go = AtomicBool::new(true);
        let started = Instant::now();
        let r = thread::scope(|sc| {
            sc.spawn(|| {
                thread::sleep(Duration::from_millis(300));
                go.store(false, Ordering::SeqCst);
            });
            post_chat_stream(&address, &body, limits, |_| {}, &|| {
                go.load(Ordering::SeqCst)
            })
        });
        assert_eq!(r, Ok(None));
        assert!(started.elapsed() < Duration::from_millis(1500));
        t.join().unwrap();
    }
}
