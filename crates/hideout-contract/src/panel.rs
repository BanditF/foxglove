//! The panel schema across the process boundary (§5): `ui.register` trees and their caps.

use serde::{Deserialize, Serialize};

use crate::error::{fail, Error, ErrorId};
use crate::module::Slot;

/// Caps on one panel's tree (§5.5, `ui.limits`). Over a cap, that panel is rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub nodes: usize,
    pub depth: usize,
    /// Bytes of UTF-8 in any one string in a node's props.
    pub text_bytes: usize,
    pub canvas_shapes: usize,
    pub table_rows: usize,
    pub streams: usize,
}

/// The published caps (spec v1.1, #918; canvas shapes and table rows written into §5.5 and the
/// schema's `limits` in spec v1.8).
pub const LIMITS: Limits = Limits {
    nodes: 2000,
    depth: 32,
    text_bytes: 16 * 1024,
    canvas_shapes: 1000,
    table_rows: 10_000,
    streams: 8,
};

/// Caps on a `tile` panel's body (§5.5, spec v1.4): the tray panel's tiles are small and fixed.
/// The frame (icon, title, menu, state) is drawn by the hub and not counted. The other caps are
/// the page caps (the node cap bounds them anyway), except streams: a tile has none (spec v1.5).
pub const TILE_LIMITS: Limits = Limits {
    nodes: 12,
    depth: 3,
    text_bytes: 64,
    streams: 0,
    ..LIMITS
};

/// Most `button` nodes a tile may hold (spec v1.4).
pub const TILE_BUTTONS: usize = 1;

/// The kinds of a `diff` line (§5.2, spec v1.34).
pub const DIFF_KINDS: &[&str] = &["add", "del", "same", "gap"];
/// Most lines in one `diff` node (§5.5, spec v1.34). Their text together is held to the node
/// text cap.
pub const DIFF_LINES: usize = 400;
/// Most characters of a split's `hide` words and of a button's `pick_title` (spec v1.34).
pub const SPLIT_HIDE_CHARS: usize = 30;
pub const PICK_TITLE_CHARS: usize = 60;
/// A split's `ratio` (the first pane's share): its bounds, and the share without one.
pub const SPLIT_RATIO: (f64, f64) = (0.2, 0.8);
pub const SPLIT_RATIO_DEFAULT: f64 = 0.6;

/// The `tone` words of a `value` or `label` (§5.2, spec v1.4). The hub maps each to a theme
/// colour; any other string draws as `neutral`.
pub const TONES: &[&str] = &["neutral", "active", "live", "ok", "attention", "off"];

/// The published icon names (§5.2, spec v1.4) for a panel's `icon`. Any other name draws the
/// generic `module` icon.
pub const ICONS: &[&str] = &[
    "module",
    "battery",
    "bell",
    "bluetooth",
    "book",
    "brush",
    "calendar",
    "camera",
    "chart",
    "chat",
    "cloud",
    "folder",
    "gamepad",
    "gear",
    "headphones",
    "image",
    "info",
    "key",
    "keyboard",
    "lights",
    "link",
    "lock",
    "mic",
    "music",
    "palette",
    "play",
    "screen",
    "sparkle",
    "speaker",
    "terminal",
    "timer",
    "video",
    "wifi",
];

/// The `scaling` words of an `image` (§5.2, spec v1.5). Any other string draws as `smooth`.
pub const SCALINGS: &[&str] = &["smooth", "pixel"];

/// Text a stream may append to one node, in UTF-8 bytes (§5.5, spec v1.5). Past it the hub drops
/// the oldest whole lines; it is not an error. Text set in the tree or by a patch keeps the
/// per-node `text_bytes` cap.
pub const STREAM_TEXT_BYTES: usize = 1024 * 1024;

/// The most a `secret` field sends as one `submit`, in UTF-8 bytes (§5.2, #1806). A key or
/// password is far shorter (the longest the apps accept is 2,048 bytes); a longer paste is
/// refused at the hub with a line under the panel, nothing is sent and the field empties, so a
/// huge paste never reaches the app as a line it could not read (§8.1, 256 KiB).
pub const MAX_SECRET_SUBMIT_BYTES: usize = 4096;

/// Seconds the hub waits before each reopen of a stream its provider closed while the panel stays
/// visible (§5.4, spec v1.5). After the last one fails the node shows "Stopped updating".
pub const STREAM_REOPEN_S: &[u64] = &[1, 2, 4];

