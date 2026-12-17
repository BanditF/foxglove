//! Pictures and videos in the Workbench (G5a; plan `review\workbench\g5-ux-plan.md`): the job
//! store (read side), the Workbench page's section with its gallery, the list's group and a job's
//! own page with Show file, Play and Delete. **Nothing real makes a picture yet**: there is no
//! runtime and no job client, so on a PC the group and the section are not drawn and the
//! Workbench page and its list are exactly what they were. Jobs here come from fixtures (the
//! tests and renders write the store's files), and the job client is a test double behind one
//! switch in shipped data (`generate.toml`, `fake_jobs = false`).
//!
//! Promise for the runner (G5b): the Making line says a Waiting job carries on by itself when
//! `hub.gaming` goes false, so the runner must start it with no press then (an acceptance row).
//! A chat turn is the opposite (nothing is sent again by itself): don't mix the two.
//!
//! - [`store`]: `<data>\generate\jobs.json` and a record per job.
//! - [`words`]: the plan's words, in one place.
//! - [`page`]: the section, a tile, a job's page.
//! - [`files`]: thumbnails, and the shell behind [`Opener`]; every path is checked first.
//!
//! **Surface.** Every builder takes a [`Surface`]. The app has only [`Surface::NORMAL`]. A private
//! app (G10b, contract C-3) is one other value: it opens no file or folder, shows no path, takes
//! no text from a description into a title, writes no record and keeps no cache on disk
//! (plan §7). The tests hold every such control behind it.
//!
//! **No polling.** A thumbnail is made once, off the app's thread, when its tile comes into sight;
//! a press that opens something runs off the thread too. Their answers come back as one input
//! each ([`Made`]). Assets go to the hub only while the page that names them is in sight.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use foxglove_plugin::hideout::{
    code, ChildGroup, ChildOpened, ChildRow, Mark, RowAction, RpcError, UiAssetPut,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::pictures::{Refused, Thumb};
use crate::route_comfy::options::Options;
use files::{Got, Open, Opener, Outcome};
use page::{JobView, SectionView, Setup, Shown};
use store::{Job, Kind, State, Store};

pub mod age;
pub mod draft;
pub mod files;
mod jobs;
pub mod page;
mod run;
pub mod store;
pub mod words;

pub use run::{Progress, Run};

/// The list group's id, and the page button's `group`.
pub const GROUP: &str = page::GROUP;
/// A group's note is at most this many characters (contract §5.10).
pub const NOTE_CHARS: usize = 120;
/// The shipped switches.
pub const SHIPPED: &str = include_str!("../../generate.toml");
/// Thumbnails made in one batch on the picture thread.
const BATCH: usize = 8;
/// What the app remembers having put on the hub, in bytes: well under the hub's 64 MiB, which
/// every app shares.
const SENT_BYTES: usize = 12 * 1024 * 1024;

/// What a surface may do (plan §7). The app's own is [`Surface::NORMAL`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Surface {
    /// Show file, Open folder and Play (they leave traces in recent files, jump lists and the
    /// player's history).
    pub files: bool,
    /// A path on the page: the outputs folder in the group's note, a file's path.
    pub paths: bool,
    /// The description's words in a row title, a tab title or a heading.
    pub text_titles: bool,
    /// The index is written (a finished job's "opened" mark).
    pub records: bool,
    /// Thumbnails are kept on disk.
    pub thumb_cache: bool,
}

impl Surface {
    /// The Workbench's own surface: everything.
    pub const NORMAL: Surface = Surface {
        files: true,
        paths: true,
        text_titles: true,
        records: true,
        thumb_cache: true,
    };
}

/// The gallery's kind filter (S5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Show {
    All,
    Pictures,
    Videos,
}

impl Show {
    pub fn words(self) -> &'static str {
        match self {
            Show::All => words::SHOW_ALL,
            Show::Pictures => words::SHOW_PICTURES,
            Show::Videos => words::SHOW_VIDEOS,
        }
    }

    fn of(said: &str) -> Option<Show> {
        [Show::All, Show::Pictures, Show::Videos]
            .into_iter()
            .find(|s| s.words() == said)
    }
}

/// The gallery's order (S6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Newest,
    Oldest,
}

impl Order {
    pub fn words(self) -> &'static str {
        match self {
            Order::Newest => words::NEWEST,
            Order::Oldest => words::OLDEST,
        }
    }

    fn of(said: &str) -> Option<Order> {
        [Order::Newest, Order::Oldest]
            .into_iter()
            .find(|o| o.words() == said)
    }
}

#[derive(Deserialize, Default)]
struct Switch {
    #[serde(default)]
    fake_jobs: bool,
}

