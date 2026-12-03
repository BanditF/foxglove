#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod connection;
mod device_discovery;
mod foxglove;
mod hid_labels;
mod key_action;
mod key_matrix;
mod key_paint;
mod keyboard;
mod keymap_editor;
mod layout_key;
mod monitors;
mod os_layout;
mod overlay_window;
mod platform;
mod protocols;
mod qmk_keycode_labels;
mod settings;
mod tray;
mod ui_wake;
mod ui_widgets;
mod zmk_keycode_labels;

#[cfg(test)]
#[path = "../../tests/support/scratch.rs"]
mod scratch;

use device_discovery::discover_devices;
use settings::Settings;

fn main() {
    // Foxglove (#1143 P5): `--module` (the hub starts the app so) keeps the hub's launch values in
    // memory and clears them from the environment, before any thread exists. Without the flag
    // this does nothing.
    let module = foxglove::hub_link::enter();
    // Foxglove (#370): stderr and panics to logs\foxglove.log, first, so an early exit is seen.
    foxglove::app_log::start();
    foxglove::build_mark::start(); // Foxglove (#1449): the build marker; a lab build says so
    foxglove::screen_reader::start(); // Foxglove (#1376): hold the AccessKit atom for the run
    if let Err(why) = module {
        // Never a fallback to the user's own pipe or a tray: say why and stop.
        foxglove::app_log::early(&why);
        std::process::exit(2);
    }
    if foxglove::update::helper_entry() {
        return;
    }
    if foxglove::identity::entry() {
        return;
    }
    if foxglove::autostart::uninstall_entry() {
        return;
    } // Foxglove (#444): MSI uninstall
      // Foxglove (H5.5): a hub that already runs Foxglove as its module keeps the keyboard; this start
      // asks it to show Foxglove when started by hand, then exits 0. Before the single-instance claim,
      // so the deferral is decided first (the claim would otherwise end or show a start first). Only
      // with that hub fact: else today.
    if foxglove::signin_handoff::at_startup() {
        return;
    }
    // Foxglove (#345): one per user; a second launch shows the running one and exits 0.
    if !foxglove::single_instance::claim(!foxglove::settings_open::tray_start()) {
        return;
    }
    // Foxglove (#1526): what this run may do with the PC's real audio, said once before anything
    // starts: a lab or test run changes no volume or mute.
    foxglove::lab_run::start();
    // Foxglove: settings and log redirected into another app's package (started from it)?
    foxglove::store_split::start();
    foxglove::signin_counts::start(); // sign-in hand-over health row
    foxglove::update::start();
    os_layout::init();
    foxglove::gpu_reset::start(); // Foxglove (#346): a fresh copy after a GPU reset
    foxglove::away::start(); // Foxglove (#410): locked or display off stops background clocks
    foxglove::calibrate::load(); // Foxglove: each device's colour calibration, before any write
    let settings = foxglove::overlay_profile::effective(Settings::load().unwrap_or_default());
    let available_devices = discover_devices();
    foxglove::features::start_all(); // Foxglove (#1143): every feature's start, in the table's order
    foxglove::hub_link::start(); // Foxglove (#1143 P5): with --module, the keyboard's facts to the hub (a no-op otherwise; after the table, whose order is unchanged)
    foxglove::session_end::start(); // Foxglove (#1650): sign-out and shutdown hand back as Quit does
    foxglove::knob_lab_cards::start(); // Foxglove (#1655): lab builds only, a folder of files raises knob cards
    let result = platform::run(settings, available_devices);
    // Foxglove (#618): an exit through the window loop (not the tray's Quit) says so, so a
    // test app that ended is told apart from one that crashed.
    if result.is_ok() {
        foxglove::app_log::early("Foxglove: the overlay window closed; quitting");
    }
    // Foxglove (#618): the panel, lights, art and wallpapers go back, within 4 s (quit.rs).
    foxglove::quit::hand_back("the window closed");
    foxglove::startup::finish(result)
}
