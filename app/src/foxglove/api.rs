//! The local API on the named pipe (#69, docs/local-api.md): outside tools and foxglove-cli
//! reach the app's facts and devices. The listener sleeps in the kernel until a client
//! connects; each client gets its own thread.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use foxglove_devices::{Caps, Device as _};
use foxglove_plugin_api::methods::{self, ClientInfo};
use foxglove_plugin_api::permission::Permission;
use foxglove_plugin_api::rpc::{code, Error};
use foxglove_plugin_host::{Approve, Client, Context, Denial, Devices, Limits};
use serde_json::{json, Value};

use super::outside_apps::{self, Apps, Peer, Refusal};
use super::pipe_run::PipeRun;
use super::wallpaper_leases::{Ended, Fail};
use super::wallpaper_sync;

/// Starts the pipe listener (Windows; `FOXGLOVE_DISABLE=api` leaves it out).
pub fn start() {
    if super::repaint_trace::disabled("api") {
        return;
    }
    // The hub's module (`--module`, #1143 P5) serves no `foxglove-<user>` pipe: the hub owns
    // that alias (contract §8.6). The restore of a reconnecting keyboard's lights is a device
    // duty and stays; the v1 methods come through the router in P6.
    if super::hub_link::module_mode() {
        restore_on_connect();
        return;
    }
    // Who is on the pipe name, for the log only (#1143 P4): no behaviour changes.
    #[cfg(windows)]
    super::one_owner::check();
    restore_on_connect();
    // Normal or lab (#1449): decided once, here, from how this process was started, and said
    // in the log when it is a lab run. Nothing a client sends changes it.
    #[cfg(windows)]
    let run = super::pipe_run::at_start();
    // Supervised (#587): a restart opens the pipe again.
    #[cfg(windows)]
    let _ = super::services::spawn_supervised("api-pipe", move || {
        // A lab or test run serves only a name of its own, never the user's (#1528).
        let lab = super::lab_run::lab_run();
        let result = foxglove_plugin_host::pipe::listen(lab, move || context(run));
        match result {
            Err(e) if e.to_string() == foxglove_plugin_host::pipe::NOT_OWN_NAME => {
                eprintln!("{}", super::lab_run::PIPE_REFUSED)
            }
            Err(e) => eprintln!("Foxglove API: the pipe isn't available: {e}"),
            Ok(()) => {}
        }
    });
}

/// A keyboard (re)connecting gets back lights whose restore didn't take (#293): the retry is
/// started by the connection and stopped by the readback.
fn restore_on_connect() {
    let events = super::services::First::new(super::devices::bus().subscribe(false));
    let _ = super::services::spawn_supervised("lease-restore", move || {
        let events = events.take_or(|| super::devices::bus().subscribe(false));
        for e in events {
            if e.event != foxglove_devices::DeviceEvent::Connected {
                continue;
            }
            let device = e.device.to_string();
            // The lights' owner is unknown until the keyboard says again (#491).
            super::lights_owner::device_connected(&device);
            super::lighting_leases::with(|a| {
                let shown = with_device(&device, |d| {
                    let light = d.lighting().ok_or_else(unsupported)?;
                    a.connected(&device, light).map_err(device_error)
                });
                if let Err(e) = shown {
                    eprintln!("Foxglove: giving back {device}'s lights: {}", e.message);
                }
            });
            // Outside the arbiter's lock: a scene sends its effect again (#542).
            super::scene_run::keyboard_connected();
        }
    });
}

/// What one connection of the pipe is served with.
#[cfg_attr(not(windows), allow(dead_code))]
fn context(run: PipeRun) -> Context {
    let (approve, denial) = approval(run, outside_apps::apps().clone(), outside_apps::ThisPeer);
    Context {
        facts: super::devices::bus().facts().clone(),
        devices: Arc::new(AppDevices),
        client: Client::Tool(approve),
        app_version: env!("CARGO_PKG_VERSION").into(),
        limits: Limits::default(),
        denial,
    }
}

/// What a tool is granted when it connects, and how the calls it is then refused are worded.
/// `pipe_run::grant` decides, by the run (normal or lab, #1449) and never by anything the client
/// says about itself. A normal run gives the free permissions; one of the ask class only when the
/// user allowed that app file in Settings, Other apps on this PC ([`outside_apps`]: otherwise it
/// is left out and the app waits there for an answer); and never one of the never class (key
/// events, raw HID, any network, files, `secrets`). A lab run of a lab build gets `pipe_run`'s
/// lab rule instead (the free permissions and its list) and asks nobody. A lab run is a test
/// convenience, not a protection: anyone who can start a lab build can have a lab run. The pipe
/// admits this user only, not remote clients and not their low-integrity (sandboxed) processes
/// (`plugin-host` pipe tests).
#[cfg_attr(not(windows), allow(dead_code))]
fn approval(
    run: PipeRun,
    apps: Arc<Apps>,
    peer: impl Peer + Send + Sync + 'static,
) -> (Approve, Option<Denial>) {
    // A build without the lab rule treats every run as a normal one.
    if cfg!(feature = "lab-hooks") && run == PipeRun::Lab {
        let approve: Approve = Arc::new(move |_: &ClientInfo, asked: &[Permission]| {
            super::pipe_run::grant(run, asked, &[])
        });
        return (approve, None);
    }
    // What this connection asked for and was left out, for the words of its refusals.
    let refusal: Arc<Mutex<Option<Refusal>>> = Arc::default();
    let left_out = refusal.clone();
    let approve: Approve = Arc::new(move |client: &ClientInfo, asked: &[Permission]| {
        let answer = apps.answer(&client.name, asked, &peer);
        *left_out.lock().unwrap_or_else(|e| e.into_inner()) = answer.refusal;
        super::pipe_run::grant(run, asked, &answer.allowed)
    });
    let denial: Denial = Arc::new(move |need: &Permission| {
        let refusal = refusal.lock().unwrap_or_else(|e| e.into_inner());
        outside_apps::words(refusal.as_ref(), need)
    });
    (approve, Some(denial))
}

fn caps(c: Caps) -> Vec<String> {
    [
        (Caps::KEYMAP, "keymap"),
        (Caps::LAYERS, "layers"),
        (Caps::KEY_EVENTS, "key_events"),
        (Caps::BEHAVIORS, "behaviors"),
        (Caps::LIGHTING, "lighting"),
        (Caps::COLOR_IN, "color_in"),
        (Caps::SCREENS, "screens"),
        (Caps::POWER, "power"),
        (Caps::SETTINGS, "settings"),
    ]
    .into_iter()
    .filter(|(cap, _)| c.contains(*cap))
    .map(|(_, name)| name.to_string())
    .collect()
}

pub(crate) struct AppDevices;

fn params<T: serde::de::DeserializeOwned>(p: Value) -> Result<T, Error> {
    serde_json::from_value(p).map_err(|e| Error {
        code: code::INVALID_PARAMS,
        message: e.to_string(),
        data: None,
    })
}

/// The longest `reason` of a `wallpaper-engine.pause`.
const WALLPAPER_REASON_MAX: usize = 64;

/// A character a `reason` may not hold (#1142): it is shown to the user next to the holder's
/// name, so nothing that starts a new line, reorders the text around it (bidi overrides and
/// isolates, direction marks) or hides in it (zero-width characters) can make it read as
/// another line or another app's name. The same set a module's name drops
/// (`hideout_contract::module` `hidden_in_name`, §4.1), plus line and paragraph separators.
fn spoofing_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{2069}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{E0000}'..='\u{E007F}'
        )
}

/// A lease call that failed, as the API says it (#1120): 1 not installed, 2 not running, 6 the
/// command failed or timed out, -32602 not a lease of this connection, 8 too many leases.
fn wallpaper_error(e: Fail) -> Error {
    let (code, message) = match e {
        Fail::NotInstalled => (code::UNSUPPORTED, "Wallpaper Engine isn't installed".into()),
        Fail::NotRunning => (code::DISCONNECTED, "Wallpaper Engine isn't running".into()),
        Fail::Command(m) => (code::BACKEND, m),
        Fail::Unknown => (
            code::INVALID_PARAMS,
            "not a lease of this connection".into(),
        ),
        Fail::TooMany => (
            code::RATE_LIMITED,
            "too many pause leases on this connection".into(),
        ),
    };
    Error {
        code,
        message,
        data: None,
    }
}

/// What the `wallpaper-engine.*` calls run on (#1120): the wallpaper sync worker
/// ([`LiveWallpaper`]), or a lease table over a fake Wallpaper Engine in tests.
pub(crate) trait WallpaperControl {
    fn pause(&self, conn: u64, reason: &str) -> Result<(String, bool), Fail>;
    fn release(&self, conn: u64, lease: String) -> Result<Ended, Fail>;
    /// Running, live leases, paused by a lease.
    fn status(&self) -> (bool, u32, bool);
}

/// The app's own: the wallpaper sync worker, the only sender of Wallpaper Engine's commands.
pub(crate) struct LiveWallpaper;

impl WallpaperControl for LiveWallpaper {
    fn pause(&self, conn: u64, reason: &str) -> Result<(String, bool), Fail> {
        wallpaper_sync::pause(conn, &client_name_of(conn), reason)
    }
    fn release(&self, conn: u64, lease: String) -> Result<Ended, Fail> {
        wallpaper_sync::release(conn, lease)
    }
    fn status(&self) -> (bool, u32, bool) {
        wallpaper_sync::status()
    }
}

/// One `wallpaper-engine.*` call of connection `conn` (the hub's calls all come as
/// `hub_link::ROUTED_CONN`; the router keeps their callers apart, contract section 8.5).
pub(crate) fn wallpaper_call(
    we: &dyn WallpaperControl,
    conn: u64,
    method: &str,
    params: Value,
) -> Result<Value, Error> {
    match method {
        "wallpaper-engine.pause" => {
            let p: methods::WallpaperPauseParams = parse_params(params)?;
            if p.reason.chars().count() > WALLPAPER_REASON_MAX {
                return Err(Error {
                    code: code::INVALID_PARAMS,
                    message: format!("reason is longer than {WALLPAPER_REASON_MAX} characters"),
                    data: None,
                });
            }
            if p.reason.chars().any(spoofing_char) {
                return Err(Error {
                    code: code::INVALID_PARAMS,
                    message: "reason has a control or direction character".into(),
                    data: None,
                });
            }
            let (lease, paused) = we.pause(conn, &p.reason).map_err(wallpaper_error)?;
            Ok(json!(methods::WallpaperPaused { lease, paused }))
        }
        "wallpaper-engine.release" => {
            let p: methods::WallpaperReleaseParams = parse_params(params)?;
            let ended = we.release(conn, p.lease).map_err(wallpaper_error)?;
            Ok(json!(methods::WallpaperReleased {
                played: ended.played,
                why: ended.why.map(str::to_string),
            }))
        }
        "wallpaper-engine.status" => {
            let (running, leases, paused_by_lease) = we.status();
            Ok(json!(methods::WallpaperStatus {
                running,
                owner: "foxglove".into(),
                leases,
                paused_by_lease,
            }))
        }
        _ => Err(Error {
            code: code::METHOD_NOT_FOUND,
            message: format!("no method {method}"),
            data: None,
        }),
    }
}

