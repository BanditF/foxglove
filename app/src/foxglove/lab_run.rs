//! Whether this run is a lab or test run, and what such a run may not reach (#1519, #1526).
//!
//! A Foxglove whose settings folder is set (`FOXGLOVE_CONFIG_DIR`) and isn't the real one, and
//! every test build, is a lab or test run: it is somebody's experiment beside the user's own
//! Foxglove, on the user's PC. How the process was started decides, once, at start; nothing a
//! script has to remember. Such a run keeps its hands off what belongs to the user:
//! - Wallpaper Engine (`wallpaper_engine::reach`, #1519);
//! - **the PC's audio (#1526): no volume or mute of a real device or app is changed**, master
//!   volume is never engaged and no journal claims the user's sessions ([`start`], which tells
//!   `foxglove_panel::audio_reach`, the guard at the Core Audio calls themselves);
//! - **the keyboard and the PC's lights (#1528): none is listed, opened or written**, so no
//!   keyboard is held and no firmware is sent ([`start`], which tells
//!   `foxglove_devices::reach`, the guard at the device calls themselves). Each has its own
//!   switch ([`REAL_KEYBOARD`], [`REAL_LIGHTS`]); one never opens the other;
//! - the user's own local API pipe name is never served (`api`, `foxglove_plugin_host::pipe`);
//! - **the user's desktop (#1528): no window is put on it and none takes the foreground**
//!   ([`windows`]: the overlay is made but kept off the screen, Settings doesn't open, a start
//!   failure is only logged), **and no tray icon is added** ([`tray()`]). Each has its own switch
//!   ([`REAL_WINDOWS`], [`REAL_TRAY`]); one never opens the other. Keeping the overlay off the
//!   screen is done on Windows only;
//! - **no notification reaches the user** (no toast, none through the wallpaper) and the
//!   notification identity in the user's registry isn't written (`notice`); no switch opens this;
//! - **the published update and plugin catalogue addresses aren't asked** (`update`,
//!   `catalog_refresh`; a catalogue served on this PC's loopback address still is); no switch
//!   opens this either;
//! - smaller things asked here with [`lab_run`]: no fresh copy after a GPU reset, and the real
//!   update folder isn't read.
//!
//! One thing only such a run answers: the display watcher's lab hook (`overlay_restore`), a
//! private window message counted as a change of monitors.
//!
//! A normal run (no `FOXGLOVE_CONFIG_DIR`, or it names the real folder) is unchanged.
//!
//! "Isn't the real one" means exactly that here: not the real settings folder and not the folder
//! that holds it. A folder inside either, or on a network drive, is still a lab run. The pipe's
//! approver and the plugin auto-install hook refuse those folders too
//! (`pipe_run::in_settings_tree`, `pipe_run::on_network`); this rule must not, because a normal
//! run would reach the user's own pipe name, keyboard, lights and audio.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use foxglove_devices::reach::{self as device_reach, Class};
use foxglove_panel::audio_reach::{self, Reach};

/// On-call's explicit switch: with `1`, a lab run may set the real default communications
/// microphone's mute (the lab cases that exercise exactly that: `scripts/lab/mic_mute.py`,
/// `scripts/lab/api_tools.py`). Never an output volume; means nothing in a normal run.
pub const REAL_MIC: &str = "FOXGLOVE_LAB_REAL_MIC";

/// On-call's explicit switch: with `1`, a lab run may open and write the real keyboard (the lab
/// cases that need it pass `real_keyboard=True` to `scripts/lab/labkit.py`, which drops this
/// from every other case). Means nothing in a normal run.
pub const REAL_KEYBOARD: &str = "FOXGLOVE_LAB_REAL_KEYBOARD";

/// On-call's explicit switch: with `1`, a lab run may open and write the PC's and the case's
/// real lights (`scripts/lab/api_tools.py`). Means nothing in a normal run, and never opens the
/// keyboard.
pub const REAL_LIGHTS: &str = "FOXGLOVE_LAB_REAL_LIGHTS";

/// On-call's explicit switch: with `1`, a lab run puts its windows on the desktop as a normal run
/// does: the overlay is shown, Settings opens, and a start failure is said in a message box (the
/// lab cases that need it pass `real_windows=True` to `scripts/lab/labkit.py`; a launch onto the
/// lab's own hidden desktop sets it too). Means nothing in a normal run, and never adds the tray
/// icon.
pub const REAL_WINDOWS: &str = "FOXGLOVE_LAB_REAL_WINDOWS";

/// On-call's explicit switch: with `1`, a lab run adds its tray icon
/// (`scripts/lab/overlay_tray.py`). Means nothing in a normal run, and never shows a window.
pub const REAL_TRAY: &str = "FOXGLOVE_LAB_REAL_TRAY";

