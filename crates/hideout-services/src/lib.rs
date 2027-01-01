// SPDX-License-Identifier: MIT
//! The Hideout hub's host services (docs/hideout-contract.md §8.3, §8.10, §8.11, v1.12),
//! clean-room MIT: what the hub answers itself for modules, contained or not.
//!
//! - [`net::Broker`]: `net.open`, `net.send`, `net.close` and the events `net.data`,
//!   `net.accepted`, `net.closed`; streams per connection, capped, ended with the connection,
//!   or when it may no longer hold them (v1.27).
//! - [`mic::MicService`]: the `mic.*` facts and `audio.inputs.set_mute`, from Core Audio's
//!   callbacks on Windows. Only the installed hub in the user's own folder reaches the real
//!   microphone ([`mic_reach`], #1526).
//! - [`local::LocalServices`] (v1.39): `local.service.start` and `local.service.stop`, a program
//!   an app declared in `[[local_service]]`, started apart from every job and stopped only if
//!   the hub started it.
//!
//! The router checks every call (params and grant) before it gets here; [`HostServices`] is
//! what the hub's [`hideout_router::server::Hub::set_services`] takes.

pub mod local;
pub mod mic;
pub mod mic_reach;
#[cfg(windows)]
mod mic_win;
pub mod net;

use std::sync::Arc;
use std::time::Duration;

use hideout_contract::services::{
    LocalServiceState, LocalServiceStatus, LOCAL_SERVICE_METHODS, LOCAL_SERVICE_START, NET_METHODS,
    SET_MUTE,
};
use hideout_router::server::{Hub, Services, Sink};
use hideout_router::{ConnId, ServiceCall, ServiceError};
use serde_json::Value;

/// The hub's host services; any may be left out.
pub struct HostServices {
    pub net: Option<net::Broker>,
    pub mic: Option<mic::MicService>,
    /// (v1.39) Local services; the hub passes its runner ([`start_with_local`]).
    pub local: Option<local::LocalServices>,
}

impl Services for HostServices {
    fn methods(&self) -> Vec<&'static str> {
        let mut m = Vec::new();
        if self.net.is_some() {
            m.extend_from_slice(NET_METHODS);
        }
        if self.mic.is_some() {
            m.push(SET_MUTE);
        }
        // Always served: a hub that runs no local services (a lab hub, #1765) still answers
        // the call, with a refusal that says so, never "method not found" (journey run 3, #2123).
        m.extend_from_slice(LOCAL_SERVICE_METHODS);
        m
    }

    fn call(&self, call: ServiceCall, sink: &Sink) {
        if let (true, Some(local)) = (
            LOCAL_SERVICE_METHODS.contains(&call.method.as_str()),
            &self.local,
        ) {
            local.call(call, sink);
            return;
        }
        if LOCAL_SERVICE_METHODS.contains(&call.method.as_str()) {
            // This hub runs no local services (a lab hub never starts or stops the PC's real
            // programs). The call was checked already, so say what happened and that the
            // app should ask the user to start it.
            let id = call.params["service"]["id"].as_str().unwrap_or_default();
            let (state, why) = if call.method == LOCAL_SERVICE_START {
                (
                    LocalServiceStatus::Failed,
                    "this Hideout does not start programs for apps; start it yourself",
                )
            } else {
                (
                    LocalServiceStatus::Stopped,
                    "this Hideout does not stop programs for apps; nothing was stopped",
                )
            };
            let v = serde_json::to_value(LocalServiceState {
                service: id.into(),
                state,
                ours: false,
                reason: Some(why.into()),
            })
            .expect("serializable");
            sink.answer(call.call, Ok(v));
            return;
        }
        match (call.method.as_str(), &self.net, &self.mic) {
            (m, Some(net), _) if NET_METHODS.contains(&m) => net.call(call, sink),
            (SET_MUTE, _, Some(mic)) => {
                let muted = call
                    .params
                    .get("muted")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let (sink, n) = (sink.clone(), call.call);
                log::info!(
                    "mic: {} asks to {}",
                    call.caller,
                    if muted { "mute" } else { "unmute" }
                );
                mic.set_mute(
                    muted,
                    Box::new(move |r| {
                        sink.answer(n, r);
                    }),
                );
            }
            (m, _, _) => {
                sink.answer(
                    call.call,
                    Err(ServiceError::new(-32601, "", format!("{m}: not served"))),
                );
            }
        }
    }

    fn gone(&self, conn: ConnId) {
        if let Some(net) = &self.net {
            net.gone(conn);
        }
        if let Some(local) = &self.local {
            local.gone(conn);
        }
    }

    fn narrowed(&self, conn: ConnId, sink: &Sink) {
        if let Some(net) = &self.net {
            net.narrowed(conn, sink);
        }
    }
}

/// Starts the host services on `hub`: the network broker always, the microphone unless
/// `mic` is false or this hub may not touch the real one ([`mic_reach`], #1526: a hub in a folder
/// of its own, which `hub` knows from its suffix, a hub whose lab mode is on (`lab`) and a test
/// build never read or set the PC's microphone). The first `mic.*` facts are published before
/// this returns.
pub fn start(hub: &Hub, mic: bool, lab: bool) -> Arc<HostServices> {
    start_with_local(hub, mic, lab, None)
}

/// [`start`], with the local services (v1.39) when the hub hands them over.
pub fn start_with_local(
    hub: &Hub,
    mic: bool,
    lab: bool,
    local: Option<local::LocalServices>,
) -> Arc<HostServices> {
    let real = mic_reach::set(mic_reach::decide(&hub.folder_suffix(), lab));
    if mic && !real {
        log::warn!("mic: {}", mic_reach::REFUSED);
    }
    let mic = (mic && real).then(|| start_mic(hub.sink()));
    let services = Arc::new(HostServices {
        net: Some(net::Broker::default()),
        mic,
        local,
    });
    hub.set_services(services.clone());
    services
}

#[cfg(windows)]
fn start_mic(sink: Sink) -> mic::MicService {
    mic::MicService::start(
        mic_win::CoreAudio::new,
        Box::new(move |k, v| sink.publish(k, v)),
        Duration::from_secs(5),
    )
}

#[cfg(not(windows))]
fn start_mic(sink: Sink) -> mic::MicService {
    struct None_;
    impl mic::Backend for None_ {
        fn bind_default(&mut self) -> Result<Option<mic::Endpoint>, String> {
            Ok(None)
        }
        fn muted(&mut self) -> Result<bool, String> {
            Err("no microphone control on this system".into())
        }
        fn set_mute(&mut self, _: bool, _: u128) -> Result<(), mic::MuteError> {
            Err(mic::MuteError::Unavailable)
        }
    }
    mic::MicService::start(
        |_| Ok(None_),
        Box::new(move |k, v| sink.publish(k, v)),
        Duration::from_secs(5),
    )
}
