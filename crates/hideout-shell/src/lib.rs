// SPDX-License-Identifier: MIT
//! The Hideout hub's shell (contract §2.1 job 2, and the tray of job 1): the window frame with
//! its sidebar, status strip and command palette; the tray icon and its fixed menu frame; theme
//! tokens that follow Windows; per-monitor placement; single instance; the AUMID; the log.
//!
//! Clean-room: written from `docs/hideout-contract.md`, the Hideout design doc and public crate
//! docs. It holds no module ids and no device code (§2.2): pages come from the caller.
//!
//! The pure parts (paths, preferences, placement, palette, status strip, theme tokens, the tray
//! glyph, instance names) build and test on every platform; the window, the tray and the Win32
//! calls are Windows-only.

#[cfg(windows)]
pub mod access_view;
pub mod autostart;
#[cfg(windows)]
pub mod connected;
pub mod dev_settings;
pub mod dismiss;
pub mod exit_evidence;
pub mod flyout;
pub mod frame_rate;
pub mod icon;
pub mod keyboard_grant;
#[cfg(windows)]
pub mod keyboard_grant_ui;
pub mod kit;
pub mod logfile;
pub mod marks;
pub mod palette;
pub mod paths;
pub mod permission_dialog;
#[cfg(windows)]
pub mod permission_dialog_ui;
pub mod placement;
pub mod popout;
pub mod prefs;
pub mod quick_actions;
pub mod session_end;
pub mod startup_switch;
pub mod status;
pub mod tabs;
pub mod theme;
pub mod tool_dialog;
pub mod tool_list;

#[cfg(windows)]
pub mod bisect_bar;
#[cfg(windows)]
pub mod capture;
#[cfg(windows)]
pub mod done_card;
#[cfg(windows)]
pub mod exit_watch;
pub mod handover;
pub mod host_strip;
#[cfg(windows)]
pub mod hotkeys;
#[cfg(windows)]
pub mod lab_control;
#[cfg(windows)]
pub mod lab_scale;
#[cfg(windows)]
pub mod modules_list;
#[cfg(windows)]
pub mod notify;
#[cfg(windows)]
mod platform;
#[cfg(windows)]
pub mod settings_view;
#[cfg(windows)]
pub mod settings_writer;
mod shell;
#[cfg(windows)]
pub mod startup_win;
#[cfg(windows)]
pub mod strip;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod wake;
#[cfg(windows)]
mod watchdog;

#[cfg(test)]
mod marks_gaming_tests;

#[cfg(test)]
#[path = "../../../tests/support/scratch.rs"]
mod scratch;

#[cfg(windows)]
pub use wake::wake_for_background;
#[cfg(windows)]
pub use watchdog::wait_for_old_hub;

#[cfg(windows)]
pub use eframe::egui;
#[cfg(windows)]
pub use hideout_panels;
/// The folder picker for Add an app… (Windows).
#[cfg(windows)]
pub fn pick_folder() -> Option<std::path::PathBuf> {
    platform::pick_folder().map(std::path::PathBuf::from)
}
#[cfg(windows)]
pub use shell::{
    hub_on_screen, open_hub_file, open_logs_folder, open_module, open_module_log, open_update_page,
    open_update_page_at, run, show_hub, Finder, FinderHost, Page, RunOnItsOwn, ShellOptions,
    StartNormally, TabHooks,
};

/// The hub's AppUserModelID: the hub window, its pop-outs and module windows group under it
/// (contract §2.5).
pub const AUMID: &str = "BanditF.Hideout";

/// The product name in titles, the tray tooltip and the log.
pub const PRODUCT: &str = "Hideout";

/// The product name for a hub on a folder of its own (a lab or test hub, `HubPaths::overridden`):
/// it never reads as the user's hub.
pub const PRODUCT_LAB: &str = "Hideout (lab)";

static LAB: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// This hub runs on a folder that is not the default one (set once, at start).
pub fn set_lab(on: bool) {
    LAB.store(on, std::sync::atomic::Ordering::Release);
}

/// The name titles and the tray tooltip carry: "Hideout", or "Hideout (lab)" for a lab hub.
pub fn product_name() -> &'static str {
    if LAB.load(std::sync::atomic::Ordering::Acquire) {
        PRODUCT_LAB
    } else {
        PRODUCT
    }
}

/// A window title in the contract's form, `Hideout · <page or window name>` (§2.5); a lab hub
/// says `Hideout (lab) · <page>`.
pub fn window_title(page: &str) -> String {
    let product = product_name();
    if page.is_empty() {
        product.to_string()
    } else {
        format!("{product} \u{b7} {page}")
    }
}

/// The page **Update Hideout** opens for a release link from a catalog (#991, contract §7.8
/// v1.11): `url` only when it is a `hideout-v*` release's page on the allow-list, else `None`
/// (gap 6: no such release is known, so no web page opens). Nothing else from a catalog is ever
/// opened.
pub fn update_page(url: &str) -> Option<&str> {
    hideout_contract::release::release_page(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_use_the_contract_form() {
        assert_eq!(window_title("Modules"), "Hideout \u{b7} Modules");
        assert_eq!(window_title(""), "Hideout");
        assert_eq!(product_name(), "Hideout");
        assert_eq!(PRODUCT_LAB, "Hideout (lab)");
    }

    /// Update Hideout opens a hideout-v* release page on the allow-list, and nothing else (#991).
    #[test]
    fn update_hideout_opens_only_allowed_release_pages() {
        let tag = "https://github.com/BanditF/foxglove/releases/tag/hideout-v0.4.0";
        assert_eq!(update_page(tag), Some(tag));
        for bad in [
            "https://example.invalid/hideout-v0.4.0",
            "http://github.com/BanditF/foxglove/releases",
            "https://github.com/BanditF/foxglove/releases",
            "https://github.com@example.invalid/BanditF/foxglove/releases",
            "file:///C:/Windows/System32/calc.exe",
            "",
        ] {
            assert_eq!(update_page(bad), None, "{bad:?}");
        }
    }

    /// Revert-proof (gap 6): no Update Hideout path opens the releases page itself any more; each
    /// goes through `open_update_page_at`, which opens only a hideout-v* release.
    #[test]
    fn no_update_path_opens_the_releases_page() {
        let shell = include_str!("shell.rs");
        let bad = ["open_url(", "RELEASES_URL", ")"].concat();
        assert!(
            !shell.contains(&bad),
            "a path opens the releases page again"
        );
        assert_eq!(shell.matches("TrayAction::UpdateHub => {").count(), 2);
        assert_eq!(shell.matches("open_update_page();").count(), 2);
        // The flyout closes only when a page opened (the line stays in view otherwise).
        assert!(shell.contains("leave |= open_update_page();"));
        assert!(shell.contains("press_update(url"));
    }
}
