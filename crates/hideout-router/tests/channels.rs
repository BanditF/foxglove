// SPDX-License-Identifier: MIT
//! A direct channel end to end (§8.4, #977), window-free: two sample modules on a real router
//! pipe. The provider (`foxglove.example-art`) offers `previews`; the consumer
//! (`foxglove.example-viewer`) holds `channel.open:foxglove.example-art/previews`. The router
//! brokers the grant and steps out: while hundreds of panel frames stream over the provider's
//! one-time pipe, none of the router's threads runs a single CPU cycle (the window-free half of
//! the H4.3 CPU-trace lab case). The pipe takes one consumer only, and a consumer without the
//! grant is refused before the provider hears of it.
//!
//! Then, on a mock router (no pipe): the hub tells a provider to end a channel it handed out
//! once the channel may no longer be held (`channel.closed`, #1534).
#![cfg(windows)]

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use foxglove_plugin::channel::{self, read_frame, ChannelConn};
use foxglove_plugin::hideout::{
    open_pipe, ChannelCreate, Handler, InitializeModule, ModuleRegister, RpcError, Session,
    SessionError,
};
use hideout_contract::capability::Holder;
use hideout_contract::frame::{decode_payload, encode, Frame};
use hideout_contract::module::{Context, Module};
use hideout_registry::Registry;
use hideout_router::server::Hub;
use hideout_router::{Asked, ConnId, ModuleEntry, Origin, Out, Router, Settings};
use serde_json::{json, Value};
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows_sys::Win32::System::Threading::{
    GetThreadDescription, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;

const ART: &str = "foxglove.example-art";
const VIEWER: &str = "foxglove.example-viewer";
const FRAMES: u32 = 600;
const SHAPES: usize = 64;

fn entry(id: &str, name: &str, granted: &[&str], channels: &[&str]) -> ModuleEntry {
    ModuleEntry {
        id: id.into(),
        name: name.into(),
        holder: Holder::FirstParty,
        granted: granted.iter().map(|s| s.to_string()).collect(),
        catalog_provide: None,
        channel_risk: channels
            .iter()
            .map(|c| (c.to_string(), "normal".to_string()))
            .collect::<BTreeMap<_, _>>(),
        activate_on_call: false,
        panels: None,
        settings_dir: String::new(),
        data_dir: String::new(),
        registered_version: None,
    }
}

/// The provider: answers `channel.create` with a one-time pipe and streams `FRAMES` canvas
/// frames (§8.4 kind 2) to whoever presents the nonce, then closes.
struct Art {
    done: mpsc::Sender<()>,
}

impl Handler for Art {
    fn channel_create(&mut self, c: ChannelCreate) -> Result<Value, RpcError> {
        assert_eq!(c.consumer, format!("module:{VIEWER}"));
        let done = self.done.clone();
        let pipe = channel::serve(ART, &c.channel, &c.nonce, move |mut conn: ChannelConn| {
            for seq in 0..FRAMES {
                let colours = (0..SHAPES)
                    .map(|i| [seq as u8, i as u8, 0x40, 0xff])
                    .collect();
                let wire = encode(&Frame::Canvas { seq, colours });
                if conn.write_all(&wire).is_err() {
                    break;
                }
            }
            let _ = done.send(());
        })
        .map_err(|e| RpcError::new(6, e.to_string()))?;
        Ok(json!({ "pipe": pipe }))
    }
}

/// The consumer has no hub calls to answer.
struct Viewer;
impl Handler for Viewer {}

type PipeSession = Session<std::io::BufReader<std::fs::File>, std::fs::File>;

/// Connects a module to the router pipe and brings it to ready.
fn module(
    router_pipe: &str,
    id: &str,
    token: &str,
    channels: &[&str],
    h: &mut dyn Handler,
) -> PipeSession {
    let pipe = open_pipe(router_pipe).expect("router pipe");
    let reader = std::io::BufReader::new(pipe.try_clone().unwrap());
    let mut s = Session::new(reader, pipe);
    let init = InitializeModule {
        id: id.into(),
        version: "0.1.0".into(),
        instance: format!("inst-{id}"),
        token: token.into(),
        hub: "1.0".into(),
        api: Default::default(),
    };
    s.call_initialize(&init, h).expect("initialize");
    let reg = ModuleRegister {
        channels: channels.iter().map(|c| c.to_string()).collect(),
        ..Default::default()
    };
    let r = s.call_register(&reg, h).expect("register");
    assert!(r.rejected.is_empty(), "{:?}", r.rejected);
    s.ready(&format!("inst-{id}")).unwrap();
    s
}

/// This process's threads whose name starts with `prefix`, as (name, handle).
fn threads(prefix: &str) -> Vec<(String, HANDLE)> {
    let pid = std::process::id();
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        assert_ne!(snap, INVALID_HANDLE_VALUE);
        let mut e: THREADENTRY32 = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        let mut ok = Thread32First(snap, &mut e) != 0;
        while ok {
            if e.th32OwnerProcessID == pid {
                let h = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, e.th32ThreadID);
                if !h.is_null() {
                    let mut p = std::ptr::null_mut();
                    let mut name = String::new();
                    if GetThreadDescription(h, &mut p) >= 0 && !p.is_null() {
                        let len = (0..).take_while(|&i| *p.add(i) != 0).count();
                        name = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
                        LocalFree(p as _);
                    }
                    if name.starts_with(prefix) {
                        out.push((name, h));
                    } else {
                        CloseHandle(h);
                    }
                }
            }
            ok = Thread32Next(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    out
}

fn cycles(h: HANDLE) -> u64 {
    let mut c = 0u64;
    assert_ne!(unsafe { QueryThreadCycleTime(h, &mut c) }, 0);
    c
}

#[test]
fn frames_flow_between_two_modules_while_the_router_stays_idle() {
    let mut router = Router::new(Settings::default(), Box::new(|_, _| Vec::new()));
    router.add_module(entry(
        ART,
        "Example Art",
        &["channel.offer:previews"],
        &["previews"],
    ));
    router.add_module(entry(
        VIEWER,
        "Example Viewer",
        &["channel.open:foxglove.example-art/previews"],
        &[],
    ));
    router.set_token(ART, "tok-art");
    router.set_token(VIEWER, "tok-viewer");
    let (events, _rx) = mpsc::channel();
    let hub = Hub::new(router, events);
    let name = format!(r"\\.\pipe\hideout-channels-test-{}", std::process::id());
    hub.serve_pipe(&name).expect("serve the test pipe");

    // The provider answers hub calls on its own thread.
    let (done_tx, done) = mpsc::channel();
    let art_pipe = name.clone();
    let (art_ready, art_is_ready) = mpsc::channel();
    std::thread::spawn(move || {
        let mut art = Art { done: done_tx };
        let mut s = module(&art_pipe, ART, "tok-art", &["previews"], &mut art);
        art_ready.send(()).unwrap();
        let _ = s.run(&mut art);
    });
    art_is_ready.recv_timeout(Duration::from_secs(10)).unwrap();

    // The grant: channel.open through the router.
    let mut viewer = Viewer;
    let mut s = module(&name, VIEWER, "tok-viewer", &[], &mut viewer);
    let opened = s
        .call(
            "channel.open",
            json!({"module": ART, "channel": "previews"}),
            &mut viewer,
        )
        .expect("channel.open");
    let pipe = opened["pipe"].as_str().unwrap().to_string();
    let nonce = opened["nonce"].as_str().unwrap().to_string();
    assert!(channel::is_channel_pipe(&pipe), "{pipe}");
    assert_eq!(nonce.len(), 32, "a 128-bit nonce");
    assert!(hub.read(|r| r.next_deadline()).is_none(), "nothing pending");

    std::thread::sleep(Duration::from_millis(200)); // router threads reach their waits
    let watched = threads("hideout-router");
    assert!(
        watched.len() >= 4,
        "timer, accept and two connections' threads"
    );
    let before: Vec<u64> = watched.iter().map(|(_, h)| cycles(*h)).collect();

    // The stream: straight from the provider's pipe.
    let mut conn = channel::connect(&pipe, &nonce).expect("connect");
    assert!(
        channel::connect(&pipe, &nonce).is_err(),
        "a second consumer is refused"
    );
    let mut got = 0u32;
    while let Some(payload) = read_frame(&mut conn).unwrap() {
        match decode_payload(&payload).expect("a whole canvas frame") {
            Frame::Canvas { seq, colours } => {
                assert_eq!(seq, got);
                assert_eq!(colours.len(), SHAPES);
                assert_eq!(colours[3], [seq as u8, 3, 0x40, 0xff]);
            }
            other => panic!("unexpected frame {other:?}"),
        }
        got += 1;
    }
    assert_eq!(got, FRAMES);
    done.recv_timeout(Duration::from_secs(10)).unwrap();

    for ((n, h), b) in watched.iter().zip(before) {
        assert_eq!(cycles(*h), b, "{n} ran while frames streamed");
        unsafe { CloseHandle(*h) };
    }
    assert!(
        channel::connect(&pipe, &nonce).is_err(),
        "the spent pipe is gone"
    );

    // Without the grant, the provider never hears of it (error 5 from the router).
    let tool_pipe = open_pipe(&name).unwrap();
    let mut tool = Session::new(
        std::io::BufReader::new(tool_pipe.try_clone().unwrap()),
        tool_pipe,
    );
    tool.call(
        "initialize",
        json!({"client": {"name": "example-cli", "version": "0.1.0"}, "hub": "1.0",
               "api": {"foxglove": "1.13"}, "permissions": []}),
        &mut Viewer,
    )
    .expect("tool initialize");
    let err = tool
        .call(
            "channel.open",
            json!({"module": ART, "channel": "previews"}),
            &mut Viewer,
        )
        .unwrap_err();
    assert!(
        matches!(&err, SessionError::Rpc(e) if e.code == 5),
        "{err:?}"
    );
}

const OTHER: &str = "foxglove.example-other";
const OFFER: &str = "channel.offer:previews";
const OPEN: &str = "channel.open:foxglove.example-art/previews";

fn sends(out: &[Out], to: ConnId) -> Vec<Value> {
    out.iter()
        .filter_map(|o| match o {
            Out::Send(c, v) if *c == to => Some(v.clone()),
            _ => None,
        })
        .collect()
}

fn request(r: &mut Router, c: ConnId, id: i64, method: &str, params: Value) -> Vec<Out> {
    let msg = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    r.receive(c, &msg.to_string(), Instant::now())
}

/// The `channel.closed` notices `p` is sent.
fn closed(out: &[Out], p: ConnId) -> Vec<Value> {
    sends(out, p)
        .into_iter()
        .filter(|m| m["method"] == "channel.closed")
        .map(|m| m["params"].clone())
        .collect()
}

fn revoked(pid: u32) -> Value {
    json!({"channel": "previews", "consumer_pid": pid, "reason": "revoked"})
}

/// A known mock app, connected as process `pid` and brought to ready.
fn connected(r: &mut Router, id: &str, channels: &[&str], pid: u32) -> ConnId {
    let c = r.connect(Origin::Pipe);
    join(r, c, id, channels, pid);
    c
}

/// Connection `c` initializes as the known mock app `id` and is brought to ready.
fn join(r: &mut Router, c: ConnId, id: &str, channels: &[&str], pid: u32) {
    r.set_token(id, "tok");
    r.set_peer_pid(c, pid);
    let init = json!({"id": id, "version": "0.1.0", "instance": "i", "token": "tok",
        "hub": "1.3", "api": {}});
    let out = request(r, c, 0, "initialize", init);
    assert!(sends(&out, c)[0].get("result").is_some(), "{out:?}");
    let reg = json!({"methods": [], "facts": [], "channels": channels, "apis": {}});
    let out = request(r, c, 1, "module.register", reg);
    assert_eq!(
        sends(&out, c)[0]["result"]["rejected"],
        json!([]),
        "{out:?}"
    );
    let ready = r#"{"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}"#;
    r.receive(c, ready, Instant::now());
}

/// A new mock app allowed `granted`, connected as process `pid`.
fn app(r: &mut Router, id: &str, granted: &[&str], channels: &[&str], pid: u32) -> ConnId {
    r.add_module(entry(id, id, granted, channels));
    connected(r, id, channels, pid)
}

/// A mock router with the provider ready.
fn mock() -> (Router, ConnId) {
    let mut r = Router::new(Settings::default(), Box::new(|_, _| Vec::new()));
    let p = app(&mut r, ART, &[OFFER], &["previews"], 1000);
    (r, p)
}

fn ask_to_open(r: &mut Router, c: ConnId) -> Vec<Out> {
    let params = json!({"module": ART, "channel": "previews"});
    request(r, c, 7, "channel.open", params)
}

/// `c` asks for the channel: the `channel.create` the provider gets.
fn ask(r: &mut Router, c: ConnId, p: ConnId) -> Value {
    let out = ask_to_open(r, c);
    let create = sends(&out, p).remove(0);
    assert_eq!(create["method"], "channel.create", "{out:?}");
    create
}

fn answer(r: &mut Router, p: ConnId, create: &Value) -> Vec<Out> {
    let a = json!({"jsonrpc": "2.0", "id": create["id"],
        "result": {"pipe": r"\\.\pipe\hideout-ch-1-0-a-b"}});
    r.receive(p, &a.to_string(), Instant::now())
}

/// `c` opens the channel and gets the grant.
fn open(r: &mut Router, c: ConnId, p: ConnId) -> Vec<Out> {
    let create = ask(r, c, p);
    let out = answer(r, p, &create);
    assert!(sends(&out, c)[0]["result"]["nonce"].is_string(), "{out:?}");
    out
}

/// The error code `c` was answered with, and no grant.
fn refused(out: &[Out], c: ConnId) -> i64 {
    let reply = sends(out, c).remove(0);
    assert!(reply.get("result").is_none(), "{reply}");
    assert!(!reply.to_string().contains("nonce"), "{reply}");
    reply["error"]["code"].as_i64().expect("an error")
}

/// An app no longer allowed to open a channel has the one it holds ended at the provider,
/// also when it has closed its connection to the hub and kept the stream. Another app's stays.
#[test]
fn an_app_no_longer_allowed_to_open_has_its_channel_ended() {
    for hub_conn_open in [true, false] {
        let (mut r, p) = mock();
        let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
        let other = app(&mut r, OTHER, &[OPEN], &[], 3000);
        open(&mut r, c, p);
        open(&mut r, other, p);
        if !hub_conn_open {
            let out = r.disconnect(c);
            assert!(closed(&out, p).is_empty(), "{out:?}");
        }
        let out = r.drop_module_grants(VIEWER, Some(&[OPEN.to_string()]));
        assert_eq!(
            closed(&out, p),
            [revoked(2000)],
            "open={hub_conn_open} {out:?}"
        );
        // Once.
        let out = r.set_module_grants(VIEWER, Vec::new());
        assert!(closed(&out, p).is_empty(), "{out:?}");
        if hub_conn_open {
            let out = ask_to_open(&mut r, c);
            assert!(sends(&out, p).is_empty(), "{out:?}");
            assert_eq!(refused(&out, c), 5);
        }
    }
}

/// A channel being made when the app stops being allowed to open it is not handed out, and
/// the provider is told to drop the pipe it made.
#[test]
fn narrowing_during_channel_create_hands_out_nothing() {
    let (mut r, p) = mock();
    let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
    let create = ask(&mut r, c, p);
    assert_eq!(create["params"]["consumer_pid"], 2000);
    let out = r.set_module_grants(VIEWER, Vec::new());
    assert!(closed(&out, p).is_empty(), "nothing made yet: {out:?}");
    let out = answer(&mut r, p, &create);
    assert_eq!(refused(&out, c), 5);
    assert_eq!(closed(&out, p), [revoked(2000)], "{out:?}");
}

/// A provider that may no longer offer a channel is told to end what was handed out of it,
/// and a new open finds no such channel.
#[test]
fn a_channel_that_may_no_longer_be_offered_is_ended() {
    let (mut r, p) = mock();
    let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
    open(&mut r, c, p);
    let out = r.set_module_grants(ART, Vec::new());
    assert_eq!(closed(&out, p), [revoked(2000)], "{out:?}");
    let out = ask_to_open(&mut r, c);
    assert!(sends(&out, p).is_empty(), "{out:?}");
    assert_eq!(refused(&out, c), -32601);
}

#[test]
fn an_offer_lost_during_channel_create_hands_out_nothing() {
    let (mut r, p) = mock();
    let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
    let create = ask(&mut r, c, p);
    let out = r.set_module_grants(ART, Vec::new());
    assert!(closed(&out, p).is_empty(), "nothing made yet: {out:?}");
    let out = answer(&mut r, p, &create);
    assert_eq!(refused(&out, c), -32601);
    assert_eq!(closed(&out, p), [revoked(2000)], "{out:?}");
}

/// The provider's manifest: it `provides` the channel and asks for `asks`.
fn manifest(asks: &[&str]) -> Module {
    let asks: Vec<String> = asks.iter().map(|a| format!("\"{a}\"")).collect();
    let text = format!(
        "id = \"{ART}\"\nname = \"Art\"\nversion = \"0.1.0\"\nkind = \"service\"\nfamily = \"foxglove\"\nhub = \"1.0\"\nrun = [\"art.exe\"]\nprovides = [\"channel:previews\"]\npermissions = [{}]\n",
        asks.join(", ")
    );
    Module::parse(&text, &Context::default()).expect("manifest")
}

/// The provider as a manifest declares it, allowed `granted`. Returns its connection and what
/// registration rejected.
fn declaring(asks: &[&str], granted: &[&str]) -> (Router, ConnId, Value) {
    let mut r = Router::new(Settings::default(), Box::new(|_, _| Vec::new()));
    r.add_module(entry(ART, ART, granted, &["previews"]));
    r.apply_manifest(&manifest(asks));
    let (p, rejected) = declare(&mut r, ART);
    (r, p, rejected)
}

/// Connects provider `id` and registers `previews`: its connection and what was rejected.
fn declare(r: &mut Router, id: &str) -> (ConnId, Value) {
    r.set_token(id, "tok");
    let p = r.connect(Origin::Pipe);
    r.set_peer_pid(p, 1000);
    let init = json!({"id": id, "version": "0.1.0", "instance": "i", "token": "tok",
        "hub": "1.3", "api": {}});
    let out = request(r, p, 0, "initialize", init);
    assert!(sends(&out, p)[0].get("result").is_some(), "{out:?}");
    let reg = json!({"methods": [], "facts": [], "channels": ["previews"], "apis": {}});
    let out = request(r, p, 1, "module.register", reg);
    let rejected = sends(&out, p)[0]["result"]["rejected"].clone();
    let ready = r#"{"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}"#;
    r.receive(p, ready, Instant::now());
    (p, rejected)
}

/// A declared channel is offered by an app that never asked for the permission, and by one that
/// asks and is allowed it (v1.26).
#[test]
fn a_declared_channel_is_offered_when_never_asked_or_allowed() {
    for (asks, granted) in [(&[][..], &[][..]), (&[OFFER][..], &[OFFER][..])] {
        let (mut r, p, rejected) = declaring(asks, granted);
        assert_eq!(rejected, json!([]), "{asks:?}");
        let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
        open(&mut r, c, p);
        // Nothing it holds is gone: the channel stays.
        let out = r.set_module_grants(ART, granted.iter().map(|g| g.to_string()).collect());
        assert!(closed(&out, p).is_empty(), "{asks:?} {out:?}");
    }
}

/// An app that asks to offer a channel and isn't allowed it offers nothing, whatever it
/// declares; an Allow needs no second registration.
#[test]
fn a_declared_channel_asked_for_and_not_allowed_is_not_offered() {
    let (mut r, p, rejected) = declaring(&[OFFER], &[]);
    assert_eq!(
        rejected,
        json!([{"item": "previews", "error": "permission.provider"}])
    );
    let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
    let out = ask_to_open(&mut r, c);
    assert!(sends(&out, p).is_empty(), "{out:?}");
    assert_eq!(refused(&out, c), -32601);
    r.set_module_grants(ART, vec![OFFER.into()]);
    open(&mut r, c, p);
}

#[test]
fn turning_off_the_offer_ends_a_declared_channel_until_it_is_allowed_again() {
    // Also when the manifest the router holds does not name the permission.
    for asks in [&[OFFER][..], &[][..]] {
        let (mut r, p, _) = declaring(asks, &[OFFER]);
        let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
        open(&mut r, c, p);
        let out = r.drop_module_grants(ART, Some(&[OFFER.to_string()]));
        assert_eq!(closed(&out, p), [revoked(2000)], "{asks:?} {out:?}");
        let out = ask_to_open(&mut r, c);
        assert!(sends(&out, p).is_empty(), "{asks:?} {out:?}");
        assert_eq!(refused(&out, c), -32601);
        r.set_module_grants(ART, vec![OFFER.into()]);
        open(&mut r, c, p);
    }
}

/// What the refused open in `out` tells `c`: the code stays "method not found".
fn why(out: &[Out], c: ConnId) -> String {
    assert_eq!(refused(out, c), -32601);
    let error = sends(out, c).remove(0)["error"].clone();
    assert_eq!(error["message"], "method not found");
    error["data"]["reason"].as_str().expect("a reason").into()
}

const NOT_ALLOWED: &str =
    "Art isn't allowed to offer previews. Allow it in Hideout's permissions for Art.";
const NO_CHANNEL: &str =
    "Art has no channel called previews. Check the channel name, or update Art.";

/// A channel an Allow would open says so, while it waits and once it is turned off, also when
/// that happens as the channel is being made.
#[test]
fn a_refusal_for_a_channel_waiting_or_turned_off_names_the_allow() {
    // Waiting for an answer.
    let (mut r, _, _) = declaring(&[OFFER], &[]);
    let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
    let out = ask_to_open(&mut r, c);
    assert_eq!(why(&out, c), NOT_ALLOWED);

    // Turned off, whether or not the manifest the router holds names the permission.
    for asks in [&[OFFER][..], &[][..]] {
        let (mut r, p, _) = declaring(asks, &[OFFER]);
        let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
        let create = ask(&mut r, c, p);
        r.drop_module_grants(ART, Some(&[OFFER.to_string()]));
        let out = answer(&mut r, p, &create);
        assert_eq!(why(&out, c), NOT_ALLOWED, "{asks:?}");
        let out = ask_to_open(&mut r, c);
        assert_eq!(why(&out, c), NOT_ALLOWED, "{asks:?}");
    }
}

/// The panel host is told which refusal an Allow undoes, and no provider can say so itself.
#[test]
fn the_panel_host_hears_when_a_preview_is_not_allowed() {
    let refusal = |out: &[Out]| -> Value {
        out.iter()
            .find_map(|o| match o {
                Out::HostChannel { result, .. } => Some(result.clone().expect_err("refused")),
                _ => None,
            })
            .expect("an answer for the panel host")
    };
    let (mut r, p, _) = declaring(&[OFFER], &[]);
    let out = r.open_host_channel(ART, "previews", Instant::now());
    assert!(sends(&out, p).is_empty(), "{out:?}");
    assert_eq!(refusal(&out)["data"]["not_allowed"], json!(true), "{out:?}");
    // Not something an Allow undoes.
    let out = r.open_host_channel(ART, "other", Instant::now());
    assert!(refusal(&out)["data"]["not_allowed"].is_null(), "{out:?}");

    // The Allow is announced, and the same open now reaches the provider.
    let out = r.set_module_grants(ART, vec![OFFER.into()]);
    assert!(out.contains(&Out::Widened(ART.into())), "{out:?}");
    let out = r.open_host_channel(ART, "previews", Instant::now());
    let create = sends(&out, p).remove(0);
    assert_eq!(create["method"], "channel.create");
    // A provider's own error never passes for the hub's refusal.
    let forged = json!({"jsonrpc": "2.0", "id": create["id"], "error":
        {"code": 1, "message": "no", "data": {"not_allowed": true}}});
    let out = r.receive(p, &forged.to_string(), Instant::now());
    assert!(refusal(&out)["data"]["not_allowed"].is_null(), "{out:?}");
}

const ADOPTED: &str = "example.art";
const ASKS_OFFER: &str = "permissions = [\"channel.offer:previews\"]\n";
const AT: &str = "2026-11-28T10:00:00Z";

/// A hub folder of its own in temp with the app [`ADOPTED`], which declares `previews`.
struct Adopted(PathBuf);

impl Adopted {
    fn new(tag: &str) -> Adopted {
        let tmp =
            crate::scratch::temp_dir().join(format!("hideout-router-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        for d in ["home", "install", "manifest"] {
            std::fs::create_dir_all(tmp.join(d)).unwrap();
        }
        std::fs::write(tmp.join("install").join("art.exe"), b"fake").unwrap();
        Adopted(tmp)
    }

    /// Registers the app with `permissions` (a manifest line, or nothing).
    fn update(&self, permissions: &str) -> Registry {
        let exe = self.0.join("install").join("art.exe");
        let run = exe.display().to_string().replace('\\', "/");
        let folder = self.0.join("manifest");
        std::fs::write(
            folder.join("module.toml"),
            format!(
                "id = \"{ADOPTED}\"\nname = \"Art\"\nversion = \"0.1.0\"\nkind = \"adopted\"\n\
                 family = \"arete\"\nhub = \"1.0\"\nrun = ['{run}']\n\
                 provides = [\"channel:previews\"]\n{permissions}"
            ),
        )
        .unwrap();
        let mut reg = Registry::open(&self.0.join("home"), false).unwrap();
        reg.register_adopted(&folder, AT, &|_, _| Ok(())).unwrap();
        reg
    }
}

impl Drop for Adopted {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A router started on `reg` with the adopted app ready as the provider and `VIEWER` allowed
/// to open its channel: the router, the provider's connection and the viewer's.
fn loaded(reg: &Registry) -> (Router, ConnId, ConnId) {
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.set_launch_check(Box::new(|_, _| Ok(())));
    r.load_registry(reg);
    let (p, _) = declare(&mut r, ADOPTED);
    let open = format!("channel.open:{ADOPTED}/previews");
    let c = app(&mut r, VIEWER, &[&open], &[], 2000);
    (r, p, c)
}

fn ask_adopted(r: &mut Router, c: ConnId) -> Vec<Out> {
    let params = json!({"module": ADOPTED, "channel": "previews"});
    request(r, c, 7, "channel.open", params)
}

/// What the file grants the adopted app, and the viewer as it was.
fn file_grants(reg: &Registry) -> HashMap<String, Vec<String>> {
    let mut files: HashMap<_, _> = reg
        .inventory
        .modules
        .iter()
        .map(|(id, m)| (id.clone(), m.granted.clone()))
        .collect();
    files.insert(
        VIEWER.into(),
        vec![format!("channel.open:{ADOPTED}/previews")],
    );
    files
}

/// A "no" the record keeps after an update stopped asking names the Allow too.
#[test]
fn a_refusal_for_a_channel_turned_down_names_the_allow() {
    let adopted = Adopted::new("declined");
    let mut reg = adopted.update(ASKS_OFFER);
    let list = reg.permission_list(ADOPTED).unwrap();
    reg.deny_listed(ADOPTED, &list.list_hash, &[OFFER.to_string()], AT, "dialog")
        .unwrap();
    let (mut r, _, c) = loaded(&adopted.update(""));
    let out = ask_adopted(&mut r, c);
    assert_eq!(why(&out, c), NOT_ALLOWED);
}

/// An update that newly asks to offer a declared channel, taken from the registry as the
/// running hub's file watch takes it, ends the channel handed out on the declaration.
#[test]
fn an_update_that_newly_asks_ends_a_declared_channel() {
    let adopted = Adopted::new("update");
    let (mut r, p, c) = loaded(&adopted.update(""));
    let create = sends(&ask_adopted(&mut r, c), p).remove(0);
    let out = answer(&mut r, p, &create);
    assert!(sends(&out, c)[0]["result"]["nonce"].is_string(), "{out:?}");

    let (asked_seq, allow_seq) = (r.asked_seq(), r.allow_seq());
    let reg = adopted.update(ASKS_OFFER);
    r.set_asked(Asked::read(&reg), asked_seq);
    let out = r.narrow_module_grants_read_at(&file_grants(&reg), allow_seq);
    assert_eq!(closed(&out, p), [revoked(2000)], "{out:?}");
    let out = ask_adopted(&mut r, c);
    assert!(sends(&out, p).is_empty(), "{out:?}");
    assert_eq!(why(&out, c), NOT_ALLOWED);
}

/// A read of what an app asks for that started before a newer one was taken never replaces it,
/// and neither does a manifest read that early. A read started afterwards does.
#[test]
fn an_older_read_never_replaces_a_newer_asked_list() {
    let adopted = Adopted::new("older");
    let reg = adopted.update("");
    let (mut r, p, c) = loaded(&reg);
    let older_seq = r.asked_seq();
    let older = Asked::read(&reg);
    let older_manifest = reg.manifest(ADOPTED).expect("manifest");

    let reg = adopted.update(ASKS_OFFER);
    r.set_asked(Asked::read(&reg), r.asked_seq());
    r.narrow_module_grants(&file_grants(&reg));
    r.set_asked(older, older_seq);
    r.apply_manifest(&older_manifest);
    r.narrow_module_grants(&file_grants(&reg));
    let out = ask_adopted(&mut r, c);
    assert!(sends(&out, p).is_empty(), "{out:?}");
    assert_eq!(why(&out, c), NOT_ALLOWED);

    // An update that stops asking, read now: the declaration counts again.
    let reg = adopted.update("");
    r.set_asked(Asked::read(&reg), r.asked_seq());
    r.narrow_module_grants(&file_grants(&reg));
    let out = ask_adopted(&mut r, c);
    assert_eq!(sends(&out, p)[0]["method"], "channel.create", "{out:?}");

    // A manifest on its own adds too: no record names the permission here.
    let (mut r, p, _) = declaring(&[OFFER], &[]);
    r.apply_manifest(&manifest(&[]));
    let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
    let out = ask_to_open(&mut r, c);
    assert!(sends(&out, p).is_empty(), "{out:?}");
    assert_eq!(why(&out, c), NOT_ALLOWED);
}

/// A file edit that takes away what a channel rests on, the opener's permission or the
/// provider's, ends the channel. A read older than the user's Allow ends nothing.
#[test]
fn a_file_edit_ends_the_channels_it_takes_away() {
    for edited in [VIEWER, ART] {
        let (mut r, p) = mock();
        let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
        let older = r.allow_seq();
        r.set_module_grants(edited, r.module_grants(edited));
        open(&mut r, c, p);
        let mut files: HashMap<String, Vec<String>> = [ART, VIEWER]
            .map(|id| (id.to_string(), r.module_grants(id)))
            .into();
        files.insert(edited.into(), Vec::new());
        let out = r.narrow_module_grants_read_at(&files, older);
        assert!(closed(&out, p).is_empty(), "{edited}: {out:?}");
        let out = r.narrow_module_grants_read_at(&files, r.allow_seq());
        assert_eq!(closed(&out, p), [revoked(2000)], "{edited}: {out:?}");
    }
}

/// A running instance that isn't the program an Allow is for is judged by what it holds itself:
/// the Allow of a permission its app newly asks for ends the channel it offered on its
/// declaration. The allowed program itself keeps it.
#[test]
fn a_held_back_instance_has_its_channel_ended() {
    const EXE: &str = r"C:\Mods\art.exe";
    for (allowed, ended) in [("ab12", false), ("cd34", true)] {
        let mut r = Router::new(Settings::default(), Box::new(|_, _| Vec::new()));
        r.set_identity_lookup(Box::new(|_, _| Some((EXE.to_string(), "ab12".to_string()))));
        r.add_module(entry(ART, ART, &[], &["previews"]));
        r.apply_manifest(&manifest(&[]));
        let (p, _) = declare(&mut r, ART);
        let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
        open(&mut r, c, p);

        r.apply_manifest(&manifest(&[OFFER]));
        r.bind_module_grants(ART, EXE, allowed);
        let out = r.set_module_grants(ART, vec![OFFER.into()]);
        let want = if ended {
            vec![revoked(2000)]
        } else {
            Vec::new()
        };
        assert_eq!(closed(&out, p), want, "{allowed}: {out:?}");
        let out = ask_to_open(&mut r, c);
        assert_eq!(sends(&out, p).is_empty(), ended, "{allowed}: {out:?}");
    }
}

/// Every other refusal is that of a channel the app doesn't have: a name it neither declares
/// nor asks for, and an app whose running version was revoked.
#[test]
fn other_channel_refusals_keep_their_reason() {
    let (mut r, _, _) = declaring(&[OFFER], &[]);
    let unknown = "channel.open:foxglove.example-art/maps";
    let c = app(&mut r, VIEWER, &[OPEN, unknown], &[], 2000);
    let params = json!({"module": ART, "channel": "maps"});
    let out = request(&mut r, c, 7, "channel.open", params);
    assert_eq!(why(&out, c), NO_CHANNEL.replace("previews", "maps"));

    r.revoke(ART, "0.1.0", "withdrawn");
    let out = ask_to_open(&mut r, c);
    assert_eq!(why(&out, c), NO_CHANNEL);
}

/// An app that opens very many channels pushes out only its own.
#[test]
fn one_app_that_opens_many_channels_ends_only_its_own() {
    let (mut r, p) = mock();
    let quiet = app(&mut r, OTHER, &[OPEN], &[], 3000);
    open(&mut r, quiet, p);
    let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
    let mut ended = Vec::new();
    for n in 0..20 {
        // Each one for another process of the app.
        r.set_peer_pid(c, 5000 + n);
        let out = open(&mut r, c, p);
        ended.extend(closed(&out, p));
    }
    // 16 are kept for one app: its four oldest were ended.
    assert_eq!(ended, (5000..5004).map(revoked).collect::<Vec<_>>());
    let out = r.set_module_grants(OTHER, Vec::new());
    assert_eq!(closed(&out, p), [revoked(3000)], "{out:?}");
    let out = r.set_module_grants(VIEWER, Vec::new());
    assert_eq!(closed(&out, p).len(), 16, "{out:?}");
}

/// A provider's pipes go with its connection: nothing is left to end, and no later notice
/// names a process of a pipe that no longer exists.
#[test]
fn a_gone_providers_channels_are_forgotten() {
    let (mut r, p) = mock();
    let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
    open(&mut r, c, p);
    r.disconnect(p);
    let p = connected(&mut r, ART, &["previews"], 1001);
    let out = r.set_module_grants(VIEWER, Vec::new());
    assert!(closed(&out, p).is_empty(), "{out:?}");
}

/// An app whose version was revoked, or that left the computer, has its channels ended.
#[test]
fn a_revoked_or_removed_app_has_its_channels_ended() {
    let (mut r, p) = mock();
    let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
    open(&mut r, c, p);
    let out = r.revoke(VIEWER, "0.1.0", "withdrawn");
    assert_eq!(closed(&out, p), [revoked(2000)], "{out:?}");

    let c = app(&mut r, OTHER, &[OPEN], &[], 3000);
    open(&mut r, c, p);
    r.disconnect(c);
    let out = r.forget_module(OTHER);
    assert_eq!(closed(&out, p), [revoked(3000)], "{out:?}");
}

/// A revocation holds for a channel being made and for one asked for afterwards, whether the
/// revoked app is the one opening or the one providing. Nothing of it is handed out or kept.
#[test]
fn no_channel_is_handed_out_to_or_from_a_revoked_app() {
    for (who, code) in [(VIEWER, 5), (ART, -32601)] {
        let (mut r, p) = mock();
        let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
        let create = ask(&mut r, c, p);
        let out = r.revoke(who, "0.1.0", "withdrawn");
        assert!(closed(&out, p).is_empty(), "nothing made yet: {out:?}");
        let out = answer(&mut r, p, &create);
        assert_eq!(refused(&out, c), code, "{who}");
        assert_eq!(closed(&out, p), [revoked(2000)], "{who}: {out:?}");

        let out = ask_to_open(&mut r, c);
        assert!(sends(&out, p).is_empty(), "{who}: {out:?}");
        assert_eq!(refused(&out, c), code, "{who}");
        // Nothing was kept to be ended later.
        let out = r.set_module_grants(VIEWER, Vec::new());
        assert!(closed(&out, p).is_empty(), "{who}: {out:?}");
    }
}

/// A mock router on which `who`, the opener or the provider, initializes after its version was
/// revoked, on a connection made `before` the revocation or after it: the router, the
/// provider's connection and the opener's.
fn joined_after_revoking(who: &str, before: bool) -> (Router, ConnId, ConnId) {
    let (mut r, p) = mock();
    if who == ART {
        r.disconnect(p);
    } else {
        r.add_module(entry(VIEWER, VIEWER, &[OPEN], &[]));
    }
    let early = before.then(|| r.connect(Origin::Pipe));
    r.revoke(who, "0.1.0", "withdrawn");
    let late = early.unwrap_or_else(|| r.connect(Origin::Pipe));
    if who == ART {
        join(&mut r, late, ART, &["previews"], 1001);
        let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
        (r, late, c)
    } else {
        join(&mut r, late, VIEWER, &[], 2000);
        (r, p, late)
    }
}

/// Once a version is revoked, a connection of the app that initializes afterwards gets no
/// channel either, to open or to offer: its process may not have ended yet.
#[test]
fn a_connection_that_joins_after_a_revocation_gets_no_channel() {
    for (who, code) in [(VIEWER, 5), (ART, -32601)] {
        for before in [true, false] {
            let (mut r, p, c) = joined_after_revoking(who, before);
            let out = ask_to_open(&mut r, c);
            assert!(sends(&out, p).is_empty(), "{who} {before}: {out:?}");
            assert_eq!(refused(&out, c), code, "{who} {before}");
        }
    }
}

/// A revocation ends when the hub says the revoked version is restored, or that another one
/// starts; not on what the app says of itself. A connection it already refused stays refused,
/// a bridged one that had not initialized included.
#[test]
fn a_revocation_ends_only_on_the_hubs_word() {
    type Word = fn(&mut Router);
    let words: [(Word, bool); 3] = [
        (|r| r.revocation_ends_at_start(VIEWER, "0.0.9"), false),
        (|r| r.revocation_ends_at_start(VIEWER, "0.1.0"), true),
        (|r| r.lift_revocation(VIEWER), true),
    ];
    for (n, (word, ends)) in words.into_iter().enumerate() {
        let (mut r, p) = mock();
        let old = app(&mut r, VIEWER, &[OPEN], &[], 2000);
        let bridged = r.connect(Origin::Bridged(VIEWER.into()));
        // The app says it is 0.1.0 whichever version was revoked.
        r.revoke(VIEWER, "0.0.9", "withdrawn");
        word(&mut r);
        join(&mut r, bridged, VIEWER, &[], 2001);
        for c in [old, bridged] {
            let out = ask_to_open(&mut r, c);
            assert!(sends(&out, p).is_empty(), "{n}: {out:?}");
            assert_eq!(refused(&out, c), 5, "{n}");
        }
        let new = connected(&mut r, VIEWER, &[], 2002);
        let out = ask_to_open(&mut r, new);
        assert_eq!(!sends(&out, p).is_empty(), ends, "{n}: {out:?}");
    }
}

/// A held instance (taken back, its version not yet judged) gets no channel, to open or to
/// offer, until the hold ends.
#[test]
fn a_held_app_gets_no_channel_until_the_hold_ends() {
    for (who, code) in [(VIEWER, 5), (ART, -32601)] {
        let (mut r, p) = mock();
        let c = app(&mut r, VIEWER, &[OPEN], &[], 2000);
        r.hold_channels(who, None);
        let out = ask_to_open(&mut r, c);
        assert!(sends(&out, p).is_empty(), "{who}: {out:?}");
        assert_eq!(refused(&out, c), code, "{who}");
        r.release_hold(who);
        let out = ask_to_open(&mut r, c);
        assert!(!sends(&out, p).is_empty(), "{who}: {out:?}");
    }
}

/// A start of another version leaves the older process as it was: its connections stay
/// refused, and its launch token opens no new one.
#[test]
fn a_start_of_another_version_leaves_the_older_process_refused() {
    for held in [false, true] {
        let (mut r, p) = mock();
        let old = app(&mut r, VIEWER, &[OPEN], &[], 2000);
        if held {
            r.hold_channels(VIEWER, None);
        } else {
            r.revoke(VIEWER, "0.0.9", "withdrawn");
        }
        r.set_token(VIEWER, "old");
        r.revocation_ends_at_start(VIEWER, "0.1.0");
        let out = ask_to_open(&mut r, old);
        assert!(sends(&out, p).is_empty(), "{held}: {out:?}");
        let again = r.connect(Origin::Pipe);
        let init = json!({"id": VIEWER, "version": "0.1.0", "instance": "i", "token": "old",
            "hub": "1.3", "api": {}});
        let out = request(&mut r, again, 0, "initialize", init);
        assert!(
            sends(&out, again)[0].get("error").is_some(),
            "{held}: {out:?}"
        );
    }
}
