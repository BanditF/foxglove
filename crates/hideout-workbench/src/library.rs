//! The Models section of the Workbench page (G5c, first part; plan `review\workbench\g5-ux-plan.md`
//! section 5 and `video-model-swap.md`): the video models the pin lists, what of each is on this
//! PC, the disk left, which one the videos use, Show files and Use for videos.
//!
//! What must hold:
//! - Every entry, size, licence line and file name comes from the pin's data
//!   ([`crate::route_comfy::pin`]); nothing here names a model. A size the pin doesn't have reads
//!   "size not known", never 0 and never "fits".
//! - "On this PC" is the file's own size on disk against the pin's: a plain file (no link, no
//!   junction) of exactly the pinned bytes, at `<models folder>\<folder>\<file>`, the place the
//!   pin names and nowhere else. The names come from the pin, never from a press.
//! - The free space is the models drive's; when Windows can't say, the line says so and nothing
//!   reads as enough.
//! - Use for videos stores one id in `workbench.toml` `[generate] video_model`, through
//!   [`crate::settings::save`] (the one atomic write the other Workbench choices use). A press
//!   names an entry of the pin or it is refused as stale; a stored id the pin doesn't list is as
//!   if nothing were stored.
//! - Show files asks the shell for the models folder only after the same checks the outputs
//!   folder has; it runs off the app's thread and its answer comes back as one input.
//! - The chat models come first: every `chat` entry of the local route's model data, in role
//!   order then data order, with its size and whether it is loaded from the last list the route
//!   already read. Drawing asks the server nothing. Before any list it says "Not checked yet", a
//!   size the list lacks is "size not known", and there are no buttons and no line saying where.
//! - A model the job store is making a video with, or has a video waiting for, says so; a file
//!   on this PC that another model also lists says which.
//! - Nothing here deletes anything: [`plan`] only works out, from what was already read, what a
//!   delete would remove. Delete itself is the next part (it needs its own review).
//! - No poll and no timer: the disk is read when the section is first drawn and when the page
//!   comes into sight again.

use std::collections::HashMap;
use std::path::{Component, Path, Prefix};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::download::disk::{is_reparse, Disk, RealDisk};
use crate::download::request::Request;
use crate::download::words::bytes_words;
use crate::generate::files::{self, Opener, Outcome};
use crate::generate::store::Busy;
use crate::page::{heading, node, toned, with_children};
use crate::route_comfy::pin::{Download, Pin, VideoModel};
use crate::route_local::{glob, ModelSpec, Roles, Seen};

/// The section's node id.
pub const SECTION: &str = "wb-models";
pub const TITLE: &str = "wb-models-title";
pub const DISK: &str = "wb-models-disk";
/// A model's own column is `wb-model-<id>`; its parts follow it.
pub const PREFIX: &str = "wb-model";
/// A chat model's column is `wb-chat-<n>`, `n` its place in the data: nothing on it is pressed.
pub const CHAT_PREFIX: &str = "wb-chat";
/// The settings table and key that hold the pick (the same store as the other last picks).
pub const TABLE: &str = "generate";
pub const KEY: &str = "video_model";

/// The words, in one place.
pub mod words {
    use super::bytes_words;

    pub const HEADING: &str = "Models";
    pub const DISK_LABEL: &str = "Disk";
    pub const FILES: &str = "Files";
    pub const SHOW_FILES: &str = "Show files";
    pub const USE_FOR_VIDEOS: &str = "Use for videos";
    pub const USED_TAG: &str = " · Used for videos";
    pub const MAKING_TAG: &str = " · Making a video now";
    pub const WAITING_TAG: &str = " · A video is waiting for it";
    pub const LOADED_TAG: &str = " · Loaded now";
    pub const HERE_NO_SIZE: &str = "On this PC · size not known";
    pub const NOT_ON_PC: &str = "Not on this PC";
    pub const NOT_CHECKED: &str = "Not checked yet";
    pub const STALE: &str = "The list of models changed, so nothing was picked. Pick again.";

    /// "Models use {a}. {f} free on drive {letter}." and its other readings; `drive` is `C:`.
    pub fn disk(models: u64, free: Option<u64>, drive: &str) -> String {
        let letter = drive.trim_end_matches(':');
        let free = match free {
            Some(f) => format!("{} free on drive {letter}.", bytes_words(f, false)),
            None => format!("Free space on drive {letter} not known."),
        };
        if models == 0 {
            format!("No models on this PC yet. {free}")
        } else {
            format!("Models use {}. {free}", bytes_words(models, false))
        }
    }

