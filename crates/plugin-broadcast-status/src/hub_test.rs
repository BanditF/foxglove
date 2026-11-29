//! The app over a real hub, in memory (#1534): the router's permission checks, its saved-secret
//! store (the in-memory one), its network broker and its button presses as Hideout sends them,
//! with a stand-in for OBS on a loopback port. The app's own loop runs on a thread: no program
//! is started and no window is made.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use foxglove_plugin::Plugin;
use hideout_contract::capability::Holder;
use hideout_contract::module::{Context, Module};
use hideout_router::server::Hub;
use hideout_router::{ModuleEntry, Origin, Out, Router, Settings};
use hideout_services::{net::Broker, HostServices};
use serde_json::{json, Value};

const ID: &str = "org.foxglove.broadcast-status";
const WAIT: Duration = Duration::from_secs(30);

/// A stand-in for OBS with a password set: it greets each connection, and answers the
/// snapshot of one that identifies.
fn stand_in_obs(listener: TcpListener) {
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            // Ends in an error when the app gives the connection up.
            std::thread::spawn(move || serve(stream));
        }
    });
}

fn serve(mut s: TcpStream) -> io::Result<()> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8];
        s.read_exact(&mut b)?;
        head.push(b[0]);
    }
    s.write_all(
        b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
    )?;
    send(
        &mut s,
        &json!({"op": 0, "d": {"rpcVersion": 1,
            "authentication": {"challenge": "ch", "salt": "sa"}}}),
    )?;
    let identify = recv(&mut s)?;
    assert_eq!(
        identify["d"]["authentication"],
        json!(crate::obs::auth("test-password", "sa", "ch"))
    );
    send(&mut s, &json!({"op": 2, "d": {"negotiatedRpcVersion": 1}}))?;
    for _ in 0..3 {
        let ask = recv(&mut s)?;
        let data = json!({"outputActive": false, "currentProgramSceneName": "Gameplay"});
        send(
            &mut s,
            &json!({"op": 7, "d": {"requestType": ask["d"]["requestType"],
                "requestId": ask["d"]["requestId"],
                "requestStatus": {"result": true, "code": 100}, "responseData": data}}),
        )?;
    }
    // Held open until the app or the test goes away.
    while recv(&mut s).is_ok() {}
    Ok(())
}

/// A short, unmasked text frame.
fn send(s: &mut TcpStream, message: &Value) -> io::Result<()> {
    let text = message.to_string();
    let mut frame = vec![0x81];
    if text.len() < 126 {
        frame.push(text.len() as u8);
    } else {
        frame.push(126);
        frame.extend_from_slice(&(text.len() as u16).to_be_bytes());
    }
    frame.extend_from_slice(text.as_bytes());
    s.write_all(&frame)
}

/// One masked text frame.
fn recv(s: &mut TcpStream) -> io::Result<Value> {
    let mut head = [0u8; 2];
    s.read_exact(&mut head)?;
    if head[0] != 0x81 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let len = match head[1] & 0x7F {
        126 => {
            let mut l = [0u8; 2];
            s.read_exact(&mut l)?;
            u16::from_be_bytes(l) as usize
        }
        n => n as usize,
    };
    let mut mask = [0u8; 4];
    s.read_exact(&mut mask)?;
    let mut body = vec![0u8; len];
    s.read_exact(&mut body)?;
    body.iter_mut()
        .enumerate()
        .for_each(|(i, b)| *b ^= mask[i % 4]);
    serde_json::from_slice(&body).map_err(|_| io::ErrorKind::InvalidData.into())
}

/// The hub's side: what it hears from the app, and what it asks of it.
struct Hideout {
    hub: Hub,
    events: Receiver<Out>,
    tag: u64,
}

impl Hideout {
    fn next(&self, what: &str, until: Instant) -> Out {
        let left = until.saturating_duration_since(Instant::now());
        self.events
            .recv_timeout(left)
            .unwrap_or_else(|_| panic!("never saw {what}"))
    }

    /// Waits for the app's panels, registered or patched, to say `words`.
    fn shows(&self, words: &str) -> String {
        let until = Instant::now() + WAIT;
        loop {
            let said = match self.next(words, until) {
                Out::Panels { panels, .. } => panels.to_string(),
                Out::Patch { params, .. } => params.to_string(),
                _ => continue,
            };
            if said.contains(words) {
                return said;
            }
        }
    }

    /// Presses the page's "Try again" and waits for the app's answer.
    fn press(&mut self) -> Result<Value, Value> {
        self.tag += 1;
        let tag = self.tag;
        self.hub.act(|r| {
            r.call_module(
                ID,
                "ui.event",
                json!({"panel": "page", "node": "retry", "kind": "click", "value": null}),
                tag,
                Instant::now(),
            )
        });
        let until = Instant::now() + WAIT;
        loop {
            match self.next("the answer to the press", until) {
                Out::HubResult { tag: t, result } if t == tag => return result,
                _ => {}
            }
        }
    }
}

#[test]
fn try_again_connects_once_hideout_lets_the_app_read_the_saved_password() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    stand_in_obs(listener);

    // The app's manifest, with OBS on that port.
    let manifest = include_str!("../module.toml").replace("4455", &port.to_string());
    let manifest = Module::parse(&manifest, &Context::default()).unwrap();
    let all: Vec<String> = [
        &format!("net.connect:127.0.0.1:{port}"),
        "apps.watch:obs64.exe",
        "facts.write:broadcast.*",
        "secrets",
    ]
    .map(String::from)
    .to_vec();
    let without: Vec<String> = all.iter().filter(|p| *p != "secrets").cloned().collect();

    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.add_module(ModuleEntry {
        id: ID.into(),
        name: "OBS".into(),
        holder: Holder::FirstParty,
        granted: without,
        catalog_provide: Some(vec![]),
        channel_risk: BTreeMap::new(),
        activate_on_call: false,
        panels: None,
        settings_dir: String::new(),
        data_dir: String::new(),
        registered_version: None,
    });
    router.apply_manifest(&manifest);
    let (events, rx) = mpsc::channel();
    let hub = Hub::new(router, events);
    hub.set_services(Arc::new(HostServices {
        net: Some(Broker::default()),
        mic: None,
    }));
    // The user saved the password; OBS is open.
    hub.act(|r| r.set_secret(ID, "obs-password", Some("test-password".into()), 1));
    hub.act(|r| r.publish("apps.running.obs64", json!(true)));
    let mut hideout = Hideout {
        hub: hub.clone(),
        events: rx,
        tag: 1,
    };

    let (from_hub, to_app) = io::pipe().unwrap();
    let (from_app, to_hub) = io::pipe().unwrap();
    hub.attach(Origin::Bridged(ID.into()), from_app, to_app);
    std::thread::spawn(move || {
        let plugin = Plugin::connect_over(from_hub, to_hub, "broadcast-status", "1.0.0")
            .expect("the app connects");
        crate::run(plugin, port, false, None);
    });

    let page = hideout.shows("Can't read the password");
    assert!(page.contains("How to allow it"), "{page}");

    // Not allowed yet: the press is refused with what to do, and the page stays.
    let refused = hideout.press().expect_err("refused while not allowed");
    assert_eq!(
        refused["data"]["reason"],
        "Still not allowed. Allow “Keep its own secrets” for OBS on the Apps page."
    );

    // The user allows it. The app isn't told; the press reads the password and connects.
    hub.act(|r| r.set_module_grants(ID, all));
    assert_eq!(hideout.press(), Ok(json!({})));
    hideout.shows("Connecting…");
    hideout.shows("Off air");
}
