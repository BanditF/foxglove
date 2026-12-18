// SPDX-License-Identifier: MIT
//! The hub's panel host reads a live stream end to end (§5.4, §8.4; H2.9), window-free: the
//! sample room map (`examples/hideout-room-map`) on a real router pipe streams its canvas at
//! 25 frames a second; the panel host opens the channel through the router only while the page
//! is visible, draws 20 to 30 frames a second, and the router's threads run no CPU cycle while
//! frames flow (#988's thread-cycle check). Minimising closes the channel: the panel host's
//! reader and the module's writer both end. The window-free half of the H2.9 CPU-trace lab case.
//!
//! Then, on a mock router (no pipe): the hub ends a stream it opened for the panel host once
//! the channel may no longer be offered (`channel.closed`, #1534).
#![cfg(windows)]

use std::collections::BTreeMap;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::{open_pipe, Handler, InitializeModule, Session};
use hideout_contract::capability::Holder;
use hideout_panels::stream_io::StreamIo;
use hideout_panels::streams::{StreamCommand, StreamKey};
use hideout_panels::{PanelHost, PanelKey};
use hideout_room_map::{panels, registration, RoomMap, CHANNEL, ID};
use hideout_router::server::Hub;
use hideout_router::{ConnId, ModuleEntry, Origin, Out, Router, Settings};
use serde_json::{json, Value};
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows_sys::Win32::System::Threading::{
    GetThreadDescription, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;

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

fn count(prefix: &str) -> usize {
    let ts = threads(prefix);
    for (_, h) in &ts {
        unsafe { CloseHandle(*h) };
    }
    ts.len()
}

fn entry() -> ModuleEntry {
    ModuleEntry {
        id: ID.into(),
        name: "Room map".into(),
        holder: Holder::FirstParty,
        granted: vec![format!("channel.offer:{CHANNEL}")],
        catalog_provide: None,
        channel_risk: BTreeMap::from([(CHANNEL.to_string(), "normal".to_string())]),
        activate_on_call: false,
        panels: None,
        settings_dir: String::new(),
        data_dir: String::new(),
        registered_version: None,
    }
}

/// Runs the panel host's side until it has drawn `frames` more frames: wakes only when a reader
/// has a frame or a frame slot is due (no polling), pumps, and draws. The only clock is a hang
/// guard: a stalled stream panics at `guard`. Returns the time the frames took.
fn run_host_frames(
    host: &mut PanelHost,
    io: &mut StreamIo,
    wake: &mpsc::Receiver<()>,
    frames: u64,
    guard: Duration,
) -> Duration {
    let drawn = |h: &PanelHost| h.streams.iter().map(|(_, s)| s.drawn).sum::<u64>();
    let start = drawn(host);
    let began = Instant::now();
    let hang = began + guard;
    loop {
        let now = Instant::now();
        // Reads what arrived and draws what is due (`present`, at most 30 a second).
        let (_, opens) = io.pump(&mut host.streams, now);
        assert!(
            opens.is_empty(),
            "no reopen while the stream runs: {opens:?}"
        );
        if drawn(host) - start >= frames {
            return began.elapsed();
        }
        assert!(
            now < hang,
            "stream stalled: {} of {frames} frames in {guard:?}",
            drawn(host) - start
        );
        let next = host.streams.next_wake(now).map_or(hang, |t| t.min(hang));
        let _ = wake.recv_timeout(next.saturating_duration_since(Instant::now()));
    }
}

/// Waits (hang guard only) until `done` holds, re-checking every 10 ms.
fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let hang = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < hang, "timed out waiting: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_room_map_streams_to_the_panel_host_while_the_router_stays_idle() {
    let mut router = Router::new(Settings::default(), Box::new(|_, _| Vec::new()));
    router.add_module(entry());
    router.set_token(ID, "tok-room");
    let (events, outs) = mpsc::channel();
    let hub = Hub::new(router, events);
    let name = format!(
        r"\\.\pipe\hideout-panel-streams-test-{}",
        std::process::id()
    );
    hub.serve_pipe(&name).expect("serve the test pipe");

    // The sample module, in-process on its own thread, over the real router pipe.
    let (ready_tx, ready) = mpsc::channel();
    let pipe = name.clone();
    std::thread::spawn(move || {
        let mut map = RoomMap::default();
        let p = open_pipe(&pipe).expect("router pipe");
        let mut s = Session::new(std::io::BufReader::new(p.try_clone().unwrap()), p);
        let init = InitializeModule {
            id: ID.into(),
            version: "0.1.0".into(),
            instance: "inst-1".into(),
            token: "tok-room".into(),
            hub: "1.0".into(),
            api: Default::default(),
        };
        s.call_initialize(&init, &mut map).expect("initialize");
        let r = s
            .call_register(&registration(), &mut map)
            .expect("register");
        assert!(r.rejected.is_empty(), "{:?}", r.rejected);
        s.ready("inst-1").unwrap();
        ready_tx.send(()).unwrap();
        let _ = s.run(&mut map as &mut dyn Handler);
    });
    ready.recv_timeout(Duration::from_secs(10)).unwrap();

    // The panel host with the module's page.
    let mut host = PanelHost::default();
    assert!(host
        .register(ID, "Room map", None, &panels("inst-1"))
        .is_empty());
    let page = PanelKey::new(ID, "map");
    let rooms = StreamKey::new(page.clone(), "rooms");
    let (wake_tx, wake) = mpsc::channel();
    let wake_tx = std::sync::Mutex::new(wake_tx);
    let mut io = StreamIo::new(Arc::new(move || {
        let _ = wake_tx.lock().unwrap().send(());
    }));

    // Not visible: nothing opens.
    host.sync_streams(Instant::now());
    assert!(io.pump(&mut host.streams, Instant::now()).1.is_empty());

    // Visible: the open goes through the router; its answer connects the reader.
    host.set_visible(std::slice::from_ref(&page));
    host.take_visibility();
    host.sync_streams(Instant::now());
    let (_, opens) = io.pump(&mut host.streams, Instant::now());
    assert_eq!(opens.len(), 1);
    for o in opens {
        let StreamCommand::Open {
            key,
            module,
            channel,
            ..
        } = o
        else {
            unreachable!()
        };
        // As the app's feed does it: the call names the panel and node that ask (v1.33).
        hub.act(|r| {
            r.open_stream_channel(
                &module,
                &channel,
                &key.panel.panel,
                &key.node,
                Instant::now(),
            )
        });
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match outs.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Out::HostChannel {
                module,
                channel,
                result,
            }) => {
                assert!(result.is_ok(), "{result:?}");
                io.granted(&mut host.streams, &module, &channel, result);
                break;
            }
            Ok(_) => {}
            Err(e) => panic!("no channel answer: {e}"),
        }
    }
    assert_eq!(io.open_count(), 1);
    assert!(hub.read(|r| r.next_deadline()).is_none(), "nothing pending");

    // Warm up on frames (not time), then measure a fixed number of frames: the router's threads
    // must run no cycle while they flow. A stalled stream hits the hang guard.
    const GUARD: Duration = Duration::from_secs(60);
    const FRAMES: u64 = 25;
    run_host_frames(&mut host, &mut io, &wake, 5, GUARD);
    let watched = threads("hideout-router");
    assert!(
        watched.len() >= 3,
        "timer, accept and the module's connection"
    );
    // The router's startup work (the timer re-reading its deadline after the open's nudge) may
    // land late on a loaded machine: settle on frames until a batch runs no router cycle. A
    // router that works per frame never settles.
    let mut before: Vec<u64> = watched.iter().map(|(_, h)| cycles(*h)).collect();
    let mut settled = false;
    for _ in 0..40 {
        run_host_frames(&mut host, &mut io, &wake, 5, GUARD);
        let now: Vec<u64> = watched.iter().map(|(_, h)| cycles(*h)).collect();
        settled = now == before;
        before = now;
        if settled {
            break;
        }
    }
    assert!(
        settled,
        "the router never went idle while the panel stream ran"
    );
    let took = run_host_frames(&mut host, &mut io, &wake, FRAMES, GUARD);
    for ((n, h), b) in watched.iter().zip(before) {
        assert_eq!(cycles(*h), b, "{n} ran while the panel stream ran");
        unsafe { CloseHandle(*h) };
    }
    // The draw cap is 30 a second, whatever the load: a load-independent upper bound, wide.
    assert!(
        took >= Duration::from_secs_f64((FRAMES - 1) as f64 / 30.0 * 0.8),
        "{FRAMES} frames drawn in {took:?}, faster than the 30 a second cap"
    );
    let s = host.streams.get(&rooms).unwrap();
    assert_eq!(s.dropped, 0);
    assert_eq!(count("hideout-stream-rooms"), 1, "one reader");
    assert_eq!(
        count(&format!("hideout-channel-{CHANNEL}")),
        1,
        "one writer"
    );

    // Minimised: the channel closes, the reader and the module's writer both end.
    host.set_visible(&[]);
    host.take_visibility();
    host.sync_streams(Instant::now());
    let (_, opens) = io.pump(&mut host.streams, Instant::now());
    assert!(opens.is_empty());
    assert_eq!(io.open_count(), 0);
    wait_for("the reader ended", || count("hideout-stream-rooms") == 0);
    wait_for("the module stopped writing", || {
        count(&format!("hideout-channel-{CHANNEL}")) == 0
    });
    // Nothing is drawn while hidden; the last frame is kept for the return.
    while wake.try_recv().is_ok() {}
    let frozen = host.streams.get(&rooms).unwrap().picture_seq;
    let _ = wake.recv_timeout(Duration::from_millis(300));
    io.pump(&mut host.streams, Instant::now());
    let s = host.streams.get(&rooms).unwrap();
    assert_eq!(s.picture_seq, frozen);
    assert!(s.picture.is_some());
}