    /// "Used for: Claude on this PC, the deep thinker"; `roles` are the data's role words.
    pub fn chat_uses(roles: &[&str]) -> String {
        let mut out = "Used for: Claude on this PC".to_string();
        if !roles.is_empty() {
            let named: Vec<String> = roles.iter().map(|r| format!("the {r}")).collect();
            out.push_str(", ");
            out.push_str(&named.join(" and "));
        }
        out
    }

    /// The disk line where chat models are on this PC too: the sum is of the video files only,
    /// so it says so, and with none it says the free space alone.
    pub fn disk_beside_chat(video: u64, free: Option<u64>, drive: &str) -> String {
        let all = disk(video, free, drive);
        if video == 0 {
            all.replace("No models on this PC yet. ", "")
        } else {
            all.replacen("Models use", "Video models use", 1)
        }
    }

    /// "On this PC · {s}".
    pub fn here(bytes: u64) -> String {
        format!("On this PC · {}", bytes_words(bytes, false))
    }

    /// "Not on this PC · {s} to download", or "Not on this PC · size not known"; "Not all on
    /// this PC" when some of the files are here.
    pub fn not_here(to_get: Option<u64>, some_here: bool) -> String {
        let head = if some_here {
            "Not all on this PC"
        } else {
            "Not on this PC"
        };
        match to_get {
            Some(b) => format!("{head} · {} to download", bytes_words(b, true)),
            None => format!("{head} · size not known"),
        }
    }

    pub fn uses(sound: bool) -> String {
        format!(
            "Used for: videos {} sound",
            if sound { "with" } else { "without" }
        )
    }

    pub fn kept_in(folder: &str) -> String {
        format!("Kept in {folder}.")
    }

    /// "{file} · {size} · on this PC", or "… · goes in {folder}" (the size as the pin has it).
    /// The names are the literal ones the user must match in File Explorer.
    pub fn file(file: &str, bytes: u64, here: bool, goes_in: &str) -> String {
        let size = if bytes == 0 {
            "size not known".to_string()
        } else {
            bytes_words(bytes, false)
        };
        if here {
            format!("{file} · {size} · on this PC")
        } else {
            format!("{file} · {size} · goes in {goes_in}")
        }
    }

    /// " · also used by {other}", after the line of a file on this PC that other models list.
    pub fn also_used_by(others: &[&str]) -> String {
        let names = match others {
            [] => return String::new(),
            [one] => one.to_string(),
            [first @ .., last] => format!("{} and {last}", first.join(", ")),
        };
        format!(" · also used by {names}")
    }

    /// S80, the model is on this PC.
    pub fn now_used(model: &str) -> String {
        format!("{model} is now used for videos.")
    }

    /// S80, not on this PC (nothing here downloads it yet).
    pub fn picked_put(model: &str) -> String {
        format!(
            "{model} is picked for videos, but it can't be downloaded from here. Put each file where its line under Files says, then come back."
        )
    }

    /// S58.
    pub fn no_explorer(path: &str) -> String {
        format!("Couldn't open File Explorer. The files are in {path}.")
    }
}

/// What is on the disk, as a seam: tests give sizes of files too big to write.
pub trait Sizes: Send + Sync {
    /// The size of the plain file at `path`: not a link, not a junction, not a folder.
    fn plain_size(&self, path: &Path) -> Option<u64>;
}

/// The disk of this PC.
pub struct RealSizes;

impl Sizes for RealSizes {
    fn plain_size(&self, path: &Path) -> Option<u64> {
        let m = std::fs::symlink_metadata(path).ok()?;
        (m.is_file() && !is_reparse(&m)).then_some(m.len())
    }
}

/// What a delete of one model would remove and keep. Worked out from sizes already read: no
/// file is looked at, let alone touched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletePlan {
    /// The model's files on this PC that no other model on this PC needs, in the data's order.
    /// None: there is nothing to offer a delete for.
    pub goes: Vec<Going>,
    /// The model's files on this PC that another model on this PC needs.
    pub stays: Vec<Kept>,
    /// The sizes of `goes`, added up.
    pub frees: u64,
    /// Why the delete would not run now; never set when nothing would go.
    pub refusal: Option<Busy>,
    /// The model is the one the videos use.
    pub used: bool,
}

