//! Conversations with the user's own API key (W3-4b): the choice of where a new conversation
//! runs, what is remembered of it, and how a key start reads its key.
//!
//! What must hold:
//! - A new conversation runs on this PC until the user picks Anthropic once; then the last pick
//!   is the default (`new_route` in `workbench.toml`). The choice is drawn only where a usable
//!   key is saved, and a pick that can't be used (no key any more) is This PC.
//! - A conversation keeps the engine it began with ([`crate::store::Entry::route`]); it never
//!   changes.
//! - The key is read from the hub's secret store only for a start, moved straight into a
//!   [`Secret`], checked for the shape of an API key ([`check_api_key`]) and handed to the
//!   engine's child through its environment only. This module keeps no copy of it: what it holds
//!   is the wait for the answer (a conversation and a start number) and, for the failure, words.
//! - Nothing here touches the local route: no queue, no load, no GPU lock, no ownership record.

use crate::route_local::roles::SwitchTime;
use std::path::Path;
use std::sync::Arc;

use foxglove_plugin::hideout::{code, RpcError};
use hideout_acp::model::Failure;
use hideout_acp::{check_api_key, KeyProblem, Secret};
use serde_json::Value;

use crate::live::{Setup, StartJob};

/// The setting's key, at the top of `workbench.toml`.
pub const SETTING: &str = "new_route";
/// The new conversation page's choice (a plain line where no key is saved).
pub const CHOICE: &str = "wb-route";
/// The choice's label.
pub const LABEL: &str = "Runs on";
/// The second option's words.
pub const KEY_OPTION: &str = "Anthropic, with your API key";

/// The first option's words: "This PC (model)".
pub fn local_option(model: &str) -> String {
    format!("This PC ({model})")
}

/// (G2a) The setting's key for the last local role picked, beside [`SETTING`].
pub const ROLE_SETTING: &str = "new_local_role";
/// (G2a) The note under the choice while two or more local options are offered.
pub const SWITCH_NOTE: &str = "wb-route-switch";

/// (G2a, N1) A local option when two or more are offered: "This PC, deep thinker (model)". A role
/// with no words is the plain "This PC (model)".
pub fn role_option(words: Option<&str>, model: &str) -> String {
    match words {
        Some(w) => format!("This PC, {w} ({model})"),
        None => local_option(model),
    }
}

/// (G2a, N3) The note: the time is the data's, left out when the app has none. With a slowest
/// time known it is a range. When every model offered has one: "usually 15 to 25 seconds, up to
/// about 2 minutes". When only some do, the largest known is no limit, so: "usually 25 to 30
/// seconds, sometimes 2 minutes or more". Without any, the one number. A number and its unit
/// are joined by a no-break space so a narrow page never ends a line between them.
pub fn switch_note(time: Option<SwitchTime>) -> String {
    const HEAD: &str = "Claude on this PC runs one of these at a time.";
    let Some(t) = time else {
        return HEAD.to_string();
    };
    let Some(max) = t.max_s.filter(|m| *m > t.typical_s) else {
        return format!("{HEAD} Switching takes about {}\u{a0}seconds.", t.typical_s);
    };
    let usual = match t.low_s {
        Some(lo) => format!("{lo} to {}\u{a0}seconds", t.typical_s),
        None => format!("about {}\u{a0}seconds", t.typical_s),
    };
    if t.max_known_for_all {
        format!(
            "{HEAD} Switching usually takes {usual}, up to about {}.",
            long_time(max)
        )
    } else {
        format!(
            "{HEAD} Switching usually takes {usual}, sometimes {} or more.",
            long_time(max)
        )
    }
}

/// A slowest time in words: seconds (up to the next 5) under 90, else minutes (up to the next
/// whole one). The number and unit are joined by a no-break space.
pub fn long_time(s: u64) -> String {
    if s < 90 {
        format!("{}\u{a0}seconds", s.div_ceil(5) * 5)
    } else {
        let m = s.div_ceil(60);
        format!("{m}\u{a0}minute{}", if m == 1 { "" } else { "s" })
    }
}