/// What the app asks of the thing that makes pictures and videos. The real one (PR 2 of G5b) is
/// the job client over `route_comfy::job`; today only the test double stands behind it.
pub trait JobClient: Send {
    /// Stops job `id` (waiting or being made): Stop, and Delete of a job that is still going.
    fn stop(&mut self, id: &str);

    /// Hands job `run` to the maker, now: nothing else is being made. Err: it couldn't be handed
    /// over, and nothing runs. Its updates and its end come back as [`Progress`]
    /// ([`Made::Progress`]). The default has no maker behind it.
    fn start(&mut self, _run: &Run) -> Result<(), words::Cause> {
        Err(words::Cause::NoStream)
    }
}

/// The test double: records every start and stop, and can refuse a start.
#[derive(Clone, Default)]
pub struct FakeClient {
    pub stopped: Arc<Mutex<Vec<String>>>,
    /// Every job handed over, in order.
    pub started: Arc<Mutex<Vec<Run>>>,
    /// What the next start answers (None: it takes the job).
    pub refuse: Arc<Mutex<Option<words::Cause>>>,
}

impl JobClient for FakeClient {
    fn stop(&mut self, id: &str) {
        self.stopped
            .lock()
            .expect("the fake's log")
            .push(id.to_string());
    }

    fn start(&mut self, run: &Run) -> Result<(), words::Cause> {
        if let Some(c) = self.refuse.lock().expect("the fake's answer").clone() {
            return Err(c);
        }
        self.started
            .lock()
            .expect("the fake's log")
            .push(run.clone());
        Ok(())
    }
}

/// What the picture thread and the shell threads hand back to the app's loop.
pub enum Made {
    /// A batch of thumbnails: the job, the side and what came of it.
    Thumbs {
        batch: u64,
        results: Vec<(String, u32, Got)>,
    },
    /// A press that opens something ended. `job`: the page it came from (None: the folder).
    Opened {
        what: Open,
        job: Option<String>,
        outcome: Outcome,
    },
    /// (G5b) The maker said something of job `id`: how far it is, or how it ended.
    Progress { id: String, progress: Progress },
}

