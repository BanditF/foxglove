//! The harness shared by the fake-agent tests: the fake agent copied into its own pinned
//! install folder, started hidden in its own Job Object, bounded waits.
#![allow(dead_code, unused_imports)]

pub use std::collections::BTreeMap;
pub use std::ffi::OsString;
pub use std::path::PathBuf;
pub use std::sync::mpsc;
pub use std::time::Duration;

pub use hideout_acp::engine::FilePin;
pub use hideout_acp::model::{Answer, Approval, Failure, Modes, Thread, ToolKind, TurnEnd, Update};
pub use hideout_acp::scenario::{RpcError, Scenario, Step};
pub use hideout_acp::{
    Auth, CallError, ChildEnv, Engine, EngineEvent, EngineProblem, EngineSpec, Limits, Secret,
    StartError, StartSpec,
};
pub use serde_json::{json, Value};
pub use sha2::{Digest, Sha256};

pub const WAIT: Duration = Duration::from_secs(20);

pub const FAKE: &str = "hideout-fake-acp.exe";

pub fn spec() -> EngineSpec {
    let mut env = BTreeMap::new();
    env.insert("CLAUDE_AGENT_ACP_PROTOCOL".to_string(), "v1".to_string());
    EngineSpec {
        id: "fake".into(),
        name: "Fake".into(),
        version: "0".into(),
        program: "hideout-fake-acp.exe".into(),
        args: vec![],
        env,
        key_var: Some("ANTHROPIC_API_KEY".into()),
        route_var: Some("ANTHROPIC_BASE_URL".into()),
        config_dir_var: Some("CLAUDE_CONFIG_DIR".into()),
        safe_mode: Some("default".into()),
        memory_mib: 512,
        archive: None,
        files: vec![],
        // The committed engine's own: every test opens sessions the way Claude Agent's are.
        session_meta: hideout_acp::claude_agent().session_meta,
        notes_files: hideout_acp::claude_agent().notes_files,
        // The committed engine's routes: a local start is pinned, a key start is not.
        routes: hideout_acp::claude_agent().routes,
        short_name: None,
    }
}

pub fn scratch(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("hideout-acp")
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub struct Run {
    pub engine: Engine,
    pub events: mpsc::Receiver<EngineEvent>,
    pub dir: PathBuf,
}

/// Copies the fake agent into `dir\install` and returns the spec pinned to it.
pub fn install(dir: &std::path::Path) -> (EngineSpec, PathBuf) {
    let folder = dir.join("install");
    std::fs::create_dir_all(&folder).unwrap();
    let bytes = std::fs::read(env!("CARGO_BIN_EXE_hideout-fake-acp")).unwrap();
    std::fs::write(folder.join(FAKE), &bytes).unwrap();
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut spec = spec();
    spec.files = vec![FilePin {
        path: FAKE.into(),
        sha256: digest,
    }];
    (spec, folder)
}

pub struct Opts<'a> {
    pub auth: Auth,
    pub parent: &'a [(&'a str, &'a str)],
    pub limits: Limits,
    pub mcp: Vec<hideout_acp::McpServer>,
}

impl Default for Opts<'_> {
    fn default() -> Self {
        Opts {
            auth: Auth::None,
            parent: &[],
            limits: Limits {
                call: WAIT,
                ..Limits::default()
            },
            mcp: Vec::new(),
        }
    }
}

pub fn try_start(
    name: &str,
    sc: &Scenario,
    opts: Opts<'_>,
    plant: Option<&str>,
) -> (
    Result<Engine, StartError>,
    mpsc::Receiver<EngineEvent>,
    PathBuf,
) {
    let dir = scratch(name);
    let (spec, folder) = install(&dir);
    if let Some(p) = plant {
        std::fs::write(folder.join(p), b"planted").unwrap();
    }
    let path = dir.join("scenario.json");
    std::fs::write(&path, serde_json::to_string(sc).unwrap()).unwrap();
    let parent: BTreeMap<String, String> = opts
        .parent
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let env = ChildEnv::build(&spec, Some(dir.join("config")), opts.auth, |n| {
        // The real Windows variables the child needs to run, plus the test's own parent.
        parent.get(n).map(OsString::from).or_else(|| {
            ["SYSTEMROOT", "PATH", "TEMP", "TMP"]
                .contains(&n)
                .then(|| std::env::var_os(n))
                .flatten()
        })
    })
    .expect("a scratch config folder is allowed");
    let (tx, events) = mpsc::channel();
    let engine = Engine::start(
        StartSpec {
            spec: &spec,
            install: folder,
            extra_args: vec![path.to_string_lossy().into_owned()],
            env,
            cwd: dir.clone(),
            limits: opts.limits,
            client_name: "hideout-acp-tests".into(),
            client_version: "0".into(),
            mcp_servers: opts.mcp.clone(),
        },
        tx,
    );
    (engine, events, dir)
}

pub fn start_opts(name: &str, sc: &Scenario, opts: Opts<'_>) -> Run {
    let (engine, events, dir) = try_start(name, sc, opts, None);
    Run {
        engine: engine.expect("fake agent starts"),
        events,
        dir,
    }
}

pub fn start_with(name: &str, sc: &Scenario, auth: Auth, parent: &[(&str, &str)]) -> Run {
    start_opts(
        name,
        sc,
        Opts {
            auth,
            parent,
            ..Opts::default()
        },
    )
}

pub fn start(name: &str, sc: &Scenario) -> Run {
    start_opts(name, sc, Opts::default())
}

impl Run {
    /// Events until `stop` says so (bounded by WAIT per event).
    pub fn until(&self, mut stop: impl FnMut(&EngineEvent) -> bool) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        loop {
            let e = self
                .events
                .recv_timeout(WAIT)
                .unwrap_or_else(|_| panic!("no event in time; so far {out:?}"));
            let done = stop(&e);
            out.push(e);
            if done {
                return out;
            }
        }
    }

    pub fn until_turn_end(&self) -> (Vec<EngineEvent>, TurnEnd) {
        let ev = self.until(|e| matches!(e, EngineEvent::TurnEnded { .. }));
        let end = match ev.last() {
            Some(EngineEvent::TurnEnded { end, .. }) => end.clone(),
            _ => unreachable!(),
        };
        (ev, end)
    }

    /// A new session and one prompt, folded into a thread.
    pub fn one_turn(&self, text: &str) -> (Thread, TurnEnd) {
        let s = self.engine.new_session(&self.dir).expect("session/new");
        self.engine.prompt(&s.session, text).unwrap();
        let (ev, end) = self.until_turn_end();
        let mut th = Thread::default();
        th.send(text);
        for e in &ev {
            if let EngineEvent::Update { update, .. } = e {
                th.update(&Update::parse(update));
            }
        }
        th.end(end.clone());
        (th, end)
    }
}

pub fn agent_text(ev: &[EngineEvent]) -> String {
    ev.iter()
        .filter_map(|e| match e {
            EngineEvent::Update { update, .. } => match Update::parse(update) {
                Update::AgentText(t) => Some(t),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

pub fn chunk(t: &str) -> Step {
    Step::Update(
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}}),
    )
}

pub fn four_options() -> Value {
    json!([
        {"optionId": "a1", "name": "Allow", "kind": "allow_once"},
        {"optionId": "a2", "name": "Always allow edits in this folder", "kind": "allow_always"},
        {"optionId": "r1", "name": "Reject", "kind": "reject_once"},
        {"optionId": "r2", "name": "Never allow", "kind": "reject_always"}
    ])
}
