// SPDX-License-Identifier: MIT
//! The hub window: sidebar, page, status strip and the Ctrl+K palette, with the tray, the single
//! instance, placement and theme wired up. `run` is the hub's whole start-up.

use crate::icon::State;
use crate::logfile::FileLog;
use crate::palette::{Entry, Palette};
use crate::paths::HubPaths;
use crate::prefs::{Prefs, ThemeChoice};
use crate::settings_writer::{PrefsWriter, Unfinished};
use crate::status::{self, Item};
use crate::strip::{self, Action, Shortcut};
use crate::tabs::{Look, Mark, TabId, TabState, Tabs};
use crate::theme::{self, Rgb, Tokens};
use crate::{flyout, placement, platform, popout, tray, window_title, AUMID, PRODUCT};
use eframe::egui::{self, Color32, Key, Modifiers};
use hideout_contract::config::{PageWindow, WindowState};
use hideout_panels::Slot;
use hideout_panels::{PanelFeed, PanelHost, PanelKey, PanelState, TrayAction, TrayLayout};
use hideout_supervisor::words::{self, Recovery};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// A page in the sidebar. The hub binary supplies them; the shell names none (contract §2.2).
/// The command palette's empty line.
pub const EMPTY_PALETTE: &str = "No commands yet. Apps add their actions and pages here.";

pub trait Page {
    /// A stable id, used by the palette and by pop-outs later.
    fn id(&self) -> &str;
    /// The sidebar label and the window title's page name.
    fn title(&self) -> &str;
    /// A published icon name (`hideout_contract::panel::ICONS`) for the pop-out's title row;
    /// the generic module icon unless the page names one.
    fn icon(&self) -> &str {
        "module"
    }
    fn ui(&mut self, ui: &mut egui::Ui, tokens: &Tokens);
    /// Words for the shell to announce once, politely, after the page was drawn.
    fn take_said(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// Work the page owes whether or not it is drawn: the hub calls it once per frame for every
    /// page, on screen or not (a hand-over finishing while the user is on another page or the
    /// window is in the tray).
    fn background(&mut self) {}
    /// The window's context, given before each [`Page::background`]: for a page whose workers
    /// wake the hub ([`crate::wake_for_background`]) and may start before it is first drawn.
    fn wake_with(&mut self, _ctx: &egui::Context) {}
    /// Listed at the bottom of the sidebar, after the modules' pages (Settings, #1087).
    fn at_bottom(&self) -> bool {
        false
    }
    /// The page's rows of Home's **Connected** section (`crate::connected::row_ui`), with the
    /// switches the page already has. Returns how many it drew. Nothing is granted from a row.
    fn connected(&mut self, _ui: &mut egui::Ui, _tokens: &Tokens) -> usize {
        0
    }
}

/// Home's page id, its words and the launcher's two hub glyphs (Segoe UI Symbol).
const HOME: &str = "hub.home";
const HOME_TITLE: &str = "Home";
const HOME_NEEDS: &str = "Needs you";
const HOME_NEEDS_NONE: &str = "Nothing needs you.";
const HOME_NOW: &str = "Now";
const HEADER_MORE: &str = "More";
const HEADER_CLOSE: &str = "Close page";
const HEADER_CLOSE_OTHERS: &str = "Close other pages";
const HEADER_REOPEN: &str = "Reopen closed page";
const HOME_GLYPH: &str = "\u{2302}";
const SEARCH_GLYPH: &str = "\u{1F50D}";
const SEARCH_NAME: &str = "Search, Ctrl+K";

/// One icon on the launcher rail: where it goes, its name, its glyph and, for a module's page,
/// the tab's look (state, mark and words).
struct RailEntry {
    target: TabId,
    title: String,
    icon: &'static str,
    look: Option<Look>,
    /// The app runs from a dev folder (slice 8b): a small pencil mark on the icon, and its name
    /// says so. Information only: the item is on the ribbon like every other app's.
    from_dev: bool,
}

/// The state mark on a rail icon's top right corner, as on its tab: the red warning mark when
/// stopped (it wins), else the orange ring while busy and the attention dot. The words are in
/// the entry's accessible name, so colour is never the only signal.
fn rail_mark(ui: &egui::Ui, t: &Tokens, r: egui::Rect, look: &Look) {
    let at = egui::pos2(r.right() - 7.0, r.top() + 7.0);
    if matches!(look.state, TabState::Stopped(_)) {
        ui.painter().text(
            at,
            egui::Align2::CENTER_CENTER,
            "\u{26A0}",
            egui::FontId::proportional(12.0),
            c(t.danger),
        );
        return;
    }
    if look.busy() {
        let ring = egui::Stroke::new(1.5_f32, c(t.accent));
        ui.painter()
            .add(egui::Shape::line(strip::ring_points(at, 6.0), ring));
    }
    if matches!(look.mark, Mark::Attention | Mark::Count(_)) {
        ui.painter().circle_filled(at, 3.5, c(t.accent));
    }
}

pub struct ShellOptions {
    pub paths: HubPaths,
    pub pages: Vec<Box<dyn Page>>,
    /// The hub's version, for the log.
    pub version: &'static str,
    /// Where module panels come from (the router implements it, H2.3). `page` panels join the
    /// sidebar after `pages` and draw in the page area.
    pub panels: Option<Box<dyn PanelFeed>>,
    /// Module restarts (the supervisor), and word of pop-outs opening and docking (H2.11).
    pub hooks: Option<Box<dyn TabHooks>>,
    /// Started in the tray (sign-in): the main window hides after its first frame, and saved
    /// pop-outs wait for the first time the user opens Hideout (§2.5, spec v1.6).
    pub start_in_tray: bool,
    /// **Start normally** from the tray menu in safe mode (§7.10): the supervisor's, any
    /// thread. `None` on a hub without one; the item then does nothing.
    pub start_normally: Option<StartNormally>,
    /// **Run … on its own** from the tray menu (#1705), with the app's id, on the UI thread: it
    /// must not wait. `None` on a hub without a supervisor.
    pub run_on_its_own: Option<RunOnItsOwn>,
    /// Finding the module that breaks Hideout (§7.10, #1033): the bar at the top of the pages
    /// and the tray's items. `None` on a hub without a supervisor.
    pub finder: Option<FinderHost>,
    /// The strip on an app's page and the pencil mark of a dev-folder app's ribbon item (slice 8
    /// F15, 8b): what its presses do. `None`: no strip and no mark.
    pub host: Option<Box<dyn crate::host_strip::HostControl>>,
}

/// What **Start normally** runs (the supervisor ends safe mode and starts the modules).
pub type StartNormally = Arc<dyn Fn() + Send + Sync>;

/// What **Run … on its own** runs, with the app's id (#1705).
pub type RunOnItsOwn = Arc<dyn Fn(String) + Send + Sync>;

/// Finding the module that breaks Hideout (§7.10, #1033): the supervisor's search, for the bar
/// at the top of the pages and the tray menu. Any thread.
pub trait Finder: Send + Sync {
    /// The bar's words; `None` without a search.
    fn view(&self) -> Option<hideout_supervisor::bisect::View>;
    /// A button of the bar or the tray menu.
    fn act(&self, act: hideout_supervisor::bisect::Act);
    /// Copy diagnostics' text for the search.
    fn diagnostics(&self) -> String;
    /// Wakes the window when the search changes (a round ends by itself).
    fn set_waker(&self, wake: Box<dyn Fn() + Send + Sync>);
}

/// The search the shell draws and the tray menu drives.
pub type FinderHost = Arc<dyn Finder>;

/// The tray menu's Start round and Stop finding reach the search through it (set by `run`).
static FINDER: Mutex<Option<FinderHost>> = Mutex::new(None);

/// Shows the hub window (a notification's Open Hideout). Any thread.
pub fn show_hub() {
    platform::show_main_window();
    if let Some(w) = OPEN_WAKER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        w();
    }
}

/// Whether the hub window is on screen (shown, not minimised). Any thread.
pub fn hub_on_screen() -> bool {
    platform::main_window_on_screen()
}

/// What the tab strip asks of the rest of the hub. Every method has a do-nothing default.
pub trait TabHooks {
    /// The tab's page opened in its own `Hideout · <title>` window (§2.5); the shell draws it.
    fn pop_out(&mut self, _tab: &TabId, _title: &str) {}
    /// That window closed: the page is back in its tab (or closed with it).
    fn dock_back(&mut self, _tab: &TabId) {}
    /// "Start again" on a stopped module (§7.8).
    fn start_again(&mut self, _module: &str) {}
    /// "Start with default settings" (the recovery ladder's second step).
    fn start_with_defaults(&mut self, _module: &str) {}
    /// "Go back to <previous>" (the third step).
    fn go_back(&mut self, _module: &str) {}
    /// "Turn off <Module>" (the last step).
    fn turn_off(&mut self, _module: &str) {}
    /// **Start again** on a module stopped with its Off not saved (#1553): turned on. `Ok`: it
    /// was, or the Allow dialog was opened for it. `Err`: the line the card shows for the
    /// refusal.
    fn turn_on(&mut self, _module: &str) -> Result<(), String> {
        Ok(())
    }
    /// **Check for updates** on a withdrawn module's card (#1026): its source's catalog now.
    fn check_for_updates(&mut self, _module: &str) {}
    /// **Update Hideout** on a Needs a newer Hideout card: the hub's own update (today the
    /// releases page).
    fn update_hub(&mut self) {}
    /// **Update Hideout** on `module`'s Needs a newer Hideout card (#991): the page of the
    /// Hideout release it needs when its catalog names one (§7.8, v1.11). By default
    /// [`TabHooks::update_hub`].
    fn update_hub_for(&mut self, _module: &str) {
        self.update_hub()
    }
    /// **Force** on Update ready (§7.6).
    fn force_update(&mut self, _module: &str) {}
    /// **Not now** on Update ready or Update waiting for you: the old version keeps running.
    fn not_now(&mut self, _module: &str) {}
    /// The panel host quarantined the module's panels (§5.5): the supervisor stops it.
    fn quarantine(&mut self, _module: &str) {}
    /// The text **Copy diagnostics** copies (the supervisor's: exit codes, crash times, steps
    /// tried, versions, log tail). `None`: the shell copies the module, state and step only.
    fn diagnostics(&mut self, _module: &str) -> Option<String> {
        None
    }
}

/// Modules to open in the window, from "Open <Module>" on a notification (any thread).
static OPEN_REQUESTS: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Wakes the window for them.
static OPEN_WAKER: Mutex<Option<Box<dyn Fn() + Send>>> = Mutex::new(None);

/// Shows the hub window with the module's page (a notification's "Open <Module>"). Any thread.
pub fn open_module(module: &str) {
    OPEN_REQUESTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(module.to_string());
    platform::show_main_window();
    if let Some(w) = OPEN_WAKER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        w();
    }
}

/// Applies a pending tray change on the UI thread (`wake::Gate` runs it on every wake).
fn tray_sync() {
    // A lab pick runs the command on the lab pipe thread: the change stays pending for the
    // wake the command's marks raise, which runs this on the UI thread.
    if !tray::on_icon_thread() {
        return;
    }
    crate::lab_control::note_wake();
    if let Some((state, line, tip)) = crate::marks::take_change() {
        tray::set_state(state, &line, &tip);
    }
    if let Some(on) = crate::marks::take_safe_change() {
        tray::set_safe_mode(on);
    }
    if let Some(b) = crate::marks::take_search_change() {
        tray::set_search(b.as_ref());
    }
    if let Some(items) = crate::quick_actions::take_change() {
        tray::set_quick_actions(&items);
    }
    if let Some(r) = crate::marks::take_resume_change() {
        tray::set_resume(r.as_deref());
    }
    if let Some(items) = crate::marks::take_on_its_own_change() {
        tray::set_on_its_own(&items);
    }
    if let Some(item) = crate::marks::take_gaming_change() {
        tray::set_gaming(&item);
    }
}

/// When the crash bar's countdown next needs a frame: once a second while it counts, never at
/// "Restarting…".
fn countdown_repaint(in_s: u64) -> Option<std::time::Duration> {
    (in_s > 0).then_some(std::time::Duration::from_secs(1))
}

/// State the tray and the window both touch.
struct Shared {
    paths: HubPaths,
    prefs: Mutex<Prefs>,
    /// The saves of `prefs`: none waits on a held file while the window is shown (#1553).
    writer: PrefsWriter,
    paused: AtomicBool,
    /// The window is closed to the tray: every tab reads `hidden` (§5.9).
    hidden: AtomicBool,
    /// A left click on the tray icon (the icon's rectangle and when), for the next frame.
    flyout_click: Mutex<Option<(placement::Rect, std::time::Instant)>>,
    /// A double click on the tray icon took the flyout away (#1076): the next frame drops it.
    flyout_dismiss: AtomicBool,
    /// The tray menu's Start normally.
    start_normally: Option<StartNormally>,
    /// The tray menu's Run … on its own (#1705).
    run_on_its_own: Option<RunOnItsOwn>,
    /// Quit Hideout's one ask across windows (#1012.5).
    quit: QuitAsk,
    /// `tabs.toml` text whose save failed, for the session's end to write (#1746); `None`
    /// while the file holds the strip as shown.
    tabs_unsaved: Mutex<Option<String>>,
}

/// What Quit Hideout needs from the frame: the pages with unsaved work as the last frame saw
/// them (main window and pop-outs), and a tray Quit waiting for the frame to ask.
#[derive(Default)]
struct QuitAsk {
    unsaved: Mutex<Vec<String>>,
    wanted: AtomicBool,
}

impl Shared {
    /// Saves the preferences without waiting for `hideout.toml`: written now when it is free,
    /// else by the writer thread. A failure keeps them for the next save or quit.
    fn save_prefs(&self, p: &Prefs) {
        let file = self.paths.prefs_file();
        if let Err(e) = self.writer.save(p, &file) {
            log::warn!("saving {}: {e}", file.display());
        }
    }

    /// The preferences, with the window's place on its monitor remembered in them when it has
    /// one to remember.
    fn placed_prefs(&self) -> Option<MutexGuard<'_, Prefs>> {
        let rect = platform::main_window_rect();
        let mut p = self.prefs.lock().ok()?;
        if let Some(rect) = rect {
            placement::remember(&mut p.window, rect, &platform::monitors());
        }
        Some(p)
    }

    /// Close to tray: the window goes first, then the save, which never waits here. Hideout runs
    /// on, so a held file leaves it to the writer thread (#1553).
    fn close_to_tray(&self) {
        self.hidden.store(true, Ordering::Release);
        platform::hide_main_window();
        if let Some(p) = self.placed_prefs() {
            self.save_prefs(&p);
        }
    }

    /// Quit's save: made here, waiting for a held file, so only once no window is on screen. It
    /// takes with it what the writer thread still holds, so it writes with or without a place to
    /// remember.
    fn save_before_quit(&self) {
        let Some(p) = self.placed_prefs() else { return };
        let file = self.paths.prefs_file();
        if let Err(e) = self.writer.save_now(&p, &file) {
            log::warn!("saving {}: {e}", file.display());
        }
    }

    /// The session's end (#1746), on the session-end thread: the strip whose save failed, then
    /// the preferences as quit saves them. The caller bounds how long this may take.
    fn save_at_session_end(&self) {
        let text = self.tabs_unsaved.lock().ok().and_then(|mut t| t.take());
        if let Some(text) = text {
            let f = self.paths.tabs_file();
            match crate::tabs::save_text(&f, &text) {
                Ok(()) => log::info!("session end: tabs saved"),
                Err(e) => log::warn!("session end: saving {}: {e}", f.display()),
            }
        }
        self.save_before_quit();
        log::info!("session end: preferences saved");
    }

    /// Quit Hideout from the tray: at once when no page has unsaved work (they close quietly),
    /// else the main window comes forward with the one ask (#1012.5).
    fn ask_quit(&self, ctx: &egui::Context) {
        if !self.quit_needs_ask() {
            self.quit();
        }
        self.quit.wanted.store(true, Ordering::Release);
        self.hidden.store(false, Ordering::Release);
        platform::show_main_window();
        ctx.request_repaint();
    }

    /// Some page, in any window, had unsaved work on the last frame.
    fn quit_needs_ask(&self) -> bool {
        self.quit
            .unsaved
            .lock()
            .map(|u| !u.is_empty())
            .unwrap_or(false)
    }

    fn quit(&self) -> ! {
        // The waits below are not a hang, but they must end (#2093).
        crate::watchdog::quitting();
        flyout::hide_now();
        // Pop-outs too: no window may sit on screen not answering during the waits below.
        self.hidden.store(true, Ordering::Release);
        platform::hide_own_windows();
        self.save_before_quit();
        finish_saves();
        log::info!("quit from the tray");
        // The hub's local services that stop with the app (v1.44), each bounded.
        crate::session_end::quit(crate::session_end::QUIT_WAIT);
        // A clean end (#1033): it doesn't count toward safe mode.
        crate::exit_watch::clean_exit();
        tray::remove();
        crate::exit_evidence::reason("quit by the user (tray or window menu)");
        std::process::exit(0)
    }
}

/// Waits for the saves a writer thread still has, before Hideout ends (#1553). A Windows
/// session end does not come here.
fn finish_saves() {
    finish_saves_of(&Unfinished::process(), hideout_acl::HUB_FILE_WAIT);
}

/// Waits one file wait for each save in the queue and one more, eight at most. Returns how
/// many saves it left behind, which it logs.
fn finish_saves_of(saves: &Unfinished, file_wait: std::time::Duration) -> usize {
    let queued = u32::try_from(saves.count()).unwrap_or(u32::MAX);
    if saves.wait(file_wait * (queued.clamp(1, 7) + 1)) {
        return 0;
    }
    let left = saves.count();
    log::warn!("quitting with {left} settings save(s) unfinished: those changes may not be saved");
    left
}

/// Starts the hub and returns when it exits. A second hub on the same folder only brings the
/// first one's window up and returns `Ok`.
pub fn run(opts: ShellOptions) -> Result<(), String> {
    platform::init_process(AUMID);
    let paths = opts.paths;
    // The hub folder is current-user-only (+ SYSTEM, Administrators), contract §2.3: made so on
    // creation, fixed on start if an older run left it open. Logged once the log is open.
    crate::set_lab(paths.overridden);
    crate::marks::note_lab(paths.overridden);
    let acl = hideout_acl::create_private_dir_all(&paths.root)
        .and_then(|()| hideout_acl::ensure_private_dir(&paths.root));
    match FileLog::open(&paths.logs_dir(), log::LevelFilter::Info) {
        Ok(l) => {
            let _ = l.install();
        }
        Err(e) => eprintln!("hideout: log {}: {e}", paths.logs_dir().display()),
    }
    match acl {
        Ok(true) => log::info!(
            "folder {} had open or inherited ACL entries; now current user, SYSTEM and Administrators only",
            paths.root.display()
        ),
        Ok(false) => {}
        Err(e) => log::warn!("folder {}: could not set the ACL: {e}", paths.root.display()),
    }
    let instance =
        match platform::claim_instance(&paths.instance_suffix()).map_err(|e| e.to_string())? {
            platform::Claim::Second => {
                log::info!(
                    "another hub runs on {}; asked it to show its window",
                    paths.root.display()
                );
                return Ok(());
            }
            platform::Claim::First(i, show) => (i, show),
        };
    log::info!(
        "{PRODUCT} {} started, pid {}, folder {}",
        opts.version,
        std::process::id(),
        paths.root.display()
    );
    if let Some(pid) = crate::watchdog::restarted_after() {
        log::warn!("restarted after a hang: Hideout (pid {pid}) stopped responding");
        crate::notify::toast(
            PRODUCT.into(),
            crate::watchdog::RESTARTED.into(),
            Vec::new(),
            "open-hub".into(),
            Arc::new(|arg: &str| {
                if arg == "open-hub" {
                    show_hub();
                }
            }),
        );
    }
    let (prefs, err) = Prefs::load(&paths.prefs_file());
    if let Some(e) = err {
        log::warn!("preferences ignored (file kept as it is): {e}");
    }
    let shared = Arc::new(Shared {
        paths,
        prefs: Mutex::new(prefs),
        writer: PrefsWriter::default(),
        paused: AtomicBool::new(false),
        hidden: AtomicBool::new(false),
        flyout_click: Mutex::new(None),
        flyout_dismiss: AtomicBool::new(false),
        start_normally: opts.start_normally.clone(),
        run_on_its_own: opts.run_on_its_own.clone(),
        quit: QuitAsk::default(),
        tabs_unsaved: Mutex::new(None),
    });
    // Windows ending the session (#1746): the strip a failed save left behind and the window's
    // place are saved off the window's thread, before anything is stopped.
    let on_end = shared.clone();
    crate::session_end::on_save(Arc::new(move || on_end.save_at_session_end()));
    let shared_root = shared.paths.root.clone();
    let overridden = shared.paths.overridden;
    let pages = opts.pages;
    let feed = opts.panels;
    let finder = opts.finder;
    *FINDER.lock().unwrap_or_else(|e| e.into_inner()) = finder.clone();
    let hooks = opts.hooks;
    let host = opts.host;
    let start_in_tray = opts.start_in_tray;
    let first_title = pages
        .first()
        .map(|p| p.title().to_string())
        .unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: main_viewport(&first_title, start_in_tray),
        ..Default::default()
    };
    let (_instance, show) = instance;
    // eframe's app on the hub's own loop: `wake::Gate` keeps a hidden window from polling.
    // The message hooks name what an `other` wake handled in the wake report (#1018).
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let event_loop = winit::event_loop::EventLoop::<eframe::UserEvent>::with_user_event()
        .with_msg_hook(platform::note_queued)
        .build()
        .map_err(|e| e.to_string())?;
    platform::install_message_hooks();
    // Ends and restarts a hub whose window stops answering (#2093).
    crate::watchdog::start(
        shared_root.join("run").join("hang-restart.json"),
        overridden,
    );
    let app = eframe::create_native(
        PRODUCT,
        options,
        Box::new(move |cc| {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(h) = cc.window_handle() {
                if let RawWindowHandle::Win32(w) = h.as_raw() {
                    platform::set_main_window(w.hwnd.get());
                    // The Menu key and the window menu's Quit Hideout.
                    platform::install_main_hooks(w.hwnd.get());
                    if start_in_tray {
                        // Hidden from creation: eframe's show after the first frame is held
                        // off until the first real show (#1012).
                        platform::hold_hidden(w.hwnd.get());
                    }
                }
            }
            if start_in_tray {
                shared.hidden.store(true, Ordering::Release);
                log::info!("started in the tray; saved pop-outs wait for Hideout to open");
            }
            let ctx = cc.egui_ctx.clone();
            let hang_ctx = ctx.clone();
            crate::watchdog::arm_lab_hang(overridden, move || hang_ctx.request_repaint());
            let saved_ctx = ctx.clone();
            shared
                .writer
                .set_waker(Arc::new(move || saved_ctx.request_repaint()));
            if let Ok(p) = shared.prefs.lock() {
                if let Some((rect, _)) = placement::restore(&p.window, &platform::monitors()) {
                    platform::place_main_window(rect);
                }
                set_theme(&ctx, p.theme);
            }
            install_fonts(&ctx);
            let tray_shared = shared.clone();
            let tray_ctx = ctx.clone();
            // tray::install logs "tray icon registered" or "tray icon failed: <err>".
            let _ = tray::install(move |cmd| {
                crate::lab_control::note_tray(&cmd);
                on_tray(cmd, &tray_shared, &tray_ctx)
            });
            // Facts that change the tray wake the loop once; `tray_sync` applies them.
            let marks_ctx = ctx.clone();
            crate::marks::set_waker(Box::new(move || marks_ctx.request_repaint()));
            let qa_ctx = ctx.clone();
            crate::quick_actions::set_waker(Arc::new(move || qa_ctx.request_repaint()));
            tray_sync();
            let open_ctx = ctx.clone();
            *OPEN_WAKER.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(Box::new(move || open_ctx.request_repaint()));
            let show_ctx = ctx.clone();
            let show_shared = shared.clone();
            show.listen(move || {
                show_shared.hidden.store(false, Ordering::Release);
                platform::show_main_window();
                show_ctx.request_repaint();
            });
            let mut feed = feed;
            if let Some(f) = feed.as_mut() {
                let wake_ctx = ctx.clone();
                f.set_waker(Box::new(move || wake_ctx.request_repaint()));
            }
            // A pop-out's move or resize ended, or its window menu was used.
            let pop_ctx = ctx.clone();
            platform::set_popout_waker(Box::new(move || pop_ctx.request_repaint()));
            let mut hub = Hub::new(shared, pages, feed, hooks);
            hub.popouts_held = start_in_tray;
            hub.start_hotkeys(&ctx);
            if let Some(f) = finder.as_ref() {
                let wake_ctx = ctx.clone();
                f.set_waker(Box::new(move || wake_ctx.request_repaint()));
            }
            hub.search = finder;
            // The strips' saves and the programs' output ask for a frame when they change.
            hub.host = host;
            if let Some(h) = hub.host.as_mut() {
                let wake_ctx = ctx.clone();
                h.on_answer(Arc::new(move || wake_ctx.request_repaint()));
            }
            // Choose file for file settings: the Windows picker (tests leave it out).
            hub.panels.picker = Some(hideout_panels::model::Picker(Box::new(platform::pick_file)));
            // A `pick` button on an app's page (v1.34): the Windows folder picker.
            hub.panels.folder_picker = Some(hideout_panels::model::Picker(Box::new(
                platform::pick_folder_titled,
            )));
            hub.capture = start_capture(&hub.shared.paths, &ctx);
            // Lab control (#1003): a lab hub only; nothing starts on the user's hub.
            let _ = crate::lab_control::start(&hub.shared.paths, &ctx, flyout_id());
            Ok(Box::new(hub))
        }),
        &event_loop,
    );
    let mut gate = crate::wake::Gate::new(
        app,
        platform::main_window_drawable,
        side_windows_live,
        flyout::take_kick,
        platform::main_window_id,
        tray_sync,
    );
    let result = event_loop.run_app(&mut gate);
    log::info!("window closed: {result:?}");
    finish_saves();
    log::logger().flush();
    result.map_err(|e| e.to_string())
}

