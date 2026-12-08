//! The network broker through a real hub, window-free, against loopback servers (contract
//! §8.10): grants enforced with their error ids, the SDK's own client code (the first-party
//! plugins' path: `connect_tcp`, `listen_tcp` with a WebSocket handshake, `listen_udp`), every
//! stream closed when its connection ends or loses the permission for it (v1.27), and the caps.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket};
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use foxglove_plugin::{NetEvent, Plugin};
use hideout_contract::capability::Holder;
use hideout_router::server::{Hub, Services, Sink};
use hideout_router::{ConnId, ModuleEntry, Origin, Out, Router, ServiceCall, Settings};
use hideout_services::net::{Broker, Caps};
use hideout_services::HostServices;
use serde_json::{json, Value};

const WAIT: Duration = Duration::from_secs(10);

fn entry(id: &str, granted: &[String]) -> ModuleEntry {
    ModuleEntry {
        id: id.into(),
        name: id.into(),
        holder: Holder::FirstParty,
        granted: granted.to_vec(),
        catalog_provide: Some(vec![]),
        channel_risk: BTreeMap::new(),
        activate_on_call: false,
        panels: None,
        settings_dir: String::new(),
        data_dir: String::new(),
        registered_version: None,
    }
}

/// A hub serving the broker, with these modules and their grants.
fn hub(modules: &[(&str, Vec<String>)], caps: Caps) -> (Hub, Broker, Receiver<Out>) {
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    for (id, granted) in modules {
        router.add_module(entry(id, granted));
    }
    let (events, rx) = mpsc::channel();
    let hub = Hub::new(router, events);
    let broker = Broker::new(caps);
    hub.set_services(Arc::new(HostServices {
        net: Some(broker.clone()),
        mic: None,
        local: None,
    }));
    (hub, broker, rx)
}

/// A loopback port for the broker to listen on (TCP and UDP both).
///
/// Not an OS-assigned ephemeral port: the broker binds with exclusive use, and on Windows that
/// bind fails with WSAEACCES (os error 10013) when anything else touches the port in the gap
/// between "let go" and the broker's bind: another gate's outbound connection, which draws from
/// the same dynamic range (49152 and up), or a range Windows reserves (Hyper-V, WinNAT). So the
/// port comes from below the dynamic range, from a spread no two gates share by chance
/// (process id and a counter), and is probed on both protocols; a port that is excluded or in
/// use is skipped and the next one tried. Each port is handed out once per process.
fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Mutex;
    const LOW: u32 = 20_000;
    const SPAN: u32 = 25_000; // 20000..45000, under every dynamic range in use
    static NEXT: AtomicU32 = AtomicU32::new(0);
    static GIVEN: Mutex<Vec<u16>> = Mutex::new(Vec::new());
    let start = {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        std::process::id().wrapping_mul(2_654_435_761) ^ t
    };
    for _ in 0..SPAN {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let port = (LOW + start.wrapping_add(n.wrapping_mul(7919)) % SPAN) as u16;
        let mut given = GIVEN.lock().unwrap();
        if given.contains(&port) {
            continue;
        }
        let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, port));
        let udp = UdpSocket::bind((Ipv4Addr::LOCALHOST, port));
        if tcp.is_ok() && udp.is_ok() {
            given.push(port);
            return port;
        }
    }
    panic!("no free loopback port in {LOW}..{}", LOW + SPAN);
}

/// An echo server; `ended` gets one message per connection that reached its end of stream.
fn echo_server() -> (u16, Receiver<()>) {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = l.local_addr().unwrap().port();
    let (tx, ended) = mpsc::channel();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if s.write_all(&buf[..n]).is_err() {
                                break;
                            }
                        }
                    }
                }
                let _ = tx.send(());
            });
        }
    });
    (port, ended)
}

/// A raw JSON-RPC client on the hub (a bridged module), reading on a thread of its own.
struct Raw {
    w: Option<std::io::PipeWriter>,
    rx: Receiver<Value>,
    events: Vec<Value>,
    /// While true the reader stops taking lines (the client "isn't reading").
    paused: Arc<(Mutex<bool>, Condvar)>,
}

impl Raw {
    fn attach(hub: &Hub, id: &str) -> Raw {
        let (from_hub, to_party) = std::io::pipe().unwrap();
        let (from_party, to_hub) = std::io::pipe().unwrap();
        hub.attach(Origin::Bridged(id.into()), from_party, to_party);
        let (tx, rx) = mpsc::channel();
        let paused = Arc::new((Mutex::new(false), Condvar::new()));
        let p = paused.clone();
        std::thread::spawn(move || {
            let mut r = BufReader::new(from_hub);
            loop {
                {
                    let (lock, cv) = &*p;
                    let mut held = lock.lock().unwrap();
                    while *held {
                        held = cv.wait(held).unwrap();
                    }
                }
                let mut line = String::new();
                match r.read_line(&mut line) {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {
                        if tx.send(serde_json::from_str(&line).unwrap()).is_err() {
                            return;
                        }
                    }
                }
            }
        });
        let mut raw = Raw {
            w: Some(to_hub),
            rx,
            events: Vec::new(),
            paused,
        };
        let init = raw.call(
            0,
            "initialize",
            json!({"api": "1.3", "client": {"name": id, "version": "1"}}),
        );
        assert!(init.get("result").is_some(), "{init}");
        raw
    }

    fn send(&mut self, v: Value) {
        writeln!(self.w.as_mut().unwrap(), "{v}").unwrap();
    }

    /// Calls and returns the response; notifications on the way are kept.
    fn call(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let v = self.rx.recv_timeout(WAIT).expect("an answer");
            if v.get("method").is_some() {
                self.events.push(v);
            } else if v["id"] == json!(id) {
                return v;
            }
        }
    }

    /// The next notification named `method`.
    fn event(&mut self, method: &str) -> Value {
        if let Some(i) = self.events.iter().position(|e| e["method"] == method) {
            return self.events.remove(i);
        }
        loop {
            let v = self
                .rx
                .recv_timeout(WAIT)
                .unwrap_or_else(|_| panic!("no {method}"));
            if v["method"] == method {
                return v;
            }
            self.events.push(v);
        }
    }

    fn pause(&self, on: bool) {
        let (lock, cv) = &*self.paused;
        *lock.lock().unwrap() = on;
        cv.notify_all();
    }

    /// Ends the connection (the module stopped, or crashed).
    fn hang_up(&mut self) {
        self.w = None;
    }
}

