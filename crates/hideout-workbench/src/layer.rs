//! Chat-only conversations through the conversation layer (#2123 L3d): the state of each one, and
//! the one request a reply is. UI-free and window-free. The words and the page are in
//! [`crate::layer_page`]; the app's loop ([`crate::service`]) feeds this and draws it.
//!
//! - **One home.** A conversation made here lives in the layer's database
//!   (`<data>\converse\conversations.sqlite3`) or, when it is Private, in memory only. It is never
//!   written to `conversations.json`, so an older Workbench reads none of it and starts nothing for
//!   it. Turning the switch off only stops new ones; existing ones stay readable and deletable.
//! - **Nothing is created until it is needed.** With the switch off the folder, the database and
//!   its sidecars are never made, and the index file is never touched.
//! - **Text only.** A reply is one streamed chat request on this PC's model; no tools, no helper
//!   program, so nothing consequential can replay. A reply is complete only when the model said
//!   why it stopped. A reply that was cut, timed out or stopped keeps the text received as an
//!   incomplete reply, is never sent again by itself, and is left out of what later messages send.
//! - **Deleting** is the layer's two steps: the tombstone (it leaves the list at once), then the
//!   purge. A purge that fails is kept and tried again at the next start and on Try again.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hideout_acp::model::Failure;
use hideout_converse::convo::{Conversation as Convo, Delivery, Recorder};
use hideout_converse::graph::{Graph, NodeId, Role};
use hideout_converse::openai::{self, Incomplete, StreamEvent, Turn};
use hideout_converse::reader::{MainFile, ReadError, ReadOnlyConversation, Reader};
use hideout_converse::scope::{ResolvedScope, Scope};
use hideout_converse::store::{ConvMeta, StoreError, DB_FILE};

use crate::live::{Input, Setup};
use crate::route_local::http::{self, StreamError, StreamLimits};
use crate::route_local::warm::Warm;
use crate::route_local::{step_words, Memory, NotPrepared};

/// The layer's folder inside the Workbench's data folder.
pub const DIR: &str = "converse";
/// The settings keys (`workbench.toml`): the switch, and the first-run line gone for good.
pub const SWITCH_KEY: &str = "chat_only";
pub const INTRO_KEY: &str = "chat_only_intro_seen";

/// Whether the switch is on, as the settings file says now. A missing or odd value is off.
pub fn switch_on(data: &Path) -> bool {
    flag(data, SWITCH_KEY)
}

/// Whether the first-run line was dismissed.
pub fn intro_seen(data: &Path) -> bool {
    flag(data, INTRO_KEY)
}

/// What the settings file says about the switch now, or that it can't be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    On,
    Off,
    /// The file couldn't be read this time (a failed or slow read): neither on nor off.
    Unknown,
}

/// The switch as the file says now. A file that is missing or has no usable value is off; one
/// that can't be read at all is unknown, which is not off.
pub fn switch_state(data: &Path) -> Switch {
    match crate::context::read_capped(&data.join(crate::settings::FILE)) {
        Err(_) => Switch::Unknown,
        Ok(bytes) => {
            if flag_in(bytes, SWITCH_KEY) {
                Switch::On
            } else {
                Switch::Off
            }
        }
    }
}

/// Whether a write that started with the switch on may go on: it stops only when the file says
/// it is off. An unreadable file is read again a couple of times, briefly (three reads, two short
/// waits); if it still can't be read the write goes on, as the switch was on when it started.
pub fn switch_still_on(data: &Path) -> bool {
    for n in 0..3 {
        match switch_state(data) {
            Switch::On => return true,
            Switch::Off => return false,
            Switch::Unknown if n < 2 => std::thread::sleep(std::time::Duration::from_millis(25)),
            Switch::Unknown => {}
        }
    }
    true
}

fn flag(data: &Path, key: &str) -> bool {
    let Ok(bytes) = crate::context::read_capped(&data.join(crate::settings::FILE)) else {
        return false;
    };
    flag_in(bytes, key)
}

fn flag_in(bytes: Option<Vec<u8>>, key: &str) -> bool {
    let Some(bytes) = bytes else {
        return false;
    };
    std::str::from_utf8(&bytes)
        .ok()
        .and_then(|t| toml::from_str::<toml::Table>(t).ok())
        .and_then(|t| t.get(key).and_then(toml::Value::as_bool))
        .unwrap_or(false)
}

/// Writes a flag into the settings table (only its own key).
pub fn edit_flag(key: &str, on: bool, table: &mut toml::Table) {
    table.insert(key.into(), toml::Value::Boolean(on));
}

/// What a conversation is saved as, in the words the page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Saved,
    HistoryOnly,
    Private,
}

impl Pick {
    pub const ALL: [Pick; 3] = [Pick::Saved, Pick::HistoryOnly, Pick::Private];

    pub fn scope(self) -> Scope {
        match self {
            Pick::Saved => Scope::Standard,
            Pick::HistoryOnly => Scope::HistoryOnly,
            Pick::Private => Scope::Private,
        }
    }

    pub fn of(scope: Scope) -> Pick {
        match scope {
            Scope::Standard => Pick::Saved,
            Scope::HistoryOnly => Pick::HistoryOnly,
            Scope::Private => Pick::Private,
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Pick::Saved => "Saved",
            Pick::HistoryOnly => "History only",
            Pick::Private => "Private",
        }
    }

    pub fn parse(words: &str) -> Option<Pick> {
        Pick::ALL.into_iter().find(|p| p.words() == words)
    }
}

/// Why the drive can't be written, in the page's two words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cant {
    Full,
    Denied,
    Other,
}

impl Cant {
    pub fn of(e: &StoreError) -> Cant {
        let io = match e {
            StoreError::Io(io) => Some(io),
            _ => None,
        };
        if let Some(io) = io {
            if io.kind() == std::io::ErrorKind::PermissionDenied {
                return Cant::Denied;
            }
            // ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL
            if matches!(io.raw_os_error(), Some(112 | 39)) {
                return Cant::Full;
            }
        }
        if let StoreError::Sqlite(e) = e {
            // The database's own words: no other crate is needed to read them.
            let said = e.to_string().to_lowercase();
            if said.contains("disk is full") {
                return Cant::Full;
            }
            if said.contains("readonly")
                || said.contains("read-only")
                || said.contains("permission")
                || said.contains("unable to open")
            {
                return Cant::Denied;
            }
        }
        Cant::Other
    }
}

/// How the layer's database is, as last read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Ok,
    /// Written by a newer Hideout, and it says this build may not read it (or it can't be shown
    /// at all): not opened, not changed.
    Newer,
    /// (#2151 item 5) Written by a newer Hideout that allows older ones to read it: the
    /// conversations are listed and opened to read, and nothing in the file is ever written.
    ReadOnly,
    /// (#2151 item 5) Written by a newer Hideout and can't be read right now (another program has
    /// it open): nothing is shown, and nothing was changed.
    NewerUnreadable,
    /// Couldn't be read now.
    Broken,
}

/// How an unfinished reply ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// The connection closed, or the model stopped for a reason that makes no reply.
    Off,
    /// Nothing came for this many seconds.
    Silence(u64),
    /// The user pressed Stop.
    Stopped,
    /// Hideout closed (or the page was left) before it finished: what a reopened page can say.
    Restart,
}

/// How the last unfinished turn ended, kept with the conversation so a reopened page tells a
/// stop, a cut and a failure from a Hideout that closed in the middle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saved {
    Cut(Cut),
    /// No word came: the request failed, for this reason.
    Failed(Fail),
}

/// Why a request failed, as far as a reopened page needs to say it (the rest read as Offline).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    Offline,
    Overloaded,
    Gaming,
    Reserved(bool),
    Busy,
    Problem,
    /// (L3e e2) The model's window can't hold the conversation: no Retry.
    TooLong,
    /// A kind whose words name something (a model, a server, the other conversation's model):
    /// kept with those names, so the reopened line says the same as the one before the restart.
    Named(Failure),
}

/// Separates the parts of a named failure inside one kept word. Never part of a kept name.
const PART: char = '\u{1d}';
/// Longest name kept in a failure or a reply label.
const NAME_KEPT: usize = 120;

/// A name as kept: no separator of ours inside it, and bounded.
fn clean(name: &str) -> String {
    name.chars()
        .map(|c| {
            if matches!(c, '\u{1d}' | '\u{1e}' | '\u{1f}') {
                ' '
            } else {
                c
            }
        })
        .take(NAME_KEPT)
        .collect()
}

impl Fail {
    pub fn of(f: &Failure) -> Fail {
        match f {
            Failure::Overloaded => Fail::Overloaded,
            Failure::Gaming => Fail::Gaming,
            Failure::GpuReserved { during_reply } => Fail::Reserved(*during_reply),
            Failure::GpuBusy => Fail::Busy,
            Failure::StartProblem => Fail::Problem,
            Failure::ContextFull => Fail::TooLong,
            Failure::OtherModelBusy { .. }
            | Failure::ServerMissing { .. }
            | Failure::ServerDown { .. }
            | Failure::ToolMissing { .. }
            | Failure::ModelMissing { .. }
            | Failure::LoadFailed { .. }
            | Failure::LoadTimedOut { .. }
            | Failure::ReadyCheck => Fail::Named(f.clone()),
            _ => Fail::Offline,
        }
    }

    pub fn failure(&self) -> Failure {
        match self {
            Fail::Offline => Failure::Offline,
            Fail::Overloaded => Failure::Overloaded,
            Fail::Gaming => Failure::Gaming,
            Fail::Reserved(during_reply) => Failure::GpuReserved {
                during_reply: *during_reply,
            },
            Fail::Busy => Failure::GpuBusy,
            Fail::Problem => Failure::StartProblem,
            Fail::TooLong => Failure::ContextFull,
            Fail::Named(f) => f.clone(),
        }
    }

    fn word(&self) -> String {
        let parts: Vec<String> = match self {
            Fail::Offline => vec!["offline".into()],
            Fail::Overloaded => vec!["overloaded".into()],
            Fail::Gaming => vec!["gaming".into()],
            Fail::Reserved(true) => vec!["reserved-during".into()],
            Fail::Reserved(false) => vec!["reserved".into()],
            Fail::Busy => vec!["busy".into()],
            Fail::Problem => vec!["problem".into()],
            Fail::TooLong => vec!["too-long".into()],
            Fail::Named(f) => match f {
                Failure::OtherModelBusy { busy, wanted } => {
                    vec!["busy-with".into(), clean(busy), clean(wanted)]
                }
                Failure::ServerMissing { server } => vec!["no-server".into(), clean(server)],
                Failure::ServerDown { server } => vec!["server-down".into(), clean(server)],
                Failure::ToolMissing { server } => vec!["no-tool".into(), clean(server)],
                Failure::ModelMissing { model, server } => {
                    vec!["no-model".into(), clean(model), clean(server)]
                }
                Failure::LoadFailed { model, server } => {
                    vec!["load-failed".into(), clean(model), clean(server)]
                }
                Failure::LoadTimedOut {
                    model,
                    server,
                    limit_s,
                } => vec![
                    "load-slow".into(),
                    clean(model),
                    clean(server),
                    limit_s.to_string(),
                ],
                Failure::ReadyCheck => vec!["ready-check".into()],
                _ => vec!["offline".into()],
            },
        };
        parts.join(&PART.to_string())
    }

    fn parse(w: &str) -> Fail {
        let parts: Vec<&str> = w.split(PART).collect();
        let s = |i: usize| parts[i].to_string();
        match (parts[0], parts.len()) {
            ("overloaded", 1) => Fail::Overloaded,
            ("gaming", 1) => Fail::Gaming,
            ("reserved-during", 1) => Fail::Reserved(true),
            ("reserved", 1) => Fail::Reserved(false),
            ("busy", 1) => Fail::Busy,
            ("problem", 1) => Fail::Problem,
            ("too-long", 1) => Fail::TooLong,
            ("busy-with", 3) => Fail::Named(Failure::OtherModelBusy {
                busy: s(1),
                wanted: s(2),
            }),
            ("no-server", 2) => Fail::Named(Failure::ServerMissing { server: s(1) }),
            ("server-down", 2) => Fail::Named(Failure::ServerDown { server: s(1) }),
            ("no-tool", 2) => Fail::Named(Failure::ToolMissing { server: s(1) }),
            ("no-model", 3) => Fail::Named(Failure::ModelMissing {
                model: s(1),
                server: s(2),
            }),
            ("load-failed", 3) => Fail::Named(Failure::LoadFailed {
                model: s(1),
                server: s(2),
            }),
            ("load-slow", 4) => match parts[3].parse() {
                Ok(limit_s) => Fail::Named(Failure::LoadTimedOut {
                    model: s(1),
                    server: s(2),
                    limit_s,
                }),
                Err(_) => Fail::Offline,
            },
            ("ready-check", 1) => Fail::Named(Failure::ReadyCheck),
            // Anything else (offline, or a word a later build wrote) reads as Offline.
            _ => Fail::Offline,
        }
    }
}

/// What a conversation keeps besides its messages, in the one text column the layer has for it
/// (the model pin): the model that answered first, the role it runs on, how its last unfinished
/// turn ended, and the model that gave each reply that differs from the first. Fields are
/// separated by U+001F (the replies inside the last one by U+001E); an older or odd value reads
/// as far as it can, and an older build ignores the field it doesn't know.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pin {
    pub model: String,
    pub role: Option<String>,
    pub end: Option<(NodeId, Saved)>,
    /// Replies labelled with another model than `model`, by node.
    pub replies: BTreeMap<NodeId, String>,
    /// (L3e e2) A copy: how many of its first nodes were copied in (history, never open and
    /// never incomplete). None: not a copy, or one made before this was kept.
    pub imported: Option<u64>,
}

impl Pin {
    const SEP: char = '\u{1f}';
    const REPLY_SEP: char = '\u{1e}';

    pub fn encode(&self) -> String {
        let end = self.end.as_ref().map_or(String::new(), |(n, s)| {
            let what = match s {
                Saved::Failed(f) => format!("failed:{}", f.word()),
                Saved::Cut(Cut::Off) => "off".to_string(),
                Saved::Cut(Cut::Silence(n)) => format!("silence:{n}"),
                Saved::Cut(Cut::Stopped) => "stopped".to_string(),
                // Never kept: it is what no end at all reads as.
                Saved::Cut(Cut::Restart) => return String::new(),
            };
            format!("{n}:{what}")
        });
        let replies = self
            .replies
            .iter()
            .map(|(n, m)| format!("{n}={}", clean(m)))
            .collect::<Vec<_>>()
            .join(&Self::REPLY_SEP.to_string());
        let mut out = format!(
            "{}{}{}{}{}",
            self.model,
            Self::SEP,
            self.role.as_deref().unwrap_or_default(),
            Self::SEP,
            end
        );
        if !replies.is_empty() || self.imported.is_some() {
            out.push(Self::SEP);
            out.push_str(&replies);
        }
        if let Some(n) = self.imported {
            out.push(Self::SEP);
            out.push_str(&n.to_string());
        }
        out
    }

