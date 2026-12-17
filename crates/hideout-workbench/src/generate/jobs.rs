//! The Generate page's work (G5b): a new video being described, the line of jobs that wait, the
//! one being made, what a job's page offers in each state, and what a press does.
//!
//! What must hold (plan `review\workbench\ux-plan-g5b-generate.md`):
//! - **The description is a value.** It reaches the maker only as the one text value `prompt`
//!   of [`Run::values`]. Its first line (cut to 60 characters) is the job's title; it is in the
//!   job's own record and in nothing else (never `diag`, `workbench.toml`, the times, a file name).
//! - **A refused submit writes nothing.** Empty, too long and the age check refuse before any job
//!   or record exists; a page that no longer matches the world refuses the same way.
//! - **One job is made at a time.** The rest wait in order. Gaming mode, or the card set aside
//!   for a game, holds the line; it carries on by itself on the event that releases it.
//! - **No polling.** Everything here is an answer to an event: a press, the maker's word, the
//!   world changing.
//! - **A job owns its model.** Retry and Make it again check the model's files again first, and
//!   start nothing (and say so) when they are still gone.

use std::collections::HashSet;

use foxglove_plugin::hideout::{code, ChildOpened, RpcError};
use serde_json::{json, Value};

use super::draft::{self, Base, Btn, Code, Draft, Refusal, Rule, World};
use super::page::{self, Button, GoCard, Ui};
use super::run::{Live, Progress, Run};
use super::store::{self, Detail, Job, Kind, State};
use super::words::{self, Cause};
use super::{files, refused, Fx, Generate, JobPage};
use crate::route_comfy::job::{Outcome, Update};
use crate::route_comfy::options::{Options, Picks};
use crate::route_comfy::times::{self, Times};

/// At most this many new pictures or videos are described at once.
const MAX_DRAFTS: usize = 16;
/// The line holds at most this many jobs.
const MAX_LINE: usize = 32;

fn unsupported() -> RpcError {
    RpcError::new(code::UNSUPPORTED, "no such control")
}

