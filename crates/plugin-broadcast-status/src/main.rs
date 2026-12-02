//! Broadcast Status (#211), a Foxglove plugin: whether OBS is recording or streaming, and its
//! scene, on the Info screen and the underglow.
//!
//! It connects to OBS's WebSocket server (obs-websocket v5, `ws://127.0.0.1:4455`) through
//! Foxglove (`net.connect:127.0.0.1:4455`), so it stays in the sandbox, and the password comes
//! from Windows' credential store (`secrets`, set in the Plugins tab). It only listens: a
//! snapshot when it connects, then OBS's events. It never starts, stops or switches anything.
//!
//! - **Streaming:** red underglow (a high-priority lease) and the bright LIVE screen, held.
//! - **Recording:** red (normal priority) and REC, held; amber and the pause bars while paused.
//! - **Both:** red (high) and the LIVE + REC screen.
//! - **Nothing running:** READY for a few seconds; the lights are left alone.
//! - **OBS gone:** NOT CONNECTED for a few seconds. It then waits for OBS without polling:
//!   Foxglove says when an `obs64.exe` window appears (`apps.watch`, #277), and only then does
//!   it try to connect: until it connects or OBS's last window closes, at most 10 times 2 s
//!   apart. It tries the same way at start if OBS is open, and when a connection drops.
//! - **Facts:** `broadcast.connected`, `broadcast.streaming`, `broadcast.recording`,
//!   `broadcast.paused`, `broadcast.scene`.
//! - **Password not allowed (Hideout, #1534):** when OBS asks for one and Hideout doesn't give
//!   this app the saved one, the tile and page say how to allow it. While it isn't allowed, or a
//!   password is missing, the page's "Try again" reads it again (Hideout gives a running app what
//!   was just allowed, #1558), and after it the app tries as above.
//! - **Connection not allowed (Hideout, #1534):** when Hideout refuses the connection, at start
//!   or after it closed one, the tile and page say how to allow it. The tries stop; it asks again
//!   on the page's "Try again" (port 4455) or when an OBS window appears.
//!
//! The scene name goes on the panel under the symbol. Options: `--port N` (4455; the manifest's
//! permission has to match), `--no-lights`, `--no-panel`. The app files list only 4455, so in
//! Hideout a refused connection on another port says how to get back to 4455 ("How to fix").

#[cfg(test)]
mod hub_test;
mod module_ui;
mod obs;
mod screens;
mod ws;

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use foxglove_plugin::ui::{Panels, UiIn};
use foxglove_plugin::{
    AppWindowEvent, Fact, Hsb, Lease, LeasePriority, NetEvent, NetKind, Plugin, PluginError,
};
use foxglove_plugin_api::rpc::code::DENIED;
use module_ui::{Link, Read};
use obs::Status;
use screens::State;

const HOST: &str = "127.0.0.1";
const OBS_EXE: &str = "obs64.exe";
/// The saved OBS WebSocket password (`[[secrets]]` in `module.toml` and `plugin.toml`).
const PASSWORD: &str = "obs-password";
/// Tries after OBS starts (its WebSocket server comes up a few seconds after its window).
#[cfg(not(test))]
const TRIES: usize = 10;
/// One in tests, so hub_test.rs sees that "Try again" itself brings the next connection.
#[cfg(test)]
const TRIES: usize = 1;
const TRY_GAP: Duration = Duration::from_secs(2);

/// The keyboards: (id, has lights, has an Info screen).
fn keyboards(plugin: &Plugin) -> Vec<(String, bool, bool)> {
    plugin
        .devices()
        .unwrap_or_default()
        .into_iter()
        .filter(|d| d.connected)
        .map(|d| {
            let has = |c: &str| d.caps.iter().any(|x| x == c);
            (d.id.clone(), has("lighting"), has("screens"))
        })
        .collect()
}

