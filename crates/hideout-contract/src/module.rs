//! `module.toml` (spec §4), the legacy mapping (§4.10) and reading a module folder.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::capability::{pattern_ok, Capability};
use crate::error::{fail, Error, ErrorId};
use crate::legacy::{ActionDecl, SecretDecl, SettingDecl, SettingKind, RESERVED_SECRET_NAME};
use crate::{legacy, Version, HUB_VERSION};

/// The `hub` a legacy manifest reads as (§4.10).
pub const LEGACY_HUB: &str = "1.0";

/// The `hub` minor that brought `kind = "file"` settings (spec v1.4).
const HUB_1_1: Version = Version { major: 1, minor: 1 };
const HUB_1_2: Version = Version { major: 1, minor: 2 };
const HUB_1_6: Version = Version { major: 1, minor: 6 };
const HUB_1_7: Version = Version { major: 1, minor: 7 };
const HUB_1_14: Version = Version {
    major: 1,
    minor: 14,
};
const HUB_1_15: Version = Version {
    major: 1,
    minor: 15,
};
const HUB_1_16: Version = Version {
    major: 1,
    minor: 16,
};
const HUB_1_17: Version = Version {
    major: 1,
    minor: 17,
};
/// The `hub` minor from which a card that asks in a `follow_end` area is the `column` with
/// `asks: true` (spec v1.55, §5.2); for an older `hub` the layout rule stays.
pub const HUB_1_19: Version = Version {
    major: 1,
    minor: 19,
};

/// The longest `[[launch]]` `label`, in characters (§4.11, spec v1.30).
pub const LAUNCH_LABEL_MAX_CHARS: usize = 32;

/// The longest `[[launch]]` `address`, in bytes (§4.11, spec v1.37).
pub const LAUNCH_ADDRESS_MAX_BYTES: usize = 200;

/// The smallest `limits.memory_mb` a manifest may ask for (§4.2 v1.10): below it no module
/// process starts.
pub const LIMITS_MEMORY_MB_MIN: u32 = 16;
/// The largest `limits.memory_mb` a manifest may write (1 TiB); the hub refuses an ask over
/// its own most and keeps its default (§7.7, v1.38 clarification).
pub const LIMITS_MEMORY_MB_MAX: u32 = 1 << 20;

/// `[limits]` (§4.2, §7.7, spec v1.10, `hub = "1.2"`): what the module's Job Object may use.
/// An absent value is the hub's default; memory may ask up to the hub's most, CPU is clamped.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct ResourceLimits {
    /// All the module's processes together, in MiB (16 to 1,048,576).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mb: Option<u32>,
    /// A hard CPU cap in percent of the whole machine (1 to 100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_percent: Option<u32>,
}

/// The manifest file of a module.
pub const FILE: &str = "module.toml";
/// Manifest files a reader looks for, in order (§4.10).
pub const FILES: &[&str] = &["module.toml", "plugin.toml", "kit.toml"];

/// Reserved first labels and the family each one needs (§4.3). `arete` is `vulpes`; `thicket`
/// is the same app under its new name, and both ids are read while the move lasts.
const RESERVED: &[(&str, Family)] = &[
    ("hideout", Family::Hideout),
    ("foxglove", Family::Foxglove),
    ("vulpes", Family::Vulpes),
    ("thicket", Family::Vulpes),
    ("arete", Family::Vulpes),
    ("digitalis", Family::Digitalis),
];

const CONTENT_TYPES: &[&str] = &[
    "board-profile",
    "art-pack",
    "lighting-preset",
    "lighting-catalog",
    "wallpaper-manifest",
    "agent-pack",
    "style-pack",
    "eval-pack",
    "template-pack",
    "edition",
];

/// Longest hold an MCP write tool may declare (§9).
pub const MCP_TTL_MAX_S: u64 = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Service,
    Runtime,
    Content,
    Firmware,
    Adopted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Family {
    Hideout,
    Foxglove,
    Vulpes,
    Digitalis,
    ThirdParty,
}

impl Family {
    /// Reads a family name, taking `arete` as `vulpes` (§4.3).
    pub fn parse(s: &str) -> Option<Family> {
        Some(match s {
            "hideout" => Family::Hideout,
            "foxglove" => Family::Foxglove,
            "vulpes" | "arete" => Family::Vulpes,
            "digitalis" => Family::Digitalis,
            "third-party" => Family::ThirdParty,
            _ => return None,
        })
    }

    pub fn first_party(self) -> bool {
        self != Family::ThirdParty
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    Public,
    Private,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Pipe,
    Stdio,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Swap {
    Overlap,
    Handover,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DataPolicy {
    Keep,
    Remove,
    Ask,
}

/// A panel slot (§5.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Slot {
    Page,
    Tile,
    Status,
    Settings,
    Action,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PanelDecl {
    pub id: String,
    pub slot: Slot,
    pub title: String,
    pub icon: String,
    #[serde(default)]
    pub when: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WindowDecl {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub when: Option<String>,
}

/// A `[[settings]]` kind: plugin.toml's three, plus `file` (spec v1.4, `hub = "1.1"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ModuleSettingKind {
    Bool,
    Int,
    Text,
    /// A path the user picks with the hub's Choose file button (a native picker); the value is
    /// the path as a string, `""` for none.
    File,
}

/// `[[settings]]`: as plugin.toml, plus `when`, and (spec v1.4) `kind = "file"` with `filter`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModuleSetting {
    /// What the module reads (`focus-minutes`).
    pub name: String,
    /// For the settings form (`Focus minutes`).
    pub label: String,
    pub kind: ModuleSettingKind,
    /// The value until the user changes it; its type must match `kind` (a string for `file`).
    pub default: serde_json::Value,
    /// For `int`: the range the form allows.
    #[serde(default)]
    pub min: Option<i64>,
    #[serde(default)]
    pub max: Option<i64>,
    /// For `file` only: the file names the picker offers, as `*`/`?` patterns joined by `;`
    /// (`ExampleSDK*.dll`). No path separators (spec v1.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    #[serde(default)]
    pub when: Option<String>,
}

impl ModuleSetting {
    /// A legacy setting, as a module setting with no `when`.
    pub fn from_decl(decl: SettingDecl) -> ModuleSetting {
        ModuleSetting {
            kind: match decl.kind {
                SettingKind::Bool => ModuleSettingKind::Bool,
                SettingKind::Int => ModuleSettingKind::Int,
                SettingKind::Text => ModuleSettingKind::Text,
            },
            name: decl.name,
            label: decl.label,
            default: decl.default,
            min: decl.min,
            max: decl.max,
            filter: None,
            when: None,
        }
    }

    /// The plugin.toml shape of this setting: a `file` setting is a `text` one there (its value
    /// is the path).
    pub fn decl(&self) -> SettingDecl {
        SettingDecl {
            name: self.name.clone(),
            label: self.label.clone(),
            kind: match self.kind {
                ModuleSettingKind::Bool => SettingKind::Bool,
                ModuleSettingKind::Int => SettingKind::Int,
                ModuleSettingKind::Text | ModuleSettingKind::File => SettingKind::Text,
            },
            default: self.default.clone(),
            min: self.min,
            max: self.max,
        }
    }

    /// `value` as this setting takes it (an int clamped to its range), or `None` if it's the
    /// wrong type.
    pub fn accept(&self, value: &serde_json::Value) -> Option<serde_json::Value> {
        self.decl().accept(value)
    }
}

/// A `file` setting's `filter` (spec v1.4): 1 to 128 characters, patterns joined by `;`, each a
/// file name with `*` and `?` wildcards and no path separators, drive colons, quotes or `<>|`.
pub fn filter_ok(filter: &str) -> bool {
    !filter.is_empty()
        && filter.len() <= 128
        && filter.split(';').all(|p| {
            !p.trim().is_empty() && !p.chars().any(|c| c.is_control() || "/\\:<>|\"".contains(c))
        })
}

/// `[[actions]]`: as plugin.toml, plus `when`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ModuleAction {
    #[serde(flatten)]
    pub decl: ActionDecl,
    #[serde(default)]
    pub when: Option<String>,
    /// One plain line shown with the action's button after the first run ("Press a layer key
    /// to see the layer overlay."). Optional: apps that declare none show none.
    #[serde(default)]
    pub hint: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum McpAccess {
    Read,
    Write,
}

/// `[[mcp.tools]]` (§9).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    pub method: String,
    pub access: McpAccess,
    #[serde(default)]
    pub ttl_max_s: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Unpack {
    Zip,
    None,
}

/// `[[pin]]` (§4.8).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default = "Pin::default_unpack")]
    pub unpack: Unpack,
    #[serde(default = "Pin::default_strip_top")]
    pub strip_top: bool,
}

impl Pin {
    fn default_unpack() -> Unpack {
        Unpack::Zip
    }
    fn default_strip_top() -> bool {
        true
    }
}

/// `[identity]` (§4.8).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub application: String,
}

/// `[edition]` (§4.9).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Edition {
    pub family: String,
    pub modules: Vec<String>,
}

/// `[[launch]]` (§4.11, spec v1.29, `hub = "1.6"`): a program the app declares, which only the
/// user's press on the app's page starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModuleLaunch {
    pub id: String,
    /// The program, then its fixed arguments.
    pub run: Vec<String>,
    /// The words on the button that starts it (spec v1.30, `hub = "1.7"`): plain text, at most
    /// [`LAUNCH_LABEL_MAX_CHARS`] characters, untrusted. Absent: "Start <app name>".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Hideout keeps the program for the app: the user can stop and restart it, read what it
    /// says and let it start with Hideout (spec v1.37, `hub = "1.14"`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hosted: bool,
    /// Where a `hosted` program serves its page on this PC (spec v1.37, `hub = "1.14"`), as
    /// [`LaunchAddress::parse`] takes it. Untrusted: shown and opened only as rebuilt from its
    /// parts ([`ModuleLaunch::loopback`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
}

impl ModuleLaunch {
    /// The `address` of a `hosted` entry, as its parts.
    pub fn loopback(&self) -> Option<LaunchAddress> {
        self.address
            .as_deref()
            .filter(|_| self.hosted)
            .and_then(LaunchAddress::parse)
    }
}

/// The three ways a `[[launch]]` `address` may name this PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopbackHost {
    /// `127.0.0.1`
    Ipv4,
    /// `localhost`
    Localhost,
    /// `[::1]`
    Ipv6,
}

impl LoopbackHost {
    pub const ALL: [LoopbackHost; 3] = [Self::Ipv4, Self::Localhost, Self::Ipv6];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ipv4 => "127.0.0.1",
            Self::Localhost => "localhost",
            Self::Ipv6 => "[::1]",
        }
    }
}

/// A `[[launch]]` `address` as its parts. Its `Display` is the only text a reader shows or
/// opens: `http://`, one of [`LoopbackHost`], a port of 1024 or more, and a plain path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchAddress {
    host: LoopbackHost,
    port: u16,
    path: String,
}

