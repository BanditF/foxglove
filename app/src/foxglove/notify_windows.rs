//! Windows' notifications, read for the left screen (#507): the listener's access, the toasts in
//! the notification centre, the wake when one arrives, and whether Windows is holding banners
//! back (Do not disturb or Focus assist, a full-screen game, a presentation).
//!
//! **Package identity.** The arrival event, `UserNotificationListener.NotificationChanged`,
//! needs it (#179): without identity Windows refuses the handler with ERROR_NOT_FOUND
//! (0x80070490), while the access check and the read work (measured 2026-10-27, Windows 11
//! 10.0.26300, from an unpackaged process). So the event is tried first and is what a packaged
//! Foxglove gets; without identity the wake is a write in the notification centre's own database
//! folder (`%LOCALAPPDATA%\Microsoft\Windows\Notifications`), which Windows makes when a toast
//! arrives or goes. Each wake leads to one read (`notifications` settles and bounds them).
//!
//! **Access.** Read, never requested by itself: the Screens page links to Windows' own
//! notification privacy page. Unpackaged, that page's desktop-apps switch decides. With package
//! identity (the sparse package declares `userNotificationListener`) Windows decides per app and
//! starts at "not asked", so the card also offers "Allow Foxglove", which calls
//! `RequestAccessAsync` on that click, on the UI thread as Windows wants, and waits for the
//! answer on a worker ([`request_access`]). Either way the folder watch stays the fallback wake.
//!
//! **Quiet.** Do not disturb / Focus assist comes from the shell's own quiet-hours state
//! (WNF, read through ntdll; undocumented but stable since Windows 10 1803, and only read when a
//! notification arrives), and full screen, presentation mode and quiet time from
//! `SHQueryUserNotificationState`. Either read failing counts as not quiet.

use std::sync::Arc;

use super::notifications::{Access, Quiet, Toast};

/// The wake on arrivals, while it's kept.
pub struct Arrivals {
    /// True when Windows' own event wakes it (package identity); false for the folder watch.
    pub by_event: bool,
    _inner: imp::Inner,
}

pub use imp::{access, exclusive_fullscreen, quiet, toasts};

/// Asks Windows for access (identity only; the user's click on the Notifications card). Called
/// on the UI thread; the answer is awaited on a worker, then the service checks access again.
pub fn request_access() {
    imp::request_access()
}

#[cfg_attr(not(windows), allow(dead_code))]
/// How arrivals wake the service: Windows' event when it takes the handler, else the folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    Event,
    /// The folder watch; `log` when the event's refusal is worth a line (not the expected
    /// refusal without identity).
    Folder {
        log: bool,
    },
}

/// The wake for the event's registration result: `Ok` takes the event; the refusal without
/// identity (ERROR_NOT_FOUND) falls back quietly; anything else (with identity, an access the
/// user withdrew) falls back too, with a log line.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn wake_for(event: Result<(), i32>) -> Wake {
    match event {
        Ok(()) => Wake::Event,
        Err(NO_IDENTITY_CODE) => Wake::Folder { log: false },
        Err(_) => Wake::Folder { log: true },
    }
}

/// ERROR_NOT_FOUND as an HRESULT: the event without package identity.
#[cfg_attr(not(windows), allow(dead_code))]
const NO_IDENTITY_CODE: i32 = 0x8007_0490_u32 as i32;

