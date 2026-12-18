// SPDX-License-Identifier: MIT
//! How panels reach the hub's window. The router (H2.3) implements [`PanelFeed`]: it turns the
//! modules' `ui.register`, `ui.patch` and `ui.asset.put` into [`Inbound`] items, and sends the
//! [`Outbound`] answers and `ui.event` calls to the owning module. Nothing here polls: the feed
//! calls its waker when it has something, and the hub drains it on the frame that follows.
//!
//! [`channel`] is an in-process pair for tests and for a router that runs on its own thread.

use crate::model::{
    ChildActionCall, ChildCall, ChildError, HubCall, Outgoing, PanelHost, PanelKey,
};
use hideout_contract::capability::SecretsAccess;
use hideout_contract::error::Error;
use hideout_contract::messages::{
    ChildOpened, UiActivity, UiAssetPut, UiBadge, UiChildGone, UiChildSet, UiChildren, UiPatch,
    UiVisibility,
};
use hideout_contract::panel::{Register, Rejected};
use serde_json::Value;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Calls the hub back (it requests a repaint) when the feed has something to drain.
pub type Waker = Box<dyn Fn() + Send + Sync>;

/// From the modules (through the router) to the panel host.
#[derive(Clone, Debug, PartialEq)]
pub enum Inbound {
    /// `ui.register` (a call: answer with [`Outbound::Registered`] and the same `call`).
    Register {
        call: u64,
        module: String,
        /// The module's name for people.
        name: String,
        /// The module's `[[ui.panels]]` ids, when the router knows its manifest.
        declared: Option<Vec<String>>,
        /// The module's `[[actions]]` ids, when known (`ui.action`, spec v1.4).
        actions: Option<Vec<String>>,
        params: Register,
    },
    /// `ui.patch` (a notification).
    Patch { module: String, patch: UiPatch },
    /// `ui.badge` (a notification, v1.3).
    Badge { module: String, badge: UiBadge },
    /// `ui.children` (a notification, v1.33): the list under one of the module's pages.
    Children { module: String, list: UiChildren },
    /// `ui.child.set` (a notification, v1.33): an open child page's new tree.
    ChildSet { module: String, set: UiChildSet },
    /// `ui.child.gone` (a notification, v1.38): a child's thing is gone, however it went.
    ChildGone { module: String, gone: UiChildGone },
    /// The module's answer to [`Outbound::ChildOpen`] `seq`.
    ChildOpened {
        module: String,
        seq: u64,
        result: Result<ChildOpened, ChildError>,
    },
    /// The module's answer to [`Outbound::ChildAction`] `seq` (v1.38): `Ok` when the thing is
    /// gone.
    ChildActed {
        module: String,
        seq: u64,
        result: Result<(), ChildError>,
    },
    /// `ui.asset.put` (a call: answer with [`Outbound::Asset`]).
    AssetPut {
        call: u64,
        module: String,
        asset: UiAssetPut,
    },
    /// What came of a press of a `launch` button on `module`'s page `panel` (v1.30): `None` when
    /// the press was taken (the last result line clears), then `Some` with how the start ended
    /// (`Err` carries the refusal's own words). Only a hub-made cold page shows it.
    LaunchOutcome {
        module: String,
        panel: String,
        result: Option<Result<(), String>>,
    },
    /// The module's answer to `ui.event` `seq`: `Err(data.reason)` when refused.
    EventResult {
        seq: u64,
        result: Result<(), String>,
    },
    /// A fact a panel binds changed (from `facts.changed`).
    Fact { name: String, value: Value },
    /// The module's instance went away; its panels grey with `state` (§7.8).
    ModuleGone { module: String, state: String },
    /// The module was removed (it left the inventory, §7.1): its panels go for good and the hub
    /// closes its tabs and pop-outs (#1012.4).
    ModuleRemoved { module: String },
    /// The answer to [`Outbound::Call`] `SettingsGet`: the module's values.
    Settings {
        module: String,
        values: serde_json::Map<String, Value>,
    },
    /// The module refused [`Outbound::Call`] `SettingsSet`, with `data.reason`.
    SettingRefused { module: String, reason: String },
    /// The answer to `SecretsStatus`: the saved secret names.
    SecretsSaved { module: String, names: Vec<String> },
    /// The answer to `SecretsStatus` when it can't be told, with the reason.
    SecretsUnread { module: String, reason: String },
    /// Secrets with no value saved for the app now, though one saved earlier exists: the form
    /// says it isn't used.
    SecretsBefore { module: String, names: Vec<String> },
    /// The module's app was added anew: which secrets it has saved is to be asked again.
    SecretsStale { module: String },
    /// Whether the app is served its saved secrets: with the answer to `SecretsStatus`, and
    /// again when that changes (#1534).
    SecretsAccess {
        module: String,
        access: SecretsAccess,
    },
    /// Saving a secret failed, with the reason.
    SecretRefused { module: String, reason: String },
    /// A module's manifest (§4.7): its tiles with `when`, actions and settings.
    Manifest(Box<hideout_contract::module::Module>),
}