/// [`params`] where a call has an argument of that name.
fn parse_params<T: serde::de::DeserializeOwned>(p: Value) -> Result<T, Error> {
    params(p)
}

fn unsupported() -> Error {
    Error {
        code: code::UNSUPPORTED,
        message: "this device has no lighting".into(),
        data: None,
    }
}

fn device_error(e: foxglove_devices::DeviceError) -> Error {
    let code = match e {
        foxglove_devices::DeviceError::Unsupported => code::UNSUPPORTED,
        foxglove_devices::DeviceError::Disconnected => code::DISCONNECTED,
        foxglove_devices::DeviceError::Busy(_) => code::BUSY,
        foxglove_devices::DeviceError::Timeout => code::TIMEOUT,
        foxglove_devices::DeviceError::Denied(_) => code::DENIED,
        foxglove_devices::DeviceError::Backend(_) => code::BACKEND,
    };
    Error {
        code,
        message: super::devices::describe(&e),
        data: None,
    }
}

/// The host-link keyboard, found now if nothing has looked for it yet: plugins and tools must
/// see it without the Keyboard panel or another feature having connected first. API calls run
/// on their connection's own thread, so the discovery can wait there.
fn keyboard() -> Option<std::sync::Arc<foxglove_link::devices::FoxgloveLinkDevice>> {
    super::devices::device()
}

/// Ends the leases `ends` picks and shows what's next on each device they held.
pub(crate) fn end_leases(ends: impl Fn(&super::lighting_leases::Lease) -> bool) {
    super::lighting_leases::with(|a| {
        for device in a.end(ends) {
            let shown = with_device(&device, |d| {
                let light = d.lighting().ok_or_else(unsupported)?;
                a.apply(&device, light).map_err(device_error)
            });
            if let Err(e) = shown {
                eprintln!("Foxglove: giving back {device}'s lights: {}", e.message);
            }
        }
    });
}

/// Foxglove paused or resumed (#404): leased lights go back to the keyboard's own, or the
/// winning lease shows again. On its own thread, since giving lights back waits for both
/// halves. It takes the pause state when it runs, so a quick pause and resume ends resumed.
pub fn pause_leases() {
    super::services::spawn_named("lease-pause", || {
        super::lighting_leases::with(|a| {
            for device in a.set_paused(super::pause::paused()) {
                let shown = with_device(&device, |d| {
                    let light = d.lighting().ok_or_else(unsupported)?;
                    a.apply(&device, light).map_err(device_error)
                });
                if let Err(e) = shown {
                    eprintln!(
                        "Foxglove: {device}'s lights on pause or resume: {}",
                        e.message
                    );
                }
            }
        });
    });
}

/// A write refused because Foxglove is paused (#404).
/// A scene call's refusal, in the words the CLI prints after `scene <verb>:`.
fn app_err(message: String) -> Error {
    Error {
        code: code::BUSY,
        message,
        data: None,
    }
}

fn paused_error() -> Error {
    Error {
        code: code::BUSY,
        message: super::pause::REFUSED.into(),
        data: None,
    }
}

/// `health.read` (#705, API 1.11): reads the keyboard's self-report now (both halves; the right's
/// over the relay, up to 8 s) and answers with its rows and the features' (`health::all_rows`).
fn health_read(device: &str) -> Result<Value, Error> {
    use foxglove_devices::Device as _;
    if !keyboard().is_some_and(|k| k.info().id.to_string() == device) {
        return Err(Error {
            code: code::DISCONNECTED,
            message: format!("no keyboard {device} with Foxglove's host link"),
            data: None,
        });
    }
    let mut rows = super::health::read_now(super::health::Why::Asked).unwrap_or_default();
    rows.extend(super::health::feature_rows());
    Ok(json!(health_json(&rows)))
}

/// The rows in the API's words.
fn health_json(rows: &[super::health::HealthRow]) -> methods::Health {
    use super::health::Level;
    let level = |l: Level| match l {
        Level::Ok => methods::HealthLevel::Ok,
        Level::Warn => methods::HealthLevel::Warn,
        Level::Fail => methods::HealthLevel::Fail,
    };
    methods::Health {
        level: level(foxglove_link::health::worst(rows)),
        rows: rows
            .iter()
            .map(|r| methods::HealthRow {
                subsystem: r.subsystem.clone(),
                item: r.item.clone(),
                level: level(r.level),
                detail: r.detail.clone(),
                code: r.code.map(|c| c.id().to_string()),
            })
            .collect(),
        codes: foxglove_link::diag::report_lines(),
    }
}

/// `lights.page` (#674): what the Lights page's Keyboard card shows for the host-link keyboard,
/// from a fresh RGB_STATE read, through the page's own view-model (`lights_page::Model`).
fn lights_page(device: &str) -> Result<Value, Error> {
    use foxglove_devices::Device as _;
    if !keyboard().is_some_and(|k| k.info().id.to_string() == device) {
        return Err(Error {
            code: code::DISCONNECTED,
            message: format!("no device {device} on the Lights page"),
            data: None,
        });
    }
    let state = super::keyboard_settings::read_rgb_state_now();
    Ok(json!(page_json(&super::lights_page::Model::new(
        &super::lights_page::live_view(state)
    ))))
}

/// The page's model in the API's words.
fn page_json(m: &super::lights_page::Model) -> methods::LightsPage {
    methods::LightsPage {
        effect: m.effect.map(String::from),
        colour_label: m.colour_label.into(),
        rainbow: m.rainbow,
        controls: methods::LightsPageControls {
            swatches: m.swatches,
            custom: m.swatches,
            hue: m.hue,
            sat: m.sat,
            brightness: m.brightness,
            speed: m.speed,
            accent: m.accent,
        },
        note: m.note.clone(),
    }
}

/// `scene.status` (API 1.16): the scene and the keyboard's lights, from the heal tracker's view.
fn scene_status() -> methods::SceneStatus {
    use foxglove_link::lights_owner::Owner;
    let v = super::lights_heal::view();
    let h = super::lamp_hold::now();
    let owner = super::lights_owner::lock(&super::lights_owner::shared()).owner();
    let name = super::scene_run::running().map(|(n, _)| n);
    let stopping = super::scenes_ui::stopping();
    let paused_for = if name.is_none() {
        None
    } else if super::pause::paused() {
        Some("Foxglove being paused".to_string())
    } else if super::away::away() {
        Some("you being away".to_string())
    } else if super::lamp_hold::paused() {
        Some("another app".to_string())
    } else {
        None
    };
    let held = h.usb.is_some() || h.ble.is_some();
    let keyboard = if name.is_none() || paused_for.is_some() || stopping {
        ""
    } else if !held {
        "none"
    } else if v.unpowered && v.lit == Some(false) {
        "off"
    } else if v.dark || v.lit == Some(false) {
        "dark"
    } else {
        "lit"
    };
    let (hand_backs, frames) = super::scene_run::keyboard_counts();
    let detail = held.then(|| {
        let over = match (h.usb.is_some(), h.ble.is_some()) {
            (true, true) => "USB and Bluetooth",
            (true, false) => "USB",
            _ => "Bluetooth",
        };
        let owner = owner.map_or("none".to_string(), |o: Owner| format!("{o:?}"));
        format!("held over {over}, owner {owner}, hand-backs {hand_backs}, frames sent {frames}")
    });
    let waiting = v.dark && !v.putting_back && !v.failed;
    methods::SceneStatus {
        state: match (&name, &paused_for) {
            (None, _) => "none",
            (Some(_), _) if stopping => "stopping",
            (Some(_), Some(_)) => "paused",
            _ => "running",
        }
        .into(),
        scene: name,
        paused_for,
        keyboard: keyboard.into(),
        off_reason: (keyboard == "off").then(|| "unpowered".to_string()),
        dark_since: v.dark_since.clone(),
        // Dark, waiting: when Foxglove puts them back; Not recovered: the next try.
        next_try: if waiting || v.failed {
            v.next_try.clone()
        } else {
            None
        },
        putting_back: v.putting_back,
        failed: v.failed,
        darks: v.darks,
        recovered: v.recovered,
        last_recovery: v.last_recovery,
        detail,
    }
}

/// `scene.repaint` (API 1.16): Repaint now, waiting (bounded 12 s, event-gated) for the result.
fn scene_repaint() -> Result<methods::SceneRepainted, String> {
    let st = scene_status();
    let Some(scene) = st.scene.clone() else {
        return Err("no scene is running".into());
    };
    if let Some(who) = &st.paused_for {
        return Err(format!(
            "the scene is paused for {who}; Foxglove doesn't draw over it"
        ));
    }
    if st.putting_back {
        return Err("already putting the lights back".into());
    }
    if st.state == "stopping" {
        return Err("the scene is stopping".into());
    }
    // Only a keyboard Foxglove already gave up on (not recovered) is repainted and waited for;
    // while it still waits (under 2 min) or lit, a plain repaint does no harm and no waiting.
    let lit = if st.keyboard == "dark" && st.failed {
        super::lights_heal::repaint_and_wait(Duration::from_secs(12))?
    } else {
        // Not dark: sending the colours again does no harm.
        super::scene_run::repaint_lamps();
        true
    };
    Ok(methods::SceneRepainted { scene, lit })
}

/// `scene.stop` (API 1.16): as the Scenes page's Stop; idempotent.
fn scene_stop() -> Result<methods::SceneStopped, String> {
    let scene = super::scene_run::running().map(|(n, _)| n);
    if scene.is_some() {
        super::scene_run::stop();
        if super::scene_run::running().is_some() {
            return Err("still stopping after 10 s".into());
        }
    }
    Ok(methods::SceneStopped { scene })
}

/// `scenes.page` (API 1.10, #618 batch H): the Scenes page's Presets card in the API's words.
fn scenes_page(card: &super::scenes_ui::PresetsCard) -> methods::ScenesPage {
    methods::ScenesPage {
        wallpapers: card
            .wallpapers
            .iter()
            .map(
                |(name, wallpaper, on_screen)| methods::ScenesPageWallpaper {
                    name: name.clone(),
                    wallpaper: wallpaper.clone(),
                    on_screen: *on_screen,
                },
            )
            .collect(),
        effects: card.effects.clone(),
        yours: card.yours.clone(),
    }
}

/// `lighting.set`'s writes, in order: on/off, colour, effect.
fn set_lighting(
    lighting: &dyn foxglove_devices::Lighting,
    p: &methods::SetLightingParams,
) -> Result<Value, Error> {
    if let Some(on) = p.on {
        lighting.set_on(on).map_err(device_error)?;
    }
    if let Some(c) = p.color {
        lighting
            .set_color(c.hue, c.saturation, c.brightness)
            .map_err(device_error)?;
    }
    if let Some(effect) = &p.effect {
        lighting
            .set_effect(foxglove_devices::Effect {
                id: effect.clone(),
                params: vec![],
            })
            .map_err(device_error)?;
    }
    Ok(json!({}))
}

