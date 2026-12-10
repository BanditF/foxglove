//! MCP servers the client hands the engine with a session (C5, project search).
//!
//! A server is a stdio program the engine starts and talks to itself: the client only names it in
//! the `mcpServers` of `session/new`, `session/resume` and `session/load`. What must hold:
//! - the command is an absolute path, so no search of `PATH` or of the project's folder can pick
//!   another program (the adapter's v2 also requires it);
//! - no variable that looks like a secret is ever given to a tool server (the engine's key and
//!   the route's token stay with the engine);
//! - the token [`FOLDER`] in an argument becomes the session's folder, so one entry serves every
//!   conversation.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// In an argument, replaced by the session's folder.
pub const FOLDER: &str = "{folder}";

/// One stdio MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServer {
    name: String,
    command: PathBuf,
    args: Vec<String>,
    env: Vec<(String, String)>,
}

/// Why a server entry is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpProblem {
    /// The name is empty or has a character other than letters, digits, `-` and `_`.
    Name,
    /// The command is not an absolute path.
    NotAbsolute,
    /// A variable whose name looks like it carries a secret.
    Secret(String),
}

impl std::fmt::Display for McpProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            McpProblem::Name => write!(f, "a tool server's name is letters, digits, - and _"),
            McpProblem::NotAbsolute => {
                write!(f, "a tool server's program must be an absolute path")
            }
            McpProblem::Secret(n) => write!(f, "a tool server never gets {n}"),
        }
    }
}

impl McpServer {
    /// A checked entry.
    pub fn new(
        name: &str,
        command: PathBuf,
        args: Vec<String>,
        env: Vec<(String, String)>,
    ) -> Result<McpServer, McpProblem> {
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(McpProblem::Name);
        }
        if !command.is_absolute() {
            return Err(McpProblem::NotAbsolute);
        }
        if let Some((n, _)) = env.iter().find(|(n, _)| crate::env::is_secret_name(n)) {
            return Err(McpProblem::Secret(n.clone()));
        }
        Ok(McpServer {
            name: name.to_string(),
            command,
            args,
            env,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The server as ACP's `McpServer::Stdio` is written, for a session in `folder`.
    pub fn wire(&self, folder: &Path) -> Value {
        let folder = folder.to_string_lossy();
        json!({
            "name": self.name,
            "command": self.command,
            "args": self.args.iter().map(|a| a.replace(FOLDER, &folder)).collect::<Vec<_>>(),
            "env": self.env.iter().map(|(n, v)| json!({"name": n, "value": v})).collect::<Vec<_>>(),
        })
    }
}

/// The `mcpServers` array for a session in `folder`.
pub fn wire_all(servers: &[McpServer], folder: &Path) -> Value {
    Value::Array(servers.iter().map(|s| s.wire(folder)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abs() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(r"C:\Tools\search.exe")
        } else {
            PathBuf::from("/tools/search")
        }
    }

    #[test]
    fn an_entry_is_checked() {
        assert!(McpServer::new("project-search", abs(), vec![], vec![]).is_ok());
        for bad in ["", "a b", "a/b", "ü"] {
            assert_eq!(
                McpServer::new(bad, abs(), vec![], vec![]).unwrap_err(),
                McpProblem::Name
            );
        }
        for rel in ["search.exe", r".\search.exe", "tools/search"] {
            assert_eq!(
                McpServer::new("s", PathBuf::from(rel), vec![], vec![]).unwrap_err(),
                McpProblem::NotAbsolute,
                "{rel}"
            );
        }
        for secret in ["ANTHROPIC_API_KEY", "MY_TOKEN", "claude_code_oauth_token"] {
            assert!(matches!(
                McpServer::new("s", abs(), vec![], vec![(secret.into(), "x".into())]),
                Err(McpProblem::Secret(_))
            ));
        }
    }

    #[test]
    fn the_wire_form_is_acps_stdio_server_with_the_folder_filled_in() {
        let s = McpServer::new(
            "project-search",
            abs(),
            vec!["search-mcp".into(), "--folder".into(), FOLDER.into()],
            vec![("LANG".into(), "C".into())],
        )
        .unwrap();
        let w = s.wire(Path::new("C:/p"));
        assert_eq!(w["name"], "project-search");
        assert_eq!(w["args"], json!(["search-mcp", "--folder", "C:/p"]));
        assert_eq!(w["env"], json!([{"name": "LANG", "value": "C"}]));
        // The typed ACP request takes it.
        let req = json!({"cwd": "C:/p", "mcpServers": wire_all(&[s], Path::new("C:/p"))});
        let parsed: agent_client_protocol::v1::schema::NewSessionRequest =
            serde_json::from_value(req).unwrap();
        assert_eq!(parsed.mcp_servers.len(), 1);
        assert_eq!(wire_all(&[], Path::new("C:/p")), json!([]));
    }
}
