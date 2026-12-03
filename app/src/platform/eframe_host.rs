use super::OverlayHost;
use crate::device_discovery::DiscoveredDevice;
use crate::overlay_window::OverlayApp;
use crate::settings::Settings;
use crate::ui_wake::UiWake;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

struct EframeHost<'a> {
    ctx: &'a egui::Context,
    #[cfg(target_os = "windows")]
    hwnd: Option<isize>,
}

impl OverlayHost for EframeHost<'_> {
    fn set_passthrough(&mut self, enabled: bool) {
        // Foxglove (#1528): the overlay of a lab run that shows no windows never takes the mouse.
        #[cfg(target_os = "windows")]
        let enabled = enabled || !crate::foxglove::lab_run::windows();
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::MousePassthrough(enabled));
    }

    fn request_close(&mut self) {
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    #[cfg(target_os = "windows")]
    fn set_hit_region(&mut self, region: Option<[i32; 5]>) {
        if let Some(hwnd) = self.hwnd {
            set_window_region(hwnd, region);
        }
    }
}

/// Foxglove (#1654): whether a tray/keys hit region is on the window (then the top-row trim
/// below leaves the window region alone).
#[cfg(target_os = "windows")]
static HIT_REGION_SET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Foxglove (#1654): the window region that leaves out the top pixel row of a `w` x `h` window
/// (left, top, right, bottom), or None when the window is too small to trim. Row 0 of the
/// transparent full-screen overlay showed white, whatever the window's height, whatever the
/// GL clear wrote: nothing the app draws reaches that row, so the window simply doesn't own it.
pub fn top_row_trim(w: i32, h: i32) -> Option<[i32; 4]> {
    (w > 0 && h > 2).then_some([0, 1, w, h])
}

/// Foxglove (#1654): clips the overlay window to everything but its top pixel row, unless a
/// hit region is set. True when it set the region.
#[cfg(target_os = "windows")]
fn trim_top_row_region(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject, SetWindowRgn, HGDIOBJ};

    let Some([l, t, r, b]) = window_rect(hwnd) else {
        return false;
    };
    let Some([left, top, right, bottom]) = top_row_trim(r - l, b - t) else {
        return false;
    };
    let hwnd = HWND(hwnd as *mut core::ffi::c_void);
    // SAFETY: a plain GDI region this function owns; SetWindowRgn takes it over on success.
    unsafe {
        let rgn = CreateRectRgn(left, top, right, bottom);
        if rgn.is_invalid() {
            return false;
        }
        if SetWindowRgn(hwnd, Some(rgn), true) == 0 {
            let _ = DeleteObject(HGDIOBJ(rgn.0));
            return false;
        }
    }
    true
}

/// Foxglove (#405): clips the overlay window to a rounded rectangle (window pixels), or gives
/// it the whole window back. Outside a window's region Windows sends the mouse to whatever is
/// underneath, so the tray panel takes only the clicks that land on it.
#[cfg(target_os = "windows")]
fn set_window_region(hwnd: isize, region: Option<[i32; 5]>) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn, HGDIOBJ};

    let hwnd = HWND(hwnd as *mut core::ffi::c_void);
    let Some([left, top, right, bottom, corner]) = region else {
        HIT_REGION_SET.store(false, std::sync::atomic::Ordering::Relaxed);
        // Foxglove (#1654): "no clip" still leaves the top pixel row out (see `trim_top_row`).
        if !trim_top_row_region(hwnd.0 as isize) {
            // SAFETY: `hwnd` is the overlay window, alive while its frames run; a null region
            // removes the clip and there is nothing to free.
            unsafe {
                let _ = SetWindowRgn(hwnd, None, true);
            }
        }
        return;
    };
    HIT_REGION_SET.store(true, std::sync::atomic::Ordering::Relaxed);
    // SAFETY: plain GDI calls on a region this function owns. On success SetWindowRgn takes
    // the region over (the system frees it); on failure it's still ours, so it's freed here.
    unsafe {
        let rgn = CreateRoundRectRgn(left, top, right, bottom, corner, corner);
        if rgn.is_invalid() {
            eprintln!("Foxglove: can't make the tray panel's window region");
            return;
        }
        if SetWindowRgn(hwnd, Some(rgn), true) == 0 {
            eprintln!("Foxglove: can't set the tray panel's window region");
            let _ = DeleteObject(HGDIOBJ(rgn.0));
        }
    }
}

