// SPDX-License-Identifier: MIT
//! Facts (contract §5): who may publish a key, what a `facts.*` call may read or write, and
//! how a changed fact reaches its watchers.

use super::*;

impl Router {
    /// Clears the facts a module wrote through an ownership in `before` that it no longer
    /// holds, unless another ownership or a `facts.write` still covers the key.
    pub(super) fn clear_unowned_facts(&mut self, before: &[(String, String)], out: &mut Vec<Out>) {
        let owns = |m: &str, p: &str| {
            self.fact_owners
                .iter()
                .any(|r| r.module == m && r.pattern == p)
        };
        let mut gone: Vec<String> = self
            .fact_writers
            .iter()
            .filter(|(key, m)| {
                before
                    .iter()
                    .any(|(o, p)| o == *m && !owns(o, p) && key_matches(p, key))
                    && !self
                        .fact_owners
                        .iter()
                        .any(|r| &r.module == *m && key_matches(&r.pattern, key))
                    && !self.held(m).kept().can_write_fact(key)
            })
            .map(|(key, _)| key.clone())
            .collect();
        gone.sort();
        for key in gone {
            self.fact_writers.remove(&key);
            self.set_fact(&key, Value::Null, out);
        }
    }

    /// The hub's panel host watches facts starting with any of `prefixes` (`""` = all): each
    /// change comes out as [`Out::Fact`]. Replaces the last list. No permission applies: the
    /// panel host is the hub.
    pub fn watch_facts(&mut self, prefixes: Vec<String>) -> Vec<Out> {
        self.hub_watch = prefixes;
        let mut out = Vec::new();
        for (key, value) in &self.facts {
            if self.hub_watch.iter().any(|p| key.starts_with(p.as_str())) {
                out.push(Out::Fact {
                    key: key.clone(),
                    value: value.clone(),
                });
            }
        }
        out
    }

    /// The fact cache's value for `key`.
    pub fn fact(&self, key: &str) -> Option<&Value> {
        self.facts.get(key)
    }

    /// Publishes a hub fact (`module.<id>.state`, `hub.safe_mode`, ...): `null` removes it.
    pub fn publish(&mut self, key: &str, value: Value) -> Vec<Out> {
        let mut out = Vec::new();
        self.set_fact(key, value, &mut out);
        out
    }

