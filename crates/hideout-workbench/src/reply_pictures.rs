//! Pictures in a conversation's page (#1848 row 3): an inline picture Claude sent in a reply or
//! in a step's result, drawn in place with one caption, or one line that says why it is not and
//! what to do. The plan is `review/workbench/ux-plan-reply-pictures.md` (PR 1: inline pictures).
//!
//! The path of a picture:
//!
//! 1. [`hideout_acp::model`] reads the block (kind, size, bytes kept only for a shown kind
//!    within [`MAX_PICTURE_CHARS`]); the thread keeps sizes only.
//! 2. [`crate::conversation::Conversation`] takes the bytes out of the thread as the update
//!    comes in and files a [`Job`] (or the refusal line at once): at most [`PER_TURN`] pictures a
//!    turn, [`PENDING_CHARS`] of text waiting.
//! 3. [`Queue`] makes them on one background thread at a time, at low priority: base64 decoded
//!    only after its length is checked, the picture sniffed (PNG, JPEG, GIF, WebP only) and its
//!    size read from the header before any pixel is allocated, then
//!    [`pictures::thumbnail`] (its decode limits). The bytes are dropped; a thumbnail of at most
//!    [`pictures::ASSET_BYTES`] stays in a cache of [`CACHE_BYTES`].
//! 4. The service puts a thumbnail to the hub (`ui.asset.put`) only while the conversation's
//!    page is in sight, before the tree that names it. Nothing polls: the queue, the thread's
//!    answer and the page's visibility drive everything.
//!
//! A linked picture file (PR 2) takes the same path with [`crate::linked`] in place of the
//! base64: its path is checked and it is read on the picture thread.
//!
//! Logs: kind and size of a picture left out, never its bytes, caption or a path.
//!
//! Every user string is here ([`words`]): plain words, never module, plugin, hash, provider,
//! runner, vendor, token, SDK, hub, base64, decode, thumbnail, block or bytes.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use base64::Engine as _;
use hideout_acp::model::{Item, PictureKey, PictureKind};
use hideout_contract::messages::UiAssetPut;
use serde_json::{json, Value};

use crate::conversation::Conversation;
use crate::earlier::{PICTURES_SHOWN, THUMBS, THUMB_WITHIN};
use crate::page::{node, toned, with_children};
use crate::pictures::{self, Thumb};
use crate::sent::Sent;

pub use hideout_acp::model::{MAX_PICTURE_BYTES, MAX_PICTURE_CHARS};

/// Pictures made for one turn at most (reply and steps together); the rest are counted.
pub const PER_TURN: usize = PICTURES_SHOWN;
/// Pictures a page draws at most; the oldest past it say so.
pub const PER_PAGE: usize = THUMBS;
/// Base64 text waiting to be made, across all conversations.
pub const PENDING_CHARS: usize = 64 * 1024 * 1024;
/// Thumbnails kept, in all; the oldest go first and are made again when a page needs them.
pub const CACHE_BYTES: usize = 32 * 1024 * 1024;
/// A picture not made in this long is let go.
pub const WITHIN: std::time::Duration = THUMB_WITHIN;
/// Pictures one run of the picture thread makes.
const BATCH: usize = 4;
/// Picture threads alive at once (one that is stuck is not joined by a second and third).
const THREADS: usize = 2;
/// The widest a picture is drawn in the page (logical pixels; sharp at 150%).
pub const WIDTH: u32 = 360;

/// Every user string of a picture in a page.
pub mod words {
    /// A linked picture's caption: its file's name and how big.
    pub fn caption_file(name: &str, size: Option<(u32, u32)>) -> String {
        match size {
            Some((w, h)) => format!("{name}, {w} by {h}"),
            None => name.to_string(),
        }
    }
    /// A linked file the checks refuse.
    pub fn outside(name: &str) -> String {
        format!(
            "This picture can't be shown here, because its file isn't a plain file in this \
             conversation's folder, or is too many folders down. Look for {name} in File \
             Explorer."
        )
    }
    /// A conversation whose folder is too broad to read a linked file from.
    pub fn broad(name: &str) -> String {
        format!(
            "This picture can't be shown here, because this conversation works in a whole drive \
             or your user folder. Look for {name} in File Explorer, or start a new conversation \
             in a project folder."
        )
    }
    pub const SHOW_FILE: &str = crate::earlier::words::SHOW_FILE;
    pub const SAVE: &str = "Save a copy";
    /// A copy was written.
    pub fn saved(name: &str) -> String {
        format!("Saved as {name} in {}.", crate::saved::FOLDER_WORDS)
    }
    /// No copy was written, with what to do.
    pub fn not_saved(why: crate::saved::Failed, engine: &str) -> String {
        use crate::saved::{Failed, FOLDER_WORDS};
        match why {
            Failed::Picture => format!(
                "Couldn't save this picture, because Hideout can't read it from this \
                 conversation any more. Ask {engine} to show it again."
            ),
            Failed::Folder => format!(
                "Couldn't save this picture, because Hideout can't use the folder \
                 {FOLDER_WORDS}. Check that your Pictures folder is on this PC and that neither \
                 it nor Hideout in it is a link to another place, then press {SAVE} again."
            ),
            Failed::Write => format!(
                "Couldn't save this picture. Check that this PC has free space and that you \
                 may add files to {FOLDER_WORDS}, then press {SAVE} again."
            ),
        }
    }
    /// Show file under a shown picture whose file no longer passes the checks.
    pub fn not_selected(name: &str) -> String {
        format!(
            "Couldn't show this file, because it is no longer a plain file where it was. Look \
             for {name} in File Explorer."
        )
    }
    /// A picture waiting to be made.
    pub const GETTING: &str = crate::earlier::words::GETTING;
    /// Over the limit in bytes.
    pub fn too_large(size: &str, limit: &str, engine: &str) -> String {
        format!(
            "A picture was left out: it is {size}, and Hideout shows pictures of up to {limit} \
             here. Ask {engine} for a smaller picture, or for it as a JPEG."
        )
    }
    /// Over the limit in pixels.
    pub fn too_big(w: u32, h: u32, engine: &str) -> String {
        format!(
            "A picture was left out: it is {w} by {h} pixels, more than Hideout shows here. Ask \
             {engine} for a smaller picture."
        )
    }
    pub fn svg(engine: &str) -> String {
        format!(
            "A picture was left out: Hideout doesn't show SVG drawings. Ask {engine} for it as a \
             PNG or JPEG."
        )
    }
    pub fn kind(engine: &str) -> String {
        format!(
            "A picture was left out: Hideout can't show this kind of picture. Ask {engine} for \
             it as a PNG or JPEG."
        )
    }
    pub fn unreadable(engine: &str) -> String {
        format!(
            "A picture was left out: Hideout couldn't read it. Ask {engine} to send it again as \
             a PNG or JPEG."
        )
    }
    pub const IN_TIME: &str =
        "A picture couldn't be made ready in time. Open this conversation again to try again.";
    pub fn page(engine: &str) -> String {
        format!(
            "This picture isn't shown here to keep the page quick. Ask {engine} to show it again."
        )
    }
    /// The turn's line for pictures past [`super::PER_TURN`].
    pub fn more(n: usize, engine: &str) -> String {
        if n == 1 {
            format!("1 more picture in this reply isn't shown here. Ask {engine} to show it on its own.")
        } else {
            format!(
                "{n} more pictures in this reply aren't shown here. Ask {engine} to show them \
                 one at a time."
            )
        }
    }
    /// A reply's picture: whose and how big.
    pub fn caption_reply(engine: &str, size: Option<(u32, u32)>) -> String {
        match size {
            Some((w, h)) => format!("Picture from {engine}, {w} by {h}"),
            None => format!("Picture from {engine}"),
        }
    }
    /// A step's picture: the one Claude looked at.
    pub fn caption_step(engine: &str, size: Option<(u32, u32)>) -> String {
        match size {
            Some((w, h)) => format!("Picture {engine} looked at, {w} by {h}"),
            None => format!("Picture {engine} looked at"),
        }
    }
}