/// The lab capture pipe (#1002), only on a lab folder with `HIDEOUT_LAB_CAPTURE=1`.
fn start_capture(
    paths: &crate::paths::HubPaths,
    ctx: &egui::Context,
) -> Option<Arc<crate::capture::Slot>> {
    use crate::capture;
    if !capture::enabled(paths, |k| std::env::var_os(k)) {
        return None;
    }
    let name = capture::pipe_name(paths);
    let slot = Arc::new(capture::Slot::default());
    let wake_ctx = ctx.clone();
    let on_screen = || capture::OnScreen {
        main: platform::main_window_on_screen(),
        flyout: flyout::live(),
        popouts: POPOUTS_SHOWN.load(Ordering::Acquire),
    };
    match capture::serve(&name, slot.clone(), on_screen, move || {
        wake_ctx.request_repaint()
    }) {
        Ok(()) => {
            log::info!("capture: lab capture on, {name}");
            Some(slot)
        }
        Err(e) => {
            log::warn!("capture: {name}: {e}");
            None
        }
    }
}

fn on_tray(cmd: tray::Command, shared: &Shared, ctx: &egui::Context) {
    match cmd {
        tray::Command::Flyout(icon) => {
            // The flyout is drawn by the main window's frame: ask for one even while the window
            // is hidden (`wake::Gate` runs it while the flyout is wanted, #935). The kick makes
            // the gate run it even when egui's repaint request doesn't reach eframe (#1019).
            if let Ok(mut c) = shared.flyout_click.lock() {
                *c = Some((icon, std::time::Instant::now()));
            }
            flyout::set_live(true);
            flyout::kick();
            ctx.request_repaint();
            return;
        }
        tray::Command::Open => {
            shared.hidden.store(false, Ordering::Release);
            platform::show_main_window()
        }
        // #997, #1076: in this handler, before Hideout shows, the flyout goes: an open not
        // drawn yet is dropped, one on screen is hidden at once (`flyout::dismiss_now`).
        tray::Command::DoubleClick => {
            if let Ok(mut c) = shared.flyout_click.lock() {
                *c = None;
            }
            flyout::hide_now();
            shared.flyout_dismiss.store(true, Ordering::Release);
            shared.hidden.store(false, Ordering::Release);
            platform::show_main_window()
        }
        tray::Command::Pause(on) => {
            shared.paused.store(on, Ordering::Release);
            log::info!("{}", if on { "paused" } else { "resumed" });
            crate::marks::note_paused(on);
            crate::quick_actions::note_paused(on);
            tray_sync();
        }
        // The user's word (contract v1.41): the hub applies it and saves it; the item then
        // follows `hub.gaming`.
        tray::Command::Gaming(on) => crate::marks::gaming_click(on),
        // Sets the games running now aside; the hub's facts then change the item.
        tray::Command::NotGaming => crate::marks::not_gaming_click(),
        tray::Command::Quit => shared.ask_quit(ctx),
        tray::Command::StartNormally => match &shared.start_normally {
            Some(f) => {
                log::info!("Start normally from the tray");
                f();
            }
            None => log::warn!("Start normally from the tray: no supervisor in this hub"),
        },
        search @ (tray::Command::StartRound | tray::Command::StopFinding) => {
            use hideout_supervisor::bisect::Act;
            let act = if search == tray::Command::StartRound {
                Act::StartNext
            } else {
                Act::Stop
            };
            log::info!("{act:?} from the tray");
            let f = FINDER.lock().unwrap_or_else(|e| e.into_inner()).clone();
            match f {
                Some(f) => f.act(act),
                None => log::warn!("{act:?} from the tray: no search in this hub"),
            }
        }
        // The user's own click (#1234): `action.invoke {source: "tray"}`; no confirm, the menu
        // has closed. Paused, the item is grey and nothing is pressed.
        tray::Command::QuickAction(n) => {
            if shared.paused.load(Ordering::Acquire) {
                log::info!("tray: quick action {n} while paused; nothing pressed");
            } else {
                crate::quick_actions::press(n);
            }
        }
        tray::Command::Resume => crate::marks::resume(),
        tray::Command::RunOnItsOwn(app) => match &shared.run_on_its_own {
            Some(f) => {
                log::info!("Run {app} on its own from the tray");
                f(app);
            }
            None => log::warn!("Run {app} on its own from the tray: no supervisor in this hub"),
        },
    }
    // A hidden or minimised window draws nothing: it repaints when Windows shows it again (#935).
    if platform::main_window_on_screen() {
        ctx.request_repaint();
    }
}

fn set_theme(ctx: &egui::Context, choice: ThemeChoice) {
    ctx.set_visuals_of(egui::Theme::Light, visuals(&theme::LIGHT));
    ctx.set_visuals_of(egui::Theme::Dark, visuals(&theme::DARK));
    ctx.all_styles_mut(crate::kit::metrics);
    ctx.set_theme(match choice {
        ThemeChoice::System => egui::ThemePreference::System,
        ThemeChoice::Light => egui::ThemePreference::Light,
        ThemeChoice::Dark => egui::ThemePreference::Dark,
    });
}

/// The header's icon, title and state line, in the room its right end leaves. A title that
/// doesn't fit is cut with an ellipsis (whole on hover) and leaves the state line up to half.
fn header_title(ui: &mut egui::Ui, t: &Tokens, look: &Look) {
    ui.label(egui::RichText::new(look.icon).size(16.0).color(c(t.text)));
    let line = look.state_line();
    let room = ui.available_width();
    let state = line.as_ref().map_or(0.0, |line| {
        let font = egui::TextStyle::Body.resolve(ui.style());
        let galley = ui.fonts_mut(|f| f.layout_no_wrap(line.clone(), font, Color32::PLACEHOLDER));
        galley.size().x + ui.spacing().item_spacing.x
    });
    ui.scope(|ui| {
        ui.set_max_width((room - state).max(room / 2.0));
        let title = egui::RichText::new(&look.title)
            .size(16.0)
            .strong()
            .color(c(t.text));
        ui.add(egui::Label::new(title).truncate());
    });
    if let Some(line) = line {
        let stopped = matches!(look.state, TabState::Stopped(_));
        let col = if stopped { t.danger } else { t.text_muted };
        ui.add(egui::Label::new(egui::RichText::new(line).color(c(col))).truncate());
    }
}

fn c(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb.0, rgb.1, rgb.2)
}

fn visuals(t: &Tokens) -> egui::Visuals {
    let mut v = if t.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.panel_fill = c(t.bg);
    v.window_fill = c(t.surface);
    v.extreme_bg_color = c(t.surface);
    // Text inputs keep this fill inside a page, where `extreme_bg_color` is the meter track.
    v.text_edit_bg_color = Some(c(t.surface));
    v.faint_bg_color = c(t.chrome);
    v.window_stroke = egui::Stroke::new(1.0_f32, c(t.border));
    v.hyperlink_color = c(t.accent);
    v.error_fg_color = c(t.danger);
    v.selection.bg_fill = c(t.accent);
    v.selection.stroke = egui::Stroke::new(1.0_f32, c(t.on_accent));
    v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, c(t.text));
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, c(t.border));
    v.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, c(t.text));
    v.widgets.hovered.fg_stroke = egui::Stroke::new(1.0_f32, c(t.text));
    v.widgets.active.fg_stroke = egui::Stroke::new(1.0_f32, c(t.text));
    crate::kit::controls(&mut v, t);
    v
}

/// Windows' own UI fonts: the hub ships none (egui's bundled fonts aren't MIT or Apache-2.0).
/// The files are mapped read-only, not read: their pages are shared with every other process
/// using them and never count as the hub's private memory. Owned bytes would count twice, as
/// epaint copies an owned font when it parses it (#935).
fn install_fonts(ctx: &egui::Context) {
    let dir = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "C:\\Windows".into())
        .join("Fonts");
    let mut fonts = egui::FontDefinitions::empty();
    let mut add = |name: &str, files: &[&str], family: egui::FontFamily| {
        for f in files {
            if let Some(bytes) = platform::map_file(&dir.join(f)) {
                fonts.font_data.insert(
                    name.to_owned(),
                    Arc::new(egui::FontData::from_static(bytes)),
                );
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .push(name.to_owned());
                return true;
            }
        }
        false
    };
    let ui = add(
        "ui",
        &["segoeui.ttf", "arial.ttf"],
        egui::FontFamily::Proportional,
    );
    let mono = add(
        "mono",
        &["consola.ttf", "cour.ttf"],
        egui::FontFamily::Monospace,
    );
    // Symbols (arrows, the middle dot), then Windows' icon font for the published icons it
    // draws best (the microphone), for both families.
    let symbols = add("symbols", &["seguisym.ttf"], egui::FontFamily::Proportional);
    let icons = add(
        "icons",
        &["SegoeIcons.ttf", "segmdl2.ttf"],
        egui::FontFamily::Proportional,
    );
    let bold = add(
        "bold",
        &["segoeuib.ttf", "seguisb.ttf"],
        egui::FontFamily::Name(BOLD_FAMILY.into()),
    );
    for (name, found) in [("symbols", symbols), ("icons", icons)] {
        if found {
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .push(name.into());
        }
    }
    if !mono && ui {
        fonts
            .families
            .insert(egui::FontFamily::Monospace, vec!["ui".into()]);
    }
    if !ui && mono {
        fonts
            .families
            .insert(egui::FontFamily::Proportional, vec!["mono".into()]);
    }
    if !ui && !mono {
        log::error!("no UI font found in {}", dir.display());
        return;
    }
    // The bold face, for the few lines that need weight (a path in a confirm). Always defined,
    // as egui panics on a named family that has no fonts: without the file it is the UI face.
    if bold {
        // The symbols still draw in a bold line.
        if let Some(f) = fonts.families.get(&egui::FontFamily::Proportional).cloned() {
            let b = fonts
                .families
                .entry(egui::FontFamily::Name(BOLD_FAMILY.into()))
                .or_default();
            b.extend(f.into_iter().filter(|n| n != "ui"));
        }
    } else if let Some(f) = fonts.families.get(&egui::FontFamily::Proportional).cloned() {
        fonts
            .families
            .insert(egui::FontFamily::Name(BOLD_FAMILY.into()), f);
    }
    ctx.set_fonts(fonts);
}

/// The name of the bold font family `install_fonts` defines.
pub(crate) const BOLD_FAMILY: &str = "hideout-bold";

/// What a tab shows in the page area.
enum Target {
    /// Home: drawn by the hub from what it knows of every app.
    Home,
    Page(usize),
    Panel(PanelKey),
}

struct Hub {
    shared: Arc<Shared>,
    pages: Vec<Box<dyn Page>>,
    tabs: Tabs,
    /// "Close <Title>?" is open for these tabs.
    asking: Option<Vec<TabId>>,
    /// "Quit Hideout?" is open (#1012.5).
    quitting: bool,
    /// The ask said Quit anyway, or nothing was unsaved: `update` ends the process.
    quit_now: bool,
    /// Pop-out window-menu picks taken at the frame's start, for the pop-out pass.
    menu_cmds: Vec<(isize, platform::MenuCommand)>,
    panels: PanelHost,
    feed: Option<Box<dyn PanelFeed>>,
    hooks: Option<Box<dyn TabHooks>>,
    title: String,
    palette: Palette,
    /// From manifests and the registry (H2.2); empty until modules exist.
    entries: Vec<Entry>,
    /// The tray flyout while it is open.
    flyout: Option<FlyoutState>,
    /// When the flyout last closed because it lost focus (a tray click's toggle).
    flyout_closed_by_focus: Option<std::time::Instant>,
    /// The tray panel's tile layout, saved in `hideout.toml` `[tray]`.
    tray_layout: TrayLayout,
    /// The stopped card whose main button has had the focus (module page, ladder step): the
    /// button takes it once when the card appears.
    card_focus: HashMap<PanelKey, &'static str>,
    /// Per module, why its card's **Start again** was refused (#1553), until the next click.
    off_refused: HashMap<String, String>,
    /// Withdrawn cards whose check was running last frame: when it ends, Check for updates
    /// takes the focus back (the disabled "Checking…" button dropped it, #1049).
    card_checking: HashSet<PanelKey>,
    /// The page the focus rule last saw: opening another page (and coming back) focuses the
    /// card's main button again.
    card_target: Option<TabId>,
    /// Lab captures (#1002): `None` unless the lab switch is on.
    capture: Option<Arc<crate::capture::Slot>>,
    /// The pop-out windows that are open (H2.11).
    popouts: Vec<Popout>,
    /// `hideout.toml`'s `[windows]`: per page, popped out, Keep on top, places (§2.5).
    windows: BTreeMap<String, PageWindow>,
    /// Started in the tray: pop-outs wait until Hideout is first shown.
    popouts_held: bool,
    /// The active tab last frame: a placeholder that becomes active brings its window forward.
    last_active: Option<TabId>,
    /// Frames drawn without rest say so in the log, with what asked for them (#2093).
    frame_rate: crate::frame_rate::FrameRate,
    /// The page area's size (points): a new pop-out's size.
    page_size: egui::Vec2,
    /// Close page with unsaved work: "Close <page>?" shows in that pop-out.
    popout_asking: Option<TabId>,
    /// Per page, the element of it that last had the focus (in either window): popping out and
    /// docking back put the focus there again (#1012).
    page_focus: HashMap<TabId, egui::Id>,
    /// The focus to give an element of this page the next time its body is drawn.
    focus_page: Option<(TabId, egui::Id)>,
    /// The pop-out title row's focusable elements, in focus order (the same in every pop-out):
    /// F6 tells the title row from the page by them.
    popout_title_ids: Vec<egui::Id>,
    /// The one polite announcement of a pop out or dock back, while it is fresh.
    announce: Option<Announce>,
    /// Finding the module that breaks Hideout (#1033): the bar's search.
    search: Option<FinderHost>,
    /// The search view last drawn (its `seq`): a new one is said once and takes the focus.
    search_seq: u64,
    /// This frame's modules in the search that are off now (id, name): their sidebar entries
    /// are muted and their pages say "Off for this round".
    search_off: HashMap<String, String>,
    /// This frame's search bar offers Stop finding: a held app's line names it (#1517).
    search_stop: bool,
    /// Home is on screen, so the tiles are live (as while the flyout is open).
    home_live: bool,
    /// A card's primary button had the focus at the end of the last frame: Esc keeps it there.
    search_focused: bool,
    /// "<Module> was removed; its window was closed." in the status strip (#1012.4).
    removed_notice: Option<Notice>,
    /// The bound keys as system-wide hotkeys (#991); `None` without a router (a second hub,
    /// tests).
    hotkeys: Option<crate::hotkeys::Hotkeys>,
    /// The list column beside the rail (§5.10).
    column: column::Column,
    /// The host strip's control (slice 8 F15); `None` without one.
    host: Option<Box<dyn crate::host_strip::HostControl>>,
    /// The strips' view state and the saved ribbon choices last read.
    host_view: host_ui::HostView,
}

/// A line the status strip shows for a while (#1012.4): [`NOTICE_FOR`] of the main window on
/// screen, counted from the first frame it is seen there, so a hub in the tray keeps it for when
/// it is opened.
#[derive(Clone, Debug, PartialEq)]
struct Notice {
    text: String,
    until: Option<std::time::Instant>,
}

/// How long a status-strip notice stays once seen.
const NOTICE_FOR: std::time::Duration = std::time::Duration::from_secs(10);

/// Where an announcement is said: the window the focus is in after the move.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Said {
    Main,
    Popout(TabId),
    /// The tray flyout: a tile's phase change while it is open (#991).
    Flyout,
}

/// One polite announcement (#1012): a live node with its own id, so the screen reader says it
/// once, when it appears; it leaves the tree on the first frame after [`ANNOUNCE_FOR`].
#[derive(Clone, Debug)]
struct Announce {
    text: String,
    place: Said,
    n: u64,
    at: std::time::Instant,
    /// Its node was in a frame of its window (so the screen reader has had it).
    said: bool,
}

/// How long an announcement stays in the tree (it is said when it appears).
const ANNOUNCE_FOR: std::time::Duration = std::time::Duration::from_secs(3);

/// Puts `text` in the announcement `slot`, said once, politely, in `place`'s window: a fresh
/// node id, so it is said again even when the words are the same.
fn say_in(slot: &mut Option<Announce>, text: String, place: Said) {
    let n = slot.as_ref().map_or(0, |a| a.n + 1);
    *slot = Some(Announce {
        text,
        place,
        n,
        at: std::time::Instant::now(),
        said: false,
    });
}

/// How long the announcement in `slot` still holds its place against one for `place`: it is
/// for another window, not drawn there yet, and still fresh. A tile's change then waits.
fn held_for_other(slot: &Option<Announce>, place: &Said) -> Option<std::time::Duration> {
    slot.as_ref()
        .filter(|a| &a.place != place && !a.said)
        .and_then(|a| ANNOUNCE_FOR.checked_sub(a.at.elapsed()))
        .filter(|left| !left.is_zero())
}

/// The announcement's live node in `place`'s window, while it is fresh. No frame is asked for:
/// a stale one goes with the next frame that comes anyway.
fn announce_node(slot: &mut Option<Announce>, ctx: &egui::Context, place: &Said) {
    let Some(a) = slot.as_ref().filter(|a| &a.place == place) else {
        return;
    };
    if a.at.elapsed() >= ANNOUNCE_FOR {
        *slot = None;
        return;
    }
    let (id, text) = (egui::Id::new(("hideout.announce", a.n)), a.text.clone());
    if let Some(a) = slot.as_mut() {
        a.said = true;
    }
    ctx.accesskit_node_builder(id, |n| {
        n.set_role(egui::accesskit::Role::Status);
        n.set_live(egui::accesskit::Live::Polite);
        n.set_label(text);
    });
}

/// "Chat opened in its own window".
fn opened_words(title: &str) -> String {
    format!("{title} opened in its own window")
}

/// "Chat docked, tab 3 of 4".
fn docked_words(title: &str, n: usize, m: usize) -> String {
    format!("{title} docked, tab {n} of {m}")
}

/// "Art was removed; its window was closed." (the pop-outs plan's wording); "its windows were
/// closed." when it had more than one page out.
fn removed_words(module: &str, windows: usize) -> String {
    if windows > 1 {
        format!("{module} was removed; its windows were closed.")
    } else {
        format!("{module} was removed; its window was closed.")
    }
}

/// The open tray flyout.
struct FlyoutState {
    /// The tray icon it opened from (physical pixels).
    icon: placement::Rect,
    /// Edit tiles is open.
    editing: bool,
    /// It had the focus once: losing it now closes the flyout.
    had_focus: bool,
    /// The height (points) it was last placed with; `None` before it is first shown.
    placed: Option<f32>,
    /// Frames that couldn't find its window yet.
    misses: u8,
    /// When it was first shown (placed), for the focus hand-off check (#1000).
    shown_at: Option<std::time::Instant>,
    /// The first tile takes the keyboard focus in the next frame (it just opened).
    focus_first: bool,
    /// The tiles' phases said or seen since it opened (#991): a new one per open, so nothing
    /// that changed while it was closed is said.
    announcer: hideout_panels::TileAnnouncer,
}