    pub fn parse(text: &str) -> Pin {
        let mut it = text.split(Self::SEP);
        let model = it.next().unwrap_or_default().to_string();
        let role = it.next().filter(|r| !r.is_empty()).map(str::to_string);
        let end = it.next().and_then(|e| {
            let (n, what) = e.split_once(':')?;
            let n = n.parse::<NodeId>().ok()?;
            let saved = match what {
                // A value from before the reason was kept is just "failed".
                "failed" => Saved::Failed(Fail::Offline),
                w if w.starts_with("failed:") => Saved::Failed(Fail::parse(&w[7..])),
                "off" => Saved::Cut(Cut::Off),
                "stopped" => Saved::Cut(Cut::Stopped),
                w => Saved::Cut(Cut::Silence(w.strip_prefix("silence:")?.parse().ok()?)),
            };
            Some((n, saved))
        });
        let replies = it
            .next()
            .unwrap_or_default()
            .split(Self::REPLY_SEP)
            .filter_map(|e| {
                let (n, m) = e.split_once('=')?;
                Some((n.parse::<NodeId>().ok()?, m.to_string()))
            })
            .collect();
        let imported = it.next().and_then(|n| n.parse::<u64>().ok());
        Pin {
            model,
            role,
            end,
            replies,
            imported,
        }
    }
}

/// A reply being streamed.
#[derive(Debug)]
pub struct Run {
    pub gen: u64,
    pub stop: Arc<AtomicBool>,
    pub partial: String,
    /// What the start says now ("Waking the model…"), until the first word.
    pub step: Option<String>,
    /// Set when a hold (Gaming mode, the reservation) ended it, not the user.
    pub held: bool,
}

/// One chat-only conversation.
#[derive(Debug)]
pub struct Chat {
    pub id: String,
    pub folder: String,
    pub title: String,
    /// The model's own name: the replies are labelled with it.
    pub model: String,
    pub created: u64,
    pub last_active: u64,
    /// The local role it runs on (kept with the conversation).
    pub role: Option<String>,
    /// The model that answered first: what the conversation keeps (its pin).
    pub pinned: String,
    /// The model that gave each reply, as it was when it did (earlier ones are never relabelled).
    pub reply_models: BTreeMap<NodeId, String>,
    /// How the last unfinished turn ended, as kept.
    pub end: Option<(NodeId, Saved)>,
    convo: Option<Convo>,
    /// (#2151 item 5) A conversation read from a file a newer Hideout saved: it has no record to
    /// append to (`convo` is None), so nothing can be written through it.
    ro: Option<ReadOnlyConversation>,
    pub run: Option<Run>,
    /// The last request failed before a word came: Retry sends it again.
    pub failed: Option<Failure>,
    /// How the last reply was cut, this run.
    pub cut: Option<Cut>,
    /// Saving stopped working for this conversation (what is kept stays).
    pub off: Option<Cant>,
    /// The size of the model's window and the last reply's reading.
    pub window: Option<u64>,
    pub reading: Option<u64>,
    /// A reading was asked for and the last reply gave none.
    pub no_reading: bool,
    /// (#2123) The server read only the first part of the last message (its own count of what
    /// it read was far below what was sent): the reply is kept and the page says so. This run
    /// only; a new message or a Retry clears it.
    pub cut_input: bool,
    /// The last Saving refusal (long form) or result, announced once.
    pub said: Option<(String, bool)>,
    /// The title of the first message is kept in the layer.
    titled: bool,
    /// (L3e) It is a copy of a legacy conversation.
    pub copy: Option<CopyOf>,
    /// (L3e e2) A copy: how many of its first nodes were copied in. They are history: a copied
    /// reply is never "incomplete" and a copied message is never an open turn.
    imported: u64,
    /// The count the pin holds, as read and as written back: never replaced by None once known
    /// (a copy made before e2 gets it at its first message here).
    count_kept: Option<u64>,
    /// The failure happened in this run of Hideout (it is announced; one read back is not).
    pub failed_now: bool,
}

/// What a copy knows of its original: the original's id (the link, kept with the copy and never
/// in the original's list file), when it was copied, and how many parts couldn't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyOf {
    pub legacy_id: String,
    /// Unix seconds.
    pub at: i64,
    pub gaps: u32,
}

impl Chat {
    /// (#2151 item 5) A conversation as a newer file holds it, to be read and nothing more.
    fn read_only_of(
        meta: &ConvMeta,
        ro: ReadOnlyConversation,
        link: Option<&hideout_converse::import::Link>,
    ) -> Chat {
        let pin = Pin::parse(meta.model.as_deref().unwrap_or_default());
        let reply_models: BTreeMap<NodeId, String> = ro
            .graph()
            .nodes()
            .iter()
            .filter(|n| n.role == Role::Assistant)
            .map(|n| {
                let m = pin.replies.get(&n.id).unwrap_or(&pin.model);
                (n.id, m.clone())
            })
            .collect();
        let imported = match (link.is_some(), pin.imported) {
            (false, _) => 0,
            (true, Some(n)) => n,
            (true, None) => ro.graph().len() as u64,
        };
        Chat {
            id: meta.id.clone(),
            folder: meta.folder.clone().unwrap_or_default(),
            title: meta.title.clone(),
            model: pin.model.clone(),
            created: meta.created_at.max(0) as u64 * 1000,
            last_active: meta.updated_at.max(0) as u64 * 1000,
            role: pin.role.clone(),
            pinned: pin.model.clone(),
            reply_models,
            end: pin.end,
            convo: None,
            ro: Some(ro),
            run: None,
            failed: None,
            cut: None,
            off: None,
            window: None,
            reading: None,
            no_reading: false,
            cut_input: false,
            said: None,
            titled: true,
            copy: link.map(|l| CopyOf {
                legacy_id: l.legacy_id.clone(),
                at: l.at,
                gaps: l.gaps,
            }),
            imported,
            count_kept: pin.imported,
            failed_now: false,
        }
    }

    fn convo(&self) -> &Convo {
        self.convo.as_ref().expect("a chat always holds its record")
    }

    pub fn graph(&self) -> &Graph {
        match &self.ro {
            Some(r) => r.graph(),
            None => self.convo().graph(),
        }
    }

    /// (#2151 item 5) Whether it was read from a file a newer Hideout saved: it can be read here
    /// and nothing more.
    pub fn read_only(&self) -> bool {
        self.ro.is_some()
    }

    /// (#2151 item 5) How a read-only conversation's last turn was cut, as the file kept it (a
    /// turn that was open with nothing kept says nothing here: sent records are not read). The
    /// cut belongs to the last message of the user's on the page.
    pub fn read_cut(&self) -> Option<Cut> {
        self.ro.as_ref()?;
        let (n, Saved::Cut(cut)) = self.end.as_ref()? else {
            return None;
        };
        let g = self.graph();
        let last = self
            .path()
            .into_iter()
            .rev()
            .find(|id| g.get(*id).is_some_and(|x| x.role == Role::User))?;
        (*n == last).then_some(*cut)
    }

    /// The unknown-outcome guard's records (#2117, L4), as the store kept them: open, stopped
    /// and cleared guards. Inert data: reading it starts nothing, and nothing in a chat-only
    /// conversation (no tools until L8) writes it yet; the legacy import (L3e) will.
    pub fn guards(&self) -> &hideout_converse::guard::GuardLog {
        match &self.ro {
            // Not read from a newer file: an empty log that nothing opens or clears.
            Some(_) => {
                static NONE: std::sync::OnceLock<hideout_converse::guard::GuardLog> =
                    std::sync::OnceLock::new();
                NONE.get_or_init(Default::default)
            }
            None => self.convo().guards(),
        }
    }

    /// How it is saved. None: the stored way can't be read (kept as it is).
    pub fn pick(&self) -> Option<Pick> {
        let scope = match &self.ro {
            Some(r) => r.scope(),
            None => self.convo().scope(),
        };
        match scope {
            ResolvedScope::Known(s) => Some(Pick::of(*s)),
            ResolvedScope::Unresolved(_) => None,
        }
    }

    /// Whether it is kept on the drive (Private and unreadable ones are not).
    pub fn stored(&self) -> bool {
        self.ro.is_some() || self.convo().is_durable()
    }

    /// Saving stopped working for it, and why (an unsaved Saved or History only conversation).
    pub fn saving_off(&self) -> Option<Cant> {
        self.off.or_else(|| {
            (self.pick().is_some_and(|p| p != Pick::Private) && !self.stored())
                .then_some(Cant::Other)
        })
    }

    /// The name a reply is labelled with: the model that gave it.
    pub fn reply_model(&self, node: NodeId) -> &str {
        self.reply_models
            .get(&node)
            .map_or(self.pinned.as_str(), String::as_str)
    }

    pub fn is_private(&self) -> bool {
        self.pick() == Some(Pick::Private)
    }

    /// Whether anything was said in it yet.
    pub fn started(&self) -> bool {
        !self.graph().is_empty()
    }

    pub fn running(&self) -> bool {
        self.run.is_some()
    }

    /// The nodes of the conversation as the page draws them: from the first message, each time
    /// to the newest child.
    pub fn path(&self) -> Vec<NodeId> {
        let g = self.graph();
        let mut out = Vec::new();
        let mut at = g.nodes().iter().find(|n| n.parent.is_none()).map(|n| n.id);
        while let Some(id) = at {
            out.push(id);
            at = g.children(id).last().copied();
        }
        out
    }

    /// Whether the model finished the reply to user message `user`.
    pub fn confirmed(&self, user: NodeId) -> bool {
        if self.ro.is_some() {
            // Sent records are not read from a newer file: nothing is "confirmed" or "unfinished".
            return false;
        }
        self.convo()
            .sent()
            .iter()
            .any(|r| r.turn == user && r.delivery == Delivery::ProviderConfirmed)
    }

    fn sent_for(&self, user: NodeId) -> Option<&hideout_converse::convo::SentRecord> {
        if self.ro.is_some() {
            return None;
        }
        self.convo().sent().iter().find(|r| r.turn == user)
    }

    /// A reply node that did not finish: its message was not confirmed.
    pub fn incomplete_reply(&self, node: NodeId) -> bool {
        let g = self.graph();
        let Some(n) = g.get(node) else { return false };
        self.ro.is_none()
            && !self.is_history(node)
            && n.role == Role::Assistant
            && n.parent.is_some_and(|p| !self.confirmed(p))
    }

    /// (#2167) A read-only page whose last message is a reply that the newer file never marks as
    /// ended: its user message was sent and has no `provider_confirmed` record. The reply may
    /// still be written by a newer Hideout, or it was cut with no end saved. None for a finished
    /// reply, for a turn whose end is kept (cut or failed), for a message with no sent record (copied history, or nothing known), for a page
    /// that ends on the user's message, and for anything not read-only.
    pub fn unended_reply(&self) -> Option<NodeId> {
        let ro = self.ro.as_ref()?;
        let g = ro.graph();
        let last = *self.path().last()?;
        let n = g.get(last)?;
        let user = n.parent?;
        let user_is_user = g.get(user).is_some_and(|u| u.role == Role::User);
        // An end kept for this message (cut, or failed with a partial kept) is a terminal state
        // with no newer writer needed: nothing is "still being written".
        if matches!(&self.end, Some((u, _)) if *u == user) {
            return None;
        }
        (n.role == Role::Assistant
            && user_is_user
            && !self.is_history(last)
            && ro.unconfirmed_turns()?.contains(&user))
        .then_some(last)
    }

    /// (L3e e2) Whether `node` was copied in from the original: history, not something this
    /// conversation said.
    pub fn is_history(&self, node: NodeId) -> bool {
        self.copy.is_some() && node < self.imported
    }

    /// (L3e e2) Whether a message was sent in this conversation (not copied into it).
    pub fn said_here(&self) -> bool {
        self.graph()
            .nodes()
            .iter()
            .any(|n| n.role == Role::User && !self.is_history(n.id))
    }

    /// Whether a reply of this conversation (not a copied one) finished.
    pub fn answered_here(&self) -> bool {
        self.graph().nodes().iter().any(|n| {
            n.role == Role::Assistant && !self.is_history(n.id) && !self.incomplete_reply(n.id)
        })
    }

    /// The last message of the path is the user's with no finished reply and nothing running:
    /// what Retry sends again.
    pub fn open_turn(&self) -> Option<NodeId> {
        if self.running() {
            return None;
        }
        let path = self.path();
        let g = self.graph();
        // The user's message that has no complete reply as its last child.
        let user = path.iter().rev().copied().find(|id| {
            g.get(*id)
                .is_some_and(|n| n.role == Role::User && self.sent_for(*id).is_some())
        })?;
        // A copied message is history: Hideout closing during it is a note there, not a turn
        // to ask again.
        (!self.confirmed(user) && !self.is_history(user)).then_some(user)
    }

    /// What the next request sends: the path to `leaf`, without any unfinished reply and without
    /// the steps, notes, answers and marks a copy holds (those are never sent).
    fn refs_to(&self, leaf: NodeId) -> Result<Vec<NodeId>, StoreError> {
        let refs = openai::refs_for_leaf(self.graph(), leaf)
            .map_err(|e| StoreError::Corrupt(e.to_string()))?;
        let g = self.graph();
        Ok(refs
            .into_iter()
            .filter(|n| !self.incomplete_reply(*n))
            .filter(|n| g.get(*n).is_some_and(|x| x.role != Role::Tool))
            .collect())
    }

    /// The window and the reading the meter shows, as numbers.
    pub fn context(&self) -> Context {
        match (self.reading.filter(|u| *u > 0), self.window) {
            (Some(used), size) => Context::Used { used, size },
            (None, _) if self.no_reading => Context::NoReading,
            (None, _) => {
                // A copied reply is no reading and no reply made here.
                if self.answered_here() {
                    Context::NoReading
                } else {
                    Context::NotYet
                }
            }
        }
    }
}

/// What the Active context meter says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Context {
    NotYet,
    NoReading,
    Used { used: u64, size: Option<u64> },
}

/// The refusal of a press, in the page's long and short words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub short: &'static str,
    pub long: &'static str,
}

/// The one request a reply is: everything the thread needs, owned.
pub struct Job {
    pub id: String,
    pub gen: u64,
    pub graph: Graph,
    pub refs: Vec<NodeId>,
    /// (L3e e2) A copy: the request says where it came from, and joins same-role neighbours.
    pub copy: bool,
    pub setup: Arc<Setup>,
    pub warm: Option<Warm>,
    pub memory: Memory,
    pub role: Option<String>,
    pub reserved: bool,
    pub stop: Arc<AtomicBool>,
    pub limits: StreamLimits,
}

/// What a request's thread tells the app's loop.
#[derive(Debug)]
pub enum Say {
    /// A step of getting the model ready, in words.
    Step(String),
    /// The model is ready: its name, the window it has (None: not known), the quiet note.
    Prepared {
        model: String,
        window: Option<u64>,
        note: Option<String>,
        short: Option<String>,
    },
    /// Text of the reply, in order.
    Text(String),
    /// The request ended.
    Ended(Ended),
}

#[derive(Debug)]
pub enum Ended {
    /// The model said why it stopped.
    Complete {
        text: String,
        used: Option<u64>,
        /// (#2123) The server's count of what it read is far below what was sent.
        cut_input: bool,
    },
    /// The reply stopped before that. `partial` is what came.
    Cut { partial: String, cut: Cut },
    /// Stop was pressed (or a hold ended it). `partial` is what came.
    Stopped { partial: String },
    /// No word came: the request failed.
    Failed(Failure),
}

/// What the app's loop does with a request's end, as the chat's state changes.
pub type Tx = Sender<Input>;

/// (#2123) The most bytes of ordinary text that one unit of the model's count can hold.
/// Everyday text is about 4 bytes to a unit, code and other scripts fewer; 6 leaves room for
/// text that reads unusually long words.
const MOST_BYTES_PER_UNIT: u64 = 6;
/// (#2123) Under this many collapsed bytes no comparison is made: a short message says little.
const LEAST_BYTES_COMPARED: usize = 2000;

