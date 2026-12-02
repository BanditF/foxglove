//! OpenRGB (E1.31), a Foxglove plugin: OpenRGB, or any sACN/E1.31 sender, colours every
//! keyboard's lights. Point an OpenRGB E1.31 device at 127.0.0.1, universe 1, and its colour
//! becomes the keyboards' underglow colour (the average of the LEDs it sends).
//!
//! - Receives on 127.0.0.1:5568 (UDP) only, through Foxglove (`net.listen:udp:127.0.0.1:5568`),
//!   so the plugin itself runs sandboxed, without any network of its own.
//! - Holds each keyboard's lights with a low-priority lease while a stream runs (#73), so
//!   notifications win; the leased colour changes only when the colour does, at most
//!   `--max-hz` times a second.
//! - When the sender stops (stream terminated, or 2.5 s without data, E1.31's loss timeout),
//!   or the plugin stops, the leases end and Foxglove gives the lights back as they were.
//! - When Hideout doesn't let it listen, at start or after it stopped listening for the app,
//!   the lights go back and the tile and page say how to allow it. The app stays running (#1534),
//!   and after an Allow the page's "Try again" listens once more (#1558).
//!
//! Options (in `plugin.toml`'s `run`): `--universe N` (1), `--start-channel N` (1), `--leds N`
//! (every LED sent), `--max-hz N` (10). `--send-test R G B [--seq N] [--stop]` sends one frame
//! to the plugin and exits, for testing without OpenRGB.

mod e131;
#[cfg(test)]
mod host_test;
mod module_ui;

use std::collections::HashMap;
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use foxglove_plugin::ui::{Panels, UiIn};
use foxglove_plugin::{Hsb, Lease, LeasePriority, NetEvent, Plugin, PluginError};
use foxglove_plugin_api::rpc::code::DENIED;

/// E1.31 6.7.1: a stream is lost after 2.5 s without data.
const LOSS_TIMEOUT: Duration = Duration::from_millis(2500);

struct Options {
    universe: u16,
    start_channel: usize,
    leds: Option<usize>,
    max_hz: u32,
    /// The UDP port (5568, E1.31's); tests use a free one of their own.
    port: u16,
}

fn options(args: &[String]) -> Options {
    let num = |flag: &str| -> Option<u64> {
        args.windows(2)
            .find(|w| w[0] == flag)
            .and_then(|w| w[1].parse().ok())
    };
    Options {
        universe: num("--universe").map_or(1, |n| n as u16),
        start_channel: num("--start-channel").map_or(1, |n| (n as usize).max(1)),
        leds: num("--leds").map(|n| n as usize),
        max_hz: num("--max-hz").map_or(10, |n| (n as u32).clamp(1, 30)),
        port: num("--port")
            .and_then(|n| u16::try_from(n).ok())
            .filter(|p| *p != 0)
            .unwrap_or(e131::PORT),
    }
}

/// The average colour of the RGB triples from `start_channel` (1-based), `leds` of them or
/// all there are; `None` with no whole LED.
fn average(channels: &[u8], start_channel: usize, leds: Option<usize>) -> Option<(u8, u8, u8)> {
    let rgb = channels.get(start_channel - 1..)?;
    let n = leds.map_or(rgb.len() / 3, |l| l.min(rgb.len() / 3));
    if n == 0 {
        return None;
    }
    let sum = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .take(n)
        .fold([0u32; 3], |s, c| {
            [
                s[0] + u32::from(c[0]),
                s[1] + u32::from(c[1]),
                s[2] + u32::from(c[2]),
            ]
        });
    let avg = |v: u32| (v / n as u32) as u8;
    Some((avg(sum[0]), avg(sum[1]), avg(sum[2])))
}

/// RGB to the device layer's HSB (hue 0-359, saturation and brightness 0-100).
fn hsb((r, g, b): (u8, u8, u8)) -> Hsb {
    let (r, g, b) = (
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
    );
    let max = r.max(g).max(b);
    let delta = max - r.min(g).min(b);
    let hue = if delta == 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    let saturation = if max == 0.0 { 0.0 } else { delta / max };
    Hsb {
        hue: (hue.round() as u16) % 360,
        saturation: (saturation * 100.0).round() as u8,
        brightness: (max * 100.0).round() as u8,
    }
}

/// The keyboards with lights, each held with a low-priority lease in `color` (#73): a
/// notification (mic muted, a focus timer) outranks the sync, and when the stream ends, or the
/// plugin stops or crashes, Foxglove gives the lights back as they were.
fn take_over(plugin: &Arc<Plugin>, color: Hsb) -> Vec<Lease> {
    plugin
        .devices()
        .unwrap_or_default()
        .into_iter()
        .filter(|d| d.connected && d.caps.iter().any(|c| c == "lighting"))
        .filter_map(|d| {
            plugin
                .lease(&d.id, color, LeasePriority::Low)
                .map_err(|e| eprintln!("openrgb-e131: lighting: {e}"))
                .ok()
        })
        .collect()
}