/// How long a lighting write waits for the keyboard's lighting command to become known (#655).
const LIGHTING_KNOWN_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// The answer when the keymap still wasn't read after [`LIGHTING_KNOWN_WAIT`] (#655).
pub(crate) const LIGHTING_NOT_KNOWN: &str =
    "the keyboard's lighting isn't known yet (keymap not read)";

/// The host-link keyboard's lighting writes go once its keymap's lighting command (`&rgb_ug`)
/// is known (#633, #655): right after a start or a firmware change the keymap isn't read yet.
/// Other devices don't wait.
fn host_lighting_known(d: &dyn foxglove_devices::Device, method: &str) -> Result<(), Error> {
    if !keyboard().is_some_and(|k| k.info().id == d.info().id) {
        return Ok(());
    }
    lighting_known(
        super::devices::lighting_known(),
        LIGHTING_KNOWN_WAIT,
        method,
    )
}

/// Known: go. Absent: "not supported" at once. Unknown: waits on `known`'s condvar (woken by
/// the keymap read, `LightingKnown`) for at most `timeout`, then answers as above, or
/// [`LIGHTING_NOT_KNOWN`] when it is still unknown. One log line when it waited.
fn lighting_known(
    known: &super::devices::LightingKnown,
    timeout: std::time::Duration,
    method: &str,
) -> Result<(), Error> {
    use super::devices::Underglow;
    let verdict = |u: Underglow| match u {
        Underglow::Known(_) => Ok(()),
        Underglow::Absent => Err(device_error(foxglove_devices::DeviceError::Unsupported)),
        Underglow::Unknown => Err(Error {
            code: code::TIMEOUT,
            message: LIGHTING_NOT_KNOWN.into(),
            data: None,
        }),
    };
    let now = known.get();
    if now != Underglow::Unknown {
        return verdict(now);
    }
    let start = std::time::Instant::now();
    let now = known.wait_known(timeout);
    let how = match now {
        Underglow::Known(_) => "known",
        Underglow::Absent => "not supported by the keymap",
        Underglow::Unknown => "still not known: the keymap wasn't read",
    };
    eprintln!(
        "Foxglove API: {method} waited {} ms for the keyboard's lighting: {how}",
        start.elapsed().as_millis()
    );
    verdict(now)
}

/// Runs `f` on the device a call names: the host-link keyboard or an open VIA keyboard.
fn with_device<R>(
    id: &str,
    f: impl FnOnce(&dyn foxglove_devices::Device) -> Result<R, Error>,
) -> Result<R, Error> {
    if let Some(d) = keyboard().filter(|d| d.info().id.to_string() == id) {
        return f(d.as_ref());
    }
    let no_device = || {
        Err(Error {
            code: code::DISCONNECTED,
            message: format!("no device {id}"),
            data: None,
        })
    };
    if super::via_host::with_device(id, |_| ()).is_some() {
        return super::via_host::with_device(id, f).unwrap_or_else(no_device);
    }
    // The other lighting classes registered with the arbiter (LampArrays, catalog boards).
    super::lighting_sources::with_device(id, f).unwrap_or_else(no_device)
}

/// The name shown for a local caller that gave none.
pub(crate) const NAMELESS_CALLER: &str = "An app";

/// The longest name kept of a local caller (the hub's `HOLDER_NAME_MAX`).
const CLIENT_NAME_MAX: usize = 32;

/// A caller's own name made safe to show: no control, direction or hidden characters, at most
/// [`CLIENT_NAME_MAX`] characters (cut with an ellipsis), "An app" when nothing is left. The
/// name is the caller's word only: nothing vouches for it, and it is drawn as plain text.
pub(crate) fn clean_client_name(raw: &str) -> String {
    let kept: String = raw.chars().filter(|c| !spoofing_char(*c)).collect();
    let kept = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    if kept.is_empty() {
        return NAMELESS_CALLER.into();
    }
    if kept.chars().count() > CLIENT_NAME_MAX {
        let cut: String = kept.chars().take(CLIENT_NAME_MAX - 1).collect();
        return format!("{}\u{2026}", cut.trim_end());
    }
    kept
}

/// Each open local connection's cleaned name, by connection number (#1120 slice 1).
static CLIENT_NAMES: std::sync::Mutex<std::collections::BTreeMap<u64, String>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

fn client_name_of(conn: u64) -> String {
    CLIENT_NAMES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&conn)
        .cloned()
        .unwrap_or_else(|| NAMELESS_CALLER.into())
}

impl Devices for AppDevices {
    fn host_keyboard(&self) -> Option<String> {
        use foxglove_devices::Device as _;
        keyboard().map(|k| k.info().id.to_string())
    }

    fn hello(&self, conn: u64, client_name: &str) {
        CLIENT_NAMES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(conn, clean_client_name(client_name));
    }

    fn call_from(&self, conn: u64, method: &str, params: Value) -> Result<Value, Error> {
        use super::lighting_leases::{self as leases, Priority};
        match method {
            "lighting.lease" => {
                let p: methods::LeaseParams =
                    serde_json::from_value(params).map_err(|e| Error {
                        code: code::INVALID_PARAMS,
                        message: e.to_string(),
                        data: None,
                    })?;
                let priority = match p.priority {
                    methods::LeasePriority::Low => Priority::Low,
                    methods::LeasePriority::Normal => Priority::Normal,
                    methods::LeasePriority::High => Priority::High,
                };
                let lease = leases::Lease {
                    id: 0,
                    conn,
                    device: p.device.clone(),
                    priority,
                    hue: p.color.hue % 360,
                    sat: p.color.saturation.min(100),
                    brightness: p.color.brightness.min(100),
                    effect: p.effect.unwrap_or_else(|| "0".into()),
                };
                let id = with_device(&p.device, |d| {
                    let light = d.lighting().ok_or_else(unsupported)?;
                    // Before the arbiter's lock: the wait holds no one else up.
                    host_lighting_known(d, method)?;
                    leases::with(|a| a.add(lease, light)).map_err(device_error)
                })?;
                Ok(json!(methods::Lease { lease: id }))
            }
            "lighting.update" => {
                let p: methods::LeaseUpdate =
                    serde_json::from_value(params).map_err(|e| Error {
                        code: code::INVALID_PARAMS,
                        message: e.to_string(),
                        data: None,
                    })?;
                let effect = p.effect.unwrap_or_else(|| "0".into());
                let (hue, sat, brightness) = (
                    p.color.hue % 360,
                    p.color.saturation.min(100),
                    p.color.brightness.min(100),
                );
                leases::with(|a| {
                    let showing = a
                        .update(p.lease, conn, hue, sat, brightness, &effect)
                        .map_err(|e| Error {
                            code: code::INVALID_PARAMS,
                            message: e,
                            data: None,
                        })?;
                    match showing {
                        Some(device) => with_device(&device, |d| {
                            let light = d.lighting().ok_or_else(unsupported)?;
                            a.apply(&device, light).map_err(device_error)
                        }),
                        None => Ok(()),
                    }
                })?;
                Ok(json!({}))
            }
            "lighting.release" => {
                let p: methods::Lease = serde_json::from_value(params).map_err(|e| Error {
                    code: code::INVALID_PARAMS,
                    message: e.to_string(),
                    data: None,
                })?;
                end_leases(|l| l.id == p.lease && l.conn == conn);
                Ok(json!({}))
            }
            "wallpaper-engine.pause" | "wallpaper-engine.release" | "wallpaper-engine.status" => {
                wallpaper_call(&LiveWallpaper, conn, method, params)
            }
            "screens.panel_override" | "screens.info_override" => {
                use base64::Engine;
                let p: methods::PanelOverrideParams =
                    serde_json::from_value(params).map_err(|e| Error {
                        code: code::INVALID_PARAMS,
                        message: e.to_string(),
                        data: None,
                    })?;
                // API 1.4: a screen id must be an info screen Foxglove draws (the first one;
                // a second info screen isn't driven yet). No id: the first, as before.
                if let Some(id) = p.screen {
                    let screens = super::screen_roles::current().unwrap_or_default();
                    check_panel_screen(&screens, id).map_err(|message| Error {
                        code: code::INVALID_PARAMS,
                        message,
                        data: None,
                    })?;
                }
                let bits = base64::engine::general_purpose::STANDARD
                    .decode(&p.bitmap)
                    .map_err(|e| Error {
                        code: code::INVALID_PARAMS,
                        message: format!("bad base64: {e}"),
                        data: None,
                    })?;
                // 0: held until replaced, released or the connection closes.
                let ttl =
                    (p.ttl_ms > 0).then(|| std::time::Duration::from_millis(u64::from(p.ttl_ms)));
                super::screens::set_override(conn, p.width, p.height, bits, ttl).map_err(|e| {
                    Error {
                        code: code::INVALID_PARAMS,
                        message: e,
                        data: None,
                    }
                })?;
                Ok(json!({}))
            }
            "screens.panel_release" | "screens.info_release" => {
                super::screens::clear_override(conn);
                Ok(json!({}))
            }
            _ => self.call(method, params),
        }
    }

