//! Hideout panels for a plugin (contract §4.10, §5): a tray tile and a page, sent with
//! `ui.register` and kept current with `ui.patch` through the hub's stdio bridge.
//!
//! [`Panels::show`] takes the whole set of panels every time; it registers them the first time
//! (or when a tree's shape changes) and otherwise sends only the props that changed. Foxglove
//! has no panels and refuses `ui.register`; after that refusal nothing more is sent, so the same
//! plugin runs under both hosts.
//!
//! The builders draw the tile body the contract expects (§5.5, tile caps): one `value` with a
//! `tone`, at most one `label`, one `meter` and one `button`.

use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::Plugin;

/// A message from Hideout for the plugin's panels: a `ui.event` call (with `id`, answer it with
/// [`Plugin::reply`]), a `ui.child.open` call (§5.10; answer it with [`Plugin::answer`]), a
/// `ui.visibility` notification or a `ui.activity` notification (v1.46: a field the plugin marked
/// `activity: true` took the focus or its text changed; `params` has `kind`, never any text).
#[derive(Clone, Debug, PartialEq)]
pub struct UiIn {
    pub method: String,
    pub params: Value,
    pub id: Option<Value>,
}

impl UiIn {
    /// The panel it is about.
    pub fn panel(&self) -> &str {
        self.params
            .get("panel")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// For `ui.event`: the node that was used.
    pub fn node(&self) -> &str {
        self.params
            .get("node")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// For `ui.visibility`: whether the panel is on screen now.
    pub fn visible(&self) -> Option<bool> {
        (self.method == "ui.visibility")
            .then(|| self.params.get("state") == Some(&json!("visible")))
    }
}

/// A `page` tree's root that opens at its end and follows it while it grows (§5.2, v1.33).
pub fn follow_end(mut root: Value) -> Value {
    root["props"]["follow_end"] = Value::Bool(true);
    root
}

/// Marks a `column` as a card that asks (§5.2, v1.55, `hub` 1.19): put it directly in a
/// `follow_end` area. A module that declares `hub = "1.19"` or later gets a card only from this
/// mark; its buttons may sit at any depth. `asks` grants and answers nothing.
pub fn asks(mut column: Value) -> Value {
    column["props"]["asks"] = Value::Bool(true);
    column
}

/// A `split` (§5.2, v1.34, `hub` 1.11): a page in two panes that scroll on their own. It is
/// the root of a `page` tree or the root's only child. `hide` is the words of the hub's button
/// that hides the second pane ("side panes").
pub fn split(id: &str, hide: &str, first: Value, second: Value) -> Value {
    json!({"type": "split", "id": id, "props": {"hide": hide}, "children": [first, second]})
}

/// What one line of a [`diff_lines`] node is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Add,
    Del,
    Same,
    /// Lines left out; its text may say how many.
    Gap,
}

/// A `diff` node (§5.2, v1.34, `hub` 1.11): `name` is its accessible name, `start` the first
/// line's numbers in the old and new file. At most 400 lines and the node text cap.
pub fn diff_lines(
    id: &str,
    name: &str,
    start: Option<(u32, u32)>,
    lines: &[(Line, &str)],
) -> Value {
    let lines: Vec<Value> = lines
        .iter()
        .map(|(kind, text)| {
            let kind = match kind {
                Line::Add => "add",
                Line::Del => "del",
                Line::Same => "same",
                Line::Gap => "gap",
            };
            json!([kind, text])
        })
        .collect();
    let mut node = json!({"type": "diff", "id": id, "props": {"name": name, "lines": lines}});
    if let Some((old, new)) = start {
        node["props"]["start"] = json!([old, new]);
    }
    node
}

/// A `button` whose press opens the hub's folder dialog (§5.2, v1.34, `hub` 1.11): a chosen
/// folder comes back as a `ui.event` of kind `picked`.
pub fn pick_folder(id: &str, label: &str, title: &str) -> Value {
    json!({"type": "button", "id": id,
        "props": {"label": label, "pick": "folder", "pick_title": title}})
}

/// A `tabs` node that tells the module the tab on screen (§5.2, v1.34): a `ui.event` of kind
/// `tab`.
pub fn reporting(mut tabs: Value) -> Value {
    tabs["props"]["report"] = Value::Bool(true);
    tabs
}

/// The `text_input` **Esc** goes to (§5.2, v1.34); one per panel.
pub fn home(mut field: Value) -> Value {
    field["props"]["home"] = Value::Bool(true);
    field
}

/// A `text_input` with the hub's own send button beside it, labelled `words` (§5.2, v1.32).
/// On a field of one line it needs `hub` 1.12 (v1.35); an older hub refuses the whole panel.
pub fn send(mut field: Value, words: &str) -> Value {
    field["props"]["send"] = json!(words);
    field
}

/// A streamed `text` or `markdown` node whose box is `rows` lines high, 6 to 60 (§5.4, v1.35,
/// `hub` 1.12).
pub fn stream_rows(mut node: Value, rows: u8) -> Value {
    node["props"]["rows"] = json!(rows);
    node
}

/// A `tabs` node whose children **Alt+1** to **Alt+9** show (§5.2, v1.35, `hub` 1.12); one per
/// panel.
pub fn keyed(mut tabs: Value) -> Value {
    tabs["props"]["keys"] = Value::Bool(true);
    tabs
}

/// The data of a refused `ui.child.open` that says the thing is gone (§5.10): the hub shows
/// `reason` on the page with its own **Close tab** button.
pub fn child_gone(reason: &str) -> Value {
    json!({"id": "ui.gone", "reason": reason})
}

/// What a tile's button does (contract §5.2, v1.4).
#[derive(Clone, Debug, PartialEq)]
pub enum Press {
    /// A declared `[[actions]]` id: the hub sends it like a key and shows the key chip.
    Action(&'static str),
    /// `page`, `page#<node>`, `settings`, `apps`, `panel:<id>` or `panel:<id>#<node>`: the hub
    /// opens it without a round trip. `apps` and `panel:<id>` need `hub` 1.8, and
    /// `panel:<id>#<node>` needs 1.9; an older hub refuses the whole panel, so send an
    /// [`Press::Event`] button there. `here#<node>` (v1.35, `hub` 1.12) shows that node of the
    /// button's own panel.
    Opens(&'static str),
    /// A `ui.event` click on this node id.
    Event(&'static str),
}

/// A button: its words and what it does.
#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    pub label: String,
    pub press: Press,
}

impl Button {
    pub fn new(label: impl Into<String>, press: Press) -> Button {
        Button {
            label: label.into(),
            press,
        }
    }
}

/// A tile body: the glance, its tone, one sub line, an optional meter and one button.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tile {
    pub value: String,
    pub tone: &'static str,
    pub sub: Option<String>,
    /// `(value, max)`.
    pub meter: Option<(f64, f64)>,
    pub button: Option<Button>,
}

/// A `value` node.
pub fn value(id: &str, text: &str, tone: &str) -> Value {
    json!({"type": "value", "id": id, "props": {"value": text, "tone": tone}})
}

/// A `label` node.
pub fn label(id: &str, text: &str) -> Value {
    json!({"type": "label", "id": id, "props": {"text": text}})
}

/// A `markdown` node.
pub fn markdown(id: &str, text: &str) -> Value {
    json!({"type": "markdown", "id": id, "props": {"text": text}})
}

/// A `button` node.
pub fn button(id: &str, b: &Button) -> Value {
    let mut props = Map::new();
    props.insert("label".into(), json!(b.label));
    let id = match &b.press {
        Press::Action(a) => {
            props.insert("action".into(), json!(a));
            id
        }
        Press::Opens(o) => {
            props.insert("opens".into(), json!(o));
            id
        }
        Press::Event(node) => node,
    };
    json!({"type": "button", "id": id, "props": props})
}

/// A `toggle` node: `label` is drawn beside the switch and is its name; `on` is its value. The
/// hub changes it at once and sends a `ui.event` (`change`, with the new bool); if the module
/// refuses, the hub puts it back and shows the reason (contract §2.4).
pub fn toggle(id: &str, label: &str, on: bool) -> Value {
    json!({"type": "toggle", "id": id, "props": {"label": label, "value": on}})
}

/// A `slider` node from `min` to `max`. `None` is a value nobody has reported: the hub says so
/// in the slider's place, never the minimum (contract §5.2, v1.31). A hub before 1.8 draws such
/// a slider at `min`: send a [`label`] there instead. [`named`] gives it a name
/// apart from `label`; [`stepped`], [`suffixed`] and [`on_release`] add the rest.
pub fn slider(id: &str, label: &str, value: Option<f64>, min: f64, max: f64) -> Value {
    let mut node = json!({"type": "slider", "id": id,
        "props": {"label": label, "min": min, "max": max}});
    if let Some(v) = value {
        node["props"]["value"] = json!(v);
    }
    node
}

/// A `slider` that moves in steps of `step`.
pub fn stepped(mut node: Value, step: f64) -> Value {
    node["props"]["step"] = json!(step);
    node
}

/// A `slider` whose value wears a unit (" %").
pub fn suffixed(mut node: Value, suffix: &str) -> Value {
    node["props"]["suffix"] = json!(suffix);
    node
}

/// A `slider` that sends its value when it is let go (or at each key step), not while it is
/// dragged.
pub fn on_release(mut node: Value) -> Value {
    node["props"]["commit"] = json!("release");
    node
}

/// A `choice` node; `None` is no current value.
pub fn choice(id: &str, label: &str, value: Option<&str>, options: &[&str]) -> Value {
    let mut node = json!({"type": "choice", "id": id,
        "props": {"label": label, "options": options}});
    if let Some(v) = value {
        node["props"]["value"] = json!(v);
    }
    node
}

/// A `color` node: `value` is `#rrggbb` (`None` when unknown), `swatches` are `(name, #rrggbb)`
/// pairs drawn as buttons, and `picker` says whether the colour picker is offered beside them.
pub fn color(
    id: &str,
    label: &str,
    value: Option<&str>,
    swatches: &[(&str, &str)],
    picker: bool,
) -> Value {
    let mut node = json!({"type": "color", "id": id, "props": {"label": label}});
    if let Some(v) = value {
        node["props"]["value"] = json!(v);
    }
    if !swatches.is_empty() {
        node["props"]["swatches"] = swatches
            .iter()
            .map(|(name, value)| json!({"name": name, "value": value}))
            .collect();
    }
    if !picker {
        node["props"]["picker"] = json!(false);
    }
    node
}

/// A `button` node whose id is its own (a dynamic id, one per row) and that sends a `ui.event`
/// click, with no action and nothing to open.
pub fn event_button(id: &str, label: &str) -> Value {
    json!({"type": "button", "id": id, "props": {"label": label}})
}

/// Gives a node an accessible name apart from its visible text ("Let Bandit HUD use your
/// keyboard" for a switch that reads "Allow"). The hub draws `label` and announces `name`.
pub fn named(mut node: Value, name: &str) -> Value {
    node["props"]["name"] = Value::String(name.to_string());
    node
}

/// A `row` node.
pub fn row(id: &str, children: Vec<Value>) -> Value {
    json!({"type": "row", "id": id, "children": children})
}

/// A `section` node with a title.
pub fn section(id: &str, title: &str, children: Vec<Value>) -> Value {
    json!({"type": "section", "id": id, "props": {"title": title}, "children": children})
}

/// A `column` node.
pub fn column(id: &str, children: Vec<Value>) -> Value {
    json!({"type": "column", "id": id, "children": children})
}

impl Tile {
    /// The tile's tree: a `column` with the glance first.
    pub fn tree(&self) -> Value {
        let mut kids = vec![value("glance", &self.value, self.tone)];
        if let Some(sub) = &self.sub {
            kids.push(label("sub", sub));
        }
        if let Some((v, max)) = self.meter {
            kids.push(json!({"type": "meter", "id": "meter", "props": {"value": v, "max": max}}));
        }
        if let Some(b) = &self.button {
            kids.push(button("go", b));
        }
        column("tile", kids)
    }
}

/// One panel for `ui.register`.
pub fn panel(id: &str, slot: &str, title: &str, icon: &str, tree: Value) -> Value {
    json!({"id": id, "slot": slot, "title": title, "icon": icon, "tree": tree})
}

/// The page's "Now" section: the tile's glance at page size, its sub line and its button, plus
/// `more` (at most one more button, contract UX plan).
pub fn now_section(tile: &Tile, more: Vec<Value>) -> Value {
    let mut kids = vec![value("now-value", &tile.value, tile.tone)];
    if let Some(sub) = &tile.sub {
        kids.push(label("now-sub", sub));
    }
    if let Some(b) = &tile.button {
        kids.push(button("now-go", b));
    }
    kids.extend(more);
    section("now", "Now", kids)
}

/// Every node in `tree`, depth first: (id, type, depth, props).
fn flat(tree: &Value) -> Vec<(String, String, usize, Value)> {
    let mut out = Vec::new();
    let mut stack = vec![(tree, 0usize)];
    while let Some((n, d)) = stack.pop() {
        out.push((
            n["id"].as_str().unwrap_or_default().to_string(),
            n["type"].as_str().unwrap_or_default().to_string(),
            d,
            n.get("props").cloned().unwrap_or(json!({})),
        ));
        if let Some(kids) = n.get("children").and_then(Value::as_array) {
            stack.extend(kids.iter().rev().map(|c| (c, d + 1)));
        }
    }
    out
}

/// The `ui.patch` ops that turn `old` into `new`, or `None` when their shape differs (then the
/// panels register again).
pub fn diff(old: &Value, new: &Value) -> Option<Vec<Value>> {
    let (a, b) = (flat(old), flat(new));
    if a.len() != b.len()
        || a.iter()
            .zip(&b)
            .any(|(x, y)| (&x.0, &x.1, x.2) != (&y.0, &y.1, y.2))
    {
        return None;
    }
    let mut ops = Vec::new();
    for (x, y) in a.iter().zip(&b) {
        if x.3 == y.3 {
            continue;
        }
        let mut props = y.3.as_object().cloned().unwrap_or_default();
        for k in x.3.as_object().into_iter().flat_map(|o| o.keys()) {
            props.entry(k.clone()).or_insert(Value::Null);
        }
        ops.push(json!({"op": "set", "node": y.0, "props": props}));
    }
    Some(ops)
}

/// The plugin's panels in Hideout.
pub struct Panels {
    plugin: Arc<Plugin>,
    instance: String,
    shown: Option<Vec<Value>>,
    /// Foxglove refused `ui.register`: no panels here.
    off: bool,
}

impl Panels {
    pub fn new(plugin: Arc<Plugin>) -> Panels {
        Panels {
            plugin,
            instance: format!("pid-{}", std::process::id()),
            shown: None,
            off: false,
        }
    }

