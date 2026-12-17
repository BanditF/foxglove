//! The job's event source (plan G4d, `g4-plan.md` 2.7): ComfyUI's websocket, behind two small
//! traits, and the strict reading of what it says.
//!
//! **The websocket itself is not here.** The plan names the `tungstenite` crate for it, and that
//! crate is in neither lock file nor vendored, so it can't be built offline. The job client
//! (`job`) only needs [`Connector`] and [`Socket`]; the tests use a scripted fake, and the
//! adapter over `tungstenite` is the one addition the PR body spells out. Until it exists the
//! app has no [`Connector`], so no job can run for real (nothing starts by itself either).
//!
//! What must hold of any implementation:
//! - The connection is to the loopback address only, with `clientId=<our uuid>`, and sends no
//!   `Origin` header.
//! - A text frame is at most [`MAX_FRAME`] bytes (a longer one is [`Next::Lost`]); a binary
//!   frame (a preview) is dropped unread.
//! - [`Socket::next`] waits at most `wait`, a deadline and not a tick, and [`Waker::wake`] ends a
//!   wait at once from another thread (a stop pressed, a quit), so nothing polls.
//!
//! What must hold of what it says ([`parse`]): only events of our own `prompt_id` count; a text
//! that isn't an object with a string `type` is dropped; an error's free text is never kept (only
//! whether it names running out of memory, and the node's class name, cut short).

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

/// The longest text frame taken, in bytes.
pub const MAX_FRAME: usize = 1024 * 1024;
/// The longest node id or class name kept.
const NAME_MAX: usize = 64;

/// What one wait on the socket brought.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// A text frame.
    Text(String),
    /// Nothing came before the deadline.
    Quiet,
    /// [`Waker::wake`] was called.
    Woken,
    /// The connection ended or broke, or sent what it must not.
    Lost,
}

/// One open connection to the service's event stream.
pub trait Socket: Send {
    fn next(&mut self, wait: Duration) -> Next;
}

/// Ends a wait on the socket it came with, from any thread.
pub trait Waker: Send + Sync {
    fn wake(&self);
}

/// Why a connection could not be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectFail {
    /// No websocket client is built into this app (the dependency is not added yet).
    Unavailable,
    /// Nothing answered, or the handshake was refused.
    Refused,
}

/// An open stream and the handle that ends its waits.
pub type Opened = (Box<dyn Socket>, Arc<dyn Waker>);

/// Opens the event stream of the service at `address` for `client_id`.
///
/// **What the real adapter (over the `tungstenite` crate, a later PR) must do** (security review of
/// PR 2037, section 8):
/// - Take only `http::loopback(address)` and build `ws://127.0.0.1:<port>/ws?clientId=<uuid>` from
///   the `SocketAddr`; `client_id` must pass `job::uuid_ok`. Use `tungstenite::client(request, stream)`
///   over our own `TcpStream`, never `connect()` (no name is looked up).
/// - Handshake: `Host` is the IP, no `Origin`, no extensions (no compression), no subprotocol, no
///   cookie; any status but 101 is [`ConnectFail::Refused`]; one deadline for the whole handshake.
/// - Limits: a message or frame over [`MAX_FRAME`] is [`Next::Lost`]; binary frames are dropped; a
///   ping, a pong or a binary frame never extends the wait.
/// - [`Socket::next`]: one deadline across its inner loops; `wait == 0` returns [`Next::Quiet`]
///   without setting a zero read timeout; a timeout is `Quiet`; a close or any error is `Lost`.
/// - **The waker must not shut the stream down** (that turns every stop into `Lost` and can swallow
///   the `execution_interrupted` that answers it). Use one named reader thread per connection that
///   blocks on `read` and feeds a bounded `sync_channel`; `next` is `recv_timeout`; `wake()` sends
///   a `Woken` marker into the same channel (edge-triggered, kept if sent before `next`). Dropping
///   the socket shuts the stream, so the thread's life is the job's.
/// - Tests against a loopback websocket server: oversize frame, binary and ping flood, slow
///   handshake, a 302 or 403, no `Origin`, deflate not negotiated, wake before and during `next`.
pub trait Connector: Send + Sync {
    /// Whether this app has a way to open the stream at all. A job that can't be followed is
    /// refused before the service is started or the card is taken.
    fn available(&self) -> bool {
        true
    }

    fn connect(&self, address: &str, client_id: &str) -> Result<Opened, ConnectFail>;
}

/// The connector of an app that has no websocket client: every connect says so.
pub struct NoSocket;

impl Connector for NoSocket {
    fn available(&self) -> bool {
        false
    }

    fn connect(&self, _address: &str, _client_id: &str) -> Result<Opened, ConnectFail> {
        Err(ConnectFail::Unavailable)
    }
}

/// One event of our job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// `execution_start`: it left the line and runs.
    Start,
    /// `execution_cached`.
    Cached,
    /// `executing`: the node that runs, or None when the job has finished.
    Executing { node: Option<String> },
    /// `progress`: step `value` of `max` for `node`.
    Progress { node: String, value: u64, max: u64 },
    /// `executed`: a node produced its output.
    Executed { node: String },
    /// `execution_success`.
    Success,
    /// `execution_error`: whether it names running out of memory, and the failing node's class.
    Error { oom: bool, node_type: String },
    /// `execution_interrupted`.
    Interrupted,
    /// Anything else of ours (`status`, a preview notice): nothing to do.
    Other,
}