/// From the panel host to the modules.
#[derive(Clone, Debug, PartialEq)]
pub enum Outbound {
    /// The `ui.register` result `{rejected}`.
    Registered {
        call: u64,
        module: String,
        rejected: Vec<Rejected>,
    },
    /// The `ui.asset.put` result: `{}` or an error.
    Asset {
        call: u64,
        module: String,
        result: Result<(), Error>,
    },
    /// A `ui.event` call for the owning module only.
    Event(Outgoing),
    /// A `ui.child.open` call for the owning module only (v1.33).
    ChildOpen(ChildCall),
    /// A `ui.child.action` call for the owning module only, sent after the user confirmed
    /// (v1.38).
    ChildAction(ChildActionCall),
    /// A `ui.visibility` notification for the owning module (v1.3), sent on change only.
    Visibility {
        module: String,
        visibility: UiVisibility,
    },
    /// A `ui.activity` notification for the owning module (v1.46): a field it marked
    /// `activity: true` took the focus or its text changed. No text.
    Activity {
        module: String,
        activity: UiActivity,
    },
    /// `action.invoke`, `settings.get` or `settings.set` for the module (§8.8).
    Call(HubCall),
}

/// What the router implements for the hub.
pub trait PanelFeed: Send {
    /// Everything that arrived since the last call. Never blocks.
    fn drain(&mut self) -> Vec<Inbound>;
    fn send(&mut self, out: Outbound);
    /// The feed calls `waker` whenever new items arrive.
    fn set_waker(&mut self, waker: Waker);
    /// Runs the panels' live streams (§5.4, H2.9): opens what `streams` asks for through the
    /// router, reads the channels and draws what is due (`stream_io::StreamIo::pump`). Called
    /// on every pump and after each visibility change. A feed without channels does nothing.
    fn streams(&mut self, _streams: &mut crate::streams::Streams, _now: Instant) {}
    /// A page of `module` came on screen (the `open` activation event, §4.6 v1.10): the hub
    /// starts the module when it waits for `open`. A feed without a supervisor does nothing.
    fn opened(&mut self, _module: &str) {}
    /// These modules have a key bound to one of their actions (§4.6): the hub starts each one
    /// that isn't running, as at enable. Called when the hotkeys start and when the bound keys
    /// change. A feed without a supervisor does nothing.
    fn keys_bound(&mut self, _modules: &[String]) {}
    /// Sends `action.invoke {action, source: "key"}` for a bound key (#991), from any thread:
    /// the hub's hotkeys call it, so a key works while the window is in the tray. A feed
    /// without a router has none.
    fn key_invoker(&self) -> Option<KeyInvoker> {
        None
    }
    /// Sends `action.invoke {action, source: "tray"}` for a tray menu quick action (§5.1 `action`
    /// slot, v1.16), from the UI thread: a module that isn't running is started and gets the
    /// press once it is ready (§4.6). A feed without a router has none.
    fn tray_invoker(&self) -> Option<KeyInvoker> {
        None
    }
}

/// What [`PanelFeed::key_invoker`] gives: called with (module, action) per key press.
pub type KeyInvoker = std::sync::Arc<dyn Fn(&str, &str) + Send + Sync>;