fn lease_all(plugin: &Arc<Plugin>, color: Hsb, priority: LeasePriority) -> Vec<Lease> {
    keyboards(plugin)
        .into_iter()
        .filter(|k| k.1)
        .filter_map(|(id, _, _)| {
            plugin
                .lease(&id, color, priority)
                .map_err(|e| eprintln!("broadcast-status: lighting: {e}"))
                .ok()
        })
        .collect()
}

/// What Hideout's tile and page show, and what "Try again" needs to know. The main loop and the
/// thread answering button presses share it.
struct Face {
    panels: Panels,
    link: Link,
    /// Whether OBS has a window open; `None` when the app watch can't say.
    obs_open: Option<bool>,
    /// The port OBS is expected on, which the steps and the permission's line name.
    port: u16,
}

impl Face {
    /// Shows where the link to OBS stands on Hideout's tile and page.
    fn show(&mut self, link: Link) {
        self.panels.show(module_ui::panels(&link, self.port));
        self.link = link;
    }
}

fn lock(face: &Mutex<Face>) -> MutexGuard<'_, Face> {
    face.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the main loop waits on.
enum Wake {
    /// OBS's windows changed.
    Obs(AppWindowEvent),
    /// "Try again" was let through and OBS may be open: connect now.
    Retry,
}

/// Passes OBS's window events on to the main loop, noting whether OBS is open.
fn watch_windows(events: Receiver<AppWindowEvent>, face: Arc<Mutex<Face>>, wake: Sender<Wake>) {
    std::thread::spawn(move || {
        for e in events {
            lock(&face).obs_open = Some(!quit(&e));
            if wake.send(Wake::Obs(e)).is_err() {
                return;
            }
        }
    });
}

/// Answers the page's button presses, until Hideout goes away. Foxglove sends none.
fn answer_presses(plugin: Arc<Plugin>, face: Arc<Mutex<Face>>, wake: Sender<Wake>) {
    let Some(inbox) = plugin.ui_inbox() else {
        return;
    };
    // hub_test.rs's stand-in port counts as listed on the thread it was set on.
    #[cfg(test)]
    let also_listed = module_ui::ALSO_LISTED.get();
    std::thread::spawn(move || {
        #[cfg(test)]
        module_ui::ALSO_LISTED.set(also_listed);
        for message in inbox {
            press(&plugin, &face, &wake, &message);
        }
    });
}

/// One message about the panels. "Try again" asks for what was refused, the password or the
/// connection, and answers at once; the connection that is used is the main loop's.
fn press(plugin: &Plugin, face: &Mutex<Face>, wake: &Sender<Wake>, message: &UiIn) {
    // A visibility notice has no id and takes no answer.
    let Some(id) = &message.id else {
        return;
    };
    // Held until the outcome is shown, so the main loop can't show an older one over it.
    let mut face = lock(face);
    let retry = message.node() == module_ui::RETRY && face.link.offers_retry(face.port);
    let (answer, next) = if retry {
        let tried = match face.link {
            Link::CantConnect => {
                let refused = connect_refused(plugin, face.port);
                module_ui::retry_connect(refused, face.port, face.obs_open)
            }
            _ => module_ui::retry(read_password(plugin), face.obs_open).map_err(String::from),
        };
        match tried {
            Ok(link) => (Ok(()), Some(link)),
            Err(why) => (Err(why), None),
        }
    } else {
        (Ok(()), None)
    };
    if let Err(e) = plugin.reply(id, answer) {
        eprintln!("broadcast-status: the answer to a button: {e}");
    }
    if let Some(link) = next {
        let connect = link == Link::Connecting;
        face.show(link);
        if connect {
            // Fails only when the main loop has ended.
            let _ = wake.send(Wake::Retry);
        }
    }
}

