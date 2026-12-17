//! The job client (plan G4d, `g4-plan.md` 2.7 and 2.8): one picture or video job against the
//! service [`Gen`] keeps, from the template to the finished files. Loopback only: HTTP through
//! `route_local::http`, events through a [`Connector`] (the websocket; see `socket`).
//!
//! The order of one job ([`Runner::run`]):
//! 1. **Nothing is touched** until the job checks out: ids are ours (v4, lowercase), the model's
//!    entry and its template exist and agree, every file of the entry is on disk at its pinned size
//!    (a miss says which file), and every slot value fits.
//! 2. [`Gen::begin_job`] (gaming, the card, the hub's start). From here **every way out** runs the
//!    same ending: the job's leftovers are swept, `/free` is asked when the pin says so, then
//!    [`Gen::end_job`] (or [`Gen::end_job_stop`] for a job that would not stop).
//! 3. The event stream is connected **before** the submit, so no event is missed.
//! 4. `POST /prompt` with our own `prompt_id` (lowercase v4), `client_id`, the graph, and nothing
//!    else (no `extra_data`). A lost answer is settled by one `GET /queue` and one
//!    `GET /history/<id>`, and one more submit only when neither knows the job.
//! 5. Follow, filtering by our `prompt_id`. The wait on the stream is a deadline, never a tick: the
//!    nearer of `quiet_s` (then one `GET /queue`) and `job_max_s` (then an interrupt). A stop
//!    ([`Cancel`]) wakes the wait.
//! 6. At success **one** `GET /history/<id>`; its files go through `outputs` (never outside the
//!    Workbench's own outputs folder, never named by ComfyUI).
//!
//! Errors are codes ([`JobFailure`]); their words are the page's. A log line names ids and codes,
//! never a prompt, a slot value, a server message or a path.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::gen::{Gen, GenFailure, Need};
use super::install::Fs;
use super::outputs::{self, Found};
use super::pin::{Pin, VideoModel};
use super::socket::{self, ConnectFail, Connector, Event, Next, Socket, Waker};
use super::template::{self, Loader, Prepared, Templates};
use super::times::{self, Run, Times};
use crate::diag::{self, Sink};
use crate::download::request::plain_name;
use crate::route_local::http::{self, NetFail, Reply};

/// How long the interrupt may take to be answered by an `execution_interrupted` event.
pub const STOP_WAIT: Duration = Duration::from_secs(30);
/// How long one HTTP call may take.
pub const CALL_LIMIT: Duration = Duration::from_secs(10);

/// What the runner needs of the pin and of this PC.
#[derive(Debug, Clone)]
pub struct Settings {
    /// `http://127.0.0.1:<port>`.
    pub address: String,
    /// A job running longer than this is interrupted.
    pub job_max: Duration,
    /// No event this long while it runs: one read of the queue.
    pub quiet: Duration,
    /// `/free` after each job.
    pub free_after_job: bool,
    /// ComfyUI's output folder (`<root>\work\output`).
    pub output: PathBuf,
    /// The shared model folder.
    pub models: PathBuf,
    /// The time the interrupt has to be answered.
    pub stop_wait: Duration,
    /// The limit of one HTTP call.
    pub call: Duration,
    /// ComfyUI writes a job's history just after it sends the success event: when the history
    /// doesn't have the job yet, the next event (the queue's `status`) is waited for this long.
    pub lag: Duration,
}

impl Settings {
    /// The pin's own values.
    pub fn from_pin(pin: &Pin) -> Settings {
        Settings {
            address: pin.address.clone(),
            job_max: Duration::from_secs(pin.job_max_s),
            quiet: Duration::from_secs(pin.quiet_s),
            free_after_job: pin.free_after_job,
            output: pin.root.join("work").join("output"),
            models: pin.image_models.clone(),
            stop_wait: STOP_WAIT,
            call: CALL_LIMIT,
            lag: Duration::from_secs(5),
        }
    }
}

