//! Auto-update (#65): a check at startup and on demand, a signed manifest, a verified MSI
//! download, and a copied helper that runs the (per-user, no UAC) upgrade after the app exits.
//! A lab run (`lab_run`) asks nothing online: no check at its start, and every request is
//! refused before it leaves (#1528).
use foxglove_update::{Manifest, Release, Result, Transport};
use std::{path::PathBuf, sync::Mutex, time::Duration};
#[derive(Clone, Default)]
struct State {
    busy: bool,
    message: String,
    available: Option<(Manifest, String)>,
    /// The signed bytes of the manifest `available` came from (handed to the hub, #1179).
    signed: Option<foxglove_update::Signed>,
}
static STATE: Mutex<State> = Mutex::new(State {
    busy: false,
    message: String::new(),
    available: None,
    signed: None,
});
fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}
/// Repaints the settings window when a check or download starts or ends (#282): the worker
/// says when, instead of the UI redrawing every 200 ms while busy. Set by `group`.
static WAKE: std::sync::OnceLock<crate::ui_wake::UiWake> = std::sync::OnceLock::new();
fn wake() {
    if let Some(w) = WAKE.get() {
        w.request_repaint();
    }
}
fn key() -> Result<ed_key::Key> {
    ed_key::parse(include_str!("../../resources/update-key.pub"))
}
// Keep the cryptographic key type inferred outside this adapter.
mod ed_key {
    pub type Key = foxglove_update::PublicKey;
    pub fn parse(s: &str) -> foxglove_update::Result<Key> {
        foxglove_update::public_key(s)
    }
}
/// What a lab run's update requests answer (#1528).
const LAB_REFUSAL: &str = "This lab run doesn't ask the published update address";

struct Http;
impl Transport for Http {
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>> {
        if !url.starts_with("https://") {
            return Err("Update URL must use HTTPS".into());
        }
        // The one way out to the network for updates, so the one guard (#1528).
        if super::lab_run::lab_run() {
            return Err(LAB_REFUSAL.into());
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(120)))
            .https_only(true)
            .build()
            .into();
        Ok(agent
            .get(url)
            .header("User-Agent", "Foxglove-updater")
            .call()?
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()?)
    }
}
/// The `[updates]` section of the settings store.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct UpdateSettings {
    check_at_startup: bool,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        UpdateSettings {
            check_at_startup: true,
        }
    }
}

fn startup_enabled() -> bool {
    super::store::section(STORE_OWNER, "updates")
        .load_or_migrate(|| {
            // The old updates.ini, from before the store.
            let ini = crate::settings::Settings::config_file_path()?.with_file_name("updates.ini");
            let on = ini::Ini::load_from_file(&ini)
                .ok()?
                .section(Some("updates"))?
                .get("check_at_startup")?
                .parse()
                .ok()?;
            Some((
                UpdateSettings {
                    check_at_startup: on,
                },
                vec![ini],
            ))
        })
        .check_at_startup
}
fn folder() -> Result<PathBuf> {
    let p = match super::store::test_sandbox() {
        // A test build stays in its own folder, never %LOCALAPPDATA%\Foxglove.
        Some(dir) => dir.join("updates"),
        None => {
            PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is unavailable")?)
                .join("Foxglove")
                .join("updates")
        }
    };
    std::fs::create_dir_all(&p)?;
    Ok(p)
}
/// The helper's last argument in the hub's module mode: install, but don't start the app.
#[cfg(windows)]
const NO_RESTART: &str = "--no-restart";