    /// Whether the host takes panels (false once Foxglove refused them).
    pub fn on(&self) -> bool {
        !self.off
    }

    /// Shows `panels` (each from [`panel`]): registers when needed, patches otherwise.
    pub fn show(&mut self, panels: Vec<Value>) {
        if self.off || self.shown.as_ref() == Some(&panels) {
            return;
        }
        let patches = self.shown.as_ref().and_then(|old| {
            if old.len() != panels.len() {
                return None;
            }
            let mut all = Vec::new();
            for (o, n) in old.iter().zip(&panels) {
                if (&o["id"], &o["title"], &o["icon"]) != (&n["id"], &n["title"], &n["icon"]) {
                    return None;
                }
                let ops = diff(&o["tree"], &n["tree"])?;
                if !ops.is_empty() {
                    all.push(json!({"panel": n["id"], "ops": ops}));
                }
            }
            Some(all)
        });
        match patches {
            Some(all) => {
                for p in all {
                    if let Err(e) = self.plugin.notify("ui.patch", p) {
                        eprintln!("ui.patch: {e}");
                    }
                }
            }
            None => {
                let params = json!({"instance": self.instance, "panels": panels});
                match self.plugin.call("ui.register", params) {
                    Ok(r) => {
                        if let Some(rej) = r.get("rejected").and_then(Value::as_array) {
                            for x in rej {
                                eprintln!("ui.register: panel rejected: {x}");
                            }
                        }
                    }
                    Err(e) => {
                        // Foxglove has no panels; nothing more to send.
                        eprintln!("ui.register: {e}; panels off");
                        self.off = true;
                        return;
                    }
                }
            }
        }
        self.shown = Some(panels);
    }
}

/// Test helper: the panels of each named state, as one vectors document for the hub's
/// window-free tests (`tests/hideout-vectors/modules/<file>.json`). With `UPDATE_VECTORS=1` the
/// file is written; otherwise it must match, so a plugin's tiles and the hub's tests never drift.
pub fn check_vectors(
    file: &str,
    manifest: (&str, &str, &[String], &[String]),
    states: Vec<(&str, Vec<Value>)>,
) {
    let (id, name, declared, actions) = manifest;
    let doc = json!({
        "module": id,
        "name": name,
        "declared": declared,
        "actions": actions,
        "states": states
            .into_iter()
            .map(|(s, panels)| json!({"state": s, "panels": panels}))
            .collect::<Vec<_>>(),
    });
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/hideout-vectors/modules")
        .join(file);
    let text = serde_json::to_string_pretty(&doc).expect("json") + "\n";
    if std::env::var_os("UPDATE_VECTORS").is_some() {
        std::fs::create_dir_all(path.parent().expect("dir")).expect("vectors dir");
        std::fs::write(&path, &text).expect("write vectors");
        return;
    }
    let on_disk = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        on_disk == text,
        "{} is out of date: run the test with UPDATE_VECTORS=1",
        path.display()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_terminal_builders_set_the_v1_35_props() {
        let field = json!({"type": "text_input", "id": "command", "props": {"label": "Command"}});
        assert_eq!(send(field, "Run")["props"]["send"], "Run");
        let text = json!({"type": "text", "id": "out", "props": {"stream": "tail"}});
        assert_eq!(stream_rows(text, 24)["props"]["rows"], 24);
        let tabs = json!({"type": "tabs", "id": "t", "props": {}, "children": []});
        assert_eq!(keyed(tabs)["props"]["keys"], true);
    }

    #[test]
    fn a_tile_with_the_same_shape_patches_only_what_changed() {
        let a = Tile {
            value: "18:42".into(),
            tone: "active",
            sub: Some("Focus".into()),
            meter: Some((1.0, 10.0)),
            button: Some(Button::new("Pause", Press::Action("pause"))),
        };
        let mut b = a.clone();
        b.value = "18:41".into();
        let ops = diff(&a.tree(), &b.tree()).unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0]["node"], "glance");
        assert_eq!(ops[0]["props"]["value"], "18:41");
        b.button = None;
        assert!(
            diff(&a.tree(), &b.tree()).is_none(),
            "a shape change registers again"
        );
    }