/// What a lab run's start says when the keyboard is off.
pub const KEYBOARD_OFF: &str = "Foxglove: keyboard: off for this run (a lab or test run); no keyboard is opened, held or updated";
/// What a lab run's start says when the lab's keyboard switch opened the keyboard.
pub const KEYBOARD_ON: &str =
    "Foxglove: keyboard: the real keyboard is used in this lab run (the lab's keyboard switch)";
/// What a lab run's start says when the PC's lights are off.
pub const LIGHTS_OFF: &str = "Foxglove: lights: off for this run (a lab or test run); no light of the PC or the case is opened or changed";
/// What a lab run's start says when the lab's lights switch opened the PC's lights.
pub const LIGHTS_ON: &str =
    "Foxglove: lights: the PC's real lights are used in this lab run (the lab's lights switch)";
/// What a lab run's start says when it shows no windows.
pub const WINDOWS_OFF: &str =
    "Foxglove: windows: off for this run (a lab or test run); none is put on the desktop";
/// What a lab run's start says when the lab's window switch lets its windows show.
pub const WINDOWS_ON: &str =
    "Foxglove: windows: shown on the desktop in this lab run (the lab's window switch)";
/// What a lab run's start says when it adds no tray icon.
pub const TRAY_OFF: &str = "Foxglove: tray icon: none in this run (a lab or test run)";
/// What a lab run's start says when the lab's tray switch lets it add one.
pub const TRAY_ON: &str = "Foxglove: tray icon: added in this lab run (the lab's tray switch)";
/// What every lab run's start says about notifications.
pub const NOTICES_OFF: &str = "Foxglove: notifications: off for this run (a lab or test run); none is shown and none is registered with Windows";
/// What every lab run's start says about the published update and catalogue addresses.
pub const ONLINE_OFF: &str = "Foxglove: updates and the plugin catalogue: the published ones aren't asked in this run (a lab or test run)";

/// Whether this process was started as a lab or test run: its settings folder is set and isn't
/// the real one (see the module's words). Read once.
pub fn lab_run() -> bool {
    static LAB: OnceLock<bool> = OnceLock::new();
    *LAB.get_or_init(|| {
        let config_dir = match super::store::test_sandbox() {
            Some(dir) => Some(dir.to_path_buf()),
            None => std::env::var_os("FOXGLOVE_CONFIG_DIR").map(PathBuf::from),
        };
        let real = directories::ProjectDirs::from("", "", "Foxglove")
            .map(|d| d.config_dir().to_path_buf());
        lab_run_as(config_dir.as_deref(), real.as_deref())
    })
}

/// [`lab_run`]'s rule: `config_dir` is the folder the run was pointed at (if any), `real` the
/// user's own.
fn lab_run_as(config_dir: Option<&Path>, real: Option<&Path>) -> bool {
    config_dir.is_some_and(|dir| !real.is_some_and(|real| real_settings_folder(dir, real)))
}

/// `dir` is the real settings folder `real` or the folder that holds it: equal, nothing wider.
fn real_settings_folder(dir: &Path, real: &Path) -> bool {
    let same = |a: &Path, b: &Path| {
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        canon(a) == canon(b)
            || a.to_string_lossy()
                .eq_ignore_ascii_case(&b.to_string_lossy())
    };
    same(dir, real) || real.parent().is_some_and(|p| same(dir, p))
}

/// Says, once and before anything follows the audio, what this run may do with the PC's real
/// volumes and mutes; one log line when that isn't everything. Until this is called nothing is
/// allowed (`foxglove_panel::audio_reach`).
pub fn start() -> Reach {
    // First: a second start of this folder may look for it at once.
    keep_pid();
    let real_mic = real_mic_asked(cfg!(test), std::env::var_os(REAL_MIC).as_deref());
    let reach = audio_reach::set(audio_reach::decide(lab_run(), real_mic));
    #[cfg(not(test))]
    match reach {
        Reach::Real => {}
        Reach::Mic => eprintln!(
            "Foxglove: audio: off for this run (a lab or test run); only the microphone's mute may be set (the lab's microphone switch)"
        ),
        Reach::Off => eprintln!(
            "Foxglove: audio: off for this run (a lab or test run); no volume or mute is changed"
        ),
    }
    start_devices();
    start_desktop();
    say_hidden_notice();
    reach
}

/// Says what this run may put on the user's desktop and ask online: one fixed log line for each
/// in a lab run.
fn start_desktop() {
    if lab_run() && !cfg!(test) {
        for line in [
            if windows() { WINDOWS_ON } else { WINDOWS_OFF },
            if tray() { TRAY_ON } else { TRAY_OFF },
            NOTICES_OFF,
            ONLINE_OFF,
        ] {
            eprintln!("{line}");
        }
    }
}

/// The file a test copy writes its process id to, in its own settings folder (#1537).
const PID_FILE: &str = "running.pid";