fn data_id(v: &Value) -> (i64, &str) {
    (
        v["error"]["code"].as_i64().unwrap_or_default(),
        v["error"]["data"]["id"].as_str().unwrap_or_default(),
    )
}

fn open(raw: &mut Raw, id: u64, kind: &str, host: &str, port: u16) -> Value {
    raw.call(
        id,
        "net.open",
        json!({"kind": kind, "host": host, "port": port}),
    )
}

#[test]
fn grants_are_enforced_and_refusals_carry_their_ids() {
    let (port, _) = echo_server();
    let (hub, broker, _rx) = hub(
        &[
            (
                "example.status",
                vec![format!("net.connect:127.0.0.1:{port}")],
            ),
            ("example.any", vec!["net".into()]),
            ("example.none", vec![]),
        ],
        Caps::default(),
    );
    let mut status = Raw::attach(&hub, "example.status");
    let ok = open(&mut status, 1, "tcp", "127.0.0.1", port);
    assert_eq!(ok["result"], json!({"stream": 1}), "{ok}");
    // Another port, another spelling of the host, a listen: not granted.
    let other = if port == u16::MAX { port - 1 } else { port + 1 };
    for (i, (kind, host, p)) in [
        ("tcp", "127.0.0.1", other),
        ("tcp", "localhost", port),
        ("tcp-listen", "127.0.0.1", port),
    ]
    .into_iter()
    .enumerate()
    {
        let r = open(&mut status, 10 + i as u64, kind, host, p);
        assert_eq!(data_id(&r), (5, "net.denied"), "{kind} {host}:{p}: {r}");
        assert!(
            r["error"]["data"]["reason"]
                .as_str()
                .unwrap()
                .contains("needs permission"),
            "{r}"
        );
    }
    assert_eq!(
        data_id(&open(&mut status, 20, "udp", "0.0.0.0", 5568)),
        (-32602, "net.argument")
    );
    assert_eq!(
        data_id(&open(&mut status, 21, "tcp", "127.0.0.1", 0)),
        (-32602, "net.argument")
    );
    let bad = status.call(
        22,
        "net.open",
        json!({"kind": "icmp", "host": "127.0.0.1", "port": 1}),
    );
    assert_eq!(data_id(&bad), (-32602, "net.argument"), "{bad}");
    // Nothing is open but the one granted stream.
    assert_eq!(broker.open_streams(), 1);

    // `net` covers any of them; no grant covers none.
    let mut any = Raw::attach(&hub, "example.any");
    assert_eq!(
        open(&mut any, 1, "tcp", "127.0.0.1", port)["result"],
        json!({"stream": 1})
    );
    let mut none = Raw::attach(&hub, "example.none");
    assert_eq!(
        data_id(&open(&mut none, 1, "tcp", "127.0.0.1", port)),
        (5, "net.denied")
    );

    // A refused connect is the network's no: error 6 net.io.
    let closed = free_port();
    let mut any2 = Raw::attach(&hub, "example.any");
    assert_eq!(
        data_id(&open(&mut any2, 1, "tcp", "127.0.0.1", closed)),
        (6, "net.io")
    );

    // Streams are per connection: example.any's stream 1 is not example.status's.
    let s = status.call(30, "net.send", json!({"stream": 2, "data": "aGk="}));
    assert_eq!(data_id(&s), (-32602, "net.stream"));
}

#[test]
fn bytes_flow_both_ways_and_the_far_end_closing_is_said_once() {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = l.local_addr().unwrap().port();
    let (hub, broker, _rx) = hub(
        &[(
            "example.status",
            vec![format!("net.connect:127.0.0.1:{port}")],
        )],
        Caps::default(),
    );
    let mut m = Raw::attach(&hub, "example.status");
    let r = open(&mut m, 1, "tcp", "127.0.0.1", port);
    assert_eq!(r["result"]["stream"], 1, "{r}");
    let (mut far, _) = l.accept().unwrap();
    // Module to far end.
    let sent = m.call(2, "net.send", json!({"stream": 1, "data": "aGVsbG8="}));
    assert_eq!(sent["result"], json!({}));
    let mut got = [0u8; 5];
    far.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"hello");
    // Far end to module, then it closes.
    far.write_all(b"ping").unwrap();
    let d = m.event("net.data");
    assert_eq!(d["params"], json!({"stream": 1, "data": "cGluZw=="}));
    drop(far);
    let c = m.event("net.closed");
    assert_eq!(c["params"]["stream"], 1);
    assert_eq!(c["params"]["reason"], "closed by the other side");
    assert_eq!(broker.open_streams(), 0);
    // A send to the ended stream is refused; closing it again is fine.
    let s = m.call(3, "net.send", json!({"stream": 1, "data": "aGk="}));
    assert_eq!(data_id(&s), (-32602, "net.stream"));
    assert_eq!(
        m.call(4, "net.close", json!({"stream": 1}))["result"],
        json!({})
    );
    assert!(
        m.events.iter().all(|e| e["method"] != "net.closed"),
        "net.closed once"
    );
}

