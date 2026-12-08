//! `hideout.workbench`, the Workbench app the hub hosts (kind `service`). Started by the hub
//! with HIDEOUT_PIPE, HIDEOUT_TOKEN and HIDEOUT_INSTANCE; it opens no window. Between the hub's
//! messages it runs only the conversations' engines and their starts (A3 S3).

use std::io::BufReader;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use foxglove_plugin::hideout::{connect_pipe, Launch};
use hideout_acp::Limits;
use hideout_workbench::live::Setup;
use hideout_workbench::route_local::real::RealMachine;
use hideout_workbench::route_local::{LocalRoute, LocalSpec};
use hideout_workbench::service::{self, Engine, Service, ID};
use hideout_workbench::store::{self, Opened, Store};

fn main() {
    if let Err(e) = run() {
        eprintln!("{ID}: {e}");
        std::process::exit(1);
    }
}

/// Where the engine is installed: `engine_install` in `<data>\workbench.toml` (the setup writes
/// it; S6 adds the setting). None: Send says Claude isn't installed, with the next step.
fn engine_install(dir: &std::path::Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(dir.join("workbench.toml")).ok()?;
    let table: toml::Table = toml::from_str(&text).ok()?;
    table
        .get("engine_install")?
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let dir = store::data_dir()
        .ok_or("none of FOXGLOVE_CONFIG_DIR, HIDEOUT_HOME and LOCALAPPDATA is set")?;
    let (store, opened) = Store::open(&dir);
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
    let setup = Setup {
        config_dir: dir.join("engine").join(&spec.id),
        install: engine_install(&dir),
        extra_args: Vec::new(),
        parent: None,
        limits: Limits::default(),
        machine: Arc::new(RealMachine::new(&route)),
        route: Arc::new(Mutex::new(LocalRoute::new(route))),
        spec,
    };
    let launch = Launch::from_env().ok_or(
        "HIDEOUT_PIPE, HIDEOUT_TOKEN and HIDEOUT_INSTANCE are not set: the hub starts modules",
    )?;
    let (read, write) = connect_pipe(&launch.pipe)?;
    let mut app = Service::live(store, Engine::claude_local(&model), &launch.instance, setup);
    service::run(BufReader::new(read), write, &mut app, &launch.token)?;
    Ok(())
}
