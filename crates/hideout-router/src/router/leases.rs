// SPDX-License-Identifier: MIT
//! Leases (contract §8.5): taking, refusing, ending and resuming them, and who holds them.

use super::*;

impl Router {
    /// Tells `provider` a lease it handed out has ended (§8.5, v1.3). With no ready connection
    /// of it (a new instance is starting), the notice waits for its `module.ready` (v1.14).
    pub(super) fn lease_closed(
        &mut self,
        provider: &str,
        lease: &str,
        reason: &str,
        out: &mut Vec<Out>,
    ) {
        match self.ready_conn(provider) {
            Some(p) => lease_closed_to(p, lease, reason, out),
            None => self.keep_close(provider, vec![(lease.to_string(), reason.to_string())]),
        }
    }

    /// Keeps `lease.closed` notices for `module`'s next `module.ready` (§8.5, v1.14).
    pub(super) fn keep_close(&mut self, module: &str, closes: Vec<(String, String)>) {
        let kept = self.restart_closes.entry(module.to_string()).or_default();
        kept.extend(closes);
        let over = kept.len().saturating_sub(MAX_RESTART_CLOSES);
        if over > 0 {
            kept.drain(..over);
            log::warn!(
                "router: {module}: {over} lease.closed notices dropped (over {MAX_RESTART_CLOSES})"
            );
        }
    }

    /// The live leases at provider `module` whose holder is the same caller as `conn` (its
    /// caller key, as the in-flight caps count): a second connection of one caller shares the
    /// room (§8.5, v1.15).
    pub(super) fn leases_of(&self, module: &str, conn: ConnId) -> usize {
        let key = self.caller_key(conn);
        self.leases
            .iter()
            .filter(|((m, _), l)| m == module && self.caller_key(l.holder) == key)
            .count()
    }

    /// Whether `conn` holds `lease` at provider `module` (§8.5, v1.14).
    pub(super) fn holds(&self, conn: ConnId, module: &str, lease: &str) -> bool {
        self.leases
            .get(&(module.to_string(), lease.to_string()))
            .is_some_and(|l| l.holder == conn)
    }

    /// A routed call naming a lease is forwarded only for its holder (§8.5, v1.14). `None` when
    /// it may go on; else the refusal to send back. The id is not echoed (it may be anything).
    pub(super) fn lease_refusal(
        &self,
        conn: ConnId,
        module: &str,
        id: &Value,
        params: &Value,
    ) -> Option<Value> {
        let lease = named_lease(params)?;
        if self.holds(conn, module, lease) {
            return None;
        }
        log::debug!("router: a call to {module} named a lease its caller doesn't hold; refused");
        Some(refusal(
            id,
            code::INVALID_PARAMS,
            "invalid params",
            hideout_contract::lease::error_id::LEASE_UNKNOWN,
            "That lease isn't yours or has ended.",
        ))
    }

    /// The user's Resume (§8.5, v1.17): every live lease at `provider` whose method is of
    /// `family` ends now, and the provider hears `lease.closed {reason: "revoked"}` for each.
    /// Holders aren't told; a later call naming one answers `lease.unknown`.
    pub fn end_leases(&mut self, provider: &str, family: &str) -> Vec<Out> {
        let mut out = Vec::new();
        let mut gone: Vec<(String, String)> = self
            .leases
            .iter()
            .filter(|(k, l)| {
                k.0 == provider && hideout_contract::lease::family(&l.method) == family
            })
            .map(|(k, _)| k.clone())
            .collect();
        gone.sort();
        if !gone.is_empty() {
            log::info!(
                "router: the user ended {} {family} leases at {provider}",
                gone.len()
            );
        }
        for k in gone {
            self.leases.remove(&k);
            self.lease_closed(
                &k.0,
                &k.1,
                hideout_contract::lease::reason::REVOKED,
                &mut out,
            );
        }
        self.sync_lease_holders(&mut out);
        out
    }

    /// The tray's Resume (§8.5, v1.18): [`Router::end_leases`], then the provider hears
    /// `lease.end {family}` (a notification) so it ends the holds it keeps outside the hub too.
    pub fn resume_leases(&mut self, provider: &str, family: &str) -> Vec<Out> {
        let mut out = self.end_leases(provider, family);
        if let Some(p) = self.ready_conn(provider) {
            out.push(Out::Send(
                p,
                json!({"jsonrpc": "2.0", "method": hideout_contract::lease::LEASE_END,
                       "params": {"family": family}}),
            ));
        }
        out
    }

