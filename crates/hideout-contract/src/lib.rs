//! The Hideout module contract (docs/hideout-contract.md): types, parsing and validation only.
//! No hub and no transport live here.
//!
//! - [`module`]: the `module.toml` manifest (§4) and reading a module folder (§4.10 precedence)
//! - [`legacy`]: today's `plugin.toml`/`kit.toml` (§4.10), as `foxglove-plugin-api` always read it
//! - [`permission`]: Foxglove API v1 permissions, kept by the contract (§6.1)
//! - [`path`]: Windows paths compared as text, for the one-run rule among others
//! - [`capability`]: the full §6.1 grammar and the never-list (§6.6)
//! - [`panel`]: the panel schema, `ui.register` trees and their caps (§5)
//! - [`children`]: child pages, the list under a page panel, its ids, caps and words (§5.10, v1.33)
//! - [`frame`]: direct-channel stream frames (§5.4, §8.4)
//! - [`channel`]: the direct channel's wire: pipe names, the nonce frame, framing (§8.4)
//! - [`messages`]: registration and channel handshake messages (§8.8)
//! - [`config`]: `hideout.toml` sources and trust anchors (§13.4, §13.6), and pop-out placement
//!   (`[windows]`, §2.5)
//! - [`release`]: a catalog entry's `min_hub_release` and the page Update Hideout opens (§12.4,
//!   v1.11)
//! - [`error`]: the §15 error ids
//! - [`services`]: the hub's host services, the network broker and the microphone (§8.10, §8.11)
//! - [`lease`]: lease ids, `lease.closed` and the per-caller cap, holders and Resume (§8.5, v1.14 to v1.17)
//!
//! `foxglove-plugin-api` re-exports this crate, so plugins built against it are unchanged.

pub mod capability;
pub mod channel;
pub mod children;
pub mod config;
pub mod error;
pub mod frame;
pub mod lease;
pub mod legacy;
pub mod local_service;
pub mod messages;
pub mod module;
pub mod panel;
pub mod path;
pub mod permission;
pub mod release;
pub mod services;

#[cfg(test)]
#[path = "../../../tests/support/scratch.rs"]
mod scratch;

pub use error::{Error, ErrorId};

/// The exit code of a planned exit (§7.7, #1143 P7): a module that ends itself to be started
/// again (a GPU reset, the updater's manual install) exits with this code (EX_TEMPFAIL). The
/// supervisor reads it from the exit of the process it launched and restarts the module
/// without counting a crash. Nothing a module sends can set it for another module.
pub const PLANNED_EXIT_CODE: i32 = 75;