/// A size in MB as File Explorer would not round it: one decimal under 10, whole above
/// (1 MB = 1 000 000 bytes).
pub fn mb_words(bytes: usize) -> String {
    let mb = bytes as f64 / 1_000_000.0;
    if mb < 9.95 {
        format!("{mb:.1}\u{a0}MB")
    } else {
        format!("{mb:.0}\u{a0}MB")
    }
}

/// [`mb_words`] for the size of a picture that is over the limit: rounded up, so that the line
/// never reads "it is 10 MB" of a picture over a limit said as 10 MB.
fn over_words(bytes: usize) -> String {
    let mb = bytes.div_ceil(1_000_000);
    format!("{mb}\u{a0}MB")
}

/// [`MAX_PICTURE_BYTES`] as said: rounded down, so it is always less than [`over_words`] of a
/// picture over it.
fn limit_words() -> String {
    let mb = MAX_PICTURE_BYTES / 1_000_000;
    format!("{mb}\u{a0}MB")
}

/// Why a picture is not drawn, as a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// More bytes than [`MAX_PICTURE_BYTES`] (the size said).
    TooLarge(usize),
    /// More pixels than a picture may have (width, height).
    TooBig(u32, u32),
    /// A drawing in text: never shown.
    Svg,
    /// Another kind of picture.
    Kind,
    /// Bad data, cut short, a decoder's refusal, nothing in it.
    Unreadable,
    /// Not made within [`WITHIN`], or no room to wait.
    InTime,
    /// More pictures on the page than it draws.
    Page,
    /// A linked file (its name) that is not one the app may read.
    Outside(String),
    /// A linked file (its name) in a conversation whose folder is too broad.
    Broad(String),
    /// A linked file that is not there (its name, its folder).
    Missing(String, String),
}

impl Refusal {
    /// The line, with the engine's name.
    pub fn words(&self, engine: &str) -> String {
        match self {
            Refusal::TooLarge(n) => words::too_large(&over_words(*n), &limit_words(), engine),
            Refusal::TooBig(w, h) => words::too_big(*w, *h, engine),
            Refusal::Svg => words::svg(engine),
            Refusal::Kind => words::kind(engine),
            Refusal::Unreadable => words::unreadable(engine),
            Refusal::InTime => words::IN_TIME.to_string(),
            Refusal::Page => words::page(engine),
            Refusal::Outside(name) => words::outside(name),
            Refusal::Broad(name) => words::broad(name),
            Refusal::Missing(name, folder) => crate::earlier::words::missing(
                name,
                Some(folder.as_str()).filter(|f| !f.is_empty()),
            ),
        }
    }

    fn tone(&self) -> &'static str {
        match self {
            Refusal::Page => "off",
            _ => "attention",
        }
    }

    /// The log's reason word (never shown).
    pub fn reason(&self) -> &'static str {
        match self {
            Refusal::TooLarge(_) | Refusal::TooBig(..) => "too large",
            Refusal::Svg | Refusal::Kind => "kind not shown",
            Refusal::Unreadable => "unreadable",
            Refusal::InTime => "not ready in time",
            Refusal::Page => "too many",
            Refusal::Outside(_) => "not allowed",
            Refusal::Broad(_) => "folder too broad",
            Refusal::Missing(..) => "missing",
        }
    }
}

/// A picture made: its thumbnail's name and sizes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// The thumbnail's name on the page.
    pub hash: String,
    /// The thumbnail's size in pixels.
    pub thumb: (u32, u32),
    /// The picture's own size in pixels, for the caption.
    pub original: Option<(u32, u32)>,
}

/// Where a picture of a conversation stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PicState {
    /// Queued or being made, or made and waiting for its page to come into sight.
    Waiting,
    /// Made, and on the hub: the page draws it.
    Ready(Shown),
    /// Left out, with the line that says why.
    Line(Refusal),
    /// Past [`PER_TURN`]: the turn's "more pictures" line stands for it.
    Over,
}

/// Which picture a name stands for: the size of its text as sent and a fingerprint of it. A
/// result sent again with the same text is the same picture; any other is another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ident {
    pub chars: usize,
    pub sig: u64,
}

/// One picture of a conversation, as the conversation knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pic {
    /// The turn it came in.
    pub turn: usize,
    pub id: Ident,
    pub state: PicState,
    /// Set for a linked picture file.
    pub link: Option<Linked>,
    /// What the buttons under a shown picture did.
    pub acts: Acts,
}

/// What Save a copy and Show file have done for a shown picture.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Acts {
    /// A copy is being written: another press waits for it.
    pub saving: bool,
    /// The newest copy written.
    pub saved: Option<PathBuf>,
    /// Why the last press didn't do it, with what to do.
    pub note: Option<String>,
}

/// What a page knows of a linked picture file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Linked {
    /// The file's name, ready to show.
    pub name: String,
    /// The file the link names, as text (nothing checked): Show file under the shown picture
    /// checks it again before File Explorer is asked.
    pub path: Option<PathBuf>,
    /// The file, when its line offers Show file (it passed the path checks).
    pub show: Option<PathBuf>,
    /// Show file couldn't open File Explorer: the line that says where the file is.
    pub note: Option<String>,
}

/// A picture waiting to be made.
#[derive(Clone)]
pub struct Job {
    pub key: PictureKey,
    pub kind: PictureKind,
    pub id: Ident,
    pub data: String,
    /// A linked picture file's uri, instead of `data`.
    pub link: Option<String>,
    /// The folders a linked file may be in, set before it is queued.
    pub roots: Option<crate::linked::Roots>,
}

impl std::fmt::Debug for Job {
    /// Never the bytes: their size only.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Job")
            .field("key", &self.key)
            .field("kind", &self.kind)
            .field("chars", &self.data.len())
            .field("linked", &self.link.is_some())
            .finish()
    }
}

/// What making a picture came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Thumb {
        thumb: Thumb,
        original: Option<(u32, u32)>,
    },
    Refused(Refusal),
    /// A linked file that passed the path checks and can't be shown: Show file is offered.
    Unshown {
        why: Refusal,
        show: PathBuf,
    },
}

/// The base64 of a picture: padded or not, never with spaces or line breaks.
fn unbase64(text: &str) -> Option<Vec<u8>> {
    let std = base64::engine::general_purpose::STANDARD;
    let bare = base64::engine::general_purpose::STANDARD_NO_PAD;
    std.decode(text).or_else(|_| bare.decode(text)).ok()
}