fn sends(out: &[Out], to: ConnId) -> Vec<Value> {
    out.iter()
        .filter_map(|o| match o {
            Out::Send(c, v) if *c == to => Some(v.clone()),
            _ => None,
        })
        .collect()
}

/// The `channel.closed` notices `p` is sent.
fn closed(out: &[Out], p: ConnId) -> Vec<Value> {
    sends(out, p)
        .into_iter()
        .filter(|m| m["method"] == "channel.closed")
        .map(|m| m["params"].clone())
        .collect()
}

/// What `channel.closed` says for the panel host, which is this process.
fn revoked(channel: &str) -> Value {
    json!({"channel": channel, "consumer_pid": std::process::id(), "reason": "revoked"})
}

/// A mock router with the streaming app ready, offering `channels`.
fn mock(channels: &[String]) -> (Router, ConnId) {
    let mut r = Router::new(Settings::default(), Box::new(|_, _| Vec::new()));
    let mut e = entry();
    e.granted = channels
        .iter()
        .map(|c| format!("channel.offer:{c}"))
        .collect();
    e.channel_risk = channels
        .iter()
        .map(|c| (c.clone(), "normal".to_string()))
        .collect();
    r.add_module(e);
    r.set_token(ID, "tok");
    let p = r.connect(Origin::Pipe);
    let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {"id": ID, "version": "0.1.0", "instance": "i", "token": "tok",
            "hub": "1.3", "api": {}}});
    let out = r.receive(p, &init.to_string(), Instant::now());
    assert!(sends(&out, p)[0].get("result").is_some(), "{out:?}");
    let reg = json!({"jsonrpc": "2.0", "id": 1, "method": "module.register",
        "params": {"methods": [], "facts": [], "channels": channels, "apis": {}}});
    let out = r.receive(p, &reg.to_string(), Instant::now());
    assert_eq!(
        sends(&out, p)[0]["result"]["rejected"],
        json!([]),
        "{out:?}"
    );
    let ready = r#"{"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}"#;
    r.receive(p, ready, Instant::now());
    (r, p)
}