/// A file that would go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Going {
    /// The `[[download]]` id.
    pub file: String,
    /// Its size on disk.
    pub bytes: u64,
}

/// A file that would stay, and the title of the model (the first by rank) it stays for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub file: String,
    pub other: String,
}

/// What deleting model `id` would come to. `sizes` is the size on disk per file id (only of
/// plain files at their places), `stored` the stored pick and `busy` what the job store says
/// ([`crate::generate::store::Store::busy_models`]). None: the data lists no such model.
///
/// Another model needs a file when it lists it too and has at least one of its other files here,
/// or has all of its files here (so a model of that one file keeps it).
pub fn plan(
    pin: &Pin,
    sizes: &HashMap<String, u64>,
    stored: Option<&str>,
    busy: &HashMap<String, Busy>,
    id: &str,
) -> Option<DeletePlan> {
    let model = pin.video_model(id)?;
    let ordered = Library::ordered(pin);
    let (mut goes, mut stays) = (Vec::new(), Vec::new());
    for d in model.download_files(pin) {
        let Some(&bytes) = sizes.get(&d.id).filter(|_| Library::here(sizes, d)) else {
            continue;
        };
        let holder = ordered.iter().find(|other| {
            if other.id == model.id || !other.files.contains(&d.id) {
                return false;
            }
            let theirs = other.download_files(pin);
            theirs
                .iter()
                .any(|f| f.id != d.id && Library::here(sizes, f))
                || theirs.iter().all(|f| Library::here(sizes, f))
        });
        match holder {
            Some(other) => stays.push(Kept {
                file: d.id.clone(),
                other: other.title.clone(),
            }),
            None => goes.push(Going {
                file: d.id.clone(),
                bytes,
            }),
        }
    }
    Some(DeletePlan {
        frees: goes.iter().map(|g| g.bytes).sum(),
        refusal: busy.get(id).copied().filter(|_| !goes.is_empty()),
        used: Library::used(pin, sizes, stored).is_some_and(|m| m.id == model.id),
        goes,
        stays,
    })
}

/// What the disk held when the page was last in sight.
#[derive(Clone, Default)]
struct Snapshot {
    /// Per file id: the size of the plain file at its place, when there is one.
    sizes: HashMap<String, u64>,
    free: Option<u64>,
    /// The models folder is there (Show files has something to open).
    folder: bool,
}

/// The shell's answer to a Show files press.
#[derive(Debug)]
pub struct Made {
    pub model: String,
    pub outcome: Outcome,
}

/// What a press on the section comes to; the service acts on it.
#[derive(Debug, PartialEq, Eq)]
pub enum Press {
    /// Nothing the section owns, or nothing to do.
    None,
    /// The page shows something the data no longer has: draw it again and say so.
    Stale,
    /// Store `id` as the videos' model.
    Use(String),
}

/// The Models section.
pub struct Library {
    pin: Option<Pin>,
    disk: Arc<dyn Disk>,
    sizes: Arc<dyn Sizes>,
    opener: Arc<dyn Opener>,
    tx: Option<std::sync::mpsc::Sender<crate::live::Input>>,
    snap: Mutex<Option<Snapshot>>,
    /// The last answer: the model's id, words, tone.
    said: Option<(String, String, &'static str)>,
    opening: usize,
}

impl Library {
    /// The shipped pin, the real disk and the real shell.
    pub fn shipped() -> Library {
        Library::new(Pin::shipped().ok())
    }

    pub fn new(pin: Option<Pin>) -> Library {
        Library {
            pin,
            disk: Arc::new(RealDisk),
            sizes: Arc::new(RealSizes),
            opener: Arc::new(files::Shell),
            tx: None,
            snap: Mutex::new(None),
            said: None,
            opening: 0,
        }
    }

    pub fn with_disk(mut self, disk: Arc<dyn Disk>) -> Library {
        self.disk = disk;
        self
    }

    pub fn with_sizes(mut self, sizes: Arc<dyn Sizes>) -> Library {
        self.sizes = sizes;
        self
    }