struct EframeApp {
    app: OverlayApp,
    // Undecorated transparent windows don't reliably honor `with_maximized`, so we
    // size to the monitor explicitly once known. Linux never WM-maximizes at all,
    // since Mutter drops always-on-top on a maximized window.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    sized_to_monitor: bool,
    // winit's always-on-top request is sent before the window is mapped, which
    // EWMH WMs like Mutter ignore, so re-assert it for a few frames after mapping.
    #[cfg(target_os = "linux")]
    x11_above_ticks: u32,
    // The overlay window and the display it was last moved to. Starts as the
    // main display, where Windows maximizes the window on launch.
    #[cfg(target_os = "windows")]
    hwnd: Option<isize>,
    #[cfg(target_os = "windows")]
    placed_on_monitor: String,
    // The area the overlay covers, re-read from Windows now and then so a changed scale,
    // resolution or display layout moves it again; how many tries the current area has had.
    #[cfg(target_os = "windows")]
    monitor_rect: Option<[i32; 4]>,
    #[cfg(target_os = "windows")]
    placement_tries: u32,
    #[cfg(target_os = "windows")]
    displays_checked: Option<std::time::Instant>,
    // Foxglove (#612): whether the overlay window was minimized (or parked, #618) at the last
    // frame.
    #[cfg(target_os = "windows")]
    was_away: bool,
    // Foxglove: whether the PC was away (locked, display off) at the last frame; the regular
    // placement waits meanwhile (overlay_restore::placement_tries).
    #[cfg(target_os = "windows")]
    placement_held: bool,
}

impl eframe::App for EframeApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        self.app.clear_color().to_array()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Re-assert always-on-top now that the window is mapped (see field docs).
        #[cfg(target_os = "linux")]
        if self.x11_above_ticks > 0 {
            self.x11_above_ticks -= 1;
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                egui::WindowLevel::AlwaysOnTop,
            ));
            ctx.request_repaint();
        }

        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if !self.sized_to_monitor {
            if let Some(monitor_size) = ctx.input(|i| i.viewport().monitor_size) {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(0.0, 0.0)));
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(monitor_size));
                self.sized_to_monitor = true;
            }
        }

        #[cfg(target_os = "windows")]
        self.keep_on_monitor(&ctx);
        #[cfg(target_os = "windows")]
        lab_diag_1654(&ctx, self.hwnd);

        let mut host = EframeHost {
            ctx: &ctx,
            #[cfg(target_os = "windows")]
            hwnd: self.hwnd,
        };
        self.app.ui(&ctx, &mut host);
        crate::foxglove::repaint_trace::frame(&ctx);
        crate::foxglove::gpu_reset::frame_drawn(); // Foxglove (#346)
    }
}

#[cfg(target_os = "windows")]
fn window_hwnd(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    match cc.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => Some(handle.hwnd.get()),
        _ => None,
    }
}