    fn closed(&self, conn: u64) {
        CLIENT_NAMES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&conn);
        end_leases(|l| l.conn == conn);
        // Its Wallpaper Engine pause leases end too; the last one plays (#1120).
        wallpaper_sync::connection_closed(conn);
        super::screens::clear_override(conn);
    }

    /// The hub's `lease.closed` (#1120 slice C): only Wallpaper Engine's pauses are leases the
    /// module hands out through the router, so that is the one table it can end.
    fn lease_closed(&self, conn: u64, lease: &str) {
        wallpaper_sync::lease_closed(conn, lease);
    }

    fn call(&self, method: &str, _params: Value) -> Result<Value, Error> {
        match method {
            "screens.list" => {
                let p: methods::DeviceParams = params(_params)?;
                // The host-link keyboard's screens; a VIA keyboard has none Foxglove knows.
                if !keyboard().is_some_and(|d| d.info().id.to_string() == p.device) {
                    with_device(&p.device, |_| Ok(()))?;
                    return Ok(json!(methods::Screens { screens: vec![] }));
                }
                let screens = super::screen_roles::current().unwrap_or_default();
                Ok(json!(screens_list(&screens)))
            }
            "devices.list" => {
                let devices = keyboard()
                    .map(|d| {
                        let info = d.info();
                        methods::Device {
                            id: info.id.to_string(),
                            name: info.name.clone(),
                            kind: format!("{:?}", info.kind).to_lowercase(),
                            backend: info.backend.to_string(),
                            connected: d.link().state().connected.is_some(),
                            caps: caps(d.caps()),
                        }
                    })
                    .into_iter()
                    .chain(super::via_host::devices().into_iter().map(|(info, c)| {
                        methods::Device {
                            id: info.id.to_string(),
                            name: info.name.clone(),
                            kind: format!("{:?}", info.kind).to_lowercase(),
                            backend: info.backend.to_string(),
                            connected: true,
                            caps: caps(c),
                        }
                    }))
                    .collect();
                Ok(json!(methods::Devices { devices }))
            }
            "audio.inputs.set_mute" => {
                let p: methods::SetMuteParams = params(_params)?;
                foxglove_panel::mic::set_mute(p.muted).map_err(|e| Error {
                    code: code::BACKEND,
                    message: e,
                    data: None,
                })?;
                Ok(json!({}))
            }
            "lighting.state" => {
                let p: methods::DeviceParams = params(_params)?;
                let st = with_device(&p.device, |d| {
                    d.lighting()
                        .ok_or_else(unsupported)?
                        .state()
                        .map_err(device_error)
                })?;
                Ok(json!(methods::LightingState {
                    on: st.on,
                    hue: st.hue,
                    saturation: st.sat,
                    brightness: st.brightness,
                    effect: st.effect.id,
                    speed: st.speed,
                    settled: st.settled,
                }))
            }
            "lighting.set" => {
                let p: methods::SetLightingParams = params(_params)?;
                if super::pause::paused() {
                    return Err(paused_error());
                }
                with_device(&p.device, |d| {
                    let lighting = d.lighting().ok_or_else(unsupported)?;
                    host_lighting_known(d, method)?;
                    set_lighting(lighting, &p)
                })
            }
            "lighting.sync" | "lighting.set_sync" => {
                let (device, set) = if method == "lighting.sync" {
                    let p: methods::DeviceParams = params(_params)?;
                    (p.device, None)
                } else {
                    let p: methods::SetSyncParams = params(_params)?;
                    (p.device, Some(p.on))
                };
                if set.is_some() && super::pause::paused() {
                    return Err(paused_error());
                }
                let d = keyboard()
                    .filter(|d| d.info().id.to_string() == device)
                    .ok_or_else(|| Error {
                        code: code::DISCONNECTED,
                        message: format!("no keyboard {device} with Foxglove's host link"),
                        data: None,
                    })?;
                let state = super::keyboard_settings::sync_now(Some(&d), set);
                Ok(json!(sync_result(&device, state)?))
            }
            "pc_lighting.list" => Ok(json!(pc_devices(&super::pc_lights::snapshot()))),
            "pc_lighting.set_zone" => {
                let p: methods::SetZoneParams = params(_params)?;
                if super::pause::paused() {
                    return Err(paused_error());
                }
                let (key, index, color) = find_zone(&super::pc_lights::snapshot(), &p)?;
                // Through the worker, as the page's Apply: saved, logged, and answered once
                // the worker published its snapshot (a condvar, no polling).
                let after = super::pc_lights::send_and_wait(
                    super::pc_lights::Msg::Set {
                        key: key.clone(),
                        colors: vec![(index, color)],
                    },
                    std::time::Duration::from_secs(10),
                )
                .ok_or_else(|| Error {
                    code: code::TIMEOUT,
                    message: "the PC lighting worker didn't answer".into(),
                    data: None,
                })?;
                Ok(json!(zone_readback(&after, &key, index, color)?))
            }
            "behaviors.list" => {
                let p: methods::DeviceParams = params(_params)?;
                with_device(&p.device, behaviors_list)
            }
            "behaviors.invoke" => {
                let p: methods::InvokeParams = params(_params)?;
                if super::pause::paused() {
                    return Err(paused_error());
                }
                with_device(&p.device, |d| behaviors_invoke(d, &p))
            }
            "art.status" => {
                let p: methods::DeviceParams = params(_params)?;
                let h = art_service(&p.device)?;
                art_status(&h.wait_status(ART_STATUS_WAIT))
            }
            "art.select" => {
                let p: methods::ArtSelectParams = params(_params)?;
                if super::pause::paused() {
                    return Err(paused_error());
                }
                let h = art_service(&p.device)?;
                let before = h.snapshot();
                let what = art_words(&p.target);
                let (started, timeout) = match &p.target {
                    methods::ArtTarget::Next | methods::ArtTarget::Previous => {
                        let forward = p.target == methods::ArtTarget::Next;
                        h.step_now(forward).map_err(|e| Error {
                            code: code::BUSY,
                            message: e,
                            data: None,
                        })?;
                        (true, ART_WAIT)
                    }
                    methods::ArtTarget::Random => (h.select(-1), ART_WAIT),
                    methods::ArtTarget::BuiltIn(name) => {
                        (h.select(built_in_index(&before, name)?), ART_WAIT)
                    }
                    methods::ArtTarget::Slot(n) => (h.play_slot(*n), ART_WAIT),
                    methods::ArtTarget::File(path) => {
                        if let Some(polarity) = p.polarity {
                            // Kept for the file, as the art picker's choice is (#666).
                            super::art_polarity::set(
                                std::path::Path::new(path),
                                art_polarity(polarity),
                            );
                        }
                        (h.push(path.into()), ART_PUSH_WAIT)
                    }
                };
                if !started {
                    return Err(Error {
                        code: code::BUSY,
                        message: "another art job is running".into(),
                        data: None,
                    });
                }
                let after = h.wait_job(timeout);
                eprintln!("{}", art_line(&what, &before, &after));
                if let Some(Err(e)) = after.outcome.as_ref().map(|o| &o.result) {
                    return Err(Error {
                        code: code::BACKEND,
                        message: e.clone(),
                        data: None,
                    });
                }
                art_status(&after)
            }
            "lights.page" => {
                let p: methods::DeviceParams = params(_params)?;
                lights_page(&p.device)
            }
            "scene.status" => Ok(json!(scene_status())),
            "lights.status" => Ok(json!(super::scene_api::lights_status(&scene_status()))),
            "scene.start" => super::scene_api::start(_params),
            "scene.repaint" => scene_repaint().map(|r| json!(r)).map_err(app_err),
            "scene.stop" => scene_stop().map(|r| json!(r)).map_err(app_err),
            "app.hand_over" => super::hand_over::handle(),
            "scenes.page" => Ok(json!(scenes_page(&super::scenes_ui::presets_now()))),
            "health.read" => {
                let p: methods::DeviceParams = params(_params)?;
                health_read(&p.device)
            }
            "tray.panel" => {
                let (open, rect) = super::tray_panel::state();
                Ok(json!(methods::TrayPanel { open, rect }))
            }
            "tray.set_panel" => {
                let p: methods::SetPanelParams = params(_params)?;
                let (open, rect) = super::tray_panel::set_open(p.open, WINDOW_WAIT);
                Ok(json!(methods::TrayPanel { open, rect }))
            }
            "overlay.window" => overlay_window(super::overlay_restore::window_state()),
            "overlay.restore" => {
                let ran = super::overlay_restore::request_and_wait(
                    super::overlay_restore::Trigger::Api,
                    WINDOW_WAIT,
                );
                if !ran {
                    return Err(Error {
                        code: code::TIMEOUT,
                        message: "the overlay drew no frame to run the check".into(),
                        data: None,
                    });
                }
                overlay_window(super::overlay_restore::window_state())
            }
            // "Show layer overlay" (API 1.13): the Keyboard page's checkbox, the same setting.
            "overlay.shown" => Ok(json!(methods::OverlayShown {
                on: super::overlay_shown::on()
            })),
            "overlay.set_shown" => {
                let p: methods::SetOverlayShownParams = params(_params)?;
                let on = super::overlay_shown::set(p.on).map_err(|e| Error {
                    code: code::BACKEND,
                    message: e.to_string(),
                    data: None,
                })?;
                Ok(json!(methods::OverlayShown { on }))
            }
            "focus.get" => Ok(json!(focus_now())),
            "focus.set" => {
                let p: methods::SetFocusParams = params(_params)?;
                focus_set(&p)?;
                Ok(json!(focus_now()))
            }
            "profiles.list" => {
                let (names, active) = super::store::profiles();
                Ok(json!(methods::Profiles { names, active }))
            }
            "profiles.activate" => {
                let p: methods::ActivateProfileParams =
                    serde_json::from_value(_params).map_err(|e| Error {
                        code: code::INVALID_PARAMS,
                        message: e.to_string(),
                        data: None,
                    })?;
                let (names, _) = super::store::profiles();
                if p.name.as_ref().is_some_and(|n| !names.contains(n)) {
                    return Err(Error {
                        code: code::INVALID_PARAMS,
                        message: "no such profile".into(),
                        data: None,
                    });
                }
                super::store::set_active(p.name.as_deref()).map_err(|e| Error {
                    code: code::BACKEND,
                    message: e.to_string(),
                    data: None,
                })?;
                let (names, active) = super::store::profiles();
                Ok(json!(methods::Profiles { names, active }))
            }
            _ => Err(Error {
                code: code::UNSUPPORTED,
                message: format!("{method} is not available yet"),
                data: None,
            }),
        }
    }
}

/// `focus.get` (#799, API 1.12): the focused keyboard, every keyboard it can be, and the pins.
fn focus_now() -> methods::Focus {
    use super::keyboard_focus as kf;
    let pins = kf::pins();
    focus_view(
        kf::current().map(|k| k.key),
        &kf::keyboards(),
        methods::FocusPins {
            overlay: pins.overlay,
            feed: pins.feed,
        },
        kf::follow_typing(),
    )
}

fn focus_view(
    keyboard: Option<String>,
    keyboards: &[super::keyboard_focus::Keyboard],
    pins: methods::FocusPins,
    follow_typing: bool,
) -> methods::Focus {
    methods::Focus {
        keyboard,
        keyboards: keyboards
            .iter()
            .map(|k| methods::FocusKeyboard {
                key: k.key.clone(),
                name: k.name.clone(),
                source: k.source.as_str().into(),
                connected: k.connected,
                read_only: k.read_only(),
                device: k.device.clone(),
            })
            .collect(),
        pins,
        follow_typing,
    }
}

/// `focus.set`: picks the focus, or with `view` pins that view (`keyboard` null: follow the
/// focus). An unknown keyboard is invalid params.
fn focus_set(p: &methods::SetFocusParams) -> Result<(), Error> {
    use super::keyboard_focus::{self as kf, View};
    let invalid = |message: String| Error {
        code: code::INVALID_PARAMS,
        message,
        data: None,
    };
    match (p.view, p.keyboard.as_deref()) {
        (Some(view), key) => {
            let view = match view {
                methods::FocusView::Overlay => View::Overlay,
                methods::FocusView::Feed => View::Feed,
            };
            kf::pin(view, key).map_err(invalid)
        }
        (None, Some(key)) => kf::set(key).map(|_| ()).map_err(invalid),
        (None, None) => Err(invalid("name a keyboard".into())),
    }
}