/// The contract version this crate reads (`hub` in a manifest, §8.7). 1.1 since spec v1.4 (a
/// `file` setting kind and its `filter` key); 1.2 since spec v1.10 (`[limits]`); 1.3 since spec
/// v1.12 (the host services' messages, §8.10, §8.11).
/// 1.4 since spec v1.19 (`hub.show`, section 8.8); 1.5 since spec v1.20 (`facts.demand`);
/// 1.6 since spec v1.29 (`[[launch]]` and the button prop `launch`, section 4.11);
/// 1.7 since spec v1.30 (`label` on `[[launch]]`, the hub-made cold page, section 2.4);
/// 1.8 since spec v1.31 (the button targets `apps` and `panel:<id>`, which an older hub refuses;
/// the new `slider` and `color` props and `secret` on `text_input`, section 5.2);
/// 1.9 since spec v1.32 (the `send` prop of `text_input` and the button target
/// `panel:<id>#<node id>`, section 5.2);
/// 1.10 since spec v1.33 (child pages, section 5.10, the `follow_end` prop and `panel` and `node`
/// on `channel.create`);
/// 1.11 since spec v1.34 (the `split` and `diff` nodes, `pick` on `button`, `report` on `tabs`,
/// `home` on `text_input`, `follow_end` on a split's first pane and `new` on a child group);
/// 1.12 since spec v1.35 (`send` on a one-line `text_input`, `rows` on streamed text, `keys`
/// on `tabs` and the button target `here#<node id>`);
/// 1.13 since spec v1.36 (the `[dev] on` key of `hideout.toml`; nothing a module sends or
/// declares changes);
/// 1.14 since spec v1.37 (`hosted` and `address` on `[[launch]]`, `[[launch]]` in a `service`
/// app file, the `[ribbon] added` and `start_with_hideout` keys of `hideout.toml` and the facts
/// `module.<id>.launch.<entry>`). Spec v1.38 stays 1.14: a row's `action` is ignored by an
/// older hub, which never sends `ui.child.action`, so no app needs to ask for it;
/// 1.15 since spec v1.39 (`[[local_service]]`, the `local.service:<id>` permission and the
/// calls `local.service.start` and `local.service.stop`, section 8.13). Spec v1.40 stays 1.15:
/// the `new` prop of a `button` is ignored by an older hub, which never starts a new page from
/// it, so no app needs to ask for it. Hub 1.15 is not released before #1760. Spec v1.41 stays
/// 1.15 as well: the fact `hub.gaming` is read with no new call, and an app that finds no value
/// reads it as not gaming. Spec v1.42 stays 1.15 as well: no message, manifest key or error id.
/// Spec v1.43 stays 1.15 too: the `indent` prop of a `label` is ignored by an older hub, which draws
/// the line unindented. Spec v1.44 is hub 1.16: the `[[local_service]]` key `stop_with_app` is a
/// manifest key an older hub refuses as unknown, so a manifest that writes it says `hub = "1.16"`
/// and an older hub reads it as needing a newer one. Spec v1.45 stays 1.16: the `repick` prop of a
/// `choice` is ignored by an older hub, which sends no change for a pick of the option shown.
/// Spec v1.46 stays 1.16: the `activity` prop of a `text_input` is ignored by an older hub, which
/// never sends `ui.activity` (a notification an app that does not know it drops). Spec v1.47 is
/// hub 1.17: `stop = "end"` on a `[[local_service]]` is a value an older hub refuses as a bad
/// manifest, so a manifest that writes it says `hub = "1.17"` and an older hub reads it as needing
/// a newer one. Spec v1.48 stays 1.17: `HIDEOUT_DATA_ROOT` is a launch variable an older hub never
/// sets, which a module reads as absent. Spec v1.49 stays 1.17: the `opens` prop of an `image` is
/// ignored by an older hub, which draws the tile as before and opens its picture larger. Spec v1.50 stays 1.17: `hub.gaming.games` is a fact an
/// older hub never publishes (a reader finds no value), the reason `not_gaming` is a token a reader
/// that doesn't know it reads as no reason, and `--gaming` exit 6 is a code every reader treats as
/// "can't tell"; there is no message, manifest key or error id. Spec v1.51 is hub 1.18: `from` on
/// `ui.child.open` for a page `new` button press; an app that relies on it declares `hub = "1.18"`.
/// Spec v1.52 stays 1.18: `module.log` is a notification an older hub drops (a hub-owned name,
/// logged as dropped), so a module that sends it needs nothing newer and keeps its own stderr
/// line. Spec v1.53 stays 1.18: `gap` on a `column` is ignored by an older hub, which draws the
/// usual gap. Spec v1.54 stays 1.18: an older hub ignores `focus_on_show`, and no app may rely
/// on it. Spec v1.55 is hub 1.19: `asks` on a `column` is the mark of a card that asks in a
/// `follow_end` area for a module that declares `hub = "1.19"` or later; for an older `hub` the
/// layout rule stays and `asks` is ignored, so the behaviour depends on the declared version. Spec v1.56 is hub 1.20: `opens: "child:<id>"`
/// on a page `button` opens the app's own child page; an older hub refuses it as `ui.prop`, so an
/// app that uses it declares `hub = "1.20"`.
pub const HUB_VERSION: Version = Version {
    major: 1,
    minor: 20,
};

/// The spec version this crate implements (docs/hideout-contract.md's status line, the test
/// vectors' `index.json` and README). A drift test keeps them equal.
pub const SPEC_VERSION: &str = "1.56";

/// Crash-restart delays in seconds (§7.7, spec v1.1): the last step repeats.
pub const BACKOFF_STEPS_S: &[u64] = &[1, 2, 4, 8, 16, 32, 60];

/// The scope a legacy `foxglove-plugin-root` signs for (§12.3, spec v1.1).
pub const LEGACY_ROOT_SCOPE: &[&str] = &["foxglove.*", "org.foxglove.*"];