#[cfg(target_os = "windows")]
impl EframeApp {
    /// Keeps the overlay window covering the chosen display's work area. The area is read
    /// from Windows when the choice changes and at most twice a second otherwise, so a
    /// changed scale, resolution or display layout is picked up while running.
    fn keep_on_monitor(&mut self, ctx: &egui::Context) {
        use std::time::{Duration, Instant};

        let Some(hwnd) = self.hwnd else {
            return;
        };
        // Foxglove (#612): a tray click, a display change or a taskbar restart un-minimizes the
        // overlay (and moves it onto a live display) before this frame draws the panel.
        if let Some(placed) = crate::foxglove::overlay_restore::frame(
            hwnd,
            &mut self.was_away,
            self.app.monitor(),
            place_window,
        ) {
            self.monitor_rect = placed;
            self.placement_tries = 1;
            ctx.request_repaint();
        }
        // Foxglove: not while the PC is away; coming back places it once.
        let pc_away = crate::foxglove::away::away();
        let held = std::mem::replace(&mut self.placement_held, pc_away);
        let Some(tries) =
            crate::foxglove::overlay_restore::placement_tries(pc_away, held, self.placement_tries)
        else {
            return;
        };
        self.placement_tries = tries;
        let chosen_changed = self.placed_on_monitor != self.app.monitor();
        let due = self
            .displays_checked
            .is_none_or(|at| at.elapsed() >= Duration::from_millis(500));
        if !chosen_changed && !due {
            return;
        }
        self.displays_checked = Some(Instant::now());
        self.placed_on_monitor = self.app.monitor().to_string();

        // One pixel short of the bottom: a borderless window covering a whole display counts as
        // fullscreen, and Windows/the GPU driver then present it directly, bypassing DWM, so its
        // transparent pixels turn black (here on a display with no taskbar). Foxglove (#1046):
        // another display's area while the chosen one keeps dropping (overlay_restore).
        let Some(target) = crate::foxglove::overlay_restore::target_now(
            &crate::monitors::list(),
            &self.placed_on_monitor,
        ) else {
            return;
        };
        if Some(target) != self.monitor_rect {
            self.monitor_rect = Some(target);
            self.placement_tries = 0;
        }
        // A few tries per area, so a window manager that insists on another size isn't fought
        // forever. Foxglove (#618): never while minimized or parked (overlay_restore::place_due).
        let rect = window_rect(hwnd);
        let iconic = crate::foxglove::overlay_restore::is_iconic(hwnd);
        if crate::foxglove::overlay_restore::place_due(iconic, rect, target, self.placement_tries) {
            self.placement_tries += 1;
            place_window(hwnd, target);
            let now = window_rect(hwnd);
            eprintln!(
                "{}",
                crate::foxglove::overlay_restore::placed_line(rect, target, now)
            );
            ctx.request_repaint();
        }
    }
}