/// Reads the saved password for "Try again", to say whether Hideout lets this app.
fn read_password(plugin: &Plugin) -> Read {
    match plugin.secret(PASSWORD) {
        Ok(_) => Read::Allowed,
        Err(PluginError::Api(e)) if e.code == DENIED => Read::Denied,
        Err(e) => {
            eprintln!("broadcast-status: the password: {e}");
            Read::Failed
        }
    }
}

/// Whether Hideout still refuses the connection to `port`, for "Try again". A connection it
/// makes to find out is closed: the main loop makes its own.
fn connect_refused(plugin: &Plugin, port: u16) -> bool {
    match plugin.net_open(NetKind::Tcp, HOST, port) {
        Ok((stream, _)) => {
            let _ = plugin.net_close(stream);
            false
        }
        Err(e) => matches!(e, PluginError::Api(e) if e.code == DENIED),
    }
}

/// A connection to OBS: its stream, and what arrives on it.
type Stream = (u64, Receiver<NetEvent>);

/// How a connection ended.
struct Ended {
    why: String,
    /// It got as far as OBS's status.
    got_status: bool,
    /// The connection itself ended, rather than something said on it.
    cut: bool,
}

impl Ended {
    fn cut(why: String, got_status: bool) -> Ended {
        Ended {
            why,
            got_status,
            cut: true,
        }
    }

    fn said(why: String, got_status: bool) -> Ended {
        Ended {
            why,
            got_status,
            cut: false,
        }
    }
}

/// What's shown: the state and scene, and the held lights.
struct Out {
    lights: bool,
    art: Option<screens::Art>,
    leases: Vec<Lease>,
    shown: Option<(State, Option<String>)>,
    /// Hideout's tile and page.
    face: Arc<Mutex<Face>>,
}

impl Out {
    fn show(&mut self, plugin: &Arc<Plugin>, connected: bool, status: &Status) {
        if connected {
            self.link(module_ui::link_after(Ok(status), false));
        }
        let state = State::of(connected, status);
        let now = (state, status.scene.clone().filter(|_| connected));
        let before = self.shown.replace(now.clone());
        if before.as_ref() == Some(&now) {
            return;
        }
        publish(plugin, connected, status);
        let light_before = before.as_ref().and_then(|b| b.0.light());
        if self.lights && light_before != state.light() {
            self.leases.clear();
            if let Some((color, priority)) = state.light() {
                self.leases = lease_all(plugin, color, priority);
            }
        }
        // NOT CONNECTED shows only when a connection is lost, not while OBS isn't running.
        let lost =
            state == State::Disconnected && before.is_some_and(|b| b.0 != State::Disconnected);
        if state != State::Disconnected || lost {
            self.send_screen(plugin);
        }
    }

    /// Shows where the link to OBS stands on Hideout's tile and page.
    fn link(&mut self, link: Link) {
        lock(&self.face).show(link);
    }

    /// Whether the host is Hideout: Foxglove has no panels, so there a refusal is only logged.
    fn hideout(&self) -> bool {
        lock(&self.face).panels.on()
    }

    /// Whether `e` is Hideout refusing this app the connection.
    fn refused(&self, e: &PluginError) -> bool {
        matches!(e, PluginError::Api(e) if e.code == DENIED) && self.hideout()
    }

    /// Hideout refused the connection: says how to allow it, unless OBS isn't open anyway.
    fn cant_connect(&mut self, plugin: &Arc<Plugin>, last_error: &mut String) {
        self.show(plugin, false, &Status::default());
        let open = lock(&self.face).obs_open;
        self.link(match open {
            Some(false) => Link::Closed,
            _ => Link::CantConnect,
        });
        let port = lock(&self.face).port;
        log_once(&module_ui::cant_connect_log(port), last_error);
    }

