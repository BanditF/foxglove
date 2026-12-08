//! `hideout.workbench`, the Workbench app the hub hosts (kind `service`). Started by the hub
//! with HIDEOUT_PIPE, HIDEOUT_TOKEN and HIDEOUT_INSTANCE; it opens no window and runs nothing
//! between the hub's messages.

use foxglove_plugin::hideout::connect_env;
use hideout_workbench::service::{self, Engine, Service, ID};
use hideout_workbench::store::{self, Opened, Store};

/// The local route's model name until S3 reads the route's data (`routes/local.toml`, S2).
const LOCAL_MODEL: &str = "qwen/qwen4-35b-a3b";

fn main() {
    if let Err(e) = run() {
        eprintln!("{ID}: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let dir = store::data_dir().ok_or("neither FOXGLOVE_CONFIG_DIR nor LOCALAPPDATA is set")?;
    let (store, opened) = Store::open(&dir);
    match opened {
        Opened::FromBackup => eprintln!("{ID}: the conversation list was read from its backup"),
        Opened::SetAside(_) => eprintln!("{ID}: a broken conversation list was moved aside"),
        Opened::Newer(v) => eprintln!("{ID}: the conversation list is version {v}; not written"),
        Opened::Stuck => eprintln!("{ID}: a broken conversation list can't be moved aside"),
        Opened::Fresh | Opened::Read => {}
    }
    let (mut session, launch) = connect_env()?;
    let mut app = Service::new(store, Engine::claude_local(LOCAL_MODEL), &launch.instance);
    service::serve(&mut session, &mut app, &launch.token)?;
    Ok(())
}