    pub fn with_opener(mut self, opener: Arc<dyn Opener>) -> Library {
        self.opener = opener;
        self
    }

    pub fn attach(&mut self, tx: std::sync::mpsc::Sender<crate::live::Input>) {
        self.tx = Some(tx);
    }

    pub fn pin(&self) -> Option<&Pin> {
        self.pin.as_ref()
    }

    /// Whether a Show files press is still being answered (tests wait for none).
    pub fn pending(&self) -> bool {
        self.opening > 0
    }

    /// The page came into sight: the disk is read again at the next draw. Returns whether the
    /// page must be drawn again (when `shown`).
    pub fn set_in_sight(&mut self, state: &str, shown: bool) -> bool {
        if state != "visible" || !shown || self.pin.is_none() {
            return false;
        }
        *self.snap.lock().unwrap_or_else(|e| e.into_inner()) = Some(self.read());
        true
    }

    fn read(&self) -> Snapshot {
        let Some(pin) = &self.pin else {
            return Snapshot::default();
        };
        let mut sizes = HashMap::new();
        for d in &pin.downloads {
            if let Some(len) = file_size(self.sizes.as_ref(), pin, d) {
                sizes.insert(d.id.clone(), len);
            }
        }
        Snapshot {
            sizes,
            free: self.disk.free(&pin.image_models),
            folder: std::fs::symlink_metadata(&pin.image_models)
                .is_ok_and(|m| m.is_dir() && !is_reparse(&m)),
        }
    }

    /// The disk is read again now (a submit or a retry looks at the files as they are).
    pub fn refresh(&mut self) {
        if self.pin.is_some() {
            *self.snap.lock().unwrap_or_else(|e| e.into_inner()) = Some(self.read());
        }
    }

    /// The video models in rank order as the Generate page sees them: how many files each has,
    /// how many are on this PC (as the last read left it) and the names of those that are not.
    /// The option data is the page's own.
    pub fn views(&self) -> Vec<crate::generate::draft::ModelView> {
        let Some(pin) = &self.pin else {
            return Vec::new();
        };
        let snap = self.snapshot();
        Library::ordered(pin)
            .into_iter()
            .map(|m| {
                let files = m.download_files(pin);
                let here: Vec<bool> = files
                    .iter()
                    .map(|d| Library::here(&snap.sizes, d))
                    .collect();
                crate::generate::draft::ModelView {
                    entry: m.clone(),
                    files: files.len(),
                    here: here.iter().filter(|h| **h).count(),
                    missing: files
                        .iter()
                        .zip(&here)
                        .filter(|(_, h)| !**h)
                        .map(|(d, _)| d.file.clone())
                        .collect(),
                    options: None,
                }
            })
            .collect()
    }

    fn snapshot(&self) -> Snapshot {
        let mut guard = self.snap.lock().unwrap_or_else(|e| e.into_inner());
        guard.get_or_insert_with(|| self.read()).clone()
    }

    /// Whether the file is on this PC: right size, plain file, the pin's place.
    fn here(sizes: &HashMap<String, u64>, d: &Download) -> bool {
        sizes
            .get(&d.id)
            .is_some_and(|len| *len > 0 && (d.bytes == 0 || *len == d.bytes))
    }

