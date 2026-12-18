//! Roles (plan G2a): what a model is for, as data. `models.toml` lists the roles (`[[role]]`: an
//! id, the words the app says it with, and whether the Workbench page wakes it), each model names
//! the roles it serves (`roles`), and a conversation keeps the role it began with. Nothing here
//! branches on a model's name: a third model is one more line of data.
//!
//! What must hold:
//! - A conversation with no role (every one made before G2), an unknown role or an odd value
//!   means the first role in the data, so every older conversation behaves exactly as before.
//! - A start walks only the entries of its own role; it never falls back across roles.
//! - The words of a role are data and are said as "the deep thinker" in sentences; a role with
//!   no words is said by its model's name.
//! - A role is offered on a page only when the last list read shows a model for it: an unknown
//!   is never "offered".

use serde::Deserialize;
use std::sync::Arc;

use super::{glob, LocalSpec, ModelSpec, Residents, Sizes};

/// The longest `words` of a role, in characters.
pub const MAX_WORDS: usize = 40;
/// The most roles the data may list.
pub const MAX_ROLE_TABLE: usize = 8;

/// One role of the models file (`[[role]]`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleSpec {
    /// A short lowercase name, which a model's `roles` names.
    pub id: String,
    /// What the app calls it: "deep thinker". Letters and spaces, 1 to [`MAX_WORDS`] characters.
    #[serde(default)]
    pub words: Option<String>,
    /// The Workbench page with no conversation wakes this role's model when the data says
    /// `page_wakes = "wake"` (at most one role has it).
    #[serde(default)]
    pub wake: bool,
}

/// What the Workbench page with no conversation open wakes: the model the next new conversation
/// would use (`next`, the default), or the role marked `wake` (`wake`). One line of data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PageWakes {
    #[default]
    Next,
    Wake,
}

/// Whether `words` are 1 to [`MAX_WORDS`] letters and spaces, with something that isn't a space.
pub fn words_ok(words: &str) -> bool {
    let n = words.chars().count();
    (1..=MAX_WORDS).contains(&n)
        && words.chars().all(|c| c.is_alphabetic() || c == ' ')
        && words.trim() == words
}

impl LocalSpec {
    /// The role a start means: the one asked when the data lists it, else the first. None only
    /// when the data lists no roles at all (an old copy of the data: no filtering).
    pub fn resolve_role(&self, asked: Option<&str>) -> Option<String> {
        let first = self.role.first()?;
        Some(match asked {
            Some(r) if self.role.iter().any(|x| x.id == r) => r.to_string(),
            _ => first.id.clone(),
        })
    }

    /// The models that serve `role` (resolved as [`LocalSpec::resolve_role`]), in data order.
    /// With no roles in the data, every model.
    pub fn models_of<'a>(&'a self, role: Option<&str>) -> Vec<&'a ModelSpec> {
        let want = self.resolve_role(role);
        self.model
            .iter()
            .filter(|m| want.as_ref().is_none_or(|r| m.roles.contains(r)))
            .collect()
    }

    /// The models that serve `role` and, when `needs_images`, were measured to read pictures
    /// (capability `images`). A picture request never gets a model without it: with none, the
    /// answer is empty, never the text-only list.
    pub fn models_for<'a>(&'a self, role: Option<&str>, needs_images: bool) -> Vec<&'a ModelSpec> {
        self.models_of(role)
            .into_iter()
            .filter(|m| !needs_images || m.capabilities.iter().any(|c| c == "images"))
            .collect()
    }

    /// Whether the model the server calls `id` serves `role` (resolved).
    pub fn serves(&self, id: &str, role: Option<&str>) -> bool {
        let want = self.resolve_role(role);
        match (&want, self.entry_for(id)) {
            (None, _) => true,
            (Some(r), Some(m)) => m.roles.contains(r),
            (Some(_), None) => false,
        }
    }

    /// The first role of the data that the model the server calls `id` serves.
    pub fn role_of_model(&self, id: &str) -> Option<&RoleSpec> {
        let m = self.entry_for(id)?;
        self.role.iter().find(|r| m.roles.contains(&r.id))
    }

    /// How a sentence names a role: its words, else (no words) the name of its first model, else
    /// its id. For a model with no defined role: its name.
    pub fn role_words(&self, role: &str) -> String {
        if let Some(w) = self
            .role
            .iter()
            .find(|r| r.id == role)
            .and_then(|r| r.words.clone())
        {
            return w;
        }
        self.models_of(Some(role))
            .first()
            .map_or_else(|| role.to_string(), |m| m.name.clone())
    }

    /// How a sentence names the model the server calls `id`: its role's words when it has one.
    pub fn model_words(&self, id: &str) -> String {
        match self.role_of_model(id) {
            Some(r) => self.role_words(&r.id),
            None => self
                .entry_for(id)
                .map_or_else(|| id.to_string(), |m| m.name.clone()),
        }
    }

    /// The role the Workbench page with no conversation wakes when the data says so: the one
    /// marked `wake`, else the first.
    pub fn wake_role(&self) -> Option<String> {
        self.role
            .iter()
            .find(|r| r.wake)
            .map(|r| r.id.clone())
            .or_else(|| self.resolve_role(None))
    }
}