/// One job to run.
#[derive(Debug, Clone)]
pub struct Spec {
    /// Our id: the `prompt_id`, and the name every output file starts with. A v4 uuid, lowercase.
    pub job: String,
    /// The event stream's id. A v4 uuid, lowercase.
    pub client_id: String,
    /// The video model's entry id: the job's own copy, never the live choice.
    pub video_model: String,
    /// Values for the template's slots, by slot name.
    pub values: Vec<(String, Value)>,
    /// The outputs folder the files go to.
    pub dest: PathBuf,
    /// The name the files get (a plain name without a dot); several files add `-<n>`.
    pub stem: String,
    /// `WxHxFRAMESxSTEPS`, for the time table; None records nothing.
    pub size_key: Option<String>,
}

/// What the job is doing, as it changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Update {
    /// Submitted: waiting for its turn.
    Waiting,
    /// It began.
    Working,
    /// Step `value` of `max` of the template's own progress node. Never sent without both.
    Step { value: u64, max: u64 },
    /// It finished: its files are being collected.
    Collecting,
}

/// How long it took, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Took {
    pub queue_s: u64,
    /// None when the job never said when its model finished loading.
    pub load_s: Option<u64>,
    pub run_s: u64,
}

/// A finished job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    /// The new names, in the outputs folder.
    pub files: Vec<String>,
    pub took: Took,
    /// The service was started for this job.
    pub cold: bool,
}

/// How a job that began ended without failing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done(Done),
    /// Stopped on request: nothing was kept.
    Stopped,
}

/// Why a job did not make anything. Codes only: the page has the words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobFailure {
    /// The service or the card could not be had (the code says why).
    Start(GenFailure),
    /// The template can't be used with this model or version here; the reason is for the log.
    Template(&'static str),
    /// A file of the model is missing, or not the pinned size: the model's title and the file's name.
    Model { model: String, file: String },
    /// The service stopped answering partway.
    Crashed,
    /// The card ran out of memory.
    Oom,
    /// `job_max_s` passed.
    TooLong,
    /// Anything else.
    Failed(&'static str),
}

impl JobFailure {
    /// A short word for the log.
    pub fn code(&self) -> &'static str {
        match self {
            JobFailure::Start(_) => "start",
            JobFailure::Template(_) => "template",
            JobFailure::Model { .. } => "model",
            JobFailure::Crashed => "crashed",
            JobFailure::Oom => "oom",
            JobFailure::TooLong => "toolong",
            JobFailure::Failed(_) => "failed",
        }
    }
}

/// A stop request for one job, from any thread: ends the wait on the event stream and lets the job
/// thread ask the service to stop. Asking before the job's stream is open is kept.
pub struct Cancel {
    asked: AtomicBool,
    waker: Mutex<Option<Arc<dyn Waker>>>,
}

impl Cancel {
    pub fn new() -> Arc<Cancel> {
        Arc::new(Cancel {
            asked: AtomicBool::new(false),
            waker: Mutex::new(None),
        })
    }

    /// Stop the job.
    pub fn request(&self) {
        self.asked.store(true, Ordering::SeqCst);
        if let Some(w) = self.waker().clone() {
            w.wake();
        }
    }

    pub fn asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst)
    }

    fn waker(&self) -> std::sync::MutexGuard<'_, Option<Arc<dyn Waker>>> {
        self.waker.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn attach(&self, w: Arc<dyn Waker>) {
        *self.waker() = Some(w.clone());
        if self.asked() {
            w.wake();
        }
    }
}

/// Whether `s` is a lowercase v4 uuid.
pub fn uuid_ok(s: &str) -> bool {
    let b = s.as_bytes();
    s.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => matches!(c, b'0'..=b'9' | b'a'..=b'f'),
        })
        && b[14] == b'4'
        && matches!(b[19], b'8' | b'9' | b'a' | b'b')
}