/// The family a user-anchored catalog has when it names none (§13.6, spec v1.1).
pub const DEFAULT_USER_CATALOG_FAMILY: &str = "user";

/// A version as `major.minor` (API versions, and the contract's `hub`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u16,
    pub minor: u16,
}

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let (major, minor) = text.split_once('.')?;
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if !digits(major) || !digits(minor) {
            return None;
        }
        Some(Version {
            major: major.parse().ok()?,
            minor: minor.parse().ok()?,
        })
    }

    /// Whether a client built for `self` can talk to an app speaking `app`: same major, and the
    /// app at least as new (minor versions only add).
    pub fn served_by(self, app: Version) -> bool {
        self.major == app.major && self.minor <= app.minor
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// Whether `id` matches a scope `pattern`: `a.*` covers the children of `a` (`a.b`, `a.b.c`),
/// anything else only itself.
pub fn scope_covers(pattern: &str, id: &str) -> bool {
    match pattern.strip_suffix(".*") {
        Some(prefix) => {
            id.len() > prefix.len() + 1
                && id.starts_with(prefix)
                && id.as_bytes()[prefix.len()] == b'.'
        }
        None => pattern == id,
    }
}

/// Whether two scope patterns can both cover one id.
pub fn scopes_overlap(a: &str, b: &str) -> bool {
    let base = |p: &str| p.strip_suffix(".*").map(str::to_string);
    match (base(a), base(b)) {
        (None, None) => a == b,
        (Some(_), None) => scope_covers(a, b),
        (None, Some(_)) => scope_covers(b, a),
        (Some(x), Some(y)) => {
            x == y || x.starts_with(&format!("{y}.")) || y.starts_with(&format!("{x}."))
        }
    }
}

/// The JSON Schema of the contract's wire types, as checked in at `schema/hideout-v1.json`
/// (the repository's `schema/` folder): module declarations, registration and channel messages,
/// the panel tree, and `hideout.toml`. Generated from the types, so it cannot drift from them.
pub fn schema() -> serde_json::Value {
    let types = type_schemas();
    serde_json::json!({
        "hub": HUB_VERSION.to_string(),
        "spec": SPEC_VERSION,
        "icons": panel::ICONS,
        "tones": panel::TONES,
        "scalings": panel::SCALINGS,
        // The page caps of §5.5 (spec v1.8): published here as §5.5 says they are.
        "limits": {
            "nodes": panel::LIMITS.nodes,
            "depth": panel::LIMITS.depth,
            "text_bytes": panel::LIMITS.text_bytes,
            "canvas_shapes": panel::LIMITS.canvas_shapes,
            "table_rows": panel::LIMITS.table_rows,
            "streams": panel::LIMITS.streams,
            "diff_lines": panel::DIFF_LINES,
            "frame_bytes": panel::MAX_FRAME_BYTES,
            "frames_per_s": panel::MAX_STREAM_FPS,
            "message_nesting": panel::MAX_MESSAGE_NESTING,
        },
        "tile_limits": {
            "nodes": panel::TILE_LIMITS.nodes,
            "depth": panel::TILE_LIMITS.depth,
            "text_bytes": panel::TILE_LIMITS.text_bytes,
            "buttons": panel::TILE_BUTTONS,
            "streams": panel::TILE_LIMITS.streams,
        },
        "streams": {
            "nodes": panel::STREAM_NODES,
            "text_bytes": panel::STREAM_TEXT_BYTES,
            "reopen_s": panel::STREAM_REOPEN_S,
        },
        // The network broker's caps (§8.10, spec v1.12).
        "net": {
            "streams_per_connection": services::NET_STREAMS_PER_CONNECTION,
            "streams_per_hub": services::NET_STREAMS_PER_HUB,
            "read_chunk": services::NET_READ_CHUNK,
            "datagram": services::NET_DATAGRAM,
            "timeout_s": services::NET_TIMEOUT_S,
            "open_deadline_s": services::NET_OPEN_DEADLINE_S,
            "backlog_bytes": services::NET_BACKLOG_BYTES,
        },
        "types": types,
    })
}

/// One JSON Schema per wire type, keyed `module.Name`: the `types` table of [`schema`].
fn type_schemas() -> serde_json::Map<String, serde_json::Value> {
    let mut types = serde_json::Map::new();
    macro_rules! add {
        ($($module:ident :: $name:ident),* $(,)?) => {$(
            let mut schema = serde_json::to_value(schemars::schema_for!($module::$name)).unwrap();
            if let Some(object) = schema.as_object_mut() {
                object.remove("$schema");
            }
            types.insert(format!("{}.{}", stringify!($module), stringify!($name)), schema);
        )*};
    }
    add!(
        legacy::Manifest,
        module::PanelDecl,
        module::WindowDecl,
        module::ModuleSetting,
        module::ModuleSettingKind,
        module::ModuleAction,
        module::ModuleLaunch,
        local_service::LocalService,
        module::McpTool,
        module::Pin,
        module::Identity,
        module::Edition,
        module::ResourceLimits,
        panel::Node,
        panel::Panel,
        panel::Register,
        panel::Rejected,
        messages::InitializeModule,
        messages::InitializeTool,
        messages::ModuleRegister,
        messages::RegisterResult,
        messages::ModuleReady,
        messages::ModuleDrain,
        messages::DrainResult,
        messages::UiPatch,
        messages::UiEvent,
        messages::UiAssetPut,
        messages::UiWindowOpen,
        messages::UiBadge,
        messages::UiVisibility,
        messages::UiActivity,
        messages::UiChildren,
        messages::UiChildOpen,
        messages::ChildOpened,
        messages::UiChildSet,
        messages::UiChildAction,
        messages::UiChildGone,
        messages::ActionInvoke,
        messages::SettingsSet,
        messages::HubNotify,
        messages::ModuleLog,
        messages::HubShow,
        messages::FactsDemand,
        messages::ModuleGrants,
        messages::ChannelOpen,
        messages::ChannelOpened,
        messages::ChannelCreate,
        messages::ChannelClosed,
        messages::ModuleIdParams,
        messages::RestartFact,
        messages::Recovery,
        messages::LaunchFact,
        config::Config,
        config::Windows,
        release::HubRelease,
        services::NetKind,
        services::NetOpen,
        services::NetStream,
        services::NetSend,
        services::NetData,
        services::NetAccepted,
        services::NetClosed,
        services::SetMute,
        services::MicState,
        services::AppsWatch,
        services::AppWindows,
        services::LocalServiceAsk,
        services::LocalServiceStatus,
        services::LocalServiceState,
        lease::LeaseClosed,
        lease::LeaseEnd,
        lease::LeaseHolders,
    );
    types
}

/// Bracket nesting a TOML file may have (inline arrays and tables), the same cap as a wire message.
pub const MAX_TOML_NESTING: usize = panel::MAX_MESSAGE_NESTING;

/// Refuses a TOML text nested deeper than [`MAX_TOML_NESTING`] before the (recursive) TOML parser
/// sees it. Counted without recursion; strings and comments are skipped.
pub(crate) fn check_toml_nesting(text: &str) -> Result<(), error::Error> {
    let b = text.as_bytes();
    let (mut i, mut depth) = (0usize, 0usize);
    while i < b.len() {
        match b[i] {
            b'#' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            q @ (b'"' | b'\'') => {
                let multi = b[i..].starts_with(&[q, q, q]);
                i += if multi { 3 } else { 1 };
                while i < b.len() {
                    if q == b'"' && b[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if multi && b[i..].starts_with(&[q, q, q]) {
                        i += 2;
                        break;
                    }
                    if !multi && (b[i] == q || b[i] == b'\n') {
                        break;
                    }
                    i += 1;
                }
            }
            b'[' | b'{' => {
                depth += 1;
                if depth > MAX_TOML_NESTING {
                    return Err(error::Error::new(
                        error::ErrorId::ManifestSyntax,
                        format!("file nests deeper than {MAX_TOML_NESTING}"),
                    ));
                }
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `schema/hideout-v1.json` must match the types. After an intended change, regenerate it with
    /// `UPDATE_SCHEMA=1 cargo test -p hideout-contract` and bump the version as the change needs.
    #[test]
    fn schema_is_current() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schema/hideout-v1.json");
        let generated = serde_json::to_string_pretty(&schema()).unwrap() + "\n";
        if std::env::var_os("UPDATE_SCHEMA").is_some() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &generated).unwrap();
        }
        let checked_in = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert!(
            checked_in == generated,
            "schema/hideout-v1.json is out of date: run UPDATE_SCHEMA=1 cargo test -p hideout-contract"
        );
    }

    /// The spec version is written in four places; they must agree with [`SPEC_VERSION`].
    #[test]
    fn spec_version_agrees() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let read = |p: &str| std::fs::read_to_string(root.join(p)).unwrap();
        let spec = read("docs/hideout-contract.md");
        assert!(
            spec.contains(&format!("contract version **{SPEC_VERSION}**")),
            "docs/hideout-contract.md's status line must say contract version **{SPEC_VERSION}**"
        );
        assert!(
            spec.contains(&format!("- **{SPEC_VERSION}** (")),
            "docs/hideout-contract.md's changelog needs a {SPEC_VERSION} entry"
        );
        let index: serde_json::Value =
            serde_json::from_str(&read("tests/hideout-vectors/index.json")).unwrap();
        assert_eq!(
            index["contract"], SPEC_VERSION,
            "tests/hideout-vectors/index.json"
        );
        assert!(
            read("tests/hideout-vectors/README.md")
                .contains(&format!("Contract version {SPEC_VERSION}.")),
            "tests/hideout-vectors/README.md"
        );
        assert_eq!(schema()["spec"], SPEC_VERSION);
    }

    /// #1826: three statements of the spec that once disagreed with the hub, kept in step.
    #[test]
    fn spec_text_agrees_with_the_hub() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let spec = std::fs::read_to_string(root.join("docs/hideout-contract.md"))
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        // (1) A failed start runs the stop commands only when a start command started (#1820).
        assert!(
            !spec.contains("A failed start runs the stop commands (what"),
            "§8.13: a failed start runs no stop command when not even the first command started"
        );
        assert!(
            spec.contains("runs none when not even the first one started"),
            "§8.13 must say what a failed start with nothing started does"
        );
        // (2) The per-user hub install is in use, not planned.
        assert!(
            !spec.contains("is planned to install per user"),
            "§2.3: the per-user Hideout install is not planned any more"
        );
        // (3) The panel cache is spec only until some crate writes it.
        let needle = ["cache", "panels"].join("\\");
        let mut written = Vec::new();
        let mut dirs = vec![root.join("crates"), root.join("app/src")];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|x| x == "rs")
                    && p.components().any(|c| c.as_os_str() == "src")
                    && std::fs::read_to_string(&p).is_ok_and(|t| {
                        t.contains(&needle) || t.contains(&needle.replace('\\', "/"))
                    })
                {
                    written.push(p);
                }
            }
        }
        assert_eq!(
            !written.is_empty(),
            !spec.contains("(Not yet implemented; spec only.)"),
            "§2.4 says the panel cache is spec only exactly while no crate names its folder \n             (found in {written:?}); change the text and this test together"
        );
    }

    #[test]
    fn scopes() {
        assert!(scope_covers("foxglove.*", "foxglove.art"));
        assert!(!scope_covers("foxglove.*", "foxglove"));
        assert!(!scope_covers("foxglove.*", "foxglovex.art"));
        assert!(scopes_overlap("hideout.*", "hideout.example-lights"));
        assert!(scopes_overlap("foxglove.*", "foxglove.a.*"));
        assert!(!scopes_overlap("example.private.*", "foxglove.*"));
        assert!(!scopes_overlap("vulpes", "vulpes.*"));
    }

    #[test]
    fn versions() {
        assert_eq!(Version::parse("1.20"), Some(HUB_VERSION));
        assert!(Version::parse("1.19").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.18").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.17").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.16").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.15").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.14").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.13").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.12").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.11").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.10").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.9").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.8").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.7").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.6").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.5").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.4").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.3").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.2").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.1").unwrap().served_by(HUB_VERSION));
        assert!(Version::parse("1.0").unwrap().served_by(HUB_VERSION));
        assert_eq!(Version::parse("1.0.0"), None);
        assert_eq!(Version::parse("+1.0"), None);
        assert_eq!(Version::parse("1"), None);
    }
}