    /// A held screen stays until the next one replaces it or the plugin stops (#281); READY
    /// and NOT CONNECTED last a few seconds.
    fn send_screen(&self, plugin: &Arc<Plugin>) {
        let (Some(art), Some((state, scene))) = (&self.art, &self.shown) else {
            return;
        };
        let frame = art.frame(*state, scene.as_deref());
        for (id, _, _) in keyboards(plugin).into_iter().filter(|k| k.2) {
            // Drawn at the info screen's own size (#560).
            let Some(target) = plugin.info_screen_target(&id) else {
                continue;
            };
            let fitted = target.fit(&frame, screens::W, screens::H);
            let ttl = (!state.hold()).then_some(screens::BRIEF);
            let sent = plugin.info_screen_show(&id, &target, &fitted, ttl);
            if let Err(e) = sent {
                eprintln!("broadcast-status: panel: {e}");
            }
        }
    }
}

fn publish(plugin: &Plugin, connected: bool, s: &Status) {
    let _ = plugin.set_fact("broadcast.connected", Some(Fact::Bool(connected)));
    let _ = plugin.set_fact(
        "broadcast.streaming",
        Some(Fact::Bool(connected && s.streaming)),
    );
    let _ = plugin.set_fact(
        "broadcast.recording",
        Some(Fact::Bool(connected && s.recording)),
    );
    let _ = plugin.set_fact("broadcast.paused", Some(Fact::Bool(connected && s.paused)));
    let _ = plugin.set_fact(
        "broadcast.scene",
        s.scene.clone().filter(|_| connected).map(Fact::Text),
    );
}

/// Logs `why` unless it was the last thing logged.
fn log_once(why: &str, last_error: &mut String) {
    if why != last_error {
        eprintln!("broadcast-status: {why}");
        *last_error = why.to_string();
    }
}

/// One connection, until it ends. `denied` is set when Hideout refused its read of the password.
fn session(
    plugin: &Arc<Plugin>,
    out: &mut Out,
    (stream, rx): Stream,
    port: u16,
    denied: &mut bool,
) -> Ended {
    let send = |bytes: Vec<u8>| plugin.net_send(stream, &bytes).map_err(|e| e.to_string());
    if let Err(e) = send(ws::upgrade_request(HOST, port).into_bytes()) {
        return Ended::cut(e, false);
    }
    let hideout = out.hideout();
    let password = match plugin.secret(PASSWORD) {
        Ok(password) => password,
        Err(PluginError::Api(e)) if e.code == DENIED && hideout => {
            // Said once the connection shows whether OBS asks for it.
            *denied = true;
            None
        }
        Err(e) => {
            eprintln!("broadcast-status: the password: {e}");
            None
        }
    };
    let mut obs = obs::Session::new(password);
    let mut decoder = ws::Decoder::default();
    loop {
        let bytes = match rx.recv() {
            Ok(NetEvent::Data(bytes, _)) => bytes,
            Ok(NetEvent::Closed(why)) => {
                return Ended::cut(format!("the connection closed: {why}"), obs.ready())
            }
            Err(_) => return Ended::said("Foxglove went away".into(), obs.ready()),
        };
        let messages = match decoder.feed(&bytes) {
            Ok(m) => m,
            Err(e) => return Ended::said(e, obs.ready()),
        };
        for m in messages {
            let sent = match m {
                ws::Msg::Text(text) => match obs.on_message(&text) {
                    Ok(replies) => replies
                        .iter()
                        .try_for_each(|r| send(ws::frame(ws::TEXT, r.to_string().as_bytes()))),
                    Err(e) => return Ended::said(e, obs.ready()),
                },
                ws::Msg::Ping(p) => send(ws::frame(ws::PONG, &p)),
                ws::Msg::Close(code) => {
                    let _ = send(ws::frame(ws::CLOSE, &[]));
                    return Ended::said(obs::closed(code), obs.ready());
                }
            };
            if let Err(e) = sent {
                return Ended::cut(e, obs.ready());
            }
        }
        if obs.ready() {
            out.show(plugin, true, &obs.status);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let port = port_of(&args);
    let lights = !args.iter().any(|a| a == "--no-lights");
    let panel = !args.iter().any(|a| a == "--no-panel");
    let plugin: Arc<Plugin> = match Plugin::connect("broadcast-status", env!("CARGO_PKG_VERSION")) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("broadcast-status: can't reach Foxglove: {e}");
            std::process::exit(1);
        }
    };
    let art = if panel {
        screens::Art::load()
            .map_err(|e| eprintln!("broadcast-status: panel art: {e}"))
            .ok()
    } else {
        None
    };
    run(plugin, port, lights, art);
}

