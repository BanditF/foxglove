//! The engine's pipes, bounded (security review M3). The ACP crate reads stdout line by line
//! with no limit, so an engine writing without a newline would grow this process's memory
//! without end (the Job Object caps only the child). [`CappedLines`] counts the bytes since
//! the last newline and fails the read with `InvalidData` once a line passes the limit: the
//! connection ends as a protocol error and the engine is closed. stderr lines are read through
//! a bounded buffer and the rest of an overlong line is skipped.

use std::io::{self, BufRead, Read};
use std::pin::Pin;
use std::task::{Context, Poll};

use futures::io::AsyncRead;

/// The default longest stdout line (one JSON-RPC message): room for large diffs.
pub const LINE_LIMIT: usize = 32 << 20;
/// The longest stderr line kept; the rest of the line is skipped.
pub const STDERR_LINE: usize = 4096;

/// An `AsyncRead` that fails once a line (bytes since the last `\n`) passes `limit`.
pub struct CappedLines<R> {
    inner: R,
    limit: usize,
    since_newline: usize,
}

impl<R> CappedLines<R> {
    pub fn new(inner: R, limit: usize) -> Self {
        CappedLines {
            inner,
            limit,
            since_newline: 0,
        }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for CappedLines<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        if this.since_newline > this.limit {
            return Poll::Ready(Err(overlong(this.limit)));
        }
        let n = match Pin::new(&mut this.inner).poll_read(cx, buf) {
            Poll::Ready(Ok(n)) => n,
            other => return other,
        };
        for &b in &buf[..n] {
            if b == b'\n' {
                this.since_newline = 0;
            } else {
                this.since_newline += 1;
                if this.since_newline > this.limit {
                    log::warn!("acp: the engine wrote a line over {} bytes", this.limit);
                    return Poll::Ready(Err(overlong(this.limit)));
                }
            }
        }
        Poll::Ready(Ok(n))
    }
}

fn overlong(limit: usize) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("the engine wrote a line over {limit} bytes"),
    )
}

/// Reads one line of at most `limit` bytes into `buf` (cleared first); the rest of a longer
/// line is read and dropped. Returns false at the end of the stream.
pub fn read_capped_line<R: BufRead>(
    r: &mut R,
    limit: usize,
    buf: &mut Vec<u8>,
) -> io::Result<bool> {
    buf.clear();
    let n = Read::take(&mut *r, limit as u64).read_until(b'\n', buf)?;
    if n == 0 {
        return Ok(false);
    }
    if buf.last() != Some(&b'\n') && n == limit {
        // Skip to the end of this line without keeping it.
        loop {
            let chunk = r.fill_buf()?;
            if chunk.is_empty() {
                break;
            }
            match chunk.iter().position(|&b| b == b'\n') {
                Some(i) => {
                    r.consume(i + 1);
                    break;
                }
                None => {
                    let len = chunk.len();
                    r.consume(len);
                }
            }
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::io::AsyncReadExt;

    #[test]
    fn lines_under_the_limit_pass_and_an_overlong_one_fails() {
        let data = b"short\nalso fine\n".to_vec();
        let mut r = CappedLines::new(futures::io::Cursor::new(data.clone()), 16);
        let mut out = Vec::new();
        futures::executor::block_on(r.read_to_end(&mut out)).unwrap();
        assert_eq!(out, data);

        let long = vec![b'x'; 100];
        let mut r = CappedLines::new(futures::io::Cursor::new(long), 16);
        let mut out = Vec::new();
        let e = futures::executor::block_on(r.read_to_end(&mut out)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        assert!(out.len() <= 100);
    }

    #[test]
    fn stderr_lines_are_cut_and_the_rest_skipped() {
        let text = format!("{}\nnext\n", "y".repeat(50));
        let mut r = io::BufReader::with_capacity(8, text.as_bytes());
        let mut buf = Vec::new();
        assert!(read_capped_line(&mut r, 10, &mut buf).unwrap());
        assert_eq!(buf, b"yyyyyyyyyy");
        assert!(read_capped_line(&mut r, 10, &mut buf).unwrap());
        assert_eq!(buf, b"next\n");
        assert!(!read_capped_line(&mut r, 10, &mut buf).unwrap());
    }
}