/// Where a run's [`PID_FILE`] is: beside a lab run's settings file. None in a normal run, whose
/// folder never gets one.
fn pid_file(lab: bool, settings: Option<&Path>) -> Option<PathBuf> {
    if !lab {
        return None;
    }
    Some(settings?.parent()?.join(PID_FILE))
}

/// This run's [`pid_file`]; none in a test build, whose tests pass their own.
fn own_pid_file() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    pid_file(lab_run(), super::store::path().as_deref())
}

/// Writes `pid` to `file`, removing an earlier copy's file first. If the removal and the write
/// both fail, the old id stays: a second start checks an id before it prints it ([`the_writer`]).
fn write_pid(file: &Path, pid: u32) -> std::io::Result<()> {
    let _ = std::fs::remove_file(file);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(file, pid.to_string())
}

/// The process id in `file`, if it can be read as one.
fn read_pid(file: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(file).ok()?;
    text.trim().parse().ok().filter(|pid| *pid != 0)
}

/// Removes `file` if it still holds `pid`: another copy's stays.
fn remove_pid(file: &Path, pid: u32) {
    if read_pid(file) == Some(pid) {
        let _ = std::fs::remove_file(file);
    }
}

/// Writes this lab run's process id. Without the file a second start points at the log instead.
fn keep_pid() {
    if let Some(file) = own_pid_file() {
        if let Err(e) = write_pid(&file, std::process::id()) {
            eprintln!("Foxglove: can't write {PID_FILE}: {e}");
        }
    }
}

/// Removes this run's process id on a clean exit (`quit::hand_back`).
pub fn forget_pid() {
    if let Some(file) = own_pid_file() {
        remove_pid(&file, std::process::id());
    }
}

/// What Windows says about a live process: its program's path and when it was created (a file
/// time).
#[cfg(any(windows, test))]
struct Process {
    image: String,
    created: u64,
}

/// `pid`, read from a file last written at the file time `written`, if it still names the copy
/// that wrote it: a live process (`found`) of this program (`own_image`), created no later than
/// that. A later one only reuses the id.
#[cfg(any(windows, test))]
fn the_writer(pid: u32, written: u64, found: Option<&Process>, own_image: &str) -> Option<u32> {
    let found = found?;
    (found.image.eq_ignore_ascii_case(own_image) && found.created <= written).then_some(pid)
}

/// The live process with id `pid`; none when it has exited or can't be asked about.
#[cfg(windows)]
fn process(pid: u32) -> Option<Process> {
    use ::windows::core::PWSTR;
    use ::windows::Win32::Foundation::{CloseHandle, FILETIME, STILL_ACTIVE};
    use ::windows::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW,
        PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let mut code = 0u32;
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: queries into locals of the stated sizes; the handle is closed exactly once.
    let (live, image, times) = unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let live = GetExitCodeProcess(handle, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
        let image = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let times = GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user);
        let _ = CloseHandle(handle);
        (live, image, times)
    };
    if !live || image.is_err() || times.is_err() {
        return None;
    }
    Some(Process {
        image: String::from_utf16_lossy(&buf[..len as usize]),
        created: (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime),
    })
}

/// The id in `file`, once Windows confirms it is [`the_writer`]'s.
#[cfg(windows)]
fn confirmed_pid(file: &Path) -> Option<u32> {
    use std::os::windows::fs::MetadataExt;
    // The time before the id: a file replaced in between then fails the check.
    let written = std::fs::metadata(file).ok()?.last_write_time();
    let pid = read_pid(file)?;
    let own = process(std::process::id())?;
    the_writer(pid, written, process(pid).as_ref(), &own.image)
}

/// The process id of the copy running on this run's settings folder: its file's, if confirmed.
#[cfg(windows)]
pub fn running_pid() -> Option<u32> {
    confirmed_pid(&own_pid_file()?)
}

/// The notice's line that stops the copy with process id `pid` (#1537).
pub(super) fn stop_line(pid: u32) -> String {
    format!("To stop it, run: Stop-Process -Id {pid}")
}

/// What a test copy with no tray icon says at its start (#1537): how to stop it, and how to see
/// it next time. None for a normal run, a test build and a copy with a tray icon.
fn hidden_notice(
    lab: bool,
    windows: bool,
    tray: bool,
    test_build: bool,
    pid: u32,
) -> Option<[String; 4]> {
    if !lab || tray || test_build {
        return None;
    }
    let [what, next, run] = if windows {
        [
            "Foxglove test copy is running with no tray icon, so it can't be quit from the tray.",
            "To add the tray icon next time, run this line before you start it:",
            r#"$env:FOXGLOVE_LAB_REAL_TRAY = "1""#,
        ]
    } else {
        [
            "Foxglove test copy is running with no window and no tray icon.",
            "To see it next time, run these two lines before you start it:",
            r#"$env:FOXGLOVE_LAB_REAL_WINDOWS = "1"; $env:FOXGLOVE_LAB_REAL_TRAY = "1""#,
        ]
    };
    Some([what.into(), stop_line(pid), next.into(), run.into()])
}