    /// The model the videos use: the stored pick when the data still lists it, else the lowest
    /// rank among those all here, else the lowest rank.
    fn used<'a>(
        pin: &'a Pin,
        sizes: &HashMap<String, u64>,
        stored: Option<&str>,
    ) -> Option<&'a VideoModel> {
        stored
            .and_then(|id| pin.video_model(id))
            .or_else(|| pin.default_video_model(&|d| Library::here(sizes, d)))
    }

    /// The models in rank order.
    fn ordered(pin: &Pin) -> Vec<&VideoModel> {
        let mut v: Vec<&VideoModel> = pin.video_models.iter().collect();
        v.sort_by_key(|m| m.rank);
        v
    }

    /// The section, with the pick read from `data` (`workbench.toml`) now and `busy` as the job
    /// store has it. None: the data lists no model.
    pub fn section(
        &self,
        data: &Path,
        busy: &HashMap<String, Busy>,
        chat: Option<&Roles>,
    ) -> Option<Value> {
        let pin = self.pin.as_ref().filter(|p| !p.video_models.is_empty())?;
        let snap = self.snapshot();
        let stored = read_pick(data);
        let used = Library::used(pin, &snap.sizes, stored.as_deref()).map(|m| m.id.clone());
        let folder = files::shown_path(&pin.image_models);
        let mut kids = vec![heading(TITLE, 2, words::HEADING)];
        let on_disk: u64 = pin
            .downloads
            .iter()
            .filter(|d| Library::here(&snap.sizes, d))
            .map(|d| snap.sizes.get(&d.id).copied().unwrap_or(0))
            .sum();
        let drive = drive_of(&pin.image_models).unwrap_or_else(|| "this drive".to_string());
        let (chat, chat_here) = chat.map(chat_entries).unwrap_or_default();
        let disk = if chat_here {
            words::disk_beside_chat(on_disk, snap.free, &drive)
        } else {
            words::disk(on_disk, snap.free, &drive)
        };
        kids.push(node(
            "value",
            DISK,
            json!({"label": words::DISK_LABEL, "value": disk}),
        ));
        kids.extend(chat);
        for m in Library::ordered(pin) {
            let used = used.as_deref() == Some(m.id.as_str());
            let busy = busy.get(&m.id).copied();
            kids.push(self.entry(pin, &snap, m, used, busy, &folder));
        }
        Some(with_children(node("column", SECTION, json!({})), kids))
    }

    fn entry(
        &self,
        pin: &Pin,
        snap: &Snapshot,
        m: &VideoModel,
        used: bool,
        busy: Option<Busy>,
        folder: &str,
    ) -> Value {
        let id = format!("{PREFIX}-{}", m.id);
        let files = m.download_files(pin);
        let here: Vec<bool> = files
            .iter()
            .map(|d| Library::here(&snap.sizes, d))
            .collect();
        let all_here = !files.is_empty() && here.iter().all(|h| *h);
        let any_here = here.iter().any(|h| *h);
        let mut state = if all_here {
            words::here(
                files
                    .iter()
                    .map(|d| snap.sizes.get(&d.id).copied().unwrap_or(0))
                    .sum(),
            )
        } else {
            // What is still to get: the files not here; one with no size makes it unknown.
            let missing: Vec<&&Download> = files
                .iter()
                .zip(&here)
                .filter(|(_, h)| !**h)
                .map(|(d, _)| d)
                .collect();
            let to_get = (!missing.is_empty() && missing.iter().all(|d| d.bytes > 0))
                .then(|| missing.iter().map(|d| d.bytes).sum());
            words::not_here(to_get, any_here)
        };
        if used {
            state.push_str(words::USED_TAG);
        }
        let mut tone = if all_here { "ok" } else { "off" };
        match busy {
            Some(Busy::Making) => {
                state.push_str(words::MAKING_TAG);
                tone = "active";
            }
            Some(Busy::Waiting) => state.push_str(words::WAITING_TAG),
            None => {}
        }
        let mut kids = vec![
            node(
                "value",
                format!("{id}-state"),
                json!({"label": m.title, "value": state, "tone": tone}),
            ),
            toned(format!("{id}-use"), words::uses(m.sound), "off"),
            toned(format!("{id}-licence"), m.licence.clone(), "off"),
            toned(format!("{id}-where"), words::kept_in(folder), "off"),
        ];
        let said_id = format!("{id}-said");
        let mut buttons = Vec::new();
        // Explorer takes the focus when it opens, so no line is named to take it.
        if any_here || snap.folder {
            buttons.push(node(
                "button",
                format!("{id}-show"),
                json!({"label": words::SHOW_FILES}),
            ));
        }
        if !used {
            buttons.push(node(
                "button",
                format!("{id}-use-for-videos"),
                json!({"label": words::USE_FOR_VIDEOS, "focus_after": said_id}),
            ));
        }
        if !buttons.is_empty() {
            kids.push(with_children(
                node("row", format!("{id}-buttons"), json!({})),
                buttons,
            ));
        }
        let lines: Vec<Value> = files
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let mut line = words::file(&d.file, d.bytes, here[i], &goes_in(pin, d));
                if here[i] {
                    let others: Vec<&str> = Library::ordered(pin)
                        .into_iter()
                        .filter(|o| o.id != m.id && o.files.contains(&d.id))
                        .map(|o| o.title.as_str())
                        .collect();
                    line.push_str(&words::also_used_by(&others));
                }
                toned(format!("{id}-file-{i}"), line, "off")
            })
            .collect();
        kids.push(with_children(
            node(
                "section",
                format!("{id}-files"),
                json!({"title": words::FILES, "open": false}),
            ),
            lines,
        ));
        if let Some((_, text, tone)) = self.said.as_ref().filter(|(who, _, _)| *who == m.id) {
            kids.push(node(
                "value",
                said_id,
                json!({"label": m.title, "value": text, "tone": tone, "live": true}),
            ));
        }
        with_children(node("column", id, json!({})), kids)
    }

    /// A press or change on `node` (`kind` is the event's). Show files is started here and
    /// answers later ([`Library::made`]); a pick is returned for the service to store.
    pub fn press(&mut self, node: &str, kind: &str) -> Press {
        if kind != "click" {
            return Press::None;
        }
        let Some(rest) = node.strip_prefix(&format!("{PREFIX}-")) else {
            return Press::None;
        };
        let Some(pin) = &self.pin else {
            return Press::None;
        };
        // The model is named by the page's own ids, and only an entry of the data counts.
        let found = pin.video_models.iter().find_map(|m| {
            let tail = rest.strip_prefix(m.id.as_str())?.strip_prefix('-')?;
            matches!(tail, "use-for-videos" | "show").then(|| (m.id.clone(), tail.to_string()))
        });
        let Some((id, action)) = found else {
            return Press::Stale;
        };
        match action.as_str() {
            "use-for-videos" => Press::Use(id),
            "show" => {
                self.said = None;
                self.spawn_show(&id);
                Press::None
            }
            _ => Press::None,
        }
    }

    /// The words and tone for model `id` just picked, kept as the section's answer.
    pub fn picked(&mut self, id: &str) {
        let Some(pin) = &self.pin else { return };
        let Some(m) = pin.video_model(id) else { return };
        let snap = self.snapshot();
        let all_here = {
            let files = m.download_files(pin);
            !files.is_empty() && files.iter().all(|d| Library::here(&snap.sizes, d))
        };
        let (text, tone) = if all_here {
            (words::now_used(&m.title), "ok")
        } else {
            (words::picked_put(&m.title), "attention")
        };
        self.said = Some((id.to_string(), text, tone));
    }

    /// Forgets the last answer (a pick that couldn't be stored).
    pub fn clear_said(&mut self) {
        self.said = None;
    }

    fn spawn_show(&mut self, id: &str) {
        let Some(root) = self.pin.as_ref().map(|p| p.image_models.clone()) else {
            return;
        };
        let (opener, tx, model) = (self.opener.clone(), self.tx.clone(), id.to_string());
        let work = {
            let model = model.clone();
            move || {
                // The same checks as the outputs folder has, but nothing is made when it is
                // missing: the models folder is the user's.
                let outcome = if crate::pictures::check_folder(&root, false).is_err() {
                    Outcome::Refused
                } else {
                    match opener.open_folder(&root) {
                        Ok(()) => Outcome::Opened,
                        Err(e) => {
                            log::warn!("workbench: couldn't open the models folder: {e}");
                            Outcome::Failed
                        }
                    }
                };
                if let Some(tx) = tx {
                    let _ = tx.send(crate::live::Input::Library(Made { model, outcome }));
                }
            }
        };
        self.opening += 1;
        if !crate::live::background("workbench-show-models", work) {
            self.opening -= 1;
            self.made(Made {
                model,
                outcome: Outcome::Failed,
            });
        }
    }

    /// Show files ended. Returns whether the page changed.
    pub fn made(&mut self, made: Made) -> bool {
        self.opening = self.opening.saturating_sub(1);
        if made.outcome == Outcome::Opened {
            return self.said.take().is_some();
        }
        let Some(pin) = &self.pin else { return false };
        let path = files::shown_path(&pin.image_models);
        self.said = Some((made.model, words::no_explorer(&path), "attention"));
        true
    }
}