/// (G2a) The last local role picked, in `<data>\workbench.toml`. Missing or odd is none.
pub fn last_role(data: &Path) -> Option<String> {
    let Ok(Some(bytes)) = crate::context::read_capped(&data.join(crate::settings::FILE)) else {
        return None;
    };
    let table = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|t| toml::from_str::<toml::Table>(t).ok())?;
    match table.get(ROLE_SETTING) {
        Some(toml::Value::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// (G2a) Writes the role pick into the settings table (only its own key).
pub fn edit_role(role: &str, table: &mut toml::Table) {
    table.insert(ROLE_SETTING.into(), toml::Value::String(role.into()));
}

/// The engine a conversation runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Claude on this PC, through a model server.
    Local,
    /// Claude with the user's own API key.
    Key,
}

impl Route {
    /// The name the index keeps (`local` / `key`).
    pub fn name(self) -> &'static str {
        match self {
            Route::Local => hideout_acp::ROUTE_LOCAL,
            Route::Key => hideout_acp::ROUTE_KEY,
        }
    }

    /// An index entry's route: anything but `key` is local (older entries, damaged ones).
    pub fn of(name: &str) -> Route {
        if name == hideout_acp::ROUTE_KEY {
            Route::Key
        } else {
            Route::Local
        }
    }
}

/// The last pick in `<data>\workbench.toml`. A missing, unreadable or odd value is This PC.
pub fn last_pick(data: &Path) -> Route {
    let Ok(Some(bytes)) = crate::context::read_capped(&data.join(crate::settings::FILE)) else {
        return Route::Local;
    };
    let table = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|t| toml::from_str::<toml::Table>(t).ok());
    match table.as_ref().and_then(|t| t.get(SETTING)) {
        Some(toml::Value::String(s)) => Route::of(s),
        _ => Route::Local,
    }
}

/// Writes the pick into the settings table (only its own key).
pub fn edit(route: Route, table: &mut toml::Table) {
    table.insert(SETTING.into(), toml::Value::String(route.name().into()));
}

/// The pick a press of the choice means, when `said` is one of the words the page shows.
pub fn pick(said: &str, model: &str) -> Option<Route> {
    if said == local_option(model) {
        Some(Route::Local)
    } else if said == KEY_OPTION {
        Some(Route::Key)
    } else {
        None
    }
}

/// A key start waiting for the hub's answer to `secrets.get`. It holds the start's job, never a
/// key: the key comes with the answer and goes straight into the engine's environment.
pub struct Wait {
    pub id: String,
    pub gen: u64,
    pub job: Option<(Arc<Setup>, StartJob)>,
    /// The request's id once it is sent.
    pub req: Option<i64>,
}

/// What a read of the saved key came to: a key of the right shape, or the failure's words (a
/// fixed [`Failure`], never a value).
///
/// The answer's string is moved into a [`Secret`] at once; the JSON it came in is left empty and
/// dropped. A value that is not an API key (a sign-in code, say, saved on Hideout's Apps page)
/// is refused here, before anything is built or spawned, whatever the Engines row shows.
pub fn read(outcome: Result<Value, RpcError>) -> Result<Secret, Failure> {
    match outcome {
        Ok(mut v) => match v.get_mut("value").map(Value::take) {
            Some(Value::String(s)) => {
                let key = Secret::new(s);
                match check_api_key(key.expose()) {
                    Ok(()) => Ok(key.trimmed()),
                    Err(KeyProblem::Empty) => Err(Failure::NeedsKey),
                    Err(_) => Err(Failure::KeyNotApiKey),
                }
            }
            Some(Value::Null) => Err(Failure::NeedsKey),
            _ => Err(Failure::KeyUnreadable),
        },
        Err(e) => {
            // The code only: the hub's message is its own and never repeated here.
            log::info!(
                "workbench: the hub's answer to a key start was an error ({})",
                e.code
            );
            Err(match e.code {
                code::DENIED => Failure::KeyNotAllowed,
                _ => Failure::KeyUnreadable,
            })
        }
    }
}