/// Says [`hidden_notice`], once, at start.
fn say_hidden_notice() {
    let pid = std::process::id();
    if let Some(lines) = hidden_notice(lab_run(), windows(), tray(), cfg!(test), pid) {
        super::app_log::notice(&lines);
    }
}

/// Whether this run may put its windows on the desktop and take the foreground: every normal
/// run, and a lab run only by its switch ([`REAL_WINDOWS`]). Read once.
pub fn windows() -> bool {
    static ALLOWED: OnceLock<bool> = OnceLock::new();
    *ALLOWED.get_or_init(|| {
        let asked = switch_asked(cfg!(test), std::env::var_os(REAL_WINDOWS).as_deref());
        desktop_allowed(lab_run(), asked)
    })
}

/// Whether this run may add a tray icon: every normal run, and a lab run only by its switch
/// ([`REAL_TRAY`]). Read once.
pub fn tray() -> bool {
    static ALLOWED: OnceLock<bool> = OnceLock::new();
    *ALLOWED.get_or_init(|| {
        let asked = switch_asked(cfg!(test), std::env::var_os(REAL_TRAY).as_deref());
        desktop_allowed(lab_run(), asked)
    })
}

/// [`windows`]'s and [`tray()`]'s rule.
fn desktop_allowed(lab: bool, asked: bool) -> bool {
    !lab || asked
}

/// Says what this run may do with the real keyboard and the PC's real lights, each by its own
/// switch; one fixed log line per class in a lab run. Until this is called neither is allowed
/// (`foxglove_devices::reach`).
fn start_devices() {
    let lab = lab_run();
    for (class, name, off, on) in [
        (Class::Keyboard, REAL_KEYBOARD, KEYBOARD_OFF, KEYBOARD_ON),
        (Class::Lights, REAL_LIGHTS, LIGHTS_OFF, LIGHTS_ON),
    ] {
        let asked = switch_asked(cfg!(test), std::env::var_os(name).as_deref());
        let reach = device_reach::set(class, device_reach::decide(lab, asked));
        let line = match reach {
            device_reach::Reach::Real => on,
            device_reach::Reach::Off => off,
        };
        if lab && !cfg!(test) {
            eprintln!("{line}");
        }
    }
}

/// Whether this run may open and write the real keyboard (`foxglove_devices::reach`).
pub fn keyboard() -> bool {
    device_reach::allowed(Class::Keyboard)
}

/// Whether this run may open and write the PC's and the case's real lights.
pub fn lights() -> bool {
    device_reach::allowed(Class::Lights)
}

/// `Ok` when this run may open and write the real keyboard; the fixed refusal otherwise.
pub fn keyboard_guard() -> Result<(), &'static str> {
    device_reach::guard(Class::Keyboard)
}

/// `Ok` when this run may open and write the PC's real lights; the fixed refusal otherwise.
pub fn lights_guard() -> Result<(), &'static str> {
    device_reach::guard(Class::Lights)
}

/// What a lab run's start says when it leaves the local API out.
pub const PIPE_REFUSED: &str = "Foxglove: local API: off for this run (a lab or test run was not given its own name); the lab's start gives each run its own";

/// Whether a lab switch counts: only its value `1`, and never in a test build, whatever the
/// environment of the shell that runs the tests says.
fn switch_asked(test_build: bool, value: Option<&std::ffi::OsStr>) -> bool {
    !test_build && value.is_some_and(|v| v == "1")
}

