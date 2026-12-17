//! The network, as a small trait (G4e): the downloader asks for one address with a few headers
//! and gets the answer's head and a body to read. It never follows a redirect itself: the
//! downloader reads each `Location` and checks its host against the request's list first.
//! The real one ([`super::winhttp`]) talks through Windows' own HTTP stack (system TLS, the
//! user's proxy settings); tests use a scripted one and no test reaches a network.

use std::fmt;
use std::io::Read;

/// What a request is, apart from the address.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ask {
    /// `Range: bytes=<from>-`, when carrying on a partial file.
    pub range_from: Option<u64>,
    /// `If-Range`: the entity tag or date the partial file came with.
    pub if_range: Option<String>,
}

/// The first part of an answer.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Head {
    pub status: u16,
    /// `Content-Length` of this answer's body.
    pub content_length: Option<u64>,
    /// `Content-Range`: `bytes <from>-<to>/<total>` (`total` may be `*`), or `bytes */<total>`.
    pub content_range: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    /// `Location`, for a redirect. It can be a signed address: never printed whole.
    pub location: Option<String>,
}

impl fmt::Debug for Head {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let host = self
            .location
            .as_deref()
            .map(|l| super::request::https_host(l).unwrap_or_default());
        f.debug_struct("Head")
            .field("status", &self.status)
            .field("content_length", &self.content_length)
            .field("location_host", &host)
            .finish_non_exhaustive()
    }
}

/// Why a request failed before any body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetError {
    /// No connection: the name didn't resolve, the connection was refused or reset, or it timed out.
    Unreachable,
    /// Anything else: a certificate or protocol failure, an answer that could not be read.
    Failed,
}

/// The network.
pub trait Transport: Send + Sync {
    /// Asks `url` (already checked: `https`, an allowed host). A body that stalls for the
    /// read timeout or fails mid-way ends its reads with an error.
    fn open(&self, url: &str, ask: &Ask) -> Result<(Head, Box<dyn Read + Send>), NetError>;
}

/// `bytes a-b/total` as `(a, total)`; `total` is `None` for `*`.
pub fn parse_content_range(v: &str) -> Option<(Option<u64>, Option<u64>)> {
    let rest = v.trim().strip_prefix("bytes")?.trim_start();
    let (range, total) = rest.split_once('/')?;
    let total = match total.trim() {
        "*" => None,
        t => Some(t.parse().ok()?),
    };
    if range.trim() == "*" {
        return Some((None, total));
    }
    let (from, _to) = range.split_once('-')?;
    Some((Some(from.trim().parse().ok()?), total))
}