// Covers `area` (physical pixels) with the overlay window, like the maximized window the
// overlay starts as on the main display.
#[cfg(target_os = "windows")]
fn place_window(hwnd: isize, [left, top, right, bottom]: [i32; 4]) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, ShowWindow, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNOACTIVATE,
    };

    let hwnd = HWND(hwnd as *mut core::ffi::c_void);
    unsafe {
        // A maximized window snaps back to its own display, so un-maximize first.
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        // Two steps: arriving on a display with different scaling makes Windows rescale the
        // window (WM_DPICHANGED), so first move it there, then give it the exact size.
        let _ = SetWindowPos(
            hwnd,
            None,
            left,
            top,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        let _ = SetWindowPos(
            hwnd,
            None,
            left,
            top,
            right - left,
            bottom - top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    // Foxglove (#1654): the window region follows the new size.
    if !HIT_REGION_SET.load(std::sync::atomic::Ordering::Relaxed) {
        trim_top_row_region(hwnd.0 as isize);
    }
}

/// Foxglove (#1654), lab only: for the first 3 s of frames, at most every 400 ms, one tagged
/// line with the client size, the outer rectangle and egui's screen rect in pixels, so the next
/// measurement shows whether they agree (the GL clear and viewport use the client size).
#[cfg(target_os = "windows")]
fn lab_diag_1654(ctx: &egui::Context, hwnd: Option<isize>) {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

    static STATE: OnceLock<Mutex<(Instant, Instant)>> = OnceLock::new();
    let now = Instant::now();
    let mut st = STATE.get_or_init(|| Mutex::new((now, now))).lock().unwrap();
    if now.duration_since(st.0) > Duration::from_secs(3)
        || (st.1 != st.0 && now.duration_since(st.1) < Duration::from_millis(400))
    {
        return;
    }
    st.1 = now;
    let Some(hwnd) = hwnd else {
        return;
    };
    let mut c = RECT::default();
    // SAFETY: reads the client rectangle of the overlay window into a local.
    let client = unsafe { GetClientRect(HWND(hwnd as *mut core::ffi::c_void), &mut c) }
        .is_ok()
        .then_some((c.right - c.left, c.bottom - c.top));
    let ppp = ctx.pixels_per_point();
    let sr = ctx.content_rect();
    eprintln!(
        "[1654-diag] t={}ms client={client:?} outer={:?} egui_screen_px={:.1}x{:.1} ppp={ppp}",
        now.duration_since(st.0).as_millis(),
        window_rect(hwnd),
        sr.width() * ppp,
        sr.height() * ppp,
    );
}

/// The window's outer rectangle in physical pixels: left, top, right, bottom.
#[cfg(target_os = "windows")]
fn window_rect(hwnd: isize) -> Option<[i32; 4]> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

    let mut r = RECT::default();
    unsafe { GetWindowRect(HWND(hwnd as *mut core::ffi::c_void), &mut r) }.ok()?;
    Some([r.left, r.top, r.right, r.bottom])
}

// Keep the overlay visible when switching Spaces or using fullscreen apps.
#[cfg(target_os = "macos")]
fn show_on_all_spaces(cc: &eframe::CreationContext<'_>) {
    use objc2_app_kit::{NSView, NSWindowCollectionBehavior};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = cc.window_handle() else {
        return;
    };
    if let RawWindowHandle::AppKit(handle) = handle.as_raw() {
        let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
        if let Some(window) = view.window() {
            window.setCollectionBehavior(
                NSWindowCollectionBehavior::CanJoinAllSpaces
                    | NSWindowCollectionBehavior::FullScreenAuxiliary,
            );
        }
    }
}

// DWM only composites a window's per-pixel alpha when asked to via
// `DwmEnableBlurBehindWindow`; otherwise the overlay can render opaque (black)
// on some systems. See https://github.com/srwi/keypeek/issues/16
#[cfg(target_os = "windows")]
fn enable_dwm_per_pixel_alpha(cc: &eframe::CreationContext<'_>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::core::BOOL;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmEnableBlurBehindWindow, DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND,
    };
    use windows::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject, HGDIOBJ};

    let Ok(RawWindowHandle::Win32(handle)) = cc.window_handle().map(|h| h.as_raw()) else {
        return;
    };
    let hwnd = HWND(handle.hwnd.get() as *mut core::ffi::c_void);

    // A region covering the whole window makes DWM honor the window's alpha.
    let region = unsafe { CreateRectRgn(0, 0, -1, -1) };
    let blur_behind = DWM_BLURBEHIND {
        dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
        fEnable: BOOL(1),
        hRgnBlur: region,
        ..Default::default()
    };
    unsafe {
        let _ = DwmEnableBlurBehindWindow(hwnd, &blur_behind);
        let _ = DeleteObject(HGDIOBJ(region.0));
    }
}

// `force_x11` (Linux only) makes winit use XWayland instead of native Wayland,
// since Mutter honors always-on-top for XWayland clients but not native ones.
pub fn run(
    settings: Settings,
    devices: Vec<DiscoveredDevice>,
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] force_x11: bool,
) -> Result<(), eframe::Error> {
    #[cfg(target_os = "linux")]
    if force_x11 {
        match run_inner(settings.clone(), devices.clone(), true) {
            Ok(()) => return Ok(()),
            Err(e) => {
                eprintln!(
                    "Foxglove: XWayland/X11 backend unavailable ({e}); \
                     retrying on Wayland (overlay will not stay always-on-top)."
                );
            }
        }
    }
    run_inner(settings, devices, false)
}

// Foxglove (#1654): the primary screen's size in pixels, where the overlay starts.
#[cfg(target_os = "windows")]
fn primary_screen_px() -> Option<(i32, i32)> {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    // SAFETY: GetSystemMetrics takes no pointers and only reads a system value; 0 on failure.
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    Some((w, h))
}

#[cfg(not(target_os = "windows"))]
fn primary_screen_px() -> Option<(i32, i32)> {
    None
}

// Foxglove (#1654): the overlay's first size: the screen's pixels as points (at a scale above
// 100% that is larger than the screen, never smaller), or eframe's default if unknown.
fn initial_inner_size(screen_px: Option<(i32, i32)>) -> Option<egui::Vec2> {
    let (w, h) = screen_px?;
    (w > 0 && h > 0).then(|| egui::vec2(w as f32, h as f32))
}

