//! One bounded HTTP GET to a server on this PC: plain HTTP/1.1 over a loopback socket, no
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
}
