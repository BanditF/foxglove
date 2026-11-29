//! Foxglove (#1449): what this build is, said in the program file, the start of the log and the
//! version line.
//!
//! A lab build (the `lab-hooks` feature) is for tests. It is never released. It has the pipe's
//! lab rule (`pipe_run`), which no other build has. It makes no startup entry, Start menu
//! shortcut, package identity or notification identity (`autostart`, `identity`, `notice`),
//! saves no Start with Windows switch and doesn't update itself (`update`). The scripts that
//! give the user's Foxglove back don't start it, and the lab scripts that launch a test app
//! take no other build (`scripts/foxglove_build_mark.py` reads [`BUILD_MARK`] from the file,
//! without running it).
//!
//! The two marker lines are also written in that script; a test beside it keeps them the same.
//! A build without the feature must not carry the `on` line anywhere, so no other code in the
//! app may spell it out.

/// A build with `lab-hooks`.
pub const LAB_BUILD: bool = cfg!(feature = "lab-hooks");

/// This build's marker line.
#[cfg(feature = "lab-hooks")]
pub const BUILD_MARK: &str = "foxglove-build: lab=on";

/// See the `lab-hooks` variant: every other build's line.
#[cfg(not(feature = "lab-hooks"))]
pub const BUILD_MARK: &str = "foxglove-build: lab=off";

/// [`BUILD_MARK`] kept in the program file whatever the optimiser does with the code reading it.
#[used]
static BUILD_MARK_KEPT: &str = BUILD_MARK;

/// What a lab build says at the start of its log.
const LAB_LINE: &str = "Foxglove: lab build: for tests, not for everyday use";

/// Right after the log starts: reads the marker, so the linker keeps it in the program file, and
/// a lab build says what it is.
pub fn start() {
    std::hint::black_box(BUILD_MARK_KEPT);
    if LAB_BUILD {
        eprintln!("{LAB_LINE}");
    }
}

/// The version as the app shows it: "`lead` 0.3.0", and ", lab build" after it in a lab build.
pub fn version_label(lead: &str) -> String {
    label(lead, env!("CARGO_PKG_VERSION"), LAB_BUILD)
}

fn label(lead: &str, version: &str, lab: bool) -> String {
    let kind = if lab { ", lab build" } else { "" };
    format!("{lead} {version}{kind}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_says_which_build_this_is() {
        let state = if cfg!(feature = "lab-hooks") {
            "on"
        } else {
            "off"
        };
        assert_eq!(BUILD_MARK, format!("foxglove-build: lab={state}"));
        assert_eq!(BUILD_MARK_KEPT, BUILD_MARK);
        assert_eq!(LAB_BUILD, cfg!(feature = "lab-hooks"));
    }

    #[test]
    fn the_version_line_names_a_lab_build() {
        assert_eq!(label("Version", "0.3.0", false), "Version 0.3.0");
        assert_eq!(label("Version", "0.3.0", true), "Version 0.3.0, lab build");
        assert_eq!(
            label("Foxglove", "0.3.0", true),
            "Foxglove 0.3.0, lab build"
        );
    }

    #[test]
    fn the_shown_version_is_this_builds() {
        let v = env!("CARGO_PKG_VERSION");
        assert_eq!(
            version_label("Version"),
            label("Version", v, cfg!(feature = "lab-hooks"))
        );
    }
}
