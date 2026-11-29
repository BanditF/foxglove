// SPDX-License-Identifier: MIT
//! Asked and off means off (contract §6.4, v1.26). Some things an app may do on its manifest's
//! declaration alone: offer a declared channel, write the facts it provides, start on a fact. An
//! app that asks for the permission covering one of these and isn't allowed it (waiting, turned
//! down or turned off) gets nothing from the declaration. An app that never asked keeps it.

use std::collections::HashMap;

use hideout_contract::capability::Capability;
use hideout_contract::permission::{fact_write_never_granted, key_matches, Permission};
use hideout_registry::Registry;
use serde_json::Value;

use super::{Out, Router};
use crate::checks::{watches_app, Caps};

/// The method that also needs the permission of its own name, from an app that asks for it.
const LEASE_METHOD: &str = "lighting.lease";

/// What the registry says each app asks for, read before the router is told
/// ([`Router::set_asked`]), so no file is read while the router is held.
#[derive(Debug, Default)]
pub struct Asked(HashMap<String, AppAsked>);

#[derive(Debug)]
struct AppAsked {
    /// The installed manifest's `permissions`; `None` when it couldn't be read.
    manifest: Option<Vec<Capability>>,
    /// What the app's record holds as waiting or turned down.
    record: Vec<Capability>,
}

impl Asked {
    pub fn read(reg: &Registry) -> Asked {
        let apps = reg.inventory.modules.iter().map(|(id, m)| {
            let record = m.pending_permissions.iter().chain(&m.declined_permissions);
            let app = AppAsked {
                manifest: reg.manifest(id).map(|m| m.permissions),
                record: Caps::parse(record).0,
            };
            (id.clone(), app)
        });
        Asked(apps.collect())
    }
}

impl Router {
    /// Takes what the registry says each app asks for. A manifest that couldn't be read keeps
    /// the list the router had. Nothing is ended here: the next narrow pass does that.
    pub fn set_asked(&mut self, asked: Asked) {
        for (id, app) in asked.0 {
            if let Some(manifest) = app.manifest {
                self.asked_manifest.insert(id.clone(), manifest);
            }
            self.asked_record.insert(id, app.record);
        }
    }

    /// Notes `items` as asked for by `module`: what was just turned off stays off, also when
    /// the manifest no longer names it and when a record read earlier is applied later.
    pub(super) fn note_turned_off(&mut self, module: &str, items: &[String]) {
        let off = self.turned_off.entry(module.into()).or_default();
        for c in Caps::parse(items).0 {
            if !off.contains(&c) {
                off.push(c);
            }
        }
    }

    /// Drops the turned-off note of each of `items`: the user allowed it again.
    pub(super) fn note_allowed(&mut self, module: &str, items: &[String]) {
        if let Some(off) = self.turned_off.get_mut(module) {
            let allowed = Caps::parse(items);
            off.retain(|c| !allowed.0.contains(c));
        }
    }

    /// What module `module`'s entry holds now.
    pub(super) fn held(&self, module: &str) -> Caps {
        self.modules
            .get(module)
            .map(|e| Caps::parse(&e.granted))
            .unwrap_or_default()
    }

    /// Whether app `module` asks for a permission `covers` picks and `held` has none it picks.
    pub(super) fn asked_but_off(
        &self,
        module: &str,
        held: &Caps,
        covers: impl Fn(&Capability) -> bool,
    ) -> bool {
        !held.0.iter().any(&covers)
            && [&self.asked_manifest, &self.asked_record, &self.turned_off]
                .iter()
                .any(|a| a.get(module).is_some_and(|a| a.iter().any(&covers)))
    }

    /// [`Router::asked_but_off`] for writing `fact`, a key or a whole registered pattern.
    /// Never for a key no `facts.write` covers (§6.6): there is nothing to switch.
    pub(super) fn write_off(&self, module: &str, held: &Caps, fact: &str) -> bool {
        !fact_write_never_granted(fact)
            && self.asked_but_off(module, held, |c| {
                matches!(c, Capability::Kept(Permission::FactsWrite(p)) if key_matches(p, fact))
            })
    }

    /// [`Router::asked_but_off`] for a call of `method`, which holds `held`: the permission it
    /// is missing.
    pub(super) fn lease_off(&self, module: &str, held: &Caps, method: &str) -> Option<Capability> {
        let lease = Capability::LightingLease;
        (method == LEASE_METHOD && self.asked_but_off(module, held, |c| *c == lease))
            .then_some(lease)
    }

    /// What a lease handed out by `method` to a caller holding `held` also rests on.
    pub(super) fn lease_need(held: &Caps, method: &str) -> Option<Capability> {
        (method == LEASE_METHOD && held.has(&Capability::LightingLease))
            .then_some(Capability::LightingLease)
    }

    /// Whether `module` asks for a permission to read `key` (a read permission or an app watch)
    /// and isn't allowed it: no fact it may not read starts it (§4.6).
    pub(super) fn trigger_off(&self, module: &str, key: &str) -> bool {
        self.asked_but_off(module, &self.held(module), |c| {
            let grant = Caps(vec![c.clone()]).kept();
            grant.can_read_fact(key) || watches_app(&grant, key)
        })
    }

    /// Removes the facts an app wrote and now asks to write without being allowed to (§8.8):
    /// what a switch covers is no longer read as true once it is off.
    pub(super) fn clear_lost_facts(&mut self, out: &mut Vec<Out>) {
        let mut gone: Vec<String> = self
            .fact_writers
            .iter()
            .filter(|(key, m)| self.write_off(m, &self.held(m), key))
            .map(|(key, _)| key.clone())
            .collect();
        gone.sort();
        for key in gone {
            self.fact_writers.remove(&key);
            self.set_fact(&key, Value::Null, out);
        }
    }
}