/// Largest stream frame payload (§5.4, spec v1.1).
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
/// Most frames a second a panel stream runs at (spec v1.1).
pub const MAX_STREAM_FPS: u32 = 60;
/// `ui.asset.put` limit (§5.3).
pub const MAX_ASSET_BYTES: usize = 256 * 1024;

/// Node types of the v1 vocabulary (§5.2). Anything else draws as "needs a newer Hideout".
pub const NODE_TYPES: &[&str] = &[
    "column",
    "row",
    "grid",
    "section",
    "tabs",
    "label",
    "value",
    "button",
    "toggle",
    "slider",
    "choice",
    "color",
    "text_input",
    "list",
    "table",
    "meter",
    "image",
    "gallery",
    "log",
    "markdown",
    "text",
    "canvas",
    "split",
    "diff",
];
/// Shapes inside a `canvas` (§5.2).
pub const SHAPE_TYPES: &[&str] = &["rect", "key", "circle", "text"];
/// Nodes that take a `stream` prop (§5.4; `markdown` since spec v1.5).
pub const STREAM_NODES: &[&str] = &["canvas", "image", "text", "markdown"];

/// One node `{type, id, props, bind?, stream?, children}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Node {
    #[serde(rename = "type")]
    pub kind: String,
    pub id: String,
    #[serde(default)]
    pub props: serde_json::Map<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
}

impl Node {
    /// Whether this hub's vocabulary knows the type.
    pub fn known(&self) -> bool {
        NODE_TYPES.contains(&self.kind.as_str())
    }

    /// The stream it is bound to, as a node field or a prop.
    pub fn stream_name(&self) -> Option<&str> {
        self.stream
            .as_deref()
            .or_else(|| self.props.get("stream").and_then(|v| v.as_str()))
    }
}

/// One panel in `ui.register`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Panel {
    pub id: String,
    pub slot: Slot,
    pub title: String,
    pub icon: String,
    pub tree: Node,
}

fn longest_string(v: &serde_json::Value) -> usize {
    match v {
        serde_json::Value::String(s) => s.len(),
        serde_json::Value::Array(a) => a.iter().map(longest_string).max().unwrap_or(0),
        serde_json::Value::Object(o) => o.values().map(longest_string).max().unwrap_or(0),
        _ => 0,
    }
}

/// Whether `opens` is a button target: `page`, `page#<node id>` or `settings` (spec v1.4),
/// `apps` (the Apps page, at the module's own row) or `panel:<id>` (one of the module's own
/// `page` panels, spec v1.31), with `#<node id>` for a node in it (spec v1.32), or
/// `here#<node id>` for a node of the button's own panel (spec v1.35). (`child:<id>`, v1.56, is
/// told apart by [`child_opens`] and checked with the button: it is for a page panel only.)
pub fn opens_ok(opens: &str) -> bool {
    let node_ok = |n: &str| !n.is_empty() && n.len() <= 128 && !n.contains('#');
    if let Some(panel) = opens.strip_prefix("panel:") {
        return match panel.split_once('#') {
            None => crate::module::item_id_ok(panel),
            Some((id, node)) => crate::module::item_id_ok(id) && node_ok(node),
        };
    }
    match opens.split_once('#') {
        None => matches!(opens, "page" | "settings" | "apps"),
        Some(("page" | "here", node)) => node_ok(node),
        Some(_) => false,
    }
}

/// Whether `v` is a size or aspect (spec v1.5): a number above 0.
fn positive(v: &serde_json::Value) -> bool {
    v.as_f64().is_some_and(|n| n.is_finite() && n > 0.0)
}

/// The least and the most lines a streamed text's `rows` may ask for (§5.4, v1.35).
pub const STREAM_ROWS: (u64, u64) = (6, 60);