/// The flyout's viewport.
pub(crate) fn flyout_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("hideout.tray.flyout")
}

/// **Update Hideout** with no module's release known (the tray tile): no release page is known,
/// so nothing opens and the Update Hideout rows say [`hideout_contract::release::NO_RELEASE_LINE`].
pub fn open_update_page() -> bool {
    open_update_page_at("")
}

/// **Update Hideout** for a module whose catalog names the Hideout release it needs (#991,
/// §7.8 v1.11): opens that `hideout-v*` release's page ([`crate::update_page`] of `url`) and
/// nothing else. With no such release it opens no web page (gap 6).
pub fn open_update_page_at(url: &str) -> bool {
    let opened = hideout_contract::release::press_update(url, |page| {
        log::info!("update hideout: opening {page}");
        platform::open_url(page);
    });
    if !opened {
        log::info!("update hideout: no hideout-v* release; opened nothing");
    }
    opened
}

fn layout_from(p: &crate::prefs::TrayPrefs) -> TrayLayout {
    TrayLayout {
        order: p.order.clone(),
        hidden: p.hidden.iter().cloned().collect(),
        shown: p.shown.iter().cloned().collect(),
    }
}

fn prefs_from(l: &TrayLayout) -> crate::prefs::TrayPrefs {
    crate::prefs::TrayPrefs {
        order: l.order.clone(),
        hidden: l.hidden.iter().cloned().collect(),
        shown: l.shown.iter().cloned().collect(),
    }
}

/// What one flyout frame saw.
struct FlyoutFrame {
    /// A tile's announcement waits: draw again in this long (once, #991).
    wake: Option<std::time::Duration>,
    focused: Option<bool>,
    close: bool,
    report: hideout_panels::tray::TrayReport,
    /// The panel's height in points (the grid plus its margins).
    height: f32,
    /// **Review** on the needs-you line.
    review: bool,
}

/// The flyout's needs-you line: the first app that needs the person, and how many more do.
pub(crate) struct FlyoutNeeds {
    pub(crate) first: String,
    pub(crate) more: usize,
}

const FLYOUT_REVIEW: &str = "Review\u{2026}";
const FLYOUT_REVIEW_NAME: &str = "Review what needs you";

fn flyout_needs_line(n: &FlyoutNeeds) -> String {
    format!("{} needs you", n.first)
}

fn flyout_more_line(more: usize) -> String {
    format!("and {more} more")
}

/// The flyout's margin, in points.
const FLYOUT_MARGIN: i8 = 14;

/// The flyout's frame: the surface with a border.
fn flyout_frame(t: &Tokens) -> egui::Frame {
    egui::Frame::new()
        .fill(c(t.surface))
        .stroke(egui::Stroke::new(1.0_f32, c(t.border)))
        .inner_margin(egui::Margin::same(FLYOUT_MARGIN))
}

/// The flyout's contents inside its frame, a small Home: its name, one needs-you line when
/// an app needs the person, then the tray panel. Returns the report, the height the flyout
/// needs (frame included) and whether Review was pressed. Window-free (the review renders it).
fn flyout_panel(
    ui: &mut egui::Ui,
    panels: &mut PanelHost,
    layout: &mut TrayLayout,
    editing: &mut bool,
    t: &Tokens,
    needs: Option<&FlyoutNeeds>,
) -> (hideout_panels::tray::TrayReport, f32, bool) {
    // A meter's track is `extreme_bg_color`; here it lies on the flyout's surface.
    ui.visuals_mut().extreme_bg_color = c(theme::meter_track(t, t.surface));
    // A text input on the flyout's surface keeps the page colour, so it stands out.
    ui.visuals_mut().text_edit_bg_color = Some(c(t.bg));
    let now = std::time::Instant::now();
    // Measured on a child: a panel's own rect is the whole window.
    let mut review = false;
    let r = ui.vertical(|ui| {
        if !*editing {
            ui.label(egui::RichText::new(PRODUCT).strong().color(c(t.text)));
            ui.add_space(crate::kit::GAP);
            if let Some(n) = needs {
                crate::kit::plate(t)
                    .stroke(egui::Stroke::new(1.0_f32, c(t.attention)))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new(flyout_needs_line(n))
                                        .strong()
                                        .color(c(t.text)),
                                );
                                if n.more > 0 {
                                    ui.label(
                                        egui::RichText::new(flyout_more_line(n.more))
                                            .size(crate::kit::SMALL)
                                            .color(c(t.text_muted)),
                                    );
                                }
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let b = ui.button(FLYOUT_REVIEW);
                                    ui.ctx().accesskit_node_builder(b.id, |n| {
                                        n.set_label(FLYOUT_REVIEW_NAME)
                                    });
                                    review = b.clicked();
                                },
                            );
                        });
                    });
                ui.add_space(crate::kit::GAP);
            }
        }
        hideout_panels::tray_panel_ui(panels, ui, layout, editing, now)
    });
    let frame = 2.0 * (FLYOUT_MARGIN as f32 + 1.0);
    (r.inner, r.response.rect.height() + frame, review)
}

fn key_of(id: &TabId) -> Option<PanelKey> {
    match id {
        TabId::Panel { module, panel } => Some(PanelKey::new(module, panel)),
        TabId::Page { .. } => None,
    }
}

impl Hub {
    fn new(
        shared: Arc<Shared>,
        pages: Vec<Box<dyn Page>>,
        feed: Option<Box<dyn PanelFeed>>,
        hooks: Option<Box<dyn TabHooks>>,
    ) -> Self {
        let ids: Vec<String> = pages.iter().map(|p| p.id().to_string()).collect();
        // Hub pages that are gone are dropped; module tabs wait for their module ("Starting").
        let exists = |id: &TabId| match id {
            TabId::Page { page } => page == HOME || ids.contains(page),
            TabId::Panel { .. } => true,
        };
        let file = shared.paths.tabs_file();
        let tabs = match Tabs::load(&file, exists) {
            Ok(Some(t)) => t,
            Ok(None) => {
                // First start: Home is open.
                let mut t = Tabs::default();
                t.open(TabId::page(HOME));
                t
            }
            Err(e) => {
                log::warn!("tabs ignored (file kept as it is): {e}");
                Tabs::default()
            }
        };
        let (tray_layout, windows, keys, column) = shared
            .prefs
            .lock()
            .map(|p| {
                let (windows, errors) = popout::load(&p.rest);
                for e in errors {
                    log::warn!("{e}; that page opens at the fallback place");
                }
                (
                    layout_from(&p.tray),
                    windows,
                    p.keys.clone(),
                    p.column.clone(),
                )
            })
            .unwrap_or_default();
        // The keys bound with Set key (#991), `[keys]` in hideout.toml.
        let mut panels = PanelHost::default();
        for (target, key) in keys {
            match target.split_once('/') {
                Some((module, action)) => panels.set_key(module, action, Some(key)),
                None => log::warn!("hideout.toml [keys]: {target:?} is no <module>/<action>"),
            }
        }
        Self {
            shared,
            pages,
            tray_layout,
            tabs,
            asking: None,
            quitting: false,
            quit_now: false,
            menu_cmds: Vec::new(),
            panels,
            feed,
            hooks,
            title: String::new(),
            palette: Palette::default(),
            entries: Vec::new(),
            flyout: None,
            flyout_closed_by_focus: None,
            card_focus: HashMap::new(),
            off_refused: HashMap::new(),
            card_checking: HashSet::new(),
            card_target: None,
            capture: None,
            popouts: Vec::new(),
            windows,
            popouts_held: false,
            last_active: None,
            frame_rate: Default::default(),
            page_size: egui::vec2(popout::FIRST_MIN.0 as f32, popout::FIRST_MIN.1 as f32),
            popout_asking: None,
            page_focus: HashMap::new(),
            focus_page: None,
            popout_title_ids: Vec::new(),
            announce: None,
            search: None,
            search_seq: 0,
            search_off: HashMap::new(),
            search_stop: false,
            home_live: false,
            search_focused: false,
            removed_notice: None,
            hotkeys: None,
            column: column::Column::new(column),
            host: None,
            host_view: host_ui::HostView::default(),
        }
    }

    /// Registers the bound keys system-wide (#991): a press sends `action.invoke` through the
    /// router from the hotkey thread, so it works with the window in the tray.
    fn start_hotkeys(&mut self, ctx: &egui::Context) {
        // The tray menu's quick actions (#1234): their presses, and the bound keys they show.
        // An item's module is not started here: a press starts it (§4.6, v1.16).
        crate::quick_actions::set_invoker(self.feed.as_ref().and_then(|f| f.tray_invoker()));
        crate::quick_actions::note_keys(&self.panels.bound_keys());
        let Some(invoke) = self.feed.as_ref().and_then(|f| f.key_invoker()) else {
            return;
        };
        let wake_ctx = ctx.clone();
        self.hotkeys = crate::hotkeys::Hotkeys::start(
            Box::new(move |m, a| invoke(m, a)),
            Box::new(move || wake_ctx.request_repaint()),
        );
        if let Some(h) = &self.hotkeys {
            h.set(self.panels.bound_keys());
        }
        self.start_bound_modules();
    }

    /// A module with a bound key must be running for the key to work (§4.6): the feed starts
    /// the ones that aren't, as it would at enable.
    fn start_bound_modules(&mut self) {
        let mut modules: Vec<String> = self
            .panels
            .bound_keys()
            .into_iter()
            .map(|(m, _, _)| m)
            .collect();
        modules.dedup();
        if let Some(f) = self.feed.as_mut() {
            f.keys_bound(&modules);
        }
    }