/// The chat models' entries, and whether any of them is on this PC.
fn chat_entries(roles: &Roles) -> (Vec<Value>, bool) {
    let spec = roles.spec();
    let list = roles.last_list();
    let mut models: Vec<(usize, &ModelSpec)> = spec
        .model
        .iter()
        .enumerate()
        .filter(|(_, m)| m.kind == "chat")
        .collect();
    // Role order, then data order; a model of no listed role comes last.
    models.sort_by_key(|(_, m)| {
        spec.role
            .iter()
            .position(|r| m.roles.contains(&r.id))
            .unwrap_or(spec.role.len())
    });
    let mut any_here = false;
    let kids = models
        .into_iter()
        .map(|(n, m)| {
            let id = format!("{CHAT_PREFIX}-{n}");
            // Of several the list shows for one entry, a loaded one is the one to say.
            let found: Option<Option<&Seen>> = list.as_ref().map(|l| {
                let mine = || l.iter().filter(|s| glob(&m.pattern, &s.id));
                mine().find(|s| s.loaded).or_else(|| mine().next())
            });
            let (state, tone) = match found {
                None => (words::NOT_CHECKED.to_string(), "off"),
                Some(None) => (words::NOT_ON_PC.to_string(), "off"),
                Some(Some(s)) => {
                    any_here = true;
                    let mut state = s
                        .size_bytes
                        .filter(|b| *b > 0)
                        .map_or_else(|| words::HERE_NO_SIZE.to_string(), words::here);
                    if s.loaded {
                        state.push_str(words::LOADED_TAG);
                    }
                    (state, "ok")
                }
            };
            let uses: Vec<&str> = spec
                .role
                .iter()
                .filter(|r| m.roles.contains(&r.id))
                .filter_map(|r| r.words.as_deref())
                .collect();
            with_children(
                node("column", id.clone(), json!({})),
                vec![
                    node(
                        "value",
                        format!("{id}-state"),
                        json!({"label": m.name, "value": state, "tone": tone}),
                    ),
                    toned(format!("{id}-use"), words::chat_uses(&uses), "off"),
                ],
            )
        })
        .collect();
    (kids, any_here)
}