/// The port given with `--port`, else OBS's usual one.
fn port_of(args: &[String]) -> u16 {
    args.windows(2)
        .find(|w| w[0] == "--port")
        .and_then(|w| w[1].parse().ok())
        .unwrap_or(module_ui::LISTED_PORT)
}

/// The app, once connected: until Foxglove goes away.
fn run(plugin: Arc<Plugin>, port: u16, lights: bool, art: Option<screens::Art>) {
    let face = Arc::new(Mutex::new(Face {
        panels: Panels::new(plugin.clone()),
        link: Link::Closed,
        obs_open: None,
        port,
    }));
    let mut out = Out {
        lights,
        art,
        leases: Vec::new(),
        shown: None,
        face: face.clone(),
    };
    out.show(&plugin, false, &Status::default());
    out.link(Link::Closed);

    // Tries start when OBS's window appears, at start if it's open, when a connection drops and
    // on "Try again"; they stop on connecting or when OBS's last window closes.
    let mut last_error = String::new();
    // A connection already made, for the next try.
    let mut ahead = None;
    // Ends when Foxglove goes away.
    let Some(events) = plugin.app_windows() else {
        return;
    };
    let (mut tries, open) = match plugin.watch_app(OBS_EXE) {
        Ok(0) => (0, Some(false)),
        Ok(_) => (TRIES, Some(true)),
        Err(e) => {
            eprintln!("broadcast-status: Foxglove can't say when OBS opens ({e}), so it connects only at start");
            (1, None)
        }
    };
    lock(&face).obs_open = open;
    let (wake, woken) = mpsc::channel();
    watch_windows(events, face.clone(), wake.clone());
    answer_presses(plugin.clone(), face.clone(), wake);
    loop {
        while tries > 0
            && burst(
                &plugin,
                &mut out,
                port,
                tries,
                &woken,
                &mut ahead,
                &mut last_error,
            )
        {
            tries = TRIES;
        }
        // Idle until OBS's window appears or "Try again"; window events from before are stale,
        // but a press that arrived during the last try still counts.
        let pressed = woken
            .try_iter()
            .filter(|w| matches!(w, Wake::Retry))
            .count()
            > 0;
        if !(pressed && lock(&face).obs_open != Some(false)) {
            loop {
                match woken.recv() {
                    Ok(Wake::Retry | Wake::Obs(AppWindowEvent::Appeared { .. })) => break,
                    Ok(Wake::Obs(e)) if quit(&e) => out.link(Link::Closed),
                    Ok(Wake::Obs(_)) => {}
                    Err(_) => return,
                }
            }
        }
        tries = TRIES;
    }
}

/// OBS's last window closed: it has quit.
fn quit(e: &AppWindowEvent) -> bool {
    matches!(e, AppWindowEvent::Closed { open: 0, .. })
}