    /// While a Keys row waits for a key (Set key), this frame's key presses are its and nobody
    /// else's: Ctrl+W must bind, not close the tab. `ctx` is the window the row is drawn in.
    fn capture_keys(&mut self, ctx: &egui::Context) {
        if self.panels.capturing().is_none() {
            return;
        }
        let vid = ctx.viewport_id();
        // It ends on a click outside its row, or when its window loses the focus (#1087).
        let (clicks, unfocused) = ctx.input(|i| {
            let clicks: Vec<Option<egui::Pos2>> = i
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::PointerButton {
                        pos, pressed: true, ..
                    } => Some(Some(*pos)),
                    _ => None,
                })
                .collect();
            let lost = i
                .events
                .iter()
                .any(|e| matches!(e, egui::Event::WindowFocused(false)));
            (clicks, lost || !i.focused)
        });
        if unfocused {
            self.panels.capture_window_unfocused(vid);
        }
        for pos in clicks {
            self.panels.capture_click(vid, pos);
        }
        if self.panels.capturing().is_none() {
            return;
        }
        let presses = ctx.input_mut(|i| {
            let mut out = Vec::new();
            i.events.retain(|e| match e {
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed,
                    modifiers,
                    ..
                } => {
                    if *pressed {
                        out.push((physical_key.unwrap_or(*key), *modifiers));
                    }
                    false
                }
                egui::Event::Text(_) => false,
                _ => true,
            });
            out
        });
        for (key, mods) in presses {
            use hideout_panels::keys::{types_char, Chord, Press};
            let mut press = Chord::press(key, mods);
            // A chord that types a character here (AltGr) stays the user's.
            if let Press::Bind(c) = &press {
                if let Some(text) = crate::hotkeys::chord_types(c) {
                    press = Press::Typed(types_char(&c.to_string(), &text));
                }
            }
            self.panels.capture_press(press);
        }
    }

    /// Bound keys the user changed are saved (`[keys]`) and registered again; a key the
    /// system refused shows on its row.
    fn keys_sync(&mut self) {
        if let Some(list) = self.panels.take_keys_changed() {
            if let Ok(mut p) = self.shared.prefs.lock() {
                p.keys = list
                    .iter()
                    .map(|(m, a, k)| (format!("{m}/{a}"), k.clone()))
                    .collect();
                self.shared.save_prefs(&p);
            }
            crate::quick_actions::note_keys(&list);
            if let Some(h) = &self.hotkeys {
                h.set(list);
            }
            self.start_bound_modules();
        }
        let Some(refused) = self.hotkeys.as_ref().and_then(|h| h.take_refused()) else {
            return;
        };
        for (m, a, k) in self.panels.bound_keys() {
            let elsewhere = hideout_panels::keys::taken_elsewhere(&k);
            if refused.iter().any(|r| r.0 == m && r.1 == a) {
                self.panels.set_key_note(&m, &a, Some(elsewhere));
            } else if self.panels.key_note(&m, &a) == Some(elsewhere.as_str()) {
                self.panels.set_key_note(&m, &a, None);
            }
        }
    }

    /// Says `text` once, politely, in `place`'s window.
    fn say(&mut self, text: String, place: Said) {
        say_in(&mut self.announce, text, place);
    }

    /// The announcement's live node in `place`'s window, while it is fresh.
    fn announce_ui(&mut self, ctx: &egui::Context, place: &Said) {
        announce_node(&mut self.announce, ctx, place);
    }

    /// The page's icon glyph (its panel's `icon`, a hub page's own).
    fn page_icon(&self, id: &TabId) -> &'static str {
        let name = match self.target(id) {
            Some(Target::Home) => return HOME_GLYPH,
            Some(Target::Page(p)) => self.pages[p].icon().to_string(),
            Some(Target::Panel(key)) => self
                .panels
                .panel(&key)
                .map(|p| p.icon.clone())
                .unwrap_or_default(),
            None => String::new(),
        };
        hideout_panels::tray::icon_glyph(&name)
    }

    fn close_flyout(&mut self, ctx: &egui::Context, by_focus: bool) {
        if self.flyout.take().is_some() {
            // Home's tiles stay live while Home is on screen.
            self.panels.set_tray_open(self.home_live);
            // A tile's announcement goes with the flyout (it would be said again on reopening).
            if self
                .announce
                .as_ref()
                .is_some_and(|a| a.place == Said::Flyout)
            {
                self.announce = None;
            }
            if by_focus {
                self.flyout_closed_by_focus = Some(std::time::Instant::now());
            }
            // One more frame drops its window (it isn't shown in that frame).
            ctx.request_repaint();
        }
    }

    /// Shows Hideout's own window (from the flyout).
    fn show_main(&self) {
        self.shared.hidden.store(false, Ordering::Release);
        platform::show_main_window();
    }

    fn save_tray_layout(&self) {
        let Ok(mut p) = self.shared.prefs.lock() else {
            return;
        };
        p.tray = prefs_from(&self.tray_layout);
        self.shared.save_prefs(&p);
    }

    /// The tray flyout (#991): opened and closed by tray clicks, drawn as its own window from
    /// this frame, closed on focus loss, Esc, or anything that leaves it.
    fn flyout_ui(
        &mut self,
        ctx: &egui::Context,
        t: &Tokens,
        mut capture: Option<std::sync::mpsc::Sender<crate::capture::Shot>>,
    ) {
        let click = self
            .shared
            .flyout_click
            .lock()
            .ok()
            .and_then(|mut c| c.take());
        // A double click hid it already (#1076): gone now, not a "closed by focus" toggle.
        if self.shared.flyout_dismiss.swap(false, Ordering::AcqRel) {
            self.close_flyout(ctx, false);
        }
        if let Some((icon, at)) = click {
            match flyout::on_click(self.flyout.is_some(), self.flyout_closed_by_focus, at) {
                flyout::Click::Open => {
                    self.flyout = Some(FlyoutState {
                        icon,
                        editing: false,
                        had_focus: false,
                        placed: None,
                        misses: 0,
                        shown_at: None,
                        focus_first: true,
                        announcer: Default::default(),
                    });
                    self.panels.set_tray_open(true);
                }
                flyout::Click::Close => self.close_flyout(ctx, false),
                flyout::Click::Nothing => {}
            }
        }
        let needs = self.flyout.as_ref().and_then(|_| {
            let all = self.home_needs();
            all.first().map(|(_, look)| FlyoutNeeds {
                first: look.title.clone(),
                more: all.len() - 1,
            })
        });
        let Some(fly) = self.flyout.as_mut() else {
            flyout::set_live(false);
            platform::forget_flyout();
            return;
        };
        flyout::set_live(true);
        let title = window_title("Tray");
        let builder = egui::ViewportBuilder::default()
            .with_title(title.clone())
            .with_decorations(false)
            .with_resizable(false)
            .with_taskbar(false)
            .with_always_on_top()
            // Shown once placed against the taskbar (no flash at a default spot).
            .with_visible(false)
            .with_inner_size([flyout::WIDTH, flyout::FIRST_HEIGHT]);
        let (panels, layout) = (&mut self.panels, &mut self.tray_layout);
        let editing = &mut fly.editing;
        let (announcer, announce) = (&mut fly.announcer, &mut self.announce);
        let focus_first = std::mem::take(&mut fly.focus_first);
        let frame = ctx.show_viewport_immediate(flyout_id(), builder, |ctx, class| {
            let focused = ctx.input(|i| i.viewport().focused);
            // Esc closes an open ··· menu first (the menu takes it), then the flyout.
            let menu_open = egui::Popup::is_any_open(ctx);
            let close = ctx.input_mut(|i| {
                (!menu_open && i.consume_key(Modifiers::NONE, Key::Escape))
                    || i.viewport().close_requested()
            });
            // Keyboard (#991): the first tile has the focus when it opens; the Menu key opens
            // the focused tile's ··· menu like Shift+F10.
            if focus_first && !*editing {
                // A tray click (pointer): the ring waits for a key. tray-icon sends no keyboard open
                // (notify version 0); a NIN_KEYSELECT open would pass true.
                hideout_panels::tray::focus_first_tile(ctx, panels, layout, false);
            }
            if platform::take_flyout_menu_key() {
                hideout_panels::tray::menu_key(ctx);
            }
            if let Some(tx) = capture.take() {
                crate::capture::queue_readback(ctx, crate::capture::Window::Flyout, tx);
            }
            let draw =
                |ui: &mut egui::Ui| flyout_panel(ui, panels, layout, editing, t, needs.as_ref());
            let (report, height, review) = if class == egui::ViewportClass::Embedded {
                // No second window (tests, or a backend without viewports): an area on top.
                egui::Area::new(egui::Id::new("hideout.tray.flyout"))
                    .order(egui::Order::Foreground)
                    .show(ctx, |ui| flyout_frame(t).show(ui, draw).inner)
                    .inner
            } else {
                egui::CentralPanel::default()
                    .frame(flyout_frame(t))
                    .show(ctx, draw)
                    .inner
            };
            // A tile's phase change, said politely in this frame (the change brought it). A
            // pop-out or dock announcement not yet drawn in its window keeps its place: the tile
            // waits, with one wake for when that one is stale.
            let wake = if let Some(left) = held_for_other(announce, &Said::Flyout) {
                Some(left)
            } else {
                if let Some(text) = announcer.see(&report.phases, std::time::Instant::now()) {
                    say_in(announce, text, Said::Flyout);
                }
                // A change held back by the 5 s window is said when the window ends.
                announcer.wake_in()
            };
            announce_node(announce, ctx, &Said::Flyout);
            FlyoutFrame {
                wake,
                focused,
                close,
                report,
                height,
                review,
            }
        });
        if frame.focused == Some(true) {
            fly.had_focus = true;
        }
        // A whole physical pixel of change, not a rounding: placing resizes, and a resize brings
        // a frame, so a sub-pixel difference would place it again every frame (#1000).
        if flyout::needs_place(fly.placed, frame.height, ctx.pixels_per_point()) {
            let first = fly.placed.is_none();
            if platform::place_flyout(&title, fly.icon, (flyout::WIDTH, frame.height), first) {
                fly.placed = Some(frame.height);
            } else if fly.misses < 3 {
                fly.misses += 1;
                ctx.request_repaint();
            } else if first {
                // Its window can't be found to place: show it where Windows put it.
                ctx.send_viewport_cmd_to(flyout_id(), egui::ViewportCommand::Visible(true));
                fly.placed = Some(frame.height);
            }
            if first && fly.placed.is_some() {
                fly.shown_at = Some(std::time::Instant::now());
            }
        }
        if let Some(d) = frame.report.repaint_in {
            ctx.request_repaint_after(d);
        }
        if let Some(d) = frame.wake {
            ctx.request_repaint_after(d);
        }
        let lost = fly.had_focus && frame.focused == Some(false);
        // Shown but never focused (Windows refused the hand-off): it could never close on focus
        // loss, so it closes after the grace; one wake to look, only while it is up (#1000).
        let unfocused = match flyout::focus_check(
            fly.had_focus,
            frame.focused,
            fly.shown_at,
            std::time::Instant::now(),
        ) {
            flyout::FocusCheck::Fine => false,
            flyout::FocusCheck::LookIn(d) => {
                ctx.request_repaint_after(d);
                false
            }
            flyout::FocusCheck::Close => {
                log::info!("tray flyout closed: it never got the focus");
                true
            }
        };
        let mut leave = frame.close || lost || unfocused;
        if frame.review {
            self.open(TabId::page(HOME));
            self.show_main();
            leave = true;
        }
        for a in frame.report.actions {
            match a {
                TrayAction::Open { module, target } => {
                    if let Some(id) = self.opens_tab(ctx, &module, &target) {
                        self.open(id);
                    }
                    self.show_main();
                    leave = true;
                }
                TrayAction::OpenHub => {
                    self.show_main();
                    leave = true;
                }
                TrayAction::UpdateHub => {
                    // Stays open when nothing opened, so the line under the button is seen.
                    leave |= open_update_page();
                }
                TrayAction::LayoutChanged => self.save_tray_layout(),
            }
        }
        if leave {
            self.close_flyout(ctx, lost && !frame.close);
        }
    }

    fn target(&self, id: &TabId) -> Option<Target> {
        match id {
            TabId::Page { page } if page == HOME => Some(Target::Home),
            TabId::Page { page } => self
                .pages
                .iter()
                .position(|p| p.id() == page)
                .map(Target::Page),
            TabId::Panel { .. } => key_of(id).map(Target::Panel),
        }
    }

    /// A module panel's look with every state this window draws on top of the host's own
    /// (launch failure, withdrawn, waiting, needs-hub, quarantined, updating, restarting). The
    /// tab and the sidebar entry both take it, so they never disagree (#1094).
    fn panel_look(&self, p: &hideout_panels::HostedPanel, popped: bool) -> Look {
        let key = &p.key;
        let mut look = strip::panel_look(p, popped);
        // A failure from launching reads "Couldn't start <Module>" (#983).
        if self.launch_failed(&key.module) {
            look.state = TabState::Stopped(words::couldnt_start_title(&p.module_name));
        }
        // A withdrawn version (#1026): "Art, withdrawn by its publisher".
        if self.panels.module_state(&key.module) == Some("revoked") {
            look.state = TabState::Stopped(words::WITHDRAWN_TAB.into());
        }
        // Waiting, needs a newer Hideout, quarantined, updating (#983).
        if let Some(s) = self.state_look(&key.module) {
            look.state = s;
        }
        // An off app's cold page (v1.30) has the look its greyed page would: off, or "stopped"
        // while the choice is not saved yet (#1553), as `unregistered_look` has it.
        if p.cold && self.panels.module_state(&key.module) == Some("off") {
            look.state = if self.off_unsaved(&key.module).is_some() {
                TabState::Stopped(hideout_panels::state_words("stopped").into())
            } else {
                TabState::Off
            };
        }
        // Restarting: "Restarting, try 3 of 5", which changes once per crash and so
        // needs no repaint (the live countdown is the crash bar's).
        if self.panels.module_state(&key.module) == Some("restarting") {
            let crash = self
                .panels
                .fact(&format!("module.{}.restart", key.module))
                .and_then(|f| f.get("crash"))
                .and_then(|v| v.as_u64());
            look.state = match crash {
                Some(k) => TabState::Retrying(words::restarting_row(0, k as usize)),
                None => TabState::Busy(words::RESTARTING_PLANNED.into()),
            };
        }
        // Safe mode caught it while it was starting (#1517): it won't finish, so no ring.
        if self.held(&key.module) && greyed_starting(&p.state) {
            look.state = TabState::Note(words::TAB_HELD.into());
        }
        look
    }

    /// A tab whose app has no panel registered: restored before the app registered again
    /// (§2.4) it reads "Starting". A held app (#1517) won't register, so nothing is under way.
    fn unregistered_look(&self, module: &str, tab_title: &str, popped: bool) -> Look {
        let held = self.held(module);
        // Off, and not saved (#1553): stopped, held or not.
        let unsaved = self.off_unsaved(module).is_some();
        let state = if unsaved {
            TabState::Stopped(hideout_panels::state_words("stopped").into())
        } else if !held {
            TabState::Busy(hideout_panels::state_words("starting").into())
        } else if self.panels.module_state(module) == Some("off") {
            TabState::Off
        } else {
            TabState::Note(words::TAB_HELD.into())
        };
        Look {
            // A tab just opened has no title yet.
            title: if (held || unsaved) && tab_title.is_empty() {
                self.panels.module_name(module)
            } else {
                tab_title.to_string()
            },
            icon: hideout_panels::tray::icon_glyph(""),
            state,
            mark: Mark::None,
            popped,
        }
    }

    fn look(&self, i: usize) -> Look {
        let tab = &self.tabs.tabs()[i];
        match self.target(&tab.id) {
            Some(Target::Home) => self.home_look(tab.popped),
            Some(Target::Page(p)) => Look {
                title: self.pages[p].title().to_string(),
                icon: hideout_panels::tray::icon_glyph(self.pages[p].icon()),
                state: TabState::Live,
                mark: Mark::None,
                popped: tab.popped,
            },
            Some(Target::Panel(key)) => match self.panels.panel(&key) {
                Some(p) => self.panel_look(p, tab.popped),
                // A child page's tab never shows a kept title (v1.38): the app's row, else the
                // name of the page it is under, until the app answers for it.
                None if tab.id.is_child() => {
                    let title = self.unconfirmed_child_title(&key);
                    self.unregistered_look(&key.module, &title, tab.popped)
                }
                None => self.unregistered_look(&key.module, &tab.title, tab.popped),
            },
            None => Look {
                title: tab.title.clone(),
                icon: hideout_panels::tray::icon_glyph(""),
                state: TabState::Live,
                mark: Mark::None,
                popped: tab.popped,
            },
        }
    }

    /// `install-failed` that came from launching (`module.<id>.failed` is `launch`).
    fn launch_failed(&self, module: &str) -> bool {
        self.panels.module_state(module) == Some("install-failed")
            && self
                .panels
                .fact(&format!("module.{module}.failed"))
                .and_then(|v| v.as_str())
                .is_some_and(|f| matches!(f, "launch" | "missing" | "version"))
    }

    /// Why the app's Off isn't saved, while it is off and `module.<id>.off` is set (#1553).
    fn off_unsaved(&self, module: &str) -> Option<hideout_supervisor::words::OffUnsaved> {
        use hideout_supervisor::words::OffUnsaved;
        if !matches!(self.panels.module_state(module), None | Some("off")) {
            return None;
        }
        self.panels.off_unsaved(module).map(OffUnsaved::from_id)
    }

    /// Safe mode holds the module back (`module.<id>.held`, #1517): a button that would start
    /// it is not drawn.
    fn held(&self, module: &str) -> bool {
        self.panels
            .fact(&format!("module.{module}.held"))
            .and_then(|v| v.as_bool())
            == Some(true)
    }

    /// The module's log (`logs\<id>.log`), in the app Windows opens `.log` files with.
    fn open_log(&self, module: &str) {
        open_module_log(&self.shared.paths.root, module);
    }

    /// "Open <Module>" from a notification: the module's page as the active tab.
    fn take_open_requests(&mut self) {
        let asked = std::mem::take(&mut *OPEN_REQUESTS.lock().unwrap_or_else(|e| e.into_inner()));
        for module in asked {
            self.shared.hidden.store(false, Ordering::Release);
            // A hub page (`hub.settings`): the done card's Start with Windows offer.
            if module.starts_with("hub.") {
                self.open(TabId::page(module));
                continue;
            }
            let page = self
                .panels
                .in_slot(Slot::Page)
                .find(|p| p.key.module == module)
                .map(|p| p.key.clone());
            match page {
                Some(k) => self.open(TabId::panel(&k.module, &k.panel)),
                None => log::info!("open {module}: it has no page yet"),
            }
        }
    }

    /// The crash bar while the module restarts (docs/hideout-supervisor-ux.md): amber, two
    /// lines, Open log. The countdown comes from `module.<id>.restart` and the moment it
    /// arrived, repainted once a second only while the window shows it. The first line is a
    /// polite live region whose name stays the same for the whole crash, so a screen reader says
    /// it once and never reads the countdown.
    fn crash_bar_ui(
        &mut self,
        ui: &mut egui::Ui,
        t: &Tokens,
        key: &PanelKey,
        name: &str,
        popout: bool,
    ) {
        let now = std::time::Instant::now();
        let Some(r) = self.panels.restart(&key.module, now) else {
            return;
        };
        let (line1, line2) = words::crash_bar(name, r.in_s, r.crash as usize);
        let mut open_log = false;
        ui.push_id(("hideout.crash-bar", &key.module), |ui| {
            egui::Frame::new()
                .fill(c(theme::warn_fill(t)))
                .stroke(egui::Stroke::new(1.0_f32, c(t.warn)))
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let first = ui.label(egui::RichText::new(&line1).strong().color(c(t.text)));
                    let said = words::crash_announcement(name);
                    ui.ctx().accesskit_node_builder(first.id, |n| {
                        n.set_live(egui::accesskit::Live::Polite);
                        n.set_label(said);
                    });
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(&line2).color(c(t.text)));
                        ui.label(egui::RichText::new("\u{b7}").color(c(t.text)));
                        open_log = ui.link(words::OPEN_LOG).clicked();
                    });
                });
        });
        if open_log {
            self.open_log(&key.module);
        }
        let minimised = ui.ctx().input(|i| i.viewport().minimized == Some(true));
        // A pop-out stays on screen while the main window is in the tray.
        if !minimised && (popout || !self.shared.hidden.load(Ordering::Acquire)) {
            if let Some(d) = countdown_repaint(r.in_s) {
                ui.ctx().request_repaint_after(d);
            }
        }
        ui.add_space(12.0);
    }

    /// Whether a card's main button takes the focus this frame: when the card appears (or its
    /// page is opened again), and on Esc, which it consumes so Esc does nothing. Never while the
    /// close dialog, the palette or the flyout is up: their own Esc and focus come first.
    fn card_takes_focus(&mut self, ui: &egui::Ui, key: &PanelKey, card: &'static str) -> bool {
        if self.asking.is_some() || self.palette.open || self.flyout.is_some() {
            return false;
        }
        let fresh = self.card_focus.get(key) != Some(&card);
        self.card_focus.insert(key.clone(), card);
        let esc = ui
            .ctx()
            .input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        fresh || esc
    }

    /// The stopped card (crash-stopped): one main button for the ladder's step from
    /// `module.<id>.recovery`, then Copy diagnostics, always last. The main button takes the
    /// focus when the card appears; Esc does nothing.
    fn stopped_card_ui(&mut self, ui: &mut egui::Ui, t: &Tokens, key: &PanelKey, name: &str) {
        let module = &key.module;
        let fact = |k: &str| {
            self.panels
                .fact(&format!("module.{module}.{k}"))
                .and_then(|v| v.as_str())
                .map(String::from)
        };
        let step = Recovery::from_id(fact("recovery").as_deref());
        let previous = fact("previous");
        let main = step.button(name, previous.as_deref());
        let line = step.line(name, previous.as_deref());
        // #1640: in place of the Go back line when the kept version can't be offered.
        let unlisted = fact("unlisted");
        let unchecked = fact("unchecked");
        // A line that comes or goes within one step hands the focus over too.
        let card = match (step, unchecked.is_some()) {
            (Recovery::Last, true) => "last-unchecked",
            _ => step.id(),
        };
        let note = kept_note(unlisted.as_deref(), unchecked.as_deref(), false);
        // Copied, never drawn: the ids belong here (Never shown).
        let diagnostics = format!(
            "Module: {module}\nState: {}\nRecovery: {}",
            self.panels.module_state(module).unwrap_or("unknown"),
            step.id()
        );
        // Held (#1517): the step that would start nothing is a line instead, and no button
        // takes the focus in its place. The last step, Turn off, stays.
        let held = match (step, previous.is_some()) {
            _ if !self.held(module) => None,
            (Recovery::StartAgain | Recovery::Defaults, _) => {
                Some(words::held_start(self.search_stop))
            }
            (Recovery::GoBack, true) => Some(words::held_back(self.search_stop)),
            (Recovery::GoBack, false) | (Recovery::Last, _) => None,
        };
        let focus = held.is_none() && self.card_takes_focus(ui, key, card);
        let (mut pressed, mut copy) = (false, false);
        region_card(ui, t, words::STOPPED, |ui| {
            ui.label(
                egui::RichText::new(format!("\u{26A0} {}", words::STOPPED))
                    .size(16.0)
                    .strong()
                    .color(c(t.danger)),
            );
            ui.add_space(4.0);
            ui.label(egui::RichText::new(words::stopped_body(name)).color(c(t.text)));
            if let Some(l) = &line {
                ui.label(egui::RichText::new(l).color(c(t.text_muted)));
            }
            if let Some(l) = &note {
                kept_note_ui(ui, t, l);
            }
            if let Some(l) = held {
                held_line_ui(ui, t, l);
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if held.is_none() {
                    pressed = main_button(ui, t, &main, focus).clicked();
                }
                copy = ui.button(words::COPY_DIAGNOSTICS).clicked();
            });
        });
        if copy {
            let text = self
                .hooks
                .as_mut()
                .and_then(|h| h.diagnostics(module))
                .unwrap_or(diagnostics);
            ui.ctx().copy_text(text);
        }
        if pressed {
            if let Some(h) = self.hooks.as_mut() {
                match (step, previous.is_some()) {
                    (Recovery::StartAgain, _) => h.start_again(module),
                    (Recovery::Defaults, _) => h.start_with_defaults(module),
                    (Recovery::GoBack, true) => h.go_back(module),
                    (Recovery::GoBack, false) | (Recovery::Last, _) => h.turn_off(module),
                }
            }
        }
        ui.add_space(12.0);
    }

    /// The card of an app stopped with its Off not saved (#1553): **Turn off** (the main
    /// button, with the stopped card's focus and Esc rule) saves it again, **Start again** turns
    /// it on.
    fn off_unsaved_card_ui(
        &mut self,
        ui: &mut egui::Ui,
        t: &Tokens,
        key: &PanelKey,
        name: &str,
        why: hideout_supervisor::words::OffUnsaved,
    ) {
        use crate::modules_list::{START_AGAIN_ON, TURN_OFF};
        let module = &key.module;
        let title = format!("{name} isn't running");
        let line = self.off_refused.get(module).cloned().unwrap_or_else(|| {
            let folder = self.shared.paths.root.display().to_string();
            hideout_supervisor::words::off_unsaved_line(why, &folder)
        });
        // Held (#1517): Start again would start nothing, so a line says why instead.
        let held = self
            .held(module)
            .then(|| words::held_start(self.search_stop));
        let focus = self.card_takes_focus(ui, key, "off-unsaved");
        let (mut off, mut on) = (false, false);
        region_card(ui, t, &title, |ui| {
            ui.label(egui::RichText::new(&title).size(16.0).color(c(t.text)));
            ui.add_space(4.0);
            // Saving (#1553) is no failure: muted, and no second choice until it ends.
            let saving = why == hideout_supervisor::words::OffUnsaved::Saving;
            let color = if saving { t.text_muted } else { t.danger };
            let note = ui.label(egui::RichText::new(&line).color(c(color)));
            let said = line.clone();
            ui.ctx().accesskit_node_builder(note.id, |n| {
                n.set_live(egui::accesskit::Live::Polite);
                n.set_label(said);
            });
            if let Some(l) = held {
                held_line_ui(ui, t, l);
            }
            ui.add_space(10.0);
            ui.add_enabled_ui(!saving, |ui| {
                ui.horizontal(|ui| {
                    off = main_button(ui, t, TURN_OFF, focus).clicked();
                    if held.is_none() {
                        on = ui.button(START_AGAIN_ON).clicked();
                    }
                });
            });
        });
        if off || on {
            self.off_refused.remove(module);
        }
        if let Some(h) = self.hooks.as_mut() {
            if off {
                h.turn_off(module);
            }
            if on {
                if let Err(line) = h.turn_on(module) {
                    self.off_refused.insert(module.clone(), line);
                }
                // The new line shows on the next frame.
                ui.ctx().request_repaint();
            }
        }
        ui.add_space(12.0);
    }

    /// The withdrawn version, its publisher's note as written, while `module.<id>.revoked` says
    /// so (the router's fact, v1.6).
    fn withdrawn_fact(&self, module: &str) -> Option<(String, String)> {
        let f = self.panels.fact(&format!("module.{module}.revoked"))?;
        let version = f.get("version")?.as_str()?.to_string();
        let reason = f
            .get("reason")
            .and_then(|r| r.as_str())
            .unwrap_or("")
            .to_string();
        Some((version, reason))
    }

    /// The status line under a withdrawn card's reason (`module.<id>.check`), a polite live
    /// region: Checking…, nothing newer, couldn't check.
    fn check_status_ui(&self, ui: &mut egui::Ui, t: &Tokens, module: &str, name: &str) -> bool {
        let check = self
            .panels
            .fact(&format!("module.{module}.check"))
            .and_then(|v| v.as_str())
            .map(String::from);
        let line = match check.as_deref() {
            Some("checking") => Some(words::checking_source(name)),
            Some("none") => Some(words::NOTHING_NEWER.to_string()),
            Some("failed") => Some(words::COULDNT_CHECK.to_string()),
            _ => None,
        };
        if let Some(line) = line {
            let r = ui.label(egui::RichText::new(&line).color(c(t.text_muted)));
            ui.ctx().accesskit_node_builder(r.id, |n| {
                n.set_live(egui::accesskit::Live::Polite);
                n.set_label(line.clone());
            });
        }
        check.as_deref() == Some("checking")
    }

    /// Whether `module.<id>.check` says a check is running.
    fn checking(&self, module: &str) -> bool {
        self.panels
            .fact(&format!("module.{module}.check"))
            .and_then(|v| v.as_str())
            == Some("checking")
    }

    /// Whether Check for updates takes the focus back this frame: the check just ended (the
    /// disabled "Checking…" button dropped the focus). Remembers whether one runs now.
    fn check_ended(&mut self, key: &PanelKey, checking: bool) -> bool {
        if checking {
            self.card_checking.insert(key.clone());
            false
        } else {
            self.card_checking.remove(key)
        }
    }

    /// Check for updates: the main button, "Checking…" and disabled while the check runs.
    /// `back`: the check just ended, so it takes the focus again unless the user put it on
    /// another element meanwhile.
    fn check_button(
        ui: &mut egui::Ui,
        t: &Tokens,
        checking: bool,
        focus: bool,
        back: bool,
    ) -> bool {
        if checking {
            ui.add_enabled(false, egui::Button::new(words::CHECKING));
            false
        } else {
            let b = main_button(ui, t, words::CHECK_FOR_UPDATES, focus);
            if back && ui.memory(|m| m.focused().is_none_or(|f| f == b.id)) {
                b.request_focus();
            }
            b.clicked()
        }
    }

    /// The withdrawn card (state `revoked`, docs/hideout-revoked-ux.md, decided 11/10): the title
    /// with the version, Hideout's own line, the publisher's note (plain text, cleaned, at most
    /// 160 characters, labelled as theirs; left out when empty), the check's status line, then
    /// **Check for updates** (focused) · Go back to <previous> (only when one is kept and isn't
    /// withdrawn) · Turn off <Module>, and Copy diagnostics. Esc does nothing. The first line
    /// is a polite live region named once, so a screen reader says it once, without the note.
    fn withdrawn_card_ui(&mut self, ui: &mut egui::Ui, t: &Tokens, key: &PanelKey, name: &str) {
        let module = &key.module;
        let (version, reason) = self.withdrawn_fact(module).unwrap_or_default();
        let title = if version.is_empty() {
            format!("{name} was withdrawn")
        } else {
            words::withdrawn_title(name, &version)
        };
        let note = words::clean_note(&reason);
        let previous = self
            .panels
            .fact(&format!("module.{module}.previous"))
            .and_then(|v| v.as_str())
            .map(String::from);
        let unlisted = self.module_str(module, "unlisted");
        let unchecked = self.module_str(module, "unchecked");
        // A Go back that goes away (#1640) hands the focus to the main button again.
        let card = match (&unlisted, &unchecked) {
            (Some(_), _) => "withdrawn-unlisted",
            (None, Some(_)) => "withdrawn-unchecked",
            (None, None) => "withdrawn",
        };
        let back_line = kept_note(unlisted.as_deref(), unchecked.as_deref(), true);
        let focus = self.card_takes_focus(ui, key, card);
        let refocus = self.check_ended(key, self.checking(module));
        // Held (#1517): Go back would do nothing, so a line says why where it would be.
        let held =
            (previous.is_some() && self.held(module)).then(|| words::held_back(self.search_stop));
        let (mut check, mut back, mut off, mut copy) = (false, false, false, false);
        let mut checking = false;
        ui.push_id(("hideout.withdrawn-card", module), |ui| {
            region_card(ui, t, &title, |ui| {
                let head = ui.label(
                    egui::RichText::new(format!("\u{26A0} {title}"))
                        .size(16.0)
                        .strong()
                        .color(c(t.danger)),
                );
                let said = words::withdrawn_announcement(name, &version);
                ui.ctx().accesskit_node_builder(head.id, |n| {
                    n.set_live(egui::accesskit::Live::Polite);
                    n.set_label(said);
                });
                ui.add_space(4.0);
                ui.label(egui::RichText::new(words::WITHDRAWN_LINE).color(c(t.text)));
                if let Some(l) = &back_line {
                    kept_note_ui(ui, t, l);
                }
                if !note.is_empty() {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(words::PUBLISHERS_NOTE).color(c(t.text_muted)));
                    // Plain text: never markup, a URL is never a link.
                    let r = ui.label(
                        egui::RichText::new(format!("\u{201C}{note}\u{201D}")).color(c(t.text)),
                    );
                    let spoken = format!("{} {note}", words::PUBLISHERS_NOTE);
                    ui.ctx()
                        .accesskit_node_builder(r.id, |n| n.set_label(spoken));
                }
                ui.add_space(4.0);
                checking = self.check_status_ui(ui, t, module, name);
                if let Some(l) = held {
                    held_line_ui(ui, t, l);
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    check = Self::check_button(ui, t, checking, focus, refocus);
                    if let Some(p) = previous.as_ref().filter(|_| held.is_none()) {
                        back = ui.button(words::go_back(p)).clicked();
                    }
                    off = ui.button(words::turn_off(name)).clicked();
                });
                ui.add_space(4.0);
                copy = ui.link(words::COPY_DIAGNOSTICS).clicked();
            });
        });
        if copy {
            // Copied, never drawn: the ids and the note as written belong here.
            let fallback = format!(
                "state: revoked\nmodule: {module}\nwithdrawn version: {version}\nprevious version: {}\npublisher's reason: \"{}\"",
                previous.as_deref().unwrap_or("none kept"),
                words::escape_note(&reason)
            );
            let text = self
                .hooks
                .as_mut()
                .and_then(|h| h.diagnostics(module))
                .unwrap_or(fallback);
            ui.ctx().copy_text(text);
        }
        if let Some(h) = self.hooks.as_mut() {
            if check {
                h.check_for_updates(module);
            }
            if back {
                h.go_back(module);
            }
            if off {
                h.turn_off(module);
            }
        }
        ui.add_space(12.0);
    }

    /// A withdrawn module turned off: "Off · 0.5.0 was withdrawn" and **Check for updates**,
    /// never Turn on (#1026).
    fn off_withdrawn_card_ui(&mut self, ui: &mut egui::Ui, t: &Tokens, key: &PanelKey, name: &str) {
        let module = &key.module;
        let (version, _) = self.withdrawn_fact(module).unwrap_or_default();
        let focus = self.card_takes_focus(ui, key, "off-withdrawn");
        let refocus = self.check_ended(key, self.checking(module));
        let title = words::off_withdrawn(&version);
        let mut check = false;
        ui.push_id(("hideout.off-withdrawn-card", module), |ui| {
            region_card(ui, t, &title, |ui| {
                ui.label(egui::RichText::new(&title).size(16.0).color(c(t.text)));
                ui.add_space(4.0);
                let checking = self.check_status_ui(ui, t, module, name);
                ui.add_space(10.0);
                check = Self::check_button(ui, t, checking, focus, refocus);
            });
        });
        if check {
            if let Some(h) = self.hooks.as_mut() {
                h.check_for_updates(module);
            }
        }
        ui.add_space(12.0);
    }

    /// `install-failed` from launching: "Couldn't start <Module>", its reason, **Try again** (the
    /// main button, with the stopped card's focus and Esc rule) · Open log.
    fn couldnt_start_ui(&mut self, ui: &mut egui::Ui, t: &Tokens, key: &PanelKey, name: &str) {
        let (title, files, buttons) = words::couldnt_start(name);
        // The supervisor's reason is one of its own plain lines (words.rs).
        let mut body = self
            .panels
            .fact(&format!("module.{}.reason", key.module))
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or(files);
        // Held (#1517): no Try again, and no sentence that asks for it.
        let held = self
            .held(&key.module)
            .then(|| words::held_start(self.search_stop));
        if held.is_some() && body == words::CANT_READ_APP_FILE {
            body = words::CANT_READ_APP_FILE_HELD.into();
        }
        let focus = held.is_none() && self.card_takes_focus(ui, key, "couldnt-start");
        let (mut again, mut log) = (false, false);
        card(ui, t, |ui| {
            ui.label(
                egui::RichText::new(format!("\u{26A0} {title}"))
                    .size(16.0)
                    .strong()
                    .color(c(t.danger)),
            );
            ui.add_space(4.0);
            ui.label(egui::RichText::new(body).color(c(t.text)));
            if let Some(l) = held {
                held_line_ui(ui, t, l);
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if held.is_none() {
                    again = main_button(ui, t, &buttons[0], focus).clicked();
                }
                log = ui.button(&buttons[1]).clicked();
            });
        });
        if again {
            if let Some(h) = self.hooks.as_mut() {
                h.start_again(&key.module);
            }
        }
        if log {
            self.open_log(&key.module);
        }
        ui.add_space(12.0);
    }

    fn dirty(&self, id: &TabId) -> bool {
        key_of(id)
            .and_then(|k| self.panels.panel(&k))
            .is_some_and(|p| p.badge == hideout_panels::Badge::Dirty)
    }

    /// Buttons with `opens` (v1.4): see [`Hub::opens_tab`]. `action` buttons are already queued as
    /// `action.invoke`.
    fn go(&mut self, ctx: &egui::Context, go: Vec<hideout_panels::Go>) {
        for g in go {
            match g {
                hideout_panels::Go::Open { module, target } => {
                    if let Some(id) = self.opens_tab(ctx, &module, &target) {
                        self.open(id);
                    }
                }
                // (v1.49) A picture with `opens: "child:<id>"`: the page of that row of the
                // app's own list, as the row itself opens it.
                hideout_panels::Go::Child {
                    module,
                    panel,
                    child,
                } => {
                    let from = PanelKey::new(&module, panel);
                    if let Some((entry, title)) = self.panels.tile_child(&from, &child) {
                        self.open_row(&entry, &child, &title);
                    }
                }
                // `action` and `launch` were queued by the panel's own draw.
                hideout_panels::Go::Action { .. } | hideout_panels::Go::Launch { .. } => {}
            }
        }
    }

    /// The tab a button's `opens` names: the module's own page, scrolled to the node or to its
    /// Settings section, or the page `panel:<id>` names, at its `#<node>` when it has one
    /// (v1.32); `apps` (v1.31) is the Apps page, which
    /// is asked to give the Open button of the module's own row the keyboard focus.
    fn opens_tab(&mut self, ctx: &egui::Context, module: &str, target: &str) -> Option<TabId> {
        if target == "apps" {
            let row = crate::modules_list::focus_open_id();
            ctx.data_mut(|d| d.insert_temp(row, module.to_string()));
            return Some(TabId::page(states::MODULES_PAGE));
        }
        let page = self.panels.navigate(module, target)?;
        Some(TabId::panel(&page.module, &page.panel))
    }

    fn open(&mut self, id: TabId) {
        if let Some(k) = key_of(&id) {
            self.panels.reopen_panel(&k);
        }
        self.tabs.open(id);
    }

    fn closed(&mut self, ids: &[TabId]) {
        for id in ids {
            if let Some(k) = key_of(id) {
                self.panels.close_panel(&k);
            }
            let popped = self
                .tabs
                .position(id)
                .is_some_and(|i| self.tabs.tabs()[i].popped);
            if popped {
                if let Some(k) = self.popout_index(id) {
                    let p = self.popouts.remove(k);
                    self.save_place(&p);
                }
                if self.popout_asking.as_ref() == Some(id) {
                    self.popout_asking = None;
                }
                self.set_popped_out(id, false);
                if let Some(h) = self.hooks.as_mut() {
                    h.dock_back(id);
                }
            }
        }
        set_popouts_open(!self.popouts.is_empty());
        self.tabs.close_now(ids);
    }

    fn apply(&mut self, a: Action) {
        match a {
            Action::Activate(i) => {
                // Opening the page that is already open (a click, Enter or AccessKit's click on
                // its own tab) is opening it too: a card on it focuses its main button again
                // (docs/hideout-supervisor-ux.md, "Keyboard and screen reader"; #1104).
                if self.tabs.active() == Some(i) {
                    self.card_target = None;
                }
                self.tabs.activate(i)
            }
            Action::Close(i) => {
                let Some(id) = self.tabs.tabs().get(i).map(|t| t.id.clone()) else {
                    return;
                };
                if self.dirty(&id) {
                    self.asking = Some(vec![id]);
                } else {
                    self.closed(&[id]);
                }
            }
            Action::CloseOthers(i) | Action::CloseRight(i) => {
                let right = matches!(a, Action::CloseRight(_));
                let ids: Vec<TabId> = self
                    .tabs
                    .tabs()
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| if right { *j > i } else { *j != i })
                    .map(|(_, t)| t.id.clone())
                    .collect();
                self.tabs.activate(i);
                if ids.iter().any(|id| self.dirty(id)) {
                    self.asking = Some(ids);
                } else {
                    self.closed(&ids);
                }
            }
            Action::Move { from, to } => self.tabs.move_tab(from, to),
            Action::PopOut(i) => self.pop_out(i),
            Action::DockBack(i) => self.dock(i, false),
            Action::Reopen => {
                let ids: Vec<String> = self.pages.iter().map(|p| p.id().to_string()).collect();
                let panels = &self.panels;
                let reopened = self.tabs.reopen_closed(|id| match id {
                    TabId::Page { page } => ids.contains(page),
                    // A closed child page is asked for again when its parent page is here.
                    TabId::Panel { .. } => key_of(id).is_some_and(|k| {
                        panels.panel(&k).is_some() || column::parent_in(panels, &k).is_some()
                    }),
                });
                if let Some(k) = reopened.as_ref().and_then(key_of) {
                    self.panels.reopen_panel(&k);
                }
            }
        }
    }

    fn shortcut(&mut self, s: Shortcut) {
        match s {
            Shortcut::Next => self.tabs.cycle(1),
            Shortcut::Prev => self.tabs.cycle(-1),
            Shortcut::Number(n) => self.tabs.select_number(n),
            Shortcut::Close => {
                if let Some(i) = self.tabs.active() {
                    self.apply(Action::Close(i));
                }
            }
            Shortcut::Reopen => self.apply(Action::Reopen),
            Shortcut::PopOut => {
                if let Some(i) = self.tabs.active() {
                    if self.tabs.tabs()[i].popped {
                        self.dock(i, false);
                    } else {
                        self.pop_out(i);
                    }
                }
            }
            Shortcut::MoveLeft | Shortcut::MoveRight => {
                if let Some(i) = self.tabs.active() {
                    let to = if s == Shortcut::MoveLeft {
                        i.checked_sub(1)
                    } else {
                        Some(i + 1).filter(|&j| j < self.tabs.len())
                    };
                    if let Some(to) = to {
                        self.tabs.move_tab(i, to);
                    }
                }
            }
        }
    }

    fn status_items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        if self.shared.paused.load(Ordering::Acquire) {
            items.push(Item::new("hub.paused", "Paused"));
        }
        // Gaming mode, in the tray item's own words (they name the game that holds it, or say it can't check).
        if let Some(text) = crate::marks::gaming_strip_text() {
            items.push(Item::new("hub.gaming", text));
        }
        if let Some(n) = &self.removed_notice {
            items.push(Item::new("hub.removed", n.text.clone()));
        }
        items
    }

    /// The removal notice's time (#1012.4): it starts on the first frame the main window is on
    /// screen, with its one polite announcement there, and asks for one repaint at its end (no
    /// timer loop); then it goes.
    fn notice_tick(&mut self, ctx: &egui::Context) {
        let Some(n) = self.removed_notice.as_mut() else {
            return;
        };
        let now = std::time::Instant::now();
        let minimised = ctx.input(|i| i.viewport().minimized == Some(true));
        let shown = !minimised && !self.shared.hidden.load(Ordering::Acquire);
        match n.until {
            None if shown => {
                n.until = Some(now + NOTICE_FOR);
                ctx.request_repaint_after(NOTICE_FOR);
                // Said when the line is first seen, so a hub opened from the tray later still
                // says it (an announcement only lasts ANNOUNCE_FOR).
                let text = n.text.clone();
                self.say(text, Said::Main);
            }
            None => {}
            Some(u) if now >= u => self.removed_notice = None,
            Some(u) => ctx.request_repaint_after(u - now),
        }
    }

    /// A module was removed (§5.9 "A removed module's tabs close", the pop-outs plan's Removed
    /// row, #1012.4): its pop-outs close with its tabs, its saved window places go, and when a
    /// window closed the status strip says so, with one polite announcement in the main window.
    /// Nothing asks: the module and its unsaved work are gone already.
    fn module_removed(&mut self, module: &str, name: &str) {
        let ids: Vec<TabId> = self
            .tabs
            .tabs()
            .iter()
            .filter(|t| t.id.module() == Some(module))
            .map(|t| t.id.clone())
            .collect();
        let mut windows = 0;
        for id in &ids {
            if let Some(k) = self.popout_index(id) {
                self.popouts.remove(k);
                windows += 1;
            }
            if self.popout_asking.as_ref() == Some(id) {
                self.popout_asking = None;
            }
            self.page_focus.remove(id);
        }
        if let Some(a) = self.asking.as_mut() {
            a.retain(|id| id.module() != Some(module));
            if a.is_empty() {
                self.asking = None;
            }
        }
        self.forget_column(module);
        let prefix = format!("{module}/");
        let before = self.windows.len();
        self.windows.retain(|k, _| !k.starts_with(&prefix));
        if self.windows.len() != before {
            self.save_windows();
        }
        set_popouts_open(!self.popouts.is_empty());
        let tabs = self.tabs.drop_module(module);
        log::info!("{name} ({module}) was removed: {tabs} tab(s) and {windows} window(s) closed");
        if windows > 0 {
            // Shown and said from the first frame the main window is on screen (notice_tick).
            self.removed_notice = Some(Notice {
                text: removed_words(name, windows),
                until: None,
            });
        }
    }

    /// The apps that need the person: stopped, or asking for attention. Home's first section
    /// and the count on Home's rail icon.
    fn home_needs(&self) -> Vec<(TabId, Look)> {
        self.panels
            .in_slot(Slot::Page)
            .filter(|p| !self.search_off.contains_key(&p.key.module))
            // The hub's own page for an app that hasn't drawn (v1.30) needs nothing more than the
            // app did before it had one: never counted here.
            .filter(|p| !p.cold)
            .filter_map(|p| {
                let look = self.panel_look(p, false);
                let needs =
                    matches!(look.state, TabState::Stopped(_)) || look.mark == Mark::Attention;
                needs.then(|| (TabId::panel(&p.key.module, &p.key.panel), look))
            })
            .collect()
    }

    fn home_look(&self, popped: bool) -> Look {
        let n = self.home_needs().len() as u32;
        Look {
            title: HOME_TITLE.into(),
            icon: HOME_GLYPH,
            state: TabState::Live,
            mark: if n > 0 { Mark::Count(n) } else { Mark::None },
            popped,
        }
    }

    fn home_on_screen(&self, ctx: &egui::Context) -> bool {
        let minimised = ctx.input(|i| i.viewport().minimized == Some(true));
        let shown = !minimised && !self.shared.hidden.load(Ordering::Acquire);
        let home = TabId::page(HOME);
        self.tabs.on_screen(shown).into_iter().any(|id| *id == home)
    }

    /// Home: what needs the person first, then what is happening now (the tiles, as in the tray
    /// flyout). Hub-drawn from the same looks as the rail and the tabs.
    fn home_ui(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        use crate::kit;
        let needs = self.home_needs();
        let mut open: Option<TabId> = None;
        let mut resume = false;
        let has_settings = self
            .pages
            .iter()
            .any(|p| p.id() == crate::settings_view::ID);
        let mut report = hideout_panels::tray::TrayReport::default();
        let heading = |ui: &mut egui::Ui, text: &str| {
            ui.add(egui::Label::new(
                egui::RichText::new(text)
                    .size(16.0)
                    .strong()
                    .color(c(t.text)),
            ));
            ui.add_space(kit::GAP);
        };
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // The header names the page.
                ui.add_space(kit::GAP);
                heading(ui, HOME_NEEDS);
                if needs.is_empty() {
                    ui.label(egui::RichText::new(HOME_NEEDS_NONE).color(c(t.text_muted)));
                }
                for (id, look) in &needs {
                    card(ui, t, |ui| {
                        ui.horizontal(|ui| {
                            let stopped = matches!(look.state, TabState::Stopped(_));
                            let (mark, col) = if stopped {
                                ("\u{26A0}", t.danger)
                            } else {
                                (look.icon, t.accent)
                            };
                            ui.label(egui::RichText::new(mark).size(18.0).color(c(col)));
                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new(&look.title).strong().color(c(t.text)),
                                );
                                ui.label(
                                    egui::RichText::new(look.tooltip())
                                        .size(kit::SMALL)
                                        .color(c(t.text_muted)),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let b = ui.button("Open");
                                    let name = format!("Open {}", look.title);
                                    ui.ctx().accesskit_node_builder(b.id, |n| n.set_label(name));
                                    if b.clicked() {
                                        open = Some(id.clone());
                                    }
                                },
                            );
                        });
                    });
                    ui.add_space(kit::GAP);
                }
                ui.add_space(kit::SECTION);
                heading(ui, HOME_NOW);
                // The flyout draws the same tiles (same widgets). Where it cannot have its own
                // window it is drawn in this one, so the tiles are there while it is open.
                if self.flyout.is_none() || !ui.ctx().embed_viewports() {
                    report = hideout_panels::tiles_grid_ui(
                        &mut self.panels,
                        ui,
                        &mut self.tray_layout,
                        std::time::Instant::now(),
                    );
                }
                // Connected: what is connected to Hideout, each with the switch it already
                // has. The rows come from the facts and from the pages that own them.
                ui.add_space(kit::SECTION);
                heading(ui, crate::connected::HEADING);
                let mut rows = 0;
                if let Some(line) = crate::marks::paused_line() {
                    let row = crate::connected::Row {
                        title: crate::connected::WALLPAPERS,
                        state: None,
                        line: &line,
                        button: crate::connected::RESUME,
                        button_name: crate::connected::RESUME_NAME,
                        main: false,
                    };
                    resume = crate::connected::row_ui(ui, t, &row).is_some();
                    rows += 1;
                }
                for p in self.pages.iter_mut() {
                    rows += p.connected(ui, t);
                }
                let seen = crate::marks::seen_apps();
                if !seen.is_empty() {
                    let line = crate::connected::names_line(&seen);
                    let row = crate::connected::Row {
                        title: crate::connected::SEEN,
                        state: None,
                        line: &line,
                        button: crate::connected::MANAGE,
                        button_name: crate::connected::SEEN_NAME,
                        main: false,
                    };
                    // Forget seen apps is on Settings, under Privacy.
                    if has_settings {
                        if crate::connected::row_ui(ui, t, &row).is_some() {
                            open = Some(TabId::page(crate::settings_view::ID));
                        }
                        rows += 1;
                    }
                }
                if rows == 0 {
                    ui.label(egui::RichText::new(crate::connected::NONE).color(c(t.text_muted)));
                }
            });
        if resume {
            // The tray's Resume: the same leases end.
            crate::marks::resume();
        }
        if let Some(d) = report.repaint_in {
            ui.ctx().request_repaint_after(d);
        }
        for a in report.actions {
            match a {
                TrayAction::Open { module, target } => {
                    open = self.opens_tab(ui.ctx(), &module, &target).or(open);
                }
                TrayAction::UpdateHub => {
                    let _ = open_update_page();
                }
                TrayAction::LayoutChanged => self.save_tray_layout(),
                TrayAction::OpenHub => {}
            }
        }
        if let Some(id) = open {
            self.open(id);
        }
    }

    /// Whether the app's hub-made pages (the cold page, v1.30) are on the ribbon: not while the
    /// user turned it off (#1743), as a disabled extension leaves the activity bar; its row in
    /// Apps is the way back. Every other state keeps its greyed item with the line that says
    /// what to do (waiting for the user's OK included). A press on one starts the app by its
    /// `open` activation, through the usual checks.
    fn cold_on_ribbon(&self, module: &str) -> bool {
        !matches!(self.panels.module_state(module), Some("off" | "stopped"))
    }

    /// The launcher's entries, top to bottom: the hub's pages and every app's pages, one ribbon
    /// (slice 8b); then the pages kept at the bottom (Settings).
    fn rail_entries(&self) -> (Vec<RailEntry>, Vec<RailEntry>) {
        let page = |p: &dyn Page| RailEntry {
            target: TabId::page(p.id()),
            title: p.title().to_string(),
            icon: hideout_panels::tray::icon_glyph(p.icon()),
            look: None,
            from_dev: false,
        };
        let home = self.home_look(false);
        let mut top = vec![RailEntry {
            target: TabId::page(HOME),
            title: home.title.clone(),
            icon: home.icon,
            look: Some(home),
            from_dev: false,
        }];
        top.extend(
            self.pages
                .iter()
                .filter(|p| !p.at_bottom())
                .map(|p| page(p.as_ref())),
        );
        // The apps' pages, all pages of one app together, in the shell's order (slice 8b).
        let app = |module: &String| {
            let from_dev = self.host_view.apps.from_dev(module);
            self.panels
                .in_slot(Slot::Page)
                .filter(|p| &p.key.module == module)
                // A page the hub made from the app's file is not on the ribbon while the app is
                // off (#1743).
                .filter(|p| !p.cold || self.cold_on_ribbon(module))
                .map(|p| {
                    let look = self.panel_look(p, false);
                    RailEntry {
                        target: TabId::panel(&p.key.module, &p.key.panel),
                        title: p.title.clone(),
                        icon: look.icon,
                        look: Some(look),
                        from_dev,
                    }
                })
                .collect::<Vec<_>>()
        };
        top.extend(self.page_modules().iter().flat_map(app));
        let bottom = self.pages.iter().filter(|p| p.at_bottom());
        let bottom = bottom.map(|p| page(p.as_ref()));
        (top, bottom.collect())
    }

    /// The launcher: a thin rail of icons on the left, one per page. An entry's name and its
    /// state are its tooltip and its accessible name, as on its tab.
    fn rail(&mut self, ctx: &egui::Context, t: &Tokens) {
        let (top, bottom) = self.rail_entries();
        egui::SidePanel::left("hideout.sidebar")
            .resizable(false)
            .exact_width(crate::kit::RAIL)
            .frame(
                egui::Frame::new()
                    .fill(c(t.chrome))
                    .inner_margin(egui::Margin::symmetric(8, 8)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                // An icon has no fill until hovered; the selected one is raised, not orange.
                let v = ui.visuals_mut();
                v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                v.widgets.inactive.bg_stroke = egui::Stroke::NONE;
                // The rail's icons keep their quiet 1 px outline under the pointer.
                let quiet = v.widgets.noninteractive.bg_stroke;
                v.widgets.hovered.bg_stroke =
                    egui::Stroke::new(quiet.width, quiet.color.lerp_to_gamma(v.text_color(), 0.25));
                v.widgets.active.bg_stroke = quiet;
                v.selection.bg_fill = c(crate::kit::raised(t));
                // The bottom pages keep their place at the foot of the rail, in reading order.
                let foot = (bottom.len() + 1) as f32 * (crate::kit::RAIL_ITEM + 4.0);
                // Every app's pages: they scroll when there are more than fit, so Search and
                // the foot stay on screen (slice 8b, one ribbon for everything).
                egui::ScrollArea::vertical()
                    .id_salt("hideout.sidebar.pages")
                    .max_height((ui.available_height() - foot).max(0.0))
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        for e in top {
                            self.rail_item(ui, t, e);
                        }
                    });
                ui.add_space((ui.available_height() - foot).max(0.0));
                // Search: the command palette (Ctrl+K), by pointer.
                let size = [crate::kit::RAIL_ITEM, crate::kit::RAIL_ITEM];
                let glyph = egui::RichText::new(SEARCH_GLYPH)
                    .size(18.0)
                    .color(c(t.text));
                let search = ui
                    .add_sized(size, egui::Button::new(glyph))
                    .on_hover_text(SEARCH_NAME);
                hideout_panels::render::row_ring(ui, &search, false);
                ui.ctx()
                    .accesskit_node_builder(search.id, |n| n.set_label(SEARCH_NAME));
                if search.clicked() && !self.palette.open {
                    self.palette.toggle();
                }
                for e in bottom {
                    self.rail_item(ui, t, e);
                }
            });
    }

    fn rail_item(&mut self, ui: &mut egui::Ui, t: &Tokens, e: RailEntry) {
        // The entry stays selected while a tab of its list is on screen.
        let entry = key_of(&e.target);
        let selected = self.tabs.active_id() == Some(&e.target)
            || (entry.is_some() && self.tabs.active_id().and_then(|a| self.entry_of(a)) == entry);
        let summary = entry
            .as_ref()
            .and_then(|k| self.panels.children(k))
            .map(column::Summary::of)
            .unwrap_or_default();
        // Off for this round of a search (#1033): muted, and its name says so.
        let off = match &e.target {
            TabId::Panel { module, .. } => self.search_off.get(module).cloned(),
            TabId::Page { .. } => None,
        };
        let col = if off.is_some() && !selected {
            t.text_muted
        } else {
            t.text
        };
        let glyph = egui::RichText::new(e.icon).size(18.0).color(c(col));
        let size = [crate::kit::RAIL_ITEM, crate::kit::RAIL_ITEM];
        // Its id is its page's, not its place in the list: when an earlier item leaves (a page
        // the app no longer lists), the keyboard focus stays on it.
        let resp = ui
            .scope_builder(
                egui::UiBuilder::new().id(("hideout.rail", &e.target)),
                |ui| ui.add_sized(size, egui::Button::selectable(selected, glyph)),
            )
            .inner;
        hideout_panels::render::row_ring(ui, &resp, selected);
        let (said, tip) = match (&off, &e.look) {
            (Some(name), _) => {
                let said = hideout_supervisor::bisect::words::off_for_round(name);
                (said.clone(), said)
            }
            (None, Some(look)) => {
                let words = summary.words();
                // "hello, from a dev folder, running".
                let mut look = look.clone();
                if e.from_dev {
                    look.title = crate::host_strip::dev_name(&look.title);
                }
                (look.accessible_name() + &words, look.tooltip() + &words)
            }
            (None, None) => (e.title.clone(), e.title.clone()),
        };
        let resp = resp.on_hover_text(tip);
        ui.ctx().accesskit_node_builder(resp.id, |n| {
            n.set_role(egui::accesskit::Role::Tab);
            n.set_selected(selected);
            n.set_label(said);
        });
        let r = resp.rect;
        if selected {
            // The orange bar on the rail's edge: which page the working area shows.
            let bar = egui::Rect::from_min_max(
                egui::pos2(r.left() - 8.0, r.top() + 8.0),
                egui::pos2(r.left() - 5.0, r.bottom() - 8.0),
            );
            // Drawn past a scrolling list's clip, which ends at the items' own edge.
            let clip = ui.clip_rect().expand2(egui::vec2(8.0, 0.0));
            ui.painter()
                .with_clip_rect(clip)
                .rect_filled(bar, 1.5, c(t.accent));
        }
        if off.is_none() {
            if let Some(look) = &e.look {
                rail_mark(ui, t, r, &summary.mark(look.clone()));
            }
        }
        if e.from_dev {
            // From a dev folder: a muted pencil on a small disc in the item's bottom left
            // corner, inside the item.
            let at = egui::pos2(r.left() + 9.0, r.bottom() - 9.0);
            ui.painter().circle_filled(at, 8.0, c(t.chrome));
            ui.painter().text(
                at,
                egui::Align2::CENTER_CENTER,
                "\u{270E}",
                egui::FontId::proportional(12.5),
                c(t.text_muted),
            );
        }
        let out = self
            .tabs
            .position(&e.target)
            .is_some_and(|i| self.tabs.tabs()[i].popped);
        if out {
            // In its own window: a muted arrow on the icon's bottom right corner.
            ui.painter().text(
                egui::pos2(r.right() - 7.0, r.bottom() - 7.0),
                egui::Align2::CENTER_CENTER,
                "\u{2197}",
                egui::FontId::proportional(11.0),
                c(t.text_muted),
            );
        }
        if resp.clicked() {
            self.press_rail(e.target);
        }
    }

    /// The working area's header: the open page's icon, name and state line, then the hub's own
    /// notes (Paused, a removal) and Pop out. Hub-drawn, so a module cannot dress it.
    fn header(&mut self, ctx: &egui::Context, t: &Tokens) {
        for i in 0..self.tabs.len() {
            let title = self.look(i).title;
            self.tabs.set_title(i, &title);
        }
        let active = self.tabs.active();
        let look = active.map(|i| self.look(i));
        let items = self.status_items();
        let mut pop = false;
        let mut picked: Option<Action> = None;
        let is_home = active.is_some_and(|i| self.tabs.tabs()[i].id == TabId::page(HOME));
        let others = self.tabs.len() > 1;
        let reopen = self.tabs.can_reopen();
        egui::TopBottomPanel::top("hideout.header")
            .exact_height(crate::kit::HEADER)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(c(t.bg))
                    .inner_margin(egui::Margin::symmetric(24, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    self.show_list_button(ui);
                    // The right end first, so a long title is cut short of it.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // More: what the tab's own menu held (the rail has no menu).
                        if let Some(i) = active {
                            let more = ui.menu_button("\u{22EF}", |ui| {
                                if !is_home && ui.button(HEADER_CLOSE).clicked() {
                                    picked = Some(Action::Close(i));
                                }
                                let b = egui::Button::new(HEADER_CLOSE_OTHERS);
                                if ui.add_enabled(others, b).clicked() {
                                    picked = Some(Action::CloseOthers(i));
                                }
                                let b =
                                    egui::Button::new(HEADER_REOPEN).shortcut_text("Ctrl+Shift+T");
                                if ui.add_enabled(reopen, b).clicked() {
                                    picked = Some(Action::Reopen);
                                }
                            });
                            let r = more.response.on_hover_text(HEADER_MORE);
                            ui.ctx()
                                .accesskit_node_builder(r.id, |n| n.set_label(HEADER_MORE));
                        }
                        if look.as_ref().is_some_and(|l| !l.popped) {
                            pop = ui
                                .button("\u{2197}  Pop out")
                                .on_hover_text(strip::POPOUT_TIP)
                                .clicked();
                        }
                        for item in status::visible(&items, &[]).iter().rev() {
                            let col = if item.problem { t.danger } else { t.text_muted };
                            ui.label(egui::RichText::new(&item.text).color(c(col)));
                        }
                        if let Some(look) = &look {
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    header_title(ui, t, look);
                                },
                            );
                        }
                    });
                });
            });
        if let (true, Some(i)) = (pop, active) {
            self.apply(Action::PopOut(i));
        }
        if let Some(a) = picked {
            self.apply(a);
        }
    }

    /// The page area: the active tab's page, its placeholder when popped out, the stopped card,
    /// or "Nothing open".
    fn page_area(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let Some(i) = self.tabs.active() else {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() / 3.0);
                ui.label(
                    egui::RichText::new("Nothing open")
                        .size(20.0)
                        .color(c(t.text)),
                );
                ui.add_space(6.0);
                ui.label(egui::RichText::new("Pick a page in the sidebar.").color(c(t.text_muted)));
                ui.add_space(12.0);
                ui.label(
                    egui::RichText::new("Ctrl+K  Commands     Ctrl+Shift+T  Reopen closed tab")
                        .color(c(t.text_muted)),
                );
            });
            return;
        };
        let look = self.look(i);
        let id = self.tabs.tabs()[i].id.clone();
        if self.card_target.as_ref() != Some(&id) {
            self.card_target = Some(id.clone());
            self.card_focus.clear();
        }
        // The page area is the tab panel, named by its tab.
        let name = look.accessible_name();
        ui.ctx().accesskit_node_builder(ui.unique_id(), |n| {
            n.set_role(egui::accesskit::Role::TabPanel);
            n.set_label(name);
        });
        if look.popped {
            // The placeholder: the page is in its own window (Show it brings it forward).
            let (mut show, mut dock) = (false, false);
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() / 3.0);
                ui.label(
                    egui::RichText::new("Nothing open")
                        .size(20.0)
                        .color(c(t.text)),
                );
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(format!("{} is in its own window.", look.title))
                        .color(c(t.text_muted)),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    // Centred: the two buttons' width, give or take.
                    ui.add_space((ui.available_width() - 180.0).max(0.0) / 2.0);
                    show = main_button(ui, t, "Show it", false).clicked();
                    ui.label(egui::RichText::new("\u{b7}").color(c(t.text_muted)));
                    dock = ui.button("Dock back").clicked();
                });
            });
            if show {
                self.focus_popout(&id);
            }
            if dock {
                self.apply(Action::DockBack(i));
            }
            return;
        }
        self.page_size = ui.available_size();
        self.page_body(ui, t, &id, &look, false);
    }

    /// A page's contents, in the page area or its pop-out (`popout`): the hub page, or the
    /// module's panel with the supervisor's surfaces (crash bar, stopped card, Couldn't start)
    /// and the state line. Under one id per page, so scroll, open sections and typed text are the
    /// same widgets in either place (§5.6).
    /// The ids are global (not under the window's own), so an element of the page is the same
    /// widget in either window and the focus can follow it (#1012).
    fn page_body(&mut self, ui: &mut egui::Ui, t: &Tokens, id: &TabId, look: &Look, popout: bool) {
        let ctx = ui.ctx().clone();
        if self.focus_page.as_ref().is_some_and(|(p, _)| p == id) {
            if let Some((_, f)) = self.focus_page.take() {
                ctx.memory_mut(|m| m.request_focus(f));
            }
        }
        let area = ui
            .scope_builder(egui::UiBuilder::new().id(("hideout.page", id)), |ui| {
                self.page_body_inner(ui, t, id, look, popout)
            })
            .response
            .rect;
        if let Some(f) = ctx.memory(|m| m.focused()) {
            if ctx
                .read_response(f)
                .is_some_and(|r| area.intersects(r.rect))
            {
                self.page_focus.insert(id.clone(), f);
            }
        }
    }

    fn page_body_inner(
        &mut self,
        ui: &mut egui::Ui,
        t: &Tokens,
        id: &TabId,
        look: &Look,
        popout: bool,
    ) {
        match self.target(id) {
            Some(Target::Home) => self.home_ui(ui, t),
            Some(Target::Page(p)) => {
                self.pages[p].ui(ui, t);
                let place = if popout {
                    Said::Popout(id.clone())
                } else {
                    Said::Main
                };
                for text in self.pages[p].take_said() {
                    self.say(text, place.clone());
                }
            }
            Some(Target::Panel(key)) if self.search_off.contains_key(&key.module) => {
                // Off for this round of a search (#1033): no Turn on, nothing of the module.
                ui.label(
                    egui::RichText::new(hideout_supervisor::bisect::words::OFF_FOR_ROUND)
                        .size(17.0)
                        .color(c(t.text_muted)),
                );
            }
            Some(Target::Panel(key)) => {
                // Hideout's own strip first (slice 8 F15): the app's stage and the programs it
                // keeps running, above everything the app or the supervisor draws.
                self.host_strip_ui(ui, t, &key);
                let name = self
                    .panels
                    .panel(&key)
                    .map(|p| p.module_name.clone())
                    .unwrap_or_else(|| self.panels.module_name(&key.module));
                let fact_state = self.panels.module_state(&key.module).map(String::from);
                let stopped = matches!(
                    fact_state.as_deref(),
                    Some("crash-stopped" | "crash-looped")
                );
                // The supervisor's own surfaces (docs/hideout-supervisor-ux.md) replace the
                // generic ones, and the greyed page below drops its state line.
                let unsaved = self.off_unsaved(&key.module);
                if unsaved.is_none() {
                    self.off_refused.remove(&key.module);
                }
                let own = match fact_state.as_deref() {
                    _ if unsaved.is_some() => {
                        if let Some(why) = unsaved {
                            self.off_unsaved_card_ui(ui, t, &key, &name, why);
                        }
                        true
                    }
                    Some("restarting") => {
                        self.crash_bar_ui(ui, t, &key, &name, popout);
                        true
                    }
                    _ if stopped => {
                        self.stopped_card_ui(ui, t, &key, &name);
                        true
                    }
                    Some("install-failed") if self.launch_failed(&key.module) => {
                        self.couldnt_start_ui(ui, t, &key, &name);
                        true
                    }
                    Some("revoked") => {
                        self.withdrawn_card_ui(ui, t, &key, &name);
                        true
                    }
                    Some("off") if self.withdrawn_fact(&key.module).is_some() => {
                        self.off_withdrawn_card_ui(ui, t, &key, &name);
                        true
                    }
                    // #983: the states #1086 publishes (states.rs).
                    Some(s) => self.state_surface_ui(ui, t, &key, &name, s),
                    _ => false,
                };
                // A card that comes back focuses its main button again.
                if !own
                    || fact_state
                        .as_deref()
                        .is_some_and(|s| s == "restarting" || states::header_line(s))
                {
                    self.card_focus.remove(&key);
                }
                let held = self
                    .held(&key.module)
                    .then(|| words::held_start(self.search_stop));
                // An idle app safe mode holds (#1517): opening its page starts nothing, and the
                // line at the top says why. A stopped look's card below carries it instead. With
                // no panel and no card, the line is all the page has, whatever the state but off.
                let greyed = self.panels.panel(&key).map(|p| greyed_starting(&p.state));
                let idle = fact_state.is_none()
                    || (greyed.is_none() && !own && fact_state.as_deref() != Some("off"));
                if let Some(l) = held.filter(|_| idle) {
                    if !matches!(look.state, TabState::Stopped(_)) {
                        held_line_ui(ui, t, l);
                        ui.add_space(12.0);
                    }
                }
                // The stopped card below names the state: the greyed page drops its line.
                let carded = !own
                    && matches!(look.state, TabState::Stopped(_))
                    && matches!(
                        self.panels.panel(&key).map(|p| &p.state),
                        Some(PanelState::Greyed(_))
                    );
                match &look.state {
                    _ if own => {}
                    TabState::Stopped(words) => {
                        let panel = self.panels.panel(&key);
                        let details = panel.and_then(|p| p.state.details()).unwrap_or_default();
                        let module_name = panel
                            .map(|p| p.module_name.clone())
                            .unwrap_or_else(|| look.title.clone());
                        let quarantined = panel.map(|p| &p.state) == Some(&PanelState::Quarantined);
                        let mut again = false;
                        card(ui, t, |ui| {
                            ui.label(
                                egui::RichText::new(format!("{module_name} isn't running"))
                                    .size(16.0)
                                    .color(c(t.text)),
                            );
                            // "Not running" is what the line above just said.
                            let kept = "The last page it drew stays below.";
                            let more = if words == hideout_panels::state_words("exited") {
                                kept.to_string()
                            } else {
                                format!("{words}. {kept}")
                            };
                            ui.label(egui::RichText::new(more).color(c(t.text_muted)));
                            if let Some(l) = held {
                                held_line_ui(ui, t, l);
                            }
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                // Held: nothing would start, and the panels stay as they are.
                                if held.is_none() {
                                    again = ui.button("Start again").clicked();
                                }
                                if ui.button("Copy diagnostics").clicked() {
                                    ui.ctx().copy_text(details.clone());
                                }
                            });
                        });
                        if again {
                            if quarantined {
                                self.panels.release(&key.module);
                            }
                            if let Some(h) = self.hooks.as_mut() {
                                h.start_again(&key.module);
                            }
                        }
                        ui.add_space(12.0);
                    }
                    TabState::Busy(words) => {
                        ui.label(
                            egui::RichText::new(format!(
                                "{words}\u{2026} Your place on this page is kept."
                            ))
                            .color(c(t.text_muted)),
                        );
                        ui.add_space(8.0);
                    }
                    TabState::Retrying(words) => {
                        ui.label(
                            egui::RichText::new(format!(
                                "{words}. Your place on this page is kept."
                            ))
                            .color(c(t.text_muted)),
                        );
                        ui.add_space(8.0);
                    }
                    // Waiting draws its own line (shell_states.rs).
                    TabState::Off | TabState::Live | TabState::Waiting(_) | TabState::Note(_) => {}
                }
                if let Some(starting) = greyed {
                    // Held while starting: the panel's own "Starting." line would be wrong.
                    let quiet = own || carded || (starting && held.is_some());
                    // The module's tree, then the hub's Keys and Settings (4.7), scrolling as one.
                    // On the page a meter's track (`extreme_bg_color`) is the theme's.
                    let report = ui
                        .scope(|ui| {
                            ui.visuals_mut().extreme_bg_color = c(theme::meter_track(t, t.bg));
                            hideout_panels::page_ui(&mut self.panels, ui, &key, quiet)
                        })
                        .inner;
                    self.go(ui.ctx(), report.go);
                }
            }
            None => {}
        }
    }

    /// The bar of finding the module that breaks Hideout (#1033) across the top of the window,
    /// while a search runs. A new view is said once in the polite live region, and a card's
    /// primary button takes the focus then (never while a dialog or the palette is up).
    fn search_bar(&mut self, ctx: &egui::Context, t: &Tokens) {
        use hideout_supervisor::bisect::Act;
        let view = self.search.as_ref().and_then(|f| f.view());
        self.search_off = view
            .as_ref()
            .map(|v| v.off_now.iter().cloned().collect())
            .unwrap_or_default();
        self.search_stop = view
            .as_ref()
            .is_some_and(|v| v.buttons.iter().any(|(a, _)| *a == Act::Stop));
        let Some(v) = view else {
            self.search_seq = 0;
            self.search_focused = false;
            return;
        };
        let fresh = v.seq != self.search_seq;
        if fresh {
            self.search_seq = v.seq;
            self.say(v.said.clone(), Said::Main);
        }
        let free = self.asking.is_none() && !self.palette.open && !self.quitting;
        // Esc does nothing on a card (Stop is a deliberate click): egui's Esc drops the focus,
        // so it goes back to the primary button.
        let esc = free
            && self.search_focused
            && v.takes_focus
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let focus = (fresh || esc) && v.takes_focus && free;
        let mut act = None;
        let mut primary = None;
        egui::TopBottomPanel::top("hideout.search")
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(c(t.bg)).inner_margin(egui::Margin {
                left: 16,
                right: 16,
                top: 12,
                bottom: 4,
            }))
            .show(ctx, |ui| {
                ui.push_id("hideout.search.main", |ui| {
                    (act, primary) = crate::bisect_bar::bar_ui(ui, t, &v, focus);
                });
            });
        self.search_focused = primary.is_some_and(|p| ctx.memory(|m| m.has_focus(p)));
        if let (Some(a), Some(f)) = (act, self.search.clone()) {
            if a == Act::CopyDiagnostics {
                ctx.copy_text(f.diagnostics());
            }
            f.act(a);
            ctx.request_repaint();
        }
        // The minute line, only while the window shows (no frames while hidden, #935).
        let minimised = ctx.input(|i| i.viewport().minimized == Some(true));
        if let Some(left) = v.ends_in {
            if !minimised && !self.shared.hidden.load(Ordering::Acquire) {
                ctx.request_repaint_after(crate::bisect_bar::next_minute(left));
            }
        }
    }

    /// The window menus' picks since the last frame: the main window's (Quit Hideout, the Menu
    /// key) now, the pop-outs' for the pop-out pass.
    fn main_window_commands(&mut self, ctx: &egui::Context) {
        let main = platform::main_hwnd();
        for (h, cmd) in platform::take_menu_commands() {
            if h != main || main == 0 {
                self.menu_cmds.push((h, cmd));
                continue;
            }
            match cmd {
                platform::MenuCommand::Quit => self.request_quit(),
                // The focused tab takes it as Shift+F10 this frame (egui has no Menu key).
                platform::MenuCommand::MenuKey => hideout_panels::tray::menu_key(ctx),
                _ => {}
            }
        }
    }

    /// Pages with unsaved work (`dirty`) in strip order, in any window: "Scenes", or
    /// "Chat (in its own window)" for a popped-out one.
    fn unsaved_pages(&self) -> Vec<String> {
        self.tabs
            .tabs()
            .iter()
            .enumerate()
            .filter(|(_, tab)| self.dirty(&tab.id))
            .map(|(i, tab)| {
                let title = self.look(i).title;
                if tab.popped {
                    format!("{title} ({QUIT_IN_OWN_WINDOW})")
                } else {
                    title
                }
            })
            .collect()
    }

    /// Quit Hideout (tray or window menu): one ask when any page has unsaved work, else quit.
    fn request_quit(&mut self) {
        if self.unsaved_pages().is_empty() {
            self.quit_now = true;
        } else {
            // The one ask replaces a close ask or the palette that was open.
            self.asking = None;
            self.palette.close();
            self.quitting = true;
        }
    }

    /// "Quit Hideout?" listing every unsaved page across the main window and the pop-outs.
    /// Keep open is the default (Enter and Esc); Quit anyway ends the hub.
    fn quit_ui(&mut self, ctx: &egui::Context, t: &Tokens) {
        let unsaved = self.unsaved_pages();
        if unsaved.is_empty() {
            // Saved meanwhile: nothing would be lost.
            self.quitting = false;
            self.quit_now = true;
            return;
        }
        let mut choice = None;
        let modal = egui::Modal::new(egui::Id::new("hideout.quit"))
            .frame(crate::kit::dialog_frame(&ctx.style()))
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(egui::RichText::new(QUIT_HEAD).size(16.0).color(c(t.text)));
                ui.add_space(6.0);
                let body = match unsaved.as_slice() {
                    [one] => format!("Your changes in {one} aren't saved."),
                    _ => QUIT_BODY_MANY.to_string(),
                };
                ui.label(egui::RichText::new(body).color(c(t.text)));
                if unsaved.len() > 1 {
                    ui.add_space(4.0);
                    for page in &unsaved {
                        ui.label(egui::RichText::new(format!("\u{2022} {page}")).color(c(t.text)));
                    }
                }
                ui.add_space(12.0);
                crate::kit::dialog_buttons(ui, |ui| {
                    let keep = ui.button(QUIT_KEEP);
                    if !ui.ctx().memory(|m| m.focused().is_some()) {
                        keep.request_focus();
                    }
                    if keep.clicked() {
                        choice = Some(false);
                    }
                    if ui.button(QUIT_ANYWAY).clicked() {
                        choice = Some(true);
                    }
                });
            });
        let esc = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        if modal.should_close() || esc {
            choice.get_or_insert(false);
        }
        match choice {
            Some(true) => {
                log::info!("quit with {} unsaved page(s)", unsaved.len());
                self.quitting = false;
                self.quit_now = true;
            }
            Some(false) => self.quitting = false,
            None => {}
        }
    }

    /// "Close <Title>?" for unsaved tabs. Keep open is the default (Enter and Esc).
    fn ask_ui(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(ids) = self.asking.clone() else {
            return;
        };
        let unsaved: Vec<String> = ids
            .iter()
            .filter(|id| self.dirty(id))
            .filter_map(|id| self.tabs.position(id).map(|i| self.look(i).title))
            .collect();
        if unsaved.is_empty() {
            self.asking = None;
            self.closed(&ids);
            return;
        }
        let (head, body) = if unsaved.len() == 1 && ids.len() == 1 {
            (
                format!("Close {}?", unsaved[0]),
                format!("Your changes in {} aren't saved.", unsaved[0]),
            )
        } else {
            (
                format!("Close {} tabs?", ids.len()),
                format!("Your changes in {} aren't saved.", unsaved.join(", ")),
            )
        };
        let mut choice = None;
        let modal = egui::Modal::new(egui::Id::new("hideout.ask"))
            .frame(crate::kit::dialog_frame(&ctx.style()))
            .show(ctx, |ui| {
                ui.set_width(360.0);
                ui.label(egui::RichText::new(head).size(16.0).color(c(t.text)));
                ui.add_space(6.0);
                ui.label(egui::RichText::new(body).color(c(t.text)));
                ui.add_space(12.0);
                crate::kit::dialog_buttons(ui, |ui| {
                    let keep = ui.button("Keep open");
                    if !ui.ctx().memory(|m| m.focused().is_some()) {
                        keep.request_focus();
                    }
                    if keep.clicked() {
                        choice = Some(false);
                    }
                    if ui.button("Close anyway").clicked() {
                        choice = Some(true);
                    }
                });
            });
        let esc = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        if modal.should_close() || esc {
            choice.get_or_insert(false);
        }
        match choice {
            Some(true) => {
                self.asking = None;
                self.closed(&ids);
            }
            Some(false) => self.asking = None,
            None => {}
        }
    }

    fn palette_ui(&mut self, ctx: &egui::Context, t: &Tokens) {
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::K)) {
            self.palette.toggle();
        }
        if !self.palette.open {
            return;
        }
        let (mut entries, targets) = self.palette_entries();
        // The rows of the apps' lists (§5.10): picking one opens its page, never an app.
        let rows = self.palette_rows();
        entries.extend(rows.iter().map(|r| r.0.clone()));
        let count = self.palette.matches(&entries).len();
        let (up, down, enter, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if up {
            self.palette.step(-1, count);
        }
        if down {
            self.palette.step(1, count);
        }
        if enter {
            if let Some(target) = self.palette.chosen(&entries).map(|e| e.target.clone()) {
                if let Some((_, id)) = targets.iter().find(|(t, _)| *t == target) {
                    // "Pop out <page>": works for a page that isn't open as a tab yet.
                    let id = id.clone();
                    if !self.tabs.is_open(&id) {
                        self.open(id.clone());
                    }
                    if let Some(i) = self.tabs.position(&id) {
                        self.pop_out(i);
                    }
                } else if let Some((_, entry, row)) = rows.iter().find(|r| r.0.target == target) {
                    self.open_row(entry, &row.id, &row.title);
                } else if self.pages.iter().any(|p| p.id() == target) {
                    self.open(TabId::page(target));
                }
                self.palette.close();
                return;
            }
        }
        let modal = egui::Modal::new(egui::Id::new("hideout.palette")).show(ctx, |ui| {
            ui.set_width(480.0);
            let edit = hideout_panels::render::field_box(ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.palette.query)
                        .hint_text("Type a command")
                        .desired_width(f32::INFINITY),
                )
            });
            edit.request_focus();
            if edit.changed() {
                self.palette.selected = 0;
            }
            ui.add_space(8.0);
            let matches = self.palette.matches(&entries);
            if matches.is_empty() {
                let msg = if entries.is_empty() {
                    EMPTY_PALETTE
                } else {
                    "Nothing matches."
                };
                ui.label(egui::RichText::new(msg).color(c(t.text_muted)));
            }
            let tall = ui.ctx().content_rect().height() * 0.6;
            egui::ScrollArea::vertical()
                .max_height(tall)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    hideout_panels::render::plain_rows(ui);
                    for (i, e) in matches.iter().enumerate() {
                        let selected = i == self.palette.selected;
                        let shown = match &e.unavailable {
                            Some(why) => format!("{}  ({why})", e.label),
                            None => e.label.clone(),
                        };
                        let col = theme::palette_label(t, selected, e.unavailable.is_some());
                        let text = egui::RichText::new(shown).color(c(col));
                        let row = ui.add(egui::Button::selectable(selected, text));
                        if selected && (up || down) {
                            row.scroll_to_me(None);
                        }
                    }
                });
        });
        if esc || modal.should_close() {
            self.palette.close();
        }
    }

    /// The panels on screen now, for `ui.visibility`: none when the window is minimised or in
    /// the tray, else the active tab, plus pop-outs that are shown.
    fn on_screen(&self, ctx: &egui::Context) -> Vec<PanelKey> {
        let minimised = ctx.input(|i| i.viewport().minimized == Some(true));
        let shown = !minimised && !self.shared.hidden.load(Ordering::Acquire);
        self.tabs
            .on_screen(shown)
            .into_iter()
            .filter_map(key_of)
            .collect()
    }

    /// One frame of the hub window, without the platform calls (tests draw it headless).
    fn frame(&mut self, ctx: &egui::Context) {
        let t = theme::tokens(ctx.theme() == egui::Theme::Dark);
        // Drawing without rest is logged once, naming the calls that asked for the frame.
        let causes = || {
            ctx.repaint_causes()
                .iter()
                .map(|c| crate::frame_rate::cause_words(c.file, c.line, &c.reason))
                .collect()
        };
        if let Some(line) = self.frame_rate.frame(std::time::Instant::now(), causes) {
            log::warn!("{line}");
        }
        // A lab capture (#1002) waiting for this frame; nothing while none is asked for.
        let job = self.capture.as_ref().and_then(|s| s.take());
        // Lab control's `set-setting` (#995.3): the Settings form's path, before the pump sends it.
        for (module, name, value) in crate::lab_control::take_settings() {
            self.panels.set_setting(&module, &name, value);
        }
        // A lab hub's forced scale (`HIDEOUT_LAB_SCALE`); nothing in any other hub.
        crate::lab_scale::apply(&self.shared.paths, ctx);
        // Lab control's `set-theme` and `set-size` (G4), before anything is drawn.
        for v in crate::lab_control::take_views() {
            match v {
                crate::lab_control::View::Theme(c) => set_theme(ctx, c),
                crate::lab_control::View::Size(w, h) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, h)));
                }
            }
        }
        // Lab control's `add-folder` (#1940): the folder picker's answer for the page on screen.
        for (path, ticket) in crate::lab_control::take_folders() {
            let on_screen = self.on_screen(ctx);
            let result = match on_screen
                .iter()
                .find(|k| self.panels.pick_button(k).is_some())
            {
                Some(key) => self.panels.pick_with(key, &path),
                None => Err("the page on screen has no Choose folder button; open the \
                    Workbench's New conversation page first"
                    .to_string()),
            };
            crate::lab_control::folder_done(ticket, result);
        }
        // Lab control's `quarantine` (#1096): the panel host's own quarantine; the hand-off
        // below takes it to the supervisor.
        for module in crate::lab_control::take_quarantines() {
            self.panels.quarantine(&module);
        }
        if let Some(feed) = self.feed.as_mut() {
            let now = std::time::Instant::now();
            // Event-driven: the feed's waker brought this frame; a held-back patch asks for one
            // more repaint when its slot comes (no timer loop).
            let (_, next) = self.panels.pump(feed.as_mut(), now);
            if let Some(at) = next {
                ctx.request_repaint_after(at.saturating_duration_since(now));
            }
        }
        for (module, name) in self.panels.take_removed() {
            self.module_removed(&module, &name);
        }
        // The pages New made and those the host closed (§5.10).
        self.drain_child_tabs();
        // The panel host quarantined a module's panels (§5.5): the supervisor stops it (v1.10).
        for module in self.panels.take_quarantined() {
            log::warn!("{module}: panels quarantined; asking the supervisor to stop it");
            if let Some(h) = self.hooks.as_mut() {
                h.quarantine(&module);
            }
        }
        for page in self.pages.iter_mut() {
            page.wake_with(ctx);
            page.background();
        }
        self.capture_keys(ctx);
        self.notice_tick(ctx);
        self.take_open_requests();
        self.main_window_commands(ctx);
        if self.shared.quit.wanted.swap(false, Ordering::AcqRel) {
            self.request_quit();
        }
        if self.asking.is_none() && !self.palette.open && !self.quitting {
            for s in strip::shortcuts(ctx) {
                self.shortcut(s);
            }
            self.column_keys(ctx);
        }
        // Home shows the tiles, so they are live while it is on screen, as in the open flyout.
        let home = self.home_on_screen(ctx);
        if home != self.home_live {
            self.home_live = home;
            self.panels.set_tray_open(home || self.flyout.is_some());
        }
        // The search's bar first: above the pages and first in tab order (#1033).
        self.search_bar(ctx, &t);
        self.host_refresh();
        self.rail(ctx, &t);
        // Nothing open (the last page was closed): Home.
        if self.tabs.active().is_none() {
            self.open(TabId::page(HOME));
        }
        self.wake_child_tabs();
        self.column_ui(ctx, &t);
        self.header(ctx, &t);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(c(t.bg))
                    .inner_margin(egui::Margin::same(24)),
            )
            .show(ctx, |ui| self.page_area(ui, &t));
        self.keys_sync();
        if self.quitting {
            self.quit_ui(ctx, &t);
        } else {
            self.ask_ui(ctx, &t);
            self.palette_ui(ctx, &t);
        }
        self.announce_ui(ctx, &Said::Main);
        let fly_shot = job.as_ref().filter(|j| j.flyout).map(|j| j.shots.clone());
        let pop_shot = job
            .as_ref()
            .filter(|j| j.popouts > 0)
            .map(|j| j.shots.clone());
        self.flyout_ui(ctx, &t, fly_shot);
        if let Some(j) = job.filter(|j| j.main) {
            crate::capture::queue_readback(ctx, crate::capture::Window::Main, j.shots);
        }
        self.popouts_ui(ctx, &t, pop_shot);
        // A waiting Keys row that no window drew this frame ends its capture (#1087).
        self.panels.capture_frame_end();
        // A placeholder tab that became active (a click, Ctrl+number) brings its window forward.
        let active = self.tabs.active_id().cloned();
        if active != self.last_active {
            if let Some(a) = active.as_ref() {
                if self
                    .tabs
                    .position(a)
                    .is_some_and(|i| self.tabs.tabs()[i].popped)
                {
                    self.focus_popout(a);
                }
            }
            self.last_active = active;
        }
        // A page made, closed or first shown while this frame was drawn is drawn by the next.
        if self.drain_child_tabs() | self.wake_child_tabs() {
            ctx.request_repaint();
        }
        // Input from the panel and a change of what is on screen (ui.visibility, 5.9) go out on
        // this frame, not the next one.
        let shown = self.on_screen(ctx);
        self.panels.set_visible(&shown);
        if let Some(feed) = self.feed.as_mut() {
            self.panels.send_out(feed.as_mut());
        }
        // Quit Hideout's snapshot of unsaved pages, for a tray Quit between frames.
        let unsaved = self.unsaved_pages();
        if let Ok(mut u) = self.shared.quit.unsaved.lock() {
            if *u != unsaved {
                *u = unsaved;
            }
        }
        self.keep_column();
        if self.tabs.take_changed() {
            let f = self.shared.paths.tabs_file();
            let failed = match self.tabs.save(&f) {
                Ok(()) => None,
                Err(e) => {
                    log::warn!("saving {}: {e}", f.display());
                    Some(self.tabs.to_toml())
                }
            };
            if let Ok(mut t) = self.shared.tabs_unsaved.lock() {
                *t = failed;
            }
        }
        let title = window_title(
            &self
                .tabs
                .active()
                .map(|i| self.look(i).title)
                .unwrap_or_default(),
        );
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }
}