/// How long an agent's art change waits for the job's end (a built-in, a slot, Next), and a
/// pushed file's; the fallbacks when the service never reports (#618).
// A built-in waits up to 30 s for the right half's relay to come back (art_service RELAY_WAIT,
// #662), then its SELECT (up to ~12 s).
const ART_WAIT: std::time::Duration = std::time::Duration::from_secs(45);
const ART_PUSH_WAIT: std::time::Duration = std::time::Duration::from_secs(90);
/// How long a tray panel or overlay request waits for the overlay's frame.
const WINDOW_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// The art service, for an art call naming the host-link keyboard.
fn art_service(device: &str) -> Result<super::art_service::Handle, Error> {
    if !keyboard().is_some_and(|d| d.info().id.to_string() == device) {
        return Err(Error {
            code: code::DISCONNECTED,
            message: format!("no keyboard {device} with Foxglove's host link"),
            data: None,
        });
    }
    super::art_service::handle().ok_or_else(|| Error {
        code: code::UNSUPPORTED,
        message: "the art service isn't running".into(),
        data: None,
    })
}

/// `behaviors.list` (#639): what the keymap lets the app invoke, with ids, parameters and names,
/// from the keymap read on the firmware build the keyboard runs. Before that read (or while
/// the saved copy is from another or an unknown build, #636) it says "not known yet" instead
/// of an empty list that would read as "nothing to invoke".
pub(crate) fn behaviors_list(d: &dyn foxglove_devices::Device) -> Result<Value, Error> {
    let b = d.behaviors().ok_or_else(no_behaviors)?;
    let host = behaviors_known(d)?;
    // The host keyboard's actions know their keymap name (API 1.9), keyed by binding.
    let kinds: Vec<_> = if host {
        super::keyboard_actions::actions()
    } else {
        Vec::new()
    };
    let behaviors = b
        .list()
        .map_err(device_error)?
        .into_iter()
        .map(|i| methods::Behavior {
            behavior: kinds
                .iter()
                .find(|a| {
                    (u32::from(a.binding.0), a.binding.1, a.binding.2) == (i.id, i.param1, i.param2)
                })
                .map(|a| a.behavior)
                .filter(|k| !k.is_empty())
                .map(String::from),
            id: i.id,
            param1: i.param1,
            param2: i.param2,
            name: i.name,
            needs_confirmation: i.risk == foxglove_devices::Risk::Confirm,
        })
        .collect();
    Ok(json!(methods::Behaviors { behaviors }))
}

/// `behaviors.invoke` (#639): one listed behavior, with the app's own refusals: what isn't
/// listed is unsupported (`&bt`, `&out`, `&bootloader`, `&sys_reset` and `&soft_off` never
/// are, `keyboard_actions::describe`), and one that needs the user's click is denied.
pub(crate) fn behaviors_invoke(
    d: &dyn foxglove_devices::Device,
    p: &methods::InvokeParams,
) -> Result<Value, Error> {
    let b = d.behaviors().ok_or_else(no_behaviors)?;
    behaviors_known(d)?;
    b.invoke(p.id, p.param1, p.param2, false)
        .map_err(device_error)?;
    eprintln!(
        "Foxglove: behavior {} ({}, {}) invoked (api)",
        p.id, p.param1, p.param2
    );
    Ok(json!(methods::Empty {}))
}

fn no_behaviors() -> Error {
    Error {
        code: code::UNSUPPORTED,
        message: "this device has no behaviors Foxglove can invoke".into(),
        data: None,
    }
}

/// The host-link keyboard's behaviors are known once its keymap was read on this build (#636).
/// True for the host-link keyboard.
fn behaviors_known(d: &dyn foxglove_devices::Device) -> Result<bool, Error> {
    let host = keyboard().is_some_and(|k| k.info().id == d.info().id);
    if host && super::devices::underglow() == super::devices::Underglow::Unknown {
        return Err(Error {
            code: code::BUSY,
            message: "the keyboard's behaviors aren't known yet: Foxglove waits for its keymap \
                      to be read from the firmware it runs"
                .into(),
            data: None,
        });
    }
    Ok(host)
}

/// How long `art.status` waits for the keyboard's first art status (the connect read).
const ART_STATUS_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// `art.status`: what the right screen shows, from the art service's snapshot.
fn art_status(s: &super::art_service::Snapshot) -> Result<Value, Error> {
    use super::art_words::Showing;
    let st = s.status.filter(|_| s.connected).ok_or_else(|| Error {
        code: code::DISCONNECTED,
        message: "no art status from the keyboard yet".into(),
        data: None,
    })?;
    let showing = super::art_words::showing(&st);
    let built_in = match showing {
        Showing::BuiltIn(n) => Some(super::art_service::name_of(
            &super::art_service::Choice::BuiltIn(n),
            s,
        )),
        _ => None,
    };
    Ok(json!(methods::ArtStatus {
        built_in,
        slot: match showing {
            Showing::Kept(n) => Some(n),
            _ => None,
        },
        pushed: matches!(showing, Showing::Sent),
        flash_slots: st.flash_slots,
        name: Some(super::art_pieces::showing_name(s)),
    }))
}

/// The API's polarity as the art encoder has it (#666).
fn art_polarity(p: methods::ArtPolarity) -> super::art_encode::Polarity {
    match p {
        methods::ArtPolarity::Auto => super::art_encode::Polarity::Auto,
        methods::ArtPolarity::AsIs => super::art_encode::Polarity::AsIs,
        methods::ArtPolarity::Invert => super::art_encode::Polarity::Invert,
    }
}

/// A built-in set by its manifest name (any case), as `art.select` names it.
fn built_in_index(s: &super::art_service::Snapshot, name: &str) -> Result<i8, Error> {
    let sets = s.built_ins();
    sets.iter()
        .find(|(_, label)| label.eq_ignore_ascii_case(name.trim()))
        .map(|(n, _)| *n)
        .ok_or_else(|| {
            let names: Vec<_> = sets.iter().map(|(_, l)| l.as_str()).collect();
            invalid(format!(
                "no built-in set {name:?}; the keyboard has: {}",
                names.join(", ")
            ))
        })
}

/// What an `art.select` asked for, in the log line's words.
fn art_words(target: &methods::ArtTarget) -> String {
    match target {
        methods::ArtTarget::Next => "Next ›".into(),
        methods::ArtTarget::Previous => "‹ (previous)".into(),
        methods::ArtTarget::Random => "a random built-in".into(),
        methods::ArtTarget::BuiltIn(n) => format!("built-in {n:?}"),
        methods::ArtTarget::Slot(n) => format!("kept piece {n}"),
        methods::ArtTarget::File(p) => format!("file {p:?}"),
    }
}

/// The one log line per `art.select`: what was asked, the piece before and after.
fn art_line(
    what: &str,
    before: &super::art_service::Snapshot,
    after: &super::art_service::Snapshot,
) -> String {
    let result = match after.outcome.as_ref().map(|o| &o.result) {
        Some(Ok(())) => String::new(),
        Some(Err(e)) => format!("; failed: {e}"),
        None => "; no answer yet".into(),
    };
    format!(
        "Foxglove: art {what} (api): {} → {}{result}",
        super::art_pieces::showing_name(before),
        super::art_pieces::showing_name(after)
    )
}

/// `overlay.window`'s answer: the #612 window probe.
fn overlay_window(state: Option<super::overlay_restore::WindowState>) -> Result<Value, Error> {
    let s = state.ok_or_else(|| Error {
        code: code::UNSUPPORTED,
        message: "the overlay hasn't drawn its first frame (or this isn't Windows)".into(),
        data: None,
    })?;
    Ok(json!(methods::OverlayWindow {
        iconic: s.iconic,
        visible: s.visible,
        rect: s.rect,
        display: s.display,
        on_screen: s.on_screen,
    }))
}

/// `lighting.sync`'s answer from what the keyboard read back.
fn sync_result(
    device: &str,
    state: super::keyboard_settings::RgbSync,
) -> Result<methods::SyncState, Error> {
    use super::keyboard_settings::RgbSync;
    match state {
        RgbSync::Known { on } => Ok(methods::SyncState {
            device: device.into(),
            on,
        }),
        RgbSync::NoKeyboard => Err(Error {
            code: code::DISCONNECTED,
            message: "no keyboard with Foxglove's host link".into(),
            data: None,
        }),
        _ => Err(Error {
            code: code::UNSUPPORTED,
            message: "this keyboard's firmware has no lighting sync (or didn't answer)".into(),
            data: None,
        }),
    }
}

/// Whether Foxglove writes this device's colours itself: a driver's, or a Dynamic Lighting
/// device once its lamps are read (#691).
fn writable(r: &super::pc_lights::Row) -> bool {
    use foxglove_devices::pc_lighting::Control;
    match r.control {
        Control::Driver(_) | Control::OpenRgb => true,
        Control::LampArray => !r.zones.is_empty(),
        Control::NotYet => false,
    }
}

/// `pc_lighting.list` (#617): every PC lighting device the Lights page lists.
fn pc_devices(s: &super::pc_lights::Snapshot) -> methods::PcDevices {
    methods::PcDevices {
        devices: s
            .devices
            .iter()
            .map(|r| methods::PcDevice {
                device: r.key.clone(),
                name: r.name.clone(),
                writable: writable(r),
                match_keyboard: r.match_keyboard,
                zones: r
                    .zones
                    .iter()
                    .zip(&r.zone_ids)
                    .map(|((name, c), id)| methods::PcZone {
                        id: id.clone(),
                        name: name.clone(),
                        color: c.map(super::pc_lights::hex),
                    })
                    .collect(),
            })
            .collect(),
        status: s.status.as_ref().map(|st| st.text.clone()),
        conflicts: s
            .conflicts
            .iter()
            .map(|c| format!("{} on {}", c.app, c.device))
            .collect(),
    }
}

fn invalid(message: String) -> Error {
    Error {
        code: code::INVALID_PARAMS,
        message,
        data: None,
    }
}

/// The device (by key, or a name only one device has), the zone (by id or name) and the
/// colour (`#rrggbb` or `rrggbb`) a `pc_lighting.set_zone` names.
fn find_zone(
    s: &super::pc_lights::Snapshot,
    p: &methods::SetZoneParams,
) -> Result<(String, usize, [u8; 3]), Error> {
    let want = p.device.to_lowercase();
    let by_name: Vec<_> = s
        .devices
        .iter()
        .filter(|r| r.name.to_lowercase().contains(&want))
        .collect();
    let by_key = s
        .devices
        .iter()
        .find(|r| r.key.eq_ignore_ascii_case(&p.device));
    let row = match (by_key, by_name.as_slice()) {
        (Some(r), _) => r,
        (None, [r]) => *r,
        (None, []) => {
            return Err(Error {
                code: code::DISCONNECTED,
                message: format!("no PC lighting device {:?}", p.device),
                data: None,
            })
        }
        (None, _) => {
            return Err(invalid(format!(
                "{:?} names more than one device; use its key",
                p.device
            )))
        }
    };
    if !writable(row) {
        return Err(Error {
            code: code::UNSUPPORTED,
            message: format!("Foxglove can't set {}'s colours yet", row.name),
            data: None,
        });
    }
    let index = row
        .zone_ids
        .iter()
        .position(|id| id == &p.zone)
        .or_else(|| {
            row.zones
                .iter()
                .position(|(name, _)| name.eq_ignore_ascii_case(&p.zone))
        })
        .ok_or_else(|| {
            let zones: Vec<_> = row
                .zone_ids
                .iter()
                .zip(&row.zones)
                .map(|(id, (name, _))| format!("{id} ({name})"))
                .collect();
            invalid(format!(
                "{} has no zone {:?}; its zones: {}",
                row.name,
                p.zone,
                zones.join(", ")
            ))
        })?;
    let hex = p.color.trim();
    let hex = if hex.starts_with('#') {
        hex.to_string()
    } else {
        format!("#{hex}")
    };
    let color = super::pc_lights::parse_hex(&hex)
        .ok_or_else(|| invalid(format!("{:?} isn't a #rrggbb colour", p.color)))?;
    Ok((row.key.clone(), index, color))
}