/// What wakes the loop: a datagram (or the listen ending), or one of Hideout's panel messages.
enum Wake {
    Net(NetEvent),
    /// Foxglove's side of the listen is gone.
    NetGone,
    Ui(UiIn),
    /// No more panel messages: Foxglove is gone.
    UiGone,
}

/// Forwards one listen's frames into the queue. Nothing comes after the word that it closed, so
/// a later listen's frames can share the queue.
fn forward_frames(frames: Receiver<NetEvent>, wake: Sender<Wake>) {
    std::thread::spawn(move || {
        for e in frames {
            let closed = matches!(e, NetEvent::Closed(_));
            if wake.send(Wake::Net(e)).is_err() || closed {
                return;
            }
        }
        let _ = wake.send(Wake::NetGone);
    });
}

/// Forwards Hideout's panel messages into the queue.
fn forward_ui(ui: Receiver<UiIn>, wake: Sender<Wake>) {
    std::thread::spawn(move || {
        if ui.into_iter().all(|m| wake.send(Wake::Ui(m)).is_ok()) {
            let _ = wake.send(Wake::UiGone);
        }
    });
}

/// Which of Hideout's panels are on screen, from a `ui.visibility` notice.
fn note_visible(visible: &mut HashMap<String, bool>, m: &UiIn) {
    if let Some(v) = m.visible() {
        visible.insert(m.panel().to_string(), v);
    }
}

/// Whether Hideout refused `e`'s listen: this app isn't allowed to.
fn refused(e: &PluginError) -> bool {
    matches!(e, PluginError::Api(e) if e.code == DENIED)
}

/// Listens on `port` through Foxglove: localhost only, so other machines can't drive the
/// lights. While it can't, the tile and page say why and the app waits for "Try again" (contract
/// §7.7, #1558). `Err`: nothing to wait for, with what [`run`] returns.
fn listen(
    plugin: &Plugin,
    port: u16,
    panels: &mut Panels,
    wake: Option<&Receiver<Wake>>,
    visible: &mut HashMap<String, bool>,
) -> Result<Receiver<NetEvent>, bool> {
    // The "Try again" to answer, and whether Hideout had refused the listen before it.
    let mut pressed = None;
    loop {
        let e = match plugin.listen_udp(port) {
            Ok(frames) => {
                if let Some((id, _)) = &pressed {
                    let _ = plugin.reply(id, Ok(()));
                }
                return Ok(frames);
            }
            Err(e) => e,
        };
        let denied = refused(&e);
        panels.show(module_ui::panels(&match denied {
            true => module_ui::Feed::CantListen { port },
            false => module_ui::Feed::PortBusy { port },
        }));
        if let Some((id, was_denied)) = pressed.take() {
            // Still not allowed: said as the answer, with the page unchanged.
            let answer = match denied && was_denied {
                true => Err(module_ui::still_cant_listen(port)),
                false => Ok(()),
            };
            let _ = plugin.reply(&id, answer);
        }
        // Neither is a crash (contract §7.7): Hideout shows it and the plugin waits. Foxglove
        // has no panel for it, so there the plugin stops.
        let (true, Some(wake)) = (panels.on(), wake) else {
            eprintln!("openrgb-e131: can't listen on 127.0.0.1:{port}: {e}");
            return Err(false);
        };
        match denied {
            true => eprintln!("openrgb-e131: {}", module_ui::cant_listen_log(port)),
            false => eprintln!("openrgb-e131: can't listen on 127.0.0.1:{port}: {e}"),
        }
        loop {
            match wake.recv() {
                Ok(Wake::Ui(m)) => {
                    note_visible(visible, &m);
                    let Some(id) = &m.id else { continue };
                    if m.node() == module_ui::RETRY {
                        pressed = Some((id.clone(), denied));
                        break;
                    }
                    let _ = plugin.reply(id, Ok(()));
                }
                // What an ended listen left behind.
                Ok(Wake::Net(_) | Wake::NetGone) => {}
                Ok(Wake::UiGone) | Err(_) => return Err(true),
            }
        }
    }
}

