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

/// `start`, refused while this hub serves lab control (asked at each press).
pub fn launcher(paths: HubPaths, start: Launcher) -> Launcher {
    Arc::new(move |app: &str, launch: &str| {
        if hideout_shell::lab_control::enabled(&paths) {
            return Err(LAB_REFUSAL.to_string());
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
        let started = Arc::new(AtomicUsize::new(0));
        let count = started.clone();
        let start: Launcher = Arc::new(move |_, _| {
            count.fetch_add(1, Ordering::Relaxed);
            Ok(())
        });
        // Only this test sets it in this test binary.
        hideout_shell::lab_control::allow(true);
        let refused = launcher(lab.clone(), start.clone())("a.b", "web-ui");
        let own_folder = launcher(own, start.clone())("a.b", "web-ui");
        hideout_shell::lab_control::allow(false);
        assert_eq!(refused, Err(LAB_REFUSAL.to_string()));
        assert_eq!(own_folder, Ok(()), "the user's own hub starts it");
        assert_eq!(launcher(lab, start)("a.b", "web-ui"), Ok(()));
        assert_eq!(started.load(Ordering::Relaxed), 2);
        assert!(LAB_REFUSAL.len() <= 64);
    }
}