/// Whether the start of `bytes` reads as a drawing in text.
fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    let text = String::from_utf8_lossy(head).to_ascii_lowercase();
    text.contains("<svg") || text.trim_start().starts_with("<?xml")
}

/// Makes the thumbnail of the picture `data` (base64) that claims to be `kind`, or says why not.
/// Every limit is met before the step it guards: the claim, the text's length, the decoded
/// length, the sniffed format, the header's size; only then `decode` runs.
pub fn make_with(
    kind: PictureKind,
    data: &str,
    decode: &mut dyn FnMut(Vec<u8>) -> Option<Thumb>,
) -> Outcome {
    use Outcome::Refused as No;
    match kind {
        PictureKind::Svg => return No(Refusal::Svg),
        k if !k.shown() => return No(Refusal::Kind),
        _ => {}
    }
    if data.len() > MAX_PICTURE_CHARS {
        return No(Refusal::TooLarge(data.len() / 4 * 3));
    }
    let Some(bytes) = unbase64(data) else {
        return No(Refusal::Unreadable);
    };
    of_bytes(bytes, decode)
}

/// The rest of [`make_with`], for a picture's own bytes (a linked file's too): the decoded
/// length, the sniffed format, the header's size, then `decode`.
pub fn of_bytes(bytes: Vec<u8>, decode: &mut dyn FnMut(Vec<u8>) -> Option<Thumb>) -> Outcome {
    use Outcome::Refused as No;
    if bytes.len() > MAX_PICTURE_BYTES {
        return No(Refusal::TooLarge(bytes.len()));
    }
    if bytes.is_empty() {
        return No(Refusal::Unreadable);
    }
    use image::ImageFormat as F;
    match image::guess_format(&bytes) {
        Ok(F::Png | F::Jpeg | F::Gif | F::WebP) => {}
        Ok(_) => return No(Refusal::Kind),
        Err(_) if looks_like_svg(&bytes) => return No(Refusal::Svg),
        Err(_) => return No(Refusal::Unreadable),
    }
    let Some((w, h)) = pictures::size_of(&bytes) else {
        return No(Refusal::Unreadable);
    };
    if w == 0 || h == 0 {
        return No(Refusal::Unreadable);
    }
    if w > pictures::MAX_SIDE
        || h > pictures::MAX_SIDE
        || u64::from(w) * u64::from(h) * 4 > pictures::MAX_ALLOC
    {
        return No(Refusal::TooBig(w, h));
    }
    match decode(bytes) {
        Some(thumb) => Outcome::Thumb {
            thumb,
            original: Some((w, h)),
        },
        None => No(Refusal::Unreadable),
    }
}

/// What the picture thread does with `job`.
pub fn make_job(job: &Job) -> Outcome {
    match (&job.link, &job.roots) {
        (Some(uri), Some(roots)) => crate::linked::make(job.kind, uri, roots),
        // A linked file with nowhere it may be is read from nowhere.
        (Some(uri), None) => Outcome::Refused(Refusal::Outside(crate::linked::name_of(uri))),
        (None, _) => make(job.kind, &job.data),
    }
}

/// [`make_with`] with the real decoder.
pub fn make(kind: PictureKind, data: &str) -> Outcome {
    make_guarded(kind, data, &mut pictures::thumbnail)
}

/// [`make_with`] that never panics: a decoder that does is an unreadable picture, with one line
/// in the log (its kind and size, nothing of it).
pub fn make_guarded(
    kind: PictureKind,
    data: &str,
    decode: &mut dyn FnMut(Vec<u8>) -> Option<Thumb>,
) -> Outcome {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        make_with(kind, data, decode)
    }))
    .unwrap_or_else(|_| {
        log::warn!(
            "workbench: a picture could not be made: {}, {} characters",
            kind.word(),
            data.len()
        );
        Outcome::Refused(Refusal::Unreadable)
    })
}

/// One thumbnail kept: its text size (the picture it is of), the thumbnail and the picture's
/// own size.
#[derive(Debug, Clone)]
pub struct Entry {
    pub id: Ident,
    pub thumb: Thumb,
    pub original: Option<(u32, u32)>,
}

/// The thumbnails made, [`CACHE_BYTES`] at most in all, oldest made out first.
#[derive(Debug, Default)]
pub struct Cache {
    map: HashMap<(String, PictureKey), Entry>,
    order: VecDeque<(String, PictureKey)>,
    bytes: usize,
}

impl Cache {
    pub fn insert(&mut self, conv: &str, key: PictureKey, e: Entry) {
        self.insert_within(conv, key, e, CACHE_BYTES);
    }

    fn insert_within(&mut self, conv: &str, key: PictureKey, e: Entry, limit: usize) {
        let k = (conv.to_string(), key);
        if let Some(old) = self.map.remove(&k) {
            self.bytes -= old.thumb.data.len();
            self.order.retain(|o| *o != k);
        }
        self.bytes += e.thumb.data.len();
        self.order.push_back(k.clone());
        self.map.insert(k, e);
        while self.bytes > limit {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            if let Some(gone) = self.map.remove(&old) {
                self.bytes -= gone.thumb.data.len();
            }
        }
    }

    /// The thumbnail of picture `key` of `conv` with text size `chars`.
    pub fn get(&self, conv: &str, key: &PictureKey, id: Ident) -> Option<&Entry> {
        self.map
            .get(&(conv.to_string(), key.clone()))
            .filter(|e| e.id == id)
    }