    /// `lease.holders` (v1.21): keeps `names` as the callers `module` holds `family` for outside
    /// the hub. Cleaned, each once, at most [`hideout_contract::lease::HOLDERS_MAX_NAMES`];
    /// empty removes the list, unless `owed` (v1.23) keeps the family as `[]`. `Err` when the
    /// family is not one this module may list.
    pub(super) fn set_local_holders(
        &mut self,
        conn: ConnId,
        module: &str,
        family: &str,
        names: &[String],
        owed: bool,
        now: Instant,
    ) -> Result<(), i64> {
        use hideout_contract::lease::{
            HOLDERS_FAMILY_MAX, HOLDERS_MAX_FAMILIES, HOLDERS_MAX_NAMES,
        };
        // Only a family the module has a route in: it names holds of its own, never another
        // app's (the tray would show a pause nobody holds).
        if family.is_empty()
            || family.len() > HOLDERS_FAMILY_MAX
            || family.chars().any(char::is_control)
            || !self.routes.iter().any(|r| {
                r.module == module && hideout_contract::lease::family(&r.pattern) == family
            })
        {
            return Err(code::INVALID_PARAMS);
        }
        let mut clean: Vec<String> = Vec::new();
        for n in names {
            let n = Self::clean_holder_name(n);
            if !clean.contains(&n) {
                clean.push(n);
            }
            if clean.len() >= HOLDERS_MAX_NAMES {
                break;
            }
        }
        let by = self.local_holders_by.get(module).copied();
        // The same list again changes nothing and costs nothing.
        let same = by.is_some_and(|b| b.0 == conn)
            && match self.local_holders.get(module).and_then(|f| f.get(family)) {
                // A kept `[]` (owed) is not the same as removing it.
                Some(old) => *old == clean && (!clean.is_empty() || owed),
                None => clean.is_empty() && !owed,
            };
        if same {
            return Ok(());
        }
        if by.is_some_and(|(_, at)| now.saturating_duration_since(at) < HOLDERS_GAP) {
            return Err(code::RATE_LIMITED);
        }
        // Another connection's lists (an older instance) are not this one's to keep.
        if by.is_some_and(|b| b.0 != conn) {
            self.local_holders.remove(module);
        }
        let fams = self.local_holders.entry(module.to_string()).or_default();
        if clean.is_empty() && !owed {
            fams.remove(family);
        } else if fams.contains_key(family) || fams.len() < HOLDERS_MAX_FAMILIES {
            fams.insert(family.to_string(), clean);
        } else {
            return Err(code::INVALID_PARAMS);
        }
        if fams.is_empty() {
            self.local_holders.remove(module);
        }
        self.local_holders_by
            .insert(module.to_string(), (conn, now));
        Ok(())
    }

    /// Keeps the hub fact `module.<provider>.lease_holders` (§8.5, v1.17) on the live leases:
    /// set where somebody holds one, removed where nobody does. Called after every change.
    pub(super) fn sync_lease_holders(&mut self, out: &mut Vec<Out>) {
        if self.leases.is_empty() && self.local_holders.is_empty() && self.holders_shown.is_empty()
        {
            return;
        }
        type Families = BTreeMap<String, std::collections::BTreeSet<String>>;
        let mut held: BTreeMap<String, Families> = BTreeMap::new();
        for ((provider, _), l) in &self.leases {
            held.entry(provider.clone())
                .or_default()
                .entry(hideout_contract::lease::family(&l.method).to_string())
                .or_default()
                .insert(self.holder_name(l.holder));
        }
        for (provider, families) in &self.local_holders {
            for (family, names) in families {
                held.entry(provider.clone())
                    .or_default()
                    .entry(family.clone())
                    .or_default()
                    .extend(names.iter().cloned());
            }
        }
        let gone: Vec<String> = self
            .holders_shown
            .iter()
            .filter(|p| !held.contains_key(*p))
            .cloned()
            .collect();
        for p in gone {
            self.set_fact(&hideout_contract::lease::holders_key(&p), Value::Null, out);
        }
        self.holders_shown = held.keys().cloned().collect();
        for (p, families) in held {
            let key = hideout_contract::lease::holders_key(&p);
            let value = json!(families);
            if self.facts.get(&key) != Some(&value) {
                self.set_fact(&key, value, out);
            }
        }
    }

