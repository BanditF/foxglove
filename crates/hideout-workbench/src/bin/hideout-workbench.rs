//! `hideout.workbench`, the Workbench app the hub hosts (kind `service`). Started by the hub
//! with HIDEOUT_PIPE, HIDEOUT_TOKEN and HIDEOUT_INSTANCE; it opens no window. Between the hub's
//! messages it runs only the conversations' engines and their starts (A3 S3), and the local
//! route's warm-up with its one idle deadline (A3 S2b).

use std::io::BufReader;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use foxglove_plugin::hideout::{connect_pipe, Launch};
use hideout_acp::Limits;
use hideout_workbench::live::Input;
use hideout_workbench::live::Setup;
use hideout_workbench::route_local::real::RealMachine;
use hideout_workbench::route_local::warm::{Alarm, Warm};
use hideout_workbench::route_local::{LocalRoute, LocalSpec};
use hideout_workbench::search::Search;
use hideout_workbench::service::{self, Engine, Service, ID};
use hideout_workbench::settings;
use hideout_workbench::store::{self, Opened};

fn main() {
    // Read once, so no linker drops the mark (a `#[used]` static alone was gone from the
    // debug exe). Costs one pointer read.
    std::hint::black_box(&PACKAGE_MARK_KEPT);
    // (W3-2) `hideout-workbench.exe recall ...`: On-call's recall test writes its result and
    // exits. No window, no hub, no server; the rest of this file is the app.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("recall") {
        // (F6 S4) The folder the running app uses: the handed root, or the hub's app-data root
        // once the old folder was copied into it, else the old folder.
        let code = match store::live_data_dir() {
            Some((dir, _)) => {
                eprintln!("{ID}: recall uses {}", dir.display());
                hideout_workbench::recall::main(&args[1..], &dir)
            }
            None => {
                eprintln!(
                    "{ID}: no data folder to keep the model file in (or an unfinished copy is in the data root; not writing)"
                );
                1
            }
        };
        std::process::exit(code);
    }
    if let Err(e) = run() {
        eprintln!("{ID}: {e}");
        std::process::exit(1);
    }
}

/// [`hideout_workbench::PACKAGE_MARK`] kept in the program file whatever the optimiser does:
/// the deploy script reads it before it ships this exe beside Hideout.
#[used]
static PACKAGE_MARK_KEPT: [u8; hideout_workbench::PACKAGE_MARK.len()] =
    bytes_of(hideout_workbench::PACKAGE_MARK);