/// Checks the v1.5 props of one node (§5.2, §5.4): a `canvas` declares its `width` and `height`
/// and an `image` its `aspect` and `width` as numbers above 0; an image's `scaling` is a string;
/// a text's `mono` is a boolean; a streamed text's `rows` is a whole number within
/// [`STREAM_ROWS`] (v1.35); a stream node's `stale_after_ms` is a whole number above 0; a
/// streamed `image` has a non-empty `label`.
fn check_stream_props(node: &Node) -> Result<(), String> {
    let sizes: &[&str] = match node.kind.as_str() {
        "canvas" => &["width", "height"],
        "image" => &["aspect", "width"],
        _ => &[],
    };
    for key in sizes {
        if node.props.get(*key).is_some_and(|v| !positive(v)) {
            return Err(format!("{key} is a number above 0"));
        }
    }
    if node.kind == "image" && node.props.get("scaling").is_some_and(|v| !v.is_string()) {
        return Err("scaling is a string".into());
    }
    if node.kind == "text" && node.props.get("mono").is_some_and(|v| !v.is_boolean()) {
        return Err("mono is true or false".into());
    }
    if matches!(node.kind.as_str(), "text" | "markdown") {
        if let Some(rows) = node.props.get("rows") {
            if node.stream_name().is_none() {
                return Err("rows is for a streamed text".into());
            }
            let (low, high) = STREAM_ROWS;
            if !rows.as_u64().is_some_and(|n| (low..=high).contains(&n)) {
                return Err(format!("rows is a whole number from {low} to {high}"));
            }
        }
    }
    if STREAM_NODES.contains(&node.kind.as_str()) {
        if let Some(ms) = node.props.get("stale_after_ms") {
            if !ms.as_u64().is_some_and(|ms| ms > 0) {
                return Err("stale_after_ms is a whole number of milliseconds above 0".into());
            }
        }
    }
    if node.kind == "image" && node.stream_name().is_some() {
        let label = node.props.get("label").and_then(|l| l.as_str());
        if !label.is_some_and(|l| !l.trim().is_empty()) {
            return Err("a streamed image needs a label".into());
        }
    }
    Ok(())
}