    #[test]
    fn a_toggle_carries_its_label_and_value_and_patches_the_value() {
        let on = toggle("t", "Allow", true);
        assert_eq!(on["type"], "toggle");
        assert_eq!(on["props"]["label"], "Allow");
        assert_eq!(on["props"]["value"], true);
        let ops = diff(&on, &toggle("t", "Allow", false)).unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0]["props"]["value"], false);
        let b = event_button("b:1", "Reconnect");
        assert_eq!(b["props"], json!({"label": "Reconnect"}));
    }

    #[test]
    fn the_control_builders_omit_what_is_unknown() {
        let known = on_release(suffixed(
            stepped(slider("b", "Brightness", Some(68.0), 0.0, 100.0), 1.0),
            " %",
        ));
        assert_eq!(
            known["props"],
            json!({"label": "Brightness", "value": 68.0, "min": 0.0, "max": 100.0,
                "step": 1.0, "suffix": " %", "commit": "release"})
        );
        let unknown = slider("b", "Brightness", None, 0.0, 100.0);
        assert!(unknown["props"].get("value").is_none());
        let ops = diff(&slider("b", "Brightness", Some(1.0), 0.0, 100.0), &unknown).unwrap();
        assert_eq!(ops[0]["props"]["value"], Value::Null);
        assert_eq!(
            choice("c", "Effect", None, &["Solid", "Wave"])["props"],
            json!({"label": "Effect", "options": ["Solid", "Wave"]})
        );
        assert_eq!(
            color(
                "k",
                "Colour",
                Some("#ff7a00"),
                &[("Bandit orange", "#ff7a00")],
                false
            )["props"],
            json!({"label": "Colour", "value": "#ff7a00", "picker": false,
                "swatches": [{"name": "Bandit orange", "value": "#ff7a00"}]})
        );
        assert_eq!(
            color("k", "Colour", None, &[], true)["props"],
            json!({"label": "Colour"})
        );
    }

    #[test]
    fn the_hub_accepts_the_two_pane_builders() {
        let tree = split(
            "s",
            "side panes",
            follow_end(column(
                "talk",
                vec![home(
                    json!({"type": "text_input", "id": "say", "props": {}}),
                )],
            )),
            column(
                "side",
                vec![
                    pick_folder("pick", "Choose folder", "Choose a project folder"),
                    diff_lines(
                        "d",
                        "Changes to list.py",
                        Some((4, 4)),
                        &[(Line::Same, "a"), (Line::Add, "b"), (Line::Gap, "")],
                    ),
                ],
            ),
        );
        let whole = panel("page", "page", "Page", "folder", tree);
        use foxglove_plugin_api::hideout::panel as contract;
        let whole: contract::Panel = serde_json::from_value(whole).unwrap();
        contract::validate(&whole, &contract::LIMITS).unwrap();
    }

    #[test]
    fn a_dropped_prop_is_cleared_with_null() {
        let a = json!({"type": "button", "id": "go", "props": {"label": "x", "action": "t"}});
        let b = json!({"type": "button", "id": "go", "props": {"label": "x"}});
        let ops = diff(&a, &b).unwrap();
        assert_eq!(ops[0]["props"]["action"], Value::Null);
    }
}