/// The size of the plain file at the pin's place for `d`, when there is one.
pub(crate) fn file_size(sizes: &dyn Sizes, pin: &Pin, d: &Download) -> Option<u64> {
    // The names are the pin's own, and are checked as a download's are before they are joined.
    let req = Request::from_pin(pin, d);
    req.validate().ok()?;
    let mut p = pin.image_models.clone();
    for part in req.folder.split('/') {
        p.push(part);
    }
    p.push(&req.file);
    sizes.plain_size(&p)
}

/// Where file `d` goes, as the user reads it: the models folder and the file's folder under it.
fn goes_in(pin: &Pin, d: &Download) -> String {
    let mut p = pin.image_models.clone();
    for part in d.folder.split('/') {
        p.push(part);
    }
    files::shown_path(&p)
}

/// The drive of `p` as `C:`.
pub(crate) fn drive_of(p: &Path) -> Option<String> {
    p.components().find_map(|c| match c {
        Component::Prefix(x) => match x.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                Some(format!("{}:", char::from(d).to_ascii_uppercase()))
            }
            _ => None,
        },
        _ => None,
    })
}

/// The stored pick in `<data>\workbench.toml` `[generate] video_model`: a plain id or nothing.
pub fn read_pick(data: &Path) -> Option<String> {
    let bytes = crate::context::read_capped(&data.join(crate::settings::FILE))
        .ok()
        .flatten()?;
    let table: toml::Table = toml::from_str(std::str::from_utf8(&bytes).ok()?).ok()?;
    let id = table.get(TABLE)?.as_table()?.get(KEY)?.as_str()?;
    plain_id(id).then(|| id.to_string())
}

fn plain_id(s: &str) -> bool {
    (1..=40).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Writes the pick into the settings table (its own key, and the title beside it so that a model
/// the app no longer lists can still be named).
pub fn edit(id: &str, title: Option<&str>, table: &mut toml::Table) {
    let entry = table
        .entry(TABLE)
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    if !entry.is_table() {
        *entry = toml::Value::Table(toml::Table::new());
    }
    if let Some(t) = entry.as_table_mut() {
        t.insert(KEY.into(), toml::Value::String(id.to_string()));
        match title {
            Some(w) => {
                t.insert(
                    "video_model_title".into(),
                    toml::Value::String(w.to_string()),
                );
            }
            None => {
                t.remove("video_model_title");
            }
        }
    }
}
