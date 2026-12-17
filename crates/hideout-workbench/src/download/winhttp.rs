//! The real network: Windows' own HTTP stack (system TLS and certificates, the user's proxy
//! settings, no new TLS crate). Redirects are switched off here: the downloader reads each
//! `Location` itself and checks the host before asking it. `https` only, on port 443.
//!
//! Timeouts: connect 20 s, send 60 s, a read that stalls 60 s. The user agent is generic.
//! Nothing here is reached by a test (no test touches a network); `tests/download.rs` uses a
//! scripted [`super::net::Transport`].

#![cfg(windows)]

use std::ffi::c_void;
use std::io::{self, Read};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_RAW_HEADERS_CRLF, WINHTTP_QUERY_STATUS_CODE,
};

use super::net::{Ask, Head, NetError, Transport};

/// What the app calls itself on the wire: no user data.
pub const USER_AGENT: &str = "hideout-workbench";
const CONNECT_MS: i32 = 20_000;
const STALL_MS: i32 = 60_000;
const MAX_HEAD: usize = 64 * 1024;

type Handle = *mut c_void;

/// An open handle, closed on drop.
struct Owned(Handle);

// SAFETY: a WinHTTP handle may be used from any one thread at a time; this type is moved, not shared.
unsafe impl Send for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle came from a WinHttp open call and is closed once.
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

/// The body of one answer.
struct Body {
    // Dropped in this order: the request first, then its connection, then the session.
    request: Owned,
    _connect: Owned,
    _session: Owned,
}

impl Read for Body {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let want = u32::try_from(buf.len().min(1 << 20)).unwrap_or(1 << 20);
        let mut got = 0u32;
        // SAFETY: `buf` is valid for `want` bytes and `got` is a valid output.
        let ok =
            unsafe { WinHttpReadData(self.request.0, buf.as_mut_ptr().cast(), want, &mut got) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(got as usize)
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// The real transport.
pub struct WinHttp;

impl Transport for WinHttp {
    fn open(&self, url: &str, ask: &Ask) -> Result<(Head, Box<dyn Read + Send>), NetError> {
        let rest = url.strip_prefix("https://").ok_or(NetError::Unreachable)?;
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let host = authority.strip_suffix(":443").unwrap_or(authority);
        let agent = wide(USER_AGENT);
        // SAFETY (all calls below): every pointer is a NUL-terminated wide string that outlives
        // the call, or null where the API allows it; handles are checked before use.
        let session = Owned(unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                null(),
                null(),
                0,
            )
        });
        if session.0.is_null() {
            return Err(NetError::Unreachable);
        }
        // resolve, connect, send, receive
        if unsafe { WinHttpSetTimeouts(session.0, CONNECT_MS, CONNECT_MS, STALL_MS, STALL_MS) } == 0
        {
            return Err(NetError::Unreachable);
        }
        let h = wide(host);
        let connect = Owned(unsafe { WinHttpConnect(session.0, h.as_ptr(), 443, 0) });
        if connect.0.is_null() {
            return Err(NetError::Unreachable);
        }
        let verb = wide("GET");
        let target = wide(path);
        let request = Owned(unsafe {
            WinHttpOpenRequest(
                connect.0,
                verb.as_ptr(),
                target.as_ptr(),
                null(),
                null(),
                null_mut(),
                WINHTTP_FLAG_SECURE,
            )
        });
        if request.0.is_null() {
            return Err(NetError::Unreachable);
        }
        let never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        let set = unsafe {
            WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_REDIRECT_POLICY,
                (&never as *const u32).cast(),
                4,
            )
        };
        if set == 0 {
            return Err(NetError::Unreachable);
        }
        let mut headers = String::new();
        if let Some(from) = ask.range_from {
            headers.push_str(&format!("Range: bytes={from}-\r\n"));
            if let Some(v) = &ask.if_range {
                if v.chars().any(char::is_control) {
                    return Err(NetError::Unreachable);
                }
                headers.push_str(&format!("If-Range: {v}\r\n"));
            }
        }
        if !headers.is_empty() {
            let w = wide(&headers);
            let ok = unsafe {
                WinHttpAddRequestHeaders(request.0, w.as_ptr(), u32::MAX, WINHTTP_ADDREQ_FLAG_ADD)
            };
            if ok == 0 {
                return Err(NetError::Unreachable);
            }
        }
        if unsafe { WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) } == 0 {
            return Err(NetError::Unreachable);
        }
        if unsafe { WinHttpReceiveResponse(request.0, null_mut()) } == 0 {
            return Err(NetError::Unreachable);
        }
        let mut status = 0u32;
        let mut len = 4u32;
        let ok = unsafe {
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&mut status as *mut u32).cast(),
                &mut len,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(NetError::Unreachable);
        }
        let mut head = parse_raw(&raw_headers(&request)?);
        head.status = u16::try_from(status).map_err(|_| NetError::Unreachable)?;
        Ok((
            head,
            Box::new(Body {
                request,
                _connect: connect,
                _session: session,
            }),
        ))
    }
}

/// The answer's header lines, as UTF-16 turned into text.
fn raw_headers(request: &Owned) -> Result<String, NetError> {
    let mut len = 0u32;
    // The first call says how big the buffer must be.
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_RAW_HEADERS_CRLF,
            null(),
            null_mut(),
            &mut len,
            null_mut(),
        )
    };
    let n = (len as usize).div_ceil(2);
    if n == 0 || n * 2 > MAX_HEAD {
        return Err(NetError::Unreachable);
    }
    let mut buf = vec![0u16; n];
    let mut len = u32::try_from(n * 2).map_err(|_| NetError::Unreachable)?;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_RAW_HEADERS_CRLF,
            null(),
            buf.as_mut_ptr().cast(),
            &mut len,
            null_mut(),
        )
    };
    if ok == 0 {
        return Err(NetError::Unreachable);
    }
    buf.truncate(len as usize / 2);
    Ok(String::from_utf16_lossy(&buf))
}

/// The head's headers from the raw lines (the status line and every header, CRLF between).
pub fn parse_raw(raw: &str) -> Head {
    let mut head = Head::default();
    for line in raw.split("\r\n").skip(1) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim().to_string();
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => head.content_length = value.parse().ok(),
            "content-range" => head.content_range = Some(value),
            "etag" => head.etag = Some(value),
            "last-modified" => head.last_modified = Some(value),
            "location" => head.location = Some(value),
            _ => {}
        }
    }
    head
}
