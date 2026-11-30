// SPDX-License-Identifier: MIT
//! Passing on an app's events (contract §8.5, §8.8, #1584): who may send one, and who may
//! hear it. The router passes an app's event on only while the app may speak for its name, and
//! a withdrawn app version (§12.4) hears no event at all.

use serde_json::{json, Value};

use super::{ConnId, Out, Router, Who};
use crate::checks::{covers, event_permission};

impl Router {
    /// The event `method` the app `module` sent on `conn`: `to` one lease's holder, or, with no
    /// `to`, to every holder of the event's permission. A `to` that names no live lease of this
    /// app, whatever its type, reaches nobody: it is never sent more widely than it asked.
    pub(super) fn pass_on(
        &self,
        conn: ConnId,
        module: &str,
        method: &str,
        params: Value,
        out: &mut Vec<Out>,
    ) {
        if !self.speaks_for(conn, module, method) {
            log::debug!("router: {module} sent {method}, which it may not send now; dropped");
            return;
        }
        let need = event_permission(method);
        // Whoever gets it has the event's permission, if it takes one, however it is sent
        // (v1.28).
        let may_hear = |k: ConnId| {
            !self.withdrawn(k)
                && self.conns.get(&k).is_some_and(|c| {
                    c.who != Who::New && need.as_ref().is_none_or(|need| c.caps.has(need))
                })
        };
        let lease = match params.get("to") {
            None => None,
            Some(Value::String(lease)) => Some(lease.clone()),
            Some(_) => {
                log::debug!("router: {module} sent {method} to no lease id; dropped");
                return;
            }
        };
        let msg = json!({"jsonrpc": "2.0", "method": method, "params": params});
        // An event for one lease's holder only (§8.8, v1.3).
        if let Some(lease) = lease {
            match self.leases.get(&(module.to_string(), lease.clone())) {
                Some(l) if may_hear(l.holder) => out.push(Out::Send(l.holder, msg)),
                Some(_) => log::debug!(
                    "router: {module} sent {method} to a holder not allowed it; dropped"
                ),
                None => {
                    log::debug!("router: {module} sent {method} to unknown lease {lease}; dropped")
                }
            }
            return;
        }
        if need.is_none() {
            log::debug!("router: {module} sent {method}, which has no audience; dropped");
            return;
        }
        for k in self.conns.keys() {
            if *k != conn && may_hear(*k) {
                out.push(Out::Send(*k, msg.clone()));
            }
        }
    }

    /// Whether `conn` of the app `module` may send the event `name` now: it is ready, its
    /// version isn't withdrawn, what it holds now lets it provide the name
    /// ([`Router::may_provide`]), and no other app's route covers it.
    fn speaks_for(&self, conn: ConnId, module: &str, name: &str) -> bool {
        self.conns.get(&conn).is_some_and(|c| {
            matches!(c.who, Who::Module { ready: true, .. })
                && !c.revoked
                && self.may_provide(module, &c.caps, name)
        }) && !self
            .routes
            .iter()
            .any(|r| r.module != module && covers(&r.pattern, name))
    }

    /// Whether `conn` belongs to a withdrawn app version ([`Router::revoke`]): no event is sent
    /// to it. What ends something it held (`lease.closed`, `channel.closed`, `net.closed`)
    /// still is.
    pub(super) fn withdrawn(&self, conn: ConnId) -> bool {
        self.conns.get(&conn).is_some_and(|c| c.revoked)
    }
}