/// Whether `v` is a colour as a swatch writes it: `#rrggbb`.
fn hex_colour(v: &str) -> bool {
    v.strip_prefix('#')
        .is_some_and(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Checks the v1.31 props of a `slider` and a `color` (§5.2): a slider's `name`, `suffix` and
/// `commit` are strings and its `step` a number above 0; a colour's `label` and `name` are
/// strings, its `picker` a boolean and its `swatches` a list of `{name, value}`, each with a
/// non-empty name and a `#rrggbb` value.
fn check_control_props(node: &Node) -> Result<(), String> {
    let strings: &[&str] = match node.kind.as_str() {
        "slider" => &["name", "suffix", "commit"],
        "color" => &["label", "name"],
        _ => return Ok(()),
    };
    for key in strings {
        if node.props.get(*key).is_some_and(|v| !v.is_string()) {
            return Err(format!("{key} is a string"));
        }
    }
    if node.kind == "slider" {
        if node.props.get("step").is_some_and(|v| !positive(v)) {
            return Err("step is a number above 0".into());
        }
        return Ok(());
    }
    if node.props.get("picker").is_some_and(|v| !v.is_boolean()) {
        return Err("picker is true or false".into());
    }
    let swatch = |s: &serde_json::Value| {
        let text = |key: &str| s.get(key).and_then(|v| v.as_str());
        text("name").is_some_and(|n| !n.trim().is_empty()) && text("value").is_some_and(hex_colour)
    };
    if let Some(list) = node.props.get("swatches") {
        if !list.as_array().is_some_and(|a| a.iter().all(swatch)) {
            return Err("swatches is a list of {name, value} with #rrggbb values".into());
        }
    }
    Ok(())
}

/// Checks the v1.43 `indent` prop of a `label` (§5.2): the whole number 1 or 2.
fn check_indent(node: &Node) -> Result<(), String> {
    if node.kind != "label" {
        return Ok(());
    }
    match node.props.get("indent") {
        None => Ok(()),
        Some(v) if matches!(v.as_u64(), Some(1 | 2)) => Ok(()),
        Some(_) => Err("indent is 1 or 2".into()),
    }
}

/// Checks the v1.53 `gap` prop of a `column` (§5.2): the string "tight".
fn check_gap(node: &Node) -> Result<(), String> {
    if node.kind != "column" {
        return Ok(());
    }
    match node.props.get("gap") {
        None => Ok(()),
        Some(v) if v.as_str() == Some("tight") => Ok(()),
        Some(_) => Err("gap on a column is \"tight\"; write it that way or leave gap out".into()),
    }
}

/// Checks the v1.55 `asks` prop of a `column` (§5.2): a boolean. On any other node it is ignored.
fn check_asks(node: &Node) -> Result<(), String> {
    if node.kind != "column" {
        return Ok(());
    }
    match node.props.get("asks") {
        Some(v) if !v.is_boolean() => Err("asks is true or false (leave it out for false)".into()),
        _ => Ok(()),
    }
}

/// Checks the v1.45 `repick` prop of a `choice` (§5.2): a boolean.
fn check_repick(node: &Node) -> Result<(), String> {
    if node.kind != "choice" {
        return Ok(());
    }
    match node.props.get("repick") {
        Some(v) if !v.is_boolean() => {
            Err("repick is true or false (leave it out for false)".into())
        }
        _ => Ok(()),
    }
}

/// Checks the v1.46 `activity` prop of a `text_input` (§5.2): a boolean, never on a `secret`
/// field (what is typed there is not the hub's to report on).
fn check_activity(node: &Node) -> Result<(), String> {
    if node.kind != "text_input" {
        return Ok(());
    }
    match node.props.get("activity") {
        None => Ok(()),
        Some(v) if !v.is_boolean() => {
            Err("activity is true or false (leave it out for false)".into())
        }
        Some(v)
            if v == &serde_json::Value::Bool(true)
                && node.props.get("secret") == Some(&serde_json::Value::Bool(true)) =>
        {
            Err("a secret field has no activity (leave it out)".into())
        }
        Some(_) => Ok(()),
    }
}

/// What an image's `opens` starts with (§5.2, v1.49): the child page of its own app.
pub const CHILD_OPENS: &str = "child:";

/// The child id in an image's `opens` value `child:<id>` (v1.49): `a-z`, `0-9` and `-`, 1 to 64,
/// the same ids as a list row's. `None` for anything else: a path, a URL, another form.
pub fn child_opens(value: &str) -> Option<&str> {
    value
        .strip_prefix(CHILD_OPENS)
        .filter(|id| crate::children::id_ok(id))
}

/// Checks the v1.49 `opens` prop of an `image` (§5.2): `child:<id>` on a `page` panel, on an
/// image with a `hash` (not a stream). Another node type ignores it (a button's `opens` is checked with the button, v1.56).
fn check_image_opens(slot: Slot, node: &Node) -> Result<(), String> {
    if node.kind != "image" {
        return Ok(());
    }
    let Some(v) = node.props.get("opens") else {
        return Ok(());
    };
    if v.as_str().and_then(child_opens).is_none() {
        return Err(concat!(
            "opens on an image is child:<id>, with an id of 1 to 64 of a-z, 0-9 and -; ",
            "write it that way or leave opens out"
        )
        .into());
    }
    if slot != Slot::Page {
        return Err("opens on an image is for a page panel; leave opens out here".into());
    }
    if node.stream_name().is_some() {
        return Err("opens is for a still picture, not a stream; leave opens out".into());
    }
    Ok(())
}

/// Checks the v1.31 `secret` prop of a `text_input` (§5.2): it is a boolean, and a field with
/// `secret: true` has no `value` and is not `multiline`.
fn check_secret_props(node: &Node) -> Result<(), String> {
    if node.kind != "text_input" {
        return Ok(());
    }
    let Some(secret) = node.props.get("secret") else {
        return Ok(());
    };
    match secret.as_bool() {
        None => Err("secret is true or false".into()),
        Some(false) => Ok(()),
        Some(true) if node.props.contains_key("value") => Err("a secret field has no value".into()),
        Some(true) if node.props.get("multiline") == Some(&serde_json::Value::Bool(true)) => {
            Err("a secret field is not multiline".into())
        }
        Some(true) => Ok(()),
    }
}

/// Checks the v1.32 `send` prop of a `text_input` (§5.2): the words of the hub's own button, a
/// string with something in it. Since v1.35 the field may be of one line; never a `secret` one,
/// which has the hub's own button.
fn check_send_props(node: &Node) -> Result<(), String> {
    if node.kind != "text_input" {
        return Ok(());
    }
    let Some(send) = node.props.get("send") else {
        return Ok(());
    };
    if !send.as_str().is_some_and(|s| !s.trim().is_empty()) {
        Err("send is the button's words".into())
    } else if node.props.get("secret") == Some(&serde_json::Value::Bool(true)) {
        Err("a secret field has no send".into())
    } else {
        Ok(())
    }
}

/// Where a node stands in its panel's tree, for the props that care.
#[derive(Clone, Copy, Default)]
struct Place {
    /// The root.
    root: bool,
    /// The root or the root's only child: where a `split` may be.
    top: bool,
    /// The first child of that `split`.
    pane: bool,
}

/// The `split` of a page tree, where one may be (§5.2, spec v1.34): the root, or its only child.
pub fn page_split(root: &Node) -> Option<&Node> {
    match &root.children[..] {
        _ if root.kind == "split" => Some(root),
        [only] if only.kind == "split" => Some(only),
        _ => None,
    }
}

/// Checks the v1.33 `follow_end` prop (§5.2): a boolean, on the root of a `page` panel's tree
/// or (v1.34) on the first child of its `split`.
fn check_follow_end(slot: Slot, place: Place, node: &Node) -> Result<(), String> {
    match node.props.get("follow_end") {
        None => Ok(()),
        Some(_) if !(place.root || place.pane) || slot != Slot::Page => {
            Err("follow_end is for the root of a page panel or the first pane of its split".into())
        }
        Some(v) if !v.is_boolean() => Err("follow_end is true or false".into()),
        Some(_) => Ok(()),
    }
}

/// Whether `v` is a string of `max` characters at most with something in it.
fn short_words(v: &serde_json::Value, max: usize) -> bool {
    v.as_str()
        .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= max)
}

/// Checks the v1.34 `split` node (§5.2): two children, at the top of a `page` tree; `ratio` is a
/// number from 0.2 to 0.8, `name` a string and `hide` short words.
fn check_split(slot: Slot, place: Place, node: &Node) -> Result<(), String> {
    if node.kind != "split" {
        return Ok(());
    }
    if slot != Slot::Page || !place.top {
        return Err("a split is the root of a page panel or the root's only child".into());
    }
    if node.children.len() != 2 {
        return Err("a split has two children".into());
    }
    let (low, high) = SPLIT_RATIO;
    if node
        .props
        .get("ratio")
        .is_some_and(|r| !r.as_f64().is_some_and(|r| (low..=high).contains(&r)))
    {
        return Err(format!("ratio is a number from {low} to {high}"));
    }
    if node.props.get("name").is_some_and(|v| !v.is_string()) {
        return Err("name is a string".into());
    }
    if node
        .props
        .get("hide")
        .is_some_and(|v| !short_words(v, SPLIT_HIDE_CHARS))
    {
        return Err(format!(
            "hide is up to {SPLIT_HIDE_CHARS} characters of words"
        ));
    }
    Ok(())
}

/// Checks the v1.34 `diff` node (§5.2): `lines` is a list of `[kind, text]`, `start` two whole
/// numbers and `name` a string. The line and text caps are `ui.limits` ([`diff_over`]).
fn check_diff(node: &Node) -> Result<(), String> {
    if node.kind != "diff" {
        return Ok(());
    }
    let line = |l: &serde_json::Value| {
        l.as_array().is_some_and(|p| {
            p.len() == 2
                && p[0].as_str().is_some_and(|k| DIFF_KINDS.contains(&k))
                && p[1].is_string()
        })
    };
    if !node
        .props
        .get("lines")
        .and_then(|l| l.as_array())
        .is_some_and(|l| l.iter().all(line))
    {
        return Err("lines is a list of [kind, text] with kind add, del, same or gap".into());
    }
    let number = |n: &serde_json::Value| n.as_u64().is_some_and(|n| n <= u64::from(u32::MAX));
    if node.props.get("start").is_some_and(|s| {
        !s.as_array()
            .is_some_and(|s| s.len() == 2 && s.iter().all(number))
    }) {
        return Err("start is [old, new] line numbers".into());
    }
    if node.props.get("name").is_some_and(|v| !v.is_string()) {
        return Err("name is a string".into());
    }
    Ok(())
}

/// Which cap a `diff` node is over (§5.5, spec v1.34), if any: its lines, or their text together.
fn diff_over(node: &Node, limits: &Limits) -> Option<&'static str> {
    let lines = node.props.get("lines")?.as_array()?;
    if lines.len() > DIFF_LINES {
        return Some("diff lines");
    }
    let text: usize = lines
        .iter()
        .filter_map(|l| l.get(1).and_then(|t| t.as_str()))
        .map(str::len)
        .sum();
    (text > limits.text_bytes).then_some("diff text")
}

