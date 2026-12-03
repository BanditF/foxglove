//! Windows signing out or shutting down (#1650): Foxglove hands the keyboard and lights back as
//! Quit does, within [`quit::SESSION_BUDGET`](super::quit::SESSION_BUDGET), and exits. The window
//! library answers neither session-end message, so Windows used to end the process with
//! everything still held.
//!
//! A hidden top-level window (never shown; message-only windows get no broadcasts) on its own
//! thread sleeps in `GetMessageW`: no timer, no polling. It runs alone and as Hideout's module:
//! the hub sends its modules nothing when the session ends.
//!
//! - `WM_QUERYENDSESSION` only asks: Windows' default answer (yes) and nothing is handed back.
//!   Foxglove asks for no delay and sets no shutdown setting.
//! - `WM_ENDSESSION` with FALSE: the sign-out was cancelled; Foxglove goes on as it was.
//! - `WM_ENDSESSION` with TRUE: the quit, from inside the answer, as Windows may end the process
//!   any time after it. When the session really ends it starts no program (no Wallpaper Engine
//!   command). With `ENDSESSION_CLOSEAPP` (Windows' Restart Manager closing the app, the session
//!   goes on) it is the whole quit.

const END_SESSION: u32 = 0x0016; // WM_ENDSESSION
const CLOSE: u32 = 0x0010; // WM_CLOSE
const CLOSE_APP: isize = 0x1; // ENDSESSION_CLOSEAPP, in WM_ENDSESSION's lParam

/// What is ending.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The Windows session: signing out, shutting down, restarting.
    Session,
    /// Foxglove alone (Windows' Restart Manager).
    App,
}

/// What a message to the watcher's window asks of Foxglove.
#[derive(Debug, PartialEq, Eq)]
enum Heard {
    /// Windows ends it now: hand back and exit.
    Ends(Ending),
    /// The end Windows asked about is off.
    Kept,
    /// A close from outside: the watcher stays (the app's other windows take the quit).
    Stay,
    /// Windows' default handling, which says yes to `WM_QUERYENDSESSION`.
    Default,
}

fn heard(message: u32, wparam: usize, lparam: isize) -> Heard {
    match message {
        END_SESSION if wparam != 0 && lparam & CLOSE_APP != 0 => Heard::Ends(Ending::App),
        END_SESSION if wparam != 0 => Heard::Ends(Ending::Session),
        END_SESSION => Heard::Kept,
        CLOSE => Heard::Stay,
        _ => Heard::Default,
    }
}

/// Acts on one message, with the quit given (tests pass their own). `None`: Windows' default
/// handling; otherwise the window's answer.
fn answer(message: u32, wparam: usize, lparam: isize, quit: impl FnOnce(Ending)) -> Option<isize> {
    match heard(message, wparam, lparam) {
        Heard::Ends(ending) => quit(ending),
        Heard::Kept => eprintln!("Foxglove: Windows kept the session; nothing handed back"),
        Heard::Stay => {}
        Heard::Default => return None,
    }
    Some(0)
}

/// Starts watching for the session's end. Call once.
pub fn start() {
    imp::start();
}

#[cfg(windows)]
mod imp {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, MSG,
        WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    };

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match super::answer(message, wparam.0, lparam.0, |ending| {
            super::super::quit::session_ended(ending)
        }) {
            Some(result) => LRESULT(result),
            // SAFETY: the default handling for this window's other messages.
            None => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }

    pub fn start() {
        super::super::services::spawn_named("session-end", || {
            let class = w!("FoxgloveSessionEnd");
            // SAFETY: window-class and window creation on this thread; the class name is a
            // static string, and the window lives as long as this thread's message loop.
            unsafe {
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(window_proc),
                    lpszClassName: class,
                    ..Default::default()
                };
                if RegisterClassW(&wc) == 0 {
                    eprintln!("Foxglove: can't watch for Windows signing out (no window class)");
                    return;
                }
                // A top-level window, never shown.
                if CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    class,
                    PCWSTR::null(),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    None,
                    None,
                )
                .is_err()
                {
                    eprintln!("Foxglove: can't watch for Windows signing out (no window)");
                    return;
                }
                eprintln!("Foxglove: watching for Windows signing out or shutting down");
                let mut msg = MSG::default();
                // Sleeps here between messages; ends with the process.
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = DispatchMessageW(&msg);
                }
            }
        });
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn start() {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const QUERY_END_SESSION: u32 = 0x0011;

    /// What the window answered, and what it quit for, each time it did.
    fn told_with(message: u32, wparam: usize, lparam: isize) -> (Option<isize>, Vec<Ending>) {
        let quits = RefCell::new(Vec::new());
        let said = answer(message, wparam, lparam, |e| quits.borrow_mut().push(e));
        (said, quits.into_inner())
    }

    fn told(message: u32, wparam: usize) -> (Option<isize>, Vec<Ending>) {
        told_with(message, wparam, 0)
    }

    #[test]
    fn only_a_session_that_really_ends_quits() {
        assert_eq!(told(END_SESSION, 1), (Some(0), vec![Ending::Session]));
        // Any non-zero wParam is TRUE.
        assert_eq!(told(END_SESSION, usize::MAX).1, [Ending::Session]);
    }

    #[test]
    fn only_a_restart_managers_close_leaves_the_session_running() {
        let ending = |lparam| told_with(END_SESSION, 1, lparam).1;
        // Shut down, sign out, forced: the session ends.
        for lparam in [
            0,
            0x4000_0000,
            0x8000_0000u32 as isize,
            0xC000_0000u32 as isize,
        ] {
            assert_eq!(ending(lparam), [Ending::Session], "{lparam:#x}");
        }
        assert_eq!(ending(CLOSE_APP), [Ending::App]);
        assert_eq!(ending(CLOSE_APP | 0x4000_0000), [Ending::App]);
        // Cancelled, whatever the flags say.
        assert!(told_with(END_SESSION, 0, CLOSE_APP).1.is_empty());
    }

    #[test]
    fn the_question_and_a_cancelled_sign_out_leave_foxglove_working() {
        // The question is Windows' to answer (its default is yes): no delay is asked for.
        assert_eq!(told(QUERY_END_SESSION, 0), (None, vec![]));
        assert_eq!(told(QUERY_END_SESSION, 1), (None, vec![]));
        assert_eq!(told(END_SESSION, 0), (Some(0), vec![]), "cancelled");
        // And the next, real end still quits.
        assert_eq!(told(END_SESSION, 1).1.len(), 1);
    }

    #[test]
    fn a_close_leaves_the_watcher_and_other_messages_are_windows_own() {
        assert_eq!(told(CLOSE, 0), (Some(0), vec![]));
        assert_eq!(told(0x0001, 0), (None, vec![])); // WM_CREATE
        assert_eq!(told(0x0081, 0), (None, vec![])); // WM_NCCREATE: refusing it refuses the window
    }

    #[cfg(windows)]
    #[test]
    fn the_message_numbers_are_windows_own() {
        use windows::Win32::UI::WindowsAndMessaging::{
            ENDSESSION_CLOSEAPP, WM_CLOSE, WM_ENDSESSION, WM_QUERYENDSESSION,
        };
        assert_eq!(CLOSE_APP, ENDSESSION_CLOSEAPP as isize);
        assert_eq!(END_SESSION, WM_ENDSESSION);
        assert_eq!(CLOSE, WM_CLOSE);
        assert_eq!(QUERY_END_SESSION, WM_QUERYENDSESSION);
    }
}