fn run_inner(
    settings: Settings,
    devices: Vec<DiscoveredDevice>,
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] force_x11: bool,
) -> Result<(), eframe::Error> {
    // Foxglove (#1528): false only in a lab run without its window switch (lab_run).
    let on_desktop = crate::foxglove::lab_run::windows();

    #[allow(unused_mut)]
    let mut viewport = egui::ViewportBuilder::default()
        .with_decorations(false)
        // Foxglove (#912): a fallback only; the window is made a tool window (no taskbar button,
        // no Alt+Tab entry, never activated by a show or click) once it exists, see below.
        .with_taskbar(false)
        .with_active(false)
        // Foxglove (#1528): winit shows and activates a maximized window even while it's hidden,
        // so a run that keeps off the desktop starts unmaximized (the placement covers the
        // display either way).
        .with_maximized(on_desktop || !cfg!(windows))
        .with_transparent(true)
        .with_has_shadow(false)
        .with_always_on_top()
        // The window's title is its accessible name, so keep the app id (X11 class) a plain word.
        .with_app_id("foxglove")
        // Foxglove: the window icon (Alt+Tab, Linux), the same art as the exe's.
        .with_icon(std::sync::Arc::new(
            eframe::icon_data::from_png_bytes(include_bytes!("../../resources/icon.png"))
                .unwrap_or_default(),
        ));

    // Foxglove (#1654): no 800-px first frame (winit's default), whose top row the later, wider
    // surface never overwrites (a stale white line). Until the placement sizes it to its monitor.
    if let Some(size) = initial_inner_size(primary_screen_px()) {
        viewport = viewport.with_inner_size(size);
    }

    // Foxglove (#1528): off the desktop, clicks pass through from the window's creation, not
    // only once a frame asks for it.
    if !on_desktop {
        viewport = viewport.with_mouse_passthrough(true);
    }

    #[cfg(target_os = "linux")]
    {
        viewport = viewport.with_window_type(egui::X11WindowType::Utility);
    }

    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow, // Glow is required for a transparent background (https://github.com/emilk/egui/issues/4451)
        viewport,
        ..Default::default()
    };

    // Hide from the macOS dock so the app only appears as a tray icon.
    #[cfg(target_os = "macos")]
    {
        options.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
            builder.with_activation_policy(ActivationPolicy::Accessory);
        }));
    }

    // Force XWayland so always-on-top is honored on GNOME (see `run`).
    #[cfg(target_os = "linux")]
    if force_x11 {
        options.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::x11::EventLoopBuilderExtX11;
            builder.with_x11();
        }));
    }

    eframe::run_native(
        crate::foxglove::settings_window::OVERLAY_TITLE, // the window's accessible name (#1376)
        options,
        Box::new(move |cc| {
            #[cfg(target_os = "macos")]
            show_on_all_spaces(cc);
            #[cfg(target_os = "windows")]
            enable_dwm_per_pixel_alpha(cc);
            #[cfg(target_os = "windows")]
            let hwnd = window_hwnd(cc);
            #[cfg(target_os = "windows")]
            if let Some(hwnd) = hwnd {
                crate::foxglove::overlay_restore::make_tool_window(hwnd);
            }
            // Foxglove (#1528): a lab run without the window switch keeps its overlay off the
            // screen from before the first show; if Windows won't, the start ends here.
            #[cfg(target_os = "windows")]
            if !on_desktop {
                let hwnd = hwnd.ok_or("no window handle to keep this lab run off the desktop")?;
                crate::foxglove::overlay_restore::cloak(hwnd)?;
            }

            egui_extras::install_image_loaders(&cc.egui_ctx);
            // Foxglove (#371): the GPU for "Copy diagnostics".
            if let Some(gl) = &cc.gl {
                use eframe::glow::HasContext;
                // SAFETY: plain string queries on the context eframe just made current.
                let (renderer, version) = unsafe {
                    (
                        gl.get_parameter_string(eframe::glow::RENDERER),
                        gl.get_parameter_string(eframe::glow::VERSION),
                    )
                };
                crate::foxglove::diagnostics::set_gpu(&renderer, &version);
            }

            let ui_wake = UiWake::from_ctx(&cc.egui_ctx);
            let settings_requested = Arc::new(AtomicBool::new(false));
            crate::foxglove::battery::set_wake(ui_wake.clone()); // Foxglove (#373): tray tooltip
                                                                 // Foxglove (#1143 P5): the hub's module (`--module`) has no tray, and so no
                                                                 // taskbar watch: the hub draws the one tray.
            let in_hub = crate::foxglove::hub_link::module_mode();
            let tray_icon = if in_hub {
                // The hub's panels open Settings at a page (#1143 P8).
                crate::foxglove::settings_open::set_hub_opener({
                    let settings_requested = settings_requested.clone();
                    let ui_wake = ui_wake.clone();
                    Arc::new(move |page| {
                        crate::foxglove::settings_open::want_page(page);
                        crate::foxglove::settings_open::request(
                            crate::foxglove::settings_open::Source::Hub,
                            &settings_requested,
                            &|| ui_wake.request_repaint(),
                        );
                    })
                });
                crate::tray::Tray::none()
            } else {
                crate::tray::create_tray_icon({
                    let settings_requested = settings_requested.clone();
                    let ui_wake = ui_wake.clone();
                    Arc::new(move || {
                        // Foxglove: logged, woken on the root viewport, and shown at once if known.
                        crate::foxglove::settings_open::request(
                            crate::foxglove::settings_open::Source::TrayMenu,
                            &settings_requested,
                            &|| ui_wake.request_repaint(),
                        );
                    })
                })
            };
            // Foxglove: a frame when the taskbar starts, to add a tray icon missing at sign-in.
            if !in_hub {
                crate::foxglove::taskbar::watch({
                    let ui_wake = ui_wake.clone();
                    move || ui_wake.request_repaint()
                });
            }
            // Foxglove (#345): a second launch opens the settings here and focuses their window
            // (the Settings window focuses itself; the overlay never takes the focus for it).
            crate::foxglove::single_instance::on_show({
                let settings_requested = settings_requested.clone();
                let ui_wake = ui_wake.clone();
                move || {
                    crate::foxglove::settings_open::request(
                        crate::foxglove::settings_open::Source::SecondLaunch,
                        &settings_requested,
                        &|| ui_wake.request_repaint(),
                    );
                }
            });

            let mut fonts = egui::FontDefinitions::default();
            super::add_phosphor_to_fonts(&mut fonts);
            crate::foxglove::theme::add_fonts(&mut fonts); // Foxglove (#384)
            cc.egui_ctx.set_fonts(fonts);
            crate::foxglove::theme::apply(&cc.egui_ctx);
            crate::foxglove::lab_scale::start(&cc.egui_ctx); // Foxglove: lab builds only

            let app = OverlayApp::new(tray_icon, settings_requested, ui_wake, settings, devices);
            Ok(Box::new(EframeApp {
                app,
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                sized_to_monitor: false,
                #[cfg(target_os = "linux")]
                x11_above_ticks: 10,
                #[cfg(target_os = "windows")]
                hwnd,
                #[cfg(target_os = "windows")]
                placed_on_monitor: String::new(),
                #[cfg(target_os = "windows")]
                monitor_rect: None,
                #[cfg(target_os = "windows")]
                placement_tries: 0,
                #[cfg(target_os = "windows")]
                displays_checked: None,
                #[cfg(target_os = "windows")]
                was_away: false,
                #[cfg(target_os = "windows")]
                placement_held: false,
            }))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::{initial_inner_size, top_row_trim};

    // Foxglove (#1654): the trim leaves out exactly the top row, and nothing for a tiny window.
    #[test]
    fn trim_leaves_out_the_top_row() {
        assert_eq!(top_row_trim(2560, 1439), Some([0, 1, 2560, 1439]));
        assert_eq!(top_row_trim(160, 28), Some([0, 1, 160, 28]));
        assert_eq!(top_row_trim(0, 28), None);
        assert_eq!(top_row_trim(100, 2), None);
    }

    // Foxglove (#1654): window-free; the first frame is never the default 800-px window.
    #[test]
    fn first_size_covers_the_screen() {
        assert_eq!(
            initial_inner_size(Some((2560, 1440))),
            Some(egui::vec2(2560.0, 1440.0))
        );
        assert_eq!(initial_inner_size(Some((0, 0))), None);
        assert_eq!(initial_inner_size(None), None);
    }
}