/// A new lowercase v4 uuid. The bits come from the standard library's randomly keyed hasher, the
/// time and a counter (the same source as the store's ids): it names a job, it is not a secret.
pub fn new_uuid() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::BuildHasher;
    use std::sync::atomic::AtomicU64;
    use std::time::{SystemTime, UNIX_EPOCH};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let half = |salt: u8| RandomState::new().hash_one((n, nanos, std::process::id(), salt));
    let (a, b) = (half(0), half(1));
    let h = format!("{a:016x}{b:016x}");
    format!(
        "{}-{}-4{}-{}{}-{}",
        &h[0..8],
        &h[8..12],
        &h[13..16],
        ['8', '9', 'a', 'b'][usize::from(h.as_bytes()[16] % 4)],
        &h[17..20],
        &h[20..32]
    )
}

/// The pinned node classes: one name per line, `#` lines and blanks skipped.
pub fn classes(text: &str) -> HashSet<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// The job client.
pub struct Runner {
    pin: Pin,
    settings: Settings,
    gen: Arc<Gen>,
    templates: Arc<dyn Templates>,
    sockets: Arc<dyn Connector>,
    fs: Arc<dyn Fs + Send + Sync>,
    classes: HashSet<String>,
    /// Where `generation-times.json` is (the Workbench's data folder); None records nothing.
    times: Option<PathBuf>,
    sink: Sink,
}

/// The one ending of a job that began: leftovers swept, the card's memory freed, the service
/// released (stopped when the job would not stop). Its drop runs on every exit, a panic included.
struct Ending<'a> {
    r: &'a Runner,
    job: &'a str,
    stuck: bool,
}

impl Drop for Ending<'_> {
    fn drop(&mut self) {
        outputs::sweep(&self.r.settings.output, self.job);
        if self.r.settings.free_after_job {
            self.r.free();
        }
        if self.stuck {
            self.r.gen.end_job_stop();
            // The service may have written a little more before it was stopped.
            outputs::sweep(&self.r.settings.output, self.job);
        } else {
            self.r.gen.end_job();
        }
    }
}

/// How the follow ended, besides its result.
struct Ended {
    result: Result<Outcome, JobFailure>,
    /// The job would not stop when asked: the service is stopped.
    stuck: bool,
}

