// SPDX-License-Identifier: MIT
//! The grant step of a direct channel (§8.4): the router brokers `channel.open` and
//! `channel.create`, checks the provider's `{pipe}` answer, and steps out. Frames never pass
//! through it: they flow on the provider's own one-time pipe. So the hub keeps a bounded list
//! of the channels it handed out, to tell their providers when one has to end.

use crate::ConnId;
use hideout_contract::channel::parse_channel_pipe;
use std::cmp::Reverse;

/// The hub's Windows session: a contained provider's pipe is only ever in it. `None` (not
/// read, or not Windows) refuses every container-namespace name.
fn hub_session() -> Option<u32> {
    #[cfg(windows)]
    return hideout_acl::own_session().ok();
    #[cfg(not(windows))]
    None
}
use serde_json::{json, Value};

/// Error 6, backend (§8.1).
const BACKEND: i64 = 6;

/// The provider connection a `channel.create` answer came from.
pub(crate) struct Provider {
    /// Its display name, for refusals.
    pub name: String,
    /// Its process id, when the transport knows it: the consumer checks the pipe's server.
    pub pid: Option<u32>,
    /// Its AppContainer SID, when it runs in one (§7.7).
    pub app_container: Option<String>,
}

/// The consumer's answer from the provider's `channel.create` result: `{pipe, nonce}` (and
/// `pid`, the provider's, when known: v1.10, #1092) when the pipe is a local channel pipe
/// (v1.4, #977), else error 6 with `data.id` `channel.pipe`, so a consumer is never sent to
/// another machine's pipe or to the router's own. A contained provider's pipe must be in its
/// own container's namespace, and only its pipe may be: a provider can't send a consumer to
/// another module's pipe that way.
pub(crate) fn grant(
    result: Result<Value, Value>,
    nonce: &str,
    provider: &Provider,
) -> Result<Value, Value> {
    let r = result?;
    let pipe = r.get("pipe").and_then(Value::as_str);
    // A contained provider can make pipes only in its own namespace, so any other name from it
    // is someone else's pipe; a provider outside one never names a container's. The name is
    // parsed whole and strictly, and a container's namespace counts only in the hub's own
    // session (#1092 review).
    let ok = pipe.is_some_and(|p| match parse_channel_pipe(p) {
        Some(None) => provider.app_container.is_none(),
        Some(Some((session, sid))) => {
            provider.app_container.as_deref() == Some(sid) && hub_session() == Some(session)
        }
        None => false,
    });
    match pipe {
        Some(pipe) if ok => {
            let mut g = json!({"pipe": pipe, "nonce": nonce});
            if let Some(pid) = provider.pid {
                g["pid"] = json!(pid);
            }
            Ok(g)
        }
        _ => {
            let name = &provider.name;
            log::warn!("router: {name} answered channel.create with a bad pipe: {r}");
            Err(json!({
                "code": BACKEND,
                "message": "backend",
                "data": {
                    "id": "channel.pipe",
                    "reason": format!(
                        "{name} offered a channel Hideout won't connect to. Update {name}."
                    ),
                },
            }))
        }
    }
}

/// Who a handed-out channel went to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Consumer {
    /// A program outside Hideout, by its program file.
    Tool(String),
    /// An app, by its id.
    App(String),
    /// The hub's own panel host (§5.4).
    Panels,
}

impl Consumer {
    /// Whether both are one consumer: a program file's path is compared ignoring case.
    fn is(&self, other: &Consumer) -> bool {
        match (self, other) {
            (Consumer::Tool(a), Consumer::Tool(b)) => a.eq_ignore_ascii_case(b),
            _ => self == other,
        }
    }
}

/// A channel the hub handed out (§8.4). It is kept by who it went to, not by that consumer's
/// connection to the hub: the stream may outlive the connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Handed {
    pub consumer: Consumer,
    /// The provider connection that made the pipe.
    pub provider: ConnId,
    /// The provider's app id.
    pub module: String,
    pub channel: String,
    /// The consumer's process, as `channel.create` named it.
    pub pid: Option<u32>,
}

/// The most handed-out channels the hub keeps track of. One more ends the oldest channel of
/// whoever holds the most ([`Handed::same_holder`]).
const HANDED_MAX: usize = 256;
/// The most of them for one app or program file. One more ends that consumer's oldest. The
/// panel host has no such limit: it is counted once for each channel of each provider
/// connection.
const HANDED_PER_CONSUMER: usize = 16;

impl Handed {
    /// Whether both count toward one holder's share of [`HANDED_MAX`]: an app or a program
    /// file by itself, the panel host once for each app that provides to it.
    fn same_holder(&self, other: &Handed) -> bool {
        self.consumer.is(&other.consumer)
            && (self.consumer != Consumer::Panels || self.module == other.module)
    }
}