/// (#2123) The bytes of `text` with each run of whitespace, and each run of one repeated
/// character, counted as one character: what a tokenizer can't squeeze further, so it doesn't
/// depend on indentation, rules of dashes or the like.
pub fn collapsed_bytes(text: &str) -> usize {
    let mut n = 0;
    let mut prev: Option<char> = None;
    for c in text.chars() {
        let same = prev.is_some_and(|p| p == c || (p.is_whitespace() && c.is_whitespace()));
        if !same {
            n += c.len_utf8();
        }
        prev = Some(c);
    }
    n
}

/// (#2123) The fewest units the model can count in `text`.
pub fn floor_tokens(text: &str) -> u64 {
    collapsed_bytes(text) as u64 / MOST_BYTES_PER_UNIT
}

/// (#2123) Whether the server's count of what it read (`prompt_tokens`) is below the fewest it
/// could have counted in the last message alone (`last`, its raw text): it read only the first
/// part. Only that message is measured, never the history (a cache, reasoning stripped from
/// earlier replies or escapes in the request can't change it). A missing or zero count is never
/// a cut, and neither is a short message.
pub fn read_only_a_part(prompt_tokens: u64, last: &str) -> bool {
    prompt_tokens > 0
        && collapsed_bytes(last) >= LEAST_BYTES_COMPARED
        && prompt_tokens < floor_tokens(last)
}

/// (#2123) The text of the last message the user wrote in what is sent.
fn last_message(job: &Job) -> &str {
    job.refs
        .iter()
        .rev()
        .filter_map(|id| job.graph.get(*id))
        .find(|n| n.role == Role::User)
        .map_or("", |n| n.text.as_str())
}

/// (#2123) The window the meter shows and the size the model is loaded with, for one send. The
/// meter's window is never above what the conversation asked; the loaded size is the server's
/// fresh reading of the instance the request goes to, else the start's own.
fn windows_of(
    p: &crate::route_local::Prepared,
    memory: Memory,
    fresh: Option<u64>,
) -> (Option<u64>, Option<u64>) {
    let start = p.context_known.then_some(p.context);
    let load = p.context_known.then_some(p.load);
    match fresh {
        Some(f) => (Some(f.min(p.asks(memory))), Some(f)),
        None => (start, load),
    }
}

fn used_of(u: &openai::Usage) -> Option<u64> {
    match (u.total_tokens, u.prompt_tokens, u.completion_tokens) {
        (Some(t), _, _) => Some(t),
        (None, Some(p), Some(c)) => Some(p + c),
        _ => None,
    }
}

/// Whether a model server's error says the request was over the model's window. `status` is the
/// HTTP status of an error answer (only 400, 413 and 422 can say it) or None for an error object
/// inside a stream that had begun. Read from the words the servers of this PC use (LM Studio:
/// "Context size has been exceeded"; llama.cpp: "the request exceeds the available context
/// size"; the OpenAI shape: "maximum context length"). A mention is not enough: an error about a
/// context length that was asked for at load, or a plain bad request, is not "too long".
pub fn says_too_long(status: Option<u16>, message: &str) -> bool {
    if !matches!(status, None | Some(400 | 413 | 422)) {
        return false;
    }
    let m = message.to_lowercase();
    if m.contains("requested context length") || m.contains("failed to load") {
        return false;
    }
    const SAYS: [&str; 7] = [
        "exceeds the context",
        "exceeds the available context",
        "maximum context length",
        "context length exceeded",
        "context size has been exceeded",
        "exceed_context",
        "too many tokens",
    ];
    if SAYS.iter().any(|k| m.contains(k)) {
        return true;
    }
    let about = ["context window", "context size", "context length", "n_ctx"]
        .iter()
        .any(|k| m.contains(k));
    let over = [
        "exceed",
        "greater than",
        "too long",
        "too large",
        "overflow",
    ]
    .iter()
    .any(|k| m.contains(k));
    about && over
}

fn failure_of(e: &StreamError) -> Failure {
    use openai::AdapterError as A;
    match e {
        StreamError::Server(A::Server {
            status: Some(429 | 503),
            ..
        }) => Failure::Overloaded,
        // (L3e e2) The server says the conversation doesn't fit the model's window: asking
        // again can't help.
        StreamError::Server(A::Server {
            status: Some(st @ (400 | 413 | 422)),
            message,
        }) if says_too_long(Some(*st), message) => Failure::ContextFull,
        // (L3e e2) A request over the size the app sends is a conversation too long to send: a
        // copy can hold more than a request may.
        StreamError::Refused(A::TooLarge(_)) => Failure::ContextFull,
        _ => Failure::Offline,
    }
}

/// Runs one request on its own thread: the route is made ready as a start does (Gaming mode, the
/// GPU lock, the model's load), then one streamed chat request goes to the model on this PC. Every
/// word comes back on `tx` as [`Input::Layer`]. No helper program is involved.
pub fn start(job: Job, tx: Tx) {
    let (id, gen) = (job.id.clone(), job.gen);
    let spawned = std::thread::Builder::new()
        .name("workbench-chat".into())
        .spawn({
            let tx = tx.clone();
            let (id, gen) = (id.clone(), gen);
            move || {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&job, &tx)));
                if r.is_err() {
                    let _ = tx.send(Input::Layer {
                        id,
                        gen,
                        say: Say::Ended(Ended::Failed(Failure::StartProblem)),
                    });
                }
            }
        });
    if spawned.is_err() {
        let _ = tx.send(Input::Layer {
            id,
            gen,
            say: Say::Ended(Ended::Failed(Failure::StartProblem)),
        });
    }
}

fn run(job: &Job, tx: &Tx) {
    let say = |s: Say| {
        let _ = tx.send(Input::Layer {
            id: job.id.clone(),
            gen: job.gen,
            say: s,
        });
    };
    let end = |e: Ended| say(Say::Ended(e));
    let stopped = || job.stop.load(Ordering::SeqCst);
    let setup = &job.setup;
    let step = |s: crate::route_local::Step| say(Say::Step(step_words(&s)));
    let prepared = match &job.warm {
        Some(warm) => warm.for_turn_for(
            warm.turn_limit(),
            Some(&job.id),
            job.memory,
            &job.stop,
            &mut |s| step(s),
            job.role.as_deref(),
        ),
        None => setup.route().prepare_role(
            &*setup.machine,
            job.reserved,
            &job.stop,
            &mut |s| step(s),
            job.memory,
            None,
            job.role.as_deref(),
            None,
        ),
    };
    let prepared = match prepared {
        Ok(p) => p,
        Err(NotPrepared::Refused(f)) => return end(Ended::Failed(f)),
        Err(NotPrepared::Stopped) => {
            return end(Ended::Stopped {
                partial: String::new(),
            })
        }
    };
    // Gaming mode may have begun while the model loaded: the model is not used.
    if setup.machine.gaming() {
        return end(Ended::Failed(Failure::Gaming));
    }
    // (#2123) A warm start's numbers are older than this message: the size the model is loaded
    // with is read once more (another program may have loaded it again, smaller). No reading
    // keeps what the start had, and is never "fits" or 0.
    let fresh = job
        .warm
        .as_ref()
        .and_then(|w| w.loaded_context_now(&prepared.model, &prepared.api_id));
    let (window, loaded) = windows_of(&prepared, job.memory, fresh);
    say(Say::Prepared {
        model: prepared.model.clone(),
        window,
        note: prepared.note.clone(),
        short: prepared
            .short
            .as_ref()
            .map(crate::route_local::ladder::short_words),
    });
    if stopped() {
        return end(Ended::Stopped {
            partial: String::new(),
        });
    }
    let opts = openai::RequestOptions::new(prepared.api_id.clone());
    let built = if job.copy {
        openai::request_joined(
            &job.graph,
            &job.refs,
            &opts,
            Some(crate::layer_page::words::COPY_MODEL_LINE),
        )
    } else {
        openai::request_from_refs(&job.graph, &job.refs, &opts)
    };
    let body = match built {
        Ok(b) => b,
        Err(_) => return end(Ended::Failed(Failure::StartProblem)),
    };
    // (#2123) The last message alone can't fit what the model is loaded with: nothing is sent,
    // in the words of a server that said so. Measured on its raw text, whitespace and repeats
    // collapsed, so history (with reasoning left in it) never decides; a floor, never above the
    // real size. An unknown size never refuses.
    let newest = last_message(job);
    if loaded.is_some_and(|w| floor_tokens(newest) > w) {
        return end(Ended::Failed(Failure::ContextFull));
    }
    let mut partial = String::new();
    let mut last = Instant::now();
    let result = http::post_chat_stream(
        &prepared.address,
        &body,
        job.limits,
        |ev| {
            last = Instant::now();
            if let StreamEvent::Delta(t) = ev {
                partial.push_str(t);
                say(Say::Text(t.clone()));
            }
        },
        &|| !stopped(),
    );
    match result {
        Err(e) => end(Ended::Failed(failure_of(&e))),
        Ok(None) => end(Ended::Stopped { partial }),
        Ok(Some(Turn::Complete { text, usage, .. })) => end(Ended::Complete {
            text,
            used: usage.as_ref().and_then(used_of),
            cut_input: usage
                .as_ref()
                .and_then(|u| u.prompt_tokens)
                .is_some_and(|p| read_only_a_part(p, newest)),
        }),
        Ok(Some(Turn::Incomplete { partial: p, why })) => {
            let silent = matches!(why, Incomplete::Disconnected)
                && last.elapsed() + Duration::from_secs(1) >= job.limits.idle;
            let cut = if silent {
                Cut::Silence(job.limits.idle.as_secs())
            } else {
                Cut::Off
            };
            let in_stream = match &why {
                Incomplete::Failed(openai::AdapterError::Server { message, .. }) => {
                    says_too_long(None, message)
                }
                _ => false,
            };
            if p.is_empty() && partial.is_empty() && in_stream {
                // (L3e e2) The model's server began to answer and said, in the stream, that the
                // conversation doesn't fit its window: nothing came, and asking again can't help.
                end(Ended::Failed(Failure::ContextFull))
            } else if p.is_empty() && partial.is_empty() {
                // Nothing came at all: the request failed, as a refused connection does.
                end(Ended::Failed(Failure::Offline))
            } else {
                end(Ended::Cut {
                    partial: if p.is_empty() { partial } else { p },
                    cut,
                })
            }
        }
    }
}

/// The layer: the recorder, the conversations in memory, and the clean-ups still owed.
pub struct Layer {
    dir: PathBuf,
    rec: Recorder,
    chats: BTreeMap<String, Chat>,
    /// Stored conversations (the list), newest change first.
    metas: Vec<ConvMeta>,
    health: Health,
    /// Deleted conversations whose purge failed: the title, why, and whether it was tried again.
    owed: Vec<Owed>,
    /// Purges running now (off the loop thread): not owed, and not found owed by a re-read.
    purging: std::collections::BTreeSet<String>,
    hook: Option<PurgeHook>,
    /// Tests: what a copy's write runs first, on its thread.
    copy_hook: Option<PurgeHook>,
    read: bool,
    gen: u64,
    /// Why the drive couldn't be written, until a new conversation saves again.
    drive: Option<Cant>,
    /// (L3e) The copies made: each original's id and its copy's.
    links: Vec<hideout_converse::import::Link>,
    /// (L3e) Owed copies whose tombstone couldn't be written: their retry writes it first.
    unmarked: std::collections::BTreeSet<String>,
    /// (#2151 item 5) Read-only: the deleted conversations a newer Hideout still owes a clean-up,
    /// and the conversations and copies the file holds that this build can't show.
    ro_owed: usize,
    ro_left_out: usize,
    /// Copies' links in the file that couldn't be read: such a copy shows as an ordinary one.
    ro_links_left_out: usize,
    /// (#2151 item 5) Read-only: the conversations whose page can't be shown, and why.
    ro_refused: BTreeMap<String, PageWhy>,
}

/// Why a read-only conversation's page can't be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageWhy {
    /// Parts of it this build can't show (a newer kind of message, a column it doesn't know).
    Parts,
    /// The file can't be read right now.
    Busy,
}

/// (#2151 item 5) What a file saved by a newer Hideout says beyond its conversations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NewerFacts {
    /// Conversations deleted in the newer Hideout whose saved messages are still in the file.
    pub owed: usize,
    /// Conversations in the file that this build can't show.
    pub left_out: usize,
    /// Copies whose link to their original can't be read: each is drawn as an ordinary one.
    pub links_left_out: usize,
}

/// A deleted conversation whose saved messages are still on this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owed {
    pub id: String,
    pub title: String,
    pub why: crate::delete::Why,
    pub again: bool,
}

/// The purge step of a delete (or of a Try again), owned, so it can run on its own thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Purge {
    dir: PathBuf,
    pub id: String,
    pub title: String,
    /// A Try again, not the delete's own purge.
    pub retry: bool,
    /// The tombstone is written first (a copy whose tombstone failed earlier).
    mark: bool,
    hook: Option<PurgeHook>,
}

/// A test seam for the purge: what runs first on the purge's thread. Never set in the app.
#[derive(Clone)]
pub struct PurgeHook(pub Arc<PurgeStep>);

/// What a purge hook runs: the conversation's id in, the failure to give out.
pub type PurgeStep = dyn Fn(&str) -> Result<(), StoreError> + Send + Sync;

impl std::fmt::Debug for PurgeHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PurgeHook")
    }
}

impl PartialEq for PurgeHook {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for PurgeHook {}

impl Purge {
    /// Runs the purge on a connection of its own (the loop's stays idle): the rows go, the freed
    /// pages are zeroed and the log is truncated. A purge that can't finish stays owed.
    pub fn run(&self) -> Result<(), StoreError> {
        if let Some(h) = &self.hook {
            (h.0)(&self.id)?;
        }
        // Opening a store makes the folder and the file: a purge never does (as `settle`).
        if !self.dir.join(DB_FILE).exists() {
            return Err(StoreError::NotTombstoned(self.id.clone()));
        }
        let store = hideout_converse::store::Store::open(&self.dir)?;
        if self.mark {
            store.tombstone(&self.id)?;
        }
        store.purge(&self.id)
    }
}

/// What the first step of a delete did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Begun {
    /// Gone: nothing was stored, so nothing is left to purge.
    Done(String),
    /// Out of the list; the purge is next.
    Purge(Purge),
    /// Nothing changed: the press can be made again.
    Failed,
    /// Not one of the layer's.
    Unknown,
}

/// What a delete did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Deleted {
    /// Gone: out of the list and purged.
    Done(String),
    /// Out of the list; the purge failed and is kept.
    Owed(Owed),
    /// Nothing changed: the press can be made again.
    Failed,
    /// Not one of the layer's.
    Unknown,
}