/// What an edit of a form came to.
struct Edited {
    draft: Draft,
    /// A description was sent.
    submit: Option<String>,
    /// The picks to remember.
    save: Option<Vec<(&'static str, String)>>,
}

/// The id a job has from its first moment: `g-` and 16 hex digits. `given`: a test's own source
/// of numbers (so that the kept pages don't change from run to run).
fn new_id(given: Option<&super::IdSource>, taken: impl Fn(&str) -> bool) -> String {
    if let Some(next) = given {
        loop {
            let id = format!("g-{:016x}", next());
            if !taken(&id) {
                return id;
            }
        }
    }
    use std::collections::hash_map::RandomState;
    use std::hash::BuildHasher;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    loop {
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let id = format!(
            "g-{:016x}",
            RandomState::new().hash_one((n, nanos, std::process::id()))
        );
        if !taken(&id) {
            return id;
        }
    }
}

/// The seed a job's id gives (53 bits, so any reader of the number keeps it whole).
fn seed_of(id: &str) -> u64 {
    id.strip_prefix("g-")
        .and_then(|h| u64::from_str_radix(h, 16).ok())
        .unwrap_or(0)
        & ((1 << 53) - 1)
}

fn ext_of(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

impl Generate {
    // ---- the world ----

    /// What the app knows besides the page, as of now. Each video model's option data is the
    /// page's own (fixtures today); the saved picks and this PC's times are the page's too.
    pub fn set_world(&mut self, mut w: World) {
        for m in &mut w.models {
            m.options = self.options.get(m.id()).cloned();
        }
        w.saved = self.saved.clone();
        w.times = self.times.clone();
        if w == self.world {
            return;
        }
        let was_held = self.world.gaming || self.world.reserved;
        let now_held = w.gaming || w.reserved;
        let gaming_on = w.gaming && !self.world.gaming;
        self.world = w;
        if gaming_on {
            if let Some(id) = self.running.clone() {
                if let Some(l) = self.live.get_mut(&id) {
                    l.gaming_during = true;
                }
            }
        }
        // The line carries on by itself when what held it is released: no press (the promise
        // of the Making line).
        if was_held && !now_held {
            self.start_next();
        }
        self.redraw_all();
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    /// Every page this has a say in is drawn again.
    fn redraw_all(&mut self) {
        let ids: Vec<String> = self
            .drafts
            .keys()
            .cloned()
            .chain(self.pages.keys().cloned())
            .collect();
        for id in ids {
            self.push(Fx::Set(id));
        }
        self.push(Fx::Page);
    }

    /// The saved picks and the history of times are read from the disk (once per new page).
    fn reload(&mut self) {
        if let Some(dir) = self.data.clone() {
            self.saved = draft::Saved::read(&dir);
            self.times = Times::read(&dir);
            self.time_reads += 1;
            self.world.saved = self.saved.clone();
            self.world.times = self.times.clone();
        }
    }

    /// How many times the history of times was read.
    pub fn time_reads(&self) -> usize {
        self.time_reads
    }

    /// The line that says why nothing can be made now (B1 to B7), when something blocks.
    fn blocked_line(&self) -> Option<String> {
        let p = draft::page(&self.world, &Draft::default());
        match p.code {
            Code::B1 | Code::B2 | Code::B3 | Code::B4 | Code::B5 | Code::B6 | Code::B7 => p.line,
            _ => None,
        }
    }

    /// Whether the buttons that run something again are offered.
    fn can_run(&self) -> bool {
        self.world.base == Base::Ready && self.world.ready
    }

    // ---- a new picture or video ----

    /// New of the pictures group: a page to describe one. Its id is the job's id.
    pub fn new_draft(&mut self) -> Result<ChildOpened, RpcError> {
        if self.drafts.len() >= MAX_DRAFTS {
            return Err(refused(words::TOO_MANY));
        }
        self.reload();
        let id = new_id(self.ids.as_ref(), |x| {
            self.drafts.contains_key(x) || self.store.get(x).is_some()
        });
        self.drafts.insert(id.clone(), Draft::default());
        let (title, tree) = self.job_tree(&id).expect("the draft is there");
        Ok(ChildOpened {
            child: Some(id),
            title,
            tree,
        })
    }

    /// Whether `id` is a new page being described.
    pub fn is_draft(&self, id: &str) -> bool {
        self.drafts.contains_key(id)
    }

    /// The pairs `[generate]` of the settings file keeps for `picks`.
    fn pairs(&self, mi: usize, picks: &Picks) -> Vec<(&'static str, String)> {
        let mut v = Vec::new();
        if let Some(m) = self.world.models.get(mi) {
            v.push(("video_model", m.id().to_string()));
            v.push(("video_model_title", m.title().to_string()));
        }
        v.push(("shape", picks.shape.clone()));
        v.push(("length", picks.length.clone()));
        v.push(("quality", picks.quality.clone()));
        v.push(("style", picks.style.clone()));
        v
    }

    /// Remembers picks: in the world now, in the settings file by the app's own effect.
    fn remember(&mut self, pairs: Vec<(&'static str, String)>) {
        for (k, v) in &pairs {
            match *k {
                "video_model" => self.saved.model = Some(v.clone()),
                "video_model_title" => self.saved.model_title = Some(v.clone()),
                "shape" => self.saved.picks.shape.clone_from(v),
                "length" => self.saved.picks.length.clone_from(v),
                "quality" => self.saved.picks.quality.clone_from(v),
                "style" => self.saved.picks.style.clone_from(v),
                _ => {}
            }
        }
        self.world.saved = self.saved.clone();
        self.push(Fx::Save(pairs));
    }

    /// A pick or a send on a form (a new page's, or "Change it and make another"). Nothing is
    /// changed here: the answer says what to do.
    fn edit(
        &self,
        mut d: Draft,
        node: &str,
        kind: &str,
        value: &Value,
    ) -> Result<Edited, RpcError> {
        let page = draft::page(&self.world, &d);
        let mut out = Edited {
            draft: d.clone(),
            submit: None,
            save: None,
        };
        let text = value.as_str();
        // The pick must be one the page draws now; a stale one changes nothing (the page is drawn
        // again).
        let mi = page.model.filter(|_| page.form);
        let opts = mi.and_then(|i| self.world.models[i].options.as_ref());
        match (node, kind) {
            (n, "change") if n == draft::MODEL => {
                if let (Some(t), true) = (text, self.world.models.len() >= 2 && mi.is_some()) {
                    if let Some((i, m)) = self.world.models.iter().enumerate().find(|(_, m)| {
                        m.options.is_some()
                            && words::model_option(m.title(), m.entry.sound, m.all_here()) == t
                    }) {
                        d.model = Some(m.id().to_string());
                        let picks = draft::picks(&self.world, i, &d);
                        out.save = Some(self.pairs(i, &picks));
                        out.draft = d;
                    }
                }
            }
            (n, "change")
                if [draft::SHAPE, draft::LENGTH, draft::QUALITY, draft::STYLE].contains(&n) =>
            {
                if let (Some(t), Some(o), Some(i)) = (text, opts, mi) {
                    match n {
                        draft::SHAPE if o.shapes.len() >= 2 => {
                            if let Some(x) = o.shapes.iter().find(|x| x.title == t) {
                                d.shape = Some(x.id.clone());
                            }
                        }
                        draft::LENGTH if o.lengths.len() >= 2 => {
                            if let Some(x) = o.lengths.iter().find(|x| x.title == t) {
                                d.length = Some(x.id.clone());
                            }
                        }
                        draft::QUALITY if o.qualities.len() >= 2 => {
                            if let Some(x) = o.qualities.iter().find(|x| x.title == t) {
                                d.quality = Some(x.id.clone());
                            }
                        }
                        draft::STYLE if !o.styles.is_empty() => {
                            if t == words::NO_STYLE {
                                d.style = Some(String::new());
                            } else if let Some(x) = o.styles.iter().find(|x| x.title == t) {
                                d.style = Some(x.id.clone());
                            }
                        }
                        _ => {}
                    }
                    if d != out.draft {
                        let picks = draft::picks(&self.world, i, &d);
                        out.save = Some(self.pairs(i, &picks));
                        out.draft = d;
                    }
                }
            }
            (n, "submit") if n == draft::field_id(d.field) => {
                // The description is taken as one string and goes no further than `make_job`.
                match text {
                    Some(t) => out.submit = Some(t.to_string()),
                    None => return Err(unsupported()),
                }
            }
            (draft::LINE_GO, "click") => {}
            _ => return Err(unsupported()),
        }
        Ok(out)
    }

    /// A press or a pick on a new page.
    pub(super) fn draft_event(
        &mut self,
        id: &str,
        node: &str,
        kind: &str,
        value: &Value,
    ) -> Result<Value, RpcError> {
        let d = self.drafts.get(id).cloned().ok_or_else(unsupported)?;
        let e = self.edit(d, node, kind, value)?;
        self.drafts.insert(id.to_string(), e.draft.clone());
        if let Some(pairs) = e.save {
            self.remember(pairs);
        }
        if let Some(text) = e.submit {
            match self.make_job(id.to_string(), &e.draft, &text) {
                Ok(()) => {
                    // The page becomes the job's: same id, same tab.
                    self.drafts.remove(id);
                    self.pages.insert(
                        id.to_string(),
                        JobPage {
                            visible: true,
                            confirming: false,
                            said: None,
                            change: Draft::default(),
                            change_open: false,
                        },
                    );
                    self.push(Fx::Set(id.to_string()));
                    return Ok(json!({}));
                }
                Err(words) => {
                    // The model's files went since the page was drawn (V8): the words come back
                    // in the field, which stays, and the line is drawn on the page itself.
                    if matches!(
                        draft::page(&self.world, &e.draft).code,
                        Code::M1 | Code::M2 | Code::M3
                    ) && draft::check_text(&text).is_ok()
                    {
                        let mut kept = e.draft.clone();
                        kept.text = Some(draft::clean(&text));
                        kept.refused = Some(words.clone());
                        kept.field = kept.field.wrapping_add(1);
                        self.drafts.insert(id.to_string(), kept);
                    }
                    self.push(Fx::Set(id.to_string()));
                    return Err(refused(&words));
                }
            }
        }
        self.push(Fx::Set(id.to_string()));
        Ok(json!({}))
    }

    /// A pick or a send on "Change it and make another" of job `id`'s page.
    pub(super) fn change_event(
        &mut self,
        id: &str,
        node: &str,
        kind: &str,
        value: &Value,
    ) -> Result<Value, RpcError> {
        // Only a page that draws the form answers it.
        let drawn = self.can_run()
            && self.store.get(id).is_some_and(|j| {
                matches!(
                    j.state,
                    State::Done
                        | State::Failed(_)
                        | State::Stopped
                        | State::StuckStop
                        | State::Cancelled
                ) && !matches!(j.state, State::Failed(Cause::NotSetUp))
            });
        if !drawn {
            return Err(unsupported());
        }
        let d = self
            .pages
            .get(id)
            .map(|p| p.change.clone())
            .ok_or_else(unsupported)?;
        let e = self.edit(d, node, kind, value)?;
        if let Some(p) = self.pages.get_mut(id) {
            p.change = e.draft.clone();
            p.change_open = true;
        }
        if let Some(pairs) = e.save {
            self.remember(pairs);
        }
        if let Some(text) = e.submit {
            let fresh = new_id(self.ids.as_ref(), |x| {
                self.drafts.contains_key(x) || self.store.get(x).is_some()
            });
            match self.make_job(fresh, &e.draft, &text) {
                Ok(()) => {
                    if let Some(p) = self.pages.get_mut(id) {
                        p.said = Some((words::STARTED_ANOTHER.into(), "ok", words::MAKE_ANOTHER));
                    }
                }
                Err(words) => {
                    self.push(Fx::Set(id.to_string()));
                    return Err(refused(&words));
                }
            }
        }
        self.push(Fx::Set(id.to_string()));
        Ok(json!({}))
    }

    /// The form "Change it and make another" starts from: what the job asked for.
    pub(super) fn change_of(&self, job: &Job) -> Draft {
        let d = self.store.detail(&job.id);
        let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
        Draft {
            model: some(&d.model_id),
            shape: some(&d.shape_id),
            length: some(&d.length_id),
            quality: some(&d.quality_id),
            style: Some(d.style_id.clone()),
            field: 0,
            text: some(&d.description),
            refused: None,
        }
    }

    // ---- making a job ----

    /// The first of `<stem>`, `<stem>_2` .. `<stem>_99` that nothing in the outputs folder or the
    /// line has. None: all taken (the job isn't made; nothing is replaced).
    fn free_stem(&self, stem: &str, own: Option<&str>) -> Option<String> {
        let mut taken: HashSet<&str> = HashSet::new();
        for (id, l) in &self.live {
            if Some(id.as_str()) != own {
                taken.insert(l.stem.as_str());
            }
        }
        // Any file that begins `<stem>.` or `<stem>-` has the name: a still frame or a part of
        // an earlier run, or the user's own file, is never written over or mixed up with.
        let names: Vec<String> = std::fs::read_dir(&self.outputs)
            .map(|rd| {
                rd.flatten()
                    .take(50_000)
                    .map(|e| e.file_name().to_string_lossy().to_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        let used = |s: &str| {
            let (dot, dash) = (
                format!("{}.", s.to_lowercase()),
                format!("{}-", s.to_lowercase()),
            );
            taken.contains(s)
                || names
                    .iter()
                    .any(|n| n.starts_with(&dot) || n.starts_with(&dash))
                || files::RESULTS.iter().any(|e| {
                    files::is_there(&self.outputs, &format!("{s}.{e}"))
                        || files::is_there(&self.outputs, &format!("{s}-1.{e}"))
                })
        };
        if !used(stem) {
            return Some(stem.to_string());
        }
        (2..=99).map(|n| format!("{stem}_{n}")).find(|s| !used(s))
    }

    /// Makes job `id` from `d` and the description `raw`. Err: the words of why nothing was
    /// started, with nothing written.
    fn make_job(&mut self, id: String, d: &Draft, raw: &str) -> Result<(), String> {
        let text = draft::check_text(raw).map_err(|r: Refusal| r.words().to_string())?;
        let page = draft::page(&self.world, d);
        let Some(mi) = page.model else {
            return Err(page.line.unwrap_or_else(|| words::V3.into()));
        };
        match page.code {
            Code::Ok | Code::G1 | Code::G2 => {}
            Code::M1 | Code::M2 | Code::M3 => {
                return Err(words::v8(self.world.models[mi].title()));
            }
            _ => return Err(page.line.unwrap_or_else(|| words::V3.into())),
        }
        let picks = draft::picks(&self.world, mi, d);
        self.create(id, mi, &picks, &text)?;
        let pairs = self.pairs(mi, &picks);
        self.remember(pairs);
        Ok(())
    }

    /// The job and its record, then the line.
    fn create(&mut self, id: String, mi: usize, picks: &Picks, text: &str) -> Result<(), String> {
        if self.surface.records && self.store.jobs().len() >= store::MAX_JOBS {
            return Err(words::LIST_FULL.into());
        }
        if self.line.len() >= MAX_LINE {
            return Err(words::LINE_FULL.into());
        }
        let m = self.world.models[mi].clone();
        let o = m.options.clone().ok_or_else(|| words::V3.to_string())?;
        if !o.fits(picks) {
            return Err(words::S33.into());
        }
        let size_key = o.size_key(picks).ok_or_else(|| words::S33.to_string())?;
        let est = self.world.estimate(mi, picks);
        let rule = draft::rule(est);
        let now = (self.clock)();
        let stem = self.free_stem(&now.stem(true), None).ok_or_else(|| {
            Cause::NotSaved {
                folder: files::shown_path(&self.outputs),
            }
            .words_in(self.surface.paths)
        })?;
        let shape = o.shape(&picks.shape);
        let length = o.length(&picks.length);
        let job = Job {
            id: id.clone(),
            kind: Kind::Video,
            state: if rule == Rule::Card {
                State::NeedsGo
            } else {
                State::Waiting
            },
            title: draft::title_of(text),
            at: now.epoch_s.saturating_mul(1000),
            opened: false,
            width: shape.map_or(0, |s| s.width),
            height: shape.map_or(0, |s| s.height),
            seconds: length.map(|l| l.seconds()),
            sound: m.entry.sound,
            file: None,
            poster: None,
            took: None,
        };
        let detail = Detail {
            description: text.to_string(),
            kind: "Video".into(),
            shape: shape.map(|s| s.title.clone()).unwrap_or_default(),
            length: length.map(|l| l.title.clone()),
            quality: o
                .quality(&picks.quality)
                .map(|q| q.title.clone())
                .unwrap_or_default(),
            style: o.style(&picks.style).map(|s| s.title.clone()),
            model: m.title().to_string(),
            seed: seed_of(&id),
            made: now.made(),
            model_id: m.id().to_string(),
            shape_id: picks.shape.clone(),
            length_id: picks.length.clone(),
            quality_id: picks.quality.clone(),
            style_id: picks.style.clone(),
            size_key,
            stem: stem.clone(),
        };
        self.store_job(job, &detail)?;
        self.live.insert(id.clone(), Live::new(est, rule, stem));
        self.texts.insert(id.clone(), text.to_string());
        if rule != Rule::Card {
            self.enqueue(&id);
        }
        self.push(Fx::List);
        self.push(Fx::Page);
        self.push(Fx::Set(id));
        self.start_next();
        Ok(())
    }

    /// Adds a job and its record: on disk, or in memory only for a surface that keeps none.
    fn store_job(&mut self, job: Job, detail: &Detail) -> Result<(), String> {
        if self.surface.records {
            self.store.put(job, Some(detail)).map_err(|e| {
                log::warn!("workbench: couldn't save a new job: {e}");
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    words::newer_list(words::MAKE_IT)
                } else {
                    words::SAVE_FAILED.to_string()
                }
            })
        } else {
            self.store.put_in_memory(job, detail);
            Ok(())
        }
    }

    fn enqueue(&mut self, id: &str) {
        if !self.line.iter().any(|x| x == id) && self.line.len() < MAX_LINE {
            self.line.push_back(id.to_string());
        }
    }

    pub(super) fn leave_line(&mut self, id: &str) {
        self.line.retain(|x| x != id);
        self.redraw_line();
    }

    /// Everything that waits is drawn again: where it stands in the line has changed.
    fn redraw_line(&mut self) {
        let ids: Vec<String> = self.line.iter().cloned().collect();
        for id in ids {
            self.push(Fx::Set(id));
        }
    }

    /// A job's state changed: its record and every page that shows it.
    fn set_state(&mut self, id: &str, state: State) {
        if !self.store.update(id, |j| j.state = state) {
            return;
        }
        self.persist();
        self.push(Fx::Set(id.to_string()));
        self.push(Fx::List);
        self.push(Fx::Page);
    }

    fn persist(&mut self) {
        if self.surface.records && self.store.writable() {
            if let Err(e) = self.store.save() {
                log::warn!("workbench: couldn't save the jobs: {e}");
            }
        }
    }

    fn fail(&mut self, id: &str, cause: Cause) {
        self.live.remove(id);
        self.texts.remove(id);
        self.leave_line(id);
        self.set_state(id, State::Failed(cause));
    }

    /// The run a job means now: its own model and values, from its own record.
    fn run_of(&self, id: &str) -> Result<Run, Cause> {
        let d = self.store.detail(id);
        let text = self
            .texts
            .get(id)
            .cloned()
            .unwrap_or_else(|| d.description.clone());
        if let Some(c) = draft::gone_cause(&self.world, &d.model_id, &d.model) {
            return Err(c);
        }
        let m = self.world.model(&d.model_id).ok_or(Cause::Other)?;
        let o = m.options.as_ref().ok_or(Cause::Template { video: true })?;
        let picks = Picks {
            shape: d.shape_id.clone(),
            length: d.length_id.clone(),
            quality: d.quality_id.clone(),
            style: d.style_id.clone(),
        };
        if text.is_empty() || !o.fits(&picks) {
            return Err(Cause::Template { video: true });
        }
        // A record that was edited by hand gets the same check as a new description.
        if draft::check_text(&text).is_err() {
            return Err(Cause::Other);
        }
        let stem = self
            .live
            .get(id)
            .map(|l| l.stem.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| d.stem.clone());
        Ok(Run {
            id: id.to_string(),
            video: true,
            model_id: d.model_id.clone(),
            model_title: d.model.clone(),
            values: o.values(&picks, &text, seed_of(id)),
            stem,
            size_key: d.size_key.clone(),
        })
    }

    /// Hands the next waiting job to the maker, when nothing is being made and nothing holds the
    /// line (Gaming mode, the card set aside for a game).
    pub(super) fn start_next(&mut self) {
        loop {
            if self.running.is_some() || self.world.gaming || self.world.reserved {
                return;
            }
            let Some(id) = self.line.pop_front() else {
                return;
            };
            if self.store.get(&id).is_none() {
                continue;
            }
            let started = match self.run_of(&id) {
                Err(c) => Err(c),
                Ok(run) => match self.client.as_mut() {
                    Some(c) => c.start(&run),
                    None => Err(Cause::NoStream),
                },
            };
            match started {
                Ok(()) => {
                    self.running = Some(id.clone());
                    self.set_state(&id, State::Making);
                    self.redraw_line();
                }
                Err(c) => self.fail(&id, c),
            }
        }
    }

    // ---- what the maker says ----

    /// The maker said something of job `id`.
    pub fn progress(&mut self, id: &str, p: Progress) {
        if self.running.as_deref() != Some(id) {
            return;
        }
        let ends = matches!(p, Progress::Ended(_) | Progress::StuckStop);
        if self.store.get(id).is_none() {
            // A job deleted while it was made: its slot is free when the maker says so.
            if ends {
                self.running = None;
                self.start_next();
            }
            return;
        }
        let now = (self.clock)().epoch_s;
        match p {
            Progress::Update(u) => {
                if let Some(l) = self.live.get_mut(id) {
                    match u {
                        Update::Working => {
                            l.began_s.get_or_insert(now);
                        }
                        Update::Step { value, max } => {
                            l.began_s.get_or_insert(now);
                            l.step = Some((value, max));
                        }
                        Update::Waiting | Update::Collecting => {}
                    }
                    l.update = Some(u);
                }
                self.push(Fx::Set(id.to_string()));
            }
            Progress::Slow => {
                if let Some(l) = self.live.get_mut(id) {
                    l.slow = true;
                }
                self.push(Fx::Set(id.to_string()));
            }
            Progress::StuckStop => {
                self.running = None;
                self.live.remove(id);
                self.texts.remove(id);
                self.set_state(id, State::StuckStop);
                self.start_next();
            }
            Progress::Ended(r) => self.ended(id, r),
        }
    }

    fn ended(&mut self, id: &str, r: Result<Outcome, crate::route_comfy::job::JobFailure>) {
        self.running = None;
        let live = self.live.remove(id);
        self.texts.remove(id);
        let detail = self.store.detail(id);
        match r {
            Ok(Outcome::Done(done)) => {
                // Only a file the job's own name begins: nothing else is ever listed as its result,
                // so Delete never reaches a file the job did not name.
                let ours = |f: &&String| {
                    store::file_name_ok(f)
                        && !detail.stem.is_empty()
                        && (f.starts_with(&format!("{}.", detail.stem))
                            || f.starts_with(&format!("{}-", detail.stem)))
                };
                let video = done
                    .files
                    .iter()
                    .filter(ours)
                    .find(|f| files::VIDEOS.contains(&ext_of(f).as_str()))
                    .cloned();
                let poster = done
                    .files
                    .iter()
                    .filter(ours)
                    .find(|f| files::PICTURES.contains(&ext_of(f).as_str()))
                    .cloned();
                match video {
                    Some(file) => {
                        let took = done.took.run_s;
                        self.store.update(id, |j| {
                            j.file = Some(file);
                            j.poster = poster;
                            j.took = Some(took);
                        });
                        self.set_state(id, State::Done);
                        self.learn(&detail, &done);
                        self.want_result(id);
                        self.sync_assets();
                    }
                    None => self.fail(id, Cause::RefusedOutput),
                }
            }
            Ok(Outcome::Stopped) => self.set_state(id, State::Stopped),
            Err(f) => match Cause::of_job(&f, true, self.world.job_max_s) {
                // The line was held by Gaming mode or the set-aside card at the last moment: the
                // job waits at the front again, and carries on when it is released.
                None => {
                    self.line.push_front(id.to_string());
                    if let Some(l) = live {
                        self.live.insert(id.to_string(), l);
                    }
                    self.texts
                        .insert(id.to_string(), detail.description.clone());
                    self.set_state(id, State::Waiting);
                }
                Some(mut c) => {
                    if matches!(c, Cause::Memory { .. }) {
                        let faster = self
                            .world
                            .model(&detail.model_id)
                            .and_then(|m| m.options.as_ref())
                            .is_some_and(|o| o.cheaper_picks(&Self::picks_of(&detail)).is_some());
                        c = Cause::Memory { faster };
                    }
                    self.fail(id, c)
                }
            },
        }
        self.start_next();
    }

    fn picks_of(d: &Detail) -> Picks {
        Picks {
            shape: d.shape_id.clone(),
            length: d.length_id.clone(),
            quality: d.quality_id.clone(),
            style: d.style_id.clone(),
        }
    }

    /// This PC's own run is kept for the next estimate: model, size and times, nothing else.
    fn learn(&mut self, d: &Detail, done: &crate::route_comfy::job::Done) {
        if d.model_id.is_empty() || !times::size_key_ok(&d.size_key) {
            return;
        }
        let run = times::Run {
            queue_s: done.took.queue_s,
            load_s: done.took.load_s,
            run_s: done.took.run_s,
            cold: done.cold,
        };
        if self.times.add(&d.model_id, &d.size_key, run) {
            if let Some(dir) = self.data.clone() {
                if let Err(e) = self.times.write(&dir) {
                    log::warn!("workbench: couldn't save the times: {e}");
                }
            }
            self.world.times = self.times.clone();
        }
    }

    // ---- what a restart leaves ----

    /// Jobs that were being made or waited when Hideout closed did not finish (plan Q3 A).
    pub fn after_restart(&mut self) {
        let ids: Vec<(String, State)> = self
            .store
            .jobs()
            .iter()
            .filter(|j| matches!(j.state, State::Making | State::Waiting | State::NeedsGo))
            .map(|j| (j.id.clone(), j.state.clone()))
            .collect();
        let mut changed = false;
        for (id, s) in ids {
            let cause = if s == State::Making {
                Cause::Closed
            } else {
                Cause::ClosedWaiting
            };
            self.store.update(&id, |j| j.state = State::Failed(cause));
            changed = true;
        }
        if changed {
            self.persist();
        }
    }

    // ---- a job's page ----

    /// Where job `id` stands in the line: how many are ahead (the one being made counts).
    fn ahead(&self, id: &str) -> Option<usize> {
        let at = self.line.iter().position(|x| x == id)?;
        Some(at + usize::from(self.running.is_some()))
    }

    fn said_on(&mut self, id: &str, text: String, button: &'static str) {
        if let Some(p) = self.pages.get_mut(id) {
            p.said = Some((text, "attention", button));
        }
        self.push(Fx::Set(id.to_string()));
    }

    /// The live words, buttons, card and form of job `id`'s page.
    pub(super) fn ui_of(&self, job: &Job, detail: &Detail) -> Ui {
        let mut ui = Ui::default();
        let id = job.id.as_str();
        let live = self.live.get(id);
        let held = self.world.gaming || self.world.reserved;
        let run = self.can_run();
        match &job.state {
            State::Waiting => {
                if let (Some(n), Some(_)) = (self.ahead(id), live) {
                    let line = if self.world.gaming {
                        self.world.cause.engine()
                    } else if self.world.reserved {
                        words::S30B.to_string()
                    } else {
                        words::ahead(n)
                    };
                    ui.line = Some((line, if held { "attention" } else { "active" }));
                    ui.buttons
                        .push(Button::new(page::JOB_CANCEL, words::CANCEL));
                    if self
                        .line
                        .iter()
                        .position(|x| x == id)
                        .is_some_and(|i| i > 0)
                    {
                        ui.buttons
                            .push(Button::new(page::JOB_NEXT, words::MAKE_NEXT));
                    }
                }
            }
            State::Making => {
                if let Some(l) = live {
                    self.making_ui(&mut ui, job, l);
                }
            }
            State::NeedsGo => {
                if let Some(l) = live {
                    let d = l.est.unwrap_or(0);
                    let faster = self.cheaper_of(detail);
                    let mut buttons = vec![Button::new(page::JOB_GO_YES, words::MAKE_IT)];
                    if faster.is_some() {
                        buttons.push(Button::new(page::JOB_GO_FASTER, words::MAKE_FASTER));
                    }
                    buttons.push(Button::new(page::JOB_GO_CHANGE, words::CHANGE_IT));
                    ui.card = Some(GoCard {
                        text: words::card(d, faster.as_ref().map(|(w, d2)| (w.as_str(), *d2))),
                        buttons,
                    });
                }
            }
            State::Failed(c) => {
                if run {
                    ui.buttons = self.failed_buttons(c, detail);
                }
                self.change_ui(&mut ui, job, detail, matches!(c, Cause::NotSetUp));
            }
            State::Stopped | State::StuckStop | State::Cancelled => {
                if run {
                    ui.buttons
                        .push(Button::new(page::JOB_AGAIN, words::MAKE_IT_AGAIN));
                }
                self.change_ui(&mut ui, job, detail, false);
            }
            State::Done => {
                if run {
                    let est = self.estimate_of(detail);
                    ui.buttons
                        .push(Button::new(page::JOB_ANOTHER, words::make_another(est)));
                }
                self.change_ui(&mut ui, job, detail, false);
            }
        }
        ui
    }

    /// The faster version of a job's picks, in words, and how long it takes when that is known.
    fn cheaper_of(&self, d: &Detail) -> Option<(String, Option<u64>)> {
        let mi = self
            .world
            .models
            .iter()
            .position(|m| m.id() == d.model_id)?;
        let o = self.world.models[mi].options.as_ref()?;
        let picks = Self::picks_of(d);
        let c = o.cheaper_picks(&picks)?;
        let words = o.cheaper.as_ref()?.words.clone();
        Some((words, self.world.estimate(mi, &c)))
    }

    fn estimate_of(&self, d: &Detail) -> Option<u64> {
        let mi = self
            .world
            .models
            .iter()
            .position(|m| m.id() == d.model_id)?;
        self.world.estimate(mi, &Self::picks_of(d))
    }

    fn making_ui(&self, ui: &mut Ui, job: &Job, l: &Live) {
        let video = job.kind == Kind::Video;
        let line = if l.stopping {
            words::STOPPING.to_string()
        } else {
            match (l.rule, l.update) {
                (Rule::Folded, _) => words::MAKING_IT.to_string(),
                (_, None | Some(Update::Waiting)) => words::GETTING_READY.to_string(),
                (_, Some(Update::Working | Update::Step { .. })) => words::MAKING_IT.to_string(),
                (_, Some(Update::Collecting)) => words::finishing(video),
            }
        };
        ui.line = Some((line, "active"));
        if !l.stopping && l.rule != Rule::Folded {
            ui.meter = l.step.filter(|(k, n)| *n > 0 && k <= n);
            if l.rule == Rule::Progress {
                if let (Some(est), Some(began)) = (l.est, l.began_s) {
                    let elapsed = (self.clock)().epoch_s.saturating_sub(began);
                    // Past its time there is nothing to count down: nothing is said, never "0".
                    if elapsed < est {
                        ui.left = Some(words::left(est - elapsed));
                    }
                }
            }
        }
        if l.slow && !l.stopping && ui.left.is_none() {
            ui.left = Some(words::LONGER.into());
        }
        if l.gaming_during {
            ui.note = Some(words::V12.into());
        }
        if !l.stopping {
            ui.buttons.push(Button::new(page::JOB_STOP, words::STOP));
        }
    }

    fn failed_buttons(&self, cause: &Cause, detail: &Detail) -> Vec<Button> {
        let retry = || Button::new(page::JOB_RETRY, words::RETRY);
        let mut b = Vec::new();
        match cause {
            Cause::Memory { faster: true } => {
                b.push(Button::new(page::JOB_FASTER, words::MAKE_FASTER));
                b.push(retry());
            }
            Cause::Memory { .. }
            | Cause::NoRoom { .. }
            | Cause::Crashed
            | Cause::Closed
            | Cause::DriveFull { .. }
            | Cause::NotSaved { .. }
            | Cause::NotAllowed
            | Cause::PortTaken
            | Cause::StartFailed
            | Cause::GpuBusy
            | Cause::Interrupted
            | Cause::RefusedOutput
            | Cause::Other
            | Cause::TooLong { .. }
            | Cause::Template { .. }
            | Cause::NoStream
            | Cause::HubRefused
            | Cause::ModelGone { .. }
            | Cause::ModelFile { .. }
            | Cause::ModelGoneOther { .. } => b.push(retry()),
            Cause::ClosedWaiting => b.push(Button::new(page::JOB_AGAIN, words::MAKE_IT_AGAIN)),
            Cause::NotSetUp => {
                let mut s = Button::new(page::JOB_SETUP, words::SET_UP);
                s.opens = Some(Btn::SetUp.opens());
                s.focus = None;
                b.push(s);
            }
            Cause::Age | Cause::ModelUnlisted { .. } => {}
        }
        if self.world.models_page
            && matches!(
                cause,
                Cause::ModelGone { .. } | Cause::ModelFile { .. } | Cause::ModelGoneOther { .. }
            )
        {
            let mut m = Button::new(page::JOB_MODELS, words::GO_TO_MODELS);
            m.opens = Some(Btn::GoToModels.opens());
            m.focus = None;
            b.push(m);
        }
        let _ = detail;
        b
    }

    /// The collapsed section "Change it and make another" and its button.
    fn change_ui(&self, ui: &mut Ui, job: &Job, detail: &Detail, skip: bool) {
        if skip || !self.can_run() {
            return;
        }
        let Some(p) = self.pages.get(&job.id) else {
            return;
        };
        let _ = detail;
        let page = draft::page(&self.world, &p.change);
        let picks = page
            .model
            .map(|mi| draft::picks(&self.world, mi, &p.change))
            .unwrap_or_default();
        let mut kids = draft::line_nodes(&page);
        kids.extend(draft::form_nodes(&draft::FormView {
            w: &self.world,
            page: &page,
            d: &p.change,
            picks: &picks,
        }));
        ui.buttons
            .push(Button::new(page::JOB_CHANGE_BTN, words::CHANGE_IT));
        ui.change = Some(kids);
        ui.change_open = p.change_open;
    }

    // ---- presses on a job's page ----

    /// A press that isn't Delete, Show file or Play.
    pub(super) fn job_press(&mut self, id: &str, node: &str) -> Result<Value, RpcError> {
        let Some(job) = self.store.get(id).cloned() else {
            return Err(unsupported());
        };
        let state = job.state.clone();
        // A press of a button this page never draws is refused; one of a button it drew a moment
        // ago (the state moved on) only draws the page again.
        let known = [
            page::JOB_CANCEL,
            page::JOB_NEXT,
            page::JOB_STOP,
            page::JOB_RETRY,
            page::JOB_AGAIN,
            page::JOB_FASTER,
            page::JOB_ANOTHER,
            page::JOB_GO_YES,
            page::JOB_GO_FASTER,
            page::JOB_GO_CHANGE,
            page::JOB_CHANGE_BTN,
            page::JOB_MODELS,
            page::JOB_SETUP,
        ];
        if !known.contains(&node) {
            return Err(unsupported());
        }
        let stale = |g: &mut Generate| {
            g.push(Fx::Set(id.to_string()));
            Ok(json!({}))
        };
        match (node, &state) {
            (page::JOB_CANCEL, State::Waiting) => {
                self.leave_line(id);
                self.live.remove(id);
                self.texts.remove(id);
                self.set_state(id, State::Cancelled);
            }
            (page::JOB_NEXT, State::Waiting) => {
                if self.line.iter().any(|x| x == id) {
                    self.leave_line(id);
                    self.line.push_front(id.to_string());
                    self.redraw_line();
                }
                self.push(Fx::Set(id.to_string()));
            }
            (page::JOB_STOP, State::Making) => {
                if let Some(l) = self.live.get_mut(id) {
                    l.stopping = true;
                }
                if let Some(c) = self.client.as_mut() {
                    c.stop(id);
                }
                self.push(Fx::Set(id.to_string()));
            }
            (
                page::JOB_RETRY | page::JOB_AGAIN,
                State::Failed(_) | State::Stopped | State::StuckStop | State::Cancelled,
            ) => {
                let label = if node == page::JOB_RETRY {
                    words::RETRY
                } else {
                    words::MAKE_IT_AGAIN
                };
                self.rerun(id, false, label);
            }
            (page::JOB_FASTER, State::Failed(Cause::Memory { faster: true })) => {
                self.rerun(id, true, words::MAKE_FASTER);
            }
            (page::JOB_GO_FASTER, State::NeedsGo) => self.rerun(id, true, words::MAKE_FASTER),
            (page::JOB_GO_YES, State::NeedsGo) => {
                if self.live.contains_key(id) {
                    if self.line.len() >= MAX_LINE {
                        self.said_on(id, words::LINE_FULL.into(), words::MAKE_IT);
                        return Ok(json!({}));
                    }
                    self.enqueue(id);
                    self.set_state(id, State::Waiting);
                    self.start_next();
                } else {
                    return stale(self);
                }
            }
            (page::JOB_GO_CHANGE, State::NeedsGo) => self.change_needs_go(id),
            (
                page::JOB_CHANGE_BTN,
                State::Done
                | State::Failed(_)
                | State::Stopped
                | State::StuckStop
                | State::Cancelled,
            ) => {
                if let Some(p) = self.pages.get_mut(id) {
                    p.change_open = true;
                }
                self.push(Fx::Set(id.to_string()));
            }
            (page::JOB_ANOTHER, State::Done) => self.another(id),
            (page::JOB_MODELS | page::JOB_SETUP, _) => {}
            _ => return stale(self),
        }
        Ok(json!({}))
    }

    /// Runs job `id` again (the same page and id): the model's files are looked at again first,
    /// and nothing starts while they are gone.
    fn rerun(&mut self, id: &str, faster: bool, label: &'static str) {
        let mut detail = self.store.detail(id);
        if let Some(line) = self.blocked_line() {
            return self.said_on(id, line, label);
        }
        if self.line.len() >= MAX_LINE && !self.line.iter().any(|x| x == id) {
            return self.said_on(id, words::LINE_FULL.into(), label);
        }
        if let Err(r) = draft::check_text(&detail.description) {
            return self.said_on(id, r.words().into(), label);
        }
        match draft::gone_cause(&self.world, &detail.model_id, &detail.model) {
            Some(Cause::ModelUnlisted { model }) => {
                return self.said_on(id, words::v9b(&model), label);
            }
            Some(_) => return self.said_on(id, words::v9(&detail.model), label),
            None => {}
        }
        let Some(mi) = self
            .world
            .models
            .iter()
            .position(|m| m.id() == detail.model_id)
        else {
            return self.said_on(id, words::v9b(&detail.model), label);
        };
        let mut picks = Self::picks_of(&detail);
        if faster {
            let cheaper = self.world.models[mi]
                .options
                .as_ref()
                .and_then(|o| o.cheaper_picks(&picks));
            match cheaper {
                Some(c) => picks = c,
                None => return self.said_on(id, words::S33.into(), label),
            }
        }
        let Some(o) = self.world.models[mi].options.clone() else {
            return self.said_on(id, words::V3.into(), label);
        };
        let Some(size_key) = o.size_key(&picks).filter(|_| o.fits(&picks)) else {
            return self.said_on(id, words::S33.into(), label);
        };
        let est = self.world.estimate(mi, &picks);
        let now = (self.clock)();
        let Some(stem) = self.free_stem(&now.stem(true), Some(id)) else {
            let words = Cause::NotSaved {
                folder: files::shown_path(&self.outputs),
            }
            .words_in(self.surface.paths);
            return self.said_on(id, words, label);
        };
        detail.shape_id = picks.shape.clone();
        detail.length_id = picks.length.clone();
        detail.quality_id = picks.quality.clone();
        detail.style_id = picks.style.clone();
        detail.shape = o
            .shape(&picks.shape)
            .map(|s| s.title.clone())
            .unwrap_or_default();
        detail.length = o.length(&picks.length).map(|s| s.title.clone());
        detail.quality = o
            .quality(&picks.quality)
            .map(|s| s.title.clone())
            .unwrap_or_default();
        detail.style = o.style(&picks.style).map(|s| s.title.clone());
        detail.size_key = size_key;
        detail.stem.clone_from(&stem);
        if let Err(e) = self.store.set_detail(id, &detail) {
            log::warn!("workbench: couldn't save a job's record: {e}");
            let said = if e.kind() == std::io::ErrorKind::PermissionDenied {
                words::newer_list(label)
            } else {
                words::SAVE_FAILED.to_string()
            };
            return self.said_on(id, said, label);
        }
        let (w, h, secs) = (
            o.shape(&picks.shape).map_or(0, |s| s.width),
            o.shape(&picks.shape).map_or(0, |s| s.height),
            o.length(&picks.length).map(|l| l.seconds()),
        );
        self.store.update(id, |j| {
            j.width = w;
            j.height = h;
            j.seconds = secs;
            j.file = None;
            j.poster = None;
            j.took = None;
        });
        if let Some(p) = self.pages.get_mut(id) {
            p.said = None;
        }
        self.live
            .insert(id.to_string(), Live::new(est, draft::rule(est), stem));
        self.texts
            .insert(id.to_string(), detail.description.clone());
        self.enqueue(id);
        self.set_state(id, State::Waiting);
        self.start_next();
    }

    /// Make another like this: a new job with the same words and picks, a new seed and name.
    fn another(&mut self, id: &str) {
        let label = words::MAKE_ANOTHER;
        let detail = self.store.detail(id);
        if let Some(line) = self.blocked_line() {
            return self.said_on(id, line, label);
        }
        match draft::gone_cause(&self.world, &detail.model_id, &detail.model) {
            Some(Cause::ModelUnlisted { model }) => {
                return self.said_on(id, words::v9b(&model), label);
            }
            Some(_) => return self.said_on(id, words::v9(&detail.model), label),
            None => {}
        }
        let Some(mi) = self
            .world
            .models
            .iter()
            .position(|m| m.id() == detail.model_id)
        else {
            return self.said_on(id, words::v9b(&detail.model), label);
        };
        let text = match draft::check_text(&detail.description) {
            Ok(t) => t,
            Err(r) => return self.said_on(id, r.words().into(), label),
        };
        let fresh = new_id(self.ids.as_ref(), |x| {
            self.drafts.contains_key(x) || self.store.get(x).is_some()
        });
        let picks = Self::picks_of(&detail);
        match self.create(fresh, mi, &picks, &text) {
            Ok(()) => {
                if let Some(p) = self.pages.get_mut(id) {
                    p.said = Some((words::STARTED_ANOTHER.into(), "ok", label));
                }
                self.push(Fx::Set(id.to_string()));
            }
            Err(w) => self.said_on(id, w, label),
        }
    }

    /// "Change it" on the time card: nothing was started, so the job goes and the page is a new
    /// one, filled in with what it asked for.
    fn change_needs_go(&mut self, id: &str) {
        let Some(job) = self.store.get(id).cloned() else {
            return;
        };
        let draft = self.change_of(&job);
        if self.surface.records && !self.store.writable() {
            return self.said_on(id, words::newer_list(words::CHANGE_IT), words::CHANGE_IT);
        }
        if self.store.writable() || !self.surface.records {
            if let Err(e) = self.store.remove(id) {
                log::warn!("workbench: couldn't take a job off the list: {e}");
                return self.said_on(id, words::CHANGE_FAILED.into(), words::CHANGE_IT);
            }
        }
        files::remove_extras(&self.store.thumbs_dir(), &self.store.record_path(id), id);
        self.live.remove(id);
        self.texts.remove(id);
        self.pages.remove(id);
        self.drafts
            .insert(id.to_string(), Draft { field: 1, ..draft });
        self.push(Fx::Set(id.to_string()));
        self.push(Fx::List);
        self.push(Fx::Page);
    }

    /// Whether `o` offers anything for the page to draw (for the tests).
    pub fn offers(o: &Options) -> bool {
        !o.shapes.is_empty() && !o.qualities.is_empty()
    }
}