/// Checks the v1.34 `report` prop of `tabs` and `home` prop of `text_input` (§5.2): booleans.
fn check_marks(node: &Node) -> Result<(), String> {
    let keys: &[&str] = match node.kind.as_str() {
        "tabs" => &["report", "keys"],
        "text_input" => &["home"],
        _ => &[],
    };
    for key in keys {
        if node.props.get(*key).is_some_and(|v| !v.is_boolean()) {
            return Err(format!("{key} is true or false"));
        }
    }
    Ok(())
}

/// Checks the v1.34 `pick` and `pick_title` props of a `button` (§5.2): `pick` is `"folder"`, on
/// a `page` panel; `pick_title` is short words.
fn check_pick(slot: Slot, node: &Node) -> Result<(), String> {
    if let Some(pick) = node.props.get("pick") {
        if slot != Slot::Page {
            return Err("pick is for a page panel".into());
        }
        if pick.as_str() != Some("folder") {
            return Err("pick is \"folder\"".into());
        }
    }
    if node
        .props
        .get("pick_title")
        .is_some_and(|v| !short_words(v, PICK_TITLE_CHARS))
    {
        return Err(format!(
            "pick_title is up to {PICK_TITLE_CHARS} characters of words"
        ));
    }
    Ok(())
}

/// Checks the v1.40 `new` and `group` props of a `button` (§5.2): `new` is `true`, on a `page`
/// panel; `group` is a group id, and only with `new`.
fn check_new(slot: Slot, node: &Node) -> Result<(), String> {
    if let Some(new) = node.props.get("new") {
        if slot != Slot::Page {
            return Err("new is for a page panel".into());
        }
        if new.as_bool() != Some(true) {
            return Err("new is true".into());
        }
    }
    if let Some(group) = node.props.get("group") {
        if node.props.get("new").is_none() {
            return Err("group goes with new".into());
        }
        if !group.as_str().is_some_and(crate::children::id_ok) {
            return Err("group is a group id: 1 to 64 of a-z, 0-9 and -".into());
        }
    }
    Ok(())
}

