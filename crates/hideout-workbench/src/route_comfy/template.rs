//! A template for one video model (plan G4d, `g4-plan.md` 2.7, `video-model-swap.md` 2.4): the
//! graph the service runs, the slots a job may fill, and what ties it to its model entry. The
//! job client picks it by `entry.template` and never by an id or a file name.
//!
//! [`prepare`] is the only way a graph leaves here, and it refuses (with a reason for the log,
//! never for the user) unless:
//! - the template's `audio` equals the entry's `sound`;
//! - every model loader in the graph names a file that belongs to the entry;
//! - every node's class is in the pinned list (an empty list refuses everything: the list is
//!   recorded after the install, and a template is not trusted before it is);
//! - every slot value is declared, of its kind and within its bounds, and no slot sits on a loader
//!   or on a file-name input (a job never sets a path);
//! - the progress node, when named, exists.
//!
//! Every `filename_prefix` input in the graph must be one the template lists as its own; the client then
//! sets each to `hw/<job>`, whatever the template held. An unlisted one refuses the template.

use std::collections::HashSet;

use serde_json::{Map, Value};

use super::pin::VideoModel;

/// The sub-folder of ComfyUI's output folder the client makes every file land in.
pub const OUT_SUB: &str = "hw";
/// The most nodes a graph may have.
pub const MAX_NODES: usize = 500;

/// One input of one node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct At {
    pub node: String,
    pub input: String,
}

/// What a slot takes.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Int {
        min: i64,
        max: i64,
    },
    Float {
        min: f64,
        max: f64,
    },
    /// Free text of at most `max` characters (the description).
    Text {
        max: usize,
    },
    /// One of these words.
    Choice(Vec<String>),
}

/// A value a job may set.
#[derive(Debug, Clone, PartialEq)]
pub struct Slot {
    pub name: String,
    pub at: At,
    pub kind: Kind,
}

/// A model loader node's input and the file it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loader {
    pub at: At,
    pub file: String,
}

/// One template, as the shipped template data gives it (a later slice reads the files; tests
/// build them).
#[derive(Debug, Clone, PartialEq)]
pub struct Template {
    pub id: String,
    /// API format: node id to `{class_type, inputs}`.
    pub graph: Value,
    pub slots: Vec<Slot>,
    pub loaders: Vec<Loader>,
    /// The inputs that name an output file: set to `hw/<job>` for each.
    pub prefixes: Vec<At>,
    /// The sampler node whose steps become the job's fraction.
    pub progress_node: Option<String>,
    /// Whether the graph makes sound.
    pub audio: bool,
}

/// Where the shipped templates come from.
pub trait Templates: Send + Sync {
    fn get(&self, id: &str) -> Option<Template>;
}

/// A graph ready to submit.
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    pub graph: Value,
    pub progress_node: Option<String>,
    pub loaders: Vec<Loader>,
}

/// Fills the template for `entry`'s job `job` with `values` (slot name, value).
pub fn prepare(
    t: &Template,
    entry: &VideoModel,
    files: &HashSet<&str>,
    classes: &HashSet<&str>,
    job: &str,
    values: &[(String, Value)],
) -> Result<Prepared, &'static str> {
    if t.audio != entry.sound {
        return Err("its sound flag differs from the model's");
    }
    let mut graph = t.graph.clone();
    let nodes = graph.as_object_mut().ok_or("graph is not an object")?;
    if nodes.is_empty() || nodes.len() > MAX_NODES {
        return Err("graph has no nodes or too many");
    }
    for n in nodes.values() {
        let class = n
            .get("class_type")
            .and_then(Value::as_str)
            .ok_or("a node has no class")?;
        if !classes.contains(class) {
            return Err("a node's class is not in the pinned list");
        }
        if !n.get("inputs").is_some_and(Value::is_object) {
            return Err("a node has no inputs");
        }
    }
    // Every input that names an output file is the client's: listed in `prefixes` (and then
    // set to `hw/<job>`), or the template is refused.
    for (id, n) in nodes.iter() {
        if let Some(inputs) = n.get("inputs").and_then(Value::as_object) {
            for k in inputs.keys() {
                let at = At {
                    node: id.clone(),
                    input: k.clone(),
                };
                if k.eq_ignore_ascii_case("filename_prefix") && !t.prefixes.contains(&at) {
                    return Err("a save node's prefix is not the client's");
                }
            }
        }
    }
    for l in &t.loaders {
        if !files.contains(l.file.as_str()) {
            return Err("a loader names a file the model does not have");
        }
        // The loader's input must hold that very name.
        if input(nodes, &l.at)?.as_str() != Some(l.file.as_str()) {
            return Err("a loader's input is not the file it says");
        }
    }
    let locked = |at: &At| t.loaders.iter().any(|l| &l.at == at) || t.prefixes.contains(at);
    let mut seen = HashSet::new();
    for s in &t.slots {
        if locked(&s.at) || s.at.input.to_ascii_lowercase().contains("path") {
            return Err("a slot sits on a file input");
        }
        if !seen.insert(s.name.as_str()) {
            return Err("a slot name is used twice");
        }
        input(nodes, &s.at)?;
    }
    if let Some(p) = &t.progress_node {
        if !nodes.contains_key(p) {
            return Err("the progress node is not in the graph");
        }
    }
    let mut given = HashSet::new();
    for (name, v) in values {
        let s = t
            .slots
            .iter()
            .find(|s| &s.name == name)
            .ok_or("a value for a slot the template does not have")?;
        if !given.insert(name.as_str()) {
            return Err("a slot is given twice");
        }
        fits(&s.kind, v)?;
        *input_mut(nodes, &s.at)? = v.clone();
    }
    let prefix = format!("{OUT_SUB}/{job}");
    for at in &t.prefixes {
        *input_mut(nodes, at)? = Value::String(prefix.clone());
    }
    Ok(Prepared {
        graph,
        progress_node: t.progress_node.clone(),
        loaders: t.loaders.clone(),
    })
}

fn input<'a>(nodes: &'a Map<String, Value>, at: &At) -> Result<&'a Value, &'static str> {
    nodes
        .get(&at.node)
        .and_then(|n| n.get("inputs"))
        .and_then(|i| i.get(&at.input))
        .ok_or("a slot or loader names an input the graph does not have")
}

fn input_mut<'a>(
    nodes: &'a mut Map<String, Value>,
    at: &At,
) -> Result<&'a mut Value, &'static str> {
    nodes
        .get_mut(&at.node)
        .and_then(|n| n.get_mut("inputs"))
        .and_then(|i| i.get_mut(&at.input))
        .ok_or("a slot or prefix names an input the graph does not have")
}

fn fits(kind: &Kind, v: &Value) -> Result<(), &'static str> {
    let ok = match kind {
        Kind::Int { min, max } => v.as_i64().is_some_and(|n| (*min..=*max).contains(&n)),
        Kind::Float { min, max } => v
            .as_f64()
            .is_some_and(|n| n.is_finite() && (*min..=*max).contains(&n)),
        Kind::Text { max } => v.as_str().is_some_and(|s| {
            s.chars().count() <= *max
                && !s
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        }),
        Kind::Choice(words) => v.as_str().is_some_and(|s| words.iter().any(|w| w == s)),
    };
    if ok {
        Ok(())
    } else {
        Err("a value is not of its slot's kind or bounds")
    }
}
