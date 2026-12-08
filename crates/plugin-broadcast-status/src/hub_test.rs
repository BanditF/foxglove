//! The app over a real hub, in memory (#1534): the router's permission checks with the program
//! check installed as Hideout installs it, its saved-secret store (the in-memory one), its
//! network broker and its button presses as Hideout sends them, with a stand-in for OBS on a
//! loopback port. The app's own loop runs on a thread: no program is started and no window is
//! made.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use foxglove_plugin::Plugin;
use hideout_contract::capability::{Holder, SecretsAccess};
use hideout_contract::module::{Context, Module};
use hideout_router::server::Hub;
use hideout_router::{ConnId, ModuleEntry, Origin, Out, Router, Settings};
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
        self.goes_to(words, &[])
    }

    /// As [`Hideout::shows`]; nothing the panels say on the way holds any of `never`.
    fn goes_to(&self, words: &str, never: &[&str]) -> String {
        let until = Instant::now() + WAIT;
        loop {
            let said = match self.next(words, until) {
                Out::Panels { panels, .. } => panels.to_string(),
                Out::Patch { params, .. } => params.to_string(),
                _ => continue,
            };
            for n in never {
                assert!(!said.contains(n), "said {n:?} on the way: {said}");
            }
            if said.contains(words) {
                return said;
            }
        }
    }

    /// Waits for the next word on whether the app is served its saved secrets.
    fn access(&self) -> SecretsAccess {
        let until = Instant::now() + WAIT;
        loop {
            if let Out::SecretsAccess { access, .. } = self.next("the access", until) {
                return access;
            }
        }
    }

    /// Sends the "Try again" press and waits for the app's answer.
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

/// Starts a copy of the app on a new connection, as Hideout does when it starts it.
fn start_app(hub: &Hub, port: u16) -> ConnId {
    start_app_listing(hub, port, None)
}

/// [`start_app`], with `also_listed` counted by this copy as a port the app files list.
fn start_app_listing(hub: &Hub, port: u16, also_listed: Option<u16>) -> ConnId {
    let (from_hub, to_app) = io::pipe().unwrap();
    let (from_app, to_hub) = io::pipe().unwrap();
    let conn = hub.attach(Origin::Bridged(ID.into()), from_app, to_app);
    std::thread::spawn(move || {
        // The app's loop, which words a refused connection, runs on this thread and hands the
        // port on to the one that answers a press.
        crate::module_ui::ALSO_LISTED.set(also_listed);
        let plugin = Plugin::connect_over(from_hub, to_hub, "broadcast-status", "1.0.0")
            .expect("the app connects");
        crate::run(plugin, port, false, None);
    });
    conn
}

/// A hub with the app added and OBS open.
struct Fixture {
    hideout: Hideout,
    hub: Hub,
    /// Where the stand-in for OBS listens.
    port: u16,
    /// Everything the app asks for.
    all: Vec<String>,
}

/// `left_out`: how the permissions the app doesn't have from the start begin.
fn fixture(left_out: &[&str]) -> Fixture {
    fixture_listing(left_out, true)
}

/// [`fixture`]; `stand_in_listed`: whether the app files list the stand-in's port instead of
/// the one they ship with.
fn fixture_listing(left_out: &[&str], stand_in_listed: bool) -> Fixture {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    stand_in_obs(listener);

    // The app's manifest: with OBS on that port, or as shipped.
    let shipped = crate::module_ui::LISTED_PORT;
    let listed = if stand_in_listed { port } else { shipped };
    let manifest =
        include_str!("../module.toml").replace(&shipped.to_string(), &listed.to_string());
    let manifest = Module::parse(&manifest, &Context::default()).unwrap();
    let all: Vec<String> = [
        &format!("net.connect:127.0.0.1:{listed}"),
        "apps.watch:obs64.exe",
        "facts.write:broadcast.*",
        "secrets",
    ]
    .map(String::from)
    .to_vec();
    let granted = all
        .iter()
        .filter(|p| !left_out.iter().any(|l| p.starts_with(l)))
        .cloned()
        .collect();

    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    // The program check is on, and can't tell what a running copy is until a test says so.
    router.set_identity_lookup(Box::new(|_, _| None));
    router.add_module(ModuleEntry {
        id: ID.into(),
        name: "OBS".into(),
        holder: Holder::FirstParty,
        granted,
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
        local: None,
    }));
    hub.act(|r| r.publish("apps.running.obs64", json!(true)));
    let hideout = Hideout {
        hub: hub.clone(),
        events: rx,
        tag: 1,
    };
    Fixture {
        hideout,
        hub,
        port,
        all,
    }
}

/// Hideout's Allow of `all`, bound to the program the running copy is looked up as.
fn allow_running(hub: &Hub, all: Vec<String>) {
    const EXE: &str = r"C:\test\broadcast-status.exe";
    hub.act(|r| {
        r.set_identity_lookup(Box::new(|_, _| Some((EXE.to_string(), "a".repeat(64)))));
        r.bind_module_grants(ID, EXE, &"a".repeat(64));
        r.set_module_grants(ID, all)
    });
}