impl Runner {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pin: Pin,
        settings: Settings,
        gen: Arc<Gen>,
        templates: Arc<dyn Templates>,
        sockets: Arc<dyn Connector>,
        fs: Arc<dyn Fs + Send + Sync>,
        classes: HashSet<String>,
        times: Option<PathBuf>,
        sink: Sink,
    ) -> Runner {
        Runner {
            pin,
            settings,
            gen,
            templates,
            sockets,
            fs,
            classes,
            times,
            sink,
        }
    }

    fn say(&self, text: &str) {
        (self.sink)(&diag::bounded(&format!("comfyui job: {text}")));
    }

    fn short(job: &str) -> &str {
        job.get(..8).unwrap_or("?")
    }

    /// The entry, its template and the model files, checked, with the graph filled.
    fn prepare(&self, spec: &Spec) -> Result<(VideoModel, Prepared), JobFailure> {
        if !uuid_ok(&spec.job) || !uuid_ok(&spec.client_id) {
            return Err(JobFailure::Template("a job id is not ours"));
        }
        if !plain_name(&spec.stem, outputs::STEM_MAX) || spec.stem.contains('.') {
            return Err(JobFailure::Template("the output name is not plain"));
        }
        let entry = self
            .pin
            .video_model(&spec.video_model)
            .ok_or(JobFailure::Template("no such video model"))?
            .clone();
        let files = entry.download_files(&self.pin);
        if files.len() != entry.files.len() {
            return Err(JobFailure::Template(
                "a file of the model is not in the pin",
            ));
        }
        // Every file of the model, at its pinned size: a miss names the file.
        for d in &files {
            let path = self.settings.models.join(&d.folder).join(&d.file);
            let size = self.fs.stat(&path).map(|s| s.size);
            if size != Some(d.bytes) {
                return Err(JobFailure::Model {
                    model: entry.title.clone(),
                    file: d.file.clone(),
                });
            }
        }
        let t = self
            .templates
            .get(&entry.template)
            .ok_or(JobFailure::Template("no such template"))?;
        let names: HashSet<&str> = files.iter().map(|d| d.file.as_str()).collect();
        let classes: HashSet<&str> = self.classes.iter().map(String::as_str).collect();
        let prepared = template::prepare(&t, &entry, &names, &classes, &spec.job, &spec.values)
            .map_err(JobFailure::Template)?;
        Ok((entry, prepared))
    }

    /// Runs one job. Blocks the calling thread until it ends; `cancel.request()` from another
    /// thread stops it. `on` hears each change as it comes.
    pub fn run(
        &self,
        spec: &Spec,
        cancel: &Arc<Cancel>,
        on: &mut dyn FnMut(Update),
    ) -> Result<Outcome, JobFailure> {
        let (entry, prepared) = self.prepare(spec)?;
        // No way to follow the job: refuse before the service starts or the card is taken.
        if !self.sockets.available() {
            self.say("no event stream in this app");
            return Err(JobFailure::Failed("no event stream"));
        }
        let need = Need {
            mib: (entry.mib_measured && entry.mib > 0).then_some(entry.mib),
        };
        if let Err(e) = self.gen.begin_job(need) {
            self.say(&format!("{} not begun", Self::short(&spec.job)));
            return Err(JobFailure::Start(e));
        }
        let cold = self.gen.cold();
        self.say(&format!("{} begun", Self::short(&spec.job)));
        // From here every way out, a panic included, ends the same way (the guard's drop).
        let mut ending = Ending {
            r: self,
            job: &spec.job,
            stuck: false,
        };
        let mut ended = self.live(spec, &prepared, cancel, on, cold);
        ending.stuck = ended.stuck;
        if let Err(JobFailure::Model { model, file }) = &mut ended.result {
            if model.is_empty() {
                *model = entry.title.clone();
            }
            let _ = file;
        }
        drop(ending);
        match &ended.result {
            Ok(Outcome::Done(d)) => {
                self.say(&format!("{} done", Self::short(&spec.job)));
                if let (Some(dir), Some(size)) = (&self.times, &spec.size_key) {
                    let mut t = Times::read(dir);
                    let run = Run {
                        queue_s: d.took.queue_s,
                        load_s: d.took.load_s,
                        run_s: d.took.run_s,
                        cold: d.cold,
                    };
                    if t.add(&entry.id, size, run) && t.write(dir).is_err() {
                        self.say("times not written");
                    }
                }
            }
            Ok(Outcome::Stopped) => self.say(&format!("{} stopped", Self::short(&spec.job))),
            Err(e) => self.say(&format!("{} ended: {}", Self::short(&spec.job), e.code())),
        }
        ended.result
    }

    /// `/free`, once. Its answer changes nothing for the job.
    fn free(&self) {
        let body = json!({"unload_models": true, "free_memory": true});
        match http::post_json(&self.settings.address, "/free", &body, self.settings.call) {
            Ok(r) if r.status == 200 => {}
            _ => self.say("free was not answered"),
        }
    }

    fn get(&self, path: &str) -> Result<Reply, NetFail> {
        http::get_reply(&self.settings.address, path, self.settings.call)
    }

    fn post(&self, path: &str, body: &Value) -> Result<Reply, NetFail> {
        http::post_json(&self.settings.address, path, body, self.settings.call)
    }

    /// Whether the service answers at all.
    fn answers(&self) -> bool {
        self.get("/system_stats").is_ok_and(|r| r.status == 200)
    }

    /// Where `job` is in the queue: `Some(true)` waiting or running, `Some(false)` not in it,
    /// None when the queue could not be read.
    fn queued(&self, job: &str) -> Option<bool> {
        let r = self.get("/queue").ok().filter(|r| r.status == 200)?;
        let body = r.body?;
        let has = |k: &str| {
            body.get(k).and_then(Value::as_array).is_some_and(|l| {
                l.iter()
                    .take(10_000)
                    .any(|e| e.get(1).and_then(Value::as_str) == Some(job))
            })
        };
        Some(has("queue_running") || has("queue_pending"))
    }

    /// `/history/<job>`: the entry when the service knows the job.
    fn history(&self, job: &str) -> Result<Option<Value>, NetFail> {
        let r = self.get(&format!("/history/{job}"))?;
        if r.status != 200 {
            return Err(NetFail::Garbled);
        }
        Ok(r.body.and_then(|b| b.get(job).cloned()))
    }

    fn live(
        &self,
        spec: &Spec,
        prep: &Prepared,
        cancel: &Arc<Cancel>,
        on: &mut dyn FnMut(Update),
        cold: bool,
    ) -> Ended {
        let fail = |e: JobFailure| Ended {
            result: Err(e),
            stuck: false,
        };
        let (mut socket, waker) = match self
            .sockets
            .connect(&self.settings.address, &spec.client_id)
        {
            Ok(c) => c,
            Err(ConnectFail::Unavailable) => {
                self.say("no websocket client in this app");
                return fail(JobFailure::Failed("no event stream"));
            }
            Err(ConnectFail::Refused) => return fail(JobFailure::Crashed),
        };
        cancel.attach(waker);
        // Stopped while the service was starting: nothing was submitted, nothing to take back.
        if cancel.asked() {
            return Ended {
                result: Ok(Outcome::Stopped),
                stuck: false,
            };
        }
        if let Err(e) = self.submit(spec, prep) {
            return fail(e);
        }
        on(Update::Waiting);
        let mut f = Follow::new(self, spec, prep, cold);
        f.run(&mut socket, cancel, on)
    }

    /// `POST /prompt`. A refusal is classified; a lost answer is settled as the plan says.
    fn submit(&self, spec: &Spec, prep: &Prepared) -> Result<(), JobFailure> {
        let body = json!({
            "prompt": prep.graph,
            "client_id": spec.client_id,
            "prompt_id": spec.job,
        });
        for attempt in 0..2 {
            match self.post("/prompt", &body) {
                Ok(r) if r.status == 200 => return Ok(()),
                Ok(r) if r.status == 400 => return Err(refusal(r.body.as_ref(), &prep.loaders)),
                Ok(_) => return Err(JobFailure::Failed("the service refused the job")),
                Err(_) => {
                    // The answer was lost, or never came: does the service know the job?
                    match (self.queued(&spec.job), self.history(&spec.job)) {
                        (Some(true), _) | (_, Ok(Some(_))) => return Ok(()),
                        (None, Err(_)) => return Err(JobFailure::Crashed),
                        _ if attempt == 1 => return Err(JobFailure::Crashed),
                        _ => {}
                    }
                }
            }
        }
        Err(JobFailure::Crashed)
    }
}