/// The answer after a zone write: the devices, if the zone now shows the colour; else the
/// worker's status as the error.
fn zone_readback(
    s: &super::pc_lights::Snapshot,
    key: &str,
    index: usize,
    color: [u8; 3],
) -> Result<methods::PcDevices, Error> {
    let shown = s
        .devices
        .iter()
        .find(|r| r.key == key)
        .and_then(|r| r.zones.get(index))
        .and_then(|(_, c)| *c);
    if shown == Some(color) {
        return Ok(pc_devices(s));
    }
    Err(Error {
        code: code::BACKEND,
        message: s
            .status
            .as_ref()
            .map(|st| st.text.clone())
            .unwrap_or_else(|| "the zone didn't take the colour".into()),
        data: None,
    })
}

/// `screens.list` (API 1.4, #560): each screen by id, role, name and size.
fn screens_list(screens: &[super::screen_roles::Screen]) -> methods::Screens {
    methods::Screens {
        screens: screens
            .iter()
            .map(|s| methods::ScreenInfo {
                id: s.id,
                role: s.role.api_name().into(),
                name: s.name.clone(),
                width: s.width,
                height: s.height,
                format: s.format.clone(),
                rotation: s.rotation,
            })
            .collect(),
    }
}

/// Whether a plugin may draw on screen `id`: the first info screen, the one Foxglove draws.
fn check_panel_screen(screens: &[super::screen_roles::Screen], id: u8) -> Result<(), String> {
    use super::screen_roles::Role;
    match super::screen_roles::first(screens, Role::Info) {
        Some(s) if s.id == id => Ok(()),
        _ => match screens.iter().find(|s| s.id == id) {
            Some(s) => Err(format!("{} isn't an info screen Foxglove draws", s.the())),
            None => Err(format!("no screen {id}")),
        },
    }
}

#[cfg(test)]
mod screens_tests {
    use super::*;
    use crate::foxglove::fixtures::{second_desk, users_desk};
    use crate::foxglove::screen_roles::of_board;

    /// #560: `screens.list` on the second desk's three screens, and which one plugins draw on.
    #[test]
    fn screens_list_names_each_screen_by_role_and_size() {
        let plank = of_board(&second_desk::board());
        let list = screens_list(&plank);
        let got: Vec<_> = list
            .screens
            .iter()
            .map(|s| (s.id, s.role.as_str(), s.name.as_str(), s.width, s.height))
            .collect();
        assert_eq!(
            got,
            [
                (0, "info", "Info screen", 128, 32),
                (1, "art", "Art screen", 160, 80),
                (2, "display", "Display", 240, 135),
            ]
        );
        assert_eq!(check_panel_screen(&plank, 0), Ok(()));
        assert_eq!(
            check_panel_screen(&plank, 1),
            Err("the art screen isn't an info screen Foxglove draws".into())
        );
        assert_eq!(check_panel_screen(&plank, 9), Err("no screen 9".into()));
        // The Corne: its info screen 64x52, its art screen stored turned.
        let corne = screens_list(&of_board(&users_desk::board()));
        assert_eq!(
            (
                corne.screens[0].width,
                corne.screens[0].height,
                corne.screens[1].rotation
            ),
            (64, 52, 1)
        );
        // An old plugin's call (no screen id) still parses.
        let old: methods::PanelOverrideParams = serde_json::from_value(json!({
            "device": "d", "width": 64, "height": 52, "bitmap": "", "ttl_ms": 0
        }))
        .unwrap();
        assert_eq!(old.screen, None);
    }
}

#[cfg(test)]
mod parity_tests {
    use super::*;
    use crate::foxglove::fixtures::{second_desk, users_desk};
    use crate::foxglove::keyboard_settings::RgbSync;
    use crate::foxglove::pc_lights::Snapshot;

    fn desk() -> Snapshot {
        let mut omen = users_desk::catalog_row((0x103c, 0x84fd));
        omen.zones[0].1 = Some([0xa5, 0x75, 0x00]);
        Snapshot {
            devices: vec![
                omen,
                second_desk::case_row(),
                users_desk::mouse_row(),
                users_desk::catalog_row((0x03f0, 0x7397)),
            ],
            status: Some("HP OMEN 45L case lights: colours set".into()),
            conflicts: vec![crate::foxglove::pc_lights::Conflicting {
                app: "OMEN Light Studio".into(),
                device: "HP OMEN 45L case lights".into(),
                key: "103c:84fd".into(),
                hint: None,
            }],
            ..Snapshot::default()
        }
    }

    fn zone(device: &str, zone: &str, color: &str) -> methods::SetZoneParams {
        methods::SetZoneParams {
            device: device.into(),
            zone: zone.into(),
            color: color.into(),
        }
    }

    /// #617: `pc_lighting.list` gives each device's zones by id and name with `#rrggbb`, and
    /// whether Foxglove can write it.
    #[test]
    fn pc_lighting_list_reads_back_each_zone() {
        let list = pc_devices(&desk());
        let omen = &list.devices[0];
        assert_eq!((omen.device.as_str(), omen.writable), ("103c:84fd", true));
        assert_eq!(omen.zones[0].color.as_deref(), Some("#a57500"));
        assert_eq!(omen.zones[0].id, "1");
        assert_eq!(omen.zones[1].color, None);
        assert!(
            list.devices[1].writable,
            "the second desk's case (any driver)"
        );
        assert!(
            !list.devices[2].writable,
            "a LampArray before its lamps are read"
        );
        // Once read, its lamps are zones Foxglove sets (#691).
        let mut read = desk();
        read.devices[2].zones = vec![("Lamp 1 · Accent".into(), None)];
        read.devices[2].zone_ids = vec!["0".into()];
        assert!(pc_devices(&read).devices[2].writable);
        assert!(
            !list.devices[3].writable,
            "the cooler isn't controllable yet"
        );
        assert_eq!(
            list.status.as_deref(),
            Some("HP OMEN 45L case lights: colours set")
        );
        assert_eq!(
            list.conflicts,
            ["OMEN Light Studio on HP OMEN 45L case lights"],
            "a vendor tool running is detected"
        );
    }

    /// The device by key or by a unique part of its name, the zone by id or name, the colour
    /// with or without `#`; everything else is refused with a reason.
    #[test]
    fn set_zone_resolves_device_zone_and_colour() {
        let s = desk();
        let first = s.devices[0].zones[0].0.clone();
        assert_eq!(
            find_zone(&s, &zone("103c:84fd", "1", "#ff0000")).unwrap(),
            ("103c:84fd".into(), 0, [0xff, 0, 0])
        );
        assert_eq!(
            find_zone(&s, &zone("45l", &first.to_uppercase(), "A57500")).unwrap(),
            ("103c:84fd".into(), 0, [0xa5, 0x75, 0])
        );
        let err = |p| find_zone(&s, &p).unwrap_err();
        let e = err(zone("103c:84fd", "99", "#ff0000"));
        assert_eq!(e.code, code::INVALID_PARAMS);
        assert!(e.message.contains("its zones: 1 ("), "{}", e.message);
        assert_eq!(
            err(zone("103c:84fd", "1", "red")).code,
            code::INVALID_PARAMS
        );
        assert_eq!(
            err(zone("nothing", "1", "#ff0000")).code,
            code::DISCONNECTED
        );
        assert_eq!(
            err(zone("046d:c332", "1", "#ff0000")).code,
            code::UNSUPPORTED
        );
        assert_eq!(
            err(zone("omen", "1", "#ff0000")).code,
            code::INVALID_PARAMS,
            "two OMEN devices"
        );
    }