/// The bytes of `s` as an array (its length is `N`), at compile time: the mark lives in the
/// static itself, not behind a pointer.
const fn bytes_of<const N: usize>(s: &str) -> [u8; N] {
    let b = s.as_bytes();
    let mut out = [0u8; N];
    let mut i = 0;
    while i < N {
        out[i] = b[i];
        i += 1;
    }
    out
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    // (F6 S4) The hub's data root, when it hands one (checked by the SDK).
    let launch = Launch::from_env();
    let handed = launch.as_ref().and_then(|l| l.data_root.clone());
    let (dir, source) = store::data_dir_for_env(handed.as_deref()).ok_or(
        "no data folder: none of FOXGLOVE_CONFIG_DIR, HIDEOUT_DATA_ROOT, HIDEOUT_CONFIG_DIR, HIDEOUT_HOME and LOCALAPPDATA is set, or another hub than the user's started the app without its folder",
    )?;
    let mut root_lock = None;
    let mut folder_note = None;
    // (#2123 L3e) The older folder conversations were handed over from: a delete takes the
    // conversation's files there too.
    let mut old_folder = None;
    let lab = source == store::Source::Lab;
    let dir = match source {
        store::Source::Lab => dir,
        store::Source::OlderHub => {
            eprintln!("{ID}: older hub: using the old data folder");
            dir
        }
        store::Source::Handed | store::Source::OlderHubRoot => {
            if source == store::Source::OlderHubRoot {
                eprintln!("{ID}: older hub: using the data root found in its folder");
            }
            // Copies the old `<hub>\workbench` into the root once, before the store opens. The
            // root's lock is kept up to the store's open (no other Workbench gets in between).
            let old = store::hub_home().map(|h| h.join("workbench"));
            old_folder = old.clone();
            let (choice, line) = hideout_workbench::migrate::choose(&dir, old.as_deref());
            if let Some(line) = line {
                eprintln!("{ID}: {line}");
            }
            match choice {
                hideout_workbench::migrate::Choice::Open { dir, lock, note } => {
                    root_lock = lock;
                    folder_note = note;
                    dir
                }
                hideout_workbench::migrate::Choice::Refuse(why) => return Err(why.into()),
            }
        }
    };
    let (store, opened) =
        hideout_workbench::migrate::open_store(&dir, root_lock, folder_note, store::replace_file);
    // What the user must know is said on the Workbench page; the log names the case.
    if !matches!(opened, Opened::Fresh | Opened::Read) {
        eprintln!("{ID}: the conversation list opened as {opened:?}");
    }
    let route = LocalSpec::shipped();
    let model = route
        .model
        .first()
        .map(|m| m.name.clone())
        .unwrap_or_default();
    let spec = hideout_acp::claude_agent();
    let machine = Arc::new(RealMachine::new(&route));
    // One route for the warm-up and the engines' starts: one lock, one record of the load.
    // (SD2) The record of what it loaded, in its own data folder: a Workbench that was killed
    // leaves its model listed there for the next one to let go.
    // (G3a) This app's own resident file on the graphics card, in the folder the arbiter's data
    // names: what it holds, for the other apps that share the card. Nothing reads it yet.
    let arbiter = hideout_workbench::route_local::gpu::Arbiter::shipped();
    let me = std::process::id();
    let started = match hideout_workbench::route_local::Machine::process(&*machine, me) {
        hideout_workbench::route_local::Proc::Running { started } => Some(started),
        _ => None,
    };
    let own = hideout_workbench::route_local::gpu::ledger::Own::new(
        arbiter.gpu_dir(),
        arbiter.caps(),
        hideout_workbench::route_local::gpu::ledger::App::Workbench,
        (me, started),
        hideout_workbench::route_local::Machine::boot_secs(&*machine),
    );
    // (#2006) The load record is a file in the folder: only a folder that may be written gets
    // one (an unfinished copy in the root makes the old folder read-only, and a file there
    // would make the next start wipe the copy).
    let mut local = LocalRoute::new(route);
    if opened.writable() {
        local = local.with_record(dir.join(hideout_workbench::route_local::record::FILE));
    }
    let shared_route =
        Arc::new(Mutex::new(local.with_gpu(own).with_models(
            dir.join(hideout_workbench::route_local::models::FILE),
        )));
    // (A3 S6) `engine_install` in workbench.toml, else the hub's runtime folder for the pin.
    // (#2015) The data folder the app actually opened (`dir`), so a file somewhere else is never
    // read; a lab hub with no engine of its own falls back to the user's, read-only.
    let lookup = settings::engine_lookup(
        &dir,
        store::hub_home().as_deref(),
        hideout_workbench::search::local_app_data().as_deref(),
        &spec,
    );
    eprintln!("{}", hideout_workbench::live::engine_line(&lookup));
    let install = lookup.folder.clone();
    let setup = Setup {
        lookup: Some(lookup),
        config_dir: dir.join("engine").join(&spec.id),
        install,
        extra_args: Vec::new(),
        parent: None,
        limits: Limits::default(),
        machine: machine.clone(),
        route: shared_route.clone(),
        // (C5) Project search: its settings are read at every engine start (C4a).
        search: Some(Search::new(
            &dir,
            hideout_workbench::search::local_app_data(),
            hideout_workbench::search::user_home(),
        )),
        settings: Some(dir.join(settings::FILE)),
        spec,
    };
    let launch = launch.ok_or(
        "HIDEOUT_PIPE, HIDEOUT_TOKEN and HIDEOUT_INSTANCE are not set: the hub starts modules",
    )?;
    let (read, write) = connect_pipe(&launch.pipe)?;
    let app = Service::live(store, Engine::claude_local(&model), &launch.instance, setup)
        .with_folder_note(folder_note)
        .with_old_folder(old_folder)
        // (G4f) The Engines block for the picture and video maker: this PC is read when the page
        // is first in sight, never before, and nothing is downloaded or started by it.
        .with_maker(hideout_workbench::maker::Maker::shipped(dir.clone()));
    // (A3 S2b) The warm-up's news wakes the app's one loop through its channel.
    let tx = app.sender();
    let wake = Arc::new(move || {
        let _ = tx.send(Input::Wake);
    });
    let warm = Warm::shared(shared_route, machine, wake, Arc::new(Instant::now));
    let adopting = warm.clone();
    let mut app = app.with_local(warm, Alarm::default());
    // (#1848 row 3) Save a copy writes into the user's Pictures folder; a lab run, into its own
    // data folder.
    app.set_pictures_folder(if lab {
        Some(dir.join("Pictures"))
    } else {
        hideout_workbench::saved::user_pictures()
    });
    // (SD2) Takes over a dead Workbench's leftover loads; one list read, off the loop's thread.
    // The page doesn't say "asleep" until it has finished.
    adopting.adopting(true);
    let undo = adopting.clone();
    let started = std::thread::Builder::new()
        .name("workbench-adopt".into())
        .spawn(move || {
            adopting.adopt();
        });
    if started.is_err() {
        undo.adopting(false);
    }
    service::run(BufReader::new(read), write, &mut app, &launch.token)?;
    Ok(())
}