pub fn start() {
    // A lab run leaves the user's own update folder alone (#1526): its last error is the user's
    // Foxglove's to read and clear. (A test build's folder is its own, above.)
    let own = cfg!(test) || !super::lab_run::lab_run();
    if let Some(p) = folder().ok().filter(|_| own) {
        if let Ok(error) = std::fs::read_to_string(p.join("error.txt")) {
            state().message = error;
            let _ = std::fs::remove_file(p.join("error.txt"));
        }
    }
    // A lab run starts no check of its own (#1528).
    if !super::lab_run::lab_run() && key().is_ok() && startup_enabled() {
        let _ = std::thread::Builder::new()
            .name("update-startup".into())
            .spawn(|| {
                std::thread::sleep(Duration::from_secs(4));
                check();
            });
    }
}
fn check() {
    if key().is_err() {
        state().message = "Automatic updates are off in this version".into();
        return;
    }
    {
        let mut s = state();
        if s.busy {
            return;
        }
        s.busy = true;
        s.message = "Checking for updates…".into();
    }
    wake();
    worker(|| {
        let mut releases = Vec::new();
        for page in 1..=100 {
            let batch: Vec<Release> = serde_json::from_slice(&Http.get(&format!("https://api.github.com/repos/BanditF/foxglove/releases?per_page=100&page={page}"), 8*1024*1024)?)?;
            let done = batch.len() < 100;
            releases.extend(batch);
            if done {
                break;
            }
            if page == 100 {
                return Err("Too many release pages".into());
            }
        }
        let found =
            foxglove_update::check_signed(&Http, &releases, env!("CARGO_PKG_VERSION"), &key()?)?;
        let (available, signed) = match found {
            Some((m, page, signed)) => (Some((m, page)), Some(signed)),
            None => (None, None),
        };
        let mut s = state();
        s.message = if available.is_some() {
            "Update available"
        } else {
            "You are up to date"
        }
        .into();
        s.available = available;
        s.signed = signed;
        Ok(())
    });
}
fn worker(work: impl FnOnce() -> Result<()> + Send + 'static) {
    if let Err(e) = std::thread::Builder::new()
        .name("foxglove-update".into())
        .spawn(move || {
            let result = work();
            {
                let mut s = state();
                s.busy = false;
                if let Err(e) = result {
                    s.message = e.to_string();
                }
            }
            wake();
        })
    {
        let mut s = state();
        s.busy = false;
        s.message = e.to_string();
    }
}
/// What the Startup and updates section says now, for the window's live region: it is the
/// section's own line ("Checking for updates…", the result, an error), said when it changes.
pub fn spoken() -> Option<String> {
    Some(super::announce::brief(&state().message)).filter(|m| !m.is_empty())
}
pub fn available_version() -> Option<String> {
    state().available.as_ref().map(|(m, _)| m.version.clone())
}
/// Where releases are published, for builds that can't update themselves.
const RELEASES_PAGE: &str = "https://github.com/BanditF/foxglove/releases";