#[test]
fn every_stream_closes_when_the_module_stops() {
    let (port, ended) = echo_server();
    let listen = free_port();
    let udp = free_port();
    let (hub, broker, _rx) = hub(
        &[(
            "example.status",
            vec![
                format!("net.connect:127.0.0.1:{port}"),
                format!("net.listen:tcp:127.0.0.1:{listen}"),
                format!("net.listen:udp:127.0.0.1:{udp}"),
            ],
        )],
        Caps::default(),
    );
    let mut m = Raw::attach(&hub, "example.status");
    for (i, (kind, p)) in [
        ("tcp", port),
        ("tcp", port),
        ("tcp-listen", listen),
        ("udp", udp),
    ]
    .into_iter()
    .enumerate()
    {
        let r = open(&mut m, i as u64 + 1, kind, "127.0.0.1", p);
        assert!(r.get("result").is_some(), "{kind}: {r}");
    }
    // One accepted connection too.
    let _client = TcpStream::connect((Ipv4Addr::LOCALHOST, listen)).unwrap();
    m.event("net.accepted");
    assert_eq!(broker.open_streams(), 5);

    // The module goes (exit, crash or stop all end its connection).
    m.hang_up();
    for _ in 0..2 {
        ended
            .recv_timeout(WAIT)
            .expect("the echo server saw its connection end");
    }
    assert_eq!(broker.open_streams(), 0);
}

#[test]
fn the_caps_hold() {
    let (port, _) = echo_server();
    let listen = free_port();
    let caps = Caps {
        per_connection: 2,
        per_hub: 3,
        ..Caps::default()
    };
    let grant = vec![
        format!("net.connect:127.0.0.1:{port}"),
        format!("net.listen:tcp:127.0.0.1:{listen}"),
    ];
    let (hub, broker, _rx) = hub(&[("example.a", grant.clone()), ("example.b", grant)], caps);
    let mut a = Raw::attach(&hub, "example.a");
    let mut b = Raw::attach(&hub, "example.b");
    assert!(open(&mut a, 1, "tcp", "127.0.0.1", port)
        .get("result")
        .is_some());
    assert!(open(&mut a, 2, "tcp", "127.0.0.1", port)
        .get("result")
        .is_some());
    assert_eq!(
        data_id(&open(&mut a, 3, "tcp", "127.0.0.1", port)),
        (8, "net.limit")
    );
    assert!(open(&mut b, 1, "tcp", "127.0.0.1", port)
        .get("result")
        .is_some());
    // The hub is full: 3.
    assert_eq!(
        data_id(&open(&mut b, 2, "tcp", "127.0.0.1", port)),
        (8, "net.limit")
    );
    assert_eq!(broker.open_streams(), 3);
    // One closed frees one; ids are never reused on a connection.
    assert_eq!(
        a.call(4, "net.close", json!({"stream": 1}))["result"],
        json!({})
    );
    assert_eq!(
        open(&mut b, 3, "tcp-listen", "127.0.0.1", listen)["result"],
        json!({"stream": 2})
    );
    // b holds 2 (its cap): a connection its listener accepts is closed at once, unannounced.
    let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, listen)).unwrap();
    c.set_read_timeout(Some(WAIT)).unwrap();
    let mut buf = [0u8; 1];
    assert!(
        matches!(c.read(&mut buf), Ok(0) | Err(_)),
        "closed by the hub"
    );
    assert!(b.events.iter().all(|e| e["method"] != "net.accepted"));
    assert_eq!(broker.open_streams(), 3);
}

#[test]
fn a_module_that_isnt_reading_loses_the_stream_not_the_hub() {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = l.local_addr().unwrap().port();
    let caps = Caps {
        backlog_bytes: 64 * 1024,
        ..Caps::default()
    };
    let (hub, broker, _rx) = hub(
        &[(
            "example.slow",
            vec![format!("net.connect:127.0.0.1:{port}")],
        )],
        caps,
    );
    let mut m = Raw::attach(&hub, "example.slow");
    assert_eq!(
        open(&mut m, 1, "tcp", "127.0.0.1", port)["result"]["stream"],
        1
    );
    let (mut far, _) = l.accept().unwrap();
    m.pause(true);
    // 4 MiB toward a module that reads nothing: the hub stops queueing past the cap and ends
    // the stream; the far end's writes fail once the hub closed it.
    let writer = std::thread::spawn(move || {
        let chunk = vec![7u8; 64 * 1024];
        for _ in 0..64 {
            if far.write_all(&chunk).is_err() {
                return;
            }
        }
    });
    writer.join().unwrap();
    m.pause(false);
    let c = m.event("net.closed");
    assert_eq!(c["params"]["reason"], "the module isn't reading");
    assert_eq!(broker.open_streams(), 0);
}

#[test]
fn the_plugins_own_client_code_works_through_the_hub() {
    let (port, _) = echo_server();
    let listen = free_port();
    let udp = free_port();
    let (hub, _broker, _rx) = hub(
        &[(
            "example.status",
            vec![
                format!("net.connect:127.0.0.1:{port}"),
                format!("net.listen:tcp:127.0.0.1:{listen}"),
                format!("net.listen:udp:127.0.0.1:{udp}"),
            ],
        )],
        Caps::default(),
    );
    let (hub_reads, plugin_writes) = std::io::pipe().unwrap();
    let (plugin_reads, hub_writes) = std::io::pipe().unwrap();
    hub.attach(
        Origin::Bridged("example.status".into()),
        hub_reads,
        hub_writes,
    );
    let plugin = Plugin::connect_over(plugin_reads, plugin_writes, "example.status", "1").unwrap();

    // connect_tcp, as a status module reaches its app.
    let mut s = plugin.connect_tcp("127.0.0.1", port).unwrap();
    s.write_all(b"hello through the hub").unwrap();
    let mut got = vec![0u8; 21];
    s.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"hello through the hub");

    // listen_tcp with a WebSocket handshake answered by the SDK's ws code.
    let listener = plugin.listen_tcp(listen).unwrap();
    let client = std::thread::spawn(move || {
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, listen)).unwrap();
        c.set_read_timeout(Some(WAIT)).unwrap();
        let key = "dGhlIHNhbXBsZSBub25jZQ==";
        write!(c, "GET /feed HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n").unwrap();
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            assert_eq!(c.read(&mut b).unwrap(), 1);
            head.push(b[0]);
        }
        let mut frame = [0u8; 4];
        c.read_exact(&mut frame).unwrap();
        (String::from_utf8(head).unwrap(), frame)
    });
    let (mut ws, _from) = listener.accept().unwrap();
    let h = foxglove_plugin::ws::read_handshake(&mut ws).unwrap();
    assert_eq!(h.path, "/feed");
    foxglove_plugin::ws::accept(&mut ws, &h, None).unwrap();
    foxglove_plugin::ws::write_text(&mut ws, "hi").unwrap();
    let (head, frame) = client.join().unwrap();
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");
    assert!(head.contains(&format!(
        "Sec-WebSocket-Accept: {}",
        foxglove_plugin::ws::accept_key("dGhlIHNhbXBsZSBub25jZQ==")
    )));
    assert_eq!(frame, [0x81, 2, b'h', b'i']);

    // listen_udp, as a lighting module receives its datagrams.
    let rx = plugin.listen_udp(udp).unwrap();
    let sender = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    sender
        .send_to(b"frame", (Ipv4Addr::LOCALHOST, udp))
        .unwrap();
    match rx.recv_timeout(WAIT).unwrap() {
        NetEvent::Data(bytes, from) => {
            assert_eq!(bytes, b"frame");
            assert_eq!(from, Some(sender.local_addr().unwrap().to_string()));
        }
        other => panic!("{other:?}"),
    }
}