/// Checks the v1.4, v1.5, v1.29 and v1.31 to v1.35 props of one node (§5.2): `tone` is a string; a
/// button's `disabled` is a boolean; a button has at most one of `opens` (a target of its own
/// module), `action` (an action id), `launch` (a `[[launch]]` id, on the `page` panel only) and
/// `pick`; the v1.34 nodes and props;
/// the stream and size props of [`check_stream_props`]. `actions` and `launches` are the module's
/// `[[actions]]` and `[[launch]]` ids, when known; an unknown one is `ui.action` or `ui.launch`.
fn check_props(
    panel: &str,
    slot: Slot,
    place: Place,
    node: &Node,
    actions: Option<&[String]>,
    launches: Option<&[String]>,
) -> Result<(), Error> {
    let bad = |what: String| fail(ErrorId::UiProp, format!("{panel}/{}: {what}", node.id));
    if let Some(tone) = node.props.get("tone") {
        if !tone.is_string() {
            return bad("tone is a string".into());
        }
    }
    check_stream_props(node)
        .and_then(|()| check_follow_end(slot, place, node))
        .and_then(|()| check_split(slot, place, node))
        .and_then(|()| check_diff(node))
        .and_then(|()| check_marks(node))
        .and_then(|()| check_control_props(node))
        .and_then(|()| check_indent(node))
        .and_then(|()| check_gap(node))
        .and_then(|()| check_asks(node))
        .and_then(|()| check_image_opens(slot, node))
        .and_then(|()| check_repick(node))
        .and_then(|()| check_activity(node))
        .and_then(|()| check_secret_props(node))
        .and_then(|()| check_send_props(node))
        .or_else(bad)?;
    if node.kind != "button" {
        return Ok(());
    }
    if node.props.get("disabled").is_some_and(|d| !d.is_boolean()) {
        return bad("disabled is true or false".into());
    }
    let opens = node.props.get("opens");
    let action = node.props.get("action");
    let launch = node.props.get("launch");
    let pick = node.props.get("pick");
    let new = node.props.get("new");
    if [opens, action, launch, pick, new].iter().flatten().count() > 1 {
        return bad("a button has one of opens, action, launch, pick and new".into());
    }
    check_pick(slot, node).or_else(bad)?;
    check_new(slot, node).or_else(bad)?;
    if let Some(l) = launch {
        if slot != Slot::Page {
            return bad("launch is for a page panel".into());
        }
        let Some(l) = l.as_str().filter(|l| crate::module::item_id_ok(l)) else {
            return bad(format!("launch {l} is not a launch id"));
        };
        if launches.is_some_and(|known| !known.iter().any(|k| k == l)) {
            return fail(
                ErrorId::UiLaunch,
                format!("{panel}/{}: no [[launch]] entry {l:?}", node.id),
            );
        }
    }
    if let Some(o) = opens {
        // (v1.56) `child:<id>`: the child page of the app's own list row, as an image's `opens`
        // does (v1.49); only on a page panel.
        if o.as_str().and_then(child_opens).is_some() {
            if slot != Slot::Page {
                return bad("opens child:<id> is for a page panel; leave opens out here".into());
            }
        } else if !o.as_str().is_some_and(opens_ok) {
            return bad(format!(
                "opens {o} is not page, page#<node>, here#<node>, settings, apps, \
                 panel:<id>[#<node>] or child:<id>"
            ));
        }
    }
    if let Some(a) = action {
        let Some(a) = a.as_str().filter(|a| crate::module::item_id_ok(a)) else {
            return bad(format!("action {a} is not an action id"));
        };
        if actions.is_some_and(|known| !known.iter().any(|k| k == a)) {
            return fail(
                ErrorId::UiAction,
                format!("{panel}/{}: no [[actions]] entry {a:?}", node.id),
            );
        }
    }
    Ok(())
}