/// What a 400 from `/prompt` means: a model file the service doesn't list (when the input is one
/// of the template's loaders) is the model's; anything else is the template's.
fn refusal(body: Option<&Value>, loaders: &[Loader]) -> JobFailure {
    let errors = body
        .and_then(|b| b.get("node_errors"))
        .and_then(Value::as_object);
    for (node, e) in errors.into_iter().flatten().take(200) {
        for one in e
            .get("errors")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(50)
        {
            if one.get("type").and_then(Value::as_str) != Some("value_not_in_list") {
                continue;
            }
            let input = one
                .get("extra_info")
                .and_then(|x| x.get("input_name"))
                .and_then(Value::as_str);
            if let Some(l) = loaders
                .iter()
                .find(|l| &l.at.node == node && Some(l.at.input.as_str()) == input)
            {
                return JobFailure::Model {
                    model: String::new(),
                    file: l.file.clone(),
                };
            }
        }
    }
    JobFailure::Template("the service refused the graph")
}

/// Why the job is being stopped.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Why {
    User,
    TooLong,
}

struct Follow<'a> {
    r: &'a Runner,
    spec: &'a Spec,
    prep: &'a Prepared,
    cold: bool,
    submitted: Instant,
    began: Option<Instant>,
    first_step: Option<Instant>,
    stopping: Option<(Why, Instant)>,
    reconnected: bool,
}