    /// Everything of conversation `conv` goes (it was deleted).
    pub fn forget(&mut self, conv: &str) {
        self.order.retain(|(c, _)| c != conv);
        let gone: Vec<_> = self
            .map
            .keys()
            .filter(|(c, _)| c == conv)
            .cloned()
            .collect();
        for k in gone {
            if let Some(e) = self.map.remove(&k) {
                self.bytes -= e.thumb.data.len();
            }
        }
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// A queued picture.
struct Queued {
    conv: String,
    job: Job,
    at: Instant,
}

/// A batch on the picture thread.
struct Run {
    batch: u64,
    which: Vec<(String, PictureKey, Ident)>,
    until: Instant,
}

/// What a batch answers with.
pub struct Made {
    pub batch: u64,
    pub results: Vec<(String, PictureKey, Ident, Outcome)>,
}

/// A finished picture, for the service to apply.
#[derive(Debug)]
pub struct Done {
    pub conv: String,
    pub key: PictureKey,
    pub id: Ident,
    pub outcome: Outcome,
}

/// The pictures waiting, the one batch being made, the thumbnails kept and the ones put to the
/// hub. The clock is always passed in.
#[derive(Default)]
pub struct Queue {
    jobs: VecDeque<Queued>,
    /// Text of the jobs queued and in the batch being made.
    held: usize,
    run: Option<Run>,
    batch: u64,
    pub cache: Cache,
    /// What was put to the hub (the Workbench's sets share one, [`Queue::share`]).
    sent: Sent,
    threads: Arc<AtomicUsize>,
    /// Conversations deleted while the batch being made had a picture of theirs: its answer
    /// for them is let go, not kept.
    forgotten: HashSet<String>,
}

impl Queue {
    pub fn new() -> Queue {
        Queue::default()
    }

    /// One ledger of what the hub holds, for every set of the Workbench.
    pub fn share(&mut self, sent: Sent) {
        self.sent = sent;
    }

    /// Text waiting or being made.
    pub fn held_chars(&self) -> usize {
        self.held
    }

    /// Queues `job` of conversation `conv` (its text is `chars` long). False, and the job gone,
    /// when [`PENDING_CHARS`] would pass.
    pub fn add(&mut self, conv: &str, job: Job, now: Instant) -> bool {
        let chars = job.data.len();
        if self.held + chars > PENDING_CHARS {
            return false;
        }
        self.held += chars;
        self.jobs.push_back(Queued {
            conv: conv.to_string(),
            job,
            at: now,
        });
        true
    }

    /// Starts the picture thread on the next batch, when none runs and fewer than [`THREADS`]
    /// live. `send` hands the batch's answer back to the app's loop. False when a thread
    /// could not start (those jobs wait and are let go in time).
    pub fn pump(&mut self, now: Instant, send: impl FnOnce(Made) + Send + 'static) {
        if self.run.is_some()
            || self.jobs.is_empty()
            || self.threads.load(Ordering::SeqCst) >= THREADS
        {
            return;
        }
        let take: Vec<Queued> = (0..BATCH).filter_map(|_| self.jobs.pop_front()).collect();
        self.batch += 1;
        let batch = self.batch;
        let which = take
            .iter()
            .map(|q| (q.conv.clone(), q.job.key.clone(), q.job.id))
            .collect();
        self.run = Some(Run {
            batch,
            which,
            until: now + WITHIN,
        });
        let alive = self.threads.clone();
        alive.fetch_add(1, Ordering::SeqCst);
        let started = crate::live::background("workbench-reply-pictures", move || {
            // The count goes down however this ends.
            struct Down(Arc<AtomicUsize>);
            impl Drop for Down {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::SeqCst);
                }
            }
            let _down = Down(alive);
            // Pictures wait for everything else on the PC (the user may be gaming).
            pictures::low_priority();
            let results = take
                .into_iter()
                .map(|q| {
                    let Queued { conv, job, .. } = q;
                    let outcome = make_job(&job);
                    (conv, job.key, job.id, outcome)
                })
                .collect();
            send(Made { batch, results });
        });
        if !started {
            self.threads.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// The batch answered: each picture's outcome, its thumbnail kept. A batch let go answers
    /// late and is ignored.
    pub fn made(&mut self, made: Made) -> Vec<Done> {
        if self.run.as_ref().is_none_or(|r| r.batch != made.batch) {
            return Vec::new();
        }
        if let Some(r) = self.run.take() {
            let n: usize = r.which.iter().map(|w| w.2.chars).sum();
            self.held = self.held.saturating_sub(n);
        }
        let forgotten = std::mem::take(&mut self.forgotten);
        made.results
            .into_iter()
            .filter(|r| !forgotten.contains(&r.0))
            .map(|(conv, key, id, outcome)| {
                if let Outcome::Thumb { thumb, original } = &outcome {
                    self.cache.insert(
                        &conv,
                        key.clone(),
                        Entry {
                            id,
                            thumb: thumb.clone(),
                            original: *original,
                        },
                    );
                }
                Done {
                    conv,
                    key,
                    id,
                    outcome,
                }
            })
            .collect()
    }

    /// When the app's loop must wake to let go of what is not made in time.
    pub fn deadline(&self) -> Option<Instant> {
        let run = self.run.as_ref().map(|r| r.until);
        let queued = self.jobs.front().map(|q| q.at + WITHIN);
        [run, queued].into_iter().flatten().min()
    }

    /// Lets go of the batch not made by `now` and of jobs queued that long: the pictures are
    /// named, each to say it was not made in time.
    pub fn expire(&mut self, now: Instant) -> Vec<(String, PictureKey, Ident)> {
        let mut out = Vec::new();
        if self.run.as_ref().is_some_and(|r| r.until <= now) {
            if let Some(r) = self.run.take() {
                self.held = self
                    .held
                    .saturating_sub(r.which.iter().map(|w| w.2.chars).sum::<usize>());
                self.forgotten.clear();
                out.extend(r.which);
            }
        }
        while self.jobs.front().is_some_and(|q| q.at + WITHIN <= now) {
            if let Some(q) = self.jobs.pop_front() {
                self.held = self.held.saturating_sub(q.job.data.len());
                out.push((q.conv, q.job.key, q.job.id));
            }
        }
        out
    }

    /// The queued jobs of `conv` go (its page was closed); a batch being made is not stopped.
    pub fn drop_jobs(&mut self, conv: &str) {
        let mut held = self.held;
        self.jobs.retain(|q| {
            let keep = q.conv != conv;
            if !keep {
                held = held.saturating_sub(q.job.data.len());
            }
            keep
        });
        self.held = held;
    }

    /// Whether a job of `conv` is queued or being made.
    pub fn working_on(&self, conv: &str) -> bool {
        self.jobs.iter().any(|q| q.conv == conv)
            || self
                .run
                .as_ref()
                .is_some_and(|r| r.which.iter().any(|w| w.0 == conv))
    }

    /// Everything held for deleted conversation `conv` goes; what a batch being made answers
    /// for it is let go too.
    pub fn forget(&mut self, conv: &str) {
        self.drop_jobs(conv);
        self.cache.forget(conv);
        if self
            .run
            .as_ref()
            .is_some_and(|r| r.which.iter().any(|w| w.0 == conv))
        {
            self.forgotten.insert(conv.to_string());
        }
    }

    /// Every thumbnail kept goes, and what the hub is known to hold is forgotten.
    pub fn clear_cache(&mut self) {
        self.cache = Cache::default();
        self.sent.clear();
    }

    /// Whether a job of picture `key` of `conv` is queued or being made.
    pub fn has_job(&self, conv: &str, key: &PictureKey) -> bool {
        self.jobs
            .iter()
            .any(|q| q.conv == conv && q.job.key == *key)
            || self
                .run
                .as_ref()
                .is_some_and(|r| r.which.iter().any(|w| w.0 == conv && w.1 == *key))
    }

    /// The made picture `key` of `conv` (its text `chars` long), put to the hub if it was not
    /// lately, and named for the page. With `put` false only one the hub has already. None when
    /// it is not made (or was let go from the cache).
    pub fn show(&mut self, conv: &str, key: &PictureKey, id: Ident, put: bool) -> Option<Shown> {
        let Queue { cache, sent, .. } = self;
        let e = cache
            .map
            .get(&(conv.to_string(), key.clone()))
            .filter(|e| e.id == id)?;
        if put {
            sent.put(&e.thumb.hash, e.thumb.mime, &e.thumb.data);
        } else if !sent.has(&e.thumb.hash) {
            return None;
        }
        Some(Shown {
            hash: e.thumb.hash.clone(),
            thumb: (e.thumb.width, e.thumb.height),
            original: e.original,
        })
    }

    /// Whether the hub still has thumbnail `hash` as far as this app knows.
    pub fn is_sent(&self, hash: &str) -> bool {
        self.sent.has(hash)
    }

    /// The thumbnails to put now (`ui.asset.put`), each once.
    pub fn take_assets(&mut self) -> Vec<UiAssetPut> {
        self.sent.take()
    }
}

/// The picture thread's answer, back to the app's loop.
pub fn to_loop(
    tx: std::sync::mpsc::Sender<crate::live::Input>,
) -> impl FnOnce(Made) + Send + 'static {
    move |made| {
        let _ = tx.send(crate::live::Input::Pictures(made));
    }
}

// ---------------------------------------------------------------------------------------------
// The page

/// The id of the hub's `image` node of a picture whose own node is `id`.
fn kids_of(c: &Conversation, id: &str, key: &PictureKey, s: &Shown, step: bool) -> Vec<Value> {
    let pic = c.pics.get(key);
    let caption = match pic.and_then(|p| p.link.as_ref()) {
        Some(l) => words::caption_file(&l.name, s.original),
        None if step => words::caption_step(&c.engine, s.original),
        None => words::caption_reply(&c.engine, s.original),
    };
    let (tw, th) = s.thumb;
    let aspect = (f64::from(tw) / f64::from(th.max(1)) * 10_000.0).round() / 10_000.0;
    // At most 360 wide, never its own size scaled up, never more than the thumbnail's own
    // width and a half (sharp at 150%).
    let own = s.original.map_or(tw, |(w, _)| w);
    let width = own.min(WIDTH).min(tw.saturating_mul(3) / 2).max(1);
    let mut kids = vec![
        node(
            "image",
            format!("{id}-img"),
            json!({"hash": s.hash, "aspect": aspect, "width": width, "label": caption}),
        ),
        toned(format!("{id}-cap"), caption, "off"),
    ];
    if let Some(p) = pic {
        kids.extend(actions(id, p));
    }
    kids
}

/// Under a shown picture's caption: what was saved or why not, then Save a copy (an inline
/// picture) and Show file (a linked file, or the copy just saved). A press leaves the keyboard
/// after the caption.
fn actions(id: &str, p: &Pic) -> Vec<Value> {
    let button = |name: &str, label: &str| {
        node(
            "button",
            format!("{id}-{name}"),
            json!({"label": label, "focus_after": format!("{id}-cap")}),
        )
    };
    let mut kids = Vec::new();
    let saved = p.acts.saved.as_ref().and_then(|f| f.file_name());
    if let Some(name) = saved {
        let line = words::saved(&name.to_string_lossy());
        kids.push(said(format!("{id}-saved"), line, "off"));
    }
    if let Some(note) = &p.acts.note {
        kids.push(said(format!("{id}-note"), note.clone(), "attention"));
    }
    let mut buttons = Vec::new();
    match &p.link {
        Some(l) if l.path.is_some() => buttons.push(button("show", words::SHOW_FILE)),
        Some(_) => {}
        None => {
            buttons.push(button("save", words::SAVE));
            if saved.is_some() {
                buttons.push(button("show", words::SHOW_FILE));
            }
        }
    }
    if !buttons.is_empty() {
        kids.push(button_row(id, buttons));
    }
    kids
}

/// A line that a screen reader says when it arrives: what a press came to.
fn said(id: String, words: String, tone: &str) -> Value {
    let props = json!({"value": words, "tone": tone, "live": true});
    node("value", id, props)
}

/// A picture's row of buttons, in a column of its own: under the layout rule a picture's column
/// with a row of buttons directly in it is drawn as a card that asks, which takes the page off its
/// end. The wrapper stays (#2076) although this app declares hub 1.19 (where only `asks` makes a
/// card): the hub reads `hub` from the copy of module.toml it installed, which a shipped app's
/// update does not refresh while its version and program stay the same, so a PC may still hold an
/// older one and keep the layout rule. Harmless under both rules. Drop it once the hub takes
/// `hub` from the shipped file (follow-up, slice 3).
fn button_row(id: &str, buttons: Vec<Value>) -> Value {
    let row = with_children(node("row", format!("{id}-buttons"), json!({})), buttons);
    let acts = node("column", format!("{id}-acts"), json!({}));
    with_children(acts, vec![row])
}

/// The node of the picture `key` (a step's when `step`) whose id is `id`: the picture with its
/// caption, or one line. None for a picture the turn's "more pictures" line stands for.
pub fn picture_node(
    c: &Conversation,
    id: &str,
    key: &PictureKey,
    step: bool,
    drawn: &HashSet<PictureKey>,
) -> Option<Value> {
    let column = |kids: Vec<Value>| with_children(node("column", id, json!({})), kids);
    let line = |words: String, tone: &str| column(vec![toned(format!("{id}-line"), words, tone)]);
    // (contract 1.53) The caption stands close to its own picture and apart from the next. A
    // lone line is a plain column.
    let captioned =
        |kids: Vec<Value>| with_children(node("column", id, json!({"gap": "tight"})), kids);
    match c.pics.get(key).map(|p| &p.state) {
        Some(PicState::Over) => None,
        Some(PicState::Waiting) => Some(line(words::GETTING.to_string(), "off")),
        Some(PicState::Ready(s)) if drawn.contains(key) => {
            Some(captioned(kids_of(c, id, key, s, step)))
        }
        Some(PicState::Ready(_)) => Some(line(Refusal::Page.words(&c.engine), "off")),
        Some(PicState::Line(r)) => {
            let mut kids = vec![toned(format!("{id}-line"), r.words(&c.engine), r.tone())];
            let link = c.pics.get(key).and_then(|p| p.link.as_ref());
            if let Some(l) =
                link.filter(|l| l.show.is_some() && !matches!(r, Refusal::InTime | Refusal::Page))
            {
                kids.extend(
                    l.note
                        .clone()
                        .map(|n| said(format!("{id}-note"), n, "attention")),
                );
                let show = node(
                    "button",
                    format!("{id}-show"),
                    json!({"label": words::SHOW_FILE, "focus_after": format!("{id}-line")}),
                );
                kids.push(button_row(id, vec![show]));
            }
            Some(column(kids))
        }
        // Nothing said about it: it still says something.
        None => Some(line(
            Refusal::Unreadable.words(&c.engine),
            Refusal::Unreadable.tone(),
        )),
    }
}

/// The pictures of the turns from `first` on that the page draws as pictures: the newest
/// [`PER_PAGE`] that are made. Older ones say [`words::page`].
pub fn drawn(c: &Conversation, first: usize) -> HashSet<PictureKey> {
    newest(c, first, |s| matches!(s, PicState::Ready(_)))
}

/// The pictures the page may still draw: the newest [`PER_PAGE`] that are waiting, made or let
/// go for want of time. Only these are made (or made again).
pub fn wanted(c: &Conversation) -> HashSet<PictureKey> {
    newest(c, 0, |s| {
        matches!(
            s,
            PicState::Waiting | PicState::Ready(_) | PicState::Line(Refusal::InTime)
        )
    })
}

/// The newest [`PER_PAGE`] pictures of the turns from `first` on whose state is `ok`.
fn newest(c: &Conversation, first: usize, ok: impl Fn(&PicState) -> bool) -> HashSet<PictureKey> {
    let mut out = HashSet::new();
    if c.pics.is_empty() {
        return out;
    }
    let ready = |k: &PictureKey| c.pics.get(k).is_some_and(|p| ok(&p.state));
    for turn in c.thread.turns.iter().skip(first).rev() {
        for item in turn.items.iter().rev() {
            let keys: Vec<PictureKey> = match item {
                Item::Picture(p) => vec![PictureKey::Reply(p.ordinal)],
                Item::Tool(t) => (0..t.pictures.len())
                    .rev()
                    .map(|k| PictureKey::Step(t.id.clone(), k))
                    .collect(),
                _ => continue,
            };
            for k in keys {
                if out.len() < PER_PAGE && ready(&k) {
                    out.insert(k);
                }
            }
        }
    }
    out
}

/// The turn's line for the pictures past [`PER_TURN`], after its last item.
pub fn more_node(c: &Conversation, turn: usize) -> Option<Value> {
    let n = c.pic_more.get(&turn).copied().filter(|n| *n > 0)?;
    Some(toned(
        format!("t{turn}-more"),
        words::more(n, &c.engine),
        "off",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hideout_acp::model::PictureBlock;
    use std::time::Duration;

    pub(crate) fn png_of(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let im = image::RgbImage::from_pixel(w, h, image::Rgb(rgb));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(im)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for b in data {
            crc ^= u32::from(*b);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    /// A PNG whose header claims `w` by `h` (with a good checksum), the pixels cut short.
    fn claiming(w: u32, h: u32) -> Vec<u8> {
        let mut png = png_of(4, 4, [1, 2, 3]);
        png[16..20].copy_from_slice(&w.to_be_bytes());
        png[20..24].copy_from_slice(&h.to_be_bytes());
        let crc = crc32(&png[12..29]);
        png[29..33].copy_from_slice(&crc.to_be_bytes());
        png.truncate(33 + 20);
        png
    }

    fn jpeg_of(w: u32, h: u32) -> Vec<u8> {
        let im = image::RgbImage::from_pixel(w, h, image::Rgb([20, 80, 200]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(im)
            .write_to(
                &mut std::io::Cursor::new(&mut out),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        out
    }

    /// Makes `data` as the picture thread would, counting the decodes.
    fn made(kind: PictureKind, data: &str) -> (Outcome, usize) {
        let mut decodes = 0;
        let out = make_with(kind, data, &mut |b| {
            decodes += 1;
            pictures::thumbnail(b)
        });
        (out, decodes)
    }

    fn refused(o: &Outcome) -> &Refusal {
        match o {
            Outcome::Refused(r) => r,
            _ => panic!("made"),
        }
    }

    #[test]
    fn sizes_say_one_decimal_under_ten_megabytes_and_whole_above() {
        assert_eq!(mb_words(4_200_000), "4.2\u{a0}MB");
        assert_eq!(mb_words(9_960_000), "10\u{a0}MB");
        assert_eq!(mb_words(12_400_000), "12\u{a0}MB");
        // Over the limit it is rounded up: never "larger than (10 MB)" of 10.4 MB.
        assert_eq!(over_words(10_485_761), "11\u{a0}MB");
        assert_eq!(over_words(12_000_000), "12\u{a0}MB");
    }

    #[test]
    fn the_size_said_is_always_more_than_the_limit_said() {
        let number = |s: String| s.split('\u{a0}').next().unwrap().parse::<usize>().unwrap();
        assert_eq!(limit_words(), "10\u{a0}MB");
        for n in [MAX_PICTURE_BYTES + 1, 10_500_000, 11_000_000, 24_000_000] {
            assert!(number(over_words(n)) > number(limit_words()), "{n}");
        }
    }

    #[test]
    fn the_limit_is_ten_mebibytes_of_text_as_base64() {
        assert_eq!(MAX_PICTURE_CHARS, 13_981_020);
        assert_eq!(MAX_PICTURE_CHARS, MAX_PICTURE_BYTES.div_ceil(3) * 4 + 4);
    }

    #[test]
    fn a_good_picture_is_made_with_its_own_size_and_the_sniffed_kind_wins() {
        let png = png_of(160, 100, [230, 80, 40]);
        let (o, decodes) = made(PictureKind::Png, &b64(&png));
        let Outcome::Thumb { thumb, original } = o else {
            panic!("{o:?}")
        };
        assert_eq!((original, decodes), (Some((160, 100)), 1));
        assert_eq!(
            (thumb.width, thumb.height, thumb.mime),
            (160, 100, "image/png")
        );
        // Claims PNG, is JPEG: shown, as what it is.
        let (o, _) = made(PictureKind::Png, &b64(&jpeg_of(64, 48)));
        let Outcome::Thumb { thumb, original } = o else {
            panic!("{o:?}")
        };
        assert_eq!((original, thumb.mime), (Some((64, 48)), "image/jpeg"));
        // No padding is shown too.
        let bare = b64(&png).trim_end_matches('=').to_string();
        assert!(matches!(
            made(PictureKind::Png, &bare).0,
            Outcome::Thumb { .. }
        ));
        // A polyglot: a PNG with a script and an archive after it is the PNG only.
        let mut mixed = png.clone();
        mixed.extend_from_slice(b"<script>alert(1)</script>PK\x03\x04");
        assert!(matches!(
            made(PictureKind::Png, &b64(&mixed)).0,
            Outcome::Thumb { .. }
        ));
    }

    /// Each hostile input comes to its refusal, with no panic and no decode where the plan
    /// says none.
    #[test]
    fn hostile_pictures_come_to_a_refusal_before_any_decode() {
        let png = png_of(16, 16, [9, 9, 9]);
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg' onload='alert(1)'></svg>";
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&[0xff, 0xff, 0xff, 0xff, 0, 0, 0]);
        // One 1 by 1 frame (its pixel data cut short), so the file reads as a GIF.
        gif.extend_from_slice(&[0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0, 0x3b]);
        let mut webp = b"RIFF\x20\x00\x00\x00WEBPVP8 ".to_vec();
        webp.extend_from_slice(&[0x10, 0, 0, 0]);
        let jpeg_bogus = [
            0xff, 0xd8, 0xff, 0xc0, 0x00, 0x08, 0x08, 0xff, 0xff, 0xff, 0xff, 0x03,
        ];
        let bmp = {
            let mut b = b"BM".to_vec();
            b.extend_from_slice(&[0u8; 60]);
            b
        };
        let big = "A".repeat(MAX_PICTURE_CHARS + 1);
        let spaced = {
            let t = b64(&png);
            format!("{}\n{}", &t[..8], &t[8..])
        };
        let rows: Vec<(&str, PictureKind, String, Refusal)> = vec![
            (
                "empty data",
                PictureKind::Png,
                String::new(),
                Refusal::Unreadable,
            ),
            (
                "not base64",
                PictureKind::Png,
                "!!! not base64 !!!".into(),
                Refusal::Unreadable,
            ),
            (
                "base64 with a line break",
                PictureKind::Png,
                spaced,
                Refusal::Unreadable,
            ),
            (
                "a few bytes",
                PictureKind::Png,
                b64(&[1, 2, 3]),
                Refusal::Unreadable,
            ),
            (
                "SVG text claimed PNG",
                PictureKind::Png,
                b64(svg),
                Refusal::Svg,
            ),
            (
                "SVG claimed, PNG bytes",
                PictureKind::Svg,
                b64(&png),
                Refusal::Svg,
            ),
            (
                "an other kind claimed",
                PictureKind::Other,
                b64(&png),
                Refusal::Kind,
            ),
            (
                "BMP bytes claimed PNG",
                PictureKind::Png,
                b64(&bmp),
                Refusal::Kind,
            ),
            (
                "a truncated PNG",
                PictureKind::Png,
                b64(&png[..40]),
                Refusal::Unreadable,
            ),
            (
                "IHDR only",
                PictureKind::Png,
                b64(&png[..33]),
                Refusal::Unreadable,
            ),
            (
                "100000 by 100000",
                PictureKind::Png,
                b64(&claiming(100_000, 100_000)),
                Refusal::TooBig(100_000, 100_000),
            ),
            (
                "40000 by 40000",
                PictureKind::Png,
                b64(&claiming(40_000, 40_000)),
                Refusal::TooBig(40_000, 40_000),
            ),
            (
                "12001 by 1",
                PictureKind::Png,
                b64(&claiming(12_001, 1)),
                Refusal::TooBig(12_001, 1),
            ),
            (
                "zero width",
                PictureKind::Png,
                b64(&claiming(0, 10)),
                Refusal::Unreadable,
            ),
            (
                "zero by zero",
                PictureKind::Png,
                b64(&claiming(0, 0)),
                Refusal::Unreadable,
            ),
            (
                "GIF screen 65535 by 65535",
                PictureKind::Gif,
                b64(&gif),
                Refusal::TooBig(65_535, 65_535),
            ),
            (
                "a truncated WebP",
                PictureKind::WebP,
                b64(&webp),
                Refusal::Unreadable,
            ),
            (
                "a JPEG with a bogus frame header",
                PictureKind::Jpeg,
                b64(&jpeg_bogus),
                Refusal::Unreadable,
            ),
            (
                "text one over the limit",
                PictureKind::Png,
                big,
                Refusal::TooLarge(MAX_PICTURE_CHARS / 4 * 3 + 3),
            ),
        ];
        for (what, kind, data, want) in rows {
            let (out, decodes) = made(kind, &data);
            let got = refused(&out);
            // The size said for text over the limit is the bytes it would be, near enough.
            match (got, &want) {
                (Refusal::TooLarge(a), Refusal::TooLarge(b)) => {
                    assert!(a.abs_diff(*b) <= 8, "{what}");
                }
                _ => assert_eq!(*got, want, "{what}"),
            }
            assert_eq!(decodes, 0, "{what}: decoded");
        }
    }

    #[test]
    fn a_picture_over_the_decoded_limit_is_refused_after_the_text_passed() {
        // Text within the limit that decodes past it.
        let raw = vec![0x89u8; MAX_PICTURE_BYTES + 1];
        let text = b64(&raw);
        assert!(text.len() <= MAX_PICTURE_CHARS + 4);
        if text.len() <= MAX_PICTURE_CHARS {
            let (o, decodes) = made(PictureKind::Png, &text);
            assert_eq!(
                (refused(&o), decodes),
                (&Refusal::TooLarge(MAX_PICTURE_BYTES + 1), 0)
            );
        }
    }

    #[test]
    fn a_decoder_that_gives_up_is_unreadable_and_a_panic_is_caught() {
        let png = png_of(8, 8, [1, 1, 1]);
        let out = make_with(PictureKind::Png, &b64(&png), &mut |_| None);
        assert_eq!(refused(&out), &Refusal::Unreadable);
        let out = make_guarded(PictureKind::Png, &b64(&png), &mut |_| panic!("a decoder"));
        assert_eq!(refused(&out), &Refusal::Unreadable);
    }

    #[test]
    fn every_line_says_what_to_do_in_plain_words() {
        let all = [
            Refusal::TooLarge(12_400_000),
            Refusal::TooBig(40_000, 30_000),
            Refusal::Svg,
            Refusal::Kind,
            Refusal::Unreadable,
            Refusal::InTime,
            Refusal::Page,
        ];
        let mut lines: Vec<String> = all.iter().map(|r| r.words("Claude")).collect();
        lines.push(words::GETTING.into());
        lines.push(words::more(1, "Claude"));
        lines.push(words::more(5, "Claude"));
        lines.push(words::caption_reply("Claude", Some((640, 480))));
        lines.push(words::caption_step("Claude", Some((160, 100))));
        lines.push(words::caption_step("Claude", None));
        for l in &lines {
            let lower = l.to_lowercase();
            for banned in [
                "module",
                "plugin",
                "hash",
                "grant",
                "provider",
                "runner",
                "vendor",
                "token",
                "sdk",
                "acp",
                "hub",
                "lm studio",
                "vram",
                "base64",
                "mime",
                "decode",
                "asset",
                "thumbnail",
                "block",
                "payload",
                "bytes",
            ] {
                assert!(
                    !lower
                        .split(|c: char| !c.is_alphanumeric())
                        .any(|w| w == banned || (banned.contains(' ') && lower.contains(banned))),
                    "{l:?} says {banned:?}"
                );
            }
            assert!(!l.is_empty() && l.chars().count() < 200, "{l:?}");
        }
        // The strings of the plan, exactly, for Claude and a model on this PC.
        for engine in ["Claude", "Qwen"] {
            assert_eq!(
                Refusal::TooLarge(10_500_000).words(engine),
                format!("A picture was left out: it is 11\u{a0}MB, and Hideout shows pictures of up to 10\u{a0}MB here. Ask {engine} for a smaller picture, or for it as a JPEG.")
            );
            assert_eq!(
                Refusal::TooBig(40_000, 30_000).words(engine),
                format!("A picture was left out: it is 40000 by 30000 pixels, more than Hideout shows here. Ask {engine} for a smaller picture.")
            );
        }
        assert_eq!(
            Refusal::Svg.words("Claude"),
            "A picture was left out: Hideout doesn't show SVG drawings. Ask Claude for it as a PNG or JPEG."
        );
        assert_eq!(
            Refusal::Kind.words("Claude"),
            "A picture was left out: Hideout can't show this kind of picture. Ask Claude for it as a PNG or JPEG."
        );
        assert_eq!(
            Refusal::Unreadable.words("Claude"),
            "A picture was left out: Hideout couldn't read it. Ask Claude to send it again as a PNG or JPEG."
        );
        assert_eq!(
            Refusal::InTime.words("Claude"),
            "A picture couldn't be made ready in time. Open this conversation again to try again."
        );
        assert_eq!(
            Refusal::Page.words("Claude"),
            "This picture isn't shown here to keep the page quick. Ask Claude to show it again."
        );
        assert_eq!(words::GETTING, "Getting the picture ready\u{2026}");
        assert_eq!(
            words::more(1, "Claude"),
            "1 more picture in this reply isn't shown here. Ask Claude to show it on its own."
        );
        assert_eq!(
            words::more(2, "Claude"),
            "2 more pictures in this reply aren't shown here. Ask Claude to show them one at a time."
        );
        assert_eq!(
            words::caption_step("Claude", Some((160, 100))),
            "Picture Claude looked at, 160 by 100"
        );
        assert_eq!(
            words::caption_reply("Claude", Some((640, 480))),
            "Picture from Claude, 640 by 480"
        );
    }

    fn thumb(n: u8, size: usize) -> Thumb {
        Thumb {
            hash: format!("{n:02x}").repeat(32),
            mime: "image/png",
            width: 10,
            height: 10,
            data: vec![n; size],
        }
    }

    fn id(chars: usize) -> Ident {
        Ident { chars, sig: 0 }
    }

    fn entry(n: u8, chars: usize, size: usize) -> Entry {
        Entry {
            id: Ident { chars, sig: 0 },
            thumb: thumb(n, size),
            original: Some((10, 10)),
        }
    }

    #[test]
    fn the_cache_keeps_its_bytes_under_the_limit_oldest_out_and_forgets_a_deleted_conversation() {
        let mut c = Cache::default();
        for n in 0..10u8 {
            c.insert_within("a", PictureKey::Reply(u32::from(n)), entry(n, 5, 100), 450);
        }
        assert!(
            c.bytes() <= 450 && c.len() == 4,
            "{} {}",
            c.bytes(),
            c.len()
        );
        assert!(
            c.get("a", &PictureKey::Reply(0), id(5)).is_none(),
            "the oldest went first"
        );
        assert!(c.get("a", &PictureKey::Reply(9), id(5)).is_some());
        assert!(
            c.get("a", &PictureKey::Reply(9), id(6)).is_none(),
            "another picture's size"
        );
        c.insert_within("b", PictureKey::Reply(1), entry(1, 5, 100), 450);
        c.forget("a");
        assert_eq!((c.len(), c.bytes()), (1, 100));
        c.forget("b");
        assert!(c.is_empty() && c.bytes() == 0);
    }

    fn job(n: u32, chars: usize) -> Job {
        Job {
            key: PictureKey::Reply(n),
            kind: PictureKind::Png,
            id: Ident { chars, sig: 0 },
            data: "A".repeat(chars),
            link: None,
            roots: None,
        }
    }

    #[test]
    fn the_queue_holds_no_more_than_the_pending_limit_and_lets_go_in_time() {
        let t0 = Instant::now();
        let mut q = Queue::new();
        let third = PENDING_CHARS / 3;
        assert!(q.add("c1", job(0, third), t0));
        assert!(q.add("c1", job(1, third), t0));
        assert!(q.add("c2", job(0, third), t0));
        assert!(
            !q.add("c2", job(1, third), t0),
            "a fourth third does not fit"
        );
        assert!(q.held_chars() <= PENDING_CHARS);
        assert!(q.has_job("c2", &PictureKey::Reply(0)));
        assert!(!q.has_job("c2", &PictureKey::Reply(1)));
        // Closing one conversation's page frees its share.
        q.drop_jobs("c1");
        assert_eq!(q.held_chars(), third);
        assert!(q.add("c3", job(0, third), t0));
        // Not made within the time: let go, each named, and the room is back.
        assert_eq!(q.deadline(), Some(t0 + WITHIN));
        assert!(q.expire(t0 + WITHIN - Duration::from_millis(1)).is_empty());
        let late = q.expire(t0 + WITHIN);
        assert_eq!(late.len(), 2);
        assert_eq!(q.held_chars(), 0);
        assert_eq!(q.deadline(), None);
    }

    #[test]
    fn a_batch_answering_for_a_deleted_conversation_keeps_nothing() {
        let t0 = Instant::now();
        let mut q = Queue::new();
        let good = b64(&png_of(32, 20, [1, 2, 3]));
        for conv in ["gone", "kept"] {
            q.add(
                conv,
                Job {
                    key: PictureKey::Reply(0),
                    kind: PictureKind::Png,
                    id: Ident {
                        chars: good.len(),
                        sig: 0,
                    },
                    data: good.clone(),
                    link: None,
                    roots: None,
                },
                t0,
            );
        }
        let (tx, rx) = std::sync::mpsc::channel();
        q.pump(t0, move |m| {
            let _ = tx.send(m);
        });
        // Deleted while the batch is being made.
        q.forget("gone");
        let made = rx.recv_timeout(Duration::from_secs(30)).unwrap();
        let done = q.made(made);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].conv, "kept");
        assert_eq!(q.cache.len(), 1, "only the other conversation's thumbnail");
        assert_eq!(q.held_chars(), 0);
    }

    #[test]
    fn a_batch_is_made_off_the_calling_thread_and_a_late_answer_is_ignored() {
        let t0 = Instant::now();
        let mut q = Queue::new();
        let good = b64(&png_of(32, 20, [1, 2, 3]));
        q.add(
            "c1",
            Job {
                key: PictureKey::Step("t1".into(), 0),
                kind: PictureKind::Png,
                id: Ident {
                    chars: good.len(),
                    sig: 0,
                },
                data: good.clone(),
                link: None,
                roots: None,
            },
            t0,
        );
        q.add(
            "c1",
            Job {
                key: PictureKey::Reply(0),
                kind: PictureKind::Svg,
                id: Ident {
                    chars: good.len(),
                    sig: 0,
                },
                data: good,
                link: None,
                roots: None,
            },
            t0,
        );
        let (tx, rx) = std::sync::mpsc::channel();
        q.pump(t0, move |m| {
            let _ = tx.send(m);
        });
        let made = rx.recv_timeout(Duration::from_secs(30)).unwrap();
        // One run at a time.
        let (tx2, _rx2) = std::sync::mpsc::channel::<Made>();
        q.add("c1", job(9, 4), t0);
        q.pump(t0, move |m| {
            let _ = tx2.send(m);
        });
        assert!(
            q.has_job("c1", &PictureKey::Reply(9)),
            "the second waits for the first"
        );
        let done = q.made(made);
        assert_eq!(done.len(), 2);
        assert!(matches!(done[0].outcome, Outcome::Thumb { .. }));
        assert_eq!(refused(&done[1].outcome), &Refusal::Svg);
        assert!(q
            .cache
            .get("c1", &PictureKey::Step("t1".into(), 0), done[0].id)
            .is_some());
        // A batch let go answers late and changes nothing.
        let late = Made {
            batch: 99,
            results: vec![],
        };
        assert!(q.made(late).is_empty());
        // What is put to the hub goes once.
        let key = PictureKey::Step("t1".into(), 0);
        let chars = done[0].id;
        assert!(
            q.show("c1", &key, chars, false).is_none(),
            "not on the hub yet"
        );
        let shown = q.show("c1", &key, chars, true).unwrap();
        assert_eq!((shown.thumb, shown.original), ((32, 20), Some((32, 20))));
        assert_eq!(q.take_assets().len(), 1);
        assert!(
            q.show("c1", &key, chars, false).is_some(),
            "the hub has it now"
        );
        assert!(q.show("c1", &key, chars, true).is_some());
        assert!(q.take_assets().is_empty(), "never put twice");
    }

    #[test]
    fn a_blocks_name_never_leaks_the_bytes_into_a_line() {
        // The lines a refusal logs hold a reason, a kind and a size: nothing of the data.
        let b = PictureBlock {
            kind: PictureKind::Png,
            chars: 44,
            sig: 1,
            data: Some("iVBORw0KGgoAAAANSUhEUg==".into()),
            ordinal: 0,
            link: None,
        };
        for r in [
            Refusal::Svg,
            Refusal::Kind,
            Refusal::Unreadable,
            Refusal::InTime,
        ] {
            let line = format!("{}: {}, {} characters", r.reason(), b.kind.word(), b.chars);
            assert!(!line.contains("iVBOR"), "{line}");
        }
    }
}