    /// The write's answer is the readback: the zone shows the colour, or the worker's status
    /// comes back as the error.
    #[test]
    fn set_zone_answers_with_the_readback() {
        let s = desk();
        assert!(zone_readback(&s, "103c:84fd", 0, [0xa5, 0x75, 0]).is_ok());
        let e = zone_readback(&s, "103c:84fd", 0, [1, 2, 3]).unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str()),
            (code::BACKEND, "HP OMEN 45L case lights: colours set")
        );
    }

    #[test]
    fn sync_answers_from_the_keyboard_readback() {
        assert_eq!(
            sync_result("k", RgbSync::Known { on: false }).unwrap(),
            methods::SyncState {
                device: "k".into(),
                on: false
            }
        );
        assert_eq!(
            sync_result("k", RgbSync::NotSupported).unwrap_err().code,
            code::UNSUPPORTED
        );
        assert_eq!(
            sync_result("k", RgbSync::NoKeyboard).unwrap_err().code,
            code::DISCONNECTED
        );
    }

    fn art(set: i8, count: u8) -> crate::foxglove::art_service::Snapshot {
        use foxglove_link::protocol::ArtStatus;
        crate::foxglove::art_service::Snapshot {
            connected: true,
            status: Some(ArtStatus {
                link: 2,
                right_state: 0,
                right_set: set,
                right_set_count: count,
                flash_slots: 4,
                flash_used: 0b10,
                ..ArtStatus::default()
            }),
            ..Default::default()
        }
    }

    /// #618: `art.status` names the piece the tray names, a built-in by its manifest name, a kept
    /// piece by its place; nothing before the keyboard's first status.
    #[test]
    fn art_status_reads_what_the_right_screen_shows() {
        let s = art(1, 12);
        let v: methods::ArtStatus = serde_json::from_value(art_status(&s).unwrap()).unwrap();
        let name = crate::foxglove::art_pieces::showing_name(&s);
        assert_eq!(v.built_in.as_deref(), Some(name.as_str()));
        assert_eq!(v.name.as_deref(), Some(name.as_str()));
        assert_eq!((v.slot, v.pushed, v.flash_slots), (None, false, 4));
        // While kept place 1 plays, right_set is the count + 1.
        let v: methods::ArtStatus =
            serde_json::from_value(art_status(&art(13, 12)).unwrap()).unwrap();
        assert_eq!((v.built_in, v.slot), (None, Some(1)));
        let none = crate::foxglove::art_service::Snapshot::default();
        assert_eq!(art_status(&none).unwrap_err().code, code::DISCONNECTED);
    }

    /// `art.select` takes a built-in by its manifest name in any case, and lists the names when
    /// there is no such set; Next and ‹ parse as the tray's buttons.
    #[test]
    fn art_select_names_built_ins_and_the_tray_buttons() {
        let s = art(0, 12);
        let sets = s.built_ins();
        let (n, label) = &sets[3];
        assert_eq!(built_in_index(&s, &label.to_uppercase()).unwrap(), *n);
        let e = built_in_index(&s, "no such art").unwrap_err();
        assert_eq!(e.code, code::INVALID_PARAMS);
        assert!(e.message.contains(sets[0].1.as_str()), "{}", e.message);
        let p: methods::ArtSelectParams =
            serde_json::from_value(json!({"device": "k", "target": "next"})).unwrap();
        assert_eq!(p.target, methods::ArtTarget::Next);
        let p: methods::ArtSelectParams =
            serde_json::from_value(json!({"device": "k", "target": "previous"})).unwrap();
        assert_eq!(art_words(&p.target), "‹ (previous)");
        assert_eq!(p.polarity, None, "API 1.6 callers leave it out");
        // API 1.8 (#666): a file's polarity, as the art picker's.
        let p: methods::ArtSelectParams = serde_json::from_value(
            json!({"device": "k", "target": {"file": "a.bin"}, "polarity": "as_is"}),
        )
        .unwrap();
        assert_eq!(
            p.polarity.map(art_polarity),
            Some(super::super::art_encode::Polarity::AsIs)
        );
        assert_eq!(
            art_polarity(methods::ArtPolarity::Invert),
            super::super::art_encode::Polarity::Invert
        );
    }

    /// One log line per `art.select`: the piece before and after, and a failure's reason.
    #[test]
    fn art_select_logs_one_line_with_before_and_after() {
        use crate::foxglove::art_service::{Job, JobKind, Outcome};
        let before = art(0, 12);
        let mut after = art(1, 12);
        let name = |s| crate::foxglove::art_pieces::showing_name(s);
        assert_eq!(
            art_line("Next ›", &before, &after),
            format!(
                "Foxglove: art Next › (api): {} → {}; no answer yet",
                name(&before),
                name(&after)
            )
        );
        after.outcome = Some(Outcome {
            job: Job {
                kind: JobKind::Show,
                name: String::new(),
                quiet: true,
                again: None,
            },
            result: Err("Bluetooth write failed".into()),
            at: std::time::Instant::now(),
        });
        assert!(art_line("Next ›", &before, &after).ends_with("; failed: Bluetooth write failed"));
    }

    /// #612/#618: the overlay probe as `overlay.window` answers it, and `tray.panel` with the
    /// panel closed, through the API's own dispatch (no window, no frame).
    #[test]
    fn the_window_calls_answer_without_a_window() {
        let state = crate::foxglove::overlay_restore::WindowState {
            iconic: true,
            visible: true,
            rect: Some([-32000, -32000, -31840, -31972]),
            display: None,
            on_screen: false,
        };
        let v: methods::OverlayWindow =
            serde_json::from_value(overlay_window(Some(state)).unwrap()).unwrap();
        assert!(v.iconic && !v.on_screen && v.display.is_none());
        assert_eq!(overlay_window(None).unwrap_err().code, code::UNSUPPORTED);
        let v: methods::TrayPanel =
            serde_json::from_value(AppDevices.call("tray.panel", json!({})).unwrap()).unwrap();
        assert_eq!(
            v,
            methods::TrayPanel {
                open: false,
                rect: None
            }
        );
        assert_eq!(
            AppDevices
                .call("art.status", json!({"device": "nothing"}))
                .unwrap_err()
                .code,
            code::DISCONNECTED
        );
    }

    /// The new calls use the existing permissions: reads need `devices.read`, writes
    /// `lighting.write`.
    #[test]
    fn the_new_calls_use_the_existing_permissions() {
        let need = |m: &str| methods::find(m).and_then(|m| m.permission);
        assert_eq!(need("pc_lighting.list"), Some("devices.read"));
        assert_eq!(need("lighting.sync"), Some("devices.read"));
        assert_eq!(need("pc_lighting.set_zone"), Some("lighting.write"));
        assert_eq!(need("lighting.set_sync"), Some("lighting.write"));
        // API 1.6 (#618): the window reads need `devices.read`, the writes `app.windows`;
        // art writes keep `art.write`.
        assert_eq!(need("tray.panel"), Some("devices.read"));
        assert_eq!(need("overlay.window"), Some("devices.read"));
        assert_eq!(need("tray.set_panel"), Some("app.windows"));
        assert_eq!(need("overlay.restore"), Some("app.windows"));
        // API 1.13: "Show layer overlay" reads like the window, and writes need `app.windows`.
        assert_eq!(need("overlay.shown"), Some("devices.read"));
        assert_eq!(need("overlay.set_shown"), Some("app.windows"));
        assert_eq!(need("art.select"), Some("art.write"));
        assert!(!Permission::AppWindows.sensitive());
        // API 1.7 (#674): what the Lights page shows is a read.
        assert_eq!(need("lights.page"), Some("devices.read"));
        // API 1.10 (#618 batch H): so is what the Scenes page's Presets card lists.
        assert_eq!(need("scenes.page"), Some("devices.read"));
        // API 1.18 (#1377): reading the lights is a read; starting a look is a lighting write.
        assert_eq!(need("lights.status"), Some("devices.read"));
        assert_eq!(need("scene.status"), Some("devices.read"));
        assert_eq!(need("scene.start"), Some("lighting.write"));
    }

    /// #1120 (API 1.15): the Wallpaper Engine lease calls need `wallpaper.control`, which an app
    /// outside Foxglove gets only once the user allowed it (#1449); the calls refuse bad input
    /// and say why they fail with the codes the Arete side relies on.
    #[test]
    fn wallpaper_engine_calls_use_wallpaper_control() {
        let need = |m: &str| methods::find(m).and_then(|m| m.permission);
        for m in [
            "wallpaper-engine.pause",
            "wallpaper-engine.release",
            "wallpaper-engine.status",
        ] {
            assert_eq!(need(m), Some("wallpaper.control"), "{m}");
        }
        assert!(!Permission::WallpaperControl.sensitive());
        let apps = Arc::new(Apps::for_test("outside_apps_api_wallpaper"));
        let client = ClientInfo {
            name: "t".into(),
            version: "1".into(),
        };
        let asked = [Permission::WallpaperControl];
        let ask = || {
            let peer = outside_apps::fake::app(r"C:\Apps\Model\model.exe", "aa");
            let (approve, denial) = approval(PipeRun::Normal, apps.clone(), peer);
            let granted = approve(&client, &asked);
            let words = denial.expect("a normal run words its refusals");
            (granted, words(&Permission::WallpaperControl))
        };
        // Not yet allowed: left out, and the refusal says where to allow it.
        let (granted, words) = ask();
        assert!(granted.is_empty());
        assert!(
            words.unwrap().contains("Settings, Other apps on this PC"),
            "the refusal says what to do"
        );
        // Allowed in Settings, the next connection has it.
        let row = apps.view().waiting.remove(0);
        assert_eq!(
            apps.allow(&row.file, row.version),
            outside_apps::Done::Allowed
        );
        let (granted, words) = ask();
        assert_eq!(granted, asked);
        assert_eq!(words, None);

        let long = "x".repeat(WALLPAPER_REASON_MAX + 1);
        let e = AppDevices
            .call_from(1, "wallpaper-engine.pause", json!({"reason": long}))
            .unwrap_err();
        assert_eq!(e.code, code::INVALID_PARAMS);
        // #1142: the reason is shown beside the holder's name, so nothing in it may start a
        // line, reorder or hide text; refused before anything runs.
        for bad in [
            "model\nPaused by Windows",
            "a\u{202E}etrA",
            "x\u{2066}y\u{2069}",
            "zero\u{200B}width",
            "tab\there",
            "\u{FEFF}bom",
            "soft\u{00AD}hyphen",
            "tag\u{E0041}",
        ] {
            let e = AppDevices
                .call_from(1, "wallpaper-engine.pause", json!({ "reason": bad }))
                .unwrap_err();
            assert_eq!(e.code, code::INVALID_PARAMS, "{bad:?}");
            assert!(e.message.contains("direction"), "{bad:?}: {}", e.message);
        }
        for fine in ["loading a model", "Modell lädt · 3/4", "モデル読み込み"] {
            assert!(!fine.chars().any(spoofing_char), "{fine}");
        }
        let e = AppDevices
            .call_from(1, "wallpaper-engine.pause", json!({}))
            .unwrap_err();
        assert_eq!(e.code, code::INVALID_PARAMS);
        let e = AppDevices
            .call_from(1, "wallpaper-engine.release", json!({"lease": "we-63-0"}))
            .unwrap_err();
        assert_eq!(
            e.code,
            code::INVALID_PARAMS,
            "not a lease of this connection"
        );
        let code_of = |f| wallpaper_error(f).code;
        assert_eq!(code_of(Fail::NotInstalled), code::UNSUPPORTED);
        assert_eq!(code_of(Fail::NotRunning), code::DISCONNECTED);
        assert_eq!(code_of(Fail::Command("x".into())), code::BACKEND);
        assert_eq!(code_of(Fail::TooMany), code::RATE_LIMITED);
        let status: methods::WallpaperStatus = serde_json::from_value(
            AppDevices
                .call_from(1, "wallpaper-engine.status", json!({}))
                .unwrap(),
        )
        .unwrap();
        assert_eq!((status.owner.as_str(), status.leases), ("foxglove", 0));
        assert!(!status.paused_by_lease);
    }

    /// `scenes.page` answers with the Presets card's rows, in the card's order and words.
    #[test]
    fn scenes_page_is_the_cards_rows() {
        let card = super::super::scenes_ui::PresetsCard {
            wallpapers: vec![
                ("Bandit Radar".into(), "bandit-radar".into(), false),
                (
                    "FURY Constellations".into(),
                    "bandit-fury-stars".into(),
                    true,
                ),
            ],
            effects: vec!["Breathe".into()],
            yours: vec![],
        };
        let page = scenes_page(&card);
        assert_eq!(page.wallpapers.len(), 2);
        assert_eq!(page.wallpapers[1].name, "FURY Constellations");
        assert!(page.wallpapers[1].on_screen && !page.wallpapers[0].on_screen);
        assert_eq!(page.effects, ["Breathe"]);
        let live = AppDevices.call("scenes.page", json!({})).unwrap();
        let live: methods::ScenesPage = serde_json::from_value(live).unwrap();
        assert!(!live.effects.is_empty(), "the effects' presets always show");
    }

    /// #674: `lights.page` answers with the page's own model: Swirl shows the rainbow under
    /// "Looks like", no swatches, Custom, hue, sat or accent switch, brightness and speed, and the
    /// saved-look note; Solid the swatches and the switch, no speed. Asking for another device
    /// than the Lights page's keyboard is refused.
    #[test]
    fn lights_page_is_the_pages_model() {
        use super::super::lights_page::{tests::sample_board_differs, tests::sample_effect, Model};
        let swirl = page_json(&Model::new(&sample_board_differs()));
        assert_eq!(swirl.effect.as_deref(), Some("Swirl"));
        assert_eq!(swirl.colour_label, "Looks like");
        assert!(swirl.rainbow);
        assert_eq!(
            swirl.controls,
            methods::LightsPageControls {
                swatches: false,
                custom: false,
                hue: false,
                sat: false,
                brightness: true,
                speed: true,
                accent: false,
            }
        );
        assert_eq!(
            swirl.note.as_deref(),
            Some("The keyboard shows Swirl; Foxglove saved Solid, amber. Pick an effect to change it.")
        );
        let solid = page_json(&Model::new(&sample_effect(0, 26, 76)));
        assert_eq!(solid.effect.as_deref(), Some("Solid"));
        assert_eq!(solid.colour_label, "Colour");
        assert!(!solid.rainbow && solid.note.is_none());
        let c = &solid.controls;
        assert!(c.swatches && c.custom && c.hue && c.sat && c.brightness && c.accent);
        assert!(!c.speed);
        let err = AppDevices
            .call("lights.page", json!({"device": "nothing"}))
            .unwrap_err();
        assert_eq!(err.code, code::DISCONNECTED);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_never_get_sensitive_permissions_unasked() {
        let asked = [
            Permission::DevicesRead,
            Permission::KeyEvents,
            Permission::HidRaw,
        ];
        let client = ClientInfo {
            name: "t".into(),
            version: "1".into(),
        };
        // In a normal run and in a lab run alike (#1449).
        for run in [PipeRun::Normal, PipeRun::Lab] {
            let apps = Arc::new(Apps::for_test("outside_apps_api_sensitive"));
            let peer = outside_apps::fake::app(r"C:\Apps\Keys\keys.exe", "aa");
            let (approve, _) = approval(run, apps.clone(), peer);
            assert_eq!(
                approve(&client, &asked),
                vec![Permission::DevicesRead],
                "{run:?}"
            );
            // Nothing a yes could give was asked for, so there is nothing to ask.
            assert!(apps.view().waiting.is_empty(), "{run:?}");
        }
        assert_eq!(
            caps(Caps::LAYERS | Caps::SCREENS),
            vec!["layers", "screens"]
        );
    }

    /// A lab run of a lab build asks nobody: no row, no wording of its own, and the lab list
    /// whatever the user allowed (#1449). Every other build and run asks.
    #[test]
    fn only_a_lab_run_of_a_lab_build_asks_nobody() {
        let client = ClientInfo {
            name: "t".into(),
            version: "1".into(),
        };
        let asked = [Permission::DevicesRead, Permission::LightingWrite];
        let apps = Arc::new(Apps::for_test("outside_apps_api_lab"));
        let peer = outside_apps::fake::app(r"C:\Apps\Lab\lab.exe", "aa");
        let (approve, denial) = approval(PipeRun::Lab, apps.clone(), peer);
        let granted = approve(&client, &asked);
        let lab = cfg!(feature = "lab-hooks");
        assert_eq!(denial.is_none(), lab);
        assert_eq!(apps.view().waiting.is_empty(), lab);
        assert_eq!(granted.contains(&Permission::LightingWrite), lab);
        assert!(granted.contains(&Permission::DevicesRead));
    }

    /// `focus.get` lists the keyboards the focus knows (a fake one here, no device), and
    /// `focus.set` refuses an unknown keyboard or a missing one as invalid params (#799).
    #[test]
    fn focus_get_and_set_over_the_api() {
        use super::super::keyboard_focus::{self as kf, Seen, Source};
        kf::report(
            Source::Via,
            vec![Seen {
                key: "via-k5".into(),
                name: "K5 Pro".into(),
                vid: 0x3434,
                pid: 0x0250,
                device: Some("dev-k5".into()),
            }],
        );
        let got: methods::Focus =
            serde_json::from_value(AppDevices.call_from(0, "focus.get", json!({})).unwrap())
                .unwrap();
        assert_eq!(got.keyboard.as_deref(), Some("via-k5"));
        assert_eq!(got.keyboards.len(), 1);
        let k = &got.keyboards[0];
        assert_eq!(
            (k.source.as_str(), k.read_only, k.connected),
            ("via", true, true)
        );
        assert_eq!(k.device.as_deref(), Some("dev-k5"));
        assert!(!got.follow_typing);
        for params in [
            json!({}),
            json!({"keyboard": "nobody"}),
            json!({"keyboard": "nobody", "view": "overlay"}),
        ] {
            let e = AppDevices
                .call_from(0, "focus.set", params.clone())
                .unwrap_err();
            assert_eq!(e.code, code::INVALID_PARAMS, "{params}");
        }
    }

    /// `overlay.set_shown` writes the setting the Keyboard page's checkbox reads, and
    /// `overlay.shown` reads what the checkbox wrote: one setting (API 1.13).
    #[test]
    fn overlay_shown_is_the_checkbox_setting() {
        use super::super::overlay_shown;
        crate::foxglove::store::test_config_dir();
        overlay_shown::TEST_SECTION.set(Some("overlay_shown_test_api"));
        let shown = |v: Value| {
            serde_json::from_value::<methods::OverlayShown>(v)
                .unwrap()
                .on
        };
        let off = AppDevices
            .call_from(0, "overlay.set_shown", json!({"on": false}))
            .unwrap();
        assert!(!shown(off));
        assert!(!overlay_shown::on(), "the checkbox sees the API's change");
        overlay_shown::set(true).unwrap();
        let now = AppDevices.call_from(0, "overlay.shown", json!({})).unwrap();
        assert!(shown(now), "the API sees the checkbox's change");
        let e = AppDevices
            .call_from(0, "overlay.set_shown", json!({}))
            .unwrap_err();
        assert_eq!(e.code, code::INVALID_PARAMS);
        overlay_shown::TEST_SECTION.set(None);
    }

    /// A keyboard's lights in memory: every write it took, in order.
    #[derive(Default)]
    struct FakeLights {
        writes: std::sync::Mutex<Vec<String>>,
    }

    impl foxglove_devices::Lighting for FakeLights {
        fn layout(&self) -> foxglove_devices::Result<Vec<foxglove_devices::Zone>> {
            Ok(vec![])
        }
        fn state(&self) -> foxglove_devices::Result<foxglove_devices::LightingState> {
            Err(foxglove_devices::DeviceError::Unsupported)
        }
        fn set_on(&self, on: bool) -> foxglove_devices::Result<()> {
            self.writes.lock().unwrap().push(format!("on {on}"));
            Ok(())
        }
        fn set_color(&self, hue: u16, sat: u8, brightness: u8) -> foxglove_devices::Result<()> {
            self.writes
                .lock()
                .unwrap()
                .push(format!("colour {hue} {sat} {brightness}"));
            Ok(())
        }
    }

    /// `lighting.set` as the API runs it on the host keyboard, with `known` for its lighting
    /// command and `timeout` for the wait.
    fn set_on_fake(
        lights: &FakeLights,
        known: &crate::foxglove::devices::LightingKnown,
        timeout: std::time::Duration,
    ) -> Result<Value, Error> {
        let p: methods::SetLightingParams = serde_json::from_value(json!({
            "device": "kb",
            "on": true,
            "color": {"hue": 200, "saturation": 50, "brightness": 40},
        }))
        .unwrap();
        lighting_known(known, timeout, "lighting.set")?;
        set_lighting(lights, &p)
    }

    /// #655: right after a start the keymap isn't read yet; a write waits for it (no sleep: the
    /// keymap read wakes it) and goes out.
    #[test]
    fn a_lighting_write_before_the_keymap_waits_for_it() {
        use crate::foxglove::devices::{LightingKnown, Underglow};
        let known = std::sync::Arc::new(LightingKnown::new());
        let lights = FakeLights::default();
        let reader = {
            let known = known.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(100));
                known.set(Underglow::Known(4));
            })
        };
        let start = std::time::Instant::now();
        assert_eq!(
            set_on_fake(&lights, &known, LIGHTING_KNOWN_WAIT),
            Ok(json!({}))
        );
        assert!(
            start.elapsed() < LIGHTING_KNOWN_WAIT,
            "woken, not timed out"
        );
        assert_eq!(
            *lights.writes.lock().unwrap(),
            ["on true", "colour 200 50 40"]
        );
        reader.join().unwrap();
    }

    /// #655: the keymap still not read when the wait ends: its own error, not "not supported",
    /// and nothing sent.
    #[test]
    fn a_lighting_write_whose_keymap_never_comes_says_not_known_yet() {
        use crate::foxglove::devices::LightingKnown;
        let known = LightingKnown::new();
        let lights = FakeLights::default();
        let e = set_on_fake(&lights, &known, std::time::Duration::from_millis(50)).unwrap_err();
        assert_eq!(e.code, code::TIMEOUT);
        assert_eq!(e.message, LIGHTING_NOT_KNOWN);
        assert!(!e.message.contains("not supported"));
        assert!(lights.writes.lock().unwrap().is_empty());
    }

    /// A keymap without `&rgb_ug`: "not supported" at once, no wait; a known one goes at once.
    #[test]
    fn a_keymap_without_lighting_says_not_supported_at_once() {
        use crate::foxglove::devices::{LightingKnown, Underglow};
        let known = LightingKnown::new();
        known.set(Underglow::Absent);
        let lights = FakeLights::default();
        let start = std::time::Instant::now();
        let e = set_on_fake(&lights, &known, LIGHTING_KNOWN_WAIT).unwrap_err();
        assert!(
            start.elapsed() < std::time::Duration::from_secs(1),
            "no wait"
        );
        assert_eq!(e.code, code::UNSUPPORTED);
        assert!(e.message.contains("not supported"), "{}", e.message);
        assert!(lights.writes.lock().unwrap().is_empty());

        known.set(Underglow::Known(4));
        let start = std::time::Instant::now();
        assert_eq!(
            set_on_fake(&lights, &known, LIGHTING_KNOWN_WAIT),
            Ok(json!({}))
        );
        assert!(
            start.elapsed() < std::time::Duration::from_secs(1),
            "no wait"
        );
    }
}

#[cfg(test)]
mod health_tests {
    use super::*;
    use crate::foxglove::health::{HealthRow, Level};

    #[test]
    fn health_rows_go_out_in_the_apis_words() {
        let rows = [
            HealthRow::new("screens", "Left screen", Level::Ok, "started"),
            HealthRow::new(
                "screens",
                "Right screen",
                Level::Fail,
                "2 art pushes failed (relay timeout or write failure)",
            ),
        ];
        let v = serde_json::to_value(health_json(&rows)).unwrap();
        assert_eq!(v["level"], "fail");
        assert_eq!(v["rows"][1]["item"], "Right screen");
        assert_eq!(v["rows"][1]["level"], "fail");
        assert_eq!(v["rows"][0]["level"], "ok");
        assert_eq!(
            serde_json::to_value(health_json(&[])).unwrap()["level"],
            "ok"
        );
    }
}