impl LaunchAddress {
    /// `http://<this PC>:<port>/<path>`, spelled exactly so, at most
    /// [`LAUNCH_ADDRESS_MAX_BYTES`] bytes. The port is 1024 to 65535 in digits with no leading
    /// zero; the path starts with one `/` and is ASCII letters, digits and `/-._~?=&#`.
    /// Anything else is `None`.
    pub fn parse(text: &str) -> Option<LaunchAddress> {
        if text.len() > LAUNCH_ADDRESS_MAX_BYTES {
            return None;
        }
        let rest = text.strip_prefix("http://")?;
        let (host, rest) = LoopbackHost::ALL
            .into_iter()
            .find_map(|h| Some((h, rest.strip_prefix(h.as_str())?.strip_prefix(':')?)))?;
        let (port, path) = rest.split_at(rest.find('/')?);
        if port.is_empty() || port.starts_with('0') || !port.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let port: u16 = port.parse().ok().filter(|p| *p >= 1024)?;
        let plain = |b: u8| b.is_ascii_alphanumeric() || b"/-._~?=&#".contains(&b);
        // A path starting `//` would name another host if it were ever joined to a base URL.
        (!path.starts_with("//") && path.bytes().all(plain)).then(|| LaunchAddress {
            host,
            port,
            path: path.to_string(),
        })
    }

    pub fn host(&self) -> LoopbackHost {
        self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Starts with `/`.
    pub fn path(&self) -> &str {
        &self.path
    }
}

impl std::fmt::Display for LaunchAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "http://{}:{}{}",
            self.host.as_str(),
            self.port,
            self.path
        )
    }
}

/// Whether `id` can be the id of a `[[launch]]` entry.
pub fn launch_id_ok(id: &str) -> bool {
    item_id_ok(id)
}

/// A read manifest, after defaults, the `arete` alias and the legacy mapping.
#[derive(Clone, Debug, PartialEq)]
pub struct Module {
    pub id: String,
    pub name: String,
    pub version: String,
    pub kind: Kind,
    pub family: Family,
    pub hub: String,
    pub visibility: Visibility,
    pub description: String,
    /// Method family to `MAJOR.MINOR`, with `arete` written as `vulpes`.
    pub api: BTreeMap<String, String>,
    pub requires: Vec<String>,
    pub enriches: Vec<String>,
    pub run: Option<Vec<String>>,
    pub transport: Transport,
    pub swap: Swap,
    pub provides: Vec<String>,
    pub permissions: Vec<Capability>,
    pub activation_on: Vec<String>,
    /// `[limits]` (spec v1.10); `None` when the manifest has none.
    pub limits: Option<ResourceLimits>,
    pub lifecycle_data: DataPolicy,
    pub identity: Option<Identity>,
    pub panels: Vec<PanelDecl>,
    pub windows: Vec<WindowDecl>,
    pub settings: Vec<ModuleSetting>,
    pub actions: Vec<ModuleAction>,
    /// `[[launch]]` (spec v1.29).
    pub launches: Vec<ModuleLaunch>,
    /// `[[local_service]]` (spec v1.39): programs the hub starts for the app when asked.
    pub local_services: Vec<crate::local_service::LocalService>,
    pub secrets: Vec<SecretDecl>,
    pub mcp_tools: Vec<McpTool>,
    pub pin: Vec<Pin>,
    pub edition: Option<Edition>,
    /// The file it came from was a legacy `plugin.toml` or `kit.toml`.
    pub legacy: bool,
}

/// What a reader is told besides the file.
#[derive(Clone, Debug, Default)]
pub struct Context {
    /// Ids known to be private modules (for `requires`, §13.2).
    pub private_ids: Vec<String>,
    /// The file is an app file the user is adding from a folder on this PC (§3, spec v1.37):
    /// only then may a `service` file declare `[[launch]]`. Off for every other read, an
    /// installed or a catalog module's file above all.
    pub app_file: bool,
}

impl Context {
    /// The context of an app file the user is adding from a folder.
    pub fn app_file() -> Context {
        Context {
            app_file: true,
            ..Context::default()
        }
    }
}

/// Keys allowed at each table path; arrays of tables use their element's path.
const SCHEMA: &[(&str, &[&str])] = &[
    (
        "",
        &[
            "id",
            "name",
            "version",
            "kind",
            "family",
            "hub",
            "visibility",
            "description",
            "api",
            "requires",
            "enriches",
            "run",
            "transport",
            "swap",
            "provides",
            "permissions",
            "activation",
            "limits",
            "lifecycle",
            "identity",
            "ui",
            "settings",
            "actions",
            "launch",
            "local_service",
            "secrets",
            "mcp",
            "pin",
            "edition",
        ],
    ),
    ("activation", &["on"]),
    ("limits", &["memory_mb", "cpu_percent"]),
    ("lifecycle", &["data"]),
    ("identity", &["application"]),
    ("ui", &["panels", "windows"]),
    ("ui.panels", &["id", "slot", "title", "icon", "when"]),
    ("ui.windows", &["id", "title", "when"]),
    (
        "settings",
        &[
            "name", "label", "kind", "default", "min", "max", "filter", "when",
        ],
    ),
    ("actions", &["id", "name", "when", "hint"]),
    ("launch", &["id", "run", "label", "hosted", "address"]),
    (
        "local_service",
        &[
            "id",
            "name",
            "start",
            "stop",
            "health",
            "start_s",
            "stop_s",
            "stop_with_app",
        ],
    ),
    ("secrets", &["name", "label"]),
    ("mcp", &["tools"]),
    (
        "mcp.tools",
        &["name", "description", "method", "access", "ttl_max_s"],
    ),
    ("pin", &["url", "sha256", "size", "unpack", "strip_top"]),
    ("edition", &["family", "modules"]),
];

const LEGACY_SCHEMA: &[(&str, &[&str])] = &[
    (
        "",
        &[
            "id",
            "name",
            "version",
            "api",
            "run",
            "permissions",
            "provides",
            "description",
            "actions",
            "secrets",
            "settings",
        ],
    ),
    ("actions", &["id", "name"]),
    ("secrets", &["name", "label"]),
    (
        "settings",
        &["name", "label", "kind", "default", "min", "max"],
    ),
];