pub fn group(ui: &mut egui::Ui) {
    let _ = WAKE.set(crate::ui_wake::UiWake::from_ctx(ui.ctx()));
    // The window theme (#390), then starting with Windows and the version.
    super::settings_ui::section(ui, "Appearance", super::theme::picker);
    super::settings_ui::section(ui, "Startup and updates", |ui| {
        super::autostart::checkbox(ui);
        let version = format!("Foxglove {}", env!("CARGO_PKG_VERSION"));
        // Builds without the release signing key (0.1) can't verify an update, so they don't
        // offer one: they point at the release page instead.
        if key().is_err() {
            ui.horizontal(|ui| {
                ui.label(version);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.hyperlink_to("Releases on GitHub", RELEASES_PAGE);
                });
            });
            ui.weak(
                "Automatic updates are off in this version. New versions are published on GitHub.",
            );
            return;
        }
        let s = state().clone();
        ui.horizontal(|ui| {
            ui.label(version);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(!s.busy, egui::Button::new("Check now"))
                    .clicked()
                {
                    check();
                }
            });
        });
        if !s.message.is_empty() {
            ui.weak(&s.message);
        }
        let mut enabled = startup_enabled();
        if ui
            .checkbox(&mut enabled, "Check for updates at startup")
            .changed()
        {
            let result = super::store::section(STORE_OWNER, "updates").save(&UpdateSettings {
                check_at_startup: enabled,
            });
            if let Err(e) = result {
                state().message = e.to_string();
            }
        }
        if let Some((m, url)) = s.available {
            ui.label(&m.notes);
            ui.hyperlink_to("View release", url);
            #[cfg(windows)]
            if ui
                .add_enabled(
                    !s.busy,
                    egui::Button::new(format!("Install v{}", m.version)),
                )
                .clicked()
            {
                state().busy = true;
                worker(move || {
                    state().message = "Downloading installer…".into();
                    let p = folder()?.join("foxglove-x64.msi");
                    let bytes = Http.get(&m.msi.url, m.msi.size)?;
                    std::fs::write(&p, bytes)?;
                    foxglove_update::verify_file(&p, &m.msi)?;
                    let exe = std::env::current_exe()?;
                    let helper = folder()?.join("foxglove-update-helper.exe");
                    std::fs::copy(&exe, &helper)?;
                    // In the hub's module mode the helper doesn't start a plain copy: the exit
                    // below is planned and the supervisor starts the module again (#1143 P7).
                    let module = super::hub_link::module_mode();
                    // In module mode the hub keeps the permission grant across this update
                    // if it can check the release's signature itself (#1179); a failure here
                    // only means the grant is asked for again.
                    if module {
                        let signed = state().signed.clone();
                        if let Some(signed) = signed {
                            let _ = foxglove_update::handoff::write(&folder()?, &signed);
                        }
                    }
                    let mut cmd = std::process::Command::new(helper);
                    cmd.arg("--apply-update")
                        .arg(p)
                        .arg("--pid")
                        .arg(std::process::id().to_string())
                        .arg("--restart")
                        .arg(exe);
                    if module {
                        cmd.arg(NO_RESTART);
                    }
                    cmd.spawn()?;
                    if module {
                        super::hub_link::planned_exit("an update is being installed");
                    }
                    std::process::exit(0);
                });
            }
        }
    });
}
#[cfg(not(windows))]
pub fn helper_entry() -> bool {
    false
}
#[cfg(windows)]
pub fn helper_entry() -> bool {
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_none_or(|a| a != "--apply-update") {
        return false;
    }
    let run = || -> Result<()> {
        use windows::core::{w, PCWSTR};
        use windows::Win32::{
            Foundation::{CloseHandle, WAIT_OBJECT_0},
            System::Threading::{
                GetExitCodeProcess, OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
            },
            UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
        };
        let plain = args.len() == 7;
        let no_restart = args.len() == 8 && args[7] == NO_RESTART;
        if !(plain || no_restart) || args[3] != "--pid" || args[5] != "--restart" {
            return Err("Invalid update helper arguments".into());
        }
        let pid: u32 = args[4].to_str().ok_or("Invalid PID")?.parse()?;
        unsafe {
            if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                let wait = WaitForSingleObject(process, 60000);
                let _ = CloseHandle(process);
                if wait != WAIT_OBJECT_0 {
                    return Err("Timed out waiting for Foxglove to exit".into());
                }
            }
            let msi = PathBuf::from(&args[2]);
            let path = msi.to_str().ok_or("Invalid installer path")?;
            if path.contains('"') {
                return Err("Invalid installer path".into());
            }
            let params: Vec<u16> = format!("/i \"{path}\" /passive /norestart")
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let mut info = SHELLEXECUTEINFOW {
                cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOCLOSEPROCESS,
                // Foxglove (#444): the MSI is per user, so no UAC. (A per-machine MSI would
                // still ask for it itself.)
                lpVerb: w!("open"),
                lpFile: w!("msiexec.exe"),
                lpParameters: PCWSTR(params.as_ptr()),
                nShow: 1,
                ..Default::default()
            };
            ShellExecuteExW(&mut info)?;
            WaitForSingleObject(info.hProcess, u32::MAX);
            let mut code = 1;
            let result = GetExitCodeProcess(info.hProcess, &mut code);
            let _ = CloseHandle(info.hProcess);
            result?;
            if code != 0 && code != 3010 {
                return Err(format!("Windows Installer failed ({code})").into());
            }
        }
        Ok(())
    };
    if let Err(e) = run() {
        if let Ok(p) = folder() {
            let _ = std::fs::write(p.join("error.txt"), format!("Update failed: {e}"));
        }
    }
    // Module mode (#1143 P7): the supervisor restarts the module; no plain copy starts here.
    if args.len() != 8 {
        if let Some(exe) = args.get(6) {
            let _ = std::process::Command::new(exe).spawn();
        }
    }
    true
}

/// The feature that owns this file's store sections.
const STORE_OWNER: &str = "foxglove.firmware";

#[cfg(test)]
mod tests {
    /// A test build's update folder is in the test folder, never %LOCALAPPDATA%\Foxglove.
    #[test]
    fn the_update_folder_stays_in_the_test_folder() {
        let p = super::folder().unwrap();
        assert!(
            p.starts_with(crate::foxglove::store::test_sandbox().unwrap()),
            "{}",
            p.display()
        );
    }

    /// #1528: a test build is a lab run, and its requests are refused before any leaves.
    #[test]
    fn a_lab_run_asks_no_update_address() {
        use foxglove_update::Transport;
        let url = "https://api.github.com/repos/BanditF/foxglove/releases";
        let refused = super::Http.get(url, 1).unwrap_err();
        assert_eq!(refused.to_string(), super::LAB_REFUSAL);
        // The HTTPS rule still comes first.
        let plain = super::Http.get("http://127.0.0.1:9/", 1).unwrap_err();
        assert!(plain.to_string().contains("HTTPS"));
    }
}
