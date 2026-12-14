// SPDX-License-Identifier: MIT
//! Buffers that hold a pasted secret are overwritten with zeros before they are freed (#1806).
//!
//! The SDK reads the hub's lines and writes the module's calls through these, so a secret (the
//! `submit` of a `secret` field, the `value` of `secrets.set` and `secrets.get`) is never left
//! in a buffer the SDK made and let go of unzeroed: not the line, not the parsed copies of it,
//! and not the smaller buffers a growing line was copied out of. No crate is added for this; it
//! is the same volatile overwrite `hideout-acp`'s `Secret` uses.
//!
//! What this cannot reach: the reader's own buffer (a `BufReader` keeps the last bytes it read
//! until they are overwritten), the operating system's pipe buffers, and serde_json's scratch
//! space for a string with escapes. A same-user process that can read this one's memory can
//! read the Credential Manager entry as well; the aim is that a pasted key is not left lying
//! about in buffers of ours.

use serde_json::Value;
use std::io;

/// Overwrites `bytes` with zeros in a way the compiler may not remove.
pub fn wipe(bytes: &mut [u8]) {
    for b in bytes.iter_mut() {
        // SAFETY: a valid, aligned pointer into the slice; volatile so the store stays.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    #[cfg(test)]
    seen::record(bytes);
}

/// Overwrites the text of `s` with zeros and empties it. Zeros are valid UTF-8.
pub fn wipe_string(s: &mut String) {
    // SAFETY: the bytes become zeros, which are valid UTF-8.
    wipe(unsafe { s.as_bytes_mut() });
    s.clear();
}

/// Overwrites every string inside `v` (object keys are not touched) and leaves `null`s.
pub fn wipe_value(v: &mut Value) {
    match v {
        Value::String(s) => wipe_string(s),
        Value::Array(a) => a.iter_mut().for_each(wipe_value),
        Value::Object(m) => m.iter_mut().for_each(|(_, v)| wipe_value(v)),
        _ => {}
    }
    *v = Value::Null;
}

/// A parsed message that wipes the strings it still holds when it is dropped.
pub(crate) struct Wiped(pub Value);

impl Drop for Wiped {
    fn drop(&mut self) {
        wipe_value(&mut self.0);
    }
}

/// A byte buffer that is wiped when it is dropped and whenever it outgrows its room: the
/// smaller buffer it is copied out of is wiped before it is freed.
#[derive(Default)]
pub(crate) struct WipeBuf {
    v: Vec<u8>,
}

impl WipeBuf {
    pub fn len(&self) -> usize {
        self.v.len()
    }

    pub fn is_empty(&self) -> bool {
        self.v.is_empty()
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.v
    }

    pub fn extend(&mut self, s: &[u8]) {
        if self.v.capacity() - self.v.len() < s.len() {
            let want = (self.v.len() + s.len()).max(self.v.capacity() * 2).max(256);
            let mut bigger = Vec::with_capacity(want);
            bigger.extend_from_slice(&self.v);
            wipe(&mut self.v);
            self.v = bigger;
        }
        self.v.extend_from_slice(s);
    }

    /// The bytes as text, with no copy. Not UTF-8: the bytes are wiped and this says so.
    pub fn into_string(mut self) -> io::Result<String> {
        match String::from_utf8(std::mem::take(&mut self.v)) {
            Ok(s) => Ok(s),
            Err(e) => {
                let mut bytes = e.into_bytes();
                wipe(&mut bytes);
                Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "stream did not contain valid UTF-8",
                ))
            }
        }
    }
}