/// Wakes `wake` when notifications may have changed: the listener's event when Windows allows
/// it, else the database folder. `Err` when neither is there.
pub fn watch(wake: Arc<dyn Fn() + Send + Sync>) -> Result<Arrivals, String> {
    imp::watch(wake)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::core::{s, w};
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::Management::{
        UserNotificationListener, UserNotificationListenerAccessStatus as Status,
    };
    use windows::UI::Notifications::{
        KnownNotificationBindings, NotificationKinds, UserNotification,
    };

    pub enum Inner {
        Event {
            listener: UserNotificationListener,
            token: i64,
        },
        Folder(#[allow(dead_code)] super::super::screens_watch::Watch),
    }

    impl Drop for Inner {
        fn drop(&mut self) {
            if let Inner::Event { listener, token } = self {
                let _ = listener.RemoveNotificationChanged(*token);
            }
        }
    }

    fn status(s: windows::core::Result<Status>) -> Access {
        match s {
            Ok(Status::Allowed) => Access::Allowed,
            Ok(Status::Denied) => Access::Denied,
            Ok(_) => Access::Unasked,
            Err(e) => Access::Unavailable(e.message()),
        }
    }

    pub fn access() -> Access {
        status(UserNotificationListener::Current().and_then(|l| l.GetAccessStatus()))
    }

    pub fn request_access() {
        let asked = UserNotificationListener::Current().and_then(|l| l.RequestAccessAsync());
        match asked {
            Ok(op) => {
                super::super::services::spawn_named("notify-access", move || {
                    match op.join() {
                        Ok(s) => eprintln!("Foxglove notifications: Windows answered {}", s.0),
                        Err(e) => {
                            eprintln!("Foxglove notifications: asking Windows: {}", e.message())
                        }
                    }
                    super::super::notifications::retry();
                });
            }
            Err(e) => eprintln!("Foxglove notifications: asking Windows: {}", e.message()),
        }
    }

    pub fn watch(wake: Arc<dyn Fn() + Send + Sync>) -> Result<Arrivals, String> {
        let listener = UserNotificationListener::Current().map_err(|e| e.message())?;
        let event_wake = wake.clone();
        let handler = TypedEventHandler::new(move |_, _| {
            event_wake();
            Ok(())
        });
        let event = listener.NotificationChanged(&handler);
        let code = event.as_ref().map(|_| ()).map_err(|e| e.code().0);
        match (super::wake_for(code), event) {
            (Wake::Event, Ok(token)) => {
                return Ok(Arrivals {
                    by_event: true,
                    _inner: Inner::Event { listener, token },
                })
            }
            (Wake::Folder { log: true }, Err(e)) => {
                eprintln!("Foxglove notifications: the arrival event: {}", e.message())
            }
            _ => {}
        }
        let dir = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .ok_or("no LOCALAPPDATA")?
            .join(r"Microsoft\Windows\Notifications");
        super::super::screens_watch::folder(&dir, wake)
            .map(|w| Arrivals {
                by_event: false,
                _inner: Inner::Folder(w),
            })
            .ok_or_else(|| format!("can't watch {}", dir.display()))
    }

    fn app_name(n: &UserNotification) -> String {
        let info = n.AppInfo().ok();
        let display = info
            .as_ref()
            .and_then(|a| a.DisplayInfo().and_then(|d| d.DisplayName()).ok())
            .map(|s| s.to_string());
        let id = || {
            info.as_ref()
                .and_then(|a| a.AppUserModelId().ok())
                .map(|s| short_id(&s.to_string()))
        };
        display
            .filter(|s| !s.trim().is_empty())
            .or_else(id)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Windows".into())
    }

    /// An app id's readable end: `Microsoft.WindowsStore_8wekyb3d8bbwe!App` gives `WindowsStore`,
    /// a desktop app's `Contoso.Chat` gives `Chat`, a program's path its name.
    fn short_id(id: &str) -> String {
        let id = id.split('!').next().unwrap_or(id);
        let id = id.split('_').next().unwrap_or(id);
        let id = if id.to_lowercase().ends_with(".exe") {
            &id[..id.len() - 4]
        } else {
            id
        };
        id.rsplit(['.', '\\']).next().unwrap_or(id).to_string()
    }

    fn texts(n: &UserNotification) -> windows::core::Result<Vec<String>> {
        let binding = n
            .Notification()?
            .Visual()?
            .GetBinding(&KnownNotificationBindings::ToastGeneric()?)?;
        let elements = binding.GetTextElements()?;
        let mut out = Vec::new();
        for i in 0..elements.Size()? {
            out.push(elements.GetAt(i)?.Text()?.to_string());
        }
        Ok(out)
    }

    /// The toasts in the notification centre; an app's text is read only when `text_for` says.
    pub fn toasts(text_for: &dyn Fn(&str) -> bool) -> Result<Vec<Toast>, String> {
        let read = || -> windows::core::Result<Vec<Toast>> {
            let all = UserNotificationListener::Current()?
                .GetNotificationsAsync(NotificationKinds::Toast)?
                .join()?;
            let mut out = Vec::new();
            for i in 0..all.Size()? {
                let Ok(n) = all.GetAt(i) else { continue };
                let Ok(id) = n.Id() else { continue };
                let app = app_name(&n);
                let text = if text_for(&app) {
                    texts(&n).unwrap_or_default()
                } else {
                    Vec::new()
                };
                out.push(Toast { id, app, text });
            }
            Ok(out)
        };
        read().map_err(|e| e.message())
    }

    /// The shell's quiet-hours profile: 0 off, else Do not disturb / Focus assist is on.
    fn focus_assist() -> Option<u32> {
        use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        type Query = unsafe extern "system" fn(
            *const u64,
            *const core::ffi::c_void,
            *const core::ffi::c_void,
            *mut u32,
            *mut core::ffi::c_void,
            *mut u32,
        ) -> i32;
        // WNF_SHEL_QUIETHOURS_ACTIVE_PROFILE_CHANGED
        const STATE: u64 = 0x0D83_063E_A3BF_1C75;
        // SAFETY: ntdll is mapped in every process, so its handle needs no release. The pointer
        // GetProcAddress returns is NtQueryWnfStateData, whose signature `Query` matches. Every
        // pointer passed is to a live local; the buffer is 4 bytes and `size` says so, and the
        // value is used only when the call succeeded and wrote exactly 4 bytes.
        unsafe {
            let ntdll = GetModuleHandleW(w!("ntdll.dll")).ok()?;
            let f = GetProcAddress(ntdll, s!("NtQueryWnfStateData"))?;
            let query: Query = std::mem::transmute(f);
            let (mut stamp, mut value, mut size) = (0u32, 0u32, 4u32);
            let status = query(
                &STATE,
                std::ptr::null(),
                std::ptr::null(),
                &mut stamp,
                (&mut value as *mut u32).cast(),
                &mut size,
            );
            (status == 0 && size == 4).then_some(value)
        }
    }

    /// An exclusive (D3D) full-screen app runs (#1655 D4a): popups stay away from it. Read when
    /// a popup is asked for, never polled. A failing read counts as no.
    pub fn exclusive_fullscreen() -> bool {
        use windows::Win32::UI::Shell::*;
        // SAFETY: takes no pointers and only reads the shell's state.
        unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
    }

    pub fn quiet() -> Option<Quiet> {
        use windows::Win32::UI::Shell::*;
        if focus_assist().is_some_and(|v| v != 0) {
            return Some(Quiet::DoNotDisturb);
        }
        // SAFETY: takes no pointers and only reads the shell's state.
        match unsafe { SHQueryUserNotificationState() }.ok()? {
            QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_APP => Some(Quiet::FullScreen),
            QUNS_PRESENTATION_MODE => Some(Quiet::Presentation),
            QUNS_QUIET_TIME => Some(Quiet::NewUser),
            QUNS_NOT_PRESENT => Some(Quiet::NotPresent),
            _ => None,
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn app_ids_shorten_to_their_name() {
            assert_eq!(
                super::short_id("Microsoft.WindowsStore_8wekyb3d8bbwe!App"),
                "WindowsStore"
            );
            assert_eq!(super::short_id("Contoso.Chat"), "Chat");
            assert_eq!(super::short_id(r"C:\Tools\thing.exe"), "thing");
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub struct Inner;

    pub fn access() -> Access {
        Access::Unavailable("not on Windows".into())
    }
    pub fn request_access() {}
    pub fn watch(_: Arc<dyn Fn() + Send + Sync>) -> Result<Arrivals, String> {
        Err("not on Windows".into())
    }
    pub fn toasts(_: &dyn Fn(&str) -> bool) -> Result<Vec<Toast>, String> {
        Ok(Vec::new())
    }
    pub fn exclusive_fullscreen() -> bool {
        false
    }
    pub fn quiet() -> Option<Quiet> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both paths (#179): unpackaged, the event is refused and the folder wakes quietly; with
    /// identity the event wakes, and any other refusal still falls back to the folder.
    #[test]
    fn the_wake_follows_the_events_answer() {
        assert_eq!(wake_for(Ok(())), Wake::Event);
        assert_eq!(wake_for(Err(NO_IDENTITY_CODE)), Wake::Folder { log: false });
        let denied = 0x8007_0005_u32 as i32; // E_ACCESSDENIED
        assert_eq!(wake_for(Err(denied)), Wake::Folder { log: true });
    }

    #[test]
    fn the_card_offers_windows_ask_only_with_identity() {
        let (plain, ask) = crate::foxglove::notifications_ui::no_access(false);
        assert!(plain.contains("doesn't let Foxglove"), "{plain}");
        assert_eq!(ask, None, "unpackaged: only Windows' own page");
        let (packaged, ask) = crate::foxglove::notifications_ui::no_access(true);
        assert!(packaged.contains("asks before"), "{packaged}");
        assert_eq!(ask, Some("Allow Foxglove"));
    }
}