    /// A provider's result for caller `c` (§8.5): a `lease` in it makes `c` the holder. Returns
    /// what `c` gets: the result, or `lease.reused` when another connection holds that id.
    pub(super) fn take_lease(
        &mut self,
        provider_conn: ConnId,
        c: ConnId,
        method: &str,
        mut needs: Vec<Capability>,
        result: Result<Value, Value>,
        out: &mut Vec<Out>,
    ) -> Result<Value, Value> {
        let Ok(r) = &result else { return result };
        let Some(Who::Module { id: provider, .. }) = self.conns.get(&provider_conn).map(|x| &x.who)
        else {
            return result;
        };
        let Some(lease) = named_lease(r) else {
            return result;
        };
        let (provider, lease) = (provider.clone(), lease.to_string());
        if !hideout_contract::lease::valid_id(&lease) {
            // Not a lease to the hub (v1.14): passed on, never recorded or closed.
            log::warn!(
                "router: {provider} handed out a lease id that breaks the id rule; not kept"
            );
            return result;
        }
        let key = (provider.clone(), lease.clone());
        if self.leases.get(&key).is_some_and(|l| l.holder != c) {
            // The provider gave out a live id twice: the first holder keeps it, and the second
            // caller is not made a holder of someone else's lease (v1.14).
            log::warn!("router: {provider} handed out a lease id another caller holds; refused");
            return Err(json!({
                "code": code::BACKEND,
                "message": "backend",
                "data": {"id": hideout_contract::lease::error_id::LEASE_REUSED,
                         "reason": "The provider handed out a lease that is already taken."}
            }));
        }
        if !self.conns.contains_key(&c) {
            // The caller is gone (a disconnect turns its waiter into a tombstone first, so this
            // is belt and braces): nobody holds it.
            let disconnect = hideout_contract::lease::reason::DISCONNECT;
            lease_closed_to(provider_conn, &lease, disconnect, out);
            return result;
        }
        // The caller's grant narrowed while this call ran (a permission switched off, or
        // (#1470) a program the user forgot), and it no longer holds what the call needed: it
        // is not made the holder. Nor is a withdrawn version (§12.4), whenever it asked. The
        // lease the provider made ends at once, and the caller is told it is denied.
        if let Some(cc) = self.conns.get(&c) {
            let lost = needs.iter().find(|n| !still_holds(&cc.caps, n));
            if cc.revoked || lost.is_some() {
                let who = cc.who.clone();
                if self.leases.remove(&key).is_some() {
                    self.sync_lease_holders(out);
                }
                lease_closed_to(
                    provider_conn,
                    &lease,
                    hideout_contract::lease::reason::REVOKED,
                    out,
                );
                let lost = lost.or_else(|| needs.first());
                let reason = self.needs_permission(c, &who, method, lost);
                return Err(json!({
                    "code": code::DENIED,
                    "message": "denied",
                    "data": {"reason": reason}
                }));
            }
        }
        if !self.leases.contains_key(&key) && self.leases_of(&provider, c) >= MAX_LEASES_PER_CALLER
        {
            // One caller can't take every lease a provider has room for (v1.15, #1120): the
            // provider sees all routed callers as one connection, so the cap per caller lives
            // here. The lease the provider made is ended at once; the caller is told.
            log::warn!("router: a caller is over its {MAX_LEASES_PER_CALLER} leases at {provider}; refused");
            lease_closed_to(
                provider_conn,
                &lease,
                hideout_contract::lease::reason::REVOKED,
                out,
            );
            return Err(json!({
                "code": code::RATE_LIMITED,
                "message": "rate-limited",
                "data": {"id": hideout_contract::lease::error_id::LEASE_LIMIT,
                         "reason": "Too many leases are held at this provider. Release one first."}
            }));
        }
        if (provider == LEGACY_FOXGLOVE_ID && !self.routes.iter().any(|r| r.module == provider))
            || self.provider_lost(&provider, method)
        {
            // The provider lost the method while this call ran, or
            // no route covers the legacy module any more (the grant was taken away while the
            // call ran): the lease is ended, never kept (#1155-B).
            self.lease_closed(&provider, &lease, "revoked", out);
            return result;
        }
        // The holder getting its own id again keeps what the earlier calls needed too.
        if let Some(held) = self.leases.get(&key) {
            add_needs(&mut needs, &held.needs);
        }
        self.leases.insert(
            key,
            Lease {
                holder: c,
                method: method.to_string(),
                needs,
            },
        );
        result
    }

    /// Ends the leases the connections in `changed` hold under a permission they no longer have,
    /// after their grant narrowed: each provider is told `lease.closed {reason: "revoked"}`
    /// (§8.5). A lease is checked against what the calls that handed it out needed.
    pub(super) fn end_lost_leases(&mut self, changed: &[ConnId], out: &mut Vec<Out>) {
        let mut gone: Vec<(String, String)> = self
            .leases
            .iter()
            .filter(|(_, l)| {
                changed.contains(&l.holder)
                    && l.needs
                        .iter()
                        .any(|n| !still_holds(&self.conns[&l.holder].caps, n))
            })
            .map(|(k, _)| k.clone())
            .collect();
        if gone.is_empty() {
            return;
        }
        gone.sort();
        for k in gone {
            self.leases.remove(&k);
            self.lease_closed(&k.0, &k.1, "revoked", out);
        }
        self.sync_lease_holders(out);
    }

    /// Ends `revoked` the leases whose provider has no route for their method any more: every
    /// such lease of a provider `strict` names, and any other provider's once it may not
    /// provide the method (§6.3).
    pub(super) fn end_unrouted_leases(
        &mut self,
        strict: fn(&Self, &str) -> bool,
        out: &mut Vec<Out>,
    ) {
        let mut gone: Vec<(String, String)> = self
            .leases
            .iter()
            .filter(|(k, l)| {
                (strict(self, &k.0) && self.unrouted(&k.0, &l.method))
                    || self.provider_lost(&k.0, &l.method)
            })
            .map(|(k, _)| k.clone())
            .collect();
        gone.sort();
        for k in gone {
            self.leases.remove(&k);
            self.lease_closed(&k.0, &k.1, "revoked", out);
        }
    }
}