/// Whether the lab's microphone switch counts: only its value `1`, and never in a test build,
/// whatever the environment of the shell that runs the tests says.
fn real_mic_asked(test_build: bool, value: Option<&std::ffi::OsStr>) -> bool {
    switch_asked(test_build, value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use foxglove_panel::audio_reach::Target;

    /// A normal run stays a normal run: no folder named, or the real one (itself, in another
    /// case, or its parent, which is what `FOXGLOVE_CONFIG_DIR` names).
    #[test]
    fn only_a_run_pointed_at_another_folder_is_a_lab_run() {
        let real = Path::new(r"C:\Users\someone\AppData\Roaming\Foxglove\config");
        assert!(!lab_run_as(None, Some(real)));
        assert!(!lab_run_as(None, None));
        assert!(!lab_run_as(Some(real), Some(real)));
        assert!(!lab_run_as(
            Some(Path::new(
                r"c:\users\SOMEONE\appdata\roaming\foxglove\CONFIG"
            )),
            Some(real)
        ));
        assert!(!lab_run_as(real.parent(), Some(real)));
        assert!(lab_run_as(
            Some(Path::new(r"C:\Users\someone\AppData\Local\Temp\lab-1")),
            Some(real)
        ));
        // And what follows for the audio: everything in a normal run, nothing in a lab run.
        let normal = audio_reach::decide(lab_run_as(None, Some(real)), false);
        assert_eq!(normal, Reach::Real);
        assert!(normal.allows(Target::Output) && normal.allows(Target::Mic));
        let lab = audio_reach::decide(lab_run_as(Some(Path::new(r"C:\lab")), Some(real)), false);
        assert_eq!(lab, Reach::Off);
    }

    /// A folder inside the user's settings tree stays a lab run here, so it keeps its hands off
    /// the user's pipe name and devices, while the pipe's approver and the auto-install hook
    /// give it nothing a test folder gets. Both rules are pinned.
    #[test]
    fn a_folder_inside_the_settings_tree_is_still_a_lab_run() {
        use crate::foxglove::pipe_run::{decide, Decided};
        use crate::foxglove::plugin_install::autoinstall_allowed;
        use std::ffi::OsStr;
        // Built with joins, so the paths are real ones on Linux too (CI).
        let tree = crate::scratch::temp_dir()
            .join(format!("foxglove-lab-run-{}", std::process::id()))
            .join("Foxglove");
        let real = tree.join("config");
        let real = real.as_path();
        for dir in [
            real.join("lab"),
            real.join("a").join("b").join("c"),
            tree.join("lab"),
        ] {
            assert!(lab_run_as(Some(&dir), Some(real)), "{dir:?}");
            assert!(
                matches!(
                    decide(Some(OsStr::new("1")), Some(&dir), Some(real)),
                    Decided::Refused(_)
                ),
                "{dir:?}"
            );
            assert!(autoinstall_allowed(true, Some(&dir), Some(real)).is_err());
        }
        // A real folder that isn't known leaves a pointed-at run a lab run, as before.
        assert!(lab_run_as(Some(Path::new(r"C:\lab")), None));
        // And a folder on a network drive is a lab run here, refused by the other two.
        let shared = Path::new(r"\\server\share\lab");
        assert!(lab_run_as(Some(shared), Some(real)));
        assert!(matches!(
            decide(Some(OsStr::new("1")), Some(shared), Some(real)),
            Decided::Refused(_)
        ));
        assert!(autoinstall_allowed(true, Some(shared), Some(real)).is_err());
    }

    /// Every folder the pipe's approver accepts as a lab run's is also a lab run here, so the lab
    /// rule is never served on the user's own pipe name.
    #[test]
    fn every_folder_the_approver_accepts_is_a_lab_run() {
        use crate::foxglove::pipe_run::{decide, Decided};
        use std::ffi::OsStr;
        let base = crate::scratch::temp_dir()
            .join(format!("foxglove-lab-everywhere-{}", std::process::id()));
        let tree = base.join("Foxglove");
        let real = tree.join("config");
        std::fs::create_dir_all(&real).unwrap();
        let candidates = [
            base.clone(),
            base.join("lab"),
            base.join("lab").join("config"),
            base.join("Foxglove-lab"),
            base.join("Foxglovex").join("config"),
            base.join("lab").join("..").join("elsewhere"),
            // The real %TEMP%: a path to judge, nothing made.
            std::env::temp_dir(),
            PathBuf::from("relative-lab"),
            PathBuf::from(r"\\server\share\lab"),
            real.clone(),
            tree.clone(),
            real.join("lab"),
            real.join("..").join("config"),
        ];
        let mut accepted = 0;
        for dir in &candidates {
            let decided = decide(Some(OsStr::new("1")), Some(dir), Some(&real));
            if decided == Decided::Lab {
                accepted += 1;
                assert!(lab_run_as(Some(dir), Some(&real)), "{dir:?}");
            }
        }
        assert!(accepted >= 6, "{accepted}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Every test build is a lab run, and saying so at start leaves the real audio out of reach:
    /// the local API's microphone mute is refused before any device is looked for.
    #[test]
    fn a_test_build_never_reaches_the_real_audio() {
        assert!(lab_run());
        let reach = start();
        assert_ne!(reach, Reach::Real);
        assert!(!reach.allows(Target::Output));
        assert_eq!(reach, Reach::Off);
        assert_eq!(audio_reach::reach(), reach);
        assert_eq!(
            foxglove_panel::mic::set_mute(true),
            Err(audio_reach::REFUSED.to_string())
        );
        assert!(foxglove_panel::sessions::output().is_err());
    }

    /// The lab's microphone switch is for a lab copy On-call starts, never for a test build:
    /// tests run in whatever shell, and that shell's environment must not arm them.
    #[test]
    fn a_test_build_ignores_the_microphone_switch() {
        use std::ffi::OsStr;
        let one = Some(OsStr::new("1"));
        assert!(real_mic_asked(false, one));
        assert!(!real_mic_asked(true, one));
        assert!(!real_mic_asked(false, None));
        assert!(!real_mic_asked(false, Some(OsStr::new("true"))));
        // And `start` asks with this build's own answer, not a constant.
        let src = include_str!("lab_run.rs");
        assert!(src.contains("real_mic_asked(cfg!(test), std::env::var_os(REAL_MIC)"));
    }

    /// Every test build leaves the keyboard and the PC's lights out of reach, whatever the
    /// shell's switches say, and one class's switch never opens the other.
    #[test]
    fn a_test_build_never_reaches_the_keyboard_or_the_lights() {
        use std::ffi::OsStr;
        start();
        assert!(!keyboard());
        assert!(!lights());
        assert!(keyboard_guard().is_err());
        assert!(lights_guard().is_err());
        let one = Some(OsStr::new("1"));
        assert!(switch_asked(false, one));
        assert!(!switch_asked(true, one));
        assert!(!switch_asked(false, None));
        assert!(!switch_asked(false, Some(OsStr::new("yes"))));
        let src = include_str!("lab_run.rs");
        assert!(src.contains("switch_asked(cfg!(test), std::env::var_os(name)"));
        assert!(src.contains("(Class::Keyboard, REAL_KEYBOARD, KEYBOARD_OFF, KEYBOARD_ON)"));
        assert!(src.contains("(Class::Lights, REAL_LIGHTS, LIGHTS_OFF, LIGHTS_ON)"));
        assert_ne!(REAL_KEYBOARD, REAL_LIGHTS);
        // A normal run reaches both whatever the switches say.
        use device_reach::{decide, Reach as R};
        assert_eq!(decide(false, false), R::Real);
        assert_eq!(decide(true, false), R::Off);
        // The start lines are fixed words: no path, no device.
        for line in [
            KEYBOARD_OFF,
            KEYBOARD_ON,
            LIGHTS_OFF,
            LIGHTS_ON,
            PIPE_REFUSED,
        ] {
            assert!(line.starts_with("Foxglove: "));
            assert!(!line.contains('/') && !line.contains('{'));
        }
    }

    /// Every test build keeps off the desktop, whatever the shell's switches say; a normal run
    /// needs no switch.
    #[test]
    fn a_test_build_puts_nothing_on_the_desktop() {
        start();
        assert!(!windows());
        assert!(!tray());
        assert!(desktop_allowed(false, false));
        assert!(desktop_allowed(false, true));
        assert!(desktop_allowed(true, true));
        assert!(!desktop_allowed(true, false));
        let src = include_str!("lab_run.rs");
        for name in ["REAL_WINDOWS", "REAL_TRAY"] {
            let asks = format!("switch_asked(cfg!(test), std::env::var_os({name})");
            assert!(src.contains(&asks), "{name}");
        }
        assert_ne!(REAL_WINDOWS, REAL_TRAY);
        for line in [
            WINDOWS_OFF,
            WINDOWS_ON,
            TRAY_OFF,
            TRAY_ON,
            NOTICES_OFF,
            ONLINE_OFF,
        ] {
            assert!(line.starts_with("Foxglove: "));
            assert!(!line.contains('/') && !line.contains('{'));
        }
    }

    /// The places that would reach the desktop each ask first. Source checks: the calls
    /// themselves need a window or a tray, which no test makes on the user's desktop.
    #[test]
    fn each_way_onto_the_desktop_asks() {
        let src = |name: &str| {
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(name))
                .unwrap()
                .replace("\r\n", "\n")
        };
        // The text of the function whose head is `head`, to its closing brace.
        let body = |text: &str, head: &str| {
            let start = text.find(head).expect(head);
            let indent = start - text[..start].trim_end_matches(' ').len();
            let close = format!("\n{}}}", " ".repeat(indent));
            let end = start + text[start..].find(&close).expect("the end");
            text[start..end].to_string()
        };
        // `ask` comes before `reach` in that function.
        let asks_first = |file: &str, head: &str, ask: &str, reach: &str| {
            let text = body(&src(file), head);
            let asked = text.find(ask).unwrap_or_else(|| panic!("{file}: {ask}"));
            let reached = text
                .find(reach)
                .unwrap_or_else(|| panic!("{file}: {reach}"));
            assert!(asked < reached, "{file}: {ask} comes first");
        };
        asks_first(
            "tray.rs",
            "pub fn create_tray_icon(",
            "if !crate::foxglove::lab_run::tray() {",
            "spawn_named(",
        );
        asks_first(
            "overlay_window.rs",
            "fn open_settings(",
            "if !crate::foxglove::lab_run::windows() {",
            "settings_visible = true",
        );
        asks_first(
            "foxglove/focus.rs",
            "pub fn to_foreground(",
            "if !super::lab_run::windows() {",
            "SetForegroundWindow(HWND(",
        );
        asks_first(
            "foxglove/startup.rs",
            "pub fn finish(",
            "if super::lab_run::windows() {",
            "show_message(&message)",
        );
        asks_first(
            "platform/eframe_host.rs",
            "fn run_inner(",
            "if !on_desktop {",
            "OverlayApp::new(",
        );
        let host = src("platform/eframe_host.rs");
        assert!(host.contains("let on_desktop = crate::foxglove::lab_run::windows();"));
        assert!(host.contains(".with_maximized(on_desktop || !cfg!(windows))"));
        assert!(host.contains("overlay_restore::cloak(hwnd)?;"));
        assert!(body(&host, "fn set_passthrough(")
            .contains("enabled || !crate::foxglove::lab_run::windows()"));
        let overlay = src("overlay_window.rs");
        assert!(overlay.contains("tray_start()\n"));
        assert!(overlay.contains("&& crate::foxglove::lab_run::windows(),"));
    }

    /// #1537: only a test copy with no tray icon says how to stop it, in these words.
    #[test]
    fn a_copy_with_no_tray_icon_says_how_to_stop_it() {
        for windows in [false, true] {
            assert_eq!(hidden_notice(false, windows, false, false, 12345), None);
            assert_eq!(hidden_notice(false, windows, true, false, 12345), None);
            assert_eq!(hidden_notice(true, windows, false, true, 12345), None);
            assert_eq!(hidden_notice(true, windows, true, false, 12345), None);
        }
        assert_eq!(
            hidden_notice(true, false, false, false, 12345).unwrap(),
            [
                "Foxglove test copy is running with no window and no tray icon.",
                "To stop it, run: Stop-Process -Id 12345",
                "To see it next time, run these two lines before you start it:",
                r#"$env:FOXGLOVE_LAB_REAL_WINDOWS = "1"; $env:FOXGLOVE_LAB_REAL_TRAY = "1""#,
            ]
        );
        assert_eq!(
            hidden_notice(true, true, false, false, 12345).unwrap(),
            [
                "Foxglove test copy is running with no tray icon, so it can't be quit from the tray.",
                "To stop it, run: Stop-Process -Id 12345",
                "To add the tray icon next time, run this line before you start it:",
                r#"$env:FOXGLOVE_LAB_REAL_TRAY = "1""#,
            ]
        );
        // The command in the stop line is `Stop-Process -Id <digits>`, nothing after it.
        for pid in [4, u32::MAX] {
            let line = stop_line(pid);
            let (_, command) = line.split_once("run: ").expect("a command");
            let id = command
                .strip_prefix("Stop-Process -Id ")
                .expect("the shape");
            assert!(!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
            assert_eq!(id.parse(), Ok(pid));
        }
    }

    /// #1537: a lab run keeps its process id in its own folder; the real settings folder never
    /// gets the file.
    #[test]
    fn only_a_lab_run_keeps_its_process_id() {
        let base =
            crate::scratch::temp_dir().join(format!("foxglove-lab-pid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let real = base.join("Foxglove").join("config");
        let real_settings = real.parent().unwrap().join("foxglove.toml");
        for normal in [None, Some(real.as_path())] {
            let lab = lab_run_as(normal, Some(&real));
            assert_eq!(pid_file(lab, Some(&real_settings)), None);
        }
        assert_eq!(pid_file(true, None), None);
        let dir = base.join("lab");
        let lab = lab_run_as(Some(&dir), Some(&real));
        let file = pid_file(lab, Some(&dir.join("foxglove.toml"))).expect("a lab run's");
        assert_eq!(file, dir.join("running.pid"));
        assert_eq!(read_pid(&file), None, "not written yet");
        write_pid(&file, 12345).unwrap();
        assert_eq!(read_pid(&file), Some(12345));
        // A new copy's id replaces it, and only its own exit removes it.
        write_pid(&file, 7).unwrap();
        assert_eq!(read_pid(&file), Some(7));
        remove_pid(&file, 12345);
        assert_eq!(read_pid(&file), Some(7));
        remove_pid(&file, 7);
        assert!(!file.exists());
        for junk in ["", "0", "-4", "12 34", "x"] {
            std::fs::write(&file, junk).unwrap();
            assert_eq!(read_pid(&file), None, "{junk:?}");
        }
        // A test build writes none of its own.
        start();
        assert_eq!(own_pid_file(), None);
        // The one quit path every clean exit takes removes it.
        let quit = include_str!("quit.rs");
        assert!(quit.contains("super::lab_run::forget_pid();"));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #1537: a test build writes no id and says no notice, so the source says `start` does.
    #[test]
    fn the_start_keeps_its_id_and_says_the_notice() {
        let src = include_str!("lab_run.rs").replace("\r\n", "\n");
        let body = &src[src.find("pub fn start() -> Reach {").expect("the start")..];
        let body = &body[..body.find("\n}\n").expect("its end")];
        assert!(body.contains("\n    keep_pid();\n"));
        assert!(body.contains("\n    say_hidden_notice();\n"));
    }

    /// #1537: an id is trusted only for a live process of this program that is old enough to
    /// have written the file.
    #[test]
    fn only_the_writer_of_the_file_is_named() {
        let own = r"C:\Apps\Foxglove\foxglove.exe";
        let process = |image: &str, created| Process {
            image: image.into(),
            created,
        };
        assert_eq!(the_writer(7, 100, None, own), None, "dead");
        let other = process(r"C:\Windows\notepad.exe", 50);
        assert_eq!(the_writer(7, 100, Some(&other), own), None, "other image");
        let newer = process(own, 101);
        assert_eq!(the_writer(7, 100, Some(&newer), own), None, "newer process");
        for good in [
            process(own, 50),
            process(own, 100),
            process(&own.to_uppercase(), 50),
        ] {
            assert_eq!(the_writer(7, 100, Some(&good), own), Some(7));
        }
    }

    /// #1537: Windows confirms an id this process wrote. It asks about this process only.
    #[cfg(windows)]
    #[test]
    fn windows_confirms_this_process_as_the_writer() {
        let base = crate::scratch::temp_dir()
            .join(format!("foxglove-lab-writer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let file = base.join(PID_FILE);
        assert_eq!(confirmed_pid(&file), None, "no file");
        write_pid(&file, std::process::id()).unwrap();
        assert_eq!(confirmed_pid(&file), Some(std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #1537: no console is ever made; the parent's is joined in one helper only, reached only
    /// through the notice's decision. Source checks: no test may touch a real console.
    #[test]
    fn the_notice_makes_no_console() {
        fn sources(dir: &Path, found: &mut Vec<(PathBuf, String)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    sources(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    found.push((path, text.replace("\r\n", "\n")));
                }
            }
        }
        let mut found = Vec::new();
        sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        assert!(found.len() > 50, "{}", found.len());
        // Each name is put together here, so that this file doesn't hold it.
        let alloc = concat!("Alloc", "Console");
        let attach = concat!("Attach", "Console(");
        let helper = concat!("write_on_parent_", "console(");
        let says = concat!("app_log::", "notice");
        for (path, text) in &found {
            assert!(!text.contains(alloc), "{path:?}");
            if !path.ends_with("app_log.rs") {
                assert!(!text.contains(attach), "{path:?}");
                assert!(!text.contains(helper), "{path:?}");
                // Only the start and the second start say a notice.
                let may = path.ends_with("lab_run.rs") || path.ends_with("single_instance.rs");
                assert!(may || !text.contains(says), "{path:?}");
            }
        }
        let log = include_str!("app_log.rs").replace("\r\n", "\n");
        assert_eq!(log.matches(attach).count(), 1);
        let body = &log[log.find(&format!("pub fn {helper}")).expect("the helper")..];
        let end = body.find("\n    }\n").expect("its end");
        assert!(body[..end].contains(attach), "joined inside the helper");
        // The start says it only with the decision's lines.
        let src = include_str!("lab_run.rs").replace("\r\n", "\n");
        let decided = concat!(
            "if let Some(lines) = hidden_notice(lab_run(), windows(), tray(), cfg!(test), pid) {\n",
            "        super::app_log::no",
            "tice(&lines);"
        );
        assert!(src.contains(decided));
    }

    /// A lab run never serves the user's own local API name: the listener is told this is one.
    #[test]
    fn the_local_api_is_told_a_lab_run() {
        let api = include_str!("api.rs");
        assert!(api.contains("let lab = super::lab_run::lab_run();"));
        assert!(api.contains("pipe::listen(lab, move || context(run));"));
        assert_eq!(api.matches("pipe::listen(").count(), 1);
        assert!(api.contains("super::lab_run::PIPE_REFUSED"));
    }

    /// The run says what it may reach before any feature starts, and the knob (the one that
    /// follows the audio sessions and engages master volume) asks before it starts.
    #[test]
    fn the_reach_is_said_before_anything_starts() {
        let src = |name: &str| {
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(name))
                .unwrap()
        };
        let main = src("main.rs");
        let said = main
            .find("foxglove::lab_run::start();")
            .expect("main says the reach");
        for later in [
            "foxglove::features::start_all()",
            "foxglove::hub_link::start()",
            "foxglove::gpu_reset::start()",
            "foxglove::update::start()",
            "discover_devices()",
            "platform::run(",
        ] {
            assert!(said < main.find(later).expect(later), "{later} comes first");
        }
        let knob = src("foxglove/knob.rs");
        let start = knob.find("\npub fn start() {").expect("knob::start");
        let asked = knob[start..]
            .find("audio_reach::reach()")
            .expect("the knob asks");
        let follows = knob[start..]
            .find("sessions::start(")
            .expect("the knob follows");
        assert!(asked < follows);
    }
}
