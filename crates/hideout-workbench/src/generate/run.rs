//! What passes between the Generate page and the maker (G5b): the one job handed over, what the
//! maker says back, and what the page knows of a job that waits or is being made.
//!
//! The maker's side is PR 2 (the websocket adapter); today only the test double speaks it.

use serde_json::Value;

use super::draft::Rule;
use crate::route_comfy::job::{JobFailure, Outcome, Update};

/// One job to make. `values` is the template's slot values: the description is one text value in
/// it and nowhere else (never in a name, a title or a log line).
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// Our id: the page's own (`g-` and 16 hex digits).
    pub id: String,
    pub video: bool,
    /// The video model's entry id and title, copied when it was made (the job owns them).
    pub model_id: String,
    pub model_title: String,
    pub values: Vec<(String, Value)>,
    /// The name its files get: time and kind only.
    pub stem: String,
    /// `WxHxFRAMESxSTEPS`, for the time table.
    pub size_key: String,
}

/// What the maker says of the job it was given.
#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    /// It began, took a step, or is being collected.
    Update(Update),
    /// It is taking longer than its time says it should.
    Slow,
    /// It ended: made, stopped on request, or not made.
    Ended(Result<Outcome, JobFailure>),
    /// It didn't stop when asked, so the maker was closed.
    StuckStop,
}

/// What the page knows of a job in the line or being made. In memory only.
#[derive(Debug, Clone, PartialEq)]
pub struct Live {
    /// How long it takes, as estimated when it was queued (None: not known).
    pub est: Option<u64>,
    pub rule: Rule,
    pub update: Option<Update>,
    pub step: Option<(u64, u64)>,
    /// When it began (seconds since 1970).
    pub began_s: Option<u64>,
    pub stopping: bool,
    /// Gaming mode came on while it was being made (V12).
    pub gaming_during: bool,
    pub slow: bool,
    /// The name its files get.
    pub stem: String,
}

impl Live {
    pub fn new(est: Option<u64>, rule: Rule, stem: String) -> Live {
        Live {
            est,
            rule,
            update: None,
            step: None,
            began_s: None,
            stopping: false,
            gaming_during: false,
            slow: false,
            stem,
        }
    }
}