fn name(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?;
    (1..=NAME_MAX)
        .contains(&s.len())
        .then(|| s.to_string())
        .filter(|s| {
            s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
        })
}

/// What `text` says about the job `prompt_id`: None when it is not valid, too long, or another
/// job's.
pub fn parse(text: &str, prompt_id: &str) -> Option<Event> {
    if text.len() > MAX_FRAME {
        return None;
    }
    let v: Value = serde_json::from_str(text).ok()?;
    let kind = v.get("type")?.as_str()?;
    let data = v.get("data").filter(|d| d.is_object());
    // An event that names a job is ours or it is nothing to us.
    let named = data.and_then(|d| d.get("prompt_id"));
    if let Some(id) = named {
        if id.as_str() != Some(prompt_id) {
            return None;
        }
    }
    // A job's own events must say whose they are: ComfyUI (or a custom node) can broadcast one
    // with no id to every client, and it is nobody's in particular.
    let ours_only = matches!(
        kind,
        "execution_start"
            | "execution_cached"
            | "execution_success"
            | "execution_error"
            | "execution_interrupted"
            | "executing"
            | "progress"
            | "executed"
    );
    if ours_only && named.is_none() {
        return None;
    }
    let field = |k: &str| data.and_then(|d| d.get(k));
    Some(match kind {
        "execution_start" => Event::Start,
        "execution_cached" => Event::Cached,
        "executing" => Event::Executing {
            node: name(field("node")),
        },
        "progress" => Event::Progress {
            node: name(field("node"))?,
            value: field("value")?.as_u64()?,
            max: field("max")?.as_u64()?,
        },
        "executed" => Event::Executed {
            node: name(field("node"))?,
        },
        "execution_success" => Event::Success,
        "execution_error" => {
            let kind = field("exception_type")
                .and_then(Value::as_str)
                .unwrap_or("");
            let msg: String = field("exception_message")
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .take(2_000)
                .collect();
            Event::Error {
                oom: kind.contains("OutOfMemory")
                    || msg.to_ascii_lowercase().contains("out of memory"),
                node_type: name(field("node_type")).unwrap_or_default(),
            }
        }
        "execution_interrupted" => Event::Interrupted,
        _ => Event::Other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "11111111-2222-4333-8444-555555555555";

    #[test]
    fn only_our_job_counts() {
        let ours = format!(r#"{{"type":"execution_start","data":{{"prompt_id":"{ID}"}}}}"#);
        assert_eq!(parse(&ours, ID), Some(Event::Start));
        let other = r#"{"type":"execution_start","data":{"prompt_id":"someone-else"}}"#;
        assert_eq!(parse(other, ID), None);
        // A status has no job: it is read, and means nothing.
        assert_eq!(
            parse(r#"{"type":"status","data":{"status":{}}}"#, ID),
            Some(Event::Other)
        );
    }

    #[test]
    fn a_job_event_without_our_id_is_nobodys() {
        for k in [
            "execution_start",
            "execution_cached",
            "execution_success",
            "execution_error",
            "execution_interrupted",
            "executing",
            "progress",
            "executed",
        ] {
            let bare = format!(r#"{{"type":"{k}"}}"#);
            let empty = format!(r#"{{"type":"{k}","data":{{"node":"1","value":1,"max":2}}}}"#);
            assert_eq!(parse(&bare, ID), None, "{k}");
            assert_eq!(parse(&empty, ID), None, "{k}");
        }
        assert_eq!(parse(r#"{"type":"something_new"}"#, ID), Some(Event::Other));
    }

    #[test]
    fn odd_text_is_dropped() {
        for t in ["", "x", "[]", r#"{"type":5}"#, r#"{"data":{}}"#] {
            assert_eq!(parse(t, ID), None, "{t}");
        }
        let big = format!(r#"{{"type":"status","pad":"{}"}}"#, "x".repeat(MAX_FRAME));
        assert_eq!(parse(&big, ID), None);
    }

    #[test]
    fn progress_needs_numbers_and_a_plain_node() {
        let ok = format!(
            r#"{{"type":"progress","data":{{"prompt_id":"{ID}","node":"3","value":4,"max":20}}}}"#
        );
        assert_eq!(
            parse(&ok, ID),
            Some(Event::Progress {
                node: "3".into(),
                value: 4,
                max: 20
            })
        );
        let bad = format!(
            r#"{{"type":"progress","data":{{"prompt_id":"{ID}","node":"a b","value":4,"max":20}}}}"#
        );
        assert_eq!(parse(&bad, ID), None);
    }

    #[test]
    fn an_error_keeps_no_free_text() {
        let t = format!(
            r#"{{"type":"execution_error","data":{{"prompt_id":"{ID}","node_type":"KSampler","exception_type":"torch.OutOfMemoryError","exception_message":"a secret prompt"}}}}"#
        );
        assert_eq!(
            parse(&t, ID),
            Some(Event::Error {
                oom: true,
                node_type: "KSampler".into()
            })
        );
    }
}
