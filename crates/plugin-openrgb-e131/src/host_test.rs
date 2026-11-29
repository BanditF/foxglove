//! The app against a stand-in for Hideout, in memory (#1534): it answers the app's calls as
//! Hideout would and sends it what Hideout sends. The app's own loop runs on a thread: no
//! program is started, no port is opened and no window is made.

use std::io::{self, BufRead, BufReader, PipeWriter, Write};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use foxglove_plugin::Plugin;
use foxglove_plugin_api::rpc::code::DENIED;
use serde_json::{json, Value};

const WAIT: Duration = Duration::from_secs(30);
/// The stream of the first listen.
const STREAM: u64 = 1;

/// What the stand-in does with the app's calls.
#[derive(Clone, Copy)]
struct Answers {
    /// How many listens it allows before it refuses them.
    listens: u64,
    /// Whether it takes panels, as Hideout does and Foxglove doesn't.
    panels: bool,
}

struct Host {
    /// Each line the app sent.
    heard: Receiver<Value>,
    to_app: Arc<Mutex<PipeWriter>>,
    app: JoinHandle<bool>,
}

impl Host {
    fn start(answers: Answers) -> Host {
        let (from_host, to_app) = io::pipe().unwrap();
        let (from_app, to_host) = io::pipe().unwrap();
        let to_app = Arc::new(Mutex::new(to_app));
        let (tx, heard) = mpsc::channel();
        let answer = to_app.clone();
        std::thread::spawn(move || {
            let mut listens = 0;
            for line in BufReader::new(from_app).lines() {
                let Ok(line) = line else { return };
                let message: Value = serde_json::from_str(&line).unwrap();
                if tx.send(message.clone()).is_err() {
                    return;
                }
                let (Some(method), Some(id)) = (message["method"].as_str(), message.get("id"))
                else {
                    continue;
                };
                let result = match method {
                    "initialize" => Ok(json!({"api": "1.3", "app": "1.0.0", "granted": []})),
                    "ui.register" if !answers.panels => Err(-32601),
                    "net.open" if listens >= answers.listens => Err(DENIED),
                    "net.open" => {
                        listens += 1;
                        Ok(json!({"stream": listens}))
                    }
                    "devices.list" => Ok(json!({"devices": [{"id": "kb", "name": "Test board",
                        "kind": "keyboard", "backend": "mock", "connected": true,
                        "caps": ["lighting"]}]})),
                    "lighting.lease" => Ok(json!({"lease": 7})),
                    _ => Ok(json!({})),
                };
                let reply = match result {
                    Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                    Err(code) => json!({"jsonrpc": "2.0", "id": id,
                        "error": {"code": code, "message": "refused"}}),
                };
                send(&answer, &reply);
            }
        });
        let app = std::thread::spawn(move || {
            let plugin = Plugin::connect_over(from_host, to_host, "openrgb-e131", "1.0.0")
                .expect("the app connects");
            crate::run(plugin, &crate::options(&[]))
        });
        Host { heard, to_app, app }
    }

    fn send(&self, message: Value) {
        send(&self.to_app, &message);
    }

    /// Waits for a line from the app that `wanted` accepts; returns it and those before it.
    fn until(&self, what: &str, wanted: impl Fn(&Value) -> bool) -> Vec<Value> {
        let until = Instant::now() + WAIT;
        let mut lines = Vec::new();
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let line = self
                .heard
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("never saw {what}: {lines:?}"));
            let found = wanted(&line);
            lines.push(line);
            if found {
                return lines;
            }
        }
    }

    /// Hideout goes away; what the app's loop returned.
    fn quit(self) -> bool {
        // Replaced, not dropped: the answering thread shares it.
        let Host { to_app, app, .. } = self;
        *to_app.lock().unwrap() = io::pipe().unwrap().1;
        app.join().unwrap()
    }
}

fn send(to_app: &Mutex<PipeWriter>, message: &Value) {
    // Fails only once the app is gone.
    let _ = writeln!(to_app.lock().unwrap(), "{message}");
}

fn says(line: &Value, words: &str) -> bool {
    line.to_string().contains(words)
}

/// A frame of one red LED on universe 1, as Hideout hands it on.
fn frame() -> Value {
    let bytes = crate::e131::build(*b"foxglove-test-00", 1, 1, 0, &[255, 0, 0]);
    json!({"jsonrpc": "2.0", "method": "net.data",
        "params": {"stream": STREAM, "data": base64(&bytes), "from": "127.0.0.1:9"}})
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (0..3).fold(0u32, |n, i| {
            n << 8 | u32::from(chunk.get(i).copied().unwrap_or(0))
        });
        for i in 0..4 {
            out.push(match i <= chunk.len() {
                true => char::from(ABC[(n >> (18 - 6 * i)) as usize & 63]),
                false => '=',
            });
        }
    }
    out
}

fn closed() -> Value {
    json!({"jsonrpc": "2.0", "method": "net.closed",
        "params": {"stream": STREAM, "reason": "no longer allowed"}})
}

fn press(id: u64) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "ui.event",
        "params": {"panel": "page", "node": "retry", "kind": "click", "value": null}})
}

/// What must hold (#1534): an app that isn't allowed to listen says so, never that the port is
/// busy; it stays running and answers the panels without asking again.
#[test]
fn an_app_not_allowed_to_listen_says_so_and_stays_running() {
    let host = Host::start(Answers {
        listens: 0,
        panels: true,
    });
    let before = host.until("the state", |l| says(l, "Can't listen for OpenRGB"));
    assert!(!before.iter().any(|l| says(l, "is busy")), "{before:?}");

    host.send(press(100));
    let after = host.until("the answer", |l| {
        l["id"] == 100 && l.get("result").is_some()
    });
    assert!(
        !after.iter().any(|l| l["method"] == "net.open"),
        "{after:?}"
    );
    assert!(!host.app.is_finished());
    assert!(host.quit());
}

/// What must hold (#1534): when the listen is closed because it is no longer allowed, the lights
/// go back first, then the app says how to allow it and stays running.
#[test]
fn a_listen_that_is_no_longer_allowed_gives_the_lights_back_and_says_so() {
    let host = Host::start(Answers {
        listens: 1,
        panels: true,
    });
    host.until("the first run", |l| says(l, "Waiting for OpenRGB"));
    host.send(frame());
    host.until("following", |l| says(l, "Following"));
    host.send(closed());

    let lines = host.until("the state", |l| says(l, "Can't listen for OpenRGB"));
    let at = |method: &str| lines.iter().position(|l| l["method"] == method);
    let (release, open) = (at("lighting.release"), at("net.open"));
    assert!(release.is_some() && release < open, "{lines:?}");
    assert!(!lines.iter().any(|l| says(l, "is busy")), "{lines:?}");

    host.send(press(100));
    host.until("the answer", |l| {
        l["id"] == 100 && l.get("result").is_some()
    });
    assert!(!host.app.is_finished());
    assert!(host.quit());
}

/// A listen that ends for another reason ends the app, as before.
#[test]
fn a_listen_that_ends_while_still_allowed_ends_the_app() {
    let host = Host::start(Answers {
        listens: 2,
        panels: true,
    });
    host.until("the first run", |l| says(l, "Waiting for OpenRGB"));
    host.send(closed());
    host.until("one more listen", |l| l["method"] == "net.open");
    assert!(host.app.join().unwrap());
}

/// Foxglove has no panels: a refused listen stops the app, as before.
#[test]
fn without_panels_a_refused_listen_stops_the_app() {
    let host = Host::start(Answers {
        listens: 0,
        panels: false,
    });
    assert!(!host.app.join().unwrap());
}