/// The handed-out channels the hub keeps track of, oldest first.
#[derive(Default)]
pub(crate) struct HandedOut(Vec<Handed>);

impl HandedOut {
    /// Where the oldest channel of whoever holds the most is. Of several that hold as many,
    /// the one with the oldest channel.
    fn oldest_of_the_largest(&self) -> Option<usize> {
        // `min_by_key` keeps the first of equals, and the list is oldest first.
        (0..self.0.len()).min_by_key(|&at| {
            let held = self.0.iter().filter(|h| h.same_holder(&self.0[at]));
            Reverse(held.count())
        })
    }

    /// Notes `new`; opening the same one again counts once. Returns those that no longer fit,
    /// for the caller to tell their providers to end them.
    #[must_use]
    pub fn keep(&mut self, new: Handed) -> Vec<Handed> {
        let consumer = new.consumer.clone();
        self.0.retain(|h| {
            !(h.consumer.is(&consumer)
                && h.provider == new.provider
                && h.channel == new.channel
                && h.pid == new.pid)
        });
        self.0.push(new);
        let mut over = Vec::new();
        loop {
            let own = |h: &Handed| h.consumer.is(&consumer);
            // The consumer's own limit first, then the limit of all.
            let at = if consumer != Consumer::Panels
                && self.0.iter().filter(|h| own(h)).count() > HANDED_PER_CONSUMER
            {
                self.0.iter().position(own)
            } else if self.0.len() > HANDED_MAX {
                self.oldest_of_the_largest()
            } else {
                None
            };
            let Some(at) = at else { return over };
            over.push(self.0.remove(at));
        }
    }

    /// Takes off the list those `gone` picks, oldest first.
    #[must_use]
    pub fn take(&mut self, mut gone: impl FnMut(&Handed) -> bool) -> Vec<Handed> {
        let (taken, kept) = std::mem::take(&mut self.0)
            .into_iter()
            .partition(|h| gone(h));
        self.0 = kept;
        taken
    }

