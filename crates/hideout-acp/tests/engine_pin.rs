//! The pinned engine (A7): the runtime module passes the contract's own reader, and its pin is
//! the same archive engine.toml records. Reads committed text only; nothing is fetched.

use hideout_contract::module::{Context, Module};

const MODULE: &str = include_str!("../engines/claude-agent-acp/module.toml");

#[test]
fn the_runtime_module_reads_and_matches_the_engine_spec() {
    let m = Module::parse(MODULE, &Context::default()).expect("a valid runtime module.toml");
    let spec = hideout_acp::claude_agent();
    let archive = spec.archive.expect("archive");
    assert_eq!(m.pin.len(), 1);
    assert_eq!(m.pin[0].url, archive.url);
    assert_eq!(m.pin[0].sha256, archive.sha256);
    assert_eq!(m.pin[0].size, Some(archive.size));
    assert_eq!(m.version, spec.version);
}