/// What must hold (#1558): after an Allow, "Try again" on the running copy reads the saved
/// password and connects; nothing is started again.
#[test]
fn an_allow_reaches_the_running_app_and_try_again_connects() {
    let Fixture {
        mut hideout,
        hub,
        port,
        all,
    } = fixture(&["secrets"]);
    // The user saved the password.
    hub.act(|r| r.set_secret(ID, "obs-password", Some("test-password".into()), 1));
    start_app(&hub, port);

    let page = hideout.shows("Can't read the password");
    assert!(page.contains("How to allow it"), "{page}");
    assert!(page.contains("press Try again"), "{page}");
    assert!(!page.contains("Quit Hideout"), "{page}");
    // Not allowed yet.
    let still = hideout.press().expect_err("refused").to_string();
    assert!(still.contains("Can't read the password. Allow"), "{still}");

    allow_running(&hub, all);
    assert_eq!(hideout.press(), Ok(json!({})));
    hideout.shows("Off air");
}

/// What must hold: where Hideout can't tell the running copy is the program the Allow is for, it
/// stays refused, "Try again" says how to start it again, and the next copy connects.
#[test]
fn an_allow_hideout_cant_give_the_running_app_waits_for_its_next_start() {
    let Fixture {
        mut hideout,
        hub,
        port,
        all,
    } = fixture(&["secrets"]);
    hub.act(|r| r.set_secret(ID, "obs-password", Some("test-password".into()), 1));
    let running = start_app(&hub, port);
    hideout.shows("Can't read the password");

    // The fixture's lookup answers nothing.
    hub.act(|r| r.set_module_grants(ID, all));
    let still = hideout.press().expect_err("refused").to_string();
    assert!(
        still.contains("choose Turn off, then choose Turn on"),
        "{still}"
    );
    hub.act(|r| r.secrets_status(ID, 100));
    assert_eq!(hideout.access(), SecretsAccess::NotYet);

    // Its connection ends, as when the app is turned off; the copy started next reads the
    // password and connects.
    hub.act(|_| vec![Out::Close(running)]);
    assert_eq!(hideout.access(), SecretsAccess::Allowed);
    start_app(&hub, port);
    hideout.shows("Off air");
}

/// What must hold (#1558): a refused connection comes back on "Try again" once it is allowed.
#[test]
fn a_refused_connection_comes_back_after_allow_and_try_again() {
    let Fixture {
        mut hideout,
        hub,
        port,
        all,
    } = fixture(&["net.connect:"]);
    hub.act(|r| r.set_secret(ID, "obs-password", Some("test-password".into()), 1));
    start_app_listing(&hub, port, Some(port));

    let page = hideout.goes_to("Can't connect to OBS", &NOT_THE_REASON);
    assert!(page.contains("Try again"), "{page}");
    let still = hideout.press().expect_err("refused").to_string();
    assert!(still.contains("Can't connect to OBS. Allow"), "{still}");

    allow_running(&hub, all);
    assert_eq!(hideout.press(), Ok(json!({})));
    hideout.shows("Off air");
}

/// What must hold: with the permission and no password saved, "Try again" after saving it is
/// what brings the next connection.
#[test]
fn try_again_connects_once_the_password_is_saved() {
    let Fixture {
        mut hideout,
        hub,
        port,
        ..
    } = fixture(&[]);
    start_app(&hub, port);

    // The panels are sent before the loop has gone idle; a press during a try counts too.
    let page = hideout.shows("Needs password");
    assert!(page.contains("Try again"), "{page}");

    hub.act(|r| r.set_secret(ID, "obs-password", Some("test-password".into()), 1));
    assert_eq!(hideout.press(), Ok(json!({})));
    hideout.shows("Off air");
}

/// The states a refused connection must never be taken for.
const NOT_THE_REASON: [&str; 2] = ["Can't reach OBS", "Needs password"];

/// What must hold (#1534): an app that isn't allowed to connect says so, with what to do. The
/// app files are as shipped and the stand-in's port is not the one they list, so that is "How
/// to fix it" (#1570).
#[test]
fn an_app_not_allowed_to_connect_says_how_to_fix_it() {
    let Fixture {
        hideout, hub, port, ..
    } = fixture_listing(&["net.connect:"], false);
    start_app(&hub, port);

    let page = hideout.goes_to("Can't connect to OBS", &NOT_THE_REASON);
    assert!(page.contains("How to fix it"), "{page}");
    assert!(page.contains("choose Turn off"), "{page}");
    assert!(!page.contains("Try again"), "{page}");
}

/// What must hold (#1534): when a connected app loses the permission, it goes straight to saying
/// how to allow it. The stand-in's port counts as the one the app files list (#1570).
#[test]
fn a_connection_that_is_no_longer_allowed_says_how_to_allow_it() {
    let Fixture {
        hideout,
        hub,
        port,
        all,
    } = fixture(&[]);
    hub.act(|r| r.set_secret(ID, "obs-password", Some("test-password".into()), 1));
    start_app_listing(&hub, port, Some(port));
    hideout.shows("Off air");

    let without = all
        .into_iter()
        .filter(|p| !p.starts_with("net.connect:"))
        .collect();
    hub.act(|r| r.set_module_grants(ID, without));

    let page = hideout.goes_to("Can't connect to OBS", &NOT_THE_REASON);
    assert!(page.contains("How to allow it"), "{page}");
    assert!(page.contains("start at step 6"), "{page}");
}