/// Reads one line (at most `limit` bytes, the newline included) into a buffer that wipes every
/// smaller one it grew out of; `None` at the end of the stream. The line is the caller's to wipe
/// ([`wipe_string`]). A line that is not UTF-8 is wiped and refused.
pub fn read_line_wiped<R: io::BufRead + ?Sized>(
    reader: &mut R,
    limit: usize,
) -> io::Result<Option<String>> {
    let mut line = WipeBuf::default();
    while line.len() < limit {
        let room = limit - line.len();
        let avail = reader.fill_buf()?;
        if avail.is_empty() {
            break;
        }
        let window = &avail[..avail.len().min(room)];
        let (take, done) = match window.iter().position(|b| *b == b'\n') {
            Some(i) => (i + 1, true),
            None => (window.len(), false),
        };
        line.extend(&window[..take]);
        reader.consume(take);
        if done {
            break;
        }
    }
    if line.is_empty() {
        return Ok(None);
    }
    line.into_string().map(Some)
}

impl io::Write for WipeBuf {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.extend(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for WipeBuf {
    fn drop(&mut self) {
        wipe(&mut self.v);
    }
}

/// What the tests can see: every buffer [`wipe`] was called on, as it was left (after the
/// overwrite and before it was freed). Per thread, so tests do not meet each other's.
#[cfg(test)]
pub(crate) mod seen {
    use std::cell::RefCell;

    thread_local! {
        static LEFT: RefCell<Vec<Vec<u8>>> = const { RefCell::new(Vec::new()) };
    }

    pub fn record(bytes: &[u8]) {
        if !bytes.is_empty() {
            LEFT.with(|l| l.borrow_mut().push(bytes.to_vec()));
        }
    }

    /// The buffers wiped on this thread since the last call.
    pub fn take() -> Vec<Vec<u8>> {
        LEFT.with(|l| std::mem::take(&mut *l.borrow_mut()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    const FAKE: &str = "fake-secret-AAAA-1234";

    #[test]
    fn a_string_is_zeroed_in_place_and_emptied() {
        let mut s = String::from(FAKE);
        seen::take();
        wipe_string(&mut s);
        assert!(s.is_empty());
        let left = seen::take();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].len(), FAKE.len());
        assert!(left[0].iter().all(|b| *b == 0));
    }

    #[test]
    fn a_value_has_every_string_zeroed_but_not_its_keys() {
        let mut v = json!({"a": [FAKE, {"b": FAKE}], "n": 5, "s": FAKE});
        seen::take();
        wipe_value(&mut v);
        assert!(v.is_null());
        let left = seen::take();
        assert_eq!(left.len(), 3, "three strings held it");
        assert!(left
            .iter()
            .all(|b| b.len() == FAKE.len() && b.iter().all(|x| *x == 0)));
    }

    #[test]
    fn a_dropped_message_wipes_what_is_left_in_it() {
        let w = Wiped(json!({"params": {"value": FAKE}}));
        seen::take();
        drop(w);
        let left = seen::take();
        assert_eq!(left.len(), 1);
        assert!(left[0].iter().all(|b| *b == 0) && left[0].len() == FAKE.len());
    }

    #[test]
    fn a_growing_buffer_wipes_each_smaller_one_and_the_last_on_drop() {
        let mut b = WipeBuf::default();
        seen::take();
        for _ in 0..200 {
            b.extend(FAKE.as_bytes());
        }
        assert_eq!(b.len(), 200 * FAKE.len());
        let grown = seen::take();
        assert!(!grown.is_empty(), "it outgrew its room more than once");
        assert!(grown.iter().all(|old| old.iter().all(|x| *x == 0)));
        // Every byte the line had once was wiped in an old buffer: the first one held text.
        assert!(grown[0].len() >= FAKE.len());
        drop(b);
        let last = seen::take();
        assert_eq!(last.len(), 1);
        assert_eq!(last[0].len(), 200 * FAKE.len());
        assert!(last[0].iter().all(|x| *x == 0));
    }

    #[test]
    fn text_that_is_not_utf8_is_wiped_and_refused() {
        let mut b = WipeBuf::default();
        b.write_all(&[0xff, 0xfe, b'x']).unwrap();
        seen::take();
        let e = b.into_string().unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        let left = seen::take();
        assert!(left.iter().all(|w| w.iter().all(|x| *x == 0)) && !left.is_empty());
    }
}