impl PanelHost {
    /// Applies what `feed` has, answers its calls, sends input out, and flushes coalesced
    /// patches. Returns when it needs to run again for a held-back patch (the hub schedules one
    /// repaint then, not a timer loop). `true` in the pair means something changed on screen.
    pub fn pump(&mut self, feed: &mut dyn PanelFeed, now: Instant) -> (bool, Option<Instant>) {
        let mut changed = false;
        for item in feed.drain() {
            match item {
                Inbound::Register {
                    call,
                    module,
                    name,
                    declared,
                    actions,
                    params,
                } => {
                    let rejected = self.register_with(
                        &module,
                        &name,
                        declared.as_deref(),
                        actions.as_deref(),
                        &params,
                    );
                    for r in &rejected {
                        log::warn!("{module}: panel {} rejected: {}", r.panel, r.error);
                    }
                    feed.send(Outbound::Registered {
                        call,
                        module,
                        rejected,
                    });
                    changed = true;
                }
                Inbound::Patch { module, patch } => {
                    if let Err(e) = self.patch(&module, &patch, now) {
                        log::warn!("{module}: ui.patch on {} refused: {e}", patch.panel);
                    }
                    changed = true;
                }
                Inbound::Badge { module, badge } => {
                    self.set_badge(&module, &badge);
                    changed = true;
                }
                Inbound::Children { module, list } => {
                    self.set_children(&module, list);
                    changed = true;
                }
                Inbound::ChildSet { module, set } => {
                    self.set_child(&module, &set);
                    changed = true;
                }
                Inbound::ChildGone { module, gone } => {
                    self.child_reported_gone(&module, &gone);
                    changed = true;
                }
                Inbound::ChildOpened {
                    module,
                    seq,
                    result,
                } => {
                    self.child_result(&module, seq, result);
                    changed = true;
                }
                Inbound::ChildActed {
                    module,
                    seq,
                    result,
                } => {
                    self.child_acted(&module, seq, result);
                    changed = true;
                }
                Inbound::AssetPut {
                    call,
                    module,
                    asset,
                } => {
                    let result = self.assets.put(&asset);
                    changed |= result.is_ok();
                    feed.send(Outbound::Asset {
                        call,
                        module,
                        result,
                    });
                }
                Inbound::EventResult { seq, result } => {
                    self.event_result(seq, result);
                    changed = true;
                }
                Inbound::LaunchOutcome {
                    module,
                    panel,
                    result,
                } => {
                    self.launch_outcome(&PanelKey::new(module, panel), result);
                    changed = true;
                }
                Inbound::Fact { name, value } => changed |= self.set_fact(&name, value),
                Inbound::ModuleGone { module, state } => {
                    self.module_gone(&module, &state);
                    changed = true;
                }
                Inbound::ModuleRemoved { module } => {
                    self.module_removed(&module);
                    changed = true;
                }
                Inbound::Settings { module, values } => {
                    self.settings_result(&module, values);
                    changed = true;
                }
                Inbound::SecretsSaved { module, names } => {
                    self.secrets_result(&module, names.into_iter().collect());
                    changed = true;
                }
                Inbound::SecretsUnread { module, reason } => {
                    self.secrets_unread(&module, reason);
                    changed = true;
                }
                Inbound::SecretsBefore { module, names } => {
                    self.secrets_before(&module, names.into_iter().collect());
                    changed = true;
                }
                Inbound::SecretsStale { module } => {
                    self.secrets_stale(&module);
                    changed = true;
                }
                Inbound::SecretsAccess { module, access } => {
                    self.secrets_access(&module, access);
                    changed = true;
                }
                Inbound::SecretRefused { module, reason } => {
                    self.secret_refused(&module, reason);
                    changed = true;
                }
                Inbound::Manifest(m) => {
                    self.set_manifest(*m);
                    changed = true;
                }
                Inbound::SettingRefused { module, reason } => {
                    self.setting_refused(&module, reason);
                    changed = true;
                }
            }
        }
        self.send_out(feed);
        let next = match (self.flush(now), self.streams.next_wake(now)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        (changed, next)
    }

    /// Sends what the host queued: `ui.event` calls, `ui.visibility` and the hub's own calls.
    pub fn send_out(&mut self, feed: &mut dyn PanelFeed) {
        for e in self.take_events() {
            feed.send(Outbound::Event(e));
        }
        for c in self.take_hub_calls() {
            feed.send(Outbound::Call(c));
        }
        for (module, visibility) in self.take_visibility() {
            feed.send(Outbound::Visibility { module, visibility });
        }
        for (module, activity) in self.take_activity() {
            feed.send(Outbound::Activity { module, activity });
        }
        // After `closed`: a page closed and opened again is asked for in that order.
        for call in self.take_child_calls() {
            feed.send(Outbound::ChildOpen(call));
        }
        for call in self.take_child_actions() {
            feed.send(Outbound::ChildAction(call));
        }
        for module in self.take_opened() {
            feed.opened(&module);
        }
        // After `visible` went out: the panels' streams open or close (§5.4, §5.9), and the
        // feed reads their channels.
        let now = Instant::now();
        self.sync_streams(now);
        feed.streams(&mut self.streams, now);
    }
}

/// The router's end of [`channel`].
pub struct RouterEnd {
    tx: mpsc::Sender<Inbound>,
    rx: mpsc::Receiver<Outbound>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl RouterEnd {
    /// Hands an item to the hub and wakes it.
    pub fn push(&self, item: Inbound) {
        if self.tx.send(item).is_ok() {
            if let Ok(w) = self.waker.lock() {
                if let Some(w) = w.as_ref() {
                    w();
                }
            }
        }
    }

    /// What the hub sent, without blocking.
    pub fn take(&self) -> Vec<Outbound> {
        self.rx.try_iter().collect()
    }
}

/// The hub's end of [`channel`].
pub struct ChannelFeed {
    rx: mpsc::Receiver<Inbound>,
    tx: mpsc::Sender<Outbound>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl PanelFeed for ChannelFeed {
    fn drain(&mut self) -> Vec<Inbound> {
        self.rx.try_iter().collect()
    }

    fn send(&mut self, out: Outbound) {
        let _ = self.tx.send(out);
    }

    fn set_waker(&mut self, waker: Waker) {
        if let Ok(mut w) = self.waker.lock() {
            *w = Some(waker);
        }
    }
}

/// An in-process feed: the router keeps [`RouterEnd`], the hub takes [`ChannelFeed`].
pub fn channel() -> (RouterEnd, ChannelFeed) {
    let (in_tx, in_rx) = mpsc::channel();
    let (out_tx, out_rx) = mpsc::channel();
    let waker = Arc::new(Mutex::new(None));
    (
        RouterEnd {
            tx: in_tx,
            rx: out_rx,
            waker: waker.clone(),
        },
        ChannelFeed {
            rx: in_rx,
            tx: out_tx,
            waker,
        },
    )
}