/// Pop-out windows (H2.11, contract §2.5, `docs/hideout-popouts-ux.md`): each popped-out page is
/// the same panel drawn in an immediate viewport of the hub, so its view state (kept by node id,
/// §5.6) moves with it and survives a module restart or hot swap.
impl Hub {
    /// The open pop-out of `id`, if any.
    fn popout_index(&self, id: &TabId) -> Option<usize> {
        self.popouts.iter().position(|p| &p.id == id)
    }

    /// Opens `id`'s window (it is popped out in the strip already). `focus` brings it forward
    /// with the focus (the user popped it out); a restore shows it without the focus.
    fn start_popout(&mut self, id: TabId, focus: bool) {
        if self.popout_index(&id).is_some() {
            return;
        }
        let vid = egui::ViewportId::from_hash_of(("hideout.popout", popout::page_key(&id)));
        self.popouts.push(Popout {
            id,
            vid,
            hwnd: None,
            misses: 0,
            focus,
            shown: false,
            minimized: false,
            last_rect: None,
            unsaved: false,
            placed: None,
            drop_at: None,
        });
        set_popouts_open(true);
    }

    /// Writes `[windows]` into `hideout.toml` (with the rest of the file as it was).
    fn save_windows(&self) {
        let Ok(mut p) = self.shared.prefs.lock() else {
            return;
        };
        popout::store(&mut p.rest, &self.windows);
        self.shared.save_prefs(&p);
    }