/// `transcripts/net/stream-refused.json` (§16): the broker's answers, replayed.
#[test]
fn the_stream_refused_vector_passes() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/hideout-vectors/transcripts/net/stream-refused.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let udp = free_port();
    let (hub, _broker, _rx) = hub(
        &[(
            "foxglove.example-art",
            vec![format!("net.listen:udp:127.0.0.1:{udp}")],
        )],
        Caps::default(),
    );
    let mut m = Raw::attach(&hub, "foxglove.example-art");
    let mut pending: Option<Value> = None;
    let mut checked = 0;
    for step in doc["steps"].as_array().unwrap() {
        if step.get("event").is_some() {
            let r = open(&mut m, 100, "udp", "127.0.0.1", udp);
            assert_eq!(r["result"], json!({"stream": 1}), "{r}");
            continue;
        }
        let msg = &step["msg"];
        if step["to"] == "hub" {
            pending = Some(msg.clone());
            continue;
        }
        let call = pending.take().unwrap();
        let got = m.call(
            call["id"].as_u64().unwrap(),
            call["method"].as_str().unwrap(),
            call["params"].clone(),
        );
        match msg.get("error") {
            Some(want) => {
                assert_eq!(got["error"]["code"], want["code"], "{got}");
                assert_eq!(got["error"]["data"]["id"], want["data"]["id"], "{got}");
            }
            None => assert_eq!(got["result"], msg["result"], "{got}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 5);
}

/// A hub with its own router settings (a short call timeout) and broker (a test resolver).
fn hub_with(modules: &[(&str, Vec<String>)], settings: Settings, broker: Broker) -> Hub {
    let mut router = Router::new(settings, Box::new(|_, asked| asked.to_vec()));
    for (id, granted) in modules {
        router.add_module(entry(id, granted));
    }
    let (events, rx) = mpsc::channel();
    std::mem::forget(rx);
    let hub = Hub::new(router, events);
    hub.set_services(Arc::new(HostServices {
        net: Some(broker),
        mic: None,
        local: None,
    }));
    hub
}

/// A resolver that answers `addr` for every name once `release` lets it (or at once if
/// `release` is `None`).
fn resolver(
    addr: std::net::SocketAddr,
    release: Option<Receiver<()>>,
) -> hideout_services::net::Resolver {
    let release = Mutex::new(release);
    Arc::new(move |_, _| {
        if let Some(r) = release.lock().unwrap().take() {
            let _ = r.recv();
        }
        Ok(vec![addr])
    })
}

#[test]
fn a_slow_name_lookup_ends_within_the_open_deadline() {
    let (_hold, release) = mpsc::channel::<()>();
    let caps = Caps {
        open_deadline: Duration::from_millis(300),
        ..Caps::default()
    };
    let broker =
        Broker::with_resolver(caps, resolver("1.2.3.4:80".parse().unwrap(), Some(release)));
    let hub = hub_with(
        &[(
            "example.status",
            vec!["net.connect:slow.example.com:80".into()],
        )],
        Settings::default(),
        broker.clone(),
    );
    let mut m = Raw::attach(&hub, "example.status");
    let started = std::time::Instant::now();
    let r = open(&mut m, 1, "tcp", "slow.example.com", 80);
    assert_eq!(data_id(&r), (6, "net.io"), "{r}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "answered before the call timeout"
    );
    assert_eq!(broker.open_streams(), 0);
}

#[test]
fn an_open_whose_caller_stopped_waiting_is_closed_and_never_announced() {
    let (port, ended) = echo_server();
    let (release_tx, release) = mpsc::channel::<()>();
    // The lookup waits until the call has timed out; then the connect succeeds.
    let broker = Broker::with_resolver(
        Caps::default(),
        resolver(
            std::net::SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            Some(release),
        ),
    );
    let settings = Settings {
        call_timeout: Duration::from_millis(200),
        ..Settings::default()
    };
    let hub = hub_with(
        &[(
            "example.status",
            vec![format!("net.connect:127.0.0.1:{port}")],
        )],
        settings,
        broker.clone(),
    );
    let mut m = Raw::attach(&hub, "example.status");
    let r = open(&mut m, 1, "tcp", "127.0.0.1", port);
    assert_eq!(r["error"]["code"], 4, "the caller's timeout: {r}");
    release_tx.send(()).unwrap();
    // The late connect reaches the echo server, and the hub closes it at once.
    ended
        .recv_timeout(WAIT)
        .expect("the orphaned stream was closed");
    assert_eq!(broker.open_streams(), 0);
    // Nothing for the unknown stream reached the module, and its next stream is 2.
    let r = open(&mut m, 2, "tcp", "127.0.0.1", port);
    assert_eq!(r["result"], json!({"stream": 2}), "{r}");
    assert!(m
        .events
        .iter()
        .all(|e| e["method"] != "net.data" && e["method"] != "net.closed"));
}

#[test]
fn a_granted_name_rebound_to_this_pc_is_refused() {
    let (port, _) = echo_server();
    let broker = Broker::with_resolver(
        Caps::default(),
        resolver(
            std::net::SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            None,
        ),
    );
    let hub = hub_with(
        &[(
            "example.status",
            vec![
                format!("net.connect:api.example.com:{port}"),
                format!("net.connect:127.0.0.1:{port}"),
            ],
        )],
        Settings::default(),
        broker.clone(),
    );
    let mut m = Raw::attach(&hub, "example.status");
    let r = open(&mut m, 1, "tcp", "api.example.com", port);
    assert_eq!(data_id(&r), (5, "net.denied"), "{r}");
    // The address the grant names itself still works (ids are never reused: this is 2).
    let r = open(&mut m, 2, "tcp", "127.0.0.1", port);
    assert_eq!(r["result"], json!({"stream": 2}), "{r}");
}

/// A listener the broker opened can't be shared: a second bind with `SO_REUSEADDR` fails.
#[cfg(windows)]
#[test]
fn a_listen_is_exclusive() {
    use windows_sys::Win32::Networking::WinSock::*;
    let listen = free_port();
    let (hub, _broker, _rx) = hub(
        &[(
            "example.status",
            vec![format!("net.listen:tcp:127.0.0.1:{listen}")],
        )],
        Caps::default(),
    );
    let mut m = Raw::attach(&hub, "example.status");
    assert!(open(&mut m, 1, "tcp-listen", "127.0.0.1", listen)
        .get("result")
        .is_some());
    // SAFETY: a test socket, closed below.
    unsafe {
        let s = socket(AF_INET as i32, SOCK_STREAM, IPPROTO_TCP);
        assert_ne!(s, INVALID_SOCKET);
        let on: i32 = 1;
        setsockopt(
            s,
            SOL_SOCKET,
            SO_REUSEADDR,
            &on as *const i32 as *const u8,
            4,
        );
        let mut addr: SOCKADDR_IN = std::mem::zeroed();
        addr.sin_family = AF_INET;
        addr.sin_port = listen.to_be();
        addr.sin_addr.S_un.S_addr = u32::from(Ipv4Addr::LOCALHOST).to_be();
        let r = bind(
            s,
            &addr as *const SOCKADDR_IN as *const SOCKADDR,
            std::mem::size_of::<SOCKADDR_IN>() as i32,
        );
        closesocket(s);
        assert_ne!(r, 0, "a second bind took the module's port");
    }
}

/// Takes permissions away from a running module, as turning them off does. The broker has
/// ended what they covered when it returns.
fn turn_off(hub: &Hub, id: &str, items: &[&str]) {
    let items: Vec<String> = items.iter().map(|s| s.to_string()).collect();
    hub.act(|r| r.drop_module_grants(id, Some(&items)));
}

/// Every `net.closed` that reached `m` so far, as (stream, reason), by stream. A call goes
/// round first: what the hub queued before it arrives before its answer.
fn closed_so_far(m: &mut Raw) -> Vec<(u64, String)> {
    let r = m.call(900, "net.close", json!({"stream": 900}));
    assert_eq!(r["result"], json!({}), "{r}");
    let (closed, rest): (Vec<Value>, Vec<Value>) = std::mem::take(&mut m.events)
        .into_iter()
        .partition(|e| e["method"] == "net.closed");
    m.events = rest;
    let mut closed: Vec<(u64, String)> = closed
        .iter()
        .map(|e| {
            (
                e["params"]["stream"].as_u64().unwrap(),
                e["params"]["reason"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    closed.sort();
    closed
}

/// The `net.closed` reason of a lost permission (§8.10, v1.27), for a module named by its id.
fn no_longer(id: &str, does: &str, ended: &str) -> String {
    format!(
        "{id} is no longer allowed to {does}, so Hideout {ended}. Allow it in Hideout's permissions for {id}."
    )
}

/// Waits for the hub to shut the connection `c` is the far side of.
fn assert_shut(c: &mut TcpStream) {
    c.set_read_timeout(Some(WAIT)).unwrap();
    let mut buf = [0u8; 1];
    match c.read(&mut buf) {
        Ok(0) => {}
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
        other => panic!("not shut: {other:?}"),
    }
}

/// Waits until a port is free again: the stream's own thread lets it go.
fn assert_released(free: impl Fn() -> bool) {
    let until = std::time::Instant::now() + WAIT;
    while !free() {
        assert!(std::time::Instant::now() < until, "the port is still held");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn only_what_a_lost_permission_covered_closes_each_stream_told_once() {
    const ID: &str = "example.status";
    let (a, a_ended) = echo_server();
    let (b, _b_ended) = echo_server();
    let listen = free_port();
    let udp = free_port();
    let to_a = format!("net.connect:127.0.0.1:{a}");
    let to_b = format!("net.connect:127.0.0.1:{b}");
    let on_tcp = format!("net.listen:tcp:127.0.0.1:{listen}");
    let on_udp = format!("net.listen:udp:127.0.0.1:{udp}");
    let granted = vec![to_a.clone(), to_b.clone(), on_tcp.clone(), on_udp.clone()];
    let (hub, broker, _rx) = hub(&[(ID, granted)], Caps::default());
    let mut m = Raw::attach(&hub, ID);
    for (i, (kind, p)) in [("tcp", a), ("tcp", b), ("tcp-listen", listen), ("udp", udp)]
        .into_iter()
        .enumerate()
    {
        let r = open(&mut m, i as u64 + 1, kind, "127.0.0.1", p);
        assert_eq!(r["result"], json!({"stream": i + 1}), "{kind}: {r}");
    }
    let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, listen)).unwrap();
    assert_eq!(m.event("net.accepted")["params"]["stream"], 5);

    // One connection's permission: that connection ends, the others stay.
    turn_off(&hub, ID, &[&to_a]);
    let does = format!("connect to 127.0.0.1 on port {a}");
    assert_eq!(
        closed_so_far(&mut m),
        [(1, no_longer(ID, &does, "closed this connection"))]
    );
    a_ended.recv_timeout(WAIT).expect("the connection was shut");
    assert_eq!(broker.open_streams(), 4);
    let sent = m.call(10, "net.send", json!({"stream": 2, "data": "aGk="}));
    assert_eq!(sent["result"], json!({}), "{sent}");
    assert_eq!(m.event("net.data")["params"]["stream"], 2);
    // A new open is refused.
    assert_eq!(
        data_id(&open(&mut m, 11, "tcp", "127.0.0.1", a)),
        (5, "net.denied")
    );

    // A listener ends with the connections it accepted.
    turn_off(&hub, ID, &[&on_tcp]);
    let does = format!("accept connections from this PC on port {listen}");
    assert_eq!(
        closed_so_far(&mut m),
        [
            (3, no_longer(ID, &does, "stopped listening")),
            (5, no_longer(ID, &does, "closed this connection")),
        ]
    );
    assert_shut(&mut client);
    assert_released(|| TcpListener::bind((Ipv4Addr::LOCALHOST, listen)).is_ok());
    assert_eq!(broker.open_streams(), 2);

    turn_off(&hub, ID, &[&on_udp]);
    let does = format!("receive network messages from this PC on port {udp}");
    assert_eq!(
        closed_so_far(&mut m),
        [(4, no_longer(ID, &does, "stopped listening"))]
    );
    assert_released(|| UdpSocket::bind((Ipv4Addr::LOCALHOST, udp)).is_ok());

    // Nothing follows the module's own close.
    assert_eq!(
        m.call(12, "net.close", json!({"stream": 2}))["result"],
        json!({})
    );
    turn_off(&hub, ID, &[&to_b]);
    assert_eq!(closed_so_far(&mut m), []);
    assert_eq!(broker.open_streams(), 0);
}

#[test]
fn a_stream_still_covered_stays_and_a_wider_permission_says_nothing() {
    const ID: &str = "example.status";
    let (port, _ended) = echo_server();
    let to = format!("net.connect:127.0.0.1:{port}");
    let (hub, broker, _rx) = hub(&[(ID, vec!["net".into(), to.clone()])], Caps::default());
    let mut m = Raw::attach(&hub, ID);
    assert_eq!(
        open(&mut m, 1, "tcp", "127.0.0.1", port)["result"],
        json!({"stream": 1})
    );
    // `net` still covers it.
    turn_off(&hub, ID, &[&to]);
    assert_eq!(closed_so_far(&mut m), []);
    // More permission: nothing to say.
    hub.act(|r| r.set_module_grants(ID, vec!["net".into(), to.clone()]));
    assert_eq!(closed_so_far(&mut m), []);
    assert_eq!(broker.open_streams(), 1);
    // Nothing covers it now.
    turn_off(&hub, ID, &["net", &to]);
    let closed = closed_so_far(&mut m);
    assert_eq!(closed.len(), 1, "{closed:?}");
    assert_eq!(broker.open_streams(), 0);
}

#[test]
fn an_accepted_connection_outliving_its_listener_still_ends() {
    const ID: &str = "example.status";
    let listen = free_port();
    let on = format!("net.listen:tcp:127.0.0.1:{listen}");
    let (hub, broker, _rx) = hub(&[(ID, vec![on.clone()])], Caps::default());
    let mut m = Raw::attach(&hub, ID);
    assert_eq!(
        open(&mut m, 1, "tcp-listen", "127.0.0.1", listen)["result"],
        json!({"stream": 1})
    );
    let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, listen)).unwrap();
    assert_eq!(m.event("net.accepted")["params"]["stream"], 2);
    // The module closes the listener: the connection it took stays.
    assert_eq!(
        m.call(2, "net.close", json!({"stream": 1}))["result"],
        json!({})
    );
    assert_eq!(broker.open_streams(), 1);
    turn_off(&hub, ID, &[&on]);
    let does = format!("accept connections from this PC on port {listen}");
    assert_eq!(
        closed_so_far(&mut m),
        [(2, no_longer(ID, &does, "closed this connection"))]
    );
    assert_shut(&mut client);
    assert_eq!(broker.open_streams(), 0);
}

#[test]
fn an_open_still_connecting_is_refused_like_a_new_one() {
    const ID: &str = "example.status";
    let (port, ended) = echo_server();
    let to = format!("net.connect:127.0.0.1:{port}");
    let (looking_tx, looking) = mpsc::channel::<()>();
    let (release_tx, release) = mpsc::channel::<()>();
    let held = Mutex::new((looking_tx, release));
    // The lookup says it has started, then waits.
    let broker = Broker::with_resolver(
        Caps::default(),
        Arc::new(move |_, _| {
            let held = held.lock().unwrap();
            held.0.send(()).unwrap();
            held.1.recv_timeout(WAIT).unwrap();
            Ok(vec![std::net::SocketAddr::from((
                Ipv4Addr::LOCALHOST,
                port,
            ))])
        }),
    );
    let hub = hub_with(
        &[(ID, vec![to.clone()])],
        Settings::default(),
        broker.clone(),
    );
    let mut m = Raw::attach(&hub, ID);
    m.send(json!({"jsonrpc": "2.0", "id": 1, "method": "net.open",
        "params": {"kind": "tcp", "host": "127.0.0.1", "port": port}}));
    looking.recv_timeout(WAIT).expect("the open is under way");
    turn_off(&hub, ID, &[&to]);
    // Answered now, while the connect is still held.
    let refused = m.rx.recv_timeout(WAIT).expect("an answer");
    assert_eq!(refused["id"], 1, "{refused}");
    assert_eq!(data_id(&refused), (5, "net.denied"), "{refused}");
    assert_eq!(broker.open_streams(), 0);
    let again = open(&mut m, 2, "tcp", "127.0.0.1", port);
    assert_eq!(refused["error"], again["error"]);
    // The held connect then succeeds, and is dropped with nothing said.
    release_tx.send(()).unwrap();
    ended
        .recv_timeout(WAIT)
        .expect("the late connection was shut");
    assert_eq!(closed_so_far(&mut m), []);
    assert!(m.events.is_empty(), "{:?}", m.events);
}

/// The broker behind a permission that goes away between the router's check and the open.
struct LostOnTheWay {
    inner: HostServices,
    hub: std::sync::OnceLock<Hub>,
    id: &'static str,
    item: String,
}

impl Services for LostOnTheWay {
    fn methods(&self) -> Vec<&'static str> {
        self.inner.methods()
    }
    fn call(&self, call: ServiceCall, sink: &Sink) {
        if call.method == "net.open" {
            turn_off(self.hub.get().unwrap(), self.id, &[&self.item]);
        }
        self.inner.call(call, sink);
    }
    fn gone(&self, conn: ConnId) {
        self.inner.gone(conn);
    }
    fn narrowed(&self, conn: ConnId, sink: &Sink) {
        self.inner.narrowed(conn, sink);
    }
}

#[test]
fn a_permission_lost_before_the_broker_has_the_open_refuses_it() {
    const ID: &str = "example.status";
    let (port, _ended) = echo_server();
    let to = format!("net.connect:127.0.0.1:{port}");
    let (hub, broker, _rx) = hub(&[(ID, vec![to.clone()])], Caps::default());
    let services = Arc::new(LostOnTheWay {
        inner: HostServices {
            net: Some(broker.clone()),
            mic: None,
            local: None,
        },
        hub: Default::default(),
        id: ID,
        item: to,
    });
    let _ = services.hub.set(hub.clone());
    hub.set_services(services);
    let mut m = Raw::attach(&hub, ID);
    let r = open(&mut m, 1, "tcp", "127.0.0.1", port);
    assert_eq!(data_id(&r), (5, "net.denied"), "{r}");
    assert_eq!(broker.open_streams(), 0);
    assert_eq!(closed_so_far(&mut m), []);
}

/// A broker that hears of a narrowing late: [`Services::narrowed`] says it was reached, then
/// waits to be told to go on.
struct ToldLate {
    inner: HostServices,
    reached: Mutex<mpsc::Sender<()>>,
    go: Mutex<Receiver<()>>,
}

impl Services for ToldLate {
    fn methods(&self) -> Vec<&'static str> {
        self.inner.methods()
    }
    fn call(&self, call: ServiceCall, sink: &Sink) {
        self.inner.call(call, sink);
    }
    fn gone(&self, conn: ConnId) {
        self.inner.gone(conn);
    }
    fn narrowed(&self, conn: ConnId, sink: &Sink) {
        self.reached.lock().unwrap().send(()).unwrap();
        self.go.lock().unwrap().recv_timeout(WAIT).expect("go");
        self.inner.narrowed(conn, sink);
    }
}

/// Puts `broker` behind a [`ToldLate`] on `hub`: hears when a narrowing waits, and lets it on.
fn tell_late(hub: &Hub, broker: &Broker) -> (Receiver<()>, mpsc::Sender<()>) {
    let (reached_tx, reached) = mpsc::channel();
    let (go, go_rx) = mpsc::channel();
    hub.set_services(Arc::new(ToldLate {
        inner: HostServices {
            net: Some(broker.clone()),
            mic: None,
            local: None,
        },
        reached: Mutex::new(reached_tx),
        go: Mutex::new(go_rx),
    }));
    (reached, go)
}

#[test]
fn an_open_that_connects_before_the_broker_hears_of_a_loss_is_refused() {
    const ID: &str = "example.status";
    let (port, ended) = echo_server();
    let to = format!("net.connect:127.0.0.1:{port}");
    let (looking_tx, looking) = mpsc::channel::<()>();
    let (release_tx, release) = mpsc::channel::<()>();
    let held = Mutex::new((looking_tx, release));
    let broker = Broker::with_resolver(
        Caps::default(),
        Arc::new(move |_, _| {
            let held = held.lock().unwrap();
            held.0.send(()).unwrap();
            held.1.recv_timeout(WAIT).unwrap();
            Ok(vec![std::net::SocketAddr::from((
                Ipv4Addr::LOCALHOST,
                port,
            ))])
        }),
    );
    let hub = hub_with(
        &[(ID, vec![to.clone()])],
        Settings::default(),
        broker.clone(),
    );
    let (reached, go) = tell_late(&hub, &broker);
    let mut m = Raw::attach(&hub, ID);
    m.send(json!({"jsonrpc": "2.0", "id": 1, "method": "net.open",
        "params": {"kind": "tcp", "host": "127.0.0.1", "port": port}}));
    looking.recv_timeout(WAIT).expect("the open is under way");
    let off = {
        let (hub, to) = (hub.clone(), to.clone());
        std::thread::spawn(move || turn_off(&hub, ID, &[&to]))
    };
    // The router has taken the permission; the broker doesn't know yet, and the connect ends.
    reached.recv_timeout(WAIT).expect("the narrowing waits");
    release_tx.send(()).unwrap();
    let refused = m.rx.recv_timeout(WAIT).expect("an answer");
    assert_eq!(refused["id"], 1, "{refused}");
    assert_eq!(data_id(&refused), (5, "net.denied"), "{refused}");
    ended.recv_timeout(WAIT).expect("the connection was shut");
    assert_eq!(broker.open_streams(), 0);
    go.send(()).unwrap();
    off.join().unwrap();
    assert_eq!(closed_so_far(&mut m), []);
    assert!(m.events.is_empty(), "{:?}", m.events);
}

#[test]
fn a_connection_taken_before_the_broker_hears_of_a_loss_is_never_announced() {
    const ID: &str = "example.status";
    let listen = free_port();
    let on = format!("net.listen:tcp:127.0.0.1:{listen}");
    let (hub, broker, _rx) = hub(&[(ID, vec![on.clone()])], Caps::default());
    let (reached, go) = tell_late(&hub, &broker);
    let mut m = Raw::attach(&hub, ID);
    assert_eq!(
        open(&mut m, 1, "tcp-listen", "127.0.0.1", listen)["result"],
        json!({"stream": 1})
    );
    let off = {
        let (hub, on) = (hub.clone(), on.clone());
        std::thread::spawn(move || turn_off(&hub, ID, &[&on]))
    };
    reached.recv_timeout(WAIT).expect("the narrowing waits");
    let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, listen)).unwrap();
    // Shut while the broker still doesn't know; the listener is all it holds.
    assert_shut(&mut client);
    assert_eq!(broker.open_streams(), 1);
    go.send(()).unwrap();
    off.join().unwrap();
    let does = format!("accept connections from this PC on port {listen}");
    assert_eq!(
        closed_so_far(&mut m),
        [(1, no_longer(ID, &does, "stopped listening"))]
    );
    assert!(m.events.is_empty(), "{:?}", m.events);
    assert_eq!(broker.open_streams(), 0);
}