    /// The answer to a fact call the caller may not make. A program outside Hideout gets the
    /// tool refusal words (R2 to R5) for the key or pattern it asked for. A Hideout app is
    /// told what it wanted to share when a write is refused; a refused read stays bare.
    /// `set_by`: who sets the fact, for a write no permission covers (Hideout's own facts, and
    /// the ones a program outside reads without asking), so the words don't send the user to
    /// allow it.
    pub(super) fn fact_denied(
        &self,
        conn: ConnId,
        id: &Value,
        read: bool,
        pattern: &str,
        set_by: Option<&str>,
    ) -> Value {
        use hideout_contract::capability::{tool_class, ToolClass};
        use hideout_contract::permission::Permission;
        let name = match self.conns.get(&conn).map(|c| &c.who) {
            Some(Who::Tool { name, .. }) => name,
            Some(who @ Who::Module { .. })
                if read && hideout_contract::permission::first_party_fact(pattern) =>
            {
                let caller = self.shown_name(who);
                let does = hideout_contract::permission::fact_words(true, pattern);
                return denied(
                    id,
                    Some(&format!(
                        "{caller} can't {does}. Only Hideout's own apps can, so there is nothing to allow."
                    )),
                );
            }
            Some(who @ Who::Module { .. }) if !read => {
                let caller = self.shown_name(who);
                let does = hideout_contract::permission::fact_words(false, pattern);
                let reason = match set_by {
                    Some(by) => {
                        format!("{caller} can't {does}. {by}, so there is nothing to allow.")
                    }
                    None => format!(
                        "{caller} needs permission to {does}. Allow it in Hideout's permissions for {caller}."
                    ),
                };
                return denied(id, Some(&reason));
            }
            _ => return denied(id, None),
        };
        let cap = Capability::Kept(if read {
            Permission::FactsRead(pattern.into())
        } else {
            Permission::FactsWrite(pattern.into())
        });
        let never = tool_class(&cap, None) == ToolClass::Never;
        let does = if read && hideout_contract::permission::app_fact_pattern(pattern) {
            // What the key would tell, and no program's name.
            "see which other programs are running".to_string()
        } else {
            hideout_contract::permission::fact_words(read, pattern)
        };
        if read && hideout_contract::permission::first_party_fact(pattern) {
            return denied(
                id,
                Some(&format!(
                    "Hideout never lets a program outside Hideout {does}. Only Hideout's own apps can, so there is nothing to allow."
                )),
            );
        }
        if let Some(who) = set_by {
            return denied(
                id,
                Some(&format!(
                    "Hideout never lets a program outside Hideout {does}. {who}, so there is nothing to allow."
                )),
            );
        }
        denied(id, Some(&self.tool_refusal_words(conn, name, never, &does)))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn facts_call(
        &mut self,
        conn: ConnId,
        caps: &Caps,
        module: Option<&str>,
        id: &Value,
        method: &str,
        params: &Value,
        out: &mut Vec<Out>,
    ) -> Value {
        let grant = caps.kept();
        let s = |k: &str| {
            params
                .get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        match method {
            "facts.get" => {
                let key = s("key");
                if self.kept_from(conn, &key)
                    || (!grant.can_read_fact(&key) && !watches_app(&grant, &key))
                {
                    return self.fact_denied(conn, id, true, &key, None);
                }
                ok(
                    id,
                    json!({"value": self.facts.get(&key).cloned().unwrap_or(Value::Null)}),
                )
            }
            "facts.list" => {
                let pattern = s("pattern");
                if self.kept_from(conn, &pattern)
                    || (!grant.can_subscribe(&pattern) && !watches_app(&grant, &pattern))
                {
                    return self.fact_denied(conn, id, true, &pattern, None);
                }
                let facts: Vec<Value> = self
                    .facts
                    .iter()
                    .filter(|(k, _)| key_matches(&pattern, k) && !self.kept_from(conn, k))
                    .map(|(k, v)| json!({"key": k, "value": v}))
                    .collect();
                ok(id, json!({ "facts": facts }))
            }
            "facts.subscribe" => {
                let pattern = s("pattern");
                if self.kept_from(conn, &pattern)
                    || (!grant.can_subscribe(&pattern) && !watches_app(&grant, &pattern))
                {
                    return self.fact_denied(conn, id, true, &pattern, None);
                }
                let n = self.next_sub;
                self.next_sub += 1;
                self.subs.insert(n, (conn, pattern));
                ok(id, json!({ "subscription": n }))
            }
            "facts.unsubscribe" => {
                let n = params
                    .get("subscription")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                if self.subs.get(&n).is_some_and(|(c, _)| *c == conn) {
                    self.subs.remove(&n);
                }
                ok(id, json!({}))
            }
            _ => {
                let key = s("key");
                // §8.8: `facts.write:<pattern>`, or `facts:` in `provides` (the registered pattern
                // the manifest declares): registering alone writes nothing (#1150). Nor does
                // the declaration of an app that asks for the permission and isn't allowed it
                // (v1.26).
                let declares = |m: &str, held: &Caps| {
                    (self
                        .facts_decl
                        .get(m)
                        .is_some_and(|d| d.iter().any(|d| key_matches(d, &key)))
                        // The first-party link owns `device.*`, which `facts.write` never
                        // covers (§6.6); its registration was checked by `may_own_fact`.
                        || self.modules.get(m).is_some_and(|e| {
                            matches!(e.holder, Holder::FirstParty | Holder::ModulesModule)
                        }))
                        && !self.write_off(m, held, &key)
                };
                let owned = module.is_some_and(|m| {
                    self.fact_owners
                        .iter()
                        .any(|r| r.module == m && key_matches(&r.pattern, &key))
                        && declares(m, caps)
                });
                // The app watch's facts are the hub's too (§4.6, v1.7).
                // (v1.12) So are the microphone's `mic.*` (§8.11).
                let hub_fact = ["module.", "hub.", "apps.", "mic."]
                    .iter()
                    .any(|p| key.starts_with(p));
                // A key another app's registered pattern covers is that app's: `facts.write`
                // held by anyone else doesn't write it (#1466 T5). A route its owner could no
                // longer write under shuts nobody out.
                let foreign = self.fact_owners.iter().any(|r| {
                    module != Some(r.module.as_str())
                        && key_matches(&r.pattern, &key)
                        && declares(&r.module, &self.held(&r.module))
                });
                // A fact a program outside Hideout reads without asking is trusted as the hub's
                // or an app's word, so no such program writes it, whatever it was allowed
                // (#1466 M3).
                let outside = matches!(
                    self.conns.get(&conn).map(|c| &c.who),
                    Some(Who::Tool { .. })
                );
                let free = outside && hideout_contract::permission::tool_free_fact(&key);
                // `facts.write` never covers device.* (§6.6); a registered owner may.
                let ok_write =
                    !hub_fact && !free && (owned || (!foreign && grant.can_write_fact(&key)));
                if !ok_write {
                    // The rule `can_write_fact` reads: no permission covers this key, so there
                    // is nothing for the user to review.
                    let no_grant = hideout_contract::permission::fact_write_never_granted(&key);
                    let set_by = if hub_fact {
                        Some("Hideout sets this itself")
                    } else if free {
                        Some("Only Hideout and its apps set this")
                    } else if no_grant {
                        Some("Only the app that runs your devices sets this")
                    } else if foreign {
                        Some("One of your apps sets this")
                    } else {
                        None
                    };
                    if foreign && !hub_fact && !outside {
                        // Allowing the app helps only where it asks for a write covering this
                        // key and isn't allowed it, and every owner of the key gives way to
                        // that write. A bare name's owner holds its area (`notes.*`), which a
                        // write of the name alone never takes over.
                        let allow_helps = module.is_some_and(|m| self.write_off(m, caps, &key))
                            && self
                                .fact_owners
                                .iter()
                                .filter(|r| {
                                    module != Some(r.module.as_str())
                                        && key_matches(&r.pattern, &key)
                                        && declares(&r.module, &self.held(&r.module))
                                })
                                .all(|r| {
                                    (r.pattern.contains('.') || r.pattern.ends_with('*'))
                                        && self.gives_way_to_a_write(&r.module)
                                });
                        if allow_helps {
                            return self.fact_denied(conn, id, false, &key, None);
                        }
                        // Not a withdrawn grant, so the app is told why.
                        return denied(
                            id,
                            Some("Another app sets this status, so there is nothing to allow."),
                        );
                    }
                    return self.fact_denied(conn, id, false, &key, set_by);
                }
                let value = params.get("value").cloned().unwrap_or(Value::Null);
                match module {
                    Some(m) if !value.is_null() => {
                        self.fact_writers.insert(key.clone(), m.into());
                    }
                    _ => {
                        self.fact_writers.remove(&key);
                    }
                }
                self.set_fact(&key, value, out);
                ok(id, json!({}))
            }
        }
    }

    pub(super) fn set_fact(&mut self, key: &str, value: Value, out: &mut Vec<Out>) {
        let was_open = self.app_open_now(key);
        let changed = if value.is_null() {
            self.facts.remove(key).is_some()
        } else {
            self.facts.insert(key.into(), value.clone()).as_ref() != Some(&value)
        };
        if !changed {
            return;
        }
        if self.hub_watch.iter().any(|p| key.starts_with(p.as_str())) {
            out.push(Out::Fact {
                key: key.into(),
                value: value.clone(),
            });
        }
        for (n, (c, pattern)) in &self.subs {
            if key_matches(pattern, key) && !self.withdrawn(*c) && !self.kept_from(*c, key) {
                out.push(Out::Send(
                    *c,
                    json!({"jsonrpc": "2.0", "method": "facts.changed",
                           "params": {"subscription": n, "key": key, "value": value}}),
                ));
            }
        }
        self.fact_activations(key, &value, out);
        self.app_window_events(key, was_open, &value, out);
        if key == crate::gaming::KEYBOARD_FACT {
            self.gaming_sync(out);
        }
    }
}