    /// Provider connection `conn` ended: its pipes went with it, so nothing is left to end.
    pub fn provider_gone(&mut self, conn: ConnId) {
        self.0.retain(|h| h.provider != conn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain() -> Provider {
        Provider {
            name: "A".into(),
            pid: None,
            app_container: None,
        }
    }

    fn handed(consumer: Consumer, channel: usize) -> Handed {
        Handed {
            consumer,
            provider: 1,
            module: "a".into(),
            channel: format!("c{channel}"),
            pid: Some(7),
        }
    }

    fn app(id: &str) -> Consumer {
        Consumer::App(id.into())
    }

    #[test]
    fn one_consumer_pushes_out_only_its_own() {
        let mut list = HandedOut::default();
        assert!(list.keep(handed(app("other"), 0)).is_empty());
        for n in 0..HANDED_PER_CONSUMER {
            assert!(list.keep(handed(app("b"), n)).is_empty());
        }
        // The same one again counts once, and is then the newest.
        assert!(list.keep(handed(app("b"), 0)).is_empty());
        let over = list.keep(handed(app("b"), HANDED_PER_CONSUMER));
        assert_eq!(over, vec![handed(app("b"), 1)]);
        // A program file is one consumer however its path is written.
        for n in 0..HANDED_PER_CONSUMER {
            let tool = Consumer::Tool(r"C:\x\t.exe".into());
            assert!(list.keep(handed(tool, n)).is_empty());
        }
        let tool = Consumer::Tool(r"c:\X\T.EXE".into());
        assert_eq!(list.keep(handed(tool, HANDED_PER_CONSUMER)).len(), 1);
        // An app and a program file are never one, whatever they are called.
        let tool = Consumer::Tool("b".into());
        assert!(list.keep(handed(tool, 0)).is_empty());
    }

    #[test]
    fn many_panel_channels_of_one_app_end_only_their_own() {
        let mut list = HandedOut::default();
        // Older than all of them: an app's, a program's, and the panel host's from another app.
        let mut other = handed(Consumer::Panels, 0);
        other.module = "z".into();
        other.provider = 2;
        let tool = Consumer::Tool(r"C:\x\t.exe".into());
        let older = [handed(app("b"), 0), handed(tool, 0), other];
        for h in &older {
            assert!(list.keep(h.clone()).is_empty());
        }
        // The panel host has no limit of its own below that of all.
        let room = HANDED_MAX - older.len();
        for n in 0..room {
            assert!(list.keep(handed(Consumer::Panels, n)).is_empty());
        }
        for n in 0..40 {
            let over = list.keep(handed(Consumer::Panels, room + n));
            assert_eq!(over, vec![handed(Consumer::Panels, n)]);
        }
        // Another consumer's new one takes its room from the largest holder too.
        let over = list.keep(handed(app("c"), 0));
        assert_eq!(over, vec![handed(Consumer::Panels, 40)]);
        let kept = list.take(|_| true);
        assert_eq!(kept.len(), HANDED_MAX);
        assert_eq!(kept[..older.len()], older);
    }

    #[test]
    fn of_equal_holders_the_one_with_the_oldest_channel_gives_way() {
        let mut list = HandedOut::default();
        let apps = HANDED_MAX / HANDED_PER_CONSUMER;
        for a in 0..apps {
            for n in 0..HANDED_PER_CONSUMER {
                let h = handed(app(&format!("a{a}")), n);
                assert!(list.keep(h).is_empty());
            }
        }
        let over = list.keep(handed(app("new"), 0));
        assert_eq!(over, vec![handed(app("a0"), 0)]);
        // The first now holds one fewer than the rest.
        let over = list.keep(handed(app("new"), 1));
        assert_eq!(over, vec![handed(app("a1"), 0)]);
    }

    #[test]
    fn a_gone_providers_channels_are_forgotten() {
        let mut list = HandedOut::default();
        assert!(list.keep(handed(app("b"), 0)).is_empty());
        let mut later = handed(app("b"), 0);
        later.provider = 2;
        assert!(list.keep(later.clone()).is_empty());
        list.provider_gone(1);
        assert_eq!(list.take(|_| true), vec![later]);
    }

    #[test]
    fn only_local_channel_pipes_pass() {
        let ok = grant(
            Ok(json!({"pipe": r"\\.\pipe\hideout-ch-1-0-a-b"})),
            "n",
            &plain(),
        );
        let ok = ok.unwrap();
        assert_eq!(ok["nonce"], "n");
        assert!(ok.get("pid").is_none(), "no pid when the router has none");
        for bad in [
            json!({"pipe": r"\\host\pipe\hideout-ch-x"}),
            json!({}),
            json!({"pipe": 3}),
        ] {
            let e = grant(Ok(bad), "n", &plain()).unwrap_err();
            assert_eq!(e["data"]["id"], "channel.pipe");
        }
        let passed = grant(Err(json!({"code": 1})), "n", &plain()).unwrap_err();
        assert_eq!(passed["code"], 1, "a provider's own error passes unchanged");
    }

    /// #1092: the provider's pid goes to the consumer, and a pipe in an AppContainer's
    /// namespace passes only from that container.
    #[test]
    fn a_contained_providers_pipe_is_its_own() {
        let s = hub_session().expect("the test's session");
        let ns = |sid: &str, session: u32, leaf: &str| {
            format!(r"\\.\pipe\Sessions\{session}\AppContainerNamedObjects\{sid}\{leaf}")
        };
        let mine = &ns("S-1-15-2-7-8", s, "hideout-ch-1-0-a-b");
        let theirs = &ns("S-1-15-2-9-9", s, "hideout-ch-1-0-a-b");
        let p = Provider {
            name: "A".into(),
            pid: Some(42),
            app_container: Some("S-1-15-2-7-8".into()),
        };
        let g = grant(Ok(json!({ "pipe": mine })), "n", &p).unwrap();
        assert_eq!(g["pid"], 42);
        assert_eq!(g["pipe"], mine.as_str());
        // Another container's pipe, from a contained provider or from one outside any.
        assert!(grant(Ok(json!({ "pipe": theirs })), "n", &p).is_err());
        assert!(grant(Ok(json!({ "pipe": mine })), "n", &plain()).is_err());
        // A contained provider can't make a plain pipe: one it names is someone else's.
        assert!(grant(Ok(json!({"pipe": r"\\.\pipe\hideout-ch-1"})), "n", &p).is_err());
        // #1092 review: its own SID, but another session, or a name that walks out of the
        // namespace (to a UNC share), or a second segment.
        for bad in [
            ns("S-1-15-2-7-8", s + 1, "hideout-ch-1-0-a-b"),
            ns(
                "S-1-15-2-7-8",
                s,
                r"hideout-ch-a\..\..\..\..\..\..\UNC\evilhost\share\hideout-ch-x",
            ),
            ns("S-1-15-2-7-8", s, r"hideout-ch-a\hideout-ch-b"),
        ] {
            assert!(grant(Ok(json!({ "pipe": bad })), "n", &p).is_err(), "{bad}");
        }
    }
}