    /// Records whether `id` is popped out, for the next start.
    fn set_popped_out(&mut self, id: &TabId, on: bool) {
        let key = popout::page_key(id);
        let entry = self.windows.entry(key).or_default();
        if entry.popped_out != on {
            entry.popped_out = on;
            self.save_windows();
        }
    }

    /// Saves where the pop-out is for the current screen layout (§2.5): when a move or resize
    /// ended, and when it closes. Nothing while it is minimised (its place didn't change).
    fn save_place(&mut self, p: &Popout) {
        let Some(h) = p.hwnd else { return };
        let Some(wp) = platform::window_place(h) else {
            return;
        };
        if wp.minimized {
            return;
        }
        let (rect, state) = if wp.maximized {
            (wp.normal, WindowState::Maximized)
        } else if wp.actual != wp.normal {
            (wp.actual, WindowState::Snapped)
        } else {
            (wp.normal, WindowState::Normal)
        };
        let mons = platform::monitors();
        let layout = popout::layout_id(&mons);
        let entry = self.windows.entry(popout::page_key(&p.id)).or_default();
        popout::remember(entry, &mons, &layout, rect, state, &popout::now_utc());
        self.save_windows();
    }

    /// Pop out (the tab menu, Ctrl+Shift+O, the ↗ button, Ctrl+K): the page leaves a placeholder
    /// and opens in its window next to Hideout, with the focus. A page out already comes forward.
    fn pop_out(&mut self, i: usize) {
        let Some(id) = self.tabs.tabs().get(i).map(|t| t.id.clone()) else {
            return;
        };
        if self.tabs.tabs()[i].popped {
            self.focus_popout(&id);
            return;
        }
        let title = self.look(i).title;
        self.tabs.pop_out(i);
        self.set_popped_out(&id, true);
        self.start_popout(id.clone(), true);
        // The focus goes with the page, onto the element that had it.
        self.focus_page = self.page_focus.get(&id).map(|f| (id.clone(), *f));
        self.say(opened_words(&title), Said::Popout(id.clone()));
        log::info!("{title} opened in its own window");
        if let Some(h) = self.hooks.as_mut() {
            h.pop_out(&id, &title);
        }
    }