fn send_test(args: &[String], universe: u16, port: u16) -> std::io::Result<()> {
    let at = args.iter().position(|a| a == "--send-test").unwrap_or(0);
    let v: Vec<u8> = args[at + 1..]
        .iter()
        .take(3)
        .filter_map(|a| a.parse().ok())
        .collect();
    let [r, g, b] = v[..] else {
        eprintln!("openrgb-e131: --send-test R G B");
        std::process::exit(2);
    };
    // --seq N numbers the frame (a repeat of the last number counts as stale); --stop marks it
    // the stream's end.
    let seq = args
        .windows(2)
        .find(|w| w[0] == "--seq")
        .and_then(|w| w[1].parse().ok())
        .unwrap_or(1);
    let options = if args.iter().any(|a| a == "--stop") {
        0x40
    } else {
        0
    };
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let frame: Vec<u8> = [r, g, b].repeat(8);
    // Each test sender is its own source, as separate senders are in E1.31.
    let mut cid = *b"foxglove-test-00";
    let unique = std::process::id()
        ^ std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
    cid[12..].copy_from_slice(&unique.to_be_bytes());
    socket.send_to(
        &e131::build(cid, universe, seq, options, &frame),
        (Ipv4Addr::LOCALHOST, port),
    )?;
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opts = options(&args);
    if args.iter().any(|a| a == "--send-test") {
        if let Err(e) = send_test(&args, opts.universe, opts.port) {
            eprintln!("openrgb-e131: {e}");
            std::process::exit(1);
        }
        return;
    }
    let plugin = match Plugin::connect("openrgb-e131", env!("CARGO_PKG_VERSION")) {
        Ok(plugin) => plugin,
        Err(e) => {
            eprintln!("openrgb-e131: can't reach Foxglove: {e}");
            std::process::exit(1);
        }
    };
    if !run(plugin, &opts) {
        std::process::exit(1);
    }
}