/// What the app must send the hub after a call into [`Generate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fx {
    /// The Workbench page changed.
    Page,
    /// The list changed.
    List,
    /// A job's page changed.
    Set(String),
    /// A job is gone: its tabs close.
    Gone(String),
    /// (G5b) Last picks to save in `[generate]` of the settings file, in one write.
    Save(Vec<(&'static str, String)>),
}

/// A thumbnail's state.
#[derive(Clone)]
enum Thumbed {
    Pending,
    Shown(Thumb),
    /// The file isn't there, or isn't one the app may show.
    Missing,
    /// The file is there but can't be made small.
    Unshown,
}

/// An open job page's own state: it is gone with the page.
struct JobPage {
    visible: bool,
    confirming: bool,
    /// The last answer: words, tone, and the button it answers (its label on the page).
    said: Option<(String, &'static str, &'static str)>,
    /// (G5b) The form of "Change it and make another": what was changed on this page.
    change: draft::Draft,
    /// The form is open (Change it was pressed).
    change_open: bool,
}

/// Pictures and videos in the Workbench.
pub struct Generate {
    store: Store,
    /// None: nobody has said whether pictures can be made; nothing is shown (the shipped state).
    setup: Option<Setup>,
    outputs: PathBuf,
    surface: Surface,
    client: Option<Box<dyn JobClient>>,
    opener: Arc<dyn Opener>,
    tx: Option<std::sync::mpsc::Sender<crate::live::Input>>,
    show: Show,
    order: Order,
    shown: usize,
    said: Option<(String, &'static str)>,
    pages: HashMap<String, JobPage>,
    thumbs: HashMap<(String, u32), Thumbed>,
    queue: VecDeque<(String, u32)>,
    batch: u64,
    thumbing: Option<u64>,
    opening: usize,
    sent: VecDeque<(String, usize)>,
    assets: Vec<UiAssetPut>,
    in_sight: bool,
    fx: Vec<Fx>,
    // ---- G5b ----
    /// What the page knows besides itself, as the app last said.
    world: draft::World,
    /// The option data of each video model's template (none is shipped yet: fixtures only).
    options: HashMap<String, Options>,
    /// `<data>`: where the settings file and the history of times are.
    data: Option<PathBuf>,
    saved: draft::Saved,
    clock: draft::Clock,
    /// New pictures or videos being described: by their future job id.
    drafts: HashMap<String, draft::Draft>,
    /// What is known of the jobs in the line or being made, in memory only.
    live: HashMap<String, run::Live>,
    /// The jobs that wait, in the order they were pressed.
    line: VecDeque<String>,
    /// The job being made (a job deleted meanwhile stays here until the maker says it ended).
    running: Option<String>,
    /// A waiting job's description exactly as cleaned: the one value its run is made from.
    texts: HashMap<String, String>,
    /// How this PC's own runs timed; read when a draft opens and when a job ends.
    times: crate::route_comfy::times::Times,
    /// How many times the history of times was read (the tests count).
    time_reads: usize,
    /// A test's own source of job ids.
    ids: Option<IdSource>,
}

/// Where job ids come from when a test gives them.
pub type IdSource = Arc<dyn Fn() -> u64 + Send + Sync>;

impl Generate {
    /// The shipped state: the switches of `generate.toml` (off), the store under `data`. With
    /// `fake_jobs` off nothing is shown until a job is in the store.
    pub fn shipped(data: &Path, writable: bool) -> Generate {
        let switch: Switch = toml::from_str(SHIPPED).unwrap_or_default();
        let mut g = Generate::new(
            &data.join("generate"),
            Path::new(files::DEFAULT_OUTPUTS),
            writable,
        )
        .with_data(data);
        // What was waiting or being made when Hideout closed did not finish (plan Q3 A).
        g.after_restart();
        if switch.fake_jobs {
            g = g.with_setup(Setup::Installed).with_fake_client();
        }
        g
    }

    /// A store in `dir` (`<data>\generate`) and the outputs folder `outputs`. Nothing is shown
    /// until there are jobs or a setup is given.
    pub fn new(dir: &Path, outputs: &Path, writable: bool) -> Generate {
        Generate {
            store: Store::open(dir, writable),
            setup: None,
            outputs: outputs.to_path_buf(),
            surface: Surface::NORMAL,
            client: None,
            opener: Arc::new(files::Shell),
            tx: None,
            show: Show::All,
            order: Order::Newest,
            shown: page::TILES,
            said: None,
            pages: HashMap::new(),
            thumbs: HashMap::new(),
            queue: VecDeque::new(),
            batch: 0,
            thumbing: None,
            opening: 0,
            sent: VecDeque::new(),
            assets: Vec::new(),
            in_sight: false,
            fx: Vec::new(),
            world: draft::World::default(),
            options: HashMap::new(),
            data: None,
            saved: draft::Saved::default(),
            clock: Arc::new(draft::Stamp::now),
            drafts: HashMap::new(),
            live: HashMap::new(),
            line: VecDeque::new(),
            running: None,
            texts: HashMap::new(),
            times: crate::route_comfy::times::Times::default(),
            time_reads: 0,
            ids: None,
        }
    }

    /// Whether pictures can be made (G5a: a stub that says no unless a switch or a test says
    /// otherwise).
    pub fn available(&self) -> bool {
        self.setup == Some(Setup::Installed)
    }

    pub fn setup(&self) -> Option<Setup> {
        self.setup
    }

    /// The app's reading of the maker (G5b): what the section shows. Nothing is changed when the
    /// answer is the same.
    pub fn set_setup(&mut self, setup: Option<Setup>) {
        if self.setup != setup {
            self.setup = setup;
            self.push(Fx::Page);
            self.push(Fx::List);
        }
    }

    pub fn with_setup(mut self, setup: Setup) -> Generate {
        self.setup = Some(setup);
        self
    }

    /// The fake job client (the data switch's, and the tests').
    pub fn with_fake_client(mut self) -> Generate {
        self.client = Some(Box::new(FakeClient::default()));
        self
    }

    pub fn with_client(mut self, client: Box<dyn JobClient>) -> Generate {
        self.client = Some(client);
        self
    }

    /// The option data of each video model's template, by the model's id (fixtures; the shipped
    /// data comes with PR 3).
    pub fn with_options(mut self, options: HashMap<String, Options>) -> Generate {
        self.options = options;
        self
    }

    /// `<data>`: where `workbench.toml` and `generation-times.json` are.
    pub fn with_data(mut self, data: &Path) -> Generate {
        self.data = Some(data.to_path_buf());
        self
    }

    /// Where job ids come from (a test's own numbers).
    pub fn with_ids(mut self, ids: IdSource) -> Generate {
        self.ids = Some(ids);
        self
    }

    /// Where the time comes from (a test's clock can stand still).
    pub fn with_clock(mut self, clock: draft::Clock) -> Generate {
        self.clock = clock;
        self
    }

    /// What opens files and folders. Tests record.
    pub fn with_opener(mut self, opener: Arc<dyn Opener>) -> Generate {
        self.opener = opener;
        self
    }

    pub fn with_surface(mut self, surface: Surface) -> Generate {
        self.surface = surface;
        self
    }

    /// Where the app's loop hears the picture thread and the shell threads.
    pub fn attach(&mut self, tx: std::sync::mpsc::Sender<crate::live::Input>) {
        self.tx = Some(tx);
    }

    pub fn surface(&self) -> &Surface {
        &self.surface
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn outputs(&self) -> &Path {
        &self.outputs
    }

    /// What the section shows: the setup, or "installed" once there are jobs. None: nothing is
    /// drawn (no runtime known and no jobs).
    fn setup_shown(&self) -> Option<Setup> {
        if !self.store.jobs().is_empty() {
            Some(Setup::Installed)
        } else {
            self.setup
        }
    }

    /// Whether anything of this is drawn at all.
    pub fn shown(&self) -> bool {
        self.setup_shown().is_some()
    }

    /// What waits to be sent: the Workbench page, the list, a job's page, a gone job.
    pub fn take_fx(&mut self) -> Vec<Fx> {
        let mut fx = std::mem::take(&mut self.fx);
        fx.dedup();
        fx
    }

    /// The thumbnails to put on the hub now, before the page that names them.
    pub fn take_assets(&mut self) -> Vec<UiAssetPut> {
        std::mem::take(&mut self.assets)
    }

    /// Whether a thumbnail or an open is still being made (tests wait for none).
    pub fn pending(&self) -> bool {
        self.thumbing.is_some() || !self.queue.is_empty() || self.opening > 0
    }

    fn push(&mut self, fx: Fx) {
        if !self.fx.contains(&fx) {
            self.fx.push(fx);
        }
    }

    // ---- the section and the list ----

    fn thumb_of(&self, job: &Job, side: u32) -> Option<Shown> {
        let t = match self.thumbs.get(&(job.id.clone(), side)) {
            Some(Thumbed::Shown(t)) => t,
            _ => return None,
        };
        // A tree names only what the hub already has.
        self.sent.iter().any(|(h, _)| *h == t.hash).then(|| Shown {
            hash: t.hash.clone(),
            width: t.width,
            height: t.height,
        })
    }

    /// The Workbench page's section, when there is one to draw.
    pub fn section(&self, gaming: bool) -> Option<Value> {
        self.section_say(gaming, &crate::gaming::Cause::Unnamed)
    }

    /// [`Generate::section`] with why Gaming mode holds (gaming v2), for Making's line.
    pub fn section_say(&self, gaming: bool, cause: &crate::gaming::Cause) -> Option<Value> {
        let setup = self.setup_shown()?;
        let thumb = |job: &Job| self.thumb_of(job, files::TILE_SIDE);
        let said = self.said.as_ref().map(|(w, t)| (w.as_str(), *t));
        Some(page::section(
            &self.surface,
            &SectionView {
                setup,
                jobs: self.store.jobs(),
                show: self.show,
                order: self.order,
                shown: self.shown,
                gaming,
                cause,
                said,
                thumb: &thumb,
            },
        ))
    }

    /// The list's group: its title, the note, New, and the rows newest first, at most 100. The
    /// group is sent even with no rows, so that its New works on a PC that made nothing yet.
    pub fn group(&self) -> Option<(ChildGroup, u64)> {
        if self.setup_shown() != Some(Setup::Installed) {
            return None;
        }
        let jobs = self.store.jobs();
        let rows: Vec<ChildRow> = jobs
            .iter()
            .take(page::ROWS)
            .map(|job| {
                let title = page::title_of(&self.surface, jobs, job);
                let (mark, said) = match page::mark_of(job) {
                    Some((m, w)) => (
                        match m {
                            "running" => Mark::Running,
                            "ok" => Mark::Ok,
                            _ => Mark::Attention,
                        },
                        Some(w.to_string()),
                    ),
                    None => (Mark::None, None),
                };
                ChildRow {
                    id: job.id.clone(),
                    action: Some(RowAction {
                        label: words::DELETE.into(),
                        ask: words::ask(&title, page::removes(job)),
                        confirm: words::DELETE_FOREVER.into(),
                    }),
                    title,
                    mark,
                    said,
                }
            })
            .collect();
        let newest = jobs.iter().map(|j| j.at).max().unwrap_or(0);
        let note = self
            .surface
            .paths
            .then(|| words::saved_in(&files::shown_path(&self.outputs)));
        Some((
            ChildGroup {
                id: GROUP.into(),
                title: words::HEADING.into(),
                note,
                rows,
                new: Some(words::NEW.into()),
            },
            newest,
        ))
    }

    // ---- a job's page ----

    /// The job id of child page `panel` (`workbench.g-…`).
    pub fn job_of(panel: &str, parent: &str) -> Option<String> {
        let (p, child) = panel.split_once('.')?;
        (p == parent && store::id_ok(child)).then(|| child.to_string())
    }

    fn view_of<'a>(
        &'a self,
        job: &'a Job,
        detail: &'a Detail,
        path: &'a str,
        folder: &'a str,
        ui: page::Ui,
    ) -> JobView<'a> {
        let page = self.pages.get(&job.id);
        let file_there = job
            .file
            .as_deref()
            .is_some_and(|f| files::is_there(&self.outputs, f));
        let key = files::PAGE_SIDE;
        let unshown = matches!(
            self.thumbs.get(&(job.id.clone(), key)),
            Some(Thumbed::Unshown | Thumbed::Missing)
        );
        JobView {
            job,
            detail,
            ui,
            title: page::title_of(&self.surface, self.store.jobs(), job),
            file_there,
            result: self.thumb_of(job, key),
            unshown: unshown && self.shown_file(job).is_some(),
            confirming: page.is_some_and(|p| p.confirming),
            said: page
                .and_then(|p| p.said.as_ref())
                .map(|(w, t, l)| (w.as_str(), *t, *l)),
            folder,
            path,
        }
    }

    /// The file a job's picture is made from: a picture's own, a video's poster.
    fn shown_file<'a>(&self, job: &'a Job) -> Option<&'a str> {
        match job.kind {
            Kind::Picture => job.file.as_deref(),
            Kind::Video => job.poster.as_deref(),
        }
    }

    /// Job `id`'s page: its title and tree. A draft's is the form.
    pub fn job_tree(&self, id: &str) -> Option<(String, Value)> {
        if let Some(d) = self.drafts.get(id) {
            return Some((words::NEW.to_string(), draft::draft_tree(&self.world, d)));
        }
        let job = self.store.get(id)?;
        let detail = self.store.detail(id);
        let folder = files::shown_path(&self.outputs);
        let path = job
            .file
            .as_deref()
            .map(|f| files::shown_path(&self.outputs.join(f)))
            .unwrap_or_default();
        let ui = self.ui_of(job, &detail);
        let view = self.view_of(job, &detail, &path, &folder, ui);
        Some((view.title.clone(), page::job_page(&self.surface, &view)))
    }

    /// The hub opens job `id`'s page.
    pub fn open(&mut self, id: &str) -> Result<ChildOpened, RpcError> {
        // (G5b) A new picture or video that is being described.
        if self.drafts.contains_key(id) {
            let (title, tree) = self.job_tree(id).expect("the draft is there");
            return Ok(ChildOpened {
                child: None,
                title,
                tree,
            });
        }
        let Some(job) = self.store.get(id).cloned() else {
            return Err(RpcError::new(code::DENIED, "gone"));
        };
        let change = self.change_of(&job);
        self.pages.insert(
            id.to_string(),
            JobPage {
                visible: true,
                confirming: false,
                said: None,
                change,
                change_open: false,
            },
        );
        if job.state == State::Done && self.store.mark_opened(id) {
            if self.surface.records && self.store.writable() {
                if let Err(e) = self.store.save() {
                    log::warn!("workbench: couldn't save the jobs: {e}");
                }
            }
            self.push(Fx::List);
        }
        self.want_result(id);
        self.sync_assets();
        let (title, tree) = self.job_tree(id).expect("the job is in the store");
        Ok(ChildOpened {
            child: None,
            title,
            tree,
        })
    }

    /// A page's visibility: closed forgets what it held.
    pub fn job_visibility(&mut self, id: &str, state: &str) {
        // A draft that is closed is dropped: what was typed was never kept.
        if self.drafts.contains_key(id) {
            if state == "closed" {
                self.drafts.remove(id);
            }
            return;
        }
        match state {
            "closed" => {
                self.pages.remove(id);
                // The big picture goes with the page; the tile's stays.
                self.thumbs.remove(&(id.to_string(), files::PAGE_SIDE));
            }
            other => {
                if let Some(p) = self.pages.get_mut(id) {
                    p.visible = other == "visible";
                }
                if other == "visible" {
                    self.want_result(id);
                    self.sync_assets();
                    self.push(Fx::Set(id.to_string()));
                }
            }
        }
    }

    /// The Workbench page's visibility: only a page in sight is sent thumbnails.
    pub fn set_in_sight(&mut self, state: &str) {
        let now = state == "visible";
        let was = std::mem::replace(&mut self.in_sight, now);
        // A PC that shows nothing of this is sent nothing.
        if now && !was && self.shown() {
            self.want_tiles();
            self.sync_assets();
            self.push(Fx::Page);
        }
    }

    // ---- thumbnails ----

    fn want(&mut self, id: &str, side: u32) {
        let key = (id.to_string(), side);
        if !self.thumbs.contains_key(&key) {
            self.thumbs.insert(key.clone(), Thumbed::Pending);
            self.queue.push_back(key);
        }
    }

    /// Queues the thumbnails of the tiles in view, while the page is in sight.
    fn want_tiles(&mut self) {
        if !self.in_sight || self.setup_shown().is_none() {
            return;
        }
        let ids: Vec<String> = page::results(self.store.jobs(), self.show, self.order)
            .into_iter()
            .take(self.shown)
            .filter(|j| self.shown_file(j).is_some())
            .map(|j| j.id.clone())
            .collect();
        for id in ids {
            self.want(&id, files::TILE_SIDE);
        }
    }

    fn want_result(&mut self, id: &str) {
        let wanted = self
            .store
            .get(id)
            .is_some_and(|j| j.state == State::Done && self.shown_file(j).is_some());
        if wanted {
            self.want(id, files::PAGE_SIDE);
        }
    }

    /// Starts the next batch of thumbnails on the picture thread, when none runs.
    pub fn pump(&mut self) {
        if self.thumbing.is_some() || self.queue.is_empty() {
            return;
        }
        let Some(tx) = self.tx.clone() else {
            return;
        };
        let taken: Vec<(String, u32)> = (0..BATCH).filter_map(|_| self.queue.pop_front()).collect();
        let items: Vec<(String, u32, String)> = taken
            .into_iter()
            .filter_map(|(id, side)| {
                let file = self.store.get(&id).and_then(|j| self.shown_file(j))?;
                Some((id, side, file.to_string()))
            })
            .collect();
        if items.is_empty() {
            return;
        }
        self.batch += 1;
        let batch = self.batch;
        self.thumbing = Some(batch);
        let (root, thumbs, cache) = (
            self.outputs.clone(),
            self.store.thumbs_dir(),
            self.surface.thumb_cache,
        );
        let ids: Vec<(String, u32)> = items.iter().map(|(i, s, _)| (i.clone(), *s)).collect();
        let started = crate::live::background("workbench-generate", move || {
            // Thumbnails wait for everything else on the PC (the user may be gaming).
            crate::pictures::low_priority();
            let results = items
                .into_iter()
                .map(|(id, side, file)| {
                    let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        files::thumb(&root, &thumbs, &id, &file, side, cache)
                    }))
                    .unwrap_or(Got::NotShown);
                    (id, side, got)
                })
                .collect();
            let _ = tx.send(crate::live::Input::Generate(Made::Thumbs {
                batch,
                results,
            }));
        });
        if !started {
            self.thumbing = None;
            for key in ids {
                self.thumbs.insert(key, Thumbed::Unshown);
            }
        }
    }

    /// What the picture thread or a shell thread found.
    pub fn made(&mut self, made: Made) {
        match made {
            Made::Thumbs { batch, results } => {
                if self.thumbing != Some(batch) {
                    return;
                }
                self.thumbing = None;
                for (id, side, got) in results {
                    // A job deleted meanwhile has nothing to show.
                    if self.store.get(&id).is_none() {
                        continue;
                    }
                    self.thumbs.insert(
                        (id.clone(), side),
                        match got {
                            Got::Thumb(t) => Thumbed::Shown(t),
                            Got::NotShown | Got::Refused(Refused::Unreadable) => Thumbed::Unshown,
                            Got::Refused(_) => Thumbed::Missing,
                        },
                    );
                    if side == files::PAGE_SIDE {
                        self.push(Fx::Set(id));
                    } else {
                        self.push(Fx::Page);
                    }
                }
                self.sync_assets();
            }
            Made::Progress { id, progress } => self.progress(&id, progress),
            Made::Opened { what, job, outcome } => {
                self.opening = self.opening.saturating_sub(1);
                if outcome == Outcome::Opened {
                    // The answer to the last press is cleared by the next one that works.
                    self.clear_said(what, job.as_deref());
                    return;
                }
                let path = self.path_for(what, job.as_deref());
                let (words, button) = match what {
                    Open::Folder => (words::no_explorer_folder(&path), words::OPEN_FOLDER),
                    Open::ShowFile => (words::no_explorer_file(&path), words::SHOW_FILE),
                    Open::Play => (words::no_player(&path), words::PLAY),
                };
                match job {
                    None => {
                        self.said = Some((words, "attention"));
                        self.push(Fx::Page);
                    }
                    Some(id) => {
                        if let Some(p) = self.pages.get_mut(&id) {
                            p.said = Some((words, "attention", button));
                            self.push(Fx::Set(id));
                        }
                    }
                }
            }
        }
        // More thumbnails may wait for the thread.
        self.pump();
    }

    fn clear_said(&mut self, what: Open, job: Option<&str>) {
        match job {
            None if what == Open::Folder && self.said.take().is_some() => self.push(Fx::Page),
            Some(id) => {
                if let Some(p) = self.pages.get_mut(id) {
                    if p.said.take().is_some() {
                        self.push(Fx::Set(id.to_string()));
                    }
                }
            }
            None => {}
        }
    }

    fn path_for(&self, what: Open, job: Option<&str>) -> String {
        let root = &self.outputs;
        let path = match (what, job.and_then(|id| self.store.get(id))) {
            (Open::Folder, _) | (_, None) => root.clone(),
            (_, Some(j)) => j.file.as_deref().map_or(root.clone(), |f| root.join(f)),
        };
        files::shown_path(&path)
    }

    /// Puts on the hub the thumbnails the pages in sight name and it doesn't have. Never for a
    /// page out of sight: those wait until it is back.
    fn sync_assets(&mut self) {
        let mut want: Vec<Thumb> = Vec::new();
        if self.in_sight && self.setup_shown().is_some() {
            for job in page::results(self.store.jobs(), self.show, self.order)
                .into_iter()
                .take(self.shown)
            {
                if let Some(Thumbed::Shown(t)) =
                    self.thumbs.get(&(job.id.clone(), files::TILE_SIDE))
                {
                    want.push(t.clone());
                }
            }
        }
        for (id, p) in &self.pages {
            if p.visible {
                if let Some(Thumbed::Shown(t)) = self.thumbs.get(&(id.clone(), files::PAGE_SIDE)) {
                    want.push(t.clone());
                }
            }
        }
        for t in want {
            if to_send(&mut self.sent, &t.hash, t.data.len()) {
                use base64::Engine as _;
                self.assets.push(UiAssetPut {
                    hash: t.hash.clone(),
                    mime: t.mime.into(),
                    data: base64::engine::general_purpose::STANDARD.encode(&t.data),
                });
                // A tree that named it before is drawn again with it.
                self.push(Fx::Page);
                for (id, _) in self.pages.iter().filter(|(_, p)| p.visible) {
                    let id = id.clone();
                    if !self.fx.contains(&Fx::Set(id.clone())) {
                        self.fx.push(Fx::Set(id));
                    }
                }
            }
        }
    }

    // ---- presses ----

    /// A press or a pick on the Workbench page's section.
    pub fn event(&mut self, node: &str, kind: &str, value: &Value) -> Result<Value, RpcError> {
        let unsupported = || RpcError::new(code::UNSUPPORTED, "no such control");
        match (node, kind) {
            (page::FOLDER, "click") if self.surface.files && self.shown() => {
                self.said = None;
                self.spawn_open(Open::Folder, None);
                Ok(json!({}))
            }
            (page::SHOW, "change") => {
                // A pick the page doesn't offer now is a stale one: the page is drawn again.
                if let Some(show) = value.as_str().and_then(Show::of) {
                    self.show = show;
                    self.shown = page::TILES;
                }
                self.view_changed();
                Ok(json!({}))
            }
            (page::ORDER, "change") => {
                if let Some(order) = value.as_str().and_then(Order::of) {
                    self.order = order;
                    self.shown = page::TILES;
                }
                self.view_changed();
                Ok(json!({}))
            }
            (page::MORE, "click") => {
                self.shown += page::TILES;
                self.view_changed();
                Ok(json!({}))
            }
            _ => Err(unsupported()),
        }
    }

    fn view_changed(&mut self) {
        self.want_tiles();
        self.sync_assets();
        self.push(Fx::Page);
        self.pump();
    }

    /// A press or a pick on job `id`'s page (or on a new picture or video's). `value` is what a
    /// choice picked or a field sent.
    pub fn job_event(
        &mut self,
        id: &str,
        node: &str,
        kind: &str,
        value: &Value,
    ) -> Result<Value, RpcError> {
        let unsupported = || RpcError::new(code::UNSUPPORTED, "no such control");
        if self.drafts.contains_key(id) {
            return self.draft_event(id, node, kind, value);
        }
        if self.store.get(id).is_none() || !self.pages.contains_key(id) {
            return Err(unsupported());
        }
        // The form of "Change it and make another" (a pick or a submit).
        if node.starts_with("wb-gen-") {
            return self.change_event(id, node, kind, value);
        }
        if kind != "click" {
            return Err(unsupported());
        }
        match node {
            page::JOB_DELETE => {
                if let Some(p) = self.pages.get_mut(id) {
                    p.confirming = true;
                    p.said = None;
                }
            }
            page::JOB_KEEP => {
                if let Some(p) = self.pages.get_mut(id) {
                    p.confirming = false;
                }
            }
            page::JOB_YES => match self.delete_job(id) {
                Ok(()) => return Ok(json!({})),
                Err(Kept::InUse) => {
                    if let Some(p) = self.pages.get_mut(id) {
                        p.confirming = false;
                        p.said = Some((words::IN_USE_PAGE.into(), "attention", words::DELETE));
                    }
                }
                Err(Kept::Other) => {
                    if let Some(p) = self.pages.get_mut(id) {
                        p.confirming = false;
                        p.said = Some((words::DELETE_FAILED.into(), "attention", words::DELETE));
                    }
                }
            },
            page::JOB_SHOW if self.surface.files && self.finished(id) => {
                self.spawn_open(Open::ShowFile, Some(id));
                return Ok(json!({}));
            }
            page::JOB_PLAY if self.surface.files && self.finished(id) => {
                self.spawn_open(Open::Play, Some(id));
                return Ok(json!({}));
            }
            _ => return self.job_press(id, node),
        }
        self.push(Fx::Set(id.to_string()));
        Ok(json!({}))
    }

    /// Whether job `id` is a finished one with a file (the only kind Show file and Play act on).
    fn finished(&self, id: &str) -> bool {
        self.store
            .get(id)
            .is_some_and(|j| j.state == State::Done && j.file.is_some())
    }

    /// Asks the shell, off the app's thread, to open what a press named; the answer comes back
    /// as [`Made::Opened`].
    fn spawn_open(&mut self, what: Open, job: Option<&str>) {
        let file = job
            .and_then(|id| self.store.get(id))
            .and_then(|j| j.file.clone());
        let (opener, root, tx) = (self.opener.clone(), self.outputs.clone(), self.tx.clone());
        let job = job.map(str::to_string);
        let work = {
            let job = job.clone();
            move || {
                let outcome = files::open(opener.as_ref(), what, &root, file.as_deref());
                if let Some(tx) = tx {
                    let _ = tx.send(crate::live::Input::Generate(Made::Opened {
                        what,
                        job,
                        outcome,
                    }));
                }
            }
        };
        self.opening += 1;
        if !crate::live::background("workbench-open", work) {
            self.opening -= 1;
            self.made(Made::Opened {
                what,
                job,
                outcome: Outcome::Failed,
            });
        }
    }

    /// Delete forever of job `id`, from its page or its row: a job being made is stopped first;
    /// the result and its poster go, then the job leaves the index; the thumbnails and the record
    /// go last. Nothing is removed from the index while a file couldn't go.
    pub fn delete_job(&mut self, id: &str) -> Result<(), Kept> {
        let Some(job) = self.store.get(id).cloned() else {
            // Already gone: its tabs close all the same.
            self.forget(id);
            return Ok(());
        };
        if !self.store.writable() {
            return Err(Kept::Other);
        }
        if job.is_live() {
            if let Some(c) = self.client.as_mut() {
                c.stop(id);
            }
            self.leave_line(id);
        }
        let names: Vec<&str> = [job.file.as_deref(), job.poster.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        files::remove_results(&self.outputs, &names)?;
        if let Err(e) = self.store.remove(id) {
            log::warn!("workbench: couldn't delete {id} from the jobs: {e}");
            return Err(Kept::Other);
        }
        files::remove_extras(&self.store.thumbs_dir(), &self.store.record_path(id), id);
        self.forget(id);
        Ok(())
    }

    fn forget(&mut self, id: &str) {
        self.pages.remove(id);
        self.live.remove(id);
        self.texts.remove(id);
        self.thumbs.retain(|(j, _), _| j != id);
        self.queue.retain(|(j, _)| j != id);
        self.push(Fx::Gone(id.to_string()));
        self.push(Fx::List);
        self.push(Fx::Page);
    }

    /// A row's Delete, confirmed in the hub: `{}` when it is gone, else a refusal of at most
    /// 64 bytes that says what to do.
    pub fn delete_row(&mut self, id: &str) -> Result<Value, RpcError> {
        match self.delete_job(id) {
            Ok(()) => Ok(json!({})),
            Err(Kept::InUse) => Err(refused(words::IN_USE_ROW)),
            Err(Kept::Other) => Err(refused(words::DELETE_FAILED)),
        }
    }
}

pub use files::Kept;
use store::Detail;

fn refused(reason: &str) -> RpcError {
    RpcError::refused(code::DENIED, "refused", reason)
}

/// Asset `hash` (of `size` bytes) is to be on the hub: true when it must be sent, false when it
/// was sent lately. `sent` keeps [`SENT_BYTES`] at most, the oldest out.
fn to_send(sent: &mut VecDeque<(String, usize)>, hash: &str, size: usize) -> bool {
    if let Some(i) = sent.iter().position(|(h, _)| h == hash) {
        if let Some(e) = sent.remove(i) {
            sent.push_back(e);
        }
        return false;
    }
    sent.push_back((hash.to_string(), size));
    let mut total: usize = sent.iter().map(|(_, n)| n).sum();
    while total > SENT_BYTES {
        match sent.pop_front() {
            Some((_, n)) => total -= n,
            None => break,
        }
    }
    true
}