    /// Dock back (`quiet` false: Dock back, Ctrl+Shift+O, the window menu): the page lands at its
    /// placeholder's place as the active tab and Hideout comes forward. `quiet` (×, Ctrl+W,
    /// Alt+F4): the page goes back to its tab without activating it, Hideout left as it is.
    /// Neither is `closed` and neither asks (§2.5, spec v1.6).
    fn dock(&mut self, i: usize, quiet: bool) {
        let Some(id) = self.tabs.tabs().get(i).map(|t| t.id.clone()) else {
            return;
        };
        if let Some(k) = self.popout_index(&id) {
            let p = self.popouts.remove(k);
            self.save_place(&p);
        }
        set_popouts_open(!self.popouts.is_empty());
        if self.popout_asking.as_ref() == Some(&id) {
            self.popout_asking = None;
        }
        let was = self.tabs.tabs()[i].popped;
        if quiet {
            self.tabs.dock_quiet(i);
        } else {
            self.tabs.dock_back(i);
            self.last_active = Some(id.clone());
            self.show_main();
            // Focus on the element that had it in the pop-out (x leaves the focus to Windows).
            self.focus_page = self.page_focus.get(&id).map(|f| (id.clone(), *f));
        }
        if was {
            if let Some(n) = self.tabs.position(&id) {
                let title = self.look(n).title;
                let m = self.tabs.tabs().len();
                self.say(docked_words(&title, n + 1, m), Said::Main);
            }
        }
        self.set_popped_out(&id, false);
        if was {
            if let Some(h) = self.hooks.as_mut() {
                h.dock_back(&id);
            }
        }
    }

    /// Brings `id`'s window forward (its placeholder tab, its sidebar entry, Show it).
    fn focus_popout(&self, id: &TabId) {
        if let Some(h) = self.popout_index(id).and_then(|k| self.popouts[k].hwnd) {
            platform::bring_forward(h);
        }
    }

    /// Keep on top for `id`: toggled, remembered per page, applied to its window.
    fn toggle_keep_on_top(&mut self, id: &TabId) {
        let entry = self.windows.entry(popout::page_key(id)).or_default();
        entry.keep_on_top = !entry.keep_on_top;
        let on = entry.keep_on_top;
        self.save_windows();
        if let Some(h) = self.popout_index(id).and_then(|k| self.popouts[k].hwnd) {
            platform::set_topmost(h, on);
        }
    }

    fn keep_on_top(&self, id: &TabId) -> bool {
        self.windows
            .get(&popout::page_key(id))
            .is_some_and(|w| w.keep_on_top)
    }

    /// Every frame: opens the windows of popped-out pages (unless they wait for the first open of
    /// Hideout), draws each, and applies what the user did in them.
    fn popouts_ui(
        &mut self,
        ctx: &egui::Context,
        t: &Tokens,
        capture: Option<std::sync::mpsc::Sender<crate::capture::Shot>>,
    ) {
        // Started in the tray at sign-in: pop-outs wait for the first time Hideout is shown.
        if self.popouts_held && !self.shared.hidden.load(Ordering::Acquire) {
            self.popouts_held = false;
        }
        if !self.popouts_held {
            let popped: Vec<TabId> = self
                .tabs
                .tabs()
                .iter()
                .filter(|t| t.popped)
                .map(|t| t.id.clone())
                .collect();
            for id in popped {
                self.start_popout(id, false);
            }
        }
        // A tab that closed or docked another way takes its window with it.
        let tabs = &self.tabs;
        self.popouts
            .retain(|p| tabs.position(&p.id).is_some_and(|i| tabs.tabs()[i].popped));
        for (h, cmd) in std::mem::take(&mut self.menu_cmds) {
            let Some(id) = self
                .popouts
                .iter()
                .find(|p| p.hwnd == Some(h))
                .map(|p| p.id.clone())
            else {
                continue;
            };
            match cmd {
                platform::MenuCommand::KeepOnTop => self.toggle_keep_on_top(&id),
                platform::MenuCommand::DockBack => {
                    if let Some(i) = self.tabs.position(&id) {
                        self.dock(i, false);
                    }
                }
                platform::MenuCommand::Quit => self.request_quit(),
                platform::MenuCommand::MenuKey => {}
            }
        }
        let mut list = std::mem::take(&mut self.popouts);
        let mut done: Vec<(TabId, Vec<PopCmd>)> = Vec::new();
        let taken: Vec<isize> = list.iter().filter_map(|p| p.hwnd).collect();
        let placed: Vec<placement::Rect> = list.iter().filter_map(|p| p.placed).collect();
        // Pop-outs on screen, numbered from 1 for a lab capture (as `POPOUTS_SHOWN` counts them).
        let mut shown_n: u8 = 0;
        for p in list.iter_mut() {
            let Some(i) = self.tabs.position(&p.id) else {
                continue;
            };
            let title = window_title(&self.look(i).title);
            let builder = egui::ViewportBuilder::default()
                .with_title(title.clone())
                .with_icon(egui::IconData {
                    rgba: crate::icon::rgba(64, State::Normal),
                    width: 64,
                    height: 64,
                })
                .with_min_inner_size([popout::MIN.0 as f32, popout::MIN.1 as f32])
                .with_inner_size([
                    self.page_size.x.max(popout::FIRST_MIN.0 as f32),
                    self.page_size.y.max(popout::FIRST_MIN.1 as f32),
                ])
                // Shown once placed (no flash at a default spot).
                .with_visible(false);
            let frame = ctx.show_viewport_immediate(p.vid, builder, |vctx, class| {
                if class == egui::ViewportClass::Embedded {
                    // No second window (tests, or a backend without viewports): the placeholder
                    // in the page area stays the way to the page.
                    return PopFrame::default();
                }
                // A Keys row waiting in this pop-out takes its key presses (#991).
                self.capture_keys(vctx);
                let out = self.popout_window_ui(vctx, t, i);
                if let Some(tx) = capture.as_ref().filter(|_| p.shown && !p.minimized) {
                    shown_n = shown_n.saturating_add(1);
                    let w = crate::capture::Window::Popout(shown_n);
                    crate::capture::queue_readback(vctx, w, tx.clone());
                }
                out
            });
            self.popout_platform(ctx, p, &title, &taken, &placed, &frame);
            if frame.drawn {
                // A window still being placed counts as on screen, so popping out the active tab
                // stays `visible` (§5.9); minimised is `hidden`.
                let on = !p.minimized && (p.shown || p.hwnd.is_none());
                self.tabs.set_popout_shown(i, on);
            }
            if !frame.cmds.is_empty() {
                done.push((p.id.clone(), frame.cmds));
            }
        }
        self.popouts = list;
        for (id, cmds) in done {
            for cmd in cmds {
                self.popout_cmd(&id, cmd);
            }
        }
        set_popouts_open(!self.popouts.is_empty());
        let on = self
            .popouts
            .iter()
            .filter(|p| p.shown && !p.minimized)
            .count();
        POPOUTS_SHOWN.store(on.min(u8::MAX as usize) as u8, Ordering::Release);
    }

    /// Applies one thing the user did in `id`'s pop-out.
    fn popout_cmd(&mut self, id: &TabId, cmd: PopCmd) {
        let Some(i) = self.tabs.position(id) else {
            return;
        };
        match cmd {
            PopCmd::DockBack => self.dock(i, false),
            PopCmd::Close => self.dock(i, true),
            PopCmd::ToggleTop => self.toggle_keep_on_top(id),
            PopCmd::ShowHub => self.show_main(),
            PopCmd::Palette => {
                self.show_main();
                if !self.palette.open {
                    self.palette.toggle();
                }
            }
            PopCmd::ClosePage => {
                if self.dirty(id) {
                    self.popout_asking = Some(id.clone());
                } else {
                    self.closed(std::slice::from_ref(id));
                }
            }
            PopCmd::CloseAnyway => {
                self.popout_asking = None;
                self.closed(std::slice::from_ref(id));
            }
            PopCmd::KeepOpen => self.popout_asking = None,
        }
    }