/// The app, until the host goes away or stops listening for it. False when it never listened
/// and the host has no panels to say why.
fn run(plugin: Arc<Plugin>, opts: &Options) -> bool {
    // Hideout's tile and page (Foxglove refuses them once and they stay off).
    let mut panels = Panels::new(plugin.clone());
    let (tx, wake) = mpsc::channel();
    let ui = plugin.ui_inbox();
    let has_ui = ui.is_some();
    if let Some(ui) = ui {
        forward_ui(ui, tx.clone());
    }
    let mut ever = false;
    // Since when nothing came, for the quiet caption ("Last colours 3 min ago").
    let mut quiet_since: Option<Instant> = None;
    // Hideout's panels on screen (`ui.visibility`): the caption's age moves only while one is.
    let mut visible = HashMap::new();
    let waiting = |ever: bool, since: Option<Instant>| module_ui::Feed::Waiting {
        ever,
        ago: since.map(|t| t.elapsed()),
    };
    let period = Duration::from_millis(1000 / u64::from(opts.max_hz));
    // One round per listen: a refused one comes back here once it is allowed.
    loop {
        let waits = has_ui.then_some(&wake);
        match listen(&plugin, opts.port, &mut panels, waits, &mut visible) {
            Ok(frames) => forward_frames(frames, tx.clone()),
            Err(done) => return done,
        }
        panels.show(module_ui::panels(&waiting(ever, quiet_since)));
        // The last sequence number per sender (E1.31 numbers frames per source).
        let mut last_seq: Option<([u8; 16], u8)> = None;
        // Held while a stream runs; dropping them gives the lights back.
        let mut leases: Option<Vec<Lease>> = None;
        let mut last_data = Instant::now();
        let mut wanted: Option<Hsb> = None;
        let mut sent: Option<Hsb> = None;
        let mut next_send = Instant::now();
        'follow: loop {
            // Foxglove gone (stopped, or killed): don't linger.
            if plugin.is_closed() {
                return true;
            }
            let mut stop = false;
            // Idle: block until a frame or a panel message comes (#281). Showing: wake also when
            // the stream counts as lost, or when a held-back colour may go out. Quiet with a panel
            // on screen: wake when the caption's age next reads differently (one-shot deadlines).
            let deadline = if leases.is_some() {
                let lost = last_data + LOSS_TIMEOUT;
                Some(if wanted.is_some() && wanted != sent {
                    lost.min(next_send)
                } else {
                    lost
                })
            } else {
                quiet_since
                    .filter(|_| ever && visible.values().any(|v| *v))
                    .map(|t| Instant::now() + module_ui::next_change(t.elapsed()))
            };
            let event = match deadline {
                Some(at) => wake.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => wake.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            let received = match event {
                Ok(Wake::Net(NetEvent::Data(bytes, from))) => {
                    Some((bytes, from.unwrap_or_default()))
                }
                // Foxglove stopped listening, or went away.
                Ok(Wake::Net(NetEvent::Closed(why))) => {
                    // The lights go back before anything else.
                    if leases.take().is_some() {
                        quiet_since = Some(last_data);
                    }
                    // Hideout stops listening for an app that may no longer listen, so one more
                    // listen says whether that is why (#1534).
                    // A host that has gone is asked nothing.
                    let ask = panels.on() && !plugin.is_closed();
                    if ask && plugin.listen_udp(opts.port).is_err_and(|e| refused(&e)) {
                        break 'follow;
                    }
                    eprintln!("openrgb-e131: Foxglove stopped listening: {why}");
                    return true;
                }
                Ok(Wake::NetGone | Wake::UiGone) | Err(RecvTimeoutError::Disconnected) => {
                    return true
                }
                Ok(Wake::Ui(m)) => {
                    note_visible(&mut visible, &m);
                    if let Some(id) = &m.id {
                        // A press on a page that has since changed.
                        let _ = plugin.reply(id, Ok(()));
                    }
                    None
                }
                Err(RecvTimeoutError::Timeout) => None,
            };
            if leases.is_none() && received.is_none() {
                // Quiet: the caption shows the age now (a no-op when it reads the same).
                panels.show(module_ui::panels(&waiting(ever, quiet_since)));
            }
            if let Some((buf, from)) = received {
                if let Some(p) =
                    e131::parse(&buf).filter(|p| p.universe == opts.universe && !p.preview)
                {
                    if last_seq
                        .is_some_and(|(cid, last)| cid == p.cid && e131::is_stale(last, p.sequence))
                        && !p.terminated
                    {
                        continue;
                    }
                    last_seq = Some((p.cid, p.sequence));
                    last_data = Instant::now();
                    if p.terminated {
                        stop = true;
                    } else if let Some(rgb) = average(p.channels, opts.start_channel, opts.leds) {
                        let color = hsb(rgb);
                        if leases.is_none() {
                            eprintln!("openrgb-e131: first frame from {from} (universe {}): taking the lights", p.universe);
                            leases = Some(take_over(&plugin, color));
                            ever = true;
                            quiet_since = None;
                            panels.show(module_ui::panels(&module_ui::Feed::Following));
                            sent = Some(color);
                            next_send = Instant::now() + period;
                        }
                        wanted = Some(color);
                    }
                }
            }
            let now = Instant::now();
            if leases.is_some() && (stop || now.duration_since(last_data) > LOSS_TIMEOUT) {
                // The leases end; Foxglove puts the lights back (and confirms them).
                (leases, wanted, sent, last_seq) = (None, None, None, None);
                quiet_since = Some(last_data);
                panels.show(module_ui::panels(&waiting(ever, quiet_since)));
                continue;
            }
            if let (Some(held), Some(color)) = (&leases, wanted) {
                if sent != Some(color) && now >= next_send {
                    for lease in held {
                        if let Err(e) = lease.set(color) {
                            eprintln!("openrgb-e131: lighting: {e}");
                        }
                    }
                    sent = Some(color);
                    next_send = now + period;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn averages_the_chosen_leds() {
        let ch = [255, 0, 0, 0, 0, 255, 9, 9, 9];
        assert_eq!(average(&ch, 1, Some(2)), Some((127, 0, 127)));
        assert_eq!(average(&ch, 4, None), Some((4, 4, 132)));
        assert_eq!(average(&ch, 8, None), None);
        assert_eq!(average(&ch, 20, None), None);
    }

    #[test]
    fn rgb_to_hsb() {
        assert_eq!(
            hsb((255, 0, 0)),
            Hsb {
                hue: 0,
                saturation: 100,
                brightness: 100
            }
        );
        assert_eq!(
            hsb((0, 255, 0)),
            Hsb {
                hue: 120,
                saturation: 100,
                brightness: 100
            }
        );
        assert_eq!(
            hsb((0, 0, 128)),
            Hsb {
                hue: 240,
                saturation: 100,
                brightness: 50
            }
        );
        assert_eq!(
            hsb((255, 0, 255)),
            Hsb {
                hue: 300,
                saturation: 100,
                brightness: 100
            }
        );
        assert_eq!(
            hsb((0, 0, 0)),
            Hsb {
                hue: 0,
                saturation: 0,
                brightness: 0
            }
        );
        assert_eq!(hsb((255, 255, 255)).saturation, 0);
    }

    #[test]
    fn options_parse_and_clamp() {
        let a: Vec<String> = ["--universe", "4", "--start-channel", "0", "--max-hz", "99"]
            .map(String::from)
            .to_vec();
        let o = options(&a);
        assert_eq!(
            (o.universe, o.start_channel, o.leds, o.max_hz),
            (4, 1, None, 30)
        );
    }
}