impl<'a> Follow<'a> {
    fn new(r: &'a Runner, spec: &'a Spec, prep: &'a Prepared, cold: bool) -> Follow<'a> {
        Follow {
            r,
            spec,
            prep,
            cold,
            submitted: Instant::now(),
            began: None,
            first_step: None,
            stopping: None,
            reconnected: false,
        }
    }

    fn end(&self, result: Result<Outcome, JobFailure>) -> Ended {
        Ended {
            result,
            stuck: false,
        }
    }

    fn stuck(&self, why: Why) -> Ended {
        Ended {
            result: match why {
                Why::User => Ok(Outcome::Stopped),
                Why::TooLong => Err(JobFailure::TooLong),
            },
            stuck: true,
        }
    }

    /// Ask the service to stop the job: out of the line if it hasn't begun, and an interrupt
    /// aimed at this job. Returns true when it is already gone (it never began).
    fn ask_stop(&mut self, why: Why) -> bool {
        let id = &self.spec.job;
        self.r.say(&format!("{} stop asked", Runner::short(id)));
        if self.began.is_none() {
            let _ = self.r.post("/queue", &json!({"delete": [id]}));
        }
        let _ = self.r.post("/interrupt", &json!({"prompt_id": id}));
        self.stopping = Some((why, later(Instant::now(), self.r.settings.stop_wait)));
        // Out of the line before it began: no event will say so.
        self.began.is_none() && self.r.queued(id) == Some(false)
    }

    fn stopped(&self, why: Why) -> Ended {
        self.end(match why {
            Why::User => Ok(Outcome::Stopped),
            Why::TooLong => Err(JobFailure::TooLong),
        })
    }

    fn run(
        &mut self,
        socket: &mut Box<dyn Socket>,
        cancel: &Arc<Cancel>,
        on: &mut dyn FnMut(Update),
    ) -> Ended {
        let max_at = later(self.submitted, self.r.settings.job_max);
        let mut quiet_at = later(self.submitted, self.r.settings.quiet);
        loop {
            // Every limit is looked at on every pass, whatever the stream delivers: a job that
            // keeps sending frames still meets `job_max_s`, and a stop that is not answered
            // still ends.
            if cancel.asked() && self.stopping.is_none() && self.ask_stop(Why::User) {
                return self.stopped(Why::User);
            }
            let now = Instant::now();
            if let Some((why, by)) = self.stopping {
                if now >= by {
                    return self.not_answered(why);
                }
            } else if now >= max_at {
                if self.ask_stop(Why::TooLong) {
                    return self.stopped(Why::TooLong);
                }
                continue;
            } else if now >= quiet_at {
                match self.r.queued(&self.spec.job) {
                    Some(true) => quiet_at = later(now, self.r.settings.quiet),
                    Some(false) => {
                        if let Some(done) = self.settle_from_history(on) {
                            return done;
                        }
                        return self.end(Err(JobFailure::Failed("the job left the line")));
                    }
                    None => return self.end(Err(JobFailure::Crashed)),
                }
                continue;
            }
            let due = match self.stopping {
                Some((_, by)) => by,
                None => quiet_at.min(max_at),
            };
            let wait = due.saturating_duration_since(now);
            match socket.next(wait) {
                Next::Text(t) => {
                    let Some(ev) = socket::parse(&t, &self.spec.job) else {
                        continue;
                    };
                    // Only our own job's events show it is alive; a broadcast is not one.
                    if ev != Event::Other {
                        quiet_at = later(Instant::now(), self.r.settings.quiet);
                    }
                    if let Some(done) = self.event(ev, socket, on) {
                        return done;
                    }
                }
                Next::Woken | Next::Quiet => {}
                Next::Lost => {
                    if let Some(done) = self.lost(socket, cancel, on) {
                        return done;
                    }
                    quiet_at = later(Instant::now(), self.r.settings.quiet);
                }
            }
        }
    }

    /// The stop was not answered by an event in time. Before the service is called stuck (and
    /// stopped), the queue is read once: a job that is no longer running was stopped.
    fn not_answered(&mut self, why: Why) -> Ended {
        match self.r.queued(&self.spec.job) {
            Some(false) => self.stopped(why),
            _ => {
                self.r.say("the stop was not answered in time");
                self.stuck(why)
            }
        }
    }

    /// One event of ours. Some(end) when the job is over.
    fn event(
        &mut self,
        ev: Event,
        socket: &mut Box<dyn Socket>,
        on: &mut dyn FnMut(Update),
    ) -> Option<Ended> {
        if let Some((why, _)) = self.stopping {
            // Being stopped: the interrupt, or the job finishing first, ends it. Nothing is kept.
            return match ev {
                Event::Interrupted | Event::Success | Event::Executing { node: None } => {
                    Some(self.stopped(why))
                }
                Event::Error { .. } => Some(self.stopped(why)),
                _ => None,
            };
        }
        match ev {
            Event::Start => {
                self.began.get_or_insert_with(Instant::now);
                on(Update::Working);
            }
            Event::Progress { node, value, max } => {
                if self.prep.progress_node.as_deref() == Some(node.as_str())
                    && max > 0
                    && value <= max
                {
                    self.began.get_or_insert_with(Instant::now);
                    self.first_step.get_or_insert_with(Instant::now);
                    on(Update::Step { value, max });
                }
            }
            Event::Success => return Some(self.collect(socket, on)),
            Event::Executing { node: None } if self.began.is_some() => {
                return Some(self.collect(socket, on))
            }
            Event::Error { oom, node_type } => {
                self.r.say(&format!(
                    "{} execution error in {}{}",
                    Runner::short(&self.spec.job),
                    if node_type.is_empty() {
                        "-"
                    } else {
                        &node_type
                    },
                    if oom { " (out of memory)" } else { "" }
                ));
                return Some(self.end(Err(if oom {
                    JobFailure::Oom
                } else {
                    JobFailure::Failed("the job reported an error")
                })));
            }
            Event::Interrupted => {
                // Not asked by us: someone else stopped it.
                return Some(self.end(Err(JobFailure::Failed("the job was interrupted"))));
            }
            Event::Cached | Event::Executing { .. } | Event::Executed { .. } | Event::Other => {}
        }
        None
    }

    /// The stream broke. One read of whether the service answers; if it does, one reconnect and
    /// one read of the history. Some(end) when the job is over.
    fn lost(
        &mut self,
        socket: &mut Box<dyn Socket>,
        cancel: &Arc<Cancel>,
        on: &mut dyn FnMut(Update),
    ) -> Option<Ended> {
        self.r.say("event stream lost");
        // While stopping, a loss may come with the stop itself: it doesn't use up the one reconnect.
        let stopping = self.stopping;
        if (self.reconnected && stopping.is_none()) || !self.r.answers() {
            return Some(self.end(Err(JobFailure::Crashed)));
        }
        if stopping.is_none() {
            self.reconnected = true;
        }
        match self
            .r
            .sockets
            .connect(&self.r.settings.address, &self.spec.client_id)
        {
            Ok((s, w)) => {
                *socket = s;
                cancel.attach(w);
            }
            Err(_) => return Some(self.end(Err(JobFailure::Crashed))),
        }
        if let Some((why, _)) = stopping {
            // A stopped job's history says "error": that is the stop, not a failure.
            return match (
                self.r.history(&self.spec.job),
                self.r.queued(&self.spec.job),
            ) {
                (Ok(Some(e)), _) if status(&e).is_some() => Some(self.stopped(why)),
                (_, Some(false)) => Some(self.stopped(why)),
                _ => None,
            };
        }
        self.settle_from_history(on)
    }

    /// The history says the job is over (success or error), or it doesn't yet.
    fn settle_from_history(&mut self, on: &mut dyn FnMut(Update)) -> Option<Ended> {
        match self.r.history(&self.spec.job) {
            Ok(Some(e)) => match status(&e) {
                Some(true) => Some(self.collect_from(e, on)),
                Some(false) => {
                    Some(self.end(Err(JobFailure::Failed("the history says it failed"))))
                }
                None => None,
            },
            Ok(None) => None,
            Err(_) => Some(self.end(Err(JobFailure::Crashed))),
        }
    }

    /// The one read of the history at success. The service writes it a moment after the success
    /// event, so a history without the job waits for the next event (never a timer loop) and reads
    /// once more.
    fn collect(&mut self, socket: &mut Box<dyn Socket>, on: &mut dyn FnMut(Update)) -> Ended {
        for attempt in 0..2 {
            match self.r.history(&self.spec.job) {
                Ok(Some(e)) => return self.collect_from(e, on),
                Ok(None) if attempt == 0 => {
                    let _ = socket.next(self.r.settings.lag);
                }
                Ok(None) => {
                    return self.end(Err(JobFailure::Failed("the history has no such job")))
                }
                Err(_) => return self.end(Err(JobFailure::Crashed)),
            }
        }
        self.end(Err(JobFailure::Crashed))
    }

    fn collect_from(&mut self, entry: Value, on: &mut dyn FnMut(Update)) -> Ended {
        on(Update::Collecting);
        let ended = Instant::now();
        // A preview a node saves as `temp` is not a result: skipped, never taken.
        let found: Vec<Found> = outputs::found(&entry)
            .into_iter()
            .filter(|f| f.kind != "temp")
            .collect();
        if found.is_empty() {
            return self.end(Err(JobFailure::Failed("the job made no file")));
        }
        let mut files: Vec<String> = Vec::new();
        for f in &found {
            match outputs::take(
                &self.r.settings.output,
                &self.spec.job,
                f,
                &self.spec.dest,
                &self.spec.stem,
            ) {
                Ok(name) => files.push(name),
                Err(why) => {
                    self.r.say(&format!(
                        "{} a file was not taken: {why:?}",
                        Runner::short(&self.spec.job)
                    ));
                    // Nothing half done is kept.
                    for n in &files {
                        let _ = std::fs::remove_file(Path::new(&self.spec.dest).join(n));
                    }
                    return self.end(Err(JobFailure::Failed("an output was refused")));
                }
            }
        }
        let secs = |a: Instant, b: Instant| b.saturating_duration_since(a).as_secs();
        let began = self.began.unwrap_or(self.submitted);
        let took = match self.first_step {
            Some(step) => Took {
                queue_s: secs(self.submitted, began),
                load_s: Some(secs(began, step)),
                run_s: secs(step, ended),
            },
            None => Took {
                queue_s: secs(self.submitted, began),
                load_s: None,
                run_s: secs(began, ended),
            },
        };
        self.end(Ok(Outcome::Done(Done {
            files,
            took,
            cold: self.cold,
        })))
    }
}

/// `t` plus `d`, or a far-off time when that would not fit.
fn later(t: Instant, d: Duration) -> Instant {
    t.checked_add(d)
        .unwrap_or_else(|| t + Duration::from_secs(10 * 365 * 24 * 3600))
}

/// Whether a history entry says the job succeeded (`Some(true)`), failed (`Some(false)`), or isn't
/// over (None).
fn status(entry: &Value) -> Option<bool> {
    let s = entry.get("status")?;
    match s.get("status_str").and_then(Value::as_str)? {
        "success" if s.get("completed").and_then(Value::as_bool) != Some(false) => Some(true),
        "error" => Some(false),
        _ => None,
    }
}

/// The estimate of a job of `size` with `entry`: this PC's own history, else the entry's table.
pub fn estimate(dir: &Path, entry: &VideoModel, size: &str, cold: bool) -> Option<u64> {
    times::estimate(&Times::read(dir), entry, size, cold)
}