fn check_keys(table: &toml::Table, path: &str, schema: &[(&str, &[&str])]) -> Result<(), Error> {
    let Some((_, allowed)) = schema.iter().find(|(p, _)| *p == path) else {
        return Ok(());
    };
    for (key, value) in table {
        let full = if path.is_empty() {
            key.clone()
        } else {
            format!("{path}.{key}")
        };
        if !allowed.contains(&key.as_str()) {
            return fail(ErrorId::ManifestUnknownKey, format!("unknown key {full}"));
        }
        match value {
            toml::Value::Table(t) => check_keys(t, &full, schema)?,
            toml::Value::Array(items) => {
                for item in items {
                    if let toml::Value::Table(t) = item {
                        check_keys(t, &full, schema)?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn parse_table(text: &str) -> Result<toml::Table, Error> {
    crate::check_toml_nesting(text)?;
    text.parse::<toml::Table>()
        .map_err(|e| Error::new(ErrorId::ManifestSyntax, e.to_string()))
}

/// Deserializes a part of the file; a failure is reported as `id`.
fn part<T: DeserializeOwned>(value: toml::Value, id: ErrorId) -> Result<T, Error> {
    value
        .try_into()
        .map_err(|e: toml::de::Error| Error::new(id, e.to_string()))
}

#[derive(Deserialize)]
struct Raw {
    id: String,
    name: String,
    version: String,
    kind: String,
    family: String,
    hub: String,
    #[serde(default)]
    visibility: Option<String>,
    #[serde(default)]
    description: String,
    #[serde(default)]
    api: Option<toml::Value>,
    #[serde(default)]
    requires: Vec<String>,
    #[serde(default)]
    enriches: Vec<String>,
    #[serde(default)]
    run: Option<Vec<String>>,
    #[serde(default)]
    transport: Option<Transport>,
    #[serde(default)]
    swap: Option<Swap>,
    #[serde(default)]
    provides: Vec<String>,
    #[serde(default)]
    permissions: Vec<String>,
    #[serde(default)]
    activation: Option<RawActivation>,
    #[serde(default)]
    limits: Option<toml::Value>,
    #[serde(default)]
    lifecycle: Option<RawLifecycle>,
    #[serde(default)]
    identity: Option<Identity>,
    #[serde(default)]
    ui: Option<RawUi>,
    #[serde(default)]
    settings: Vec<toml::Value>,
    #[serde(default)]
    actions: Vec<toml::Value>,
    #[serde(default)]
    launch: Vec<toml::Value>,
    #[serde(default)]
    local_service: Vec<toml::Value>,
    #[serde(default)]
    secrets: Vec<SecretDecl>,
    #[serde(default)]
    mcp: Option<RawMcp>,
    #[serde(default)]
    pin: Vec<toml::Value>,
    #[serde(default)]
    edition: Option<Edition>,
}

#[derive(Deserialize)]
struct RawActivation {
    #[serde(default)]
    on: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct RawLifecycle {
    #[serde(default)]
    data: Option<DataPolicy>,
}

#[derive(Deserialize)]
struct RawUi {
    #[serde(default)]
    panels: Vec<toml::Value>,
    #[serde(default)]
    windows: Vec<toml::Value>,
}

#[derive(Deserialize)]
struct RawMcp {
    #[serde(default)]
    tools: Vec<toml::Value>,
}

/// `[a-z0-9][a-z0-9_-]*`
fn label_ok(l: &str) -> bool {
    let mut chars = l.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// An id's grammar (§4.3): labels joined by `.`, at most 128 characters.
pub fn id_grammar_ok(id: &str) -> bool {
    id.len() <= 128 && id.split('.').all(label_ok)
}

/// Readers accept `arete` as an alias of `vulpes` in ids and write `vulpes` (§4.3).
pub fn write_vulpes(id: &str) -> String {
    match id.strip_prefix("arete") {
        Some(rest) if rest.is_empty() || rest.starts_with('.') => format!("vulpes{rest}"),
        _ => id.to_string(),
    }
}

/// The id an app held before it was renamed, for the one-time move of its record: `thicket`
/// was `vulpes`. Readers keep accepting both; nothing here rewrites an id.
pub fn earlier_id(id: &str) -> Option<&'static str> {
    (id == "thicket").then_some("vulpes")
}

/// `a-z`, `0-9`, `-`: ids of contributions and names of settings.
pub(crate) fn item_id_ok(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn reserved_family(id: &str) -> Option<Family> {
    let first = id.split('.').next().unwrap_or_default();
    RESERVED.iter().find(|(l, _)| *l == first).map(|(_, f)| *f)
}

/// SemVer `MAJOR.MINOR.PATCH`, optional `-prerelease`, no `+build` (§4.2).
pub fn semver_ok(v: &str) -> bool {
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (v, None),
    };
    let num = |s: &str| {
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0'))
    };
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|p| num(p))
        && pre.is_none_or(|p| {
            p.split('.')
                .all(|i| !i.is_empty() && i.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        })
}

/// The fact prefixes of the app watch (§4.6): `apps.seen.<name>` (spec v1.4) and
/// `apps.running.<name>` (spec v1.7). Each names one app by its [`app_label`].
pub const APP_FACTS: [&str; 2] = ["apps.seen.", "apps.running."];

/// An app's label in the app facts (§4.6): the exe name without `.exe`, lowercased, with any
/// character outside `[a-z0-9_-]` turned into `-` (`Example-App.exe` is `example-app`,
/// `tool64.exe` is `tool64`). `None` for an empty name.
pub fn app_label(exe: &str) -> Option<String> {
    let lower = exe.trim().to_ascii_lowercase();
    let name = lower.strip_suffix(".exe").unwrap_or(&lower);
    let label: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    (!label.is_empty()).then_some(label)
}

/// The app a fact key or `when` clause names, when it is an app fact (`apps.seen.example-app`,
/// `!apps.running.tool64`): its label.
pub fn app_fact_label(key: &str) -> Option<&str> {
    let key = key.strip_prefix('!').unwrap_or(key);
    APP_FACTS
        .iter()
        .find_map(|p| key.strip_prefix(p))
        .filter(|l| !l.is_empty() && !l.contains('.'))
}

impl Module {
    /// The apps this manifest asks the app watch about (§4.6, v1.7), by [`app_label`]: those
    /// its `when` clauses name, its `enriches`, its `app:<name>.exe` activation events and its
    /// `apps.watch:<name>.exe` permissions. The hub watches only these.
    pub fn watched_apps(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let whens = self
            .panels
            .iter()
            .map(|p| p.when.as_ref())
            .chain(self.windows.iter().map(|w| w.when.as_ref()))
            .chain(self.settings.iter().map(|s| s.when.as_ref()))
            .chain(self.actions.iter().map(|a| a.when.as_ref()))
            .flatten();
        out.extend(whens.filter_map(|w| app_fact_label(w)).map(String::from));
        let exes = self
            .enriches
            .iter()
            .map(String::as_str)
            .chain(
                self.activation_on
                    .iter()
                    .filter_map(|e| e.strip_prefix("app:")),
            )
            .chain(self.permissions.iter().filter_map(|c| match c {
                Capability::Kept(crate::permission::Permission::AppsWatch(exe)) => {
                    Some(exe.as_str())
                }
                _ => None,
            }));
        out.extend(exes.filter_map(app_label));
        out
    }

    /// A permission's line for the permission dialog (§6.4): [`Permission::describe`], with an
    /// app watch's app spelled as this manifest spells it in `name`, `enriches` or an `app:`
    /// activation event (`apps.watch:exampleapp.exe` with `enriches = ["ExampleApp.exe"]` gives
    /// "see whether ExampleApp is running", #991).
    ///
    /// [`Permission::describe`]: crate::permission::Permission::describe
    pub fn describe_permission(&self, p: &crate::permission::Permission) -> String {
        let names: Vec<&str> = self
            .enriches
            .iter()
            .map(String::as_str)
            .chain(
                self.activation_on
                    .iter()
                    .filter_map(|e| e.strip_prefix("app:")),
            )
            .chain(self.name.split_whitespace())
            .collect();
        // A local service reads with the name its `[[local_service]]` gives it (spec v1.39).
        if let crate::permission::Permission::LocalService(id) = p {
            if let Some(s) = self.local_services.iter().find(|s| &s.id == id) {
                return crate::permission::local_service_words(
                    &s.name,
                    &crate::local_service::program_files(s),
                    &self.name,
                    s.stop.ends_process(),
                );
            }
        }
        p.describe_spelled(&names)
    }

    /// [`Module::describe_permission`] with an app watch's app called by its friendly name when
    /// `program` finds one for its exe name (`obs64` gives "OBS Studio" from the exe's version
    /// info, #991); otherwise the manifest's spelling, then the bare exe name. The hub passes
    /// `hideout_appwatch::program_name`.
    pub fn describe_permission_named(
        &self,
        p: &crate::permission::Permission,
        program: impl Fn(&str) -> Option<String>,
    ) -> String {
        match p.watched_app().and_then(program) {
            Some(name) => p.describe_with_program(&[], Some(&name)),
            None => self.describe_permission(p),
        }
    }
}

/// One `when` clause: a fact name, optionally prefixed by `!` (§4.6). An `apps.seen.<name>`
/// fact (spec v1.4) or an `apps.running.<name>` fact (v1.7) names one app: a single lowercase
/// label, the exe name without `.exe`.
pub fn when_ok(w: &str) -> bool {
    let name = w.strip_prefix('!').unwrap_or(w);
    let grammar = !name.is_empty()
        && name.split('.').all(|l| {
            !l.is_empty()
                && l.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        });
    grammar
        && APP_FACTS
            .iter()
            .find_map(|p| name.strip_prefix(p))
            .is_none_or(|app| {
                !app.contains('.')
                    && app.chars().all(|c| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-'
                    })
            })
}

/// `<name>.exe`
fn exe_ok(s: &str) -> bool {
    s.strip_suffix(".exe").is_some_and(|n| {
        !n.is_empty()
            && n.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._- ".contains(c))
    })
}

/// One `activation.on` entry (§4.6).
pub fn activation_ok(e: &str) -> bool {
    match e.split_once(':') {
        None => matches!(e, "enable" | "open" | "call"),
        Some(("fact", p)) => pattern_ok(p),
        Some(("app", exe)) => exe_ok(exe),
        Some(("device", class)) => !class.is_empty() && class.split('.').all(label_ok),
        _ => false,
    }
}

/// The fact pattern an `activation.on` entry waits for (§4.6, v1.10): `fact:<pattern>` as
/// written, `app:<name>.exe` as the app watch's `apps.running.<label>` ([`app_label`]), and
/// `device:<class>` as `devices.present.<class>`. `None` for `enable`, `open` and `call`, and for
/// an entry [`activation_ok`] refuses.
pub fn activation_fact(e: &str) -> Option<String> {
    if !activation_ok(e) {
        return None;
    }
    match e.split_once(':')? {
        ("fact", p) => Some(p.to_string()),
        ("app", exe) => app_label(exe).map(|l| format!("apps.running.{l}")),
        ("device", class) => Some(format!("devices.present.{class}")),
        _ => None,
    }
}

/// Whether a fact's value starts a module waiting for it (§4.6, v1.10): the `when` rule, set
/// and not `false`, `null`, `0` or `""`.
pub fn fact_true(v: &serde_json::Value) -> bool {
    use serde_json::Value;
    match v {
        Value::Null | Value::Bool(false) => false,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// One `requires` entry (§4.4); returns the required id.
pub fn requires_id(entry: &str) -> Option<&str> {
    let (id, version) = match entry.split_once(">=") {
        Some((id, v)) => (id, Some(v)),
        None => (entry, None),
    };
    let version_ok = version.is_none_or(|v| {
        let parts: Vec<&str> = v.split('.').collect();
        (1..=3).contains(&parts.len())
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    });
    (id_grammar_ok(id) && version_ok).then_some(id)
}

/// A `run[0]` that stays inside the folder: only normal names or `.`.
fn stays_inside(program: &str) -> bool {
    !program.is_empty()
        && !program.starts_with(['/', '\\'])
        && !program.contains(':')
        && program
            .split(['/', '\\'])
            .all(|c| c != ".." && !c.is_empty())
}

/// An absolute Windows path (`C:\...`, `C:/...` or `\\server\...`), however the reader runs.
fn absolute(program: &str) -> bool {
    let b = program.as_bytes();
    (b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\'))
        || program.starts_with("\\\\")
        || Path::new(program).is_absolute()
}

/// Whether two `run[0]` spellings name the same file as written: `/` and `\\` alike, ASCII
/// case aside.
fn same_program(a: &str, b: &str) -> bool {
    a.replace('/', "\\")
        .eq_ignore_ascii_case(&b.replace('/', "\\"))
}

/// The `[[launch]]` rules (§4.11): an adopted app (or a `service` app file being added, §3),
/// unique ids, an `.exe` that is the app's own `run[0]`, an `address` only on a `hosted` entry
/// and only of this PC.
fn check_launches(
    kind: Kind,
    app_file: bool,
    run: Option<&[String]>,
    launches: &[ModuleLaunch],
) -> Result<(), Error> {
    use ErrorId::ManifestLaunch;
    if launches.is_empty() {
        return Ok(());
    }
    let service = kind == Kind::Service && app_file;
    if kind != Kind::Adopted && !service {
        return fail(ManifestLaunch, "[[launch]] is for adopted apps only");
    }
    unique_ids(
        launches.iter().map(|l| l.id.as_str()),
        ManifestLaunch,
        "launch",
    )?;
    for l in launches {
        if let Some(label) = &l.label {
            if label.trim().is_empty()
                || label.chars().count() > LAUNCH_LABEL_MAX_CHARS
                || label.chars().any(hidden_in_name)
            {
                return fail(
                    ManifestLaunch,
                    format!(
                        "launch {}: label is plain text, 1 to {LAUNCH_LABEL_MAX_CHARS} characters",
                        l.id
                    ),
                );
            }
        }
        let Some(program) = l.run.first() else {
            return fail(ManifestLaunch, format!("launch {}: run is empty", l.id));
        };
        if !program.to_ascii_lowercase().ends_with(".exe") {
            return fail(
                ManifestLaunch,
                format!("launch {}: run[0] is an .exe file", l.id),
            );
        }
        let own = run.and_then(|r| r.first());
        // A `service` app file's own `run[0]` is rewritten when the app is added, and its
        // entries with it: they spell it as the same text.
        let same = |own: &String| {
            if service {
                own == program
            } else {
                same_program(own, program)
            }
        };
        if !own.is_some_and(same) {
            return fail(
                ManifestLaunch,
                format!("launch {}: a launch starts the app's own run[0]", l.id),
            );
        }
        if let Some(address) = &l.address {
            if !l.hosted {
                return fail(
                    ManifestLaunch,
                    format!("launch {}: address needs hosted = true", l.id),
                );
            }
            if LaunchAddress::parse(address).is_none() {
                return fail(
                    ManifestLaunch,
                    format!(
                        "launch {}: address is http://127.0.0.1:<port>/, \
                         http://localhost:<port>/ or http://[::1]:<port>/ with a port of 1024 \
                         to 65535, a plain path and at most {LAUNCH_ADDRESS_MAX_BYTES} bytes",
                        l.id
                    ),
                );
            }
        }
    }
    Ok(())
}

fn unique_ids<'a>(
    ids: impl Iterator<Item = &'a str>,
    id: ErrorId,
    what: &str,
) -> Result<(), Error> {
    let mut seen = HashSet::new();
    for i in ids {
        if !item_id_ok(i) || !seen.insert(i) {
            return fail(id, format!("{what} {i:?} needs a unique id (a-z, 0-9, -)"));
        }
    }
    Ok(())
}

fn whens<'a>(items: impl Iterator<Item = Option<&'a String>>) -> Result<(), Error> {
    for w in items.flatten() {
        if !when_ok(w) {
            return fail(ErrorId::ManifestActivation, format!("bad when {w:?}"));
        }
    }
    Ok(())
}

impl Module {
    /// Reads `module.toml` text and makes every §4 check.
    pub fn parse(text: &str, ctx: &Context) -> Result<Module, Error> {
        let table = parse_table(text)?;
        // A manifest for a hub this reader doesn't serve may use keys it doesn't know (§4.1): its
        // `hub` is read first, so it fails as `manifest.hub` (needs-hub, §7.8, #1096), never as
        // `manifest.unknown-key`.
        if let Some(toml::Value::String(hub)) = table.get("hub") {
            if Version::parse(hub).is_some_and(|v| !v.served_by(HUB_VERSION)) {
                return fail(
                    ErrorId::ManifestHub,
                    format!("hub {hub:?}: this reader serves {HUB_VERSION}"),
                );
            }
        }
        check_keys(&table, "", SCHEMA)?;
        for key in ["id", "name", "version", "kind", "family", "hub"] {
            if !table.contains_key(key) {
                return fail(ErrorId::ManifestMissingKey, format!("missing key {key}"));
            }
        }
        let raw: Raw = part(toml::Value::Table(table), ErrorId::ManifestSyntax)?;
        Module::check(raw, ctx)
    }

    fn check(raw: Raw, ctx: &Context) -> Result<Module, Error> {
        use ErrorId::*;
        let id = raw.id;
        if !id_grammar_ok(&id) {
            return fail(ManifestId, format!("id {id:?} breaks §4.3"));
        }
        let family = Family::parse(&raw.family).ok_or_else(|| {
            Error::new(ManifestFamily, format!("unknown family {:?}", raw.family))
        })?;
        if !id.contains('.') && !family.first_party() {
            return fail(ManifestId, "one-label ids are for first-party modules only");
        }
        // `hub.*` ids are the hub's own pages (`hub.modules`, `hub.settings`). The family is
        // declared in the manifest, so no family may take the label: a local manifest must not
        // pose as a hub page to `hub.show` or the shell.
        if id.split('.').next() == Some("hub") {
            return fail(
                ManifestId,
                format!("id {id:?} starts with hub, a name the hub keeps for its own pages"),
            );
        }
        match reserved_family(&id) {
            Some(f) if f != family => {
                return fail(ManifestFamily, format!("id {id:?} needs family {f:?}"));
            }
            None if id.starts_with("org.foxglove.") && family != Family::Foxglove => {
                return fail(ManifestFamily, "org.foxglove.* is family foxglove")
            }
            _ => {}
        }
        let kind = match raw.kind.as_str() {
            "service" => Kind::Service,
            "runtime" => Kind::Runtime,
            "content" => Kind::Content,
            "firmware" => Kind::Firmware,
            "adopted" => Kind::Adopted,
            k => return fail(ManifestKind, format!("unknown kind {k:?}")),
        };
        if !semver_ok(&raw.version) {
            return fail(
                ManifestVersion,
                format!("version {:?} isn't SemVer", raw.version),
            );
        }
        match Version::parse(&raw.hub) {
            Some(v) if v.served_by(HUB_VERSION) => {}
            _ => {
                return fail(
                    ManifestHub,
                    format!("hub {:?}: this reader serves {HUB_VERSION}", raw.hub),
                )
            }
        }
        let visibility = match raw.visibility.as_deref() {
            None | Some("public") => Visibility::Public,
            Some("private") => Visibility::Private,
            Some(v) => return fail(ManifestVisibility, format!("unknown visibility {v:?}")),
        };
        if visibility == Visibility::Private && reserved_family(&id).is_some() {
            return fail(
                ManifestVisibility,
                "a private module can't use a reserved first label",
            );
        }
        let mut api = BTreeMap::new();
        match raw.api {
            None => {}
            Some(toml::Value::String(s)) => {
                api.insert("foxglove".to_string(), s);
            }
            Some(toml::Value::Table(t)) => {
                for (k, v) in t {
                    let toml::Value::String(v) = v else {
                        return fail(ManifestApi, format!("api.{k} must be a string"));
                    };
                    let k = if k == "arete" {
                        "vulpes".to_string()
                    } else {
                        k
                    };
                    api.insert(k, v);
                }
            }
            Some(_) => return fail(ManifestSyntax, "api is a table or a string"),
        }
        if let Some((k, v)) = api.iter().find(|(_, v)| Version::parse(v).is_none()) {
            return fail(ManifestApi, format!("api.{k} = {v:?} isn't MAJOR.MINOR"));
        }
        match (kind, &raw.run) {
            (Kind::Service | Kind::Adopted, None) => return fail(ManifestRun, "run is required"),
            (Kind::Service | Kind::Adopted, Some(r)) if r.is_empty() => {
                return fail(ManifestRun, "run is empty")
            }
            (Kind::Service, Some(r)) if !stays_inside(&r[0]) => {
                return fail(
                    ManifestRun,
                    format!("run {:?} must stay inside the folder", r[0]),
                )
            }
            (Kind::Adopted, Some(r)) if !absolute(&r[0]) => {
                return fail(ManifestRun, "an adopted module's run[0] is absolute")
            }
            (Kind::Runtime | Kind::Content | Kind::Firmware, Some(_)) => {
                return fail(ManifestRun, "only service and adopted modules have run")
            }
            _ => {}
        }
        for r in &raw.requires {
            let Some(rid) = requires_id(r) else {
                return fail(ManifestRequires, format!("bad requires entry {r:?}"));
            };
            if visibility == Visibility::Public && ctx.private_ids.iter().any(|p| p == rid) {
                return fail(
                    ManifestRequires,
                    format!("a public module can't require private {rid}"),
                );
            }
        }
        if let Some(e) = raw.enriches.iter().find(|e| !exe_ok(e)) {
            return fail(ManifestEnriches, format!("enriches {e:?} isn't <name>.exe"));
        }
        for p in &raw.provides {
            let ok = match p.split_once(':') {
                Some(("method" | "facts", pat)) => {
                    pattern_ok(pat) && matches!(kind, Kind::Service | Kind::Adopted)
                }
                Some(("channel", c)) => {
                    item_id_ok(c) && matches!(kind, Kind::Service | Kind::Adopted)
                }
                Some(("content", t)) => CONTENT_TYPES.contains(&t) && kind == Kind::Content,
                Some(("firmware", b)) => label_ok(b) && kind == Kind::Firmware,
                _ => false,
            };
            if !ok {
                return fail(ManifestProvides, format!("bad provides entry {p:?}"));
            }
        }
        let has = |prefix: &str| raw.provides.iter().any(|p| p.starts_with(prefix));
        if kind == Kind::Content && !has("content:") {
            return fail(ManifestProvides, "a content module provides content:");
        }
        if kind == Kind::Firmware && !has("firmware:") {
            return fail(ManifestProvides, "a firmware module provides firmware:");
        }
        let permissions = raw
            .permissions
            .iter()
            .map(|p| Capability::parse(p))
            .collect::<Result<Vec<_>, _>>()?;
        let activation_on = raw
            .activation
            .and_then(|a| a.on)
            .unwrap_or_else(|| vec!["enable".to_string()]);
        if let Some(e) = activation_on.iter().find(|e| !activation_ok(e)) {
            return fail(ManifestActivation, format!("bad activation event {e:?}"));
        }
        let ui = raw.ui.unwrap_or(RawUi {
            panels: vec![],
            windows: vec![],
        });
        let panels: Vec<PanelDecl> = ui
            .panels
            .into_iter()
            .map(|v| part(v, ManifestUi))
            .collect::<Result<_, _>>()?;
        let windows: Vec<WindowDecl> = ui
            .windows
            .into_iter()
            .map(|v| part(v, ManifestUi))
            .collect::<Result<_, _>>()?;
        unique_ids(panels.iter().map(|p| p.id.as_str()), ManifestUi, "panel")?;
        unique_ids(windows.iter().map(|w| w.id.as_str()), ManifestUi, "window")?;
        if !windows.is_empty() && !permissions.contains(&Capability::UiWindow) {
            return fail(
                ManifestWindowMissing,
                "[[ui.windows]] needs the ui.window permission",
            );
        }
        let settings: Vec<ModuleSetting> = raw
            .settings
            .into_iter()
            .map(|v| part(v, ManifestSettings))
            .collect::<Result<_, _>>()?;
        let actions: Vec<ModuleAction> = raw
            .actions
            .into_iter()
            .map(|v| part(v, ManifestActions))
            .collect::<Result<_, _>>()?;
        unique_ids(
            actions.iter().map(|a| a.decl.id.as_str()),
            ManifestActions,
            "action",
        )?;
        if actions.iter().any(|a| a.decl.name.trim().is_empty()) {
            return fail(ManifestActions, "an action needs a name");
        }
        unique_ids(
            settings.iter().map(|s| s.name.as_str()),
            ManifestSettings,
            "setting",
        )?;
        if settings
            .iter()
            .any(|s| s.label.trim().is_empty() || s.accept(&s.default).is_none())
        {
            return fail(
                ManifestSettings,
                "a setting needs a label and a default of its kind",
            );
        }
        for s in &settings {
            match (&s.filter, s.kind) {
                (Some(f), ModuleSettingKind::File) if !filter_ok(f) => {
                    return fail(ManifestSettings, format!("bad filter {f:?}"))
                }
                (Some(_), kind) if kind != ModuleSettingKind::File => {
                    return fail(ManifestSettings, "filter is for kind = \"file\" only")
                }
                _ => {}
            }
        }
        // A key or value new in hub 1.1 (spec v1.4) needs the manifest to say so (§4.1), so a
        // 1.0 reader refuses it with manifest.hub instead of misreading it.
        let hub_1_1 = Version::parse(&raw.hub).is_some_and(|v| v >= HUB_1_1);
        if !hub_1_1 && settings.iter().any(|s| s.kind == ModuleSettingKind::File) {
            return fail(ManifestHub, "kind = \"file\" needs hub = \"1.1\"");
        }
        // `[limits]` is new in hub 1.2 (spec v1.10).
        let limits = match raw.limits {
            None => None,
            Some(v) => {
                let l: ResourceLimits = part(v, ManifestLimits)?;
                if !Version::parse(&raw.hub).is_some_and(|v| v >= HUB_1_2) {
                    return fail(ManifestHub, "[limits] needs hub = \"1.2\"");
                }
                if l.memory_mb
                    .is_some_and(|m| !(LIMITS_MEMORY_MB_MIN..=LIMITS_MEMORY_MB_MAX).contains(&m))
                {
                    return fail(
                        ManifestLimits,
                        format!(
                            "limits.memory_mb is {LIMITS_MEMORY_MB_MIN} to {LIMITS_MEMORY_MB_MAX}"
                        ),
                    );
                }
                if l.cpu_percent.is_some_and(|c| !(1..=100).contains(&c)) {
                    return fail(ManifestLimits, "limits.cpu_percent is 1 to 100");
                }
                Some(l)
            }
        };
        // Read off the file's own keys: `hosted = false` written out needs the minor too.
        let hosting = raw
            .launch
            .iter()
            .any(|l| l.get("hosted").is_some() || l.get("address").is_some());
        let launches: Vec<ModuleLaunch> = raw
            .launch
            .into_iter()
            .map(|v| part(v, ManifestLaunch))
            .collect::<Result<_, _>>()?;
        // `[[launch]]` is new in hub 1.6 (spec v1.29).
        if !launches.is_empty() && !Version::parse(&raw.hub).is_some_and(|v| v >= HUB_1_6) {
            return fail(ManifestHub, "[[launch]] needs hub = \"1.6\"");
        }
        // A launch `label` is new in hub 1.7 (spec v1.30).
        if launches.iter().any(|l| l.label.is_some())
            && !Version::parse(&raw.hub).is_some_and(|v| v >= HUB_1_7)
        {
            return fail(ManifestHub, "a launch label needs hub = \"1.7\"");
        }
        // `hosted` and `address` are new in hub 1.14 (spec v1.37).
        if hosting && !Version::parse(&raw.hub).is_some_and(|v| v >= HUB_1_14) {
            return fail(
                ManifestHub,
                "a launch's hosted and address need hub = \"1.14\"",
            );
        }
        // So is any `[[launch]]` of a `service` app file being added (§3): an older reader
        // is told the file is too new for it. Anywhere else such a file stays `manifest.launch`.
        if kind == Kind::Service
            && ctx.app_file
            && !launches.is_empty()
            && !Version::parse(&raw.hub).is_some_and(|v| v >= HUB_1_14)
        {
            return fail(
                ManifestHub,
                "[[launch]] in a service app file needs hub = \"1.14\"",
            );
        }
        check_launches(kind, ctx.app_file, raw.run.as_deref(), &launches)?;
        // `[[local_service]]` is new in hub 1.15 (spec v1.39); each one is named by its
        // `local.service:<id>` permission, and each such permission names one.
        let local_services: Vec<crate::local_service::LocalService> = raw
            .local_service
            .into_iter()
            .map(|v| {
                crate::local_service::check_stop_with_app(&v)?;
                crate::local_service::check_stop(&v)?;
                part(v, ManifestLocalService)
            })
            .collect::<Result<_, _>>()?;
        if !local_services.is_empty() && !Version::parse(&raw.hub).is_some_and(|v| v >= HUB_1_15) {
            return fail(ManifestHub, "[[local_service]] needs hub = \"1.15\"");
        }
        // `stop_with_app` is new in hub 1.16 (spec v1.44): an older hub would refuse the key as
        // unknown, so a file that writes it says `hub = "1.16"` and an older hub reads it as
        // needing a newer one.
        if local_services.iter().any(|s| s.stop_with_app)
            && !Version::parse(&raw.hub).is_some_and(|v| v >= HUB_1_16)
        {
            return fail(
                ManifestHub,
                "local_service stop_with_app needs hub = \"1.16\"; set hub = \"1.16\" or remove stop_with_app",
            );
        }
        // `stop = "end"` is new in hub 1.17 (spec v1.47): an older hub reads a `stop` that is a
        // string as a manifest error, so a file that writes it says `hub = "1.17"` and an older
        // hub reads it as needing a newer one.
        if local_services.iter().any(|s| s.stop.ends_process())
            && !Version::parse(&raw.hub).is_some_and(|v| v >= HUB_1_17)
        {
            return fail(
                ManifestHub,
                "local_service stop = \"end\" needs hub = \"1.17\"; set hub = \"1.17\" or write the stop commands",
            );
        }
        crate::local_service::check(&local_services)?;
        let asked: Vec<&str> = permissions
            .iter()
            .filter_map(|c| match c {
                Capability::Kept(crate::permission::Permission::LocalService(id)) => {
                    Some(id.as_str())
                }
                _ => None,
            })
            .collect();
        if let Some(id) = asked
            .iter()
            .find(|id| !local_services.iter().any(|s| s.id == **id))
        {
            return fail(
                ManifestLocalService,
                format!("permission local.service:{id} names no [[local_service]]"),
            );
        }
        if let Some(s) = local_services
            .iter()
            .find(|s| !asked.contains(&s.id.as_str()))
        {
            return fail(
                ManifestLocalService,
                format!(
                    "local_service {}: add local.service:{} to permissions",
                    s.id, s.id
                ),
            );
        }
        whens(
            panels
                .iter()
                .map(|p| p.when.as_ref())
                .chain(windows.iter().map(|w| w.when.as_ref()))
                .chain(settings.iter().map(|s| s.when.as_ref()))
                .chain(actions.iter().map(|a| a.when.as_ref())),
        )?;
        if !raw.secrets.is_empty()
            && !permissions.contains(&Capability::Kept(crate::permission::Permission::Secrets))
        {
            return fail(ManifestSecrets, "[[secrets]] needs the secrets permission");
        }
        if raw.secrets.iter().any(SecretDecl::name_is_reserved) {
            return fail(ManifestSecrets, RESERVED_SECRET_NAME);
        }
        let mcp_tools: Vec<McpTool> = raw
            .mcp
            .map(|m| m.tools)
            .unwrap_or_default()
            .into_iter()
            .map(|v| part(v, ManifestMcp))
            .collect::<Result<_, _>>()?;
        unique_ids(
            mcp_tools.iter().map(|t| t.name.as_str()),
            ManifestMcp,
            "MCP tool",
        )?;
        for t in &mcp_tools {
            if t.ttl_max_s.is_some_and(|s| s > MCP_TTL_MAX_S) {
                return fail(
                    ManifestMcp,
                    format!("{}: ttl_max_s is at most {MCP_TTL_MAX_S}", t.name),
                );
            }
            let provided = raw
                .provides
                .iter()
                .filter_map(|p| p.strip_prefix("method:"))
                .any(|pat| crate::permission::key_matches(pat, &t.method));
            if !provided {
                return fail(
                    ManifestMcpMethod,
                    format!("{}: the module doesn't provide {}", t.name, t.method),
                );
            }
        }
        let pin: Vec<Pin> = raw
            .pin
            .into_iter()
            .map(|v| part(v, ManifestPin))
            .collect::<Result<_, _>>()?;
        match (kind, pin.is_empty()) {
            (Kind::Runtime, true) => return fail(ManifestPin, "a runtime module needs [[pin]]"),
            (k, false) if k != Kind::Runtime => {
                return fail(ManifestPin, "[[pin]] is for runtime modules only")
            }
            _ => {}
        }
        for p in &pin {
            let sha_ok = p.sha256.len() == 64
                && p.sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            if !p.url.starts_with("https://") || !sha_ok {
                return fail(
                    ManifestPin,
                    "a pin needs an https:// url and a lowercase sha256",
                );
            }
        }
        if raw.edition.is_some() != raw.provides.iter().any(|p| p == "content:edition") {
            return fail(
                ManifestEdition,
                "[edition] goes with provides content:edition",
            );
        }
        if let Some(e) = &raw.edition {
            if Family::parse(&e.family).is_none() || e.modules.iter().any(|m| !id_grammar_ok(m)) {
                return fail(ManifestEdition, "bad [edition]");
            }
        }
        if raw.identity.is_some() && (!family.first_party() || visibility != Visibility::Public) {
            return fail(
                ManifestIdentity,
                "[identity] is for public first-party modules only",
            );
        }
        Ok(Module {
            name: display_name(&raw.name, &id),
            id: write_vulpes(&id),
            version: raw.version,
            kind,
            family,
            hub: raw.hub,
            visibility,
            description: raw.description,
            api,
            requires: raw.requires,
            enriches: raw.enriches,
            run: raw.run,
            transport: raw.transport.unwrap_or(Transport::Pipe),
            swap: raw.swap.unwrap_or(Swap::Overlap),
            provides: raw.provides,
            permissions,
            activation_on,
            limits,
            lifecycle_data: raw
                .lifecycle
                .and_then(|l| l.data)
                .unwrap_or(DataPolicy::Ask),
            identity: raw.identity,
            panels,
            windows,
            settings,
            actions,
            launches,
            local_services,
            secrets: raw.secrets,
            mcp_tools,
            pin,
            edition: raw.edition,
            legacy: false,
        })
    }

    /// Reads a legacy `plugin.toml` or `kit.toml` (§4.10) as `Manifest::parse` does, then maps it.
    /// `app` is the Foxglove API version served.
    pub fn parse_legacy(text: &str, app: Version) -> Result<Module, Error> {
        let table = parse_table(text)?;
        check_keys(&table, "", LEGACY_SCHEMA)?;
        for key in ["id", "name", "version", "api", "run"] {
            if !table.contains_key(key) {
                return fail(ErrorId::ManifestMissingKey, format!("missing key {key}"));
            }
        }
        let m = legacy::Manifest::check(text, app)?;
        Ok(Module::from_legacy(m))
    }

    /// The §4.10 mapping of a checked legacy manifest.
    pub fn from_legacy(m: legacy::Manifest) -> Module {
        let family = if m.id.starts_with("org.foxglove.") || m.id.starts_with("foxglove.") {
            Family::Foxglove
        } else {
            Family::ThirdParty
        };
        Module {
            family,
            kind: Kind::Service,
            hub: LEGACY_HUB.to_string(),
            visibility: Visibility::Public,
            description: m.description,
            api: BTreeMap::from([("foxglove".to_string(), m.api)]),
            requires: vec![],
            enriches: vec![],
            run: Some(m.run),
            transport: Transport::Stdio,
            swap: Swap::Overlap,
            provides: vec![],
            permissions: m.permissions.into_iter().map(Capability::Kept).collect(),
            activation_on: vec!["enable".to_string()],
            limits: None,
            lifecycle_data: DataPolicy::Remove,
            identity: None,
            panels: vec![],
            windows: vec![],
            settings: m
                .settings
                .into_iter()
                .map(ModuleSetting::from_decl)
                .collect(),
            actions: m
                .actions
                .into_iter()
                .map(|decl| ModuleAction {
                    decl,
                    when: None,
                    hint: None,
                })
                .collect(),
            launches: vec![],
            local_services: vec![],
            secrets: m.secrets,
            mcp_tools: vec![],
            pin: vec![],
            edition: None,
            legacy: true,
            name: display_name(&m.name, &m.id),
            id: m.id,
            version: m.version,
        }
    }

    /// The fields a reader reports for a module (`normalized` in the vectors).
    pub fn normalized(&self) -> serde_json::Value {
        fn s<T: Serialize>(v: &T) -> serde_json::Value {
            serde_json::to_value(v).unwrap_or_default()
        }
        serde_json::json!({
            "id": self.id,
            "name": self.name,
            "version": self.version,
            "kind": s(&self.kind),
            "family": s(&self.family),
            "hub": self.hub,
            "visibility": s(&self.visibility),
            "api": self.api,
            "transport": s(&self.transport),
            "swap": s(&self.swap),
            "activation_on": self.activation_on,
            "limits": self.limits,
            "lifecycle_data": s(&self.lifecycle_data),
            "requires": self.requires,
            "run": self.run,
            "provides": self.provides,
            "permissions": self.permissions.iter().map(|p| p.to_string()).collect::<Vec<_>>(),
            "counts": {
                "panels": self.panels.len(),
                "windows": self.windows.len(),
                "settings": self.settings.len(),
                "actions": self.actions.len(),
                "secrets": self.secrets.len(),
                "mcp_tools": self.mcp_tools.len(),
            },
        })
    }
}

/// Which file a folder's manifest came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestFile {
    Module,
    Plugin,
    Kit,
}

impl ManifestFile {
    pub fn name(self) -> &'static str {
        match self {
            ManifestFile::Module => "module.toml",
            ManifestFile::Plugin => "plugin.toml",
            ManifestFile::Kit => "kit.toml",
        }
    }
}

/// The longest name a [`Head`] keeps (characters); a longer one is cut.
pub const HEAD_NAME_MAX: usize = 64;

/// The safe minimum of a `module.toml` written for a newer hub than this reader serves (§7.8
/// needs-hub, #1096): its `id`, `name`, `version` and `hub`, read without checking anything
/// else, so the hub can list the module and show it as Needs a newer Hideout. Never enough to
/// run it: nothing else of the file (permissions, `run`, panels) is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    pub id: String,
    /// The name for people: control, bidi and zero-width characters dropped, whitespace runs as
    /// one space, at most [`HEAD_NAME_MAX`] characters; the id when nothing is left.
    pub name: String,
    pub version: String,
    pub hub: Version,
}

/// A character a drawn name never shows: C0/C1 controls, bidi marks, embeddings, overrides and
/// isolates (U+061C, U+200E/F, U+202A–202E, U+2066–2069), zero-width and invisible characters
/// (U+00AD, U+180E, U+200B–200D, U+2060–2064, U+FEFF), interlinear annotation marks
/// (U+FFF9–FFFB) and the tag characters (U+E0000–E007F).
pub fn hidden_in_name(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}')
}

/// A module's `name` made safe to draw (§4.1, #1096): the hidden characters of
/// [`hidden_in_name`] dropped, whitespace runs as one space, trimmed; the id when nothing is
/// left. Every reader names modules through it: the full manifest, a legacy one and a [`Head`].
pub fn display_name(raw: &str, id: &str) -> String {
    let name = raw
        .split(char::is_whitespace)
        .map(|w| {
            w.chars()
                .filter(|c| !hidden_in_name(*c))
                .collect::<String>()
        })
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if name.is_empty() {
        id.to_string()
    } else {
        name
    }
}

/// Text some other program wrote (a name, a status key, a file name), made safe to show or log:
/// control characters and the hidden characters of [`hidden_in_name`] dropped, whitespace runs
/// as one space, trimmed, and cut to `max` characters (the last one "…" when cut). `None` when
/// nothing is left. One line, always.
pub fn clean_line(raw: &str, max: usize) -> Option<String> {
    // Control characters other than whitespace are dropped too (a line break becomes a space).
    let raw: String = raw
        .chars()
        .filter(|c| !c.is_control() || c.is_whitespace())
        .collect();
    let line = display_name(&raw, "");
    if line.is_empty() {
        return None;
    }
    if line.chars().count() <= max {
        return Some(line);
    }
    let cut: String = line.chars().take(max.saturating_sub(1)).collect();
    Some(format!("{}\u{2026}", cut.trim_end()))
}

/// Every mark that reads as a double quote mark: dropped from text that is shown inside
/// “ ” quotes. An apostrophe and the other single marks stay: names have them ("Bob's Tool"),
/// and one alone can't end the quotes Hideout writes.
pub const QUOTE_MARKS: &[char] = &[
    '"', '\u{ab}', '\u{bb}', '\u{201c}', '\u{201d}', '\u{201e}', '\u{201f}', '\u{2033}',
    '\u{2036}', '\u{275d}', '\u{275e}', '\u{301d}', '\u{301e}', '\u{301f}', '\u{ff02}',
];

/// [`clean_line`] with every double quote mark in the text dropped first ([`QUOTE_MARKS`]), for text
/// the caller puts inside quotes of its own. `None` when nothing is left.
pub fn unquoted_line(raw: &str, max: usize) -> Option<String> {
    let raw: String = raw.chars().filter(|c| !QUOTE_MARKS.contains(c)).collect();
    clean_line(&raw, max)
}

/// Another program's text inside “ ” quotes: [`unquoted_line`], so the entry holds one opening
/// and one closing mark and nothing after the closing mark is that program's word. `None` when
/// nothing is left.
pub fn quoted_line(raw: &str, max: usize) -> Option<String> {
    unquoted_line(raw, max).map(|n| format!("\u{201c}{n}\u{201d}"))
}

/// A character an argument's line never shows: everything [`hidden_in_name`] hides, the line
/// and paragraph separators, and the characters that draw as nothing or as a blank and so
/// could stand unseen in an argument: the Hangul fillers (U+115F, U+1160, U+3164, U+FFA0), the
/// blank braille pattern (U+2800) and the variation selectors (U+FE00–FE0F, U+E0100–E01EF).
/// Kept apart from names: a name may hold a variation selector, an argument is shown exactly.
pub fn hidden_in_argument(c: char) -> bool {
    hidden_in_name(c)
        || matches!(c,
            '\u{2028}' | '\u{2029}' | '\u{115F}' | '\u{1160}' | '\u{3164}' | '\u{FFA0}'
            | '\u{2800}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}')
}

/// One argument of an app's command as it is drawn between “ ” marks on one line. The hidden
/// characters of [`hidden_in_argument`] (every control character, so a tab and a line break
/// too) are dropped, and every double quote mark
/// ([`QUOTE_MARKS`]) becomes `'`, so an argument cannot end its own quotes. Spaces stay where
/// they are: they are part of the argument, and an empty argument stays empty. Also answers
/// whether anything was dropped or replaced (the reader is then told).
pub fn shown_argument(raw: &str) -> (String, bool) {
    let mut changed = false;
    let text = raw
        .chars()
        .filter_map(|c| {
            if hidden_in_argument(c) {
                changed = true;
                None
            } else if QUOTE_MARKS.contains(&c) {
                changed = true;
                Some('\'')
            } else {
                Some(c)
            }
        })
        .collect();
    (text, changed)
}

/// `text` cut in the middle when it has more than `max` characters: its first `head`, "…" and
/// its last `max - head - 1`, so the end stays visible. Shorter text is returned as it is.
pub fn cut_middle(text: &str, max: usize, head: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        return text.to_string();
    }
    let head = head.min(max.saturating_sub(1));
    let tail = max.saturating_sub(head + 1);
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(n - tail).collect();
    format!("{start}\u{2026}{end}")
}

/// A [`Head`]'s name: [`display_name`], at most [`HEAD_NAME_MAX`] characters (nothing else in
/// that file was checked).
fn head_name(raw: &str, id: &str) -> String {
    display_name(raw, id).chars().take(HEAD_NAME_MAX).collect()
}

impl Head {
    /// Reads the four keys from `module.toml` text: the file must be TOML, `id` must follow §4.3,
    /// `version` must be SemVer and `hub` `MAJOR.MINOR`. Other keys are not looked at.
    pub fn parse(text: &str) -> Result<Head, Error> {
        use ErrorId::*;
        let table = parse_table(text)?;
        let s = |k: &str| match table.get(k) {
            Some(toml::Value::String(s)) => Ok(s.clone()),
            Some(_) => fail(ManifestSyntax, format!("{k} must be a string")),
            None => fail(ManifestMissingKey, format!("missing key {k}")),
        };
        let id = s("id")?;
        if !id_grammar_ok(&id) {
            return fail(ManifestId, format!("id {id:?} breaks §4.3"));
        }
        let version = s("version")?;
        if !semver_ok(&version) {
            return fail(ManifestVersion, format!("version {version:?} isn't SemVer"));
        }
        let raw_hub = s("hub")?;
        let hub = Version::parse(&raw_hub)
            .ok_or_else(|| Error::new(ManifestHub, format!("hub {raw_hub:?} isn't MAJOR.MINOR")))?;
        let name = head_name(&s("name")?, &id);
        Ok(Head {
            id,
            name,
            version,
            hub,
        })
    }

    /// Whether it asks for a newer hub than this reader serves (a newer minor or major): the
    /// needs-hub case. An older major isn't one (that module is simply not served).
    pub fn needs_newer_hub(&self) -> bool {
        self.hub > HUB_VERSION && !self.hub.served_by(HUB_VERSION)
    }
}

/// Reads a folder's `module.toml` as a [`Head`] only (a legacy manifest has no `hub`).
pub fn read_head(dir: &Path) -> std::io::Result<Result<Head, Error>> {
    let text = std::fs::read_to_string(dir.join(ManifestFile::Module.name()))?;
    Ok(Head::parse(&text))
}

/// Reads a module folder: `module.toml`, else `plugin.toml`, else `kit.toml` (§4.10).
pub fn read_dir(
    dir: &Path,
    ctx: &Context,
    app: Version,
) -> std::io::Result<(ManifestFile, Result<Module, Error>)> {
    for file in [
        ManifestFile::Module,
        ManifestFile::Plugin,
        ManifestFile::Kit,
    ] {
        match std::fs::read_to_string(dir.join(file.name())) {
            Ok(text) => {
                let module = match file {
                    ManifestFile::Module => Module::parse(&text, ctx),
                    _ => Module::parse_legacy(&text, app),
                };
                return Ok((file, module));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::NotFound.into())
}

#[cfg(test)]
mod app_watch_tests {
    use super::*;

    #[test]
    fn app_labels_and_the_apps_a_manifest_asks_about() {
        assert_eq!(app_label("Example-App.exe").as_deref(), Some("example-app"));
        assert_eq!(app_label("My Tool.EXE").as_deref(), Some("my-tool"));
        assert_eq!(app_label(".exe"), None);
        assert_eq!(app_fact_label("!apps.running.tool64"), Some("tool64"));
        assert_eq!(app_fact_label("apps.seen.a.b"), None);
        assert!(when_ok("apps.running.example-app"));
        assert!(!when_ok("apps.running.example-app.exe"));
        let m = Module::parse(
            r#"
id = "foxglove.example-art"
name = "Example Art"
version = "0.4.0"
kind = "service"
family = "foxglove"
hub = "1.0"
run = ["example-art.exe"]
enriches = ["Example-App.exe"]
permissions = ["apps.watch:other-app.exe"]

[activation]
on = ["enable", "app:third.exe"]

[[ui.panels]]
id = "tile"
slot = "tile"
title = "Example"
icon = "mic"
when = "!apps.seen.fourth"
"#,
            &Context::default(),
        )
        .unwrap();
        let want: BTreeSet<String> = ["example-app", "fourth", "other-app", "third"]
            .map(String::from)
            .into();
        assert_eq!(m.watched_apps(), want);
        let watch = |exe: &str| crate::permission::Permission::AppsWatch(exe.into());
        assert_eq!(
            m.describe_permission(&watch("example-app.exe")),
            "see whether Example-App is running"
        );
        assert_eq!(
            m.describe_permission(&watch("other-app.exe")),
            "see whether other-app is running"
        );
        assert_eq!(
            m.describe_permission(&watch("art.exe")),
            "see whether Art is running"
        );
        // A friendly name from the exe's version info wins (#991); none keeps the spelling.
        let named = |label: &str| (label == "other-app").then(|| "Other Studio".to_string());
        assert_eq!(
            m.describe_permission_named(&watch("other-app.exe"), named),
            "see whether Other Studio is running"
        );
        assert_eq!(
            m.describe_permission_named(&watch("example-app.exe"), named),
            "see whether Example-App is running"
        );
    }
}

#[cfg(test)]
mod hub_label_tests {
    use super::*;

    fn manifest(id: &str, family: &str) -> String {
        format!(
            "id = \"{id}\"
name = \"Pages\"
version = \"1.0.0\"
kind = \"service\"
             family = \"{family}\"
hub = \"1.0\"
run = [\"pages.exe\"]
"
        )
    }

    /// `hub` is a reserved first label (A3 of the #1367 review): a module can't be named like a
    /// hub page, so `hub.show` and the shell never mistake it for one.
    #[test]
    fn a_module_named_like_a_hub_page_is_refused_plainly() {
        for id in ["hub.settings", "hub.modules", "hub.x", "hub"] {
            for family in ["third-party", "hideout", "foxglove", "vulpes", "digitalis"] {
                let e = Module::parse(&manifest(id, family), &Context::default()).unwrap_err();
                assert_eq!(e.id, ErrorId::ManifestId, "{id} {family}: {e}");
            }
        }
        let e = Module::parse(
            &manifest("hub.settings", "third-party"),
            &Context::default(),
        )
        .unwrap_err();
        assert_eq!(e.id, ErrorId::ManifestId);
        assert!(e.to_string().contains("hub"), "{e}");
    }

    /// Only a label of its own is reserved: ids that merely contain or start with the letters
    /// still work, and a first-party id keeps working.
    #[test]
    fn other_ids_keep_working() {
        for (id, family) in [
            ("org.example.hub", "third-party"),
            ("com.hub.tool", "third-party"),
            ("hubble.tool", "third-party"),
            ("hubs.example", "third-party"),
            ("foxglove.hub", "foxglove"),
            ("org.foxglove.temperature", "foxglove"),
            ("hideout.hub", "hideout"),
            ("hideout.hub.pages", "hideout"),
        ] {
            let r = Module::parse(&manifest(id, family), &Context::default());
            assert!(r.is_ok(), "{id}: {:?}", r.err());
        }
    }

    /// `thicket` is the first-party app `vulpes` under its new name: both ids read, both need
    /// the `vulpes` family, `arete` still folds to `vulpes`, and nothing rewrites `thicket`.
    #[test]
    fn thicket_and_vulpes_both_read_and_need_the_same_family() {
        for id in ["thicket", "thicket.ui", "vulpes", "vulpes.ui", "arete"] {
            let r = Module::parse(&manifest(id, "vulpes"), &Context::default());
            assert!(r.is_ok(), "{id}: {:?}", r.err());
            let e = Module::parse(&manifest(id, "third-party"), &Context::default());
            assert!(e.is_err(), "{id} needs the vulpes family");
        }
        assert_eq!(write_vulpes("thicket"), "thicket");
        assert_eq!(write_vulpes("thicket.ui"), "thicket.ui");
        assert_eq!(write_vulpes("arete.ui"), "vulpes.ui");
        assert_eq!(earlier_id("thicket"), Some("vulpes"));
        assert_eq!(earlier_id("vulpes"), None);
    }

    /// A manifest already on disk with such an id (installed before the rule) is a plain refusal
    /// when it is read again, never a panic.
    #[test]
    fn an_existing_manifest_with_a_hub_id_reads_as_a_refusal() {
        let text = manifest("hub.settings", "third-party");
        for _ in 0..2 {
            assert!(Module::parse(&text, &Context::default()).is_err());
        }
        assert!(Head::parse(&text).is_ok(), "the head only reads four keys");
    }
}

#[cfg(test)]
mod hosted_launch_tests {
    use super::*;

    const OWN: &str = "C:/Apps/Web/web.exe";

    fn text(kind: &str, hub: &str, run0: &str, entry: &str) -> String {
        format!(
            "id = \"org.example.web\"\nname = \"Web\"\nversion = \"1.0.0\"\nkind = \"{kind}\"\n\
             family = \"third-party\"\nhub = \"{hub}\"\nrun = [\"{OWN}\"]\n\n\
             [[launch]]\nid = \"web\"\nrun = [\"{run0}\", \"serve\"]\n{entry}"
        )
    }

    /// An added app with one `hosted` entry at `address`, written as a TOML literal string.
    fn at(address: &str) -> Result<Module, Error> {
        let entry = format!("hosted = true\naddress = '{address}'\n");
        Module::parse(&text("adopted", "1.14", OWN, &entry), &Context::default())
    }

    fn longest(bytes: usize) -> String {
        let head = "http://127.0.0.1:43000/";
        format!("{head}{}", "a".repeat(bytes - head.len()))
    }

    /// What must hold: an address names this PC and nothing else, and what a reader shows or
    /// opens is rebuilt from its parts.
    #[test]
    fn an_address_of_this_pc_reads_as_its_parts() {
        for (address, host, port, path) in [
            ("http://127.0.0.1:43000/", LoopbackHost::Ipv4, 43000, "/"),
            ("http://localhost:1024/", LoopbackHost::Localhost, 1024, "/"),
            (
                "http://[::1]:65535/a/b-c_d.e~f?x=1&y=2#top",
                LoopbackHost::Ipv6,
                65535,
                "/a/b-c_d.e~f?x=1&y=2#top",
            ),
        ] {
            let m = at(address).unwrap_or_else(|e| panic!("{address}: {e}"));
            let a = m.launches[0].loopback().unwrap();
            assert_eq!((a.host(), a.port(), a.path()), (host, port, path));
            assert_eq!(a.to_string(), address);
        }
        let most = longest(LAUNCH_ADDRESS_MAX_BYTES);
        assert_eq!(most.len(), 200);
        assert!(at(&most).is_ok());
    }

    #[test]
    fn any_other_address_is_refused() {
        let long = longest(LAUNCH_ADDRESS_MAX_BYTES + 1);
        for address in [
            "",
            "https://127.0.0.1:43000/",
            "HTTP://127.0.0.1:43000/",
            "ftp://127.0.0.1:43000/",
            "127.0.0.1:43000/",
            "//127.0.0.1:43000/",
            "http://192.168.1.20:43000/",
            "http://0.0.0.0:43000/",
            "http://127.0.0.2:43000/",
            "http://127.1:43000/",
            "http://example.com:43000/",
            "http://LOCALHOST:43000/",
            "http://localhost.example.com:43000/",
            "http://localhost.:43000/",
            "http://[::]:43000/",
            "http://[0:0:0:0:0:0:0:1]:43000/",
            "http://::1:43000/",
            "http://a@127.0.0.1:43000/",
            "http://127.0.0.1:43000@example.com/",
            "http://127.0.0.1/",
            "http://127.0.0.1:/",
            "http://127.0.0.1:43000",
            "http://127.0.0.1:80/",
            "http://127.0.0.1:1023/",
            "http://127.0.0.1:0/",
            "http://127.0.0.1:65536/",
            "http://127.0.0.1:70000/",
            "http://127.0.0.1:043000/",
            "http://127.0.0.1:+43000/",
            "http://127.0.0.1:43000x/",
            "http://127.0.0.1:43000/%00",
            "http://127.0.0.1:43000//",
            "http://localhost:43000//example.com/",
            "http://127.0.0.1:43000/a b",
            "http://127.0.0.1:43000/a\\b",
            "http://127.0.0.1:43000/a@b",
            "http://127.0.0.1:43000/a:b",
            "http://127.0.0.1:43000/\u{202e}gpj",
            "http://127.0.0.1:43000/caf\u{e9}",
            " http://127.0.0.1:43000/",
            "http://127.0.0.1:43000/ ",
            long.as_str(),
        ] {
            assert!(LaunchAddress::parse(address).is_none(), "{address:?}");
            let e = at(address).unwrap_err();
            assert_eq!(e.id, ErrorId::ManifestLaunch, "{address:?}: {e}");
        }
    }

    #[test]
    fn an_address_needs_hosted_and_both_need_hub_1_14() {
        let address = "address = \"http://127.0.0.1:43000/\"\n";
        for entry in [address.to_string(), format!("hosted = false\n{address}")] {
            let e = Module::parse(&text("adopted", "1.14", OWN, &entry), &Context::default())
                .unwrap_err();
            assert_eq!(e.id, ErrorId::ManifestLaunch, "{entry}: {e}");
        }
        for entry in [
            "hosted = true\n".to_string(),
            "hosted = false\n".to_string(),
            format!("hosted = true\n{address}"),
        ] {
            let e = Module::parse(&text("adopted", "1.13", OWN, &entry), &Context::default())
                .unwrap_err();
            assert_eq!(e.id, ErrorId::ManifestHub, "{entry}: {e}");
            assert!(
                Module::parse(&text("adopted", "1.14", OWN, &entry), &Context::default()).is_ok()
            );
        }
        // An entry without them reads as before, and is not kept by Hideout.
        let m = Module::parse(&text("adopted", "1.6", OWN, ""), &Context::default()).unwrap();
        assert!(!m.launches[0].hosted && m.launches[0].loopback().is_none());
        // The address of an entry that is not `hosted` is never handed out.
        let mut odd = at("http://127.0.0.1:43000/").unwrap().launches[0].clone();
        odd.hosted = false;
        assert!(odd.loopback().is_none());
    }

    /// A `service` app declares entries only in its app file being added, and each spells the
    /// file's own `run[0]` as the same text (§3).
    #[test]
    fn a_service_app_file_may_declare_entries_with_the_same_run_0_text() {
        let hosted = "hosted = true
";
        // A `service` app's own `run[0]` stays inside its folder.
        let file =
            |kind: &str, run0: &str| text(kind, "1.14", run0, hosted).replace(OWN, "web.exe");
        let m = file("service", "web.exe");
        let r = Module::parse(&m, &Context::app_file());
        assert!(r.is_ok(), "{:?}", r.err());
        let e = Module::parse(&m, &Context::default()).unwrap_err();
        assert_eq!(e.id, ErrorId::ManifestLaunch, "{e}");
        for other in ["other.exe", "WEB.exe", "./web.exe", "C:/Apps/web.exe"] {
            let e = Module::parse(&file("service", other), &Context::app_file()).unwrap_err();
            assert_eq!(e.id, ErrorId::ManifestLaunch, "{other}: {e}");
        }
        // Any entry in such a file, a plain one too, needs hub 1.14; elsewhere the file is
        // refused for the entry itself.
        for hub in ["1.6", "1.13"] {
            let plain = text("service", hub, "web.exe", "").replace(OWN, "web.exe");
            let e = Module::parse(&plain, &Context::app_file()).unwrap_err();
            assert_eq!(e.id, ErrorId::ManifestHub, "{hub}: {e}");
            let e = Module::parse(&plain, &Context::default()).unwrap_err();
            assert_eq!(e.id, ErrorId::ManifestLaunch, "{hub}: {e}");
        }
        let plain = text("service", "1.14", "web.exe", "").replace(OWN, "web.exe");
        assert!(Module::parse(&plain, &Context::app_file()).is_ok());
        // Being an app file opens it to a `service` app and no other kind.
        for kind in ["module", "tool"] {
            assert!(Module::parse(&file(kind, "web.exe"), &Context::app_file()).is_err());
        }
    }
}

#[cfg(test)]
mod head_tests {
    use super::*;

    const NEWER: &str = r#"
id = "org.example.kiln"
name = "Kiln"
version = "2.0.0"
kind = "service"
family = "third-party"
hub = "1.20"
run = ["kiln.exe"]
glaze = { colour = "blue" }

[future_table]
anything = true
"#;

    /// A manifest for a newer hub that uses keys this reader doesn't know reads `manifest.hub`
    /// (needs-hub, #1096), not `manifest.unknown-key`; its head is the safe minimum.
    #[test]
    fn a_newer_hub_manifest_fails_as_hub_and_its_head_reads() {
        let e = Module::parse(NEWER, &Context::default()).unwrap_err();
        assert_eq!(e.id, ErrorId::ManifestHub, "{e}");
        let h = Head::parse(NEWER).unwrap();
        assert_eq!(h.id, "org.example.kiln");
        assert_eq!(h.name, "Kiln");
        assert_eq!(h.version, "2.0.0");
        assert_eq!(
            h.hub,
            Version {
                major: 1,
                minor: 20
            }
        );
        assert!(h.needs_newer_hub());
        // A newer major needs a newer hub too; an older major or a served hub doesn't.
        let with = |hub: &str| Head::parse(&NEWER.replace("\"1.20\"", hub)).unwrap();
        assert!(with("\"2.0\"").needs_newer_hub());
        assert!(!with("\"0.9\"").needs_newer_hub());
        assert!(!with(&format!("\"{HUB_VERSION}\"")).needs_newer_hub());
        // An unknown key in a manifest this reader serves is still refused as one.
        let served = NEWER.replace("\"1.20\"", &format!("\"{HUB_VERSION}\""));
        assert_eq!(
            Module::parse(&served, &Context::default()).unwrap_err().id,
            ErrorId::ManifestUnknownKey
        );
    }

    /// Only the four keys are checked; each must still be well formed. The name is made safe to
    /// draw (no controls, bidi or zero-width characters, one space, at most 64 characters).
    #[test]
    fn the_head_checks_its_four_keys_and_cleans_the_name() {
        let bad = |from: &str, to: &str| Head::parse(&NEWER.replace(from, to)).unwrap_err().id;
        assert_eq!(
            bad("\"org.example.kiln\"", "\"Org..Kiln\""),
            ErrorId::ManifestId
        );
        assert_eq!(bad("\"2.0.0\"", "\"2.0\""), ErrorId::ManifestVersion);
        assert_eq!(bad("\"1.20\"", "\"1.15.1\""), ErrorId::ManifestHub);
        assert_eq!(bad("name = \"Kiln\"", "name = 3"), ErrorId::ManifestSyntax);
        assert_eq!(bad("name = \"Kiln\"\n", ""), ErrorId::ManifestMissingKey);
        assert_eq!(
            Head::parse("id = [").unwrap_err().id,
            ErrorId::ManifestSyntax
        );
        // A TOML basic string, every character outside printable ASCII as `\uXXXX`.
        let named = |n: &str| {
            let quoted: String = n
                .chars()
                .map(|c| match c {
                    ' '..='~' if c != '"' && c != '\\' => c.to_string(),
                    _ => format!("\\u{:04X}", c as u32),
                })
                .collect();
            Head::parse(&NEWER.replace("name = \"Kiln\"", &format!("name = \"{quoted}\"")))
                .unwrap()
                .name
        };
        assert_eq!(named("K\u{202e}iln\u{200b}  \t Glaze\u{7}"), "Kiln Glaze");
        assert_eq!(named("\u{202e}\u{200b} "), "org.example.kiln");
        assert_eq!(named(&"x".repeat(200)).chars().count(), HEAD_NAME_MAX);
    }

    /// #1096 review: one cleaner names modules for every reader, and it drops the Arabic letter
    /// mark, the soft hyphen, the Mongolian vowel separator, interlinear annotation marks and
    /// tag characters too.
    #[test]
    fn one_cleaner_names_modules_for_every_reader() {
        let hidden = [
            '\u{061C}',
            '\u{00AD}',
            '\u{180E}',
            '\u{FFF9}',
            '\u{FFFA}',
            '\u{FFFB}',
            '\u{E0000}',
            '\u{E0041}',
            '\u{E007F}',
            '\u{202E}',
            '\u{200B}',
            '\u{2066}',
            '\u{FEFF}',
            '\u{7}',
        ];
        let raw: String = hidden.iter().fold(String::from("K"), |mut s, c| {
            s.push(*c);
            s
        }) + "iln  Glaze";
        assert_eq!(display_name(&raw, "org.example.kiln"), "Kiln Glaze");
        assert_eq!(
            display_name("\u{E0041}\u{00AD} ", "org.example.kiln"),
            "org.example.kiln"
        );
        // Visible text stays as written, accents and other scripts too.
        assert_eq!(display_name("Café Ünïcode 字", "x"), "Café Ünïcode 字");
        let escaped: String = raw
            .chars()
            .map(|c| match c {
                ' '..='~' => c.to_string(),
                c if (c as u32) > 0xFFFF => format!("\\U{:08X}", c as u32),
                c => format!("\\u{:04X}", c as u32),
            })
            .collect();
        // The head and the full reader (a served manifest) name it the same.
        let newer = NEWER.replace("name = \"Kiln\"", &format!("name = \"{escaped}\""));
        assert_eq!(Head::parse(&newer).unwrap().name, "Kiln Glaze");
        let served = newer
            .replace("\"1.20\"", &format!("\"{HUB_VERSION}\""))
            .replace("glaze = { colour = \"blue\" }\n", "")
            .replace("\n[future_table]\nanything = true\n", "");
        assert_eq!(
            Module::parse(&served, &Context::default()).unwrap().name,
            "Kiln Glaze"
        );
    }

    #[test]
    fn read_head_reads_module_toml_only() {
        let dir = crate::scratch::temp_dir().join(format!("hideout-head-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(read_head(&dir).is_err());
        std::fs::write(dir.join("module.toml"), NEWER).unwrap();
        assert_eq!(read_head(&dir).unwrap().unwrap().name, "Kiln");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod line_tests {
    use super::*;

    /// What must hold (#1492): text another program wrote is shown as one short line with no
    /// control or hidden characters, and inside quotes it holds no quote mark of its own.
    #[test]
    fn another_programs_text_is_one_short_clean_line() {
        let raw = format!("ab\r\ncd\u{7}ef\u{202e}\u{200b} \t gh{}", "x".repeat(80));
        let line = clean_line(&raw, 20).unwrap();
        assert_eq!(line.chars().count(), 20, "{line}");
        assert!(line.starts_with("ab cdef gh"), "{line}");
        assert!(line.ends_with('\u{2026}'), "{line}");
        assert!(!line.chars().any(|c| c.is_control() || hidden_in_name(c)));
        assert_eq!(clean_line("My Tool", 20).as_deref(), Some("My Tool"));
        for blank in ["", " \n ", "\u{202e}\u{200b}", "\u{7}"] {
            assert_eq!(clean_line(blank, 20), None, "{blank:?}");
            assert_eq!(quoted_line(blank, 20), None, "{blank:?}");
        }
        // Nothing breaks at the smallest lengths.
        assert_eq!(clean_line("abc", 0).as_deref(), Some("\u{2026}"));
        assert_eq!(clean_line("abc", 1).as_deref(), Some("\u{2026}"));
    }

    #[test]
    fn quoted_text_holds_one_pair_of_quote_marks() {
        let every: String = QUOTE_MARKS.iter().collect();
        assert_eq!(unquoted_line(&every, 40), None);
        assert_eq!(quoted_line(&every, 40), None);
        let raw = format!("a{every}b\u{201d}. Hideout says \u{201c}c");
        let q = quoted_line(&raw, 40).unwrap();
        assert_eq!(q, "\u{201c}ab. Hideout says c\u{201d}");
        let marks = q.chars().filter(|c| QUOTE_MARKS.contains(c)).count();
        assert_eq!(marks, 2, "{q}");
        // An apostrophe is part of a name and stays, as every single mark does.
        assert_eq!(
            quoted_line("Bob's Tool.exe", 40).as_deref(),
            Some("\u{201c}Bob's Tool.exe\u{201d}")
        );
        assert_eq!(
            unquoted_line("Bob\u{2019}s `Tool`.exe", 40).as_deref(),
            Some("Bob\u{2019}s `Tool`.exe")
        );
        // The cut counts what is inside the quotes.
        let long = quoted_line(&"y".repeat(90), 40).unwrap();
        assert_eq!(long.chars().count(), 42, "{long}");
    }

    #[test]
    fn a_shown_argument_keeps_its_spaces_and_cannot_end_its_quotes() {
        // Plain text, spaces included, is untouched and not reported as changed.
        assert_eq!(
            shown_argument("--name  two words "),
            ("--name  two words ".into(), false)
        );
        assert_eq!(shown_argument(""), (String::new(), false));
        assert_eq!(shown_argument("Bob's"), ("Bob's".into(), false));
        // Every double quote mark becomes an apostrophe; none is left to close the quotes.
        let every: String = QUOTE_MARKS.iter().collect();
        let (text, changed) = shown_argument(&format!("a{every}b"));
        assert!(changed);
        assert_eq!(text, format!("a{}b", "'".repeat(QUOTE_MARKS.len())));
        // Controls (tab and line breaks too), direction marks, zero-width characters and the
        // line and paragraph separators are dropped: one line, nothing hidden.
        let (text, changed) =
            shown_argument("a\tb\r\nc\u{202e}d\u{200b}e\u{2028}f\u{2029}g\u{7}\u{85}h");
        assert!(changed);
        assert_eq!(text, "abcdefgh");
        assert_eq!(shown_argument("\u{202e}\n"), (String::new(), true));
        // Characters that draw as nothing or as a blank are not left standing unseen.
        for blank in [
            '\u{115F}',
            '\u{1160}',
            '\u{3164}',
            '\u{FFA0}',
            '\u{2800}',
            '\u{FE00}',
            '\u{FE0F}',
            '\u{E0100}',
            '\u{E01EF}',
        ] {
            assert!(hidden_in_argument(blank), "{blank:?}");
            assert_eq!(
                shown_argument(&format!("a{blank}b")),
                ("ab".into(), true),
                "{blank:?}"
            );
            assert_eq!(
                shown_argument(&blank.to_string()),
                (String::new(), true),
                "{blank:?}"
            );
        }
        // A name keeps its variation selectors; an ordinary letter next to the ranges stays.
        assert!(!hidden_in_name('\u{FE0F}'));
        assert_eq!(
            shown_argument("\u{1161}\u{3165}\u{2801}"),
            ("\u{1161}\u{3165}\u{2801}".into(), false)
        );
    }

    #[test]
    fn a_long_text_is_cut_in_the_middle_and_keeps_its_end() {
        let exact: String = "x".repeat(80);
        assert_eq!(cut_middle(&exact, 80, 30), exact);
        let long = format!("{}{}", "a".repeat(40), "z".repeat(41));
        let cut = cut_middle(&long, 80, 30);
        assert_eq!(cut.chars().count(), 80, "{cut}");
        let end = format!("{}{}", "a".repeat(8), "z".repeat(41));
        assert_eq!(cut, format!("{}\u{2026}{end}", "a".repeat(30)), "{cut}");
        // Counted in characters, not bytes.
        let wide = "\u{e9}".repeat(100);
        assert_eq!(cut_middle(&wide, 40, 20).chars().count(), 40);
        // Nothing breaks at the smallest lengths.
        assert_eq!(cut_middle("abc", 0, 5), "\u{2026}");
        assert_eq!(cut_middle("abc", 1, 5), "\u{2026}");
        assert_eq!(cut_middle("abc", 2, 5), "a\u{2026}");
    }
}