/// A role the page offers: its words, and the model the server lists for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offered {
    pub id: String,
    pub words: Option<String>,
    /// The server's id of the model a start would use (the first of the role's entries that the
    /// last list shows).
    pub model: String,
    /// What the data says a switch to it takes, in seconds (the entry's `switch_s`).
    pub switch_s: Option<u64>,
    /// The quickest measured switch (`switch_min_s`); None is not measured, never 0.
    pub switch_min_s: Option<u64>,
    /// The slowest measured switch (`switch_max_s`); None is not measured, never 0.
    pub switch_max_s: Option<u64>,
}

/// What the page needs to say which roles are offered, without the route's lock (a load can
/// hold it for minutes): the route's data and the cell of the last list read
/// ([`super::LocalRoute::roles`]).
#[derive(Clone)]
pub struct Roles {
    spec: Arc<LocalSpec>,
    sizes: Sizes,
    residents: Residents,
}

/// One model of the last list read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// The server's id.
    pub id: String,
    /// The file size the server listed; None when it listed none.
    pub size_bytes: Option<u64>,
    pub loaded: bool,
}

impl Roles {
    pub fn new(spec: Arc<LocalSpec>, sizes: Sizes) -> Roles {
        Roles {
            spec,
            sizes,
            residents: Residents::default(),
        }
    }

    /// The same, with the route's cell of what is loaded.
    pub(crate) fn with_residents(mut self, residents: Residents) -> Roles {
        self.residents = residents;
        self
    }

    /// The last list read, as it stands: no request is made. None before any was read.
    pub fn last_list(&self) -> Option<Vec<Seen>> {
        let guard = self.sizes.lock().unwrap_or_else(|e| e.into_inner());
        let list = guard.as_ref()?;
        let loaded = self.residents.lock().unwrap_or_else(|e| e.into_inner());
        Some(
            list.iter()
                .map(|(id, size)| Seen {
                    id: id.clone(),
                    size_bytes: *size,
                    loaded: loaded.contains_key(id),
                })
                .collect(),
        )
    }

    pub fn spec(&self) -> &LocalSpec {
        &self.spec
    }

    /// The roles with a model in the last list read, in the data's order. Before any list was
    /// read, or with no roles in the data: none.
    pub fn offered(&self) -> Vec<Offered> {
        let guard = self.sizes.lock().unwrap_or_else(|e| e.into_inner());
        let Some(list) = guard.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for role in &self.spec.role {
            let found = self
                .spec
                .models_of(Some(&role.id))
                .into_iter()
                .find_map(|m| {
                    list.keys()
                        .find(|id| glob(&m.pattern, id))
                        .map(|id| (id.clone(), m.switch_s, m.switch_min_s, m.switch_max_s))
                });
            if let Some((model, switch_s, switch_min_s, switch_max_s)) = found {
                out.push(Offered {
                    id: role.id.clone(),
                    words: role.words.clone(),
                    model,
                    switch_s,
                    switch_min_s,
                    switch_max_s,
                });
            }
        }
        out
    }
}

/// How long a switch takes, as the page says it: the largest typical time of the offered roles,
/// the largest quickest time, and the largest slowest time. Only numbers the data has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwitchTime {
    /// The low end of "usually A-B seconds"; None when no model has one.
    pub low_s: Option<u64>,
    /// The typical time, up to the next 5 seconds (never 0).
    pub typical_s: u64,
    /// The slowest time, when any model has one (never 0).
    pub max_s: Option<u64>,
    /// True when every offered model has a slowest time. When only some do, the largest known
    /// is a floor for the worst case, not a limit.
    pub max_known_for_all: bool,
}

/// The time to say for the offered roles. None when any of them has no typical time (the app says
/// no number it doesn't have). A missing max or min on one model leaves the others' numbers.
pub fn switch_time(offered: &[Offered]) -> Option<SwitchTime> {
    let mut typical = 0;
    let (mut low, mut max): (Option<u64>, Option<u64>) = (None, None);
    let mut all_max = true;
    for o in offered {
        typical = typical.max(o.switch_s?);
        low = low.max(o.switch_min_s.filter(|n| *n > 0));
        let m = o.switch_max_s.filter(|n| *n > 0);
        all_max &= m.is_some();
        max = max.max(m);
    }
    if typical == 0 {
        return None;
    }
    let typical_s = typical.div_ceil(5) * 5;
    Some(SwitchTime {
        low_s: low.map(|n| n.div_ceil(5) * 5).filter(|n| *n < typical_s),
        typical_s,
        max_s: max.map(|n| n.max(typical_s)),
        max_known_for_all: all_max,
    })
}