/// The hub's revocation ends the streams itself: nothing here ends the app.
#[test]
fn revoking_an_app_closes_its_streams_and_refuses_new_ones() {
    const ID: &str = "example.status";
    let (port, ended) = echo_server();
    let listen = free_port();
    let granted = vec![
        format!("net.connect:127.0.0.1:{port}"),
        format!("net.listen:tcp:127.0.0.1:{listen}"),
    ];
    let (hub, broker, _rx) = hub(&[(ID, granted)], Caps::default());
    let mut m = Raw::attach(&hub, ID);
    assert_eq!(
        open(&mut m, 1, "tcp", "127.0.0.1", port)["result"],
        json!({"stream": 1})
    );
    assert_eq!(
        open(&mut m, 2, "tcp-listen", "127.0.0.1", listen)["result"],
        json!({"stream": 2})
    );
    let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, listen)).unwrap();
    assert_eq!(m.event("net.accepted")["params"]["stream"], 3);

    hub.act(|r| r.revoke(ID, "1", "withdrawn"));
    let why = |ended: &str| {
        format!(
            "{ID} can't use the network through Hideout because its publisher withdrew this version, so Hideout {ended}. Open {ID} in Hideout to see what you can do."
        )
    };
    assert_eq!(
        closed_so_far(&mut m),
        [
            (1, why("closed this connection")),
            (2, why("stopped listening")),
            (3, why("closed this connection")),
        ]
    );
    ended.recv_timeout(WAIT).expect("the connection was shut");
    assert_shut(&mut client);
    assert_released(|| TcpListener::bind((Ipv4Addr::LOCALHOST, listen)).is_ok());
    assert_eq!(broker.open_streams(), 0);
    let r = open(&mut m, 3, "tcp", "127.0.0.1", port);
    assert_eq!(data_id(&r), (5, "net.denied"), "{r}");
    assert_eq!(broker.open_streams(), 0);

    // Once the revocation is lifted, a new connection of the app opens as usual.
    hub.act(|r| {
        r.lift_revocation(ID);
        Vec::new()
    });
    m.hang_up();
    let mut next = Raw::attach(&hub, ID);
    let r = open(&mut next, 1, "tcp", "127.0.0.1", port);
    assert!(r["result"]["stream"].is_u64(), "{r}");
}