/// Tries to connect up to `tries` times, `TRY_GAP` apart ("Try again" doesn't wait the gap
/// out), and stops early if OBS's windows close or Hideout refuses the connection. True once a
/// connection got through to OBS's status (and has since ended). `ahead` is a connection already
/// made, which the first try takes.
fn burst(
    plugin: &Arc<Plugin>,
    out: &mut Out,
    port: u16,
    tries: usize,
    woken: &Receiver<Wake>,
    ahead: &mut Option<Stream>,
    last_error: &mut String,
) -> bool {
    for i in 0..tries {
        if plugin.is_closed() {
            return false;
        }
        if i > 0 {
            let until = std::time::Instant::now() + TRY_GAP;
            loop {
                match woken.recv_timeout(until.saturating_duration_since(std::time::Instant::now()))
                {
                    Ok(Wake::Obs(e)) if quit(&e) => {
                        out.link(Link::Closed);
                        return false;
                    }
                    Err(RecvTimeoutError::Disconnected) => return false,
                    Ok(Wake::Obs(_)) => {}
                    Ok(Wake::Retry) | Err(RecvTimeoutError::Timeout) => break,
                }
            }
        } else {
            match woken.try_recv() {
                Ok(Wake::Obs(e)) if quit(&e) => {
                    if let Some((stream, _)) = ahead.take() {
                        let _ = plugin.net_close(stream);
                    }
                    out.link(Link::Closed);
                    return false;
                }
                Err(TryRecvError::Disconnected) => return false,
                _ => {}
            }
        }
        let opened = match ahead.take() {
            Some(stream) => Ok(stream),
            None => plugin.net_open(NetKind::Tcp, HOST, port),
        };
        let mut denied = false;
        let ended = match opened {
            Ok((stream, rx)) => {
                let ended = session(plugin, out, (stream, rx), port, &mut denied);
                let _ = plugin.net_close(stream);
                ended
            }
            Err(e) if out.refused(&e) => {
                out.cant_connect(plugin, last_error);
                return false;
            }
            Err(e) => Ended::said(format!("OBS isn't reachable on port {port}: {e}"), false),
        };
        out.show(plugin, false, &Status::default());
        // Hideout closes a connection that is no longer allowed. So after a lost connection,
        // one is asked for before the tile says why (#1534).
        if ended.cut && out.hideout() && lock(&out.face).obs_open != Some(false) {
            match plugin.net_open(NetKind::Tcp, HOST, port) {
                Err(e) if out.refused(&e) => {
                    out.cant_connect(plugin, last_error);
                    return false;
                }
                // A working link reconnects at once, and that connection says where it stands.
                Ok(next) if ended.got_status => *ahead = Some(next),
                Ok((stream, _)) => {
                    let _ = plugin.net_close(stream);
                }
                Err(_) => {}
            }
        }
        let link = module_ui::link_after(Err(&ended.why), denied);
        // Not "OBS refused the password": it was never read.
        let why = match link {
            Link::NotAllowed => module_ui::NOT_ALLOWED_LOG,
            _ => &ended.why,
        };
        log_once(why, last_error);
        if ahead.is_none() {
            out.link(link);
        }
        if ended.got_status {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod port_tests {
    use super::*;

    /// With `--port 4460`, which Hideout can't allow, a refused connection says to go back to
    /// 4455; the other steps name 4460.
    #[test]
    fn the_copy_names_the_port_given() {
        let args: Vec<String> = ["--port", "4460"].map(String::from).to_vec();
        let port = port_of(&args);
        assert_eq!(port, 4460);
        assert_eq!(port_of(&[]), 4455);
        let refused = module_ui::panels(&Link::CantConnect, port);
        assert_eq!(
            refused[0]["tree"]["children"][1]["props"]["text"],
            "Port 4460 can't be allowed. Use port 4455"
        );
        let page = refused[1].to_string();
        assert!(
            !page.contains("Tick “Connect to 127.0.0.1 on port 4460”"),
            "{page}"
        );
        assert!(page.contains("Set Server Port to 4455."), "{page}");
        for link in [Link::Unreachable, Link::NeedsPassword] {
            let page = module_ui::panels(&link, port)[1].to_string();
            assert!(page.contains("Set Server Port to 4460."), "{page}");
            assert!(!page.contains("4455"), "{page}");
        }
        assert!(module_ui::cant_connect_log(port).contains("on port 4460"));
    }
}