impl Layer {
    /// The layer under the Workbench's data folder. Nothing is read or made yet.
    pub fn new(data: &Path) -> Layer {
        let dir = data.join(DIR);
        Layer {
            rec: Recorder::new(&dir, true),
            dir,
            chats: BTreeMap::new(),
            metas: Vec::new(),
            health: Health::Ok,
            owed: Vec::new(),
            purging: Default::default(),
            hook: None,
            copy_hook: None,
            read: false,
            gen: 0,
            drive: None,
            links: Vec::new(),
            unmarked: Default::default(),
            ro_owed: 0,
            ro_left_out: 0,
            ro_links_left_out: 0,
            ro_refused: BTreeMap::new(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn db_exists(&self) -> bool {
        self.dir.join(DB_FILE).exists()
    }

    pub fn drive(&self) -> Option<Cant> {
        self.drive
    }

    pub fn health(&self) -> Health {
        self.health
    }

    /// Reads the list of stored conversations, once (and again after a change). Nothing is
    /// created when there is no database: a PC that never turned the switch on stays as it was.
    /// Reading is not capturing: it works after a write failed too. Purges still owed from an
    /// earlier run are found here and shown as owed.
    pub fn read(&mut self) {
        self.read = true;
        if !self.db_exists() {
            self.metas.clear();
            self.links.clear();
            return;
        }
        match self.rec.list_kept() {
            Ok(list) => {
                match self.rec.imports() {
                    Ok(links) => self.links = links,
                    Err(e) => {
                        // The links say which conversations are copies: unread, a copy would be
                        // drawn and used as a normal one. Held, as an unreadable list is.
                        log::warn!("workbench: the chat-only copies' links couldn't be read: {e}");
                        self.metas.clear();
                        self.links.clear();
                        self.health = Health::Broken;
                        return;
                    }
                }
                self.metas = list;
                // A copy that is owed a delete whose mark couldn't be written is not a copy.
                self.metas.retain(|m| !self.unmarked.contains(&m.id));
                self.links
                    .retain(|l| !self.unmarked.contains(&l.conversation_id));
                self.health = Health::Ok;
                if let Ok(ids) = self.rec.owed() {
                    for id in ids {
                        if !self.owed.iter().any(|o| o.id == id) && !self.purging.contains(&id) {
                            self.owed.push(Owed {
                                id,
                                title: crate::layer_page::words::OWED_TITLE.to_string(),
                                why: crate::delete::Why::Other,
                                again: false,
                            });
                        }
                    }
                }
            }
            Err(StoreError::NewerSchema { .. }) => self.read_newer(),
            Err(e) => {
                log::warn!("workbench: the chat-only conversations couldn't be read: {e}");
                // An open store means `Store::open` already read the version and it was ours
                // (or older): then this is only a failure, never "a newer Hideout's file".
                if !self.rec.store_open() {
                    // The version peek can fail on a held log before it can say "newer". The main
                    // file's own version row may still say so (versions only go up).
                    match Reader::new(&self.dir).main_file_state() {
                        MainFile::Newer => {
                            self.read_newer();
                            return;
                        }
                        // A lock-class failure, a log with data, and a main file that doesn't
                        // say "newer": the bump may be only in the log, so this is not known to
                        // be broken.
                        MainFile::LogHeld if hideout_converse::reader::lock_class(&e) => {
                            self.metas.clear();
                            self.links.clear();
                            self.health = Health::NewerUnreadable;
                            return;
                        }
                        _ => {}
                    }
                }
                self.metas.clear();
                self.links.clear();
                self.health = Health::Broken;
            }
        }
    }

    /// (#2151 item 5) The file was saved by a newer Hideout: read it with the read-only reader
    /// (it never writes, migrates, checkpoints or purges), when the file says older builds may.
    fn read_newer(&mut self) {
        self.metas.clear();
        self.links.clear();
        self.ro_owed = 0;
        self.ro_left_out = 0;
        self.ro_links_left_out = 0;
        let held = |e: &ReadError| {
            if e.saved_by_newer() {
                Health::Newer
            } else if matches!(e, ReadError::Unreadable(_)) {
                Health::NewerUnreadable
            } else {
                Health::Broken
            }
        };
        let reader = Reader::new(&self.dir);
        let access = match reader.access() {
            Ok(Some(a)) => a,
            Ok(None) => {
                self.health = Health::Broken;
                return;
            }
            Err(e) => {
                log::warn!("workbench: a newer chat-only file couldn't be read: {e}");
                self.health = held(&e);
                return;
            }
        };
        if !access.newer {
            self.health = Health::Broken;
            return;
        }
        // A floor above ours (or none), or a table this build can't read: saved by a newer
        // Hideout and not shown, as before.
        if access.refused || access.shape.is_some() {
            self.health = Health::Newer;
            return;
        }
        // One read transaction for all three: what is owed is never also listed, and a link never
        // names a copy that isn't there.
        let snap = match reader.snapshot() {
            Ok(Some(s)) => s,
            Ok(None) => {
                self.health = Health::Broken;
                return;
            }
            Err(e) => {
                log::warn!("workbench: a newer chat-only file couldn't be read: {e}");
                self.health = held(&e);
                return;
            }
        };
        self.ro_left_out = snap.list.left_out;
        self.ro_links_left_out = snap.links.left_out;
        self.ro_owed = snap.owed.len();
        self.metas = snap.list.rows.into_iter().map(|r| r.meta).collect();
        self.links = snap.links.links;
        self.health = Health::ReadOnly;
    }

    /// (#2151 item 5) The file is a newer Hideout's and is read here, never written.
    pub fn is_read_only(&self) -> bool {
        self.health == Health::ReadOnly
    }

    /// (#2151 item 5) What the newer file says beyond its conversations (Engines names it).
    pub fn newer_facts(&self) -> NewerFacts {
        NewerFacts {
            owed: self.ro_owed,
            left_out: self.ro_left_out,
            links_left_out: self.ro_links_left_out,
        }
    }

    /// (#2151 item 5) Why read-only conversation `id` has no page to show, when it has none.
    pub fn page_refused(&self, id: &str) -> Option<PageWhy> {
        self.ro_refused.get(id).copied()
    }

    /// (#2151 item 5) The copies' links can't be read now (the file is a newer Hideout's and
    /// refused or busy, or broken): an original may have a copy nobody can see.
    pub fn links_unread(&self) -> bool {
        matches!(
            self.health,
            Health::Newer | Health::NewerUnreadable | Health::Broken
        ) || (self.health == Health::ReadOnly && self.ro_links_left_out > 0)
    }

    /// (#2151 item 5) Reads a newer Hideout's file again (a page was opened). Only the answer
    /// "locked just now" leaves what was shown as it was: a lock that passes never takes a list
    /// away. Any other answer (still readable, refused now, broken, ours again) is adopted, with
    /// its health. Returns the ids of the open pages that are no longer listed (deleted, or the
    /// file can't be shown now): the caller closes their tabs.
    pub fn refresh_read_only(&mut self) -> Vec<String> {
        if !self.is_read_only() {
            return Vec::new();
        }
        let keep = (
            self.metas.clone(),
            self.links.clone(),
            self.ro_owed,
            self.ro_left_out,
            self.ro_links_left_out,
        );
        self.read();
        if self.health == Health::NewerUnreadable {
            (
                self.metas,
                self.links,
                self.ro_owed,
                self.ro_left_out,
                self.ro_links_left_out,
            ) = keep;
            self.health = Health::ReadOnly;
            return Vec::new();
        }
        // A page that was open for a conversation the file no longer lists is dropped, so a
        // conversation is never both listed and owed (rows() adds every open chat back).
        let listed: std::collections::BTreeSet<&str> =
            self.metas.iter().map(|m| m.id.as_str()).collect();
        let gone: Vec<String> = self
            .chats
            .iter()
            .filter(|(id, c)| {
                c.ro.is_some() && (self.health != Health::ReadOnly || !listed.contains(id.as_str()))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in &gone {
            self.chats.remove(id);
            self.ro_refused.remove(id);
        }
        gone
    }

    /// (#2151 item 5) A read-only page is read again when it is opened.
    pub fn reload(&mut self, id: &str) {
        if self.is_read_only() {
            self.chats.remove(id);
            self.ro_refused.remove(id);
        }
    }

    /// The list is read at the first use.
    pub fn ensure_read(&mut self) {
        if !self.read {
            self.read();
        }
    }

    pub fn has(&self, id: &str) -> bool {
        self.chats.contains_key(id) || self.metas.iter().any(|m| m.id == id)
    }

    /// The role conversation `id` runs on: its open record's, else the one kept in its pin.
    pub fn role_of(&self, id: &str) -> Option<String> {
        if let Some(c) = self.chats.get(id) {
            return c.role.clone();
        }
        let m = self.metas.iter().find(|m| m.id == id)?;
        Pin::parse(m.model.as_deref().unwrap_or_default()).role
    }

    pub fn owed(&self) -> &[Owed] {
        &self.owed
    }

    pub fn chat(&self, id: &str) -> Option<&Chat> {
        self.chats.get(id)
    }

    pub fn chat_mut(&mut self, id: &str) -> Option<&mut Chat> {
        self.chats.get_mut(id)
    }

    pub fn running(&self) -> impl Iterator<Item = &Chat> {
        self.chats.values().filter(|c| c.running())
    }

    /// Every conversation as a list row needs it: id, title, folder, model, activity (ms), kept.
    pub fn rows(&self) -> Vec<Row> {
        let mut out: Vec<Row> = Vec::new();
        for m in &self.metas {
            if let Some(c) = self.chats.get(&m.id) {
                out.push(Row::of(c));
            } else {
                out.push(Row {
                    id: m.id.clone(),
                    title: m.title.clone(),
                    folder: m.folder.clone().unwrap_or_default(),
                    last_active: m.updated_at.max(0) as u64 * 1000,
                    private: false,
                    copy: self.links.iter().any(|l| l.conversation_id == m.id),
                    read_only: self.is_read_only(),
                });
            }
        }
        for c in self.chats.values() {
            if !out.iter().any(|r| r.id == c.id) && c.started() {
                out.push(Row::of(c));
            }
        }
        out
    }

    /// Opens a stored conversation into memory.
    pub fn open(&mut self, id: &str) -> Result<&Chat, StoreError> {
        if self.is_read_only() {
            return self.open_read_only(id);
        }
        if !self.chats.contains_key(id) {
            let Some(meta) = self.metas.iter().find(|m| m.id == id).cloned() else {
                return Err(StoreError::Corrupt("no such conversation".into()));
            };
            let Some(convo) = self.rec.load_kept(id)? else {
                return Err(StoreError::Corrupt("no such conversation".into()));
            };
            let pin = Pin::parse(meta.model.as_deref().unwrap_or_default());
            // Each reply keeps the model that gave it; one with no mark is the first model's.
            let reply_models: BTreeMap<NodeId, String> = convo
                .graph()
                .nodes()
                .iter()
                .filter(|n| n.role == Role::Assistant)
                .map(|n| {
                    let m = pin.replies.get(&n.id).unwrap_or(&pin.model);
                    (n.id, m.clone())
                })
                .collect();
            let link = self.links.iter().find(|l| l.conversation_id == id);
            // A copy keeps how many nodes were copied in. One made before that was kept has had
            // no message sent in it (it was read-only), so every node it holds was copied.
            let imported = match (link.is_some(), pin.imported) {
                (false, _) => 0,
                (true, Some(n)) => n,
                (true, None) => convo.graph().len() as u64,
            };
            let mut chat = Chat {
                id: id.to_string(),
                folder: meta.folder.clone().unwrap_or_default(),
                title: meta.title.clone(),
                model: pin.model.clone(),
                created: meta.created_at.max(0) as u64 * 1000,
                last_active: meta.updated_at.max(0) as u64 * 1000,
                role: pin.role.clone(),
                pinned: pin.model.clone(),
                reply_models,
                end: pin.end,
                convo: Some(convo),
                ro: None,
                run: None,
                failed: None,
                cut: None,
                off: None,
                window: None,
                reading: None,
                no_reading: false,
                cut_input: false,
                said: None,
                titled: true,
                copy: link.map(|l| CopyOf {
                    legacy_id: l.legacy_id.clone(),
                    at: l.at,
                    gaps: l.gaps,
                }),
                imported,
                count_kept: pin.imported,
                failed_now: false,
            };
            // What ended the last turn is what was kept; only a turn with no end kept was open
            // when Hideout closed.
            if let Some(user) = chat.open_turn() {
                match chat.end.clone() {
                    Some((n, Saved::Cut(cut))) if n == user => chat.cut = Some(cut),
                    Some((n, Saved::Failed(f))) if n == user => {
                        chat.failed = Some(f.failure());
                    }
                    _ => chat.cut = Some(Cut::Restart),
                }
            }
            self.chats.insert(id.to_string(), chat);
        }
        Ok(&self.chats[id])
    }

    /// (#2151 item 5) Opens a conversation from a newer Hideout's file, to read. The reader has no
    /// way to write; the chat built from it holds no record.
    fn open_read_only(&mut self, id: &str) -> Result<&Chat, StoreError> {
        if !self.chats.contains_key(id) {
            let Some(meta) = self.metas.iter().find(|m| m.id == id).cloned() else {
                return Err(StoreError::Corrupt("no such conversation".into()));
            };
            match Reader::new(&self.dir).open(id) {
                Ok(Some(ro)) => {
                    self.ro_refused.remove(id);
                    let link = self.links.iter().find(|l| l.conversation_id == id).cloned();
                    self.chats
                        .insert(id.to_string(), Chat::read_only_of(&meta, ro, link.as_ref()));
                }
                Ok(None) => {
                    // Deleted (or never there) since the list was read: it is not shown again.
                    self.metas.retain(|m| m.id != id);
                    return Err(StoreError::Corrupt("no such conversation".into()));
                }
                Err(e) => {
                    log::warn!("workbench: a newer chat-only conversation can't be shown: {e}");
                    // Only what is in the file itself (a part, a column, a floor) is "parts this
                    // version can't show"; a lock, an I/O or a database error is "can't be read
                    // right now".
                    let why = match e {
                        ReadError::Unreadable(_) => PageWhy::Busy,
                        ReadError::Io(
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut,
                        ) => PageWhy::Busy,
                        // A file that reads and is wrong (corrupt, a column, a floor, a part)
                        // is something an update can answer; closing a program can't.
                        _ => PageWhy::Parts,
                    };
                    self.ro_refused.insert(id.to_string(), why);
                    return Err(StoreError::Corrupt("can't be shown".into()));
                }
            }
        }
        Ok(&self.chats[id])
    }

    /// A new conversation, nothing said in it yet. A drive that can't be written makes it
    /// unsaved (`off`), and chatting goes on.
    pub fn make(
        &mut self,
        id: &str,
        pick: Pick,
        folder: &str,
        model: &str,
        role: Option<String>,
        now_ms: u64,
    ) -> &Chat {
        // A new conversation tries the drive again: a full drive that was freed saves again.
        self.rec.set_capture(true);
        self.drive = None;
        let mut off = None;
        let convo = match self.rec.start(id, Some(pick.scope())) {
            Ok(c) => c,
            Err(e) => {
                log::warn!("workbench: a chat-only conversation couldn't be started: {e}");
                off = Some(Cant::of(&e));
                self.drive = off;
                self.rec.set_capture(false);
                self.rec
                    .start(id, Some(pick.scope()))
                    .expect("an unsaved start writes nothing")
            }
        };
        let chat = Chat {
            id: id.to_string(),
            folder: folder.to_string(),
            title: String::new(),
            model: model.to_string(),
            created: now_ms,
            last_active: now_ms,
            role,
            pinned: model.to_string(),
            reply_models: BTreeMap::new(),
            end: None,
            convo: Some(convo),
            ro: None,
            run: None,
            failed: None,
            cut: None,
            off: off.filter(|_| pick != Pick::Private),
            window: None,
            reading: None,
            no_reading: false,
            cut_input: false,
            said: None,
            titled: false,
            copy: None,
            imported: 0,
            count_kept: None,
            failed_now: false,
        };
        self.chats.insert(id.to_string(), chat);
        &self.chats[id]
    }

    /// A write that failed: this conversation (and any later one until a new one is made) is
    /// no longer kept; the message that failed stays in memory.
    fn lost(&mut self, id: &str, e: &StoreError) {
        log::warn!("workbench: a chat-only conversation can't be saved: {e}");
        self.rec.set_capture(false);
        // The first real reason stays: later failures of the same loss say nothing new.
        self.drive = self.drive.or(Some(Cant::of(e)));
        if let Some(c) = self.chats.get_mut(id) {
            c.off = c.off.or(Some(Cant::of(e)));
        }
    }

    fn append(
        &mut self,
        id: &str,
        parent: Option<NodeId>,
        role: Role,
        text: &str,
    ) -> Result<NodeId, StoreError> {
        let Some(cv) = self.chats.get_mut(id).and_then(|c| c.convo.as_mut()) else {
            return Err(StoreError::Corrupt("no such conversation".into()));
        };
        match self.rec.append(cv, parent, role, text) {
            Err(e @ (StoreError::Sqlite(_) | StoreError::Io(_))) => {
                // The drive failed: what is said goes on in memory, unsaved from here.
                self.lost(id, &e);
                let cv = self
                    .chats
                    .get_mut(id)
                    .and_then(|c| c.convo.as_mut())
                    .expect("held above");
                self.rec.append(cv, parent, role, text)
            }
            r => r,
        }
    }

    fn sent(
        &mut self,
        id: &str,
        turn: NodeId,
        refs: &[NodeId],
        delivery: Delivery,
    ) -> Result<(), StoreError> {
        let Some(cv) = self.chats.get_mut(id).and_then(|c| c.convo.as_mut()) else {
            return Err(StoreError::Corrupt("no such conversation".into()));
        };
        match self.rec.record_sent(cv, turn, refs, delivery) {
            Err(e @ (StoreError::Sqlite(_) | StoreError::Io(_))) => {
                self.lost(id, &e);
                let cv = self
                    .chats
                    .get_mut(id)
                    .and_then(|c| c.convo.as_mut())
                    .expect("held above");
                self.rec.record_sent(cv, turn, refs, delivery)
            }
            r => r,
        }
    }

    /// The user's message `text` goes into conversation `id` and the request that sends it is
    /// returned. The first message writes the conversation's title before anything else, so a
    /// crash in between leaves a listed conversation that can be opened and deleted, never an
    /// unlisted one; a first message that is not taken leaves nothing behind.
    pub fn begin(&mut self, id: &str, text: &str, now_ms: u64) -> Result<Plan, StoreError> {
        if self.chats.get(id).is_some_and(Chat::read_only) {
            return Err(StoreError::Corrupt("saved by a newer Hideout".into()));
        }
        let fresh = self.chats.get(id).is_some_and(|c| !c.titled);
        let r = self.begin_inner(id, text, now_ms);
        if r.is_err() && fresh {
            self.discard(id);
        }
        r
    }

    /// A conversation that never took its first message: gone, with no row kept.
    fn discard(&mut self, id: &str) {
        if matches!(self.rec.remove(id), Ok(true)) {
            let _ = self.rec.settle(id);
        }
        self.chats.remove(id);
        self.metas.retain(|m| m.id != id);
    }

    fn begin_inner(&mut self, id: &str, text: &str, now_ms: u64) -> Result<Plan, StoreError> {
        let (parent, first) = {
            let c = self
                .chats
                .get(id)
                .ok_or_else(|| StoreError::Corrupt("no such conversation".into()))?;
            let path = c.path();
            (path.last().copied(), !c.titled)
        };
        if first {
            let title: String = text
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or_default()
                .chars()
                .take(crate::store::TITLE_KEPT)
                .collect();
            if let Some(c) = self.chats.get_mut(id) {
                c.title = title;
                c.titled = true;
                c.last_active = now_ms;
            }
            self.save_meta(id);
        }
        // A copy made before the count of what was copied in was kept: it is kept before the first
        // message of its own, so a restart in between can't take that message for a copied one.
        if self
            .chats
            .get(id)
            .is_some_and(|c| c.copy.is_some() && c.count_kept.is_none())
        {
            if let Some(c) = self.chats.get_mut(id) {
                c.count_kept = Some(c.imported);
            }
            self.save_meta(id);
        }
        let user = self.append(id, parent, Role::User, text)?;
        let refs = {
            let c = &self.chats[id];
            c.refs_to(user)?
        };
        self.sent(id, user, &refs, Delivery::HubSent)?;
        if let Some(c) = self.chats.get_mut(id) {
            c.last_active = now_ms;
            c.failed = None;
            c.failed_now = false;
            c.cut = None;
            c.said = None;
            c.cut_input = false;
            c.end = None;
        }
        self.save_meta(id);
        self.after_change();
        self.plan(id, user)
    }

    /// The request that sends message `user` again (Retry): the nodes it originally sent.
    pub fn again(&mut self, id: &str) -> Result<Plan, StoreError> {
        let user = self
            .chats
            .get(id)
            .and_then(Chat::open_turn)
            .ok_or_else(|| StoreError::Corrupt("nothing to send again".into()))?;
        if let Some(c) = self.chats.get_mut(id) {
            c.failed = None;
            c.failed_now = false;
            c.cut = None;
            c.cut_input = false;
            c.end = None;
        }
        self.save_meta(id);
        self.plan(id, user)
    }

    fn plan(&self, id: &str, user: NodeId) -> Result<Plan, StoreError> {
        let c = &self.chats[id];
        let refs = c
            .sent_for(user)
            .map(|r| r.refs.clone())
            .ok_or_else(|| StoreError::Corrupt("no sent record".into()))?;
        Ok(Plan {
            user,
            refs,
            graph: c.graph().clone(),
            copy: c.copy.is_some(),
        })
    }

    fn save_meta(&mut self, id: &str) {
        let Some(c) = self.chats.get(id) else { return };
        if !c.stored() {
            return;
        }
        let (title, folder) = (c.title.clone(), c.folder.clone());
        let pin = Pin {
            model: c.pinned.clone(),
            role: c.role.clone(),
            end: c.end.clone(),
            // Only what differs from the first model is kept; the rest is read back as it.
            replies: c
                .reply_models
                .iter()
                .filter(|(_, m)| **m != c.pinned)
                .map(|(n, m)| (*n, m.clone()))
                .collect(),
            imported: c.count_kept,
        }
        .encode();
        let Some(convo) = c.convo.as_ref() else {
            return;
        };
        // Only a drive that failed is a loss; a refusal because capture is already off is not,
        // and never replaces the reason the first failure gave.
        if let Err(e @ (StoreError::Sqlite(_) | StoreError::Io(_))) =
            self.rec.set_meta(convo, &title, Some(&folder), Some(&pin))
        {
            self.lost(id, &e);
        }
    }

    /// Refreshes the list from the database after a write.
    fn after_change(&mut self) {
        // Reading is not capturing: the list is refreshed after a failed write too, and an
        // answer that can't be read leaves the list as it was (never emptied by the failure).
        if self.db_exists() && self.health == Health::Ok {
            if let Ok(list) = self.rec.list_kept() {
                match self.rec.imports() {
                    Ok(links) => {
                        self.metas = list;
                        self.links = links;
                    }
                    Err(e) => {
                        // As in read(): without the links a copy would be drawn and used as a
                        // normal conversation, so nothing is shown until they can be read.
                        log::warn!("workbench: the chat-only copies' links couldn't be read: {e}");
                        self.metas.clear();
                        self.links.clear();
                        self.health = Health::Broken;
                    }
                }
            }
        }
        self.read = true;
    }

    /// A run begins: its number, and the stop flag the thread reads.
    pub fn run_begins(&mut self, id: &str) -> Option<(u64, Arc<AtomicBool>)> {
        self.gen += 1;
        let gen = self.gen;
        let stop = Arc::new(AtomicBool::new(false));
        let c = self.chats.get_mut(id)?;
        c.run = Some(Run {
            gen,
            stop: stop.clone(),
            partial: String::new(),
            step: None,
            held: false,
        });
        Some((gen, stop))
    }

    pub fn current(&self, id: &str, gen: u64) -> bool {
        self.chats
            .get(id)
            .and_then(|c| c.run.as_ref())
            .is_some_and(|r| r.gen == gen)
    }

    /// Stop was pressed.
    pub fn stop(&mut self, id: &str) {
        if let Some(r) = self.chats.get(id).and_then(|c| c.run.as_ref()) {
            r.stop.store(true, Ordering::SeqCst);
        }
    }

    /// A hold (Gaming mode, the reservation) began: every running reply ends.
    pub fn hold(&mut self) {
        for c in self.chats.values_mut() {
            if let Some(r) = c.run.as_mut() {
                r.held = true;
                r.stop.store(true, Ordering::SeqCst);
            }
        }
    }

    pub fn stop_all(&mut self) {
        for c in self.chats.values() {
            if let Some(r) = &c.run {
                r.stop.store(true, Ordering::SeqCst);
            }
        }
    }

    /// The thread said something.
    pub fn said(&mut self, id: &str, gen: u64, say: Say) -> Outcome {
        if !self.current(id, gen) {
            return Outcome::Stale;
        }
        match say {
            Say::Step(words) => {
                if let Some(r) = self.chats.get_mut(id).and_then(|c| c.run.as_mut()) {
                    r.step = Some(words);
                }
                Outcome::Redraw
            }
            Say::Prepared {
                model,
                window,
                note,
                short,
            } => {
                let mut repin = false;
                if let Some(c) = self.chats.get_mut(id) {
                    if !model.trim().is_empty() && c.model != model {
                        c.model = model;
                    }
                    // The model that answers first is the one kept with the conversation.
                    let answered = c.answered_here();
                    if !answered && c.pinned != c.model {
                        c.pinned = c.model.clone();
                        repin = true;
                    }
                    c.window = window;
                    if let Some(r) = c.run.as_mut() {
                        r.step = None;
                    }
                }
                if repin {
                    self.save_meta(id);
                }
                Outcome::Prepared { note, short }
            }
            Say::Text(t) => {
                if let Some(r) = self.chats.get_mut(id).and_then(|c| c.run.as_mut()) {
                    r.step = None;
                    r.partial.push_str(&t);
                }
                Outcome::Redraw
            }
            Say::Ended(e) => {
                self.ended(id, e);
                Outcome::Ended
            }
        }
    }

    fn ended(&mut self, id: &str, e: Ended) {
        let Some(c) = self.chats.get_mut(id) else {
            return;
        };
        let run = c.run.take();
        let held = run.as_ref().is_some_and(|r| r.held);
        // A Stop pressed before the end was handled wins: that reply is stopped, not complete.
        // (A hold sets the same flag: that is not the user, and a reply that finished stays
        // finished.)
        let pressed = run
            .as_ref()
            .is_some_and(|r| r.stop.load(Ordering::SeqCst) && !r.held);
        let e = match e {
            Ended::Complete { text, .. } if pressed => Ended::Stopped { partial: text },
            e => e,
        };
        let user = c
            .path()
            .iter()
            .rev()
            .copied()
            .find(|n| c.graph().get(*n).is_some_and(|x| x.role == Role::User));
        let Some(user) = user else { return };
        c.last_active = crate::store::now_ms();
        match e {
            Ended::Complete {
                text,
                used,
                cut_input,
            } => {
                let used = used.filter(|u| *u > 0);
                c.cut_input = cut_input;
                // Said now, in this run: the page announces the line once.
                c.failed_now = cut_input;
                c.reading = used;
                c.no_reading = used.is_none();
                c.end = None;
                let refs = c.sent_for(user).map(|r| r.refs.clone()).unwrap_or_default();
                if let Ok(node) = self.append(id, Some(user), Role::Assistant, &text) {
                    self.name_reply(id, node);
                    let _ = self.sent(id, user, &refs, Delivery::ProviderConfirmed);
                }
            }
            Ended::Cut { partial, cut } => {
                self.keep_partial(id, user, &partial);
                if let Some(c) = self.chats.get_mut(id) {
                    c.cut = Some(cut);
                    c.end = Some((user, Saved::Cut(cut)));
                    c.no_reading = true;
                    c.reading = None;
                }
            }
            Ended::Stopped { partial } => {
                self.keep_partial(id, user, &partial);
                if let Some(c) = self.chats.get_mut(id) {
                    if held {
                        // A hold, not the user: the reply failed and Retry waits for the hold.
                        c.failed = Some(Failure::GpuReserved { during_reply: true });
                        c.end = Some((user, Saved::Failed(Fail::Reserved(true))));
                    } else {
                        c.cut = Some(Cut::Stopped);
                        c.end = Some((user, Saved::Cut(Cut::Stopped)));
                        c.no_reading = true;
                        c.reading = None;
                    }
                }
            }
            Ended::Failed(f) => {
                if let Some(c) = self.chats.get_mut(id) {
                    c.end = Some((user, Saved::Failed(Fail::of(&f))));
                    c.failed = Some(f);
                    c.failed_now = true;
                }
            }
        }
        self.save_meta(id);
        self.after_change();
    }

    /// The reply `node` is labelled with the model that gave it, for good.
    fn name_reply(&mut self, id: &str, node: NodeId) {
        if let Some(c) = self.chats.get_mut(id) {
            let m = c.model.clone();
            c.reply_models.insert(node, m);
        }
    }

    fn keep_partial(&mut self, id: &str, user: NodeId, partial: &str) {
        if partial.is_empty() {
            return;
        }
        // Kept as a reply that never finished: its message stays unconfirmed, so it is shown as
        // unfinished and never sent again.
        if let Ok(node) = self.append(id, Some(user), Role::Assistant, partial) {
            self.name_reply(id, node);
        }
    }

    /// The user picked how `id` is saved.
    pub fn pick(&mut self, id: &str, pick: Pick) -> Result<Option<&'static str>, Refused> {
        let c = self.chats.get(id).ok_or(Refused {
            short: "It's gone.",
            long: "It's gone.",
        })?;
        if c.read_only() {
            return Err(Refused {
                short: crate::layer_page::words::REFUSE_SEND,
                long: crate::layer_page::words::NEWER_LINE,
            });
        }
        if c.running() {
            return Err(Refused {
                short: crate::layer_page::words::SAVING_RUNNING,
                long: crate::layer_page::words::SAVING_RUNNING,
            });
        }
        if c.off.is_some() {
            return Err(Refused {
                short: crate::layer_page::words::SAVING_OFF_SHORT,
                long: crate::layer_page::words::SAVING_OFF_SHORT,
            });
        }
        let now = c.pick();
        if now == Some(pick) {
            return Ok(None);
        }
        let hold = match (now, pick) {
            (None, Pick::Private) => Some(Refused {
                short: crate::layer_page::words::UNKNOWN_PRIVATE_SHORT,
                long: crate::layer_page::words::UNKNOWN_PRIVATE_LONG,
            }),
            (Some(Pick::Private), _) => Some(Refused {
                short: crate::layer_page::words::PRIVATE_SHORT,
                long: crate::layer_page::words::PRIVATE_LONG,
            }),
            (_, Pick::Private) => Some(Refused {
                short: crate::layer_page::words::SAVED_SHORT,
                long: crate::layer_page::words::SAVED_LONG,
            }),
            _ => None,
        };
        if let Some(h) = hold {
            return Err(h);
        }
        // Saved <-> History only, or an unreadable way resolved to one of them.
        let r = match self.chats.get_mut(id).and_then(|c| c.convo.as_mut()) {
            Some(cv) => self.rec.resolve_scope(cv, pick.scope()),
            None => Ok(()),
        };
        match r {
            Ok(()) => Ok(Some(pick.words())),
            Err(StoreError::ScopeBlocked(_)) => Err(Refused {
                short: crate::layer_page::words::SAVED_SHORT,
                long: crate::layer_page::words::SAVED_LONG,
            }),
            Err(e) => {
                log::warn!("workbench: Saving couldn't be changed: {e}");
                Err(Refused {
                    short: crate::layer_page::words::SAVING_FAILED,
                    long: crate::layer_page::words::SAVING_FAILED,
                })
            }
        }
    }

    /// Delete forever, the whole of it on this thread: the tombstone, then the purge. The app's
    /// loop uses [`Layer::delete_begin`] and runs the purge off the loop; this is the same two
    /// steps in a row (the layer's own tests, and a purge that can't get a thread).
    pub fn delete(&mut self, id: &str) -> Deleted {
        match self.delete_begin(id) {
            Begun::Done(t) => Deleted::Done(t),
            Begun::Failed => Deleted::Failed,
            Begun::Unknown => Deleted::Unknown,
            Begun::Purge(p) => {
                let r = self.rec.settle(&p.id);
                self.purged(&p, r)
            }
        }
    }

    /// The first step of a delete: the tombstone, so the conversation is out of the list at once
    /// and a running reply is told to stop. What is left is the purge, which the caller runs
    /// (off the loop thread) and hands back to [`Layer::purged`].
    pub fn delete_begin(&mut self, id: &str) -> Begun {
        self.ensure_read();
        // (#2151 item 5) A newer Hideout's file is never written: nothing here deletes from it.
        if self.is_read_only() {
            return Begun::Failed;
        }
        if !self.has(id) {
            return Begun::Unknown;
        }
        let title = self
            .chats
            .get(id)
            .map(|c| c.title.clone())
            .or_else(|| {
                self.metas
                    .iter()
                    .find(|m| m.id == id)
                    .map(|m| m.title.clone())
            })
            .unwrap_or_default();
        if let Some(c) = self.chats.get(id) {
            if let Some(r) = &c.run {
                r.stop.store(true, Ordering::SeqCst);
            }
        }
        // A conversation that is not stored (Private, or unsaved) writes nothing.
        let tombstoned = match self.rec.remove(id) {
            Ok(t) => t,
            Err(e) => {
                log::warn!("workbench: a chat-only conversation couldn't be deleted: {e}");
                return Begun::Failed;
            }
        };
        self.chats.remove(id);
        self.metas.retain(|m| m.id != id);
        // (L3e) The link to its original leaves with it: the original can be copied again.
        self.links.retain(|l| l.conversation_id != id);
        if !tombstoned {
            return Begun::Done(title);
        }
        self.purging.insert(id.to_string());
        Begun::Purge(Purge {
            dir: self.dir.clone(),
            id: id.to_string(),
            title,
            retry: false,
            mark: false,
            hook: self.hook.clone(),
        })
    }

    /// The purge of a deleted conversation ended (`result`): gone, or kept and owed.
    pub fn purged(&mut self, p: &Purge, result: Result<(), StoreError>) -> Deleted {
        let d = self.purged_one(p, result);
        // Opening the purge's connection resumed every purge owed, so another line may be stale:
        // what the store no longer lists as owed is gone (only when it can be read).
        if self.db_exists() {
            if let Ok(ids) = self.rec.owed() {
                self.owed.retain(|o| {
                    o.id == p.id
                        || self.purging.contains(&o.id)
                        || self.unmarked.contains(&o.id)
                        || ids.contains(&o.id)
                });
            }
        }
        d
    }

    fn purged_one(&mut self, p: &Purge, result: Result<(), StoreError>) -> Deleted {
        self.purging.remove(&p.id);
        let title = p.title.clone();
        match result {
            Ok(()) | Err(StoreError::CheckpointBlocked) => {
                self.unmarked.remove(&p.id);
                // A blocked truncate is retried by the next settle and at open; the rows are gone.
                self.owed.retain(|x| x.id != p.id);
                Deleted::Done(title)
            }
            Err(e) if p.retry => {
                log::warn!("workbench: a purge was tried again and failed: {e}");
                let Some(at) = self.owed.iter().position(|o| o.id == p.id) else {
                    return Deleted::Unknown;
                };
                let why = match &e {
                    StoreError::Io(io) => crate::delete::plain_reason(io),
                    _ => self.owed[at].why,
                };
                self.owed[at].why = why;
                self.owed[at].again = true;
                Deleted::Owed(self.owed[at].clone())
            }
            Err(e) => {
                let why = match &e {
                    StoreError::Io(io) => crate::delete::plain_reason(io),
                    StoreError::Sqlite(_) => match Cant::of(&e) {
                        Cant::Denied => crate::delete::Why::Denied,
                        _ if e.to_string().contains("locked") || e.to_string().contains("busy") => {
                            crate::delete::Why::InUse
                        }
                        _ => crate::delete::Why::Other,
                    },
                    _ => crate::delete::Why::Other,
                };
                let o = Owed {
                    id: p.id.clone(),
                    title,
                    why,
                    again: false,
                };
                self.owed.retain(|x| x.id != p.id);
                self.owed.push(o.clone());
                Deleted::Owed(o)
            }
        }
    }

    /// Try again on a purge that failed, the whole of it on this thread.
    pub fn retry(&mut self, id: &str) -> Deleted {
        match self.retry_begin(id) {
            Some(p) => {
                let r = self.rec.settle(&p.id);
                self.purged(&p, r)
            }
            None => Deleted::Unknown,
        }
    }

    /// The purge a Try again runs (off the loop thread), handed back to [`Layer::purged`]. None:
    /// nothing is owed under `id`, or its purge is already running.
    pub fn retry_begin(&mut self, id: &str) -> Option<Purge> {
        if self.is_read_only() {
            return None;
        }
        let o = self.owed.iter().find(|o| o.id == id)?;
        if !self.purging.insert(id.to_string()) {
            return None;
        }
        Some(Purge {
            dir: self.dir.clone(),
            id: id.to_string(),
            title: o.title.clone(),
            retry: true,
            mark: self.unmarked.contains(id),
            hook: self.hook.clone(),
        })
    }

    /// The conversations whose Try again is running now, for the page's "Removing…" lines.
    pub fn retrying(&self) -> Vec<&str> {
        self.owed
            .iter()
            .filter(|o| self.purging.contains(&o.id))
            .map(|o| o.id.as_str())
            .collect()
    }

    /// How many purges run now (a delete's own or a Try again).
    pub fn purges_running(&self) -> usize {
        self.purging.len()
    }

    /// (L3e) Where the marks of [`mark_deleted`] are written.
    pub fn mark_dir(&self) -> PathBuf {
        self.dir.clone()
    }

    /// (L3e) A copy nobody was told about goes (its original was deleted, or the switch went off,
    /// while it was written). The purge to run quietly, if one is left. A copy that can't be
    /// deleted now (the mark can't be written, or the list can't be read) is never dropped
    /// silently and never listed as a normal one: it is owed, with Try again.
    pub fn forget_begin(&mut self, id: &str, title: &str) -> Option<Purge> {
        if self.is_read_only() {
            return None;
        }
        let mut first = self.delete_begin(id);
        if matches!(first, Begun::Unknown) {
            // A failed read left the list empty: read it again before saying it isn't there.
            self.read = false;
            self.ensure_read();
            first = self.delete_begin(id);
        }
        match first {
            Begun::Purge(p) => Some(p),
            Begun::Done(_) => None,
            Begun::Failed => {
                self.owe(id, title, true);
                None
            }
            Begun::Unknown => {
                if self.health != Health::Ok {
                    self.owe(id, title, true);
                    None
                } else if let Some(at) = self.owed.iter().position(|o| o.id == id) {
                    // Marked as deleted already: its rows are what is left. Its purge starts
                    // by itself (quiet), so it is no "tried again", and it has the copy's title.
                    if !self.purging.insert(id.to_string()) {
                        return None;
                    }
                    self.owed[at].title = title.to_string();
                    Some(Purge {
                        dir: self.dir.clone(),
                        id: id.to_string(),
                        title: title.to_string(),
                        retry: false,
                        mark: false,
                        hook: self.hook.clone(),
                    })
                } else {
                    None
                }
            }
        }
    }

    /// `id` is owed a purge that couldn't start: out of every list, said as owed.
    fn owe(&mut self, id: &str, title: &str, unmarked: bool) {
        self.chats.remove(id);
        self.metas.retain(|m| m.id != id);
        self.links.retain(|l| l.conversation_id != id);
        self.owed.retain(|o| o.id != id);
        self.owed.push(Owed {
            id: id.to_string(),
            title: title.to_string(),
            why: crate::delete::Why::Other,
            again: false,
        });
        if unmarked {
            self.unmarked.insert(id.to_string());
        }
    }

    /// (L3e) The copy of legacy conversation `legacy_id`, if one was made.
    pub fn copy_of(&self, legacy_id: &str) -> Option<&hideout_converse::import::Link> {
        self.links.iter().find(|l| l.legacy_id == legacy_id)
    }

    /// (L3e) The link a copy `id` holds to its original.
    pub fn link_of_copy(&self, id: &str) -> Option<&hideout_converse::import::Link> {
        self.links.iter().find(|l| l.conversation_id == id)
    }

    /// (L3e) The write of a copy, to run off the loop thread on a connection of its own (the
    /// loop's stays idle): one transaction, once per original, starting as Saved. The caller has
    /// checked that the original is still there.
    ///
    /// `go` is asked on the write's thread before anything is opened and again inside the
    /// transaction right before the commit: on `false` nothing is written (and a database the
    /// write itself made is removed).
    pub fn import_job(
        &mut self,
        req: CopyIn,
        go: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> ImportJob {
        // A copy tries the drive again, as a new conversation does.
        self.drive = None;
        ImportJob {
            dir: self.dir.clone(),
            req,
            go,
            hook: self.copy_hook.clone(),
        }
    }

    /// Tests: a step a copy's write takes first (it may wait), on its own thread.
    #[doc(hidden)]
    pub fn set_copy_hook(&mut self, hook: Option<PurgeHook>) {
        self.copy_hook = hook;
    }

    /// (L3e) A copy's write ended. `Err`: nothing was made (a drive that can't be written).
    pub fn imported(&mut self, result: Result<Copied, StoreError>) -> Result<Copied, StoreError> {
        match &result {
            Ok(_) => {
                self.drive = None;
                self.health = Health::Ok;
                self.read = false;
                self.read();
            }
            Err(e) => {
                log::warn!("workbench: a conversation couldn't be copied: {e}");
                self.drive = Some(Cant::of(e));
            }
        }
        result
    }

    /// Tests: a step every purge takes first (it may wait, or fail), in place of a failing disk.
    #[doc(hidden)]
    pub fn set_purge_hook(&mut self, hook: Option<PurgeHook>) {
        self.hook = hook;
    }

    /// A conversation, as the tests and the page read its record.
    pub fn nodes_of(&self, id: &str) -> usize {
        self.chats.get(id).map_or(0, |c| c.graph().len())
    }
}

/// (L3e) Marks `id` as deleted for good (a copy's id, before or just after its write): a write
/// that finds the mark stops, and one that already committed leaves a mark the next start purges.
/// Blocking: run it off the app's loop.
pub fn mark_deleted(dir: &Path, id: &str) -> Result<(), StoreError> {
    hideout_converse::store::Store::open(dir)?.tombstone(id)
}

/// (L3e) What to copy in.
pub struct CopyIn {
    pub legacy_id: String,
    /// The copy's new id.
    pub id: String,
    pub title: String,
    pub folder: String,
    /// The model that answers next in the copy (e2); each reply keeps its own label.
    pub model: String,
    pub role: Option<String>,
    pub read: crate::copy::Read,
}

/// (L3e) A copy's write, runnable on any thread ([`Layer::import_job`]).
pub struct ImportJob {
    dir: PathBuf,
    req: CopyIn,
    go: Arc<dyn Fn() -> bool + Send + Sync>,
    hook: Option<PurgeHook>,
}

impl ImportJob {
    /// Writes the copy in one transaction, on a connection of its own.
    pub fn run(self) -> Result<Copied, StoreError> {
        use hideout_converse::import::{Import, Imported};
        let ImportJob { dir, req, go, hook } = self;
        if let Some(h) = &hook {
            (h.0)(&req.legacy_id)?;
        }
        let legacy = req.legacy_id.clone();
        let mut rec = Recorder::new(&dir, true);
        let mut pin = Pin {
            model: req.model.clone(),
            role: req.role.clone(),
            end: None,
            replies: req.read.replies.clone(),
            imported: Some(req.read.nodes.len() as u64),
        };
        // Every reply keeps the label of the original, also one equal to the model's own name.
        pin.replies
            .retain(|n, _| *n < req.read.nodes.len() as NodeId);
        let id = req.id.clone();
        let gaps = req.read.gaps;
        let done = rec.import_conversation_if(
            Import {
                legacy_id: req.legacy_id,
                id: id.clone(),
                scope: Pick::Saved.scope(),
                title: req.title,
                folder: Some(req.folder),
                model: Some(pin.encode()),
                nodes: req.read.nodes,
                sent: req.read.sent,
                guards: req.read.guards,
                gaps,
            },
            &*go,
        );
        let done = match done {
            // Marked as deleted before it was written (its original was deleted): the same as
            // a write that was stopped.
            Err(StoreError::Tombstoned(t)) if t == id => Imported::Cancelled,
            d => d?,
        };
        if let (Some(h), Imported::New(..)) = (&hook, &done) {
            // Tests: after the commit, before the loop is told.
            let _ = (h.0)(&format!("written:{}", legacy));
        }
        match done {
            Imported::New(..) => Ok(Copied::New(id, gaps)),
            Imported::Already(other) => Ok(Copied::Already(other)),
            Imported::Cancelled => {
                drop(rec);
                // The write may have made the database for nothing: it goes again, best effort,
                // but only while nothing is kept in it. Another copy that committed meanwhile
                // (or any conversation) keeps it, and so does a delete's tombstone.
                if hideout_converse::import::is_blank_except(&dir, &id) {
                    let base = dir.join(DB_FILE);
                    for ext in ["", "-wal", "-shm"] {
                        let mut f = base.clone().into_os_string();
                        f.push(ext);
                        let _ = std::fs::remove_file(f);
                    }
                }
                Ok(Copied::Cancelled)
            }
        }
    }
}

/// (L3e) What a copy did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Copied {
    /// Written now: the copy's id and how many parts couldn't be read.
    New(String, u32),
    /// The original was copied before: that copy's id. Nothing was written.
    Already(String),
    /// A delete or the switch said no while it was written: nothing was made.
    Cancelled,
}

/// One list row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub title: String,
    pub folder: String,
    pub last_active: u64,
    pub private: bool,
    /// (L3e) A copy of a legacy conversation.
    pub copy: bool,
    /// (#2151 item 5) Saved by a newer Hideout: read here, never changed or deleted.
    pub read_only: bool,
}

impl Row {
    fn of(c: &Chat) -> Row {
        Row {
            id: c.id.clone(),
            title: c.title.clone(),
            folder: c.folder.clone(),
            last_active: c.last_active,
            private: c.is_private(),
            copy: c.copy.is_some(),
            read_only: c.read_only(),
        }
    }
}

/// What a request sends.
pub struct Plan {
    pub user: NodeId,
    pub refs: Vec<NodeId>,
    pub graph: Graph,
    /// (L3e e2) The conversation is a copy: its request carries the fixed line.
    pub copy: bool,
}

/// What the app's loop does after the thread said something.
#[derive(Debug)]
pub enum Outcome {
    Stale,
    Redraw,
    Prepared {
        note: Option<String>,
        short: Option<String>,
    },
    Ended,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let d = exe.parent().unwrap().join(format!(
            "hideout-workbench-layer-unit-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn nothing_is_made_until_a_conversation_is() {
        let d = dir("lazy");
        let mut l = Layer::new(&d);
        l.read();
        assert!(l.rows().is_empty());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
    }

    #[test]
    fn stored_unreadable_scope_keeps_capture_off() {
        let d = dir("unreadable");
        let mut l = Layer::new(&d);
        l.make("a1", Pick::Saved, "C:\\den", "model", None, 1);
        l.begin("a1", "hello", 2).unwrap();
        // The stored way of saving becomes one this build can't read (a newer build's, or damage).
        let at = l.dir().to_path_buf();
        drop(l);
        {
            // Closed, the database is one file: the stored word is a text of the row.
            let db = at.join(DB_FILE);
            let mut bytes = std::fs::read(&db).unwrap();
            let needle = b"standard";
            let at = bytes
                .windows(needle.len())
                .rposition(|w| w == needle)
                .expect("the scope is stored as text");
            bytes[at..at + needle.len()].copy_from_slice(b"mystery!");
            std::fs::write(&db, bytes).unwrap();
        }
        let mut l = Layer::new(&d);
        l.read();
        l.open("a1").unwrap();
        let c = l.chat("a1").unwrap();
        assert_eq!(c.pick(), None, "kept as it is, never read as Saved");
        assert!(!c.stored(), "nothing new is saved");
        assert!(c.saving_off().is_none(), "not reported as off");
        let nodes = c.graph().len();
        // A message in it is taken in memory only: the record holds what it held.
        let _ = l.begin("a1", "more", 3);
        assert_eq!(l.chat("a1").unwrap().graph().len(), nodes + 1);
        drop(l);
        let mut l = Layer::new(&d);
        l.read();
        l.open("a1").unwrap();
        assert_eq!(
            l.chat("a1").unwrap().graph().len(),
            nodes,
            "the record was kept as it was"
        );
        // With a message taken unsaved, saving can't be picked up again (the record would
        // have a hole): the press is refused and nothing changes.
        let mut l2 = Layer::new(&d);
        l2.read();
        l2.open("a1").unwrap();
        let _ = l2.begin("a1", "more", 4);
        assert!(l2.pick("a1", Pick::HistoryOnly).is_err());
        assert_eq!(l2.chat("a1").unwrap().pick(), None);
        drop(l2);
        // Untouched since, picking one of the two ways that save makes it a saved one again.
        assert_eq!(l.pick("a1", Pick::HistoryOnly), Ok(Some("History only")));
        assert_eq!(l.chat("a1").unwrap().pick(), Some(Pick::HistoryOnly));
        assert!(l.chat("a1").unwrap().stored());
    }

    fn chat(l: &mut Layer, id: &str, role: Option<&str>, model: &str) {
        l.make(
            id,
            Pick::Saved,
            "C:\\den",
            model,
            role.map(str::to_string),
            1,
        );
        l.begin(id, &format!("hello {id}"), 2).unwrap();
    }

    fn answer(l: &mut Layer, id: &str, model: &str, text: &str) {
        let (gen, _) = l.run_begins(id).unwrap();
        l.said(
            id,
            gen,
            Say::Prepared {
                model: model.into(),
                window: Some(1000),
                note: None,
                short: None,
            },
        );
        l.said(
            id,
            gen,
            Say::Ended(Ended::Complete {
                text: text.into(),
                used: Some(10),
                cut_input: false,
            }),
        );
    }

    /// Our own file with a log that has data (our store holds it open), and a read that fails
    /// for a reason that is not a lock: it is broken, never "saved by a newer Hideout".
    #[test]
    fn a_failure_on_our_own_file_with_a_live_log_is_broken_not_newer() {
        let d = dir("own-log-fail");
        let mut l = Layer::new(&d);
        chat(&mut l, "a1", None, "m");
        answer(&mut l, "a1", "m", "hi");
        // The store stays open (it verified the version as ours), whatever the log holds.
        assert!(l.rec.store_open());
        hideout_converse::import::edit_file_for_tests(
            &d.join("converse"),
            "ALTER TABLE conv_meta RENAME TO conv_meta_gone;",
        )
        .unwrap();
        l.read();
        assert_eq!(l.health(), Health::Broken);
    }

    #[test]
    fn reads_still_work_after_a_failed_write() {
        let d = dir("readsoff");
        let mut l = Layer::new(&d);
        chat(&mut l, "a1", None, "m");
        answer(&mut l, "a1", "m", "hi");
        chat(&mut l, "b2", None, "m");
        // The drive fails once: capture is off from here.
        l.lost("b2", &StoreError::Io(std::io::Error::other("full")));
        assert!(!l.rec.capture_enabled());
        // Nothing saved is hidden by it: the list is read again, and a stored one still opens.
        l.after_change();
        l.read();
        let ids: Vec<_> = l.rows().into_iter().map(|r| r.id).collect();
        assert!(ids.contains(&"a1".to_string()) && ids.contains(&"b2".to_string()));
        drop(l);
        // After a restart both are there, and a stored one opens and deletes with capture off.
        let mut l = Layer::new(&d);
        l.read();
        l.rec.set_capture(false);
        l.after_change();
        assert!(l.rows().iter().any(|r| r.id == "a1"));
        assert_eq!(l.open("a1").unwrap().graph().len(), 2);
        assert!(matches!(l.delete("a1"), Deleted::Done(_)));
        assert!(!l.rows().iter().any(|r| r.id == "a1"));
        assert!(marker_free(&d, "hello a1", false));
    }

    /// Whether the bytes of every file under `d` hold `needle` (`want`: they should).
    fn marker_free(d: &Path, needle: &str, want: bool) -> bool {
        let mut found = false;
        let mut stack = vec![d.to_path_buf()];
        while let Some(p) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&p) else {
                continue;
            };
            for e in rd.flatten() {
                let q = e.path();
                if q.is_dir() {
                    stack.push(q);
                } else if let Ok(b) = std::fs::read(&q) {
                    found |= b.windows(needle.len()).any(|w| w == needle.as_bytes());
                }
            }
        }
        found == want
    }

    #[test]
    fn a_crash_after_the_first_message_leaves_it_listed_and_deletable() {
        let d = dir("crash");
        let mut l = Layer::new(&d);
        chat(&mut l, "a1", None, "m");
        // No shutdown, nothing after the first message: the process is gone.
        std::mem::forget(l);
        let mut l = Layer::new(&d);
        l.read();
        assert_eq!(l.health(), Health::Ok);
        assert!(l
            .rows()
            .iter()
            .any(|r| r.id == "a1" && r.title == "hello a1"));
        assert!(l.open("a1").is_ok());
        assert!(matches!(l.delete("a1"), Deleted::Done(_)));
        assert!(marker_free(&d, "hello a1", false));
    }

    #[test]
    fn a_first_message_that_is_not_taken_leaves_no_row() {
        let d = dir("discard");
        let mut l = Layer::new(&d);
        l.make("a1", Pick::Saved, "C:\\den", "m", None, 1);
        l.discard("a1");
        assert!(l.rows().is_empty());
        drop(l);
        let mut l = Layer::new(&d);
        l.read();
        assert!(l.rows().is_empty());
        assert!(l.owed().is_empty());
        assert_eq!(l.health(), Health::Ok);
    }

    #[test]
    fn the_role_and_first_answering_model_are_kept_and_replies_keep_their_names() {
        let d = dir("pin");
        let mut l = Layer::new(&d);
        chat(&mut l, "a1", Some("deep"), "Draft name");
        answer(&mut l, "a1", "First model", "one");
        // A later reply from another model doesn't relabel the earlier one, nor the pin.
        {
            let (gen, _) = l.run_begins("a1").unwrap();
            let _ = gen;
        }
        let c = l.chat_mut("a1").unwrap();
        c.run = None;
        l.begin("a1", "again", 3).unwrap();
        answer(&mut l, "a1", "Second model", "two");
        let c = l.chat("a1").unwrap();
        let replies: Vec<_> = c
            .graph()
            .nodes()
            .iter()
            .filter(|n| n.role == Role::Assistant)
            .map(|n| (c.reply_model(n.id)).to_string())
            .collect();
        assert_eq!(replies, ["First model", "Second model"]);
        assert_eq!(c.pinned, "First model");
        assert_eq!(l.role_of("a1"), Some("deep".into()));
        drop(l);
        let mut l = Layer::new(&d);
        l.read();
        assert_eq!(l.role_of("a1"), Some("deep".into()), "before it is opened");
        let c = l.open("a1").unwrap();
        assert_eq!(c.role.as_deref(), Some("deep"));
        assert_eq!(c.model, "First model");
        assert_eq!(c.pinned, "First model");
    }

    #[test]
    fn a_stop_pressed_before_the_end_is_handled_is_a_stop_not_a_complete() {
        let d = dir("stoprace");
        let mut l = Layer::new(&d);
        chat(&mut l, "a1", None, "m");
        let (gen, _) = l.run_begins("a1").unwrap();
        l.stop("a1");
        l.said(
            "a1",
            gen,
            Say::Ended(Ended::Complete {
                text: "whole".into(),
                used: Some(5),
                cut_input: false,
            }),
        );
        let c = l.chat("a1").unwrap();
        assert_eq!(c.cut, Some(Cut::Stopped));
        let user = c.open_turn().expect("the turn is open: not confirmed");
        assert!(!c.confirmed(user));
        assert_eq!(c.reading, None);
    }

    #[test]
    fn what_ended_a_turn_is_what_a_reopened_page_says() {
        let d = dir("ends");
        let mut l = Layer::new(&d);
        for (id, how) in [("s", "stop"), ("f", "fail"), ("c", "cut"), ("o", "open")] {
            chat(&mut l, id, None, "m");
            let (gen, _) = l.run_begins(id).unwrap();
            let e = match how {
                "stop" => Some(Ended::Stopped {
                    partial: "part".into(),
                }),
                "fail" => Some(Ended::Failed(Failure::Offline)),
                "cut" => Some(Ended::Cut {
                    partial: "part".into(),
                    cut: Cut::Silence(30),
                }),
                _ => None,
            };
            if let Some(e) = e {
                l.said(id, gen, Say::Ended(e));
            }
        }
        std::mem::forget(l);
        let mut l = Layer::new(&d);
        l.read();
        for id in ["s", "f", "c", "o"] {
            l.open(id).unwrap();
        }
        assert_eq!(l.chat("s").unwrap().cut, Some(Cut::Stopped));
        assert!(l.chat("f").unwrap().failed.is_some());
        assert_eq!(l.chat("f").unwrap().cut, None);
        assert_eq!(l.chat("c").unwrap().cut, Some(Cut::Silence(30)));
        assert_eq!(
            l.chat("o").unwrap().cut,
            Some(Cut::Restart),
            "only the open one"
        );
    }

    #[test]
    fn private_can_t_be_picked_when_saving_can_t_be_read() {
        let d = dir("unkpriv");
        let mut l = Layer::new(&d);
        chat(&mut l, "a1", None, "m");
        let at = l.dir().to_path_buf();
        drop(l);
        let db = at.join(DB_FILE);
        let mut bytes = std::fs::read(&db).unwrap();
        let n = b"standard";
        let i = bytes.windows(n.len()).rposition(|w| w == n).unwrap();
        bytes[i..i + n.len()].copy_from_slice(b"mystery!");
        std::fs::write(&db, bytes).unwrap();
        let mut l = Layer::new(&d);
        l.read();
        l.open("a1").unwrap();
        let r = l.pick("a1", Pick::Private).unwrap_err();
        assert_eq!(r.short, crate::layer_page::words::UNKNOWN_PRIVATE_SHORT);
        assert!(r.long.starts_with("Pick Saved or History only"));
    }

    #[test]
    fn an_interrupted_purge_does_not_hide_the_rest() {
        let d = dir("resume");
        let mut l = Layer::new(&d);
        chat(&mut l, "a1", None, "m");
        chat(&mut l, "b2", None, "m");
        // Tombstoned, never purged: the process died between the two steps.
        assert!(l.rec.remove("a1").unwrap());
        drop(l);
        let mut l = Layer::new(&d);
        l.read();
        assert_eq!(l.health(), Health::Ok);
        let ids: Vec<_> = l.rows().into_iter().map(|r| r.id).collect();
        assert_eq!(ids, ["b2"]);
        assert!(l.owed().is_empty(), "resumed at open");
        assert!(marker_free(&d, "hello b2", true), "b2 is still there");
        assert!(marker_free(&d, "hello a1", false));
    }

    #[test]
    fn a_failure_reopens_with_its_own_reason_and_old_values_still_read() {
        let d = dir("failkinds");
        let mut l = Layer::new(&d);
        for (id, f) in [
            ("g", Failure::Gaming),
            (
                "r",
                Failure::GpuReserved {
                    during_reply: false,
                },
            ),
            ("b", Failure::GpuBusy),
            ("o", Failure::Overloaded),
            ("x", Failure::EngineStopped),
        ] {
            chat(&mut l, id, None, "m");
            let (gen, _) = l.run_begins(id).unwrap();
            l.said(id, gen, Say::Ended(Ended::Failed(f)));
        }
        drop(l);
        let mut l = Layer::new(&d);
        l.read();
        for id in ["g", "r", "b", "o", "x"] {
            l.open(id).unwrap();
        }
        let f = |id: &str| l.chat(id).unwrap().failed.clone();
        assert_eq!(f("g"), Some(Failure::Gaming));
        assert_eq!(
            f("r"),
            Some(Failure::GpuReserved {
                during_reply: false
            })
        );
        assert_eq!(f("b"), Some(Failure::GpuBusy));
        assert_eq!(f("o"), Some(Failure::Overloaded));
        assert_eq!(f("x"), Some(Failure::Offline));
        // A value written before the reason was kept.
        let old = Pin::parse("m\u{1f}\u{1f}3:failed");
        assert_eq!(old.end, Some((3, Saved::Failed(Fail::Offline))));
        assert_eq!(Pin::parse("m").end, None);
    }

    #[test]
    fn a_named_failure_reopens_with_its_names_and_an_odd_word_reads_as_offline() {
        let d = dir("named");
        let mut l = Layer::new(&d);
        let kinds = [
            (
                "a",
                Failure::OtherModelBusy {
                    busy: "deep thinker".into(),
                    wanted: "quick helper".into(),
                },
            ),
            (
                "b",
                Failure::ServerMissing {
                    server: "LM Studio".into(),
                },
            ),
            (
                "c",
                Failure::ServerDown {
                    server: "LM Studio".into(),
                },
            ),
            (
                "d",
                Failure::ToolMissing {
                    server: "LM Studio".into(),
                },
            ),
            (
                "e",
                Failure::ModelMissing {
                    model: "qwen:8b".into(),
                    server: "LM Studio".into(),
                },
            ),
            (
                "f",
                Failure::LoadFailed {
                    model: "qwen:8b".into(),
                    server: "LM Studio".into(),
                },
            ),
            (
                "g",
                Failure::LoadTimedOut {
                    model: "qwen:8b".into(),
                    server: "LM Studio".into(),
                    limit_s: 90,
                },
            ),
            ("h", Failure::ReadyCheck),
        ];
        for (id, f) in &kinds {
            chat(&mut l, id, None, "m");
            let (gen, _) = l.run_begins(id).unwrap();
            l.said(id, gen, Say::Ended(Ended::Failed(f.clone())));
        }
        drop(l);
        let mut l = Layer::new(&d);
        l.read();
        for (id, f) in &kinds {
            l.open(id).unwrap();
            assert_eq!(l.chat(id).unwrap().failed.as_ref(), Some(f), "{id}");
        }
        // Words a later build wrote, or a damaged count of parts, read as Offline.
        for odd in [
            "mystery",
            "busy-with\u{1d}one",
            "load-slow\u{1d}m\u{1d}s\u{1d}x",
            "",
        ] {
            let at = Pin::parse(&format!("m\u{1f}\u{1f}3:failed:{odd}"));
            assert_eq!(at.end, Some((3, Saved::Failed(Fail::Offline))), "{odd:?}");
        }
        // A separator inside a name can't split the kept word.
        let w = Fail::Named(Failure::ServerDown {
            server: "a\u{1d}b\u{1f}c".into(),
        })
        .word();
        assert_eq!(w.split(PART).count(), 2);
        let pin = Pin {
            model: "m".into(),
            role: None,
            end: Some((3, Saved::Failed(Fail::parse(&w)))),
            replies: BTreeMap::new(),
            imported: None,
        };
        assert_eq!(Pin::parse(&pin.encode()), pin);
    }

    #[test]
    fn each_reply_keeps_the_model_that_gave_it_across_a_restart() {
        let d = dir("replynames");
        let mut l = Layer::new(&d);
        chat(&mut l, "a1", Some("deep"), "Draft name");
        answer(&mut l, "a1", "First model", "one");
        l.begin("a1", "again", 3).unwrap();
        answer(&mut l, "a1", "Second model", "two");
        // A reply that was cut keeps the name of the model that began it too.
        l.begin("a1", "third", 4).unwrap();
        let (gen, _) = l.run_begins("a1").unwrap();
        l.said(
            "a1",
            gen,
            Say::Prepared {
                model: "Third model".into(),
                window: None,
                note: None,
                short: None,
            },
        );
        l.said(
            "a1",
            gen,
            Say::Ended(Ended::Cut {
                partial: "par".into(),
                cut: Cut::Off,
            }),
        );
        let want: Vec<String> = {
            let c = l.chat("a1").unwrap();
            c.graph()
                .nodes()
                .iter()
                .filter(|n| n.role == Role::Assistant)
                .map(|n| c.reply_model(n.id).to_string())
                .collect()
        };
        assert_eq!(want, ["First model", "Second model", "Third model"]);
        drop(l);
        let mut l = Layer::new(&d);
        l.read();
        let c = l.open("a1").unwrap();
        let got: Vec<String> = c
            .graph()
            .nodes()
            .iter()
            .filter(|n| n.role == Role::Assistant)
            .map(|n| c.reply_model(n.id).to_string())
            .collect();
        assert_eq!(got, want, "not every reply shows the pin after a restart");
        assert_eq!(c.pinned, "First model");
        // Opened again, a later reply is still named for its own model.
        l.begin("a1", "fourth", 5).unwrap();
        answer(&mut l, "a1", "Fourth model", "four");
        let c = l.chat("a1").unwrap();
        let last = c
            .graph()
            .nodes()
            .iter()
            .rfind(|n| n.role == Role::Assistant)
            .unwrap()
            .id;
        assert_eq!(c.reply_model(last), "Fourth model");
        drop(l);
        let mut l = Layer::new(&d);
        l.read();
        let c = l.open("a1").unwrap();
        let got: Vec<String> = c
            .graph()
            .nodes()
            .iter()
            .filter(|n| n.role == Role::Assistant)
            .map(|n| c.reply_model(n.id).to_string())
            .collect();
        assert_eq!(
            got,
            ["First model", "Second model", "Third model", "Fourth model"]
        );
    }

    #[test]
    fn the_count_of_copied_nodes_is_kept_in_the_pin_and_older_builds_ignore_it() {
        let copy = Pin {
            model: "m".into(),
            role: None,
            end: None,
            replies: BTreeMap::new(),
            imported: Some(12),
        };
        let text = copy.encode();
        // The parser of the build before this one: three fields, then the names of replies, and
        // anything after is not read.
        let old = |t: &str| {
            let mut it = t.split('\u{1f}');
            (
                it.next().unwrap_or_default().to_string(),
                it.next().unwrap_or_default().to_string(),
                it.next().unwrap_or_default().to_string(),
                it.next().unwrap_or_default().to_string(),
            )
        };
        assert_eq!(
            old(&text),
            ("m".into(), String::new(), String::new(), String::new())
        );
        assert_eq!(Pin::parse(&text), copy);
        assert_eq!(Pin::parse(&text).imported, Some(12));
        // The first fields read as they always did.
        assert_eq!(Pin::parse(&text).model, "m");
        let named = Pin {
            replies: BTreeMap::from([(1, "Earlier reply".to_string())]),
            ..copy
        };
        assert_eq!(Pin::parse(&named.encode()), named);
        assert_eq!(Pin::parse("m\u{1f}\u{1f}").imported, None);
    }

    #[test]
    fn a_server_that_says_the_window_is_full_is_too_long_and_no_other_error_is() {
        use hideout_converse::openai::{error_from_body, AdapterError};
        // Recorded error bodies: LM Studio, llama.cpp's server, and the OpenAI shape.
        let bodies: [(u16, &str); 3] = [
            (400, r#"{"error":"Context size has been exceeded."}"#),
            (
                400,
                r#"{"error":{"code":400,"message":"the request exceeds the available context size, try increasing it","type":"exceed_context_size_error","n_prompt_tokens":9000,"n_ctx":8192}}"#,
            ),
            (
                400,
                r#"{"error":{"message":"This model's maximum context length is 8192 tokens.","type":"invalid_request_error"}}"#,
            ),
        ];
        for (status, body) in bodies {
            let e = StreamError::Server(error_from_body(status, body.as_bytes()));
            assert_eq!(failure_of(&e), Failure::ContextFull, "{body}");
        }
        // Other words, or another status, are what they were: a mention is not enough.
        for (status, body) in [
            (400, r#"{"error":"bad request"}"#),
            (400, r#"{"error":{"message":"invalid request"}}"#),
            (
                400,
                r#"{"error":{"message":"The requested context length 999999 is not supported by this model"}}"#,
            ),
            (
                400,
                r#"{"error":"Failed to load model: context length too large"}"#,
            ),
            (500, r#"{"error":"Context size has been exceeded."}"#),
        ] {
            let e = StreamError::Server(error_from_body(status, body.as_bytes()));
            assert_eq!(failure_of(&e), Failure::Offline, "{body}");
        }
        // A request over what the app sends is a conversation too long to send.
        assert_eq!(
            failure_of(&StreamError::Refused(AdapterError::TooLarge("x".into()))),
            Failure::ContextFull
        );
        // In a stream that had begun there is no status: the words decide.
        assert!(says_too_long(None, "Context size has been exceeded."));
        assert!(!says_too_long(None, "Model unloaded."));
        // A server error is not "too long", whatever it says.
        assert!(!says_too_long(Some(500), "Context size has been exceeded."));
        let busy = StreamError::Server(AdapterError::Server {
            status: Some(503),
            message: "context size".into(),
        });
        assert_eq!(failure_of(&busy), Failure::Overloaded);
        assert_eq!(
            Fail::of(&Failure::ContextFull).failure(),
            Failure::ContextFull
        );
        assert_eq!(Fail::parse(&Fail::TooLong.word()), Fail::TooLong);
    }

    #[test]
    fn the_pin_stays_readable_by_an_older_build_and_reads_an_older_value() {
        // No reply differs: byte for byte what the build before this one wrote.
        let plain = Pin {
            model: "m".into(),
            role: Some("deep".into()),
            end: Some((3, Saved::Cut(Cut::Stopped))),
            replies: BTreeMap::new(),
            imported: None,
        };
        assert_eq!(plain.encode(), "m\u{1f}deep\u{1f}3:stopped");
        assert_eq!(Pin::parse("m\u{1f}deep\u{1f}3:stopped"), plain);
        // Names differ: the older build reads its three fields and ignores the fourth.
        let named = Pin {
            replies: BTreeMap::from([(1, "Other".to_string())]),
            ..plain.clone()
        };
        let text = named.encode();
        assert_eq!(
            text.split('\u{1f}')
                .take(3)
                .collect::<Vec<_>>()
                .join("\u{1f}"),
            plain.encode()
        );
        assert_eq!(Pin::parse(&text), named);
        // Odd entries are dropped, the rest read.
        let p = Pin::parse("m\u{1f}\u{1f}\u{1f}x=y\u{1e}2=Two\u{1e}nonsense");
        assert_eq!(p.replies, BTreeMap::from([(2, "Two".to_string())]));
    }

    #[test]
    fn a_purge_runs_on_its_own_connection_and_a_retry_cannot_start_twice() {
        let d = dir("purgejob");
        let mut l = Layer::new(&d);
        chat(&mut l, "a1", None, "m");
        let Begun::Purge(p) = l.delete_begin("a1") else {
            panic!("a stored conversation is purged")
        };
        // Out of the list at once; the rows are still there until the purge runs.
        assert!(l.rows().is_empty());
        assert!(marker_free(&d, "hello a1", true));
        // A re-read while it runs doesn't call it owed.
        l.read();
        assert!(l.owed().is_empty());
        p.run().unwrap();
        assert_eq!(l.purged(&p, Ok(())), Deleted::Done("hello a1".into()));
        assert!(marker_free(&d, "hello a1", false));
        // A purge that failed is owed; one Try again at a time.
        chat(&mut l, "b2", None, "m");
        let Begun::Purge(p) = l.delete_begin("b2") else {
            panic!()
        };
        let failed = l.purged(
            &p,
            Err(StoreError::Io(std::io::Error::from(
                std::io::ErrorKind::PermissionDenied,
            ))),
        );
        assert!(matches!(failed, Deleted::Owed(ref o) if !o.again));
        let again = l.retry_begin("b2").expect("owed, so it can be tried again");
        assert_eq!(l.retrying(), vec!["b2"]);
        assert!(l.retry_begin("b2").is_none(), "already running");
        again.run().unwrap();
        assert_eq!(l.purged(&again, Ok(())), Deleted::Done("hello b2".into()));
        assert!(l.owed().is_empty());
        assert!(l.retrying().is_empty());
        assert!(marker_free(&d, "hello b2", false));
    }

    #[test]
    fn a_purge_never_makes_the_folder_or_the_file_and_says_so_as_an_owed_line() {
        let d = dir("nopurgefile");
        let mut l = Layer::new(&d);
        chat(&mut l, "a1", None, "m");
        let Begun::Purge(real) = l.delete_begin("a1") else {
            panic!()
        };
        // The database is not where the purge looks: nothing is made there.
        let at = d.join("elsewhere");
        let p = Purge {
            dir: at.clone(),
            ..real.clone()
        };
        let r = p.run();
        assert!(matches!(r, Err(StoreError::NotTombstoned(_))), "{r:?}");
        assert!(!at.exists(), "no folder, no file, no -wal or -shm");
        assert!(matches!(l.purged(&p, r), Deleted::Owed(o) if o.id == "a1"));
        assert_eq!(l.owed().len(), 1, "a line the page can say");
    }

    #[test]
    fn a_purge_that_resumed_another_clears_that_line() {
        let d = dir("stale");
        let mut l = Layer::new(&d);
        chat(&mut l, "a1", None, "m");
        chat(&mut l, "b2", None, "m");
        let Begun::Purge(pa) = l.delete_begin("a1") else {
            panic!()
        };
        let Begun::Purge(pb) = l.delete_begin("b2") else {
            panic!()
        };
        let denied = || StoreError::Io(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        l.purged(&pa, Err(denied()));
        l.purged(&pb, Err(denied()));
        assert_eq!(l.owed().len(), 2);
        // Opening a's purge connection resumed b's purge too.
        let again = l.retry_begin("a1").unwrap();
        again.run().unwrap();
        assert_eq!(l.purged(&again, Ok(())), Deleted::Done("hello a1".into()));
        assert!(
            l.owed().is_empty(),
            "b's line went with its purge: {:?}",
            l.owed()
        );
        assert!(marker_free(&d, "hello b2", false));
    }

    #[test]
    fn every_running_try_again_is_listed() {
        let d = dir("two-retries");
        let mut l = Layer::new(&d);
        chat(&mut l, "a1", None, "m");
        chat(&mut l, "b2", None, "m");
        let Begun::Purge(pa) = l.delete_begin("a1") else {
            panic!()
        };
        let Begun::Purge(pb) = l.delete_begin("b2") else {
            panic!()
        };
        let denied = || StoreError::Io(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        // The store can't be purged for either (a hook, as a read-only drive would).
        l.purged(&pa, Err(denied()));
        l.purged(&pb, Err(denied()));
        let _a = l.retry_begin("a1").unwrap();
        let _b = l.retry_begin("b2").unwrap();
        assert_eq!(l.retrying(), vec!["a1", "b2"]);
        assert_eq!(l.purges_running(), 2);
    }

    #[test]
    fn a_hold_at_the_moment_a_reply_completes_doesnt_make_it_stopped() {
        let d = dir("holdrace");
        let mut l = Layer::new(&d);
        chat(&mut l, "a1", None, "m");
        let (gen, _) = l.run_begins("a1").unwrap();
        l.hold();
        l.said(
            "a1",
            gen,
            Say::Ended(Ended::Complete {
                text: "whole".into(),
                used: Some(5),
                cut_input: false,
            }),
        );
        let c = l.chat("a1").unwrap();
        assert_eq!(c.cut, None);
        assert!(c.open_turn().is_none(), "finished and confirmed");
    }

    #[test]
    fn the_first_reason_a_drive_failed_stays() {
        let d = dir("reason");
        let mut l = Layer::new(&d);
        chat(&mut l, "a1", None, "m");
        l.lost(
            "a1",
            &StoreError::Io(std::io::Error::from_raw_os_error(112)),
        );
        assert_eq!(l.drive(), Some(Cant::Full));
        // A later write is refused because capture is off: that is not a new loss.
        l.save_meta("a1");
        l.lost("a1", &StoreError::Corrupt("later".into()));
        assert_eq!(l.drive(), Some(Cant::Full));
        assert_eq!(l.chat("a1").unwrap().off, Some(Cant::Full));
    }

    #[test]
    fn a_guard_open_at_a_crash_comes_back_open_in_the_layer() {
        use hideout_converse::guard::{ClearWhy, Record};
        let d = dir("guard-crash");
        let mut l = Layer::new(&d);
        chat(&mut l, "a1", None, "m");
        {
            let Layer { rec, chats, .. } = &mut l;
            let c = chats.get_mut("a1").unwrap().convo.as_mut().unwrap();
            for k in ["t1", "t2"] {
                rec.record_guard(
                    c,
                    Record::Open {
                        key: k.into(),
                        turn: Some(0),
                        class: "command".into(),
                        target: "npm test".into(),
                        detail: String::new(),
                    },
                )
                .unwrap();
            }
            rec.clear_guard(c, "t2", ClearWhy::Answered).unwrap();
            rec.record_unasked(c, "t3", &["t1".to_string()]).unwrap();
        }
        assert!(l.chat("a1").unwrap().guards().is_open("t1"));
        // The process is gone: nothing clears a guard, nothing runs again.
        std::mem::forget(l);
        let mut l = Layer::new(&d);
        l.read();
        let g = l.open("a1").unwrap().guards().clone();
        assert!(g.is_open("t1") && g.is_stopped("t1"));
        assert!(!g.is_open("t2"));
        assert_eq!(g.open().len(), 1);
        // Opening it again, and deleting it, leave nothing behind.
        assert!(matches!(l.delete("a1"), Deleted::Done(_)));
        assert!(marker_free(&d, "npm test", false));
    }
}