/// Whatever the timing, a module hears of a stream before it hears that it closed, and every
/// stream it heard of is closed.
#[test]
fn a_permission_lost_during_opens_and_accepts_never_says_closed_first() {
    const ID: &str = "example.status";
    let (port, _ended) = echo_server();
    let (hub, broker, _rx) = hub(&[(ID, vec![])], Caps::default());
    for round in 0..40u64 {
        let listen = free_port();
        let items = [
            format!("net.connect:127.0.0.1:{port}"),
            format!("net.listen:tcp:127.0.0.1:{listen}"),
        ];
        hub.act(|r| r.set_module_grants(ID, items.to_vec()));
        let mut m = Raw::attach(&hub, ID);
        let r = open(&mut m, 1, "tcp-listen", "127.0.0.1", listen);
        assert_eq!(r["result"], json!({"stream": 1}), "round {round}: {r}");
        let clients = std::thread::spawn(move || {
            (0..4)
                .filter_map(|_| TcpStream::connect((Ipv4Addr::LOCALHOST, listen)).ok())
                .collect::<Vec<_>>()
        });
        m.send(json!({"jsonrpc": "2.0", "id": 2, "method": "net.open",
            "params": {"kind": "tcp", "host": "127.0.0.1", "port": port}}));
        // Spread the narrowing across the open and the accepts.
        std::thread::sleep(Duration::from_micros(round * 50));
        turn_off(&hub, ID, &[&items[0], &items[1]]);
        m.send(json!({"jsonrpc": "2.0", "id": 3, "method": "net.close",
            "params": {"stream": 900}}));
        // Stream 1 is the listener, known from its answer.
        let mut known = BTreeSet::from([1u64]);
        let mut ended = BTreeSet::new();
        let (mut answered, mut pinged) = (false, false);
        while !(answered && pinged) {
            let v = m.rx.recv_timeout(WAIT).expect("a message");
            let stream = |at: &str| v[at]["stream"].as_u64().unwrap();
            if v["id"] == 2 {
                answered = true;
                if v.get("result").is_some() {
                    assert!(known.insert(stream("result")), "round {round}: {v}");
                } else {
                    assert_eq!(data_id(&v), (5, "net.denied"), "round {round}: {v}");
                }
            } else if v["id"] == 3 {
                pinged = true;
            } else if v["method"] == "net.accepted" {
                assert!(known.insert(stream("params")), "round {round}: {v}");
            } else if v["method"] == "net.closed" {
                let s = stream("params");
                assert!(known.contains(&s), "round {round}: closed first: {v}");
                assert!(ended.insert(s), "round {round}: closed twice: {v}");
            }
        }
        assert_eq!(known, ended, "round {round}");
        assert_eq!(broker.open_streams(), 0, "round {round}");
        drop(clients.join().unwrap());
        m.hang_up();
    }
}