    /// The window side of one pop-out: find its window once, place and show it, keep on top,
    /// and save its place when a move or resize ends.
    fn popout_platform(
        &mut self,
        ctx: &egui::Context,
        p: &mut Popout,
        title: &str,
        taken: &[isize],
        placed: &[placement::Rect],
        frame: &PopFrame,
    ) {
        if !frame.drawn {
            return;
        }
        p.minimized = frame.minimized;
        if let Some(h) = p.hwnd.filter(|&h| !platform::window_alive(h)) {
            // egui made the window again (a GPU reset): find and place it again.
            log::info!("pop-out window {h:#x} is gone; placing its new one");
            p.hwnd = None;
            p.shown = false;
            p.misses = 0;
        }
        let Some(h) = p.hwnd else {
            match platform::find_popout(title, taken) {
                Some(h) => {
                    p.hwnd = Some(h);
                    let mons = platform::monitors();
                    let layout = popout::layout_id(&mons);
                    let key = popout::page_key(&p.id);
                    let first = (self.page_size.x as f64, self.page_size.y as f64);
                    let anchor = platform::main_window_any_rect();
                    let at = popout::restore(
                        self.windows.get(&key),
                        &mons,
                        &layout,
                        anchor,
                        first,
                        placed,
                    );
                    let mut maximized = false;
                    // Torn off the strip (#1054.4): at its usual size, its title row under the
                    // pointer where it was let go, as a normal window.
                    let torn = p.drop_at.take().and_then(|cursor| {
                        let size =
                            at.map_or(popout::FIRST_MIN, |a| popout::dip_size(a.rect, &mons));
                        popout::at_pointer(size, cursor, platform::client_top_dip(h), &mons)
                    });
                    let at = match torn {
                        Some(rect) => Some(popout::Placed {
                            rect,
                            state: WindowState::Normal,
                        }),
                        None => at,
                    };
                    // A `snapped` place comes back at its rectangle as a normal window: Windows
                    // has no public call to snap a window (`IsWindowArranged` only reads it;
                    // #1012.6, docs/hideout-popouts-ux.md "Follow-ups as built").
                    if let Some(at) = at {
                        platform::place_window(h, at.rect);
                        p.placed = Some(at.rect);
                        maximized = at.state == WindowState::Maximized;
                    }
                    let top = self.keep_on_top(&p.id);
                    platform::install_popout_hooks(h, top);
                    if top {
                        platform::set_topmost(h, true);
                    }
                    platform::show_window(h, maximized, p.focus);
                    p.focus = false;
                    p.shown = true;
                    // The first frame at its real size.
                    ctx.request_repaint_of(p.vid);
                }
                None if p.misses < 3 => {
                    p.misses += 1;
                    ctx.request_repaint();
                }
                None if !p.shown => {
                    // Its window can't be found to place: show it where Windows put it.
                    log::warn!("pop-out {title:?}: window not found; shown unplaced");
                    ctx.send_viewport_cmd_to(p.vid, egui::ViewportCommand::Visible(true));
                    p.shown = true;
                }
                None => {}
            }
            return;
        };
        // A move or resize is saved once it ends (never during a drag, never on a timer).
        if frame.rect.is_some() && frame.rect != p.last_rect {
            if p.last_rect.is_some() {
                p.unsaved = true;
            }
            p.last_rect = frame.rect;
        }
        let ended = platform::take_size_move_ended(h);
        if (p.unsaved || ended) && !platform::in_size_move(h) {
            p.unsaved = false;
            self.save_place(p);
        }
    }

    /// One pop-out window: its title row (title, Keep on top, Dock back, More) and the page,
    /// drawn exactly as in the page area. Returns what the user did. Window-free: the review
    /// and the tests draw it on their own context.
    fn popout_window_ui(&mut self, ctx: &egui::Context, t: &Tokens, i: usize) -> PopFrame {
        let mut out = PopFrame {
            drawn: true,
            ..Default::default()
        };
        let Some(id) = self.tabs.tabs().get(i).map(|t| t.id.clone()) else {
            return out;
        };
        let look = self.look(i);
        let (close, minimized, rect) = ctx.input(|inp| {
            let v = inp.viewport();
            (v.close_requested(), v.minimized == Some(true), v.outer_rect)
        });
        out.minimized = minimized;
        out.rect = rect;
        let asking = self.popout_asking.as_ref() == Some(&id);
        if close {
            // × (Alt+F4): back to its tab quietly; the window goes with the next frame.
            out.cmds.push(PopCmd::Close);
        }
        if !asking {
            let cs = Modifiers::COMMAND | Modifiers::SHIFT;
            let (dock, w, k) = ctx.input_mut(|inp| {
                (
                    inp.consume_key(cs, Key::O),
                    inp.consume_key(Modifiers::COMMAND, Key::W),
                    inp.consume_key(Modifiers::COMMAND, Key::K),
                )
            });
            if dock {
                out.cmds.push(PopCmd::DockBack);
            }
            if w {
                out.cmds.push(PopCmd::Close);
            }
            if k {
                out.cmds.push(PopCmd::Palette);
            }
        }
        let f6 = !asking
            && ctx.input_mut(|inp| {
                inp.consume_key(Modifiers::NONE, Key::F6)
                    | inp.consume_key(Modifiers::SHIFT, Key::F6)
            });
        if f6 {
            self.f6(ctx, &id);
        }
        self.announce_ui(ctx, &Said::Popout(id.clone()));
        let top = self.keep_on_top(&id);
        let icon = self.page_icon(&id);
        let mut title_ids = Vec::new();
        egui::TopBottomPanel::top("hideout.popout.title")
            .exact_height(POPOUT_TITLE_H)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(c(t.chrome))
                    .inner_margin(egui::Margin::symmetric(12, 0)),
            )
            .show(ctx, |ui| {
                // The row's empty space moves the window like Windows' caption (#1054.4): a drag
                // there starts Windows' move loop, so it can be dropped on Hideout's strip.
                // Under the row's buttons, which take their own clicks.
                let grip = ui.interact(
                    ui.max_rect(),
                    ui.id().with("hideout.popout.grip"),
                    egui::Sense::drag(),
                );
                if grip.drag_started_by(egui::PointerButton::Primary) {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                title_ids = popout_title_row(ui, t, icon, &look.title, top, &mut out.cmds);
            });
        self.popout_title_ids = title_ids;
        // The search's bar on a popped-out page too (#1033); said and focused in the main
        // window only.
        let view = self.search.as_ref().and_then(|f| f.view());
        if let Some(v) = view {
            let mut act = None;
            egui::TopBottomPanel::top("hideout.popout.search")
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(c(t.bg)).inner_margin(egui::Margin {
                    left: 16,
                    right: 16,
                    top: 12,
                    bottom: 4,
                }))
                .show(ctx, |ui| {
                    ui.push_id(("hideout.search.popout", &id), |ui| {
                        act = crate::bisect_bar::bar_ui(ui, t, &v, false).0;
                    });
                });
            if let (Some(a), Some(f)) = (act, self.search.clone()) {
                if a == hideout_supervisor::bisect::Act::CopyDiagnostics {
                    ctx.copy_text(f.diagnostics());
                }
                f.act(a);
            }
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(c(t.bg))
                    .inner_margin(egui::Margin::same(24)),
            )
            .show(ctx, |ui| self.page_body(ui, t, &id, &look, true));
        if asking {
            if let Some(cmd) = close_page_ask(ctx, t, &look.title) {
                out.cmds.push(cmd);
            }
        }
        out
    }

    /// F6 in a pop-out: from the title row to the page (the element that last had the focus
    /// there, else its first), and from the page (or nowhere) to the title row's first element.
    /// Decided before this frame's widgets, from the title row's ids of the last frame.
    fn f6(&mut self, ctx: &egui::Context, id: &TabId) {
        // Focus order is the order drawn: More, Dock back, Keep on top (right to left), so Keep
        // on top is the last, and the leftmost: the first in reading order.
        let Some(&pin) = self.popout_title_ids.last() else {
            return;
        };
        let now = ctx.memory(|m| m.focused());
        let in_title = now.is_some_and(|f| self.popout_title_ids.contains(&f));
        if !in_title {
            ctx.memory_mut(|m| m.request_focus(pin));
        } else if let Some(&f) = self.page_focus.get(id) {
            ctx.memory_mut(|m| m.request_focus(f));
        } else {
            // The page's first element: the one after the title row's last.
            ctx.memory_mut(|m| {
                m.request_focus(pin);
                m.move_focus(egui::FocusDirection::Next);
            });
        }
    }

    /// "Pop out <page>" for the palette: every page (the hub's and the modules') that isn't out.
    fn palette_entries(&self) -> (Vec<Entry>, Vec<(String, TabId)>) {
        let mut entries = self.entries.clone();
        let mut targets = Vec::new();
        let mut pages: Vec<(TabId, String)> = self
            .pages
            .iter()
            .map(|p| (TabId::page(p.id()), p.title().to_string()))
            .collect();
        pages.extend(
            self.panels
                .in_slot(Slot::Page)
                .map(|p| (TabId::panel(&p.key.module, &p.key.panel), p.title.clone())),
        );
        for (id, title) in pages {
            let out = self
                .tabs
                .position(&id)
                .is_some_and(|i| self.tabs.tabs()[i].popped);
            if out {
                continue;
            }
            let target = format!("{POPOUT_TARGET}{}", popout::page_key(&id));
            entries.push(Entry::new(&target, format!("Pop out {title}")));
            targets.push((target, id));
        }
        (entries, targets)
    }
}

/// A palette entry's target for "Pop out <page>" (opaque to the palette).
const POPOUT_TARGET: &str = "hub.pop-out:";

/// The pop-out's title row height (points): the plan's one row of 36 px.
const POPOUT_TITLE_H: f32 = 36.0;

/// One open pop-out window.
struct Popout {
    id: TabId,
    vid: egui::ViewportId,
    /// Its window, once found by its title (eframe gives an immediate viewport no handle).
    hwnd: Option<isize>,
    /// Frames that couldn't find its window yet.
    misses: u8,
    /// Bring it forward with the focus when it is first shown (popped out by the user).
    focus: bool,
    /// Placed and shown.
    shown: bool,
    minimized: bool,
    /// The outer rectangle (points) egui reported last, to notice a move or resize.
    last_rect: Option<egui::Rect>,
    /// A move or resize to save once its loop ends.
    unsaved: bool,
    /// Where it was placed (physical pixels): a new one cascades off it.
    placed: Option<placement::Rect>,
    /// Torn off the strip (#1054.4): opens with its title row under this screen point.
    drop_at: Option<(i32, i32)>,
}

/// What the user did in a pop-out this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopCmd {
    DockBack,
    /// ×, Ctrl+W, Alt+F4: back to its tab quietly.
    Close,
    ToggleTop,
    ShowHub,
    Palette,
    ClosePage,
    CloseAnyway,
    KeepOpen,
}

#[derive(Default)]
struct PopFrame {
    /// Drawn in its own window (not embedded).
    drawn: bool,
    minimized: bool,
    rect: Option<egui::Rect>,
    cmds: Vec<PopCmd>,
}

/// Any pop-out window is open: `wake::Gate` runs the hidden main window's frames for them, as
/// for the flyout (an immediate viewport is drawn from its parent's frame). False with none, so
/// the hidden, idle hub keeps waiting (#935, #1000).
static POPOUTS_OPEN: AtomicBool = AtomicBool::new(false);

/// Pop-out windows on screen (placed, not minimised), for a lab capture's answer.
static POPOUTS_SHOWN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn set_popouts_open(on: bool) {
    POPOUTS_OPEN.store(on, Ordering::Release);
}

fn popouts_open() -> bool {
    POPOUTS_OPEN.load(Ordering::Acquire)
}

/// The windows drawn from the main window's frame: the tray flyout and the pop-outs.
fn side_windows_live() -> bool {
    flyout::live() || popouts_open()
}

/// The pop-out's title row: the page's icon and title, then Keep on top, Dock back and More
/// (…). A toolbar for screen readers. Returns its focusable elements in focus order.
fn popout_title_row(
    ui: &mut egui::Ui,
    t: &Tokens,
    icon: &str,
    title: &str,
    top: bool,
    cmds: &mut Vec<PopCmd>,
) -> Vec<egui::Id> {
    ui.ctx().accesskit_node_builder(ui.unique_id(), |n| {
        n.set_role(egui::accesskit::Role::Toolbar);
        n.set_label("Window");
    });
    let mut ids = Vec::new();
    ui.horizontal_centered(|ui| {
        // The page's icon before the title: painted, not a widget (the title names the page).
        let (r, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
        ui.painter().text(
            r.center(),
            egui::Align2::CENTER_CENTER,
            icon,
            egui::FontId::proportional(15.0),
            c(t.text),
        );
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new(title)
                .size(14.0)
                .strong()
                .color(c(t.text)),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let more = ui.menu_button(egui::RichText::new("\u{2026}").size(16.0), |ui| {
                popout_more_menu(ui, t, top, cmds);
            });
            more.response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "More"));
            ids.push(more.response.id);
            // The arrow a size up: at the label's size it reads as a tick.
            let dock = ui.add(egui::Button::new((
                egui::RichText::new("\u{2199}").size(17.0).color(c(t.text)),
                egui::RichText::new("Dock back").color(c(t.text)),
            )));
            ids.push(dock.id);
            if dock.on_hover_text("Dock back (Ctrl+Shift+O)").clicked() {
                cmds.push(PopCmd::DockBack);
            }
            let pin = keep_on_top_toggle(ui, t, top);
            ids.push(pin.id);
            if pin.clicked() {
                cmds.push(PopCmd::ToggleTop);
            }
        });
    });
    ids
}

/// Keep on top: a pin that fills orange when on. Its accessible name says the state.
fn keep_on_top_toggle(ui: &mut egui::Ui, t: &Tokens, on: bool) -> egui::Response {
    let (glyph, fg) = if on {
        ("\u{e841}", c(t.on_accent))
    } else {
        ("\u{e718}", c(t.text))
    };
    let mut b = egui::Button::new(egui::RichText::new(glyph).size(14.0).color(fg));
    if on {
        b = b.fill(c(t.accent));
    }
    let r = ui.add(b);
    let name = if on { "Keep on top, on" } else { "Keep on top" };
    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, name));
    r.on_hover_text(if on { "Keep on top: on" } else { "Keep on top" })
}

/// More: Dock back, Keep on top, Show Hideout, Close page.
fn popout_more_menu(ui: &mut egui::Ui, t: &Tokens, top: bool, cmds: &mut Vec<PopCmd>) {
    let mut item = |ui: &mut egui::Ui, b: egui::Button, cmd: PopCmd| {
        if ui.add(b).clicked() {
            cmds.push(cmd);
            ui.close();
        }
    };
    let text = |s: &str| egui::RichText::new(s).color(c(t.text));
    item(
        ui,
        egui::Button::new(text("Dock back")).shortcut_text("Ctrl+Shift+O"),
        PopCmd::DockBack,
    );
    item(
        ui,
        egui::Button::selectable(top, text("Keep on top")),
        PopCmd::ToggleTop,
    );
    item(ui, egui::Button::new(text("Show Hideout")), PopCmd::ShowHub);
    ui.separator();
    item(ui, egui::Button::new(text("Close page")), PopCmd::ClosePage);
}

/// "Close <page>?" in the pop-out (Close page with unsaved work). Keep open is the default.
fn close_page_ask(ctx: &egui::Context, t: &Tokens, title: &str) -> Option<PopCmd> {
    let mut choice = None;
    let modal = egui::Modal::new(egui::Id::new("hideout.popout.ask"))
        .frame(crate::kit::dialog_frame(&ctx.style()))
        .show(ctx, |ui| {
            ui.set_width(340.0);
            ui.label(
                egui::RichText::new(format!("Close {title}?"))
                    .size(16.0)
                    .color(c(t.text)),
            );
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(format!("Your changes in {title} aren't saved."))
                    .color(c(t.text)),
            );
            ui.add_space(12.0);
            crate::kit::dialog_buttons(ui, |ui| {
                let keep = ui.button("Keep open");
                if !ui.ctx().memory(|m| m.focused().is_some()) {
                    keep.request_focus();
                }
                if keep.clicked() {
                    choice = Some(PopCmd::KeepOpen);
                }
                if ui.button("Close anyway").clicked() {
                    choice = Some(PopCmd::CloseAnyway);
                }
            });
        });
    let esc = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    if choice.is_none() && (modal.should_close() || esc) {
        choice = Some(PopCmd::KeepOpen);
    }
    choice
}

/// A panel still waiting for its app's first `ui.register`: "Starting".
fn greyed_starting(state: &PanelState) -> bool {
    matches!(state, PanelState::Greyed(s) if s == "starting")
}

/// The line where safe mode hid a button (#1517): a plain muted note, no live region.
fn held_line_ui(ui: &mut egui::Ui, t: &Tokens, line: &str) {
    ui.add_space(8.0);
    ui.label(egui::RichText::new(line).color(c(t.text_muted)));
}

/// Why a card offers no Go back to the kept version (#1640): its source no longer lists it
/// (`unlisted`), or can't be asked now (`unchecked`; the withdrawn card words that one for its
/// Check for updates).
pub(crate) fn kept_note(
    unlisted: Option<&str>,
    unchecked: Option<&str>,
    withdrawn: bool,
) -> Option<String> {
    match (unlisted, unchecked) {
        (Some(v), _) => Some(words::cant_go_back(v)),
        (None, Some(v)) if withdrawn => Some(words::cant_check_back_withdrawn(v)),
        (None, Some(v)) => Some(words::cant_check_back(v)),
        (None, None) => None,
    }
}

/// [`kept_note`] as a plain muted line.
pub(crate) fn kept_note_ui(ui: &mut egui::Ui, t: &Tokens, line: &str) {
    ui.label(egui::RichText::new(line).color(c(t.text_muted)));
}

/// A card's main button: the accent fill; takes the focus when `focus`.
fn main_button(ui: &mut egui::Ui, t: &Tokens, text: &str, focus: bool) -> egui::Response {
    let b = ui
        .add(egui::Button::new(egui::RichText::new(text).color(c(t.on_accent))).fill(c(t.accent)));
    if focus {
        b.request_focus();
    }
    b
}

/// The main window's viewport. Started in the tray (sign-in) it is created hidden and stays
/// so until the first open of Hideout (#1012; `platform::hold_hidden` keeps eframe's show after
/// the first frame off the screen).
fn main_viewport(title: &str, start_in_tray: bool) -> egui::ViewportBuilder {
    let b = egui::ViewportBuilder::default()
        .with_title(window_title(title))
        .with_inner_size(placement::DEFAULT_SIZE)
        .with_min_inner_size(placement::MIN_SIZE)
        .with_icon(egui::IconData {
            rgba: crate::icon::rgba(64, State::Normal),
            width: 64,
            height: 64,
        });
    if start_in_tray {
        b.with_visible(false)
    } else {
        b
    }
}

/// Opens the hub's log folder (Settings, About).
pub fn open_logs_folder(home: &std::path::Path) {
    let dir = home.join("logs");
    // Under the supervisor's spawn lock: no contained module's handle goes with it.
    if let Err(e) =
        hideout_supervisor::win::spawn(std::process::Command::new("explorer.exe").arg(&dir))
    {
        log::warn!("open {}: {e}", dir.display());
    }
}

/// Opens a module's log, `logs\<id>.log` under the hub folder, in the app Windows opens `.log`
/// files with (the crash bar, Couldn't start and the rollback notification's Open log).
pub fn open_module_log(home: &std::path::Path, module: &str) {
    let file = home.join("logs").join(format!("{module}.log"));
    if let Err(e) =
        hideout_supervisor::win::spawn(std::process::Command::new("explorer.exe").arg(&file))
    {
        log::warn!("open {}: {e}", file.display());
    }
}

/// Opens a hub file for the user in the app Windows opens it with (a kept program's log,
/// slice 8 F15): the path is the caller's own, never text from the file.
pub fn open_hub_file(file: &std::path::Path) -> bool {
    match hideout_supervisor::win::spawn(std::process::Command::new("explorer.exe").arg(file)) {
        Ok(_) => true,
        Err(e) => {
            log::warn!("open {}: {e}", file.display());
            false
        }
    }
}

/// A card on the page: surface fill, border, padding.
/// [`card`] as a region named `name` (its title), so a screen reader can jump to it and says
/// what it is (docs/hideout-revoked-ux.md, #1049).
fn region_card(ui: &mut egui::Ui, t: &Tokens, name: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.scope(|ui| {
        let name = name.to_string();
        ui.ctx().accesskit_node_builder(ui.unique_id(), |n| {
            n.set_role(egui::accesskit::Role::Region);
            n.set_label(name);
        });
        card(ui, t, add);
    });
}

fn card(ui: &mut egui::Ui, t: &Tokens, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(c(t.surface))
        .stroke(egui::Stroke::new(1.0_f32, c(t.border)))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(16))
        .show(ui, add);
}

impl eframe::App for Hub {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Closing the window keeps the hub in the tray; Quit is in the tray menu.
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.shared.close_to_tray();
            log::info!("window closed to the tray");
        }
        // The writer thread logged any refusal; the tables go with the next save or quit.
        self.shared.writer.answers();
        self.frame(ctx);
        if self.quit_now {
            self.shared.quit();
        }
    }
}

// Quit Hideout's one ask (#1012.5). The plans set the pattern ("Close <Title>?" / Keep open /
// Close anyway) but give no quit strings; these are proposed for the designer.
const QUIT_HEAD: &str = "Quit Hideout?";
const QUIT_BODY_MANY: &str = "Your changes in these pages aren't saved:";
const QUIT_KEEP: &str = "Keep open";
const QUIT_ANYWAY: &str = "Quit anyway";
const QUIT_IN_OWN_WINDOW: &str = "in its own window";

// The list column beside the rail and the child pages' tabs (§5.10).
#[path = "shell_column.rs"]
mod column;

// The supervisor's waiting, needs-hub, quarantined and update states (#983, #1049).
#[path = "shell_states.rs"]
mod states;

// The host strip on an app's page and the dev-folder pencil mark (slice 8 F15, 8b).
#[path = "shell_host.rs"]
mod host_ui;

#[cfg(test)]
#[path = "host_strip_tests.rs"]
mod host_tests;

#[cfg(test)]
#[path = "ribbon_cold_tests.rs"]
mod ribbon_cold_tests;

#[cfg(test)]
#[path = "shell_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tight_gap_tests.rs"]
mod tight_gap_tests;
