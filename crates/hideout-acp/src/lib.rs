//! The Workbench's ACP client, UI-free (step 3, task A1; plan in
//! `review\workbench\step3-acp-engine-plan.md`).
//!
//! - [`engine`]: an engine is data ([`EngineSpec`], read from `engine.toml`) with every file
//!   pinned by SHA-256.
//! - [`install`]: the install checked against the pins and held open (no write or delete
//!   sharing) for the engine's life; [`Engine::start`] verifies by itself.
//! - [`env`]: the engine's environment, built from nothing: a fixed list of Windows variables,
//!   its own config folder, and the API key or a local route. The key is never an argument.
//! - [`job`]: one kill-on-close Job Object per engine, started suspended, hidden, below normal.
//! - [`pipes`]: the engine's stdout and stderr read with bounded lines.
//! - [`client`] (with `conn`, its connection thread): the ACP v1 connection (the official `agent-client-protocol` crate, major 5,
//!   no `unstable_*` features): initialize, new / resume / load / close, prompt, cancel,
//!   per-session mode state (no prompt outside the safe mode or the user's pick), permission
//!   requests held until answered, expired, or the engine stops (default deny).
//! - [`forget`]: what the engine keeps of a conversation in its own config folder, removed
//!   on delete (the SDK's project key, never a path outside that folder).
//! - [`lifecycle`]: start on send, event-reset idle close, live limit, gaming close.
//! - [`mcp`]: stdio tool servers (project search) named in a session's `mcpServers`.
//! - [`model`]: the neutral thread / turn / item / approval model, read from wire JSON.
//! - [`notes`]: the project's `CLAUDE.md` (else `AGENTS.md`), read by the client as plain
//!   text; the engine loads user settings only, never a project's `.claude`.
//! - [`visible`]: engine text shown as text, hidden characters written out.
//! - [`scenario`]: the script of `hideout-fake-acp`, the fake agent for window-free tests.
//!
//! The engine (Claude Agent) is proprietary and stays across the process boundary, unmodified;
//! nothing here signs in to claude.ai or reads OAuth tokens.

pub mod client;
mod conn;
pub mod engine;
pub mod env;
pub mod forget;
pub mod install;
pub mod job;
pub mod lifecycle;
pub mod mcp;
pub mod model;
pub mod notes;
pub mod pipes;
pub mod scenario;
mod sink;
pub mod visible;

pub use client::{
    CallError, Engine, EngineEvent, EngineInfo, Limits, Opened, StartError, StartSpec, TakenCard,
};
pub use engine::{EngineProblem, EngineSpec, RouteSpec, ROUTE_KEY, ROUTE_LOCAL};
pub use env::{check_api_key, Auth, ChildEnv, KeyProblem, Secret};
pub use install::VerifiedInstall;
pub use lifecycle::{Activity, Admit, Lifecycle};
pub use mcp::{McpProblem, McpServer};
pub use sink::mask_text;

/// The pinned Claude Agent engine's spec, as committed (`engines/claude-agent-acp/engine.toml`).
pub const CLAUDE_AGENT_SPEC: &str = include_str!("../engines/claude-agent-acp/engine.toml");

/// [`CLAUDE_AGENT_SPEC`], read.
pub fn claude_agent() -> EngineSpec {
    EngineSpec::parse(CLAUDE_AGENT_SPEC).expect("the committed engine spec is valid")
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_committed_claude_spec_reads_and_is_not_yet_pinned() {
        let s = super::claude_agent();
        assert_eq!(s.name, "Claude Agent");
        assert_eq!(
            s.env.get("CLAUDE_AGENT_ACP_PROTOCOL").map(String::as_str),
            Some("v1")
        );
        assert_eq!(s.key_var.as_deref(), Some("ANTHROPIC_API_KEY"));
        assert_eq!(s.config_dir_var.as_deref(), Some("CLAUDE_CONFIG_DIR"));
        assert_eq!(
            s.safe_mode.as_deref(),
            Some("default"),
            "never left in auto"
        );
        // S5: the engine's sessions load user settings only, and no project MCP servers.
        assert_eq!(
            s.session_meta,
            serde_json::from_value::<serde_json::Map<String, serde_json::Value>>(
                serde_json::json!({"claudeCode": {"options": {
                    "settingSources": ["user"],
                    "strictMcpConfig": true
                }}})
            )
            .unwrap(),
            "exactly settingSources [\"user\"] and strictMcpConfig, nothing else"
        );
        assert_eq!(s.notes_files, ["CLAUDE.md", "AGENTS.md"]);
        // A0 MUST: a local route offers only its own model and no cost; the key route all.
        let local = &s.routes[super::ROUTE_LOCAL];
        assert_eq!(local.models, ["default"]);
        assert_eq!(local.pin.as_deref(), Some("default"));
        assert!(!local.cost && !local.allows("fable"));
        assert_eq!(local.model_name.as_deref(), Some("description"));
        assert_eq!(local.model_name_drop, ["[1m]"]);
        assert_eq!((s.name.as_str(), s.short()), ("Claude Agent", "Claude"));
        let key = &s.routes[super::ROUTE_KEY];
        assert!(key.cost && key.models.is_empty() && key.pin.is_none());
        let a = s.archive.clone().expect("archive recorded");
        assert_eq!(
            a.sha256,
            "82ea45790c7d20e744714a43a9ca4434c8e8cb6be2bf68cdf71d15a558c60f39"
        );
        assert_eq!(a.size, 230_538_835);
        // No install is checked here: verify() on any folder refuses until On-call records the
        // files (NotPinned), never starts unpinned bytes.
        if s.files.is_empty() {
            let here = std::env::current_exe().unwrap();
            assert_eq!(
                s.verify(here.parent().unwrap()).unwrap_err(),
                super::EngineProblem::NotPinned
            );
        }
    }
}
