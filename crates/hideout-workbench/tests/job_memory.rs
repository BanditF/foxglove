//! The Workbench app's job memory ask (A3 S0). What must hold: the ask is above the hub's 4 GiB
//! default and within its 8 GiB most, so the hub honours it; and once the app's `module.toml`
//! exists (A3 S1), its `[limits] memory_mb` is [`JOB_MEMORY_MB`] and it asks nothing of the CPU.

use hideout_contract::module::{Context, Module, FILE, LIMITS_MEMORY_MB_MIN};
use hideout_workbench::JOB_MEMORY_MB;

/// The hub's default and its most an app may ask, in MiB (hideout-supervisor `Caps::HUB_MAX`
/// and `Caps::MEMORY_ASK_MAX`; that crate is not in this workspace).
const HUB_DEFAULT_MB: u32 = 4096;
const HUB_ASK_MAX_MB: u32 = 8192;

// Checked when this test builds: above the default, within the most, and a size a module can
// run in.
const _: () = assert!(JOB_MEMORY_MB > HUB_DEFAULT_MB && JOB_MEMORY_MB <= HUB_ASK_MAX_MB);
const _: () = assert!(JOB_MEMORY_MB >= LIMITS_MEMORY_MB_MIN);

#[test]
fn the_ask_is_6_gib() {
    assert_eq!(JOB_MEMORY_MB, 6 * 1024);
}

#[test]
fn the_manifest_asks_it_once_it_exists() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        eprintln!(
            "no {} yet (A3 S1 adds it): nothing to compare",
            path.display()
        );
        return;
    };
    let m = Module::parse(&text, &Context::default()).expect("the Workbench's manifest parses");
    let limits = m.limits.expect("the Workbench's manifest has [limits]");
    assert_eq!(limits.memory_mb, Some(JOB_MEMORY_MB));
    assert_eq!(
        limits.cpu_percent, None,
        "the CPU cap stays the hub's default"
    );
}