/// The panel host asks for `channel`: the `channel.create` the app gets.
fn host_ask(r: &mut Router, p: ConnId, channel: &str) -> Value {
    let out = r.open_host_channel(ID, channel, Instant::now());
    let create = sends(&out, p).remove(0);
    assert_eq!(create["method"], "channel.create", "{out:?}");
    assert_eq!(create["params"]["consumer_pid"], std::process::id());
    create
}

fn answer(r: &mut Router, p: ConnId, create: &Value) -> Vec<Out> {
    let a = json!({"jsonrpc": "2.0", "id": create["id"],
        "result": {"pipe": r"\\.\pipe\hideout-ch-1-0-a-b"}});
    r.receive(p, &a.to_string(), Instant::now())
}

fn host_result(out: &[Out]) -> Result<Value, Value> {
    out.iter()
        .find_map(|o| match o {
            Out::HostChannel { result, .. } => Some(result.clone()),
            _ => None,
        })
        .expect("an answer for the panel host")
}

#[test]
fn a_panel_stream_ends_when_its_channel_may_no_longer_be_offered() {
    let (mut r, p) = mock(&[CHANNEL.to_string()]);
    let create = host_ask(&mut r, p, CHANNEL);
    let out = answer(&mut r, p, &create);
    assert!(host_result(&out).is_ok(), "{out:?}");
    let out = r.set_module_grants(ID, Vec::new());
    assert_eq!(closed(&out, p), [revoked(CHANNEL)], "{out:?}");
    // Opening it again finds no such channel.
    let out = r.open_host_channel(ID, CHANNEL, Instant::now());
    assert!(sends(&out, p).is_empty(), "{out:?}");
    assert_eq!(host_result(&out).unwrap_err()["code"], -32601);
}

#[test]
fn a_panel_stream_being_made_when_the_offer_is_lost_gets_no_pipe() {
    let (mut r, p) = mock(&[CHANNEL.to_string()]);
    let create = host_ask(&mut r, p, CHANNEL);
    let out = r.set_module_grants(ID, Vec::new());
    assert!(closed(&out, p).is_empty(), "nothing made yet: {out:?}");
    let out = answer(&mut r, p, &create);
    assert_eq!(host_result(&out).unwrap_err()["code"], -32601);
    assert_eq!(closed(&out, p), [revoked(CHANNEL)], "{out:?}");
}

/// The panel host reads every stream of the pages shown: the limit for one app does not apply
/// to it.
#[test]
fn the_panel_host_is_not_held_to_one_apps_limit() {
    let channels: Vec<String> = (0..20).map(|n| format!("c{n}")).collect();
    let (mut r, p) = mock(&channels);
    for c in &channels {
        let create = host_ask(&mut r, p, c);
        let out = answer(&mut r, p, &create);
        assert!(host_result(&out).is_ok(), "{out:?}");
        assert!(closed(&out, p).is_empty(), "{out:?}");
    }
    let out = r.set_module_grants(ID, Vec::new());
    assert_eq!(closed(&out, p).len(), channels.len(), "{out:?}");
}