/// Checks one panel's tree against `limits` (§5.5). A `tile` is held to the smaller of `limits`
/// and [`TILE_LIMITS`], with at most [`TILE_BUTTONS`] buttons (spec v1.4).
pub fn validate(panel: &Panel, limits: &Limits) -> Result<(), Error> {
    validate_with(panel, limits, None)
}

/// [`validate`], also checking each button's `action` against the module's `[[actions]]` ids
/// when they are known (spec v1.4).
pub fn validate_with(
    panel: &Panel,
    limits: &Limits,
    actions: Option<&[String]>,
) -> Result<(), Error> {
    validate_known(panel, limits, actions, None)
}

/// [`validate_with`], also checking each button's `launch` against the module's `[[launch]]`
/// ids when they are known (spec v1.29).
pub fn validate_known(
    panel: &Panel,
    limits: &Limits,
    actions: Option<&[String]>,
    launches: Option<&[String]>,
) -> Result<(), Error> {
    let tile = panel.slot == Slot::Tile;
    let limits = &if tile {
        Limits {
            nodes: limits.nodes.min(TILE_LIMITS.nodes),
            depth: limits.depth.min(TILE_LIMITS.depth),
            text_bytes: limits.text_bytes.min(TILE_LIMITS.text_bytes),
            canvas_shapes: limits.canvas_shapes.min(TILE_LIMITS.canvas_shapes),
            table_rows: limits.table_rows.min(TILE_LIMITS.table_rows),
            // No stream in a tile (spec v1.5): the tile cap is 0, the smallest there is.
            streams: TILE_LIMITS.streams,
        }
    } else {
        *limits
    };
    let mut nodes = 0;
    let mut streams = 0;
    let mut buttons = 0;
    let mut homes = 0;
    let mut keyed = 0;
    let split = page_split(&panel.tree);
    let pane = split.and_then(|s| s.children.first());
    let mut stack = vec![(&panel.tree, 1usize)];
    while let Some((node, depth)) = stack.pop() {
        nodes += 1;
        let over = |what: &str| {
            fail(
                ErrorId::UiLimits,
                format!("{}: {what} over the cap", panel.id),
            )
        };
        if nodes > limits.nodes {
            return over("nodes");
        }
        if depth > limits.depth {
            return over("depth");
        }
        let text = node.props.values().map(longest_string).max().unwrap_or(0);
        if text > limits.text_bytes {
            return over("text");
        }
        if node.kind == "canvas" && node.children.len() > limits.canvas_shapes {
            return over("canvas shapes");
        }
        if node.kind == "table" {
            let rows = node
                .props
                .get("rows")
                .and_then(|r| r.as_array())
                .map_or(0, Vec::len);
            if rows > limits.table_rows {
                return over("table rows");
            }
        }
        if node.stream_name().is_some() {
            streams += 1;
            if streams > limits.streams {
                return over("streams");
            }
        }
        if node.kind == "button" {
            buttons += 1;
            if tile && buttons > TILE_BUTTONS {
                return over("tile buttons");
            }
        }
        if node.kind == "diff" {
            if let Some(what) = diff_over(node, limits) {
                return over(what);
            }
        }
        let place = Place {
            root: depth == 1,
            top: split.is_some_and(|s| std::ptr::eq(s, node)),
            pane: pane.is_some_and(|p| std::ptr::eq(p, node)),
        };
        check_props(&panel.id, panel.slot, place, node, actions, launches)?;
        if node.kind == "text_input" && node.props.get("home") == Some(&true.into()) {
            homes += 1;
            if homes > 1 {
                return fail(
                    ErrorId::UiProp,
                    format!("{}/{}: one field of a panel is home", panel.id, node.id),
                );
            }
        }
        if node.kind == "tabs" && node.props.get("keys") == Some(&true.into()) {
            keyed += 1;
            if keyed > 1 {
                return fail(
                    ErrorId::UiProp,
                    format!("{}/{}: one tabs of a panel has keys", panel.id, node.id),
                );
            }
        }
        stack.extend(node.children.iter().map(|c| (c, depth + 1)));
    }
    Ok(())
}

