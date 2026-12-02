// SPDX-License-Identifier: MIT
//! The start behind a `launch` button on an app's page (§5.2, §5.8, v1.29): the supervisor's
//! checked start, refused in a hub with lab control, because a click there can come from an
//! outside program.

use std::sync::Arc;

use hideout_shell::paths::HubPaths;

/// Starts the program an app declares under a `[[launch]]` id: `(app, launch)`. `Err` is the
/// line the app shows the user.
pub type Launcher = Arc<dyn Fn(&str, &str) -> Result<(), String> + Send + Sync>;

/// What a hub with lab control answers.
pub const LAB_REFUSAL: &str = "A test copy can't start it. Use your own Hideout.";

/// What a press gets while safe mode holds the app (#1517): nothing starts by itself, and a
/// button the app page shows must not be the way around it.
pub const SAFE_MODE_REFUSAL: &str = "Safe mode is on. Press Start normally in the Apps page.";

/// Whether safe mode holds an app back now, asked at each press.
pub type HeldCheck = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// `start`, refused while this hub serves lab control or safe mode holds the app (asked at
/// each press).
pub fn launcher(paths: HubPaths, held: HeldCheck, start: Launcher) -> Launcher {
    Arc::new(move |app: &str, launch: &str| {
        if hideout_shell::lab_control::enabled(&paths) {
            return Err(LAB_REFUSAL.to_string());
        }
        if held(app) {
            return Err(SAFE_MODE_REFUSAL.to_string());
        }
        start(app, launch)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn lab_control_hub_refuses() {
        let home = std::path::PathBuf::from(r"C:\nowhere\hideout-launch-test");
        let lab = HubPaths::in_folder(&home);
        let own = HubPaths {
            root: home,
            overridden: false,
        };
        let none: HeldCheck = Arc::new(|_| false);
        let started = Arc::new(AtomicUsize::new(0));
        let count = started.clone();
        let start: Launcher = Arc::new(move |_, _| {
            count.fetch_add(1, Ordering::Relaxed);
            Ok(())
        });
        // Only this test sets it in this test binary.
        hideout_shell::lab_control::allow(true);
        let refused = launcher(lab.clone(), none.clone(), start.clone())("a.b", "web-ui");
        let own_folder = launcher(own, none.clone(), start.clone())("a.b", "web-ui");
        hideout_shell::lab_control::allow(false);
        assert_eq!(refused, Err(LAB_REFUSAL.to_string()));
        assert_eq!(own_folder, Ok(()), "the user's own hub starts it");
        assert_eq!(launcher(lab, none, start)("a.b", "web-ui"), Ok(()));
        assert_eq!(started.load(Ordering::Relaxed), 2);
        assert!(LAB_REFUSAL.len() <= 64);
    }

    /// Safe mode holds the app: a press starts nothing and says what to do next. Another app,
    /// or safe mode off, starts as before.
    #[test]
    fn safe_mode_refuses_a_held_app() {
        let paths = HubPaths {
            root: std::path::PathBuf::from(r"C:\nowhere\hideout-launch-held-test"),
            overridden: false,
        };
        let started = Arc::new(AtomicUsize::new(0));
        let count = started.clone();
        let start: Launcher = Arc::new(move |_, _| {
            count.fetch_add(1, Ordering::Relaxed);
            Ok(())
        });
        let held: HeldCheck = Arc::new(|app| app == "a.b");
        let go = launcher(paths, held, start);
        assert_eq!(go("a.b", "web-ui"), Err(SAFE_MODE_REFUSAL.to_string()));
        assert_eq!(started.load(Ordering::Relaxed), 0, "nothing started");
        assert_eq!(go("c.d", "web-ui"), Ok(()));
        assert!(SAFE_MODE_REFUSAL.len() <= 64);
        assert!(SAFE_MODE_REFUSAL.ends_with("Apps page."));
    }
}