/// `ui.register` params (§5.1, §8.8).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Register {
    pub instance: String,
    pub panels: Vec<serde_json::Value>,
}

/// One rejected panel in the `ui.register` result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Rejected {
    pub panel: String,
    pub error: String,
}

/// What `ui.register` does with each panel: the registered ones, and the rejected ones with
/// their id. `declared` is the module's `[[ui.panels]]` ids, when known.
pub fn register(
    params: &Register,
    declared: Option<&[String]>,
    limits: &Limits,
) -> (Vec<Panel>, Vec<Rejected>) {
    register_with(params, declared, None, limits)
}

/// [`register`], also checking each button's `action` against the module's `[[actions]]` ids
/// (`actions`), when known (spec v1.4, `ui.action`).
pub fn register_with(
    params: &Register,
    declared: Option<&[String]>,
    actions: Option<&[String]>,
    limits: &Limits,
) -> (Vec<Panel>, Vec<Rejected>) {
    register_known(params, declared, actions, None, limits)
}

/// [`register_with`], also checking each button's `launch` against the module's `[[launch]]`
/// ids (`launches`), when known (spec v1.29, `ui.launch`).
pub fn register_known(
    params: &Register,
    declared: Option<&[String]>,
    actions: Option<&[String]>,
    launches: Option<&[String]>,
    limits: &Limits,
) -> (Vec<Panel>, Vec<Rejected>) {
    let mut ok = Vec::new();
    let mut rejected = Vec::new();
    for value in &params.panels {
        let name = value
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let reject = |id: ErrorId| Rejected {
            panel: name.clone(),
            error: id.id().to_string(),
        };
        if declared.is_some_and(|d| !d.contains(&name)) {
            rejected.push(reject(ErrorId::UiUndeclared));
            continue;
        }
        // A tree nested past the cap is rejected before it is read into nodes (each node is an
        // object inside a `children` array: two levels). An unreadable tree counts as over a cap.
        if json_depth(value) > 2 * limits.depth + 2 {
            rejected.push(reject(ErrorId::UiLimits));
            continue;
        }
        match serde_json::from_value::<Panel>(value.clone()) {
            Ok(panel) => match validate_known(&panel, limits, actions, launches) {
                Ok(()) => ok.push(panel),
                Err(e) => rejected.push(reject(e.id)),
            },
            Err(_) => rejected.push(reject(ErrorId::UiLimits)),
        }
    }
    (ok, rejected)
}

/// How deeply `value` nests, counted without recursion.
pub fn json_depth(value: &serde_json::Value) -> usize {
    let mut deepest = 0;
    let mut stack = vec![(value, 1usize)];
    while let Some((v, d)) = stack.pop() {
        deepest = deepest.max(d);
        match v {
            serde_json::Value::Array(a) => stack.extend(a.iter().map(|c| (c, d + 1))),
            serde_json::Value::Object(o) => stack.extend(o.values().map(|c| (c, d + 1))),
            _ => {}
        }
    }
    deepest
}

/// Bracket nesting a hub accepts in one message before parsing it.
pub const MAX_MESSAGE_NESTING: usize = 128;

/// Parses one wire message. The text's nesting is counted first, without recursion, and a message
/// over [`MAX_MESSAGE_NESTING`] is refused as `ui.limits` before any recursive parser sees it, so
/// a hostile frame cannot overflow the stack. serde_json's own limit is off because the count
/// above already bounds it (a panel tree at the depth cap nests about 2 * 32 + 2 plus the envelope).
pub fn parse_message(text: &str) -> Result<serde_json::Value, String> {
    let (mut depth, mut deepest, mut in_string, mut escaped) = (0usize, 0usize, false, false);
    for b in text.bytes() {
        if in_string {
            match (escaped, b) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => in_string = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'[' | b'{' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    if deepest > MAX_MESSAGE_NESTING {
        return Err(format!(
            "ui.limits: message nests {deepest} deep, over {MAX_MESSAGE_NESTING}"
        ));
    }
    let mut de = serde_json::Deserializer::from_str(text);
    de.disable_recursion_limit();
    let value = serde::Deserialize::deserialize(&mut de).map_err(|e| e.to_string())?;
    de.end().map_err(|e| e.to_string())?;
    Ok(value)
}
