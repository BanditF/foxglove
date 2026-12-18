// SPDX-License-Identifier: MIT
//! The Modules page, the hub's one page of its own (contract §2.1 job 2): every installed module
//! with its name, version, state in plain words (docs/hideout-supervisor-ux.md, column **M**),
//! one main button for the state and **Open**. In safe mode the banner with **Start normally**
//! and **Find the module that breaks Hideout** comes first (§7.10); during that search the
//! shell's bar takes its place, the rows say on or off for the round and Turn on / Turn off are
//! locked (#1033). With nothing installed it shows the empty state. Generic only: it names
//! no module (§2.2). The rows and their drawing live in `hideout_shell::modules_list`.
#![cfg_attr(not(windows), allow(dead_code))]

/// The page's id and title, kept apart from egui so they test window-free.
pub const ID: &str = "hub.modules";
pub const TITLE: &str = hideout_shell::modules_list::TITLE;

#[cfg(windows)]
use hideout_supervisor::data_choice::{DataChoice, DataRule};
#[cfg(windows)]
use hideout_supervisor::driver::{TurnAsk, TurnDone, Turned};

/// Where the page reads facts from (the router's cache); `None` on a hub without a router.
#[cfg(windows)]
pub type Facts = Box<dyn Fn(&str) -> Option<serde_json::Value>>;

/// What the page's buttons ask of the supervisor (Start normally, the ladder, Turn on); `None`
/// on a hub without one. Turn on answers why a module wasn't turned on; Turn off, why the off
/// wasn't saved (the module is stopped all the same).
#[cfg(windows)]
pub trait Actions {
    fn start_normally(&self);
    fn start_again(&self, id: &str);
    fn start_with_defaults(&self, id: &str);
    fn go_back(&self, id: &str);
    fn turn_off(&self, id: &str) -> Result<(), String>;
    fn turn_on(&self, id: &str) -> Result<(), String>;
    /// Whether the last refused turn on of `id` was a held settings file. Says so once.
    fn take_on_busy(&self, _id: &str) -> bool {
        false
    }
    /// [`Actions::turn_off`] from the page (#1553): a held settings file isn't waited for.
    /// [`TurnAsk::Saving`]: `done` gets the answer, on another thread. Fakes answer at once.
    fn ask_turn_off(&self, id: &str, _done: TurnDone) -> TurnAsk {
        TurnAsk::Now(match self.turn_off(id) {
            Ok(()) => Turned::Saved,
            Err(why) => Turned::Refused { why, busy: false },
        })
    }
    /// [`Actions::turn_on`] from the page, as [`Actions::ask_turn_off`].
    fn ask_turn_on(&self, id: &str, _done: TurnDone) -> TurnAsk {
        TurnAsk::Now(match self.turn_on(id) {
            Ok(()) => Turned::Saved,
            Err(why) => Turned::Refused {
                why,
                busy: self.take_on_busy(id),
            },
        })
    }
    /// Whether a choice for `id` still waits to be saved: its row says "Saving\u{2026}".
    fn saving(&self, _id: &str) -> bool {
        false
    }
    /// Whether a Turn off of `id` is not settled yet: no follow-on start is tried then.
    fn off_pending(&self, _id: &str) -> bool {
        false
    }
    /// The number of the user's latest choice for `id`: an answer to an older one is stale.
    fn latest_choice(&self, _id: &str) -> u64 {
        0
    }
    /// A hand-over begins: the row is saved as on without starting it and held, so a hub that
    /// restarts before the app started brings it up. Fakes may do nothing.
    fn begin_hand_over(&self, _id: &str) -> Result<(), String> {
        Ok(())
    }
    /// Whether `id` is stopped with its Off unsaved.
    fn off_held(&self, _id: &str) -> bool {
        false
    }
    /// The hand-over ended; `went` false saves the row back as off.
    fn end_hand_over(&self, _id: &str, _went: bool) -> bool {
        true
    }
    /// Whether safe mode holds the app (#1517): it can't be started, so an Allow only saves it
    /// as on, and its own copy is left alone.
    fn held(&self, _id: &str) -> bool {
        false
    }
    /// [`Actions::held`] as a handle the Allow dialog asks. `None`: nothing is ever held.
    fn held_lookup(&self) -> Option<crate::permission_actions::HeldLookup> {
        None
    }
    /// How an app's update waits, as a handle the permissions ask (#1561). `None`: no update
    /// ever waits.
    fn update_lookup(&self) -> Option<crate::permission_actions::UpdateLookup> {
        None
    }
    /// Turn on as a handle any thread can call, so a hand-over's worker can start the app itself
    /// when its copy has gone (the page may not be on screen then). `None`: the page starts it.
    fn starter(&self) -> Option<crate::permission_actions::Starter> {
        None
    }
    /// The apps the startup pass held because a copy of them is open on its own (#1703): the
    /// page hands each over. Each is listed once.
    fn held_at_start(&self) -> Vec<String> {
        Vec::new()
    }
    /// A withdrawn module's Check for updates (#1026).
    fn check_for_updates(&self, id: &str);
    /// Update ready's Force (§7.6).
    fn force_update(&self, id: &str);
    /// Review on "Update waiting for you" after the user's Allow: the swap runs.
    fn review(&self, _id: &str) {}
    /// **Restart** on a running app whose rebuilds are kept
    /// ([`hideout_supervisor::driver::Supervisor::restart`]).
    fn restart(&self, _id: &str) {}
    /// "Remove from Hideout..." after the user's confirm: the module is stopped if it runs
    /// and the registry forgets it ([`hideout_supervisor::driver::Supervisor::remove`]).
    /// Its own settings and files are never deleted. `choice`: what the user picked for the data
    /// Hideout kept for it (the app's `[lifecycle] data` policy may still keep it).
    fn remove(&self, _id: &str, _choice: DataChoice) -> Result<(), String> {
        Err("no supervisor in this hub".into())
    }
    /// What the confirm may offer for the app's data: a choice, none because its maker keeps the
    /// data, or none because its rule can't be read (the data then stays, and the page says so).
    fn data_rule(&self, _id: &str) -> DataRule {
        DataRule::Asks
    }
    /// The page Update Hideout opens for `id` (#991): its catalog's release page, else the
    /// releases page. `None`: the releases page.
    fn update_hideout_url(&self, _id: &str) -> Option<String> {
        None
    }
    /// Asks, off the page's thread, whether any secret is saved for `id`. `answer` takes
    /// `None` when that can't be told; it may never be called.
    fn ask_saved_secrets(&self, _id: &str, _answer: Box<dyn FnOnce(Option<bool>) + Send>) {}
    /// What became of `id` after a Remove or a Finish removing that did not work.
    fn remove_failure(&self, _id: &str) -> hideout_shell::modules_list::RemoveFailure {
        hideout_shell::modules_list::RemoveFailure::Kept
    }
    /// Whether the last Remove of `id` ended because the app was added again while it ran.
    /// Answers `true` once.
    fn added_again(&self, _id: &str) -> bool {
        false
    }
    /// Whether the last Remove of `id` could not finish because the list of apps was being
    /// saved. Answers `true` once.
    fn list_busy(&self, _id: &str) -> bool {
        false
    }
    /// "Finish removing" for an app that was removed while the rest of its Remove failed.
    /// `adopted`: what the app was when the user confirmed the Remove. `choice`: the one the
    /// Remove went with; when its data was kept this retries only the delete.
    fn finish_removal(
        &self,
        _id: &str,
        _adopted: bool,
        _choice: DataChoice,
    ) -> Result<(), hideout_shell::modules_list::RemoveFailure> {
        Err(hideout_shell::modules_list::RemoveFailure::Kept)
    }
}

/// What became of `id` after a Remove that did not work, from two files of the hub folder
/// `home`: the saved list of apps first (`inventory.json` alone), then the settings file.
#[cfg(windows)]
fn remove_failure_at(
    home: &std::path::Path,
    id: &str,
) -> hideout_shell::modules_list::RemoveFailure {
    use hideout_shell::modules_list::RemoveFailure;
    let folder = home.display().to_string();
    let Some(listed) = hideout_registry::listed_now(home, id) else {
        return RemoveFailure::ListNotRead { folder };
    };
    let settings_unread = !matches!(
        hideout_registry::hub_config::HubConfig::load(&home.join("hideout.toml")),
        Ok(Ok(_))
    );
    if !listed {
        RemoveFailure::Gone {
            folder,
            settings_unread,
        }
    } else if settings_unread {
        RemoveFailure::SettingsNotRead { folder }
    } else {
        RemoveFailure::Kept
    }
}

/// `seen`, what the saved files show, after a try that found the list busy: that is the reason
/// to give once the app's record is gone. An app still listed, or a list that can't be read,
/// keeps its own.
#[cfg(windows)]
fn busy_if_gone(
    seen: hideout_shell::modules_list::RemoveFailure,
) -> hideout_shell::modules_list::RemoveFailure {
    use hideout_shell::modules_list::RemoveFailure;
    match seen {
        RemoveFailure::Gone { folder, .. } => RemoveFailure::Busy { folder },
        other => other,
    }
}

/// What the card says after a Finish removing of `id` that did not finish: the supervisor's
/// reason where the card has words for it, else what the files of the hub folder `home` show.
#[cfg(windows)]
fn finish_failure(
    home: &std::path::Path,
    id: &str,
    why: &hideout_supervisor::driver::NotFinished,
) -> hideout_shell::modules_list::RemoveFailure {
    use hideout_shell::modules_list::RemoveFailure;
    use hideout_supervisor::driver::NotFinished;
    match why {
        NotFinished::SecretsKept(_) => RemoveFailure::SecretsKept,
        NotFinished::ListNotRead => RemoveFailure::ListNotRead {
            folder: home.display().to_string(),
        },
        NotFinished::ListBusy => busy_if_gone(remove_failure_at(home, id)),
        NotFinished::DataKept(said) => RemoveFailure::DataKept {
            folder: home.display().to_string(),
            why: if said == hideout_supervisor::driver::DATA_NOT_CHECKED {
                hideout_shell::modules_list::DataWhy::NotChecked
            } else {
                data_why(home, id)
            },
        },
        NotFinished::Other(_) => remove_failure_at(home, id),
    }
}

/// Why `id`'s data was kept after a delete that was asked for: a link in the way (the card names
/// only the app's own folder, or none, and offers no retry), else a file in use (Finish removing
/// tries again).
#[cfg(windows)]
fn data_why(home: &std::path::Path, id: &str) -> hideout_shell::modules_list::DataWhy {
    use hideout_registry::app_data::DataLink;
    use hideout_shell::modules_list::DataWhy;
    match hideout_registry::Registry::open_to_read_from_env(home)
        .ok()
        .and_then(|reg| reg.data_link_in_way(id))
    {
        Some(DataLink::Own(folder)) => DataWhy::Link(folder.display().to_string()),
        Some(DataLink::Shared) => DataWhy::SharedLink,
        None => DataWhy::InUse,
    }
}

/// What the update note adds when `id` of the hub folder `home` was registered as another
/// addition than `before` and its new file declares secrets, or the file before it did
/// (`declared`). Nothing when that can't be told.
#[cfg(windows)]
fn secrets_note(
    home: &std::path::Path,
    before: Option<Option<String>>,
    declared: bool,
    id: &str,
    name: Option<&str>,
) -> Option<String> {
    use crate::discover::words;
    let after = hideout_registry::secrets_addition(home, id).ok()?;
    if before? == after {
        return None;
    }
    let manifest = hideout_registry::Registry::open_from_env(home)
        .ok()?
        .manifest(id)?;
    if manifest.secrets.is_empty() {
        return declared.then(|| words::SECRETS_BEFORE_NONE.to_string());
    }
    // Settings is reached through an app's page only: other panels lead nowhere.
    let has_page = manifest
        .panels
        .iter()
        .any(|p| p.slot == hideout_contract::module::Slot::Page);
    Some(if has_page {
        words::SECRETS_BEFORE_PAGE.to_string()
    } else {
        words::secrets_before_no_page(name)
    })
}

#[cfg(windows)]
impl Actions for hideout_supervisor::driver::Supervisor {
    fn start_normally(&self) {
        hideout_supervisor::driver::Supervisor::start_normally(self)
    }
    fn start_again(&self, id: &str) {
        hideout_supervisor::driver::Supervisor::start_again(self, id)
    }
    fn start_with_defaults(&self, id: &str) {
        hideout_supervisor::driver::Supervisor::start_with_defaults(self, id)
    }
    fn go_back(&self, id: &str) {
        hideout_supervisor::driver::Supervisor::go_back(self, id)
    }
    fn turn_off(&self, id: &str) -> Result<(), String> {
        hideout_supervisor::driver::Supervisor::turn_off(self, id)
    }
    fn turn_on(&self, id: &str) -> Result<(), String> {
        hideout_supervisor::driver::Supervisor::turn_on(self, id)
    }
    fn take_on_busy(&self, id: &str) -> bool {
        hideout_supervisor::driver::Supervisor::take_on_busy(self, id)
    }
    fn ask_turn_off(&self, id: &str, done: TurnDone) -> TurnAsk {
        hideout_supervisor::driver::Supervisor::ask_turn_off(self, id, done)
    }
    fn ask_turn_on(&self, id: &str, done: TurnDone) -> TurnAsk {
        hideout_supervisor::driver::Supervisor::ask_turn_on(self, id, done)
    }
    fn saving(&self, id: &str) -> bool {
        hideout_supervisor::driver::Supervisor::saving(self, id).is_some()
    }
    fn off_pending(&self, id: &str) -> bool {
        hideout_supervisor::driver::Supervisor::off_pending(self, id)
    }
    fn latest_choice(&self, id: &str) -> u64 {
        hideout_supervisor::driver::Supervisor::latest_choice(self, id)
    }
    fn begin_hand_over(&self, id: &str) -> Result<(), String> {
        hideout_supervisor::driver::Supervisor::begin_hand_over(self, id)
    }
    fn off_held(&self, id: &str) -> bool {
        self.off_unsaved(id).is_some()
    }
    fn end_hand_over(&self, id: &str, went: bool) -> bool {
        hideout_supervisor::driver::Supervisor::end_hand_over(self, id, went)
    }
    fn held_at_start(&self) -> Vec<String> {
        hideout_supervisor::driver::Supervisor::held_at_start(self)
    }
    fn starter(&self) -> Option<crate::permission_actions::Starter> {
        let me = self.clone();
        Some(std::sync::Arc::new(move |id: &str| {
            // The user's Off won: the page is told so, and shows nothing as started.
            hideout_supervisor::driver::Supervisor::start_after_hand_over(&me, id)
                .unwrap_or_else(|| Err(hideout_supervisor::driver::OFF_PENDING.into()))
        }))
    }
    fn held(&self, id: &str) -> bool {
        hideout_supervisor::driver::Supervisor::held(self, id)
    }
    fn held_lookup(&self) -> Option<crate::permission_actions::HeldLookup> {
        let me = self.clone();
        Some(std::sync::Arc::new(move |id: &str| {
            hideout_supervisor::driver::Supervisor::held(&me, id)
        }))
    }
    fn update_lookup(&self) -> Option<crate::permission_actions::UpdateLookup> {
        let me = self.clone();
        Some(std::sync::Arc::new(move |id: &str| {
            hideout_supervisor::driver::Supervisor::staged_update(&me, id)
        }))
    }
    fn check_for_updates(&self, id: &str) {
        hideout_supervisor::driver::Supervisor::check_for_updates(self, id)
    }
    fn force_update(&self, id: &str) {
        hideout_supervisor::driver::Supervisor::force_update(self, id)
    }
    fn review(&self, id: &str) {
        hideout_supervisor::driver::Supervisor::review(self, id)
    }
    fn restart(&self, id: &str) {
        hideout_supervisor::driver::Supervisor::restart(self, id)
    }
    fn remove(&self, id: &str, choice: DataChoice) -> Result<(), String> {
        hideout_supervisor::driver::Supervisor::remove(self, id, Some(choice))
    }
    fn data_rule(&self, id: &str) -> DataRule {
        hideout_supervisor::driver::Supervisor::data_rule(self, id)
    }
    fn update_hideout_url(&self, id: &str) -> Option<String> {
        Some(hideout_supervisor::driver::Supervisor::update_hideout_url(
            self, id,
        ))
    }
    fn ask_saved_secrets(&self, id: &str, answer: Box<dyn FnOnce(Option<bool>) + Send>) {
        let listing = hideout_supervisor::driver::Supervisor::secret_listing(self, id);
        let asked = id.to_string();
        // A listing that never answers keeps the confirm at its "any secrets" words.
        let started = std::thread::Builder::new()
            .name("secret-names".into())
            .spawn(move || {
                let found = listing().map_err(|why| {
                    log::warn!("Modules page: {asked}: its saved secret names: {why}")
                });
                answer(found.ok().map(|names| !names.is_empty()));
            });
        if let Err(why) = started {
            log::warn!("Modules page: {id}: its saved secret names: {why}");
        }
    }
    fn remove_failure(&self, id: &str) -> hideout_shell::modules_list::RemoveFailure {
        if hideout_supervisor::driver::Supervisor::take_data_kept(self, id) {
            let checked = !hideout_supervisor::driver::Supervisor::take_data_not_checked(self, id);
            return hideout_shell::modules_list::RemoveFailure::DataKept {
                folder: self.home().display().to_string(),
                why: if checked {
                    data_why(self.home(), id)
                } else {
                    hideout_shell::modules_list::DataWhy::NotChecked
                },
            };
        }
        remove_failure_at(self.home(), id)
    }
    fn added_again(&self, id: &str) -> bool {
        hideout_supervisor::driver::Supervisor::take_added_again(self, id)
    }
    fn list_busy(&self, id: &str) -> bool {
        hideout_supervisor::driver::Supervisor::take_list_busy(self, id)
    }
    fn finish_removal(
        &self,
        id: &str,
        adopted: bool,
        choice: DataChoice,
    ) -> Result<(), hideout_shell::modules_list::RemoveFailure> {
        hideout_supervisor::driver::Supervisor::finish_removal(self, id, adopted, Some(choice))
            .map_err(|why| {
                log::warn!("Modules page: {id}: its removal is not finished ({why:?})");
                finish_failure(self.home(), id, &why)
            })
    }
}

#[cfg(windows)]
pub struct ModulesPage {
    pub installed: Vec<hideout_shell::modules_list::Installed>,
    pub facts: Option<Facts>,
    pub actions: Option<Box<dyn Actions>>,
    /// The hub's closes turned safe mode on at this start (`run\hub-run.json`), so the banner
    /// names that cause; a hand-set flag reads neutral.
    pub safe_by_closes: bool,
    /// Finding the module that breaks Hideout (#1033); `None` on a second hub.
    pub finder: Option<hideout_supervisor::finder::Finder>,
    /// A newer list from the inventory watch (#1054.1); `None` on a second hub.
    pub fresh: Option<Fresh>,
    /// The keyboard grant's row, header line and dialog (#1155-B); `None` on a second hub.
    pub grant: Option<crate::keyboard_actions::GrantUi>,
    /// The module permission dialog, header lines and sections (#1178); `None` on a second hub.
    pub perm: Option<crate::permission_actions::PermUi>,
    /// The Found card and Add an app… (slice 5); `None` on a second hub.
    pub discover: Option<crate::discover::DiscoverUi>,
    restarts: hideout_shell::modules_list::Restarts,
    /// The Done card after the user's Allow started an app (first-run FR4).
    done: hideout_shell::done_card::Done,
    /// The Remove confirm: the row menu asks, only the confirm's Remove removes.
    ask: hideout_shell::modules_list::RemoveAsk,
    /// Which rebuild restarts were already told, by module id (the fact's value), so a redraw,
    /// a search or a reopened window doesn't say one twice.
    told: Told,
    /// Apps this page turned off for an update (from the card's or the row's Turn off): they
    /// turn back on after it. Memory of this window only: lost when Hideout restarts, so an
    /// update after a restart never turns an app on that the user then has off.
    off_for_update: std::collections::HashSet<String>,
    /// The app whose row takes the keyboard focus on the next draw (after an update).
    focus_row: Option<String>,
    /// Hand-overs that end without a Done card: held by the startup pass, or a plain Turn on
    /// beside an open copy.
    no_card: std::collections::HashSet<String>,
    /// The host strip's control (slice 8 F15): the line of entries Hideout keeps running.
    /// `None` on a second hub.
    host: Option<crate::host_ui::SharedHost>,
}

/// The announcements the page hands the shell, and what it already told.
#[derive(Default)]
struct Told {
    /// The first frame only learns what is there; a restart from before isn't news.
    seeded: bool,
    by_id: std::collections::BTreeMap<String, String>,
    said: Vec<String>,
}

/// The Modules page's list as the inventory watch last read it (#1054.1): the watch thread
/// puts a list in when it differs from the last one, and the page takes it at its next frame,
/// so a removed module's row goes and an installed one's comes without a restart.
#[cfg(windows)]
#[derive(Clone, Default)]
pub struct Fresh(std::sync::Arc<std::sync::Mutex<FreshInner>>);

#[cfg(windows)]
#[derive(Default)]
struct FreshInner {
    last: Option<Vec<hideout_shell::modules_list::Installed>>,
    waiting: bool,
    /// Modules whose Remove failed after they stopped (the supervisor says so).
    failed: Vec<String>,
    /// The record of programs outside Hideout changed since the page last read it (#1470).
    tools: bool,
    /// The newest program whose file changed, so its record went.
    tool_voided: Option<String>,
    /// Answers to "is a secret saved for this app" the page has not taken yet.
    stored: Vec<(String, Option<bool>)>,
    /// Answers to a Turn on or Turn off that waited for the settings file (#1553).
    turned: Vec<Answer>,
    /// Apps whose own file is to be read again: a rebuild settled, or its page came on screen.
    looks: Vec<String>,
    /// Of those, the apps whose rebuild settled: a changed file that asks for nothing new is
    /// used at once (slice 8b).
    settled: Vec<String>,
    /// Asks for a frame after an answer arrived from another thread.
    waker: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}

/// The answer to a waiting choice, until the page takes it.
#[cfg(windows)]
struct Answer {
    id: String,
    does: hideout_shell::modules_list::Does,
    /// The choice's number.
    nth: u64,
    turned: Turned,
    /// A newer list of apps came after it: the list says what is on.
    listed: bool,
}

/// A choice's `done` that quitting waits for, until it is answered or dropped (#1553).
#[cfg(windows)]
fn counted(done: impl FnOnce(u64, Turned) + Send + 'static) -> TurnDone {
    counted_in(&hideout_shell::settings_writer::Unfinished::process(), done)
}

#[cfg(windows)]
fn counted_in(
    saves: &std::sync::Arc<hideout_shell::settings_writer::Unfinished>,
    done: impl FnOnce(u64, Turned) + Send + 'static,
) -> TurnDone {
    let unfinished = saves.begin();
    Box::new(move |nth, turned| {
        let _unfinished = unfinished;
        done(nth, turned);
    })
}

#[cfg(windows)]
impl Fresh {
    /// A list read just now; answers whether it differs from the last one put (the page then
    /// needs a frame).
    pub fn put(&self, list: Vec<hideout_shell::modules_list::Installed>) -> bool {
        let mut f = self.0.lock().unwrap();
        if f.last.as_ref() == Some(&list) {
            return false;
        }
        f.last = Some(list);
        f.waiting = true;
        f.turned.iter_mut().for_each(|a| a.listed = true);
        true
    }

    /// A Remove that waited for the module to stop did not work; answers whether the page
    /// needs a frame (always).
    pub fn put_failed(&self, id: &str) -> bool {
        self.0.lock().unwrap().failed.push(id.into());
        true
    }

    /// The record of programs outside Hideout was written; `voided` is the path of a program
    /// whose file changed.
    pub fn put_tools(&self, voided: Option<&str>) {
        let mut f = self.0.lock().unwrap();
        f.tools = true;
        if let Some(path) = voided {
            f.tool_voided = Some(path.to_string());
        }
    }

    /// Whether that record changed since the last take, with the newest voided path.
    pub(crate) fn take_tools(&self) -> Option<Option<String>> {
        let mut f = self.0.lock().unwrap();
        std::mem::take(&mut f.tools).then(|| f.tool_voided.take())
    }

    /// How the page is woken for an answer put from a thread that has no way to.
    pub fn set_waker(&self, wake: impl Fn() + Send + Sync + 'static) {
        self.0.lock().unwrap().waker = Some(std::sync::Arc::new(wake));
    }

    /// The own file of the app `id` is to be read again; wakes the page.
    pub(crate) fn put_look(&self, id: &str) {
        let wake = {
            let mut f = self.0.lock().unwrap();
            f.looks.push(id.into());
            f.waker.clone()
        };
        if let Some(wake) = wake {
            wake();
        }
    }

    fn take_looks(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap().looks)
    }

    /// A rebuild of the app `id` settled: its own file is read again, and a change that asks for
    /// nothing new is used without a press (slice 8b). Wakes the page.
    pub(crate) fn put_settled(&self, id: &str) {
        self.0.lock().unwrap().settled.push(id.into());
        self.put_look(id);
    }

    fn take_settled(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap().settled)
    }

    /// Whether a secret is saved for `id`, as far as that could be told; wakes the page.
    pub(crate) fn put_stored(&self, id: &str, stored: Option<bool>) {
        let wake = {
            let mut f = self.0.lock().unwrap();
            f.stored.push((id.into(), stored));
            f.waker.clone()
        };
        if let Some(wake) = wake {
            wake();
        }
    }

    /// Where a waiting Turn on or Turn off puts its answer; wakes the page.
    fn turned_done(&self, id: &str, does: hideout_shell::modules_list::Does) -> TurnDone {
        let (fresh, id) = (self.clone(), id.to_string());
        counted(move |nth, turned| {
            let wake = {
                let mut f = fresh.0.lock().unwrap();
                f.turned.push(Answer {
                    id,
                    does,
                    nth,
                    turned,
                    listed: false,
                });
                f.waker.clone()
            };
            if let Some(wake) = wake {
                wake();
            }
        })
    }

    fn take_turned(&self) -> Vec<Answer> {
        std::mem::take(&mut self.0.lock().unwrap().turned)
    }

    pub(crate) fn take_stored(&self) -> Vec<(String, Option<bool>)> {
        std::mem::take(&mut self.0.lock().unwrap().stored)
    }

    pub(crate) fn take_failed(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap().failed)
    }

    /// The list put since the last take, if any.
    pub(crate) fn take(&self) -> Option<Vec<hideout_shell::modules_list::Installed>> {
        let mut f = self.0.lock().unwrap();
        if !std::mem::take(&mut f.waiting) {
            return None;
        }
        f.last.clone()
    }
}

#[cfg(windows)]
impl ModulesPage {
    /// Whether the hub is in safe mode (the banner shows).
    fn safe_mode(&self) -> bool {
        self.facts
            .as_ref()
            .and_then(|f| f("hub.safe_mode"))
            .and_then(|v| v.as_bool())
            == Some(true)
    }

    /// The page Update Hideout would open for `id` (#991, §7.8 v1.11, gap 6): the `hideout-v*`
    /// release its catalog names when that page is allowed, else none: no web page opens.
    fn update_page(&self, id: &str) -> Option<String> {
        let url = self
            .actions
            .as_deref()
            .and_then(|a| a.update_hideout_url(id));
        hideout_shell::update_page(url.as_deref().unwrap_or("")).map(String::from)
    }

    /// Carries out a click. Open, Update Hideout and a Turn on that waits for the permission
    /// dialog leave the page (the module's page, the releases page).
    fn on_click(&mut self, click: hideout_shell::modules_list::Click) {
        use hideout_shell::modules_list::{Click, Does};
        if let Click::Primary(id, Does::TurnOn | Does::StartAgainOn) = &click {
            if self.turn_on_beside_copy(id) {
                return;
            }
        }
        let id = match &click {
            Click::Open(id) | Click::Primary(id, _) => Some(id.clone()),
            Click::StartNormally
            | Click::FindCulprit
            | Click::CopyDiagnostics
            | Click::AskRemove(_)
            | Click::Remove(_)
            | Click::PickData(_)
            | Click::CancelRemove
            | Click::DismissRemove(_)
            | Click::FinishRemove(_)
            | Click::DismissLeftover(_) => None,
        };
        let a = self.actions.as_deref();
        let open = match click {
            Click::Open(_) => true,
            Click::StartNormally => {
                match a {
                    Some(a) => a.start_normally(),
                    None => log::warn!("Start normally: no supervisor in this hub"),
                }
                false
            }
            Click::FindCulprit => {
                match &self.finder {
                    Some(f) => f.begin(),
                    None => log::warn!("Find the module: no supervisor in this hub"),
                }
                false
            }
            // Copied by the page itself (it has the egui context).
            Click::CopyDiagnostics => false,
            Click::AskRemove(id) => {
                self.ask.ask(&id);
                // An app whose data always stays, or whose rule can't be read, shows no choice.
                if let Some(a) = a {
                    self.ask.set_rule(&id, a.data_rule(&id));
                }
                if let (Some(a), Some(fresh)) = (a, self.fresh.clone()) {
                    let asked = id.clone();
                    a.ask_saved_secrets(
                        &id,
                        Box::new(move |stored| fresh.put_stored(&asked, stored)),
                    );
                }
                false
            }
            Click::FinishRemove(id) => {
                self.finish_removal(&id);
                false
            }
            Click::DismissLeftover(id) => {
                self.ask.close_leftover(&id);
                false
            }
            Click::CancelRemove => {
                self.ask.cancel();
                false
            }
            // Only the user's pick on a radio; nothing is removed by it.
            Click::PickData(choice) => {
                self.ask.set_choice(choice);
                false
            }
            Click::DismissRemove(id) => {
                self.ask.clear(&id);
                false
            }
            Click::Remove(id) => {
                self.remove_confirmed(&id);
                false
            }
            Click::Primary(id, does) => match (does, a) {
                (Does::UpdateHub, _) => {
                    hideout_shell::open_update_page_at(
                        self.update_page(&id).as_deref().unwrap_or(""),
                    );
                    false
                }
                // Go to <module>: the root's page (root cause once, §7.8).
                (Does::GoTo, _) => {
                    let root = self
                        .facts
                        .as_ref()
                        .and_then(|f| f(&format!("module.{id}.waiting")))
                        .and_then(|v| v.as_str().map(String::from));
                    if let Some(r) = root {
                        hideout_shell::open_module(&r);
                    }
                    false
                }
                // The permission dialog (§6.4) opens on the user's click; without a hub that
                // holds the router there is none, and the module's page opens as before.
                (Does::Review, _) => match self.perm.as_mut() {
                    Some(p) => {
                        // A kept app whose file changed is already on: Allow only adds (#1465).
                        let how = if p.kept_changed(&id) {
                            crate::permission_actions::Opener::More
                        } else {
                            crate::permission_actions::Opener::Review
                        };
                        p.open(&id, how);
                        false
                    }
                    None => true,
                },
                // The same act as the Found card's Update in Hideout: register the changed file
                // again, then the Allow dialog. Apps stays.
                (Does::UpdateInHideout, _) => {
                    self.update_in_hideout(&id);
                    false
                }
                (Does::Force, Some(a)) => {
                    a.force_update(&id);
                    false
                }
                (_, None) => true,
                (Does::StartAgain | Does::TryAgain, Some(a)) => {
                    a.start_again(&id);
                    false
                }
                // The result shows under the row (and on the module's page), so Apps stays.
                (Does::CheckUpdates, Some(a)) => {
                    a.check_for_updates(&id);
                    false
                }
                (Does::StartDefaults, Some(a)) => {
                    a.start_with_defaults(&id);
                    false
                }
                (Does::GoBack, Some(a)) => {
                    a.go_back(&id);
                    false
                }
                (Does::Restart, Some(a)) => {
                    a.restart(&id);
                    // The button goes while the app restarts: the row keeps the focus.
                    self.focus_row = Some(id);
                    false
                }
                // A held settings file is not waited for here (#1553): the row says
                // "Saving\u{2026}" and the answer comes to `rows`.
                (does @ (Does::TurnOff | Does::TurnOn | Does::StartAgainOn), Some(a)) => {
                    // The next try: the row's earlier line goes, however this one ends.
                    self.ask.clear_turn_on_failed(&id);
                    if let Some(d) = self.discover.as_mut() {
                        if d.state.update_after_off.take_if(|p| *p == id).is_some() {
                            d.state.pressed = None;
                        }
                    }
                    let done: TurnDone = match &self.fresh {
                        Some(fresh) => fresh.turned_done(&id, does),
                        None => counted(|_, _| {}),
                    };
                    // A Turn off of a changed app is the first step of its update: it turns back on
                    // after it, when nothing waits for an OK.
                    let asked = match does {
                        Does::TurnOff => a.ask_turn_off(&id, done),
                        _ => a.ask_turn_on(&id, done),
                    };
                    // Set after the answer came back: a refused stop is no first step.
                    if does == Does::TurnOff
                        && self.has_update(&id)
                        && matches!(
                            asked,
                            TurnAsk::Saving
                                | TurnAsk::Now(hideout_supervisor::driver::Turned::Saved)
                        )
                    {
                        self.off_for_update.insert(id.clone());
                    }
                    match asked {
                        TurnAsk::Now(turned) => self.turned(&id, does, turned, false),
                        TurnAsk::Saving => false,
                    }
                }
            },
        };
        if let (true, Some(id)) = (open, id) {
            hideout_shell::open_module(&id);
        }
    }

    /// The answer to a Turn on or Turn off of `id`; true: the app's page is to open. `late`:
    /// it waited for the settings file, so a refusal stays on this page, under the row, and no
    /// dialog opens by itself.
    fn turned(
        &mut self,
        id: &str,
        does: hideout_shell::modules_list::Does,
        turned: Turned,
        late: bool,
    ) -> bool {
        use hideout_shell::modules_list::Does;
        // A try that didn't end in "saved" may still have saved something (#1644).
        if does != Does::TurnOff && matches!(turned, Turned::Lost | Turned::Refused { .. }) {
            self.show_saved(id);
        }
        let (why, busy) = match turned {
            // A later choice has its own answer.
            Turned::Superseded => return false,
            Turned::Saved => {
                match does {
                    Does::TurnOff => self.set_enabled(id, false),
                    Does::StartAgainOn => self.after_start(id, Ok(())),
                    _ => {
                        self.set_enabled(id, true);
                        // The legacy module's keyboard grant asks on the user's own Turn on.
                        if id == crate::keyboard_actions::MODULE {
                            if let Some(g) = self.grant.as_mut() {
                                g.after_turn_on();
                            }
                        }
                    }
                }
                return false;
            }
            // An Off that isn't saved stays on in the list (#1553): the row draws it as
            // stopped from the supervisor's fact, and the supervisor logs why.
            _ if does == Does::TurnOff => return false,
            Turned::Lost => {
                let line = hideout_shell::dev_settings::UNFINISHED;
                self.ask.set_turn_on_failed(id, line.into());
                return false;
            }
            Turned::Refused { why, busy } => (why, busy),
        };
        // Waiting for the user's OK: the dialog opens (Allow then turns it on).
        if !late && self.perm.as_ref().is_some_and(|p| p.needs_ok(id)) {
            if let Some(p) = self.perm.as_mut() {
                p.open(id, crate::permission_actions::Opener::TurnOn);
            }
            return false;
        }
        // The settings file was held (#1553): the row says so.
        if busy {
            log::warn!("Modules page: {id} not turned on, busy ({why})");
            let line = if does == Does::StartAgainOn {
                hideout_supervisor::words::START_AGAIN_BUSY
            } else {
                hideout_supervisor::words::TURN_ON_BUSY
            };
            self.ask.set_turn_on_failed(id, line.into());
            return false;
        }
        if does == Does::StartAgainOn {
            self.after_start(id, Err(why));
            return false;
        }
        log::warn!("Modules page: {id} not turned on ({why}); late: {late}");
        if late {
            let name = self.name_of(id);
            let line = hideout_shell::modules_list::turn_on_failed(name.as_deref(), &why);
            self.ask.set_turn_on_failed(id, line);
        }
        !late
    }

    /// The row's on/off and the permission lines as they are saved now: a changed program
    /// file takes the OK back before the Turn on is refused (#1644).
    fn show_saved(&mut self, id: &str) {
        if let Some(home) = self.discover.as_ref().map(|d| d.home.clone()) {
            match read_installed(&home) {
                Ok(list) => {
                    if let Some(m) = list.iter().find(|m| m.id == id) {
                        self.set_enabled(id, m.enabled);
                    }
                }
                // Nothing saved can be read: the permission lines stay as they are.
                Err(why) => {
                    log::warn!("Modules page: {id}: the list couldn't be read ({why})");
                    return;
                }
            }
        }
        self.refresh_dialogs();
    }

    /// A waiting choice's answer. One that a later choice overtook says nothing; one older
    /// than the list of apps leaves what that list says.
    fn late_answer(&mut self, answer: Answer) {
        let Answer {
            id,
            does,
            nth,
            turned,
            listed,
        } = answer;
        if self
            .actions
            .as_deref()
            .is_some_and(|a| a.latest_choice(&id) != nth)
        {
            return;
        }
        let kept = self
            .installed
            .iter()
            .find(|m| m.id == id)
            .filter(|_| listed)
            .map(|m| m.enabled);
        self.turned(&id, does, turned, true);
        if let Some(on) = kept {
            self.set_enabled(&id, on);
        }
    }

    /// Whether a Turn off of `id` is not settled yet.
    fn off_pending(&self, id: &str) -> bool {
        self.actions.as_deref().is_some_and(|a| a.off_pending(id))
    }

    /// The confirm's Remove: only for the module that was asked about, and only with a
    /// supervisor to stop it. The row goes at once; the inventory watch's list agrees.
    fn remove_confirmed(&mut self, id: &str) {
        if !self.ask.confirm(id) {
            log::warn!("Modules page: Remove {id} without its confirm; ignored");
            return;
        }
        // The row may be gone by the time a failure is known.
        if let Some(m) = self.installed.iter().find(|m| m.id == id) {
            self.ask.capture(id, &m.name, m.adopted);
        }
        let Some(a) = self.actions.as_deref() else {
            log::warn!("Modules page: Remove {id}: no supervisor in this hub");
            return;
        };
        match a.remove(id, self.ask.confirmed_choice(id)) {
            Ok(()) => {
                // The row stays as "Removing…" until the inventory list no longer has it (a
                // module that runs is only stopping): the page never says it is gone first.
                self.ask
                    .set(id, hideout_shell::modules_list::Removal::Removing);
                self.refresh_dialogs();
            }
            Err(why) => {
                log::warn!("Modules page: {id} not removed ({why})");
                self.remove_failed(id);
            }
        }
    }

    /// A Remove that did not work: the page says what the saved files show became of the app.
    fn remove_failed(&mut self, id: &str) {
        if self.actions.as_deref().is_some_and(|a| a.added_again(id)) {
            self.say_added_again(id);
            return;
        }
        let why =
            self.actions
                .as_deref()
                .map_or(hideout_shell::modules_list::RemoveFailure::Kept, |a| {
                    let busy = a.list_busy(id);
                    let seen = a.remove_failure(id);
                    if busy {
                        busy_if_gone(seen)
                    } else {
                        seen
                    }
                });
        let row = self
            .installed
            .iter()
            .find(|m| m.id == id)
            .map(|m| (m.name.clone(), m.adopted));
        self.ask.failed(id, row, why);
    }

    /// The app was added again while it was being removed: its row stays as any listed app's,
    /// and a note about it says so. The note goes when the app leaves the list, so a list that
    /// doesn't show it yet is read again first.
    fn say_added_again(&mut self, id: &str) {
        self.ask.clear(id);
        let Some(home) = self.discover.as_ref().map(|d| d.home.clone()) else {
            return;
        };
        if !self.installed.iter().any(|m| m.id == id) {
            match read_installed(&home) {
                Ok(list) => self.installed = list,
                Err(why) => log::warn!("Modules page: {id}: the list couldn't be read ({why})"),
            }
        }
        self.refresh_dialogs();
        let name = self.installed.iter().find(|m| m.id == id).map(|m| &m.name);
        if let (Some(name), Some(d)) = (name, self.discover.as_mut()) {
            let said = crate::discover::words::added_again(name);
            d.state.note = Some(crate::discover::Note::about(id, said));
        }
    }

    /// The card's **Finish removing**: only for an app whose card still waits for it.
    fn finish_removal(&mut self, id: &str) {
        use hideout_shell::modules_list::LeftoverState;
        let waiting = self.ask.leftovers().get(id);
        let Some((adopted, choice)) = waiting
            .filter(|l| l.state != LeftoverState::Done)
            .map(|l| (l.adopted, l.choice))
        else {
            log::warn!("Modules page: Finish removing {id} without its card; ignored");
            return;
        };
        let Some(a) = self.actions.as_deref() else {
            log::warn!("Modules page: Finish removing {id}: no supervisor in this hub");
            return;
        };
        let outcome = a.finish_removal(id, adopted, choice);
        let finished = outcome.is_ok();
        self.ask.finished(id, outcome);
        if finished {
            self.refresh_dialogs();
        }
    }

    /// The permission lines and the keyboard grant are read again.
    fn refresh_dialogs(&mut self) {
        if let Some(g) = self.grant.as_mut() {
            g.refresh();
        }
        if let Some(p) = self.perm.as_mut() {
            p.refresh();
        }
    }

    /// Whether a permission or keyboard dialog is open.
    fn dialog_open(&self) -> bool {
        self.grant.as_ref().is_some_and(|g| g.dialog.is_some())
            || self.perm.as_ref().is_some_and(|p| p.dialog_open())
    }

    /// After a dialog closed, what the page shows is held against what is saved (HUB-UI-001,
    /// docs/error-codes.toml). A difference notes the code and is read again; a later close
    /// that matches clears it.
    fn compare_with_saved(&mut self) {
        use hideout_diag::{self as diag, Because, Code};
        let mut what = Vec::new();
        if self.grant.as_ref().is_some_and(|g| g.differs()) {
            what.push("keyboard access".to_string());
        }
        let apps = self
            .perm
            .as_ref()
            .map(|p| p.differing())
            .unwrap_or_default();
        if !apps.is_empty() {
            what.push(format!("permissions of {}", apps.join(", ")));
        }
        if what.is_empty() {
            if let Some(line) = diag::clear(Code::HubUi001) {
                log::info!("{line}");
            }
            return;
        }
        let detail = what.join("; ");
        if let Some(line) = diag::raise(Code::HubUi001, Because::Input("dialog_close"), &detail) {
            log::warn!("{line}");
        }
        self.refresh_dialogs();
    }

    /// The page took a new list: an app with a card that the list shows may have come back.
    /// The saved list decides, so a list read before the Remove drops nothing.
    fn check_leftovers(&mut self) {
        let Some(a) = self.actions.as_deref() else {
            return;
        };
        let shown: Vec<String> = self
            .ask
            .leftovers()
            .keys()
            .filter(|id| self.installed.iter().any(|m| &m.id == *id))
            .cloned()
            .collect();
        for id in shown {
            let now = a.remove_failure(&id);
            self.ask.listed_again(&id, &now);
        }
    }

    /// What follows the user's Allow in the permission dialog: the module turns on (Turn on…,
    /// a header's Review…) or its update swaps (Review…); Change… only records.
    fn after_allow(&mut self, done: crate::permission_actions::Done) {
        use crate::permission_actions::Then;
        if let Some(g) = self.grant.as_mut() {
            g.refresh();
        }
        if self.actions.is_none() {
            return;
        }
        // A Turn off still being saved is the later choice (#1553): nothing is saved as on,
        // closed or started. Its row says "Saving\u{2026}".
        if matches!(done.then, Then::TurnOn) && self.off_pending(&done.id) {
            log::info!("Modules page: {}: not started, its Turn off waits", done.id);
            self.refresh_dialogs();
            return;
        }
        let starter = self.actions.as_deref().and_then(|a| a.starter());
        // Asked now, not when the dialog opened: this is what keeps a standalone copy open.
        let held = self.actions.as_deref().is_some_and(|a| a.held(&done.id));
        match done.then {
            // Safe mode holds the app (#1517): only "on" is saved. No hand-over and no look for
            // a copy, so nothing is closed and no note with Start again shows.
            Then::TurnOn if held => self.turn_on_now(&done.id),
            // FR5: the dialog said a standalone copy would be closed. It is asked to quit on a
            // worker; the app starts when that finishes well (`settle_hand_over`). If the copy
            // does not go (or anything is in doubt) the app is not started, a note with Start
            // again shows, and the Startup entry is never touched.
            Then::TurnOn if done.handover && self.begin_hand_over(&done.id, starter.clone()) => {}
            // A standalone copy opened after the dialog, which did not tell the user it would be
            // closed: nothing is started beside it and nothing is closed unasked. The note with
            // Start again shows, and Start again is the user's go-ahead to close it.
            // The look is on a worker like the hand-over (`settle_hand_over`).
            Then::TurnOn
                if !done.handover
                    && self
                        .perm
                        .as_mut()
                        .is_some_and(|p| p.start_late_check(&done.id, starter.clone())) => {}
            Then::TurnOn => self.turn_on_now(&done.id),
            Then::Review => {
                if let Some(a) = self.actions.as_deref() {
                    a.review(&done.id);
                }
            }
            Then::Nothing => {}
        }
        if let Some(p) = self.perm.as_mut() {
            p.refresh();
        }
    }

    /// The row is saved as on and held before the copy is asked to quit: its quit cannot be taken
    /// back, so a hub that exits before the app started still starts it at the next start. True:
    /// nothing is to follow here. Either the worker runs and `settle_hand_over` ends the hold,
    /// or a Turn off still waits (#1553), which wins, or the settings file was held: the row
    /// says so and the app is not started, as its copy was never asked to quit. False: nothing
    /// runs (it could not be saved, or there is no standalone support) and the plain start
    /// follows, which shows why.
    fn begin_hand_over(
        &mut self,
        id: &str,
        starter: Option<crate::permission_actions::Starter>,
    ) -> bool {
        if let Some(a) = self.actions.as_deref() {
            if let Err(why) = a.begin_hand_over(id) {
                log::warn!("Modules page: {id} not saved as on before the hand-over ({why})");
                if why == hideout_supervisor::driver::OFF_PENDING {
                    return true;
                }
                let busy = a.take_on_busy(id);
                if busy {
                    let line = hideout_supervisor::words::TURN_ON_BUSY;
                    self.ask.set_turn_on_failed(id, line.into());
                }
                return busy;
            }
        }
        let running = self
            .perm
            .as_mut()
            .is_some_and(|p| p.start_hand_over(id, starter));
        if !running {
            if let Some(a) = self.actions.as_deref() {
                a.end_hand_over(id, true);
            }
        }
        running
    }

    /// A plain Turn on while a copy of the app is open on its own: a bare start would only lose
    /// to that copy, so it is handed over, as Start again does. False: nothing to take over (or
    /// the dialog comes first, or it could not be saved), and the usual Turn on follows.
    fn turn_on_beside_copy(&mut self, id: &str) -> bool {
        let Some(a) = self.actions.as_deref() else {
            return false;
        };
        if a.held(id) || a.off_pending(id) {
            return false;
        }
        if !self
            .perm
            .as_ref()
            .is_some_and(|p| !p.needs_ok(id) && p.name_taken(id))
        {
            return false;
        }
        let starter = a.starter();
        self.ask.clear_turn_on_failed(id);
        if !self.begin_hand_over(id, starter) {
            return false;
        }
        if self.perm.as_ref().is_some_and(|p| p.handing_over(id)) {
            self.no_card.insert(id.to_string());
        }
        true
    }

    /// Starts the app now and shows the row and the Done card as on.
    fn turn_on_now(&mut self, id: &str) {
        // A follow-on start never overtakes a Turn off that waits (#1553).
        if self.off_pending(id) {
            return;
        }
        let Some(a) = self.actions.as_deref() else {
            return;
        };
        let result = a.turn_on(id);
        self.after_turn_on(id, result);
    }

    /// The row, the Done card and any failure line for a start that has been tried.
    fn after_turn_on(&mut self, id: &str, result: Result<(), String>) {
        if result.is_ok() {
            // The user's Allow started it: the Done card says so, live.
            self.done.show_for(id);
        }
        self.after_start(id, result);
    }

    /// The row and any failure line for a start that has been tried, without the Done card.
    fn after_start(&mut self, id: &str, result: Result<(), String>) {
        match result {
            Ok(()) => {
                self.ask.clear_turn_on_failed(id);
                self.set_enabled(id, true);
                if id == crate::keyboard_actions::MODULE {
                    if let Some(g) = self.grant.as_mut() {
                        g.after_turn_on();
                    }
                }
            }
            Err(why) => {
                log::warn!("Modules page: {id} not turned on ({why})");
                let busy = self.actions.as_deref().is_some_and(|a| a.take_on_busy(id));
                let line = if busy {
                    hideout_supervisor::words::TURN_ON_BUSY.into()
                } else {
                    let name = self.name_of(id);
                    hideout_shell::modules_list::turn_on_failed(name.as_deref(), &why)
                };
                self.ask.set_turn_on_failed(id, line);
            }
        }
        if let Some(p) = self.perm.as_mut() {
            p.refresh();
        }
    }

    /// The name a line uses for `id` (#1561): the row's, else the app file's. `None`: neither
    /// has one, and a line never shows the id.
    fn name_of(&self, id: &str) -> Option<String> {
        let row = self.installed.iter().find(|m| m.id == id);
        row.and_then(|m| hideout_supervisor::words::app_name(id, &m.name))
            .map(str::to_owned)
            .or_else(|| self.perm.as_ref()?.name_of(id))
    }

    /// The apps the startup pass found open on their own and held: each copy is asked to quit,
    /// as Start again does, and the app starts once it has gone.
    fn hand_over_held_at_start(&mut self) {
        let Some(a) = self.actions.as_deref() else {
            return;
        };
        let ids = a.held_at_start();
        if ids.is_empty() {
            return;
        }
        let starter = a.starter();
        for id in ids {
            let running = self
                .perm
                .as_mut()
                .is_some_and(|p| p.start_hand_over(&id, starter.clone()));
            if running {
                self.no_card.insert(id);
            } else if self
                .actions
                .as_deref()
                .is_some_and(|a| a.end_hand_over(&id, true))
            {
                // Nothing to hand over to after all: the start that was held follows.
                if let Some(a) = self.actions.as_deref() {
                    let result = a.turn_on(&id);
                    self.after_start(&id, result);
                }
            }
        }
    }

    /// A finished hand-over: the app starts once its copy has gone (looked at once per frame;
    /// `wait` is for tests).
    fn settle_hand_over(&mut self, wait: bool) {
        // Every finished app, not only the first: two apps allowed together both start. A worker
        // that could start its app has done so already (whether or not this page was on screen);
        // only the row and the card are left to do here.
        while let Some((id, h)) = self.perm.as_mut().and_then(|p| p.finished_hand_over(wait)) {
            // Held at start or a plain Turn on: no Done card follows.
            let no_card = self.no_card.remove(&id);
            // A late check holds nothing (its end is a no-op); a failed hand-over is settled by
            // the supervisor before the note, so nothing starts beside the copy that stayed.
            let wanted = self
                .actions
                .as_deref()
                .is_none_or(|a| a.end_hand_over(&id, h.went));
            // The worker's start gave way to the user's Off.
            let gave_way = matches!(&h.started, Some(Err(why))
                if why == hideout_supervisor::driver::OFF_PENDING);
            if !wanted || gave_way {
                // Turned off while the copy was being closed: the row stays off, unless that
                // Off isn't saved (#1553).
                log::info!("Modules page: {id} turned off during the hand-over; not started");
                if !self.off_unsaved(&id) {
                    self.set_enabled(&id, false);
                }
                // Nor a "Start again" note, when its copy stayed.
                if let Some(p) = self.perm.as_mut() {
                    p.handover_notes.retain(|n| n.id != id);
                }
                self.refresh_dialogs();
            } else if h.went {
                match h.started {
                    Some(r) if no_card => self.after_start(&id, r),
                    Some(r) => self.after_turn_on(&id, r),
                    None => self.turn_on_now(&id),
                }
            } else if let Some(p) = self.perm.as_ref() {
                p.toast_stayed(&id);
            }
        }
    }

    /// Start again after a hand-over that did not happen: the same step, once more.
    fn start_again_pending(&mut self) {
        let Some(id) = self.perm.as_mut().and_then(|p| p.take_retry()) else {
            return;
        };
        self.after_allow(crate::permission_actions::Done {
            id,
            code: String::new(),
            chosen: Vec::new(),
            declined: Vec::new(),
            then: crate::permission_actions::Then::TurnOn,
            handover: true,
        });
    }

    /// Whether there is a changed file for `id` (an update to offer).
    fn has_update(&self, id: &str) -> bool {
        self.discover
            .as_ref()
            .is_some_and(|d| d.state.update_candidate(id).is_some())
    }

    /// The listed apps that run from a dev folder.
    fn dev_apps(&self) -> Vec<String> {
        let dev = self.installed.iter().filter(|m| m.dev && m.adopted);
        dev.map(|m| m.id.clone()).collect()
    }

    /// Reads the own file of each of `ids` that runs from a dev folder again. Only the three
    /// events call it (a rebuild settled, the Apps page opened, the app's page shown) and an
    /// update that just ran: nothing watches or times these files.
    fn look(&mut self, ids: &[String]) {
        let dev = self.dev_apps();
        let ids: Vec<String> = ids.iter().filter(|i| dev.contains(i)).cloned().collect();
        if let Some(d) = self.discover.as_mut() {
            d.state.look(d.machine.as_ref(), &d.home, &ids);
        }
    }

    /// The reads asked for from outside the page: a settled rebuild, an app's page shown. After
    /// a settled rebuild, the update is made at once when the new file asks for nothing new.
    fn look_asked(&mut self) {
        let asked = self
            .fresh
            .as_ref()
            .map(Fresh::take_looks)
            .unwrap_or_default();
        let settled = self
            .fresh
            .as_ref()
            .map(Fresh::take_settled)
            .unwrap_or_default();
        if !asked.is_empty() {
            self.take_news();
            self.look(&asked);
        }
        for id in settled {
            self.queue_after_rebuild(&id);
        }
    }

    /// Slice 8b: a settled rebuild of a dev-folder app is queued with the app file text it read,
    /// a newer settle of the same app replacing it. Nothing is done in this frame: the
    /// supervisor's own restart after the rebuild is likely under way ([`auto_update_queued`]).
    ///
    /// [`auto_update_queued`]: ModulesPage::auto_update_queued
    fn queue_after_rebuild(&mut self, id: &str) {
        let Some(d) = self.discover.as_mut() else {
            return;
        };
        d.state.auto.retain(|(i, _)| i != id);
        if let Some(crate::discover::DevFile::Changed(c)) = d.state.dev.get(id) {
            if let Some(text) = c.text.clone() {
                d.state.auto.push((id.to_string(), text));
            }
        }
    }

    /// The queued rebuilds whose app file asks for nothing new
    /// ([`auto_update::asks_nothing_new`]) are updated as **Update in Hideout** would be, with
    /// no press, once the gate is not busy (a restart, a stop, an update under way). One whose
    /// file was read again since, or that needs the user, leaves the queue: its row keeps the
    /// button, and Allow stays the user's. This path never writes a note. Runs on a frame,
    /// which a fact's change asks for: nothing polls.
    fn auto_update_queued(&mut self) {
        use crate::discover::{DevFile, Gate};
        let queued = match self.discover.as_ref() {
            // One update of this flow, or the user's, at a time.
            Some(d) if d.state.update_after_off.is_none() => d.state.auto.clone(),
            _ => return,
        };
        for (id, text) in queued {
            let gate = self.gate(&id);
            if matches!(gate, Gate::Busy(..)) {
                continue;
            }
            let Some(d) = self.discover.as_mut() else {
                return;
            };
            d.state.auto.retain(|(i, _)| *i != id);
            let ready = !matches!(gate, Gate::Blocked(_))
                && match d.state.dev.get(&id) {
                    Some(DevFile::Changed(c)) if c.text.as_deref() == Some(text.as_str()) => {
                        hideout_registry::Registry::open_from_env(&d.home)
                            .is_ok_and(|reg| auto_update::asks_nothing_new(&reg, c))
                    }
                    _ => false,
                };
            if !ready {
                continue;
            }
            log::info!("apps: {id}: rebuilt, its app file asks for nothing new: updating");
            d.state.auto_flow = Some(id.clone());
            self.quietly(|p| p.update_in_hideout(&id));
            self.end_auto_flow();
            if self
                .discover
                .as_ref()
                .is_some_and(|d| d.state.update_after_off.is_some())
            {
                return;
            }
        }
    }

    /// Runs `f` and puts back the note it found: the update with no press says nothing.
    fn quietly(&mut self, f: impl FnOnce(&mut Self)) {
        let note = self.discover.as_ref().and_then(|d| d.state.note.clone());
        f(self);
        if let Some(d) = self.discover.as_mut() {
            d.state.note = note;
        }
    }

    /// The update with no press ends with its wait for the app to be off.
    fn end_auto_flow(&mut self) {
        if let Some(d) = self.discover.as_mut() {
            if d.state.update_after_off != d.state.auto_flow {
                d.state.auto_flow = None;
            }
        }
    }

    /// **Update in Hideout** on a dev-folder app that runs: it is turned off first, with the
    /// row's own Turn off, and updated once it is off ([`update_when_off`]).
    ///
    /// [`update_when_off`]: ModulesPage::update_when_off
    fn turn_off_to_update(&mut self, id: &str) {
        use hideout_shell::modules_list::{Click, Does};
        self.on_click(Click::Primary(id.to_string(), Does::TurnOff));
        if let Some(d) = self.discover.as_mut() {
            d.state.update_after_off = Some(id.to_string());
            // The file the user pressed for: a newer one read while the app stops isn't it.
            let text = d.state.update_candidate(id).and_then(|c| c.text.clone());
            d.state.pressed = text.map(|t| (id.to_string(), t));
        }
        self.update_when_off();
    }

    /// Goes on with a waiting update when the facts say the app is off, or says why it can't.
    /// It waits while the stop is under way, and ends quietly when the app runs after all (the
    /// stop was refused: the row says so). Runs on a frame, which a fact's change asks for.
    fn update_when_off(&mut self) {
        use crate::discover::Gate;
        let waiting = self
            .discover
            .as_ref()
            .and_then(|d| d.state.update_after_off.clone());
        let Some(id) = waiting else {
            return;
        };
        self.take_news();
        let gate = self.gate(&id);
        if matches!(gate, Gate::Busy(..)) {
            return;
        }
        if let Some(d) = self.discover.as_mut() {
            d.state.update_after_off = None;
        }
        let auto = self
            .discover
            .as_ref()
            .is_some_and(|d| d.state.auto_flow.as_deref() == Some(id.as_str()));
        if gate == Gate::Running {
            self.off_for_update.remove(&id);
        } else if auto {
            self.quietly(|p| p.update_in_hideout(&id));
        } else {
            self.update_in_hideout(&id);
        }
        self.end_auto_flow();
    }

    /// Whether an app may be updated now, from the facts alone (#1439): `module.<id>.state`,
    /// `.earlier`, `.restart` and the list's `enabled`. Every change arrives as a fact event, so
    /// nothing polls. A stop that was asked but whose state is not `off` yet is never Off.
    fn gate(&self, id: &str) -> crate::discover::Gate {
        use crate::discover::{words, Gate};
        let get = |k: &str| {
            self.facts
                .as_ref()
                .and_then(|f| f(&format!("module.{id}.{k}")))
                .filter(|v| !v.is_null())
        };
        let state = get("state").and_then(|v| v.as_str().map(String::from));
        let earlier = get("earlier").is_some();
        let counted = get("restart").is_some();
        let on = self.installed.iter().any(|m| m.id == id && m.enabled);
        let name = self.name_of(id).unwrap_or_else(|| "the app".to_string());
        let turning_off = || {
            Gate::Busy(
                Some(words::turning_off(&name)),
                Some(words::TURNING_OFF_BUTTON),
            )
        };
        let saving = self.actions.as_deref().is_some_and(|a| a.saving(id));
        if saving {
            return turning_off();
        }
        // Stopped, its Off not saved yet: no Update until it is saved. The line says so, and
        // the row says what to do.
        if self.actions.as_deref().is_some_and(|a| a.off_held(id)) {
            return Gate::Blocked(hideout_shell::done_card::words::off_unsaved(&name));
        }
        match state.as_deref() {
            Some("updating") => Gate::Busy(None, Some(words::UPDATING_BUTTON)),
            // Turn on was just pressed: the list says on, the state fact is not `starting` yet.
            Some("off") if on => Gate::Running,
            Some("restarting") if !counted => Gate::Busy(Some(words::restarting_wait(&name)), None),
            st @ (Some("running" | "starting" | "waiting" | "idle" | "restarting") | None)
                if hideout_shell::modules_list::offers_turn_off(st, counted)
                    && (on || st.is_some()) =>
            {
                // Running by the state, but the list says Off: the stop was asked, the process
                // has not ended yet.
                if on {
                    Gate::Running
                } else {
                    turning_off()
                }
            }
            _ if earlier => Gate::Blocked(words::earlier_blocks_update(&name)),
            _ => Gate::Off {
                ready: self.off_for_update.contains(id),
            },
        }
    }

    /// **Update in Hideout** / **Go back to {version}**, from the row or the Found card. Only
    /// an app that is off is updated: the gate is read again now (a stale frame, or a press from
    /// the row while the card lags) and a refusal says what to do next, registering nothing.
    /// Then one look at whether the app's program runs outside Hideout (#1439). Then the
    /// changed file is registered again. When something waits for a choice the Allow dialog
    /// opens and the app starts again only from the user's Allow. When nothing does, an app this
    /// flow turned off (`off_for_update`) starts again at once. If the update fails that app is
    /// turned back on: a failed update must not leave it off. No Done card shows beside the
    /// refusal, and the Found card shows the app again, even after Not now.
    fn update_in_hideout(&mut self, id: &str) {
        use crate::discover::{words as found, Gate};
        let candidate = self
            .discover
            .as_ref()
            .and_then(|d| d.state.update_candidate(id))
            .cloned();
        // A running dev app's update goes on once it is off, for the file that was pressed for.
        let pressed = self
            .discover
            .as_mut()
            .and_then(|d| d.state.pressed.take_if(|(p, _)| p == id))
            .map(|(_, text)| text);
        let swapped =
            pressed.is_some_and(|t| candidate.as_ref().and_then(|c| c.text.as_ref()) != Some(&t));
        let dev = self
            .discover
            .as_ref()
            .is_some_and(|d| d.state.dev.contains_key(id));
        let older = candidate.as_ref().is_some_and(|c| c.older);
        let version = candidate
            .as_ref()
            .map(|c| c.version.clone())
            .unwrap_or_default();
        let name_now = self.name_of(id).unwrap_or_else(|| "the app".to_string());
        // The gate again, from the facts.
        let gate = self.gate(id);
        if dev && candidate.is_some() && gate == Gate::Running {
            self.turn_off_to_update(id);
            return;
        }
        let refused = match gate {
            Gate::Off { .. } => None,
            Gate::Running => {
                // Nothing of this flow is pending: the flag ends with the refusal.
                self.off_for_update.remove(id);
                Some(
                    if older {
                        hideout_supervisor::words::OLDER_TURN_OFF_FIRST
                    } else {
                        hideout_supervisor::words::CHANGED_TURN_OFF_FIRST
                    }
                    .to_string(),
                )
            }
            // The stop or the update is still under way: the flag waits for it.
            Gate::Busy(line, _) => Some(line.unwrap_or_default()),
            Gate::Blocked(line) => {
                self.off_for_update.remove(id);
                Some(line)
            }
        };
        if let Some(line) = refused {
            if !line.is_empty() {
                if let Some(d) = self.discover.as_mut() {
                    d.state.note = Some(crate::discover::Note::about(id, line));
                }
            }
            return;
        }
        // The one-shot look for the app running outside Hideout (D5).
        let outside = match (self.discover.as_ref(), candidate.as_ref()) {
            (Some(d), Some(c)) => crate::discover::program_runs(d.machine.as_ref(), &d.home, c),
            _ => false,
        };
        if outside {
            self.off_for_update.remove(id);
            if let Some(d) = self.discover.as_mut() {
                d.state.note = Some(crate::discover::Note::about(
                    id,
                    found::still_running(&name_now),
                ));
            }
            return;
        }
        // Turned off by this flow: it comes back afterwards. The flag ends here, however the
        // update ends.
        let held = self.actions.as_deref().is_some_and(|a| a.off_held(id));
        let was_running = self.off_for_update.remove(id) && !held;
        let ids: Vec<String> = self.installed.iter().map(|m| m.id.clone()).collect();
        // Which addition of the app its saved secrets belong to, before it is registered again.
        let home = self.discover.as_ref().map(|d| d.home.clone());
        let before = home
            .as_deref()
            .and_then(|h| hideout_registry::secrets_addition(h, id).ok());
        // And whether the file registered until now declares any.
        let declared = home
            .as_deref()
            .and_then(|h| {
                hideout_registry::Registry::open_from_env(h)
                    .ok()?
                    .manifest(id)
            })
            .is_some_and(|m| !m.secrets.is_empty());
        let updated = match self.discover.as_mut() {
            // Refused as a file changed during the add is: nothing is registered.
            Some(d) if swapped => {
                d.state.note = Some(crate::discover::Note::error(found::changed(&name_now)));
                None
            }
            Some(d) => d.set_up(id, &ids),
            None => None,
        };
        let Some(updated) = updated else {
            // The file may no longer be the one that was offered: the row says what it is now.
            self.look(&[id.to_string()]);
            if self.done.module() == Some(id) {
                self.done.hide();
            }
            if let Some(d) = self.discover.as_mut() {
                d.state.dismissed.retain(|x| x != id);
            }
            if was_running {
                if let Some(result) = self.actions.as_deref().map(|a| a.turn_on(id)) {
                    self.after_start(id, result);
                }
            }
            return;
        };
        self.list_after_add(&updated);
        self.look(std::slice::from_ref(&updated));
        // Something waits for a choice: grants the update voided, or a permission the new file
        // asks for and nobody granted (both are pending in the record now).
        let waits = self.discover.as_ref().is_some_and(|d| {
            hideout_registry::Registry::open_from_env(&d.home)
                .ok()
                .and_then(|r| {
                    r.inventory
                        .modules
                        .get(&updated)
                        .map(|m| !m.pending_permissions.is_empty())
                })
                .unwrap_or(true)
                || crate::permission_actions::needs_ok(&d.home, &updated)
        });
        // The dialog opens only when it has something to ask: an app that starts again behind an
        // open Allow dialog would look as if it ran before the user's OK.
        if let Some(p) = self.perm.as_mut() {
            p.refresh();
            if waits {
                p.open(&updated, crate::permission_actions::Opener::TurnOn);
            }
        }
        let name = self.name_of(&updated);
        let name = name.as_deref();
        // It ran and nothing needs a choice: it runs again now, as the new version. A start that
        // fails leaves the usual failure line on the row and the note says it is off, or
        // stopped when the stop wasn't saved.
        let mut restarted = false;
        if was_running && !waits && !self.off_pending(&updated) {
            if let Some(result) = self.actions.as_deref().map(|a| a.turn_on(&updated)) {
                match result {
                    Ok(()) => {
                        self.ask.clear_turn_on_failed(&updated);
                        self.set_enabled(&updated, true);
                        restarted = true;
                    }
                    Err(why) => self.after_turn_on(&updated, Err(why)),
                }
            }
        }
        let secrets = home
            .as_deref()
            .and_then(|h| secrets_note(h, before, declared, &updated, name));
        if let Some(d) = self.discover.as_mut() {
            use crate::discover::words as found;
            let mut said = if older {
                found::went_back_after(name, &version, was_running && !restarted, waits)
            } else if dev && restarted {
                found::updated_restarted(name)
            } else {
                found::updated_after(name, was_running && !restarted, waits)
            };
            said.push_str(secrets.as_deref().unwrap_or_default());
            d.state.note = Some(crate::discover::Note::about(&updated, said));
        }
        // The card is gone: the keyboard focus goes to the app's row (not behind a dialog).
        if !waits {
            self.focus_row = Some(updated.clone());
        }
    }

    /// An app was just added (Found card or Browse): the list takes it now and the normal
    /// first-run Allow dialog opens for it. Nothing is allowed or started until the user's Allow.
    fn after_add(&mut self, id: &str) {
        self.list_after_add(id);
        if let Some(p) = self.perm.as_mut() {
            p.refresh();
            p.open(id, crate::permission_actions::Opener::TurnOn);
        }
    }

    /// The list takes an app that was just added or updated.
    fn list_after_add(&mut self, id: &str) {
        if let Some(home) = self.discover.as_ref().map(|d| d.home.clone()) {
            match read_installed(&home) {
                Ok(list) => {
                    self.installed = list;
                    self.check_leftovers();
                }
                Err(why) => {
                    log::warn!("Modules page: the list after adding {id}: {why}");
                    if let Some(d) = self.discover.as_mut() {
                        d.state.note = Some(crate::discover::Note::error(
                            crate::discover::words::LIST_NOT_READ,
                        ));
                    }
                }
            }
        }
    }

    /// The Done card for this frame: the status from the app's facts, the button from its
    /// manifest and the offers still worth making. `None` while it is hidden or its app is gone.
    fn done_card(&self) -> Option<hideout_shell::done_card::Card> {
        use hideout_shell::done_card::Inputs;
        let id = self.done.module()?;
        let name = self.installed.iter().find(|m| m.id == id)?.name.clone();
        let none = |_: &str| None;
        let facts: &dyn Fn(&str) -> Option<serde_json::Value> = match &self.facts {
            Some(f) => f.as_ref(),
            None => &none,
        };
        let more = self
            .discover
            .as_ref()
            .map(|d| {
                d.state
                    .shown()
                    .into_iter()
                    .filter(|c| c.id != id && !self.installed.iter().any(|m| m.id == c.id))
                    .map(|c| (c.id.clone(), c.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        self.done.card(&Inputs {
            name: &name,
            facts,
            identify: hideout_shell::quick_actions::identify_words(id),
            hint: hideout_shell::quick_actions::identify_hint(id),
            has_page: hideout_shell::quick_actions::has_page(id),
            sharing_open: id == crate::keyboard_actions::MODULE
                && self.grant.as_ref().is_some_and(|g| g.can_offer()),
            more,
            search_stop: self.finder.as_ref().is_some_and(|f| f.active()),
        })
    }

    /// A press on the Done card. A button only goes where the user decides (Settings, the
    /// sharing dialog, the add step); nothing is turned on from here.
    fn on_done(&mut self, press: hideout_shell::done_card::Press, ids: &[String]) {
        use hideout_shell::done_card::{Offer, Press};
        let Some(id) = self.done.module().map(String::from) else {
            return;
        };
        match press {
            Press::Show => match hideout_shell::quick_actions::identify_words(&id) {
                Some(_) => hideout_shell::quick_actions::invoke(
                    &id,
                    hideout_shell::quick_actions::IDENTIFY,
                ),
                None => hideout_shell::open_module(&id),
            },
            Press::Offer(Offer::StartWithWindows) => {
                hideout_shell::open_module(hideout_shell::settings_view::ID)
            }
            Press::Offer(Offer::Sharing) => {
                if let Some(g) = self.grant.as_mut() {
                    g.open_dialog();
                }
            }
            Press::Offer(Offer::SetUp(app)) => {
                let added = self.discover.as_mut().and_then(|d| d.set_up(&app, ids));
                if let Some(added) = added {
                    self.after_add(&added);
                }
            }
            Press::NotNow(o) => self.done.put_off(o),
            Press::Hide => self.done.hide(),
        }
    }

    /// Whether `module.<id>.off` says the app's Off isn't saved (#1553).
    fn off_unsaved(&self, id: &str) -> bool {
        self.facts
            .as_ref()
            .and_then(|f| f(&format!("module.{id}.off")))
            .is_some_and(|v| !v.is_null())
    }

    fn set_enabled(&mut self, id: &str, on: bool) {
        if let Some(m) = self.installed.iter_mut().find(|m| m.id == id) {
            m.enabled = on;
        }
    }

    /// Takes what other threads put since the last look: a new list, and answers.
    fn take_news(&mut self) {
        if let Some(list) = self.fresh.as_ref().and_then(Fresh::take) {
            self.installed = list;
            let listed = &self.installed;
            self.ask
                .retain_listed(|id| listed.iter().any(|m| m.id == id));
            // What was read of an app's own file ends when it stops running from a dev folder.
            if let Some(d) = self.discover.as_mut() {
                d.state
                    .dev
                    .retain(|id, _| listed.iter().any(|m| m.id == *id && m.dev));
            }
            if let Some(g) = self.grant.as_mut() {
                g.refresh();
            }
            if let Some(p) = self.perm.as_mut() {
                p.refresh();
                // What a kept program may do is worded from the apps that are here.
                p.reload_tools();
            }
            self.check_leftovers();
        }
        for (id, stored) in self
            .fresh
            .as_ref()
            .map(Fresh::take_stored)
            .unwrap_or_default()
        {
            self.ask.set_stored(&id, stored);
        }
        for answer in self
            .fresh
            .as_ref()
            .map(Fresh::take_turned)
            .unwrap_or_default()
        {
            self.late_answer(answer);
        }
        // A Remove that had to wait for the module to stop and then did not work.
        for id in self
            .fresh
            .as_ref()
            .map(Fresh::take_failed)
            .unwrap_or_default()
        {
            self.remove_failed(&id);
        }
    }

    /// The rows for this frame, in the page's order, and whether a countdown is running
    /// (repaint in a second).
    fn rows(&mut self) -> (Vec<hideout_shell::modules_list::Row>, bool) {
        use hideout_shell::modules_list::row_changed_older;
        self.take_news();
        let none = |_: &str| None;
        let facts: &dyn Fn(&str) -> Option<serde_json::Value> = match &self.facts {
            Some(f) => f.as_ref(),
            None => &none,
        };
        // Apps whose file next to Hideout differs from the registered one, from the last scan
        // (not the Found card's Not now: that only hides the card).
        // A dev-folder app's own file counts the same way.
        let changed: std::collections::HashSet<&str> = self
            .installed
            .iter()
            .map(|m| m.id.as_str())
            .filter(|id| {
                self.discover
                    .as_ref()
                    .is_some_and(|d| d.state.update_candidate(id).is_some())
            })
            .collect();
        // Of those, the ones whose file is an older version than the one held: go-back words.
        let older: std::collections::HashMap<&str, &str> = changed
            .iter()
            .filter_map(|id| {
                let c = self.discover.as_ref()?.state.update_candidate(id)?;
                (c.older && !c.version.is_empty()).then_some((*id, c.version.as_str()))
            })
            .collect();
        let now = std::time::Instant::now();
        let mut counting = false;
        let mut rows: Vec<_> = self
            .installed
            .iter()
            .map(|m| {
                let restarting =
                    facts(&format!("module.{}.state", m.id)).is_some_and(|v| v == "restarting");
                let fact = facts(&format!("module.{}.restart", m.id)).filter(|_| restarting);
                let left = self.restarts.left(&m.id, fact.as_ref(), now);
                counting |= left.is_some_and(|(s, _)| s > 0);
                row_changed_older(
                    m,
                    &self.installed,
                    facts,
                    left,
                    changed.contains(m.id.as_str()),
                    older.get(m.id.as_str()).copied(),
                )
            })
            .collect();
        // A rebuild restart is told once, when its line first appears (absent to set). So is a
        // restart that applied a turn-off, or the stop when it couldn't restart (#1451), a
        // restart after Hideout couldn't reconnect, and an app not started beside an earlier
        // copy (#1534); a row has one such line at most.
        for r in &rows {
            let at = r
                .rebuilt_said
                .as_ref()
                .and_then(|_| facts(&format!("module.{}.rebuilt", r.id)))
                .and_then(|v| v.as_str().map(str::to_string));
            // The key of one restart is its fact's value. It relies on the driver publishing
            // the clock time in place of the policy's `true`; with no time known every restart
            // has the same value, and it is the fact's clearing in between (any state other
            // than running) that makes the next one new.
            let applied = r.restarted_said.as_ref().map(|_| {
                let fact =
                    |k: &str| facts(&format!("module.{}.{k}", r.id)).filter(|v| !v.is_null());
                [
                    "restart_refused",
                    "restarted",
                    "relaunched",
                    "hand_restarted",
                ]
                .iter()
                .find_map(|k| fact(k).map(|v| format!("{k} {v}")))
                // A stop: one key per reason it was stopped for.
                .unwrap_or_else(|| {
                    let said = |k| fact(k).and_then(|v| v.as_str().map(str::to_string));
                    format!(
                        "stopped {} {}",
                        said("failed").unwrap_or_default(),
                        said("earlier").unwrap_or_default()
                    )
                })
            });
            let said = r.rebuilt_said.as_ref().or(r.restarted_said.as_ref());
            match (at.or(applied), said) {
                (Some(at), Some(said)) => {
                    let new = self.told.by_id.get(&r.id) != Some(&at);
                    if new && self.told.seeded {
                        self.told.said.push(said.clone());
                    }
                    self.told.by_id.insert(r.id.clone(), at);
                }
                _ => {
                    self.told.by_id.remove(&r.id);
                }
            }
        }
        self.told.seeded = true;
        // A search's words (#1033): on or off for this round, or not part of it.
        if let Some(s) = self.finder.as_ref().and_then(|f| f.rows()) {
            for r in &mut rows {
                let on = s.in_search.contains(&r.id).then(|| s.on.contains(&r.id));
                hideout_shell::modules_list::search_words(r, on);
            }
        }
        for r in &mut rows {
            if self.perm.as_ref().is_some_and(|p| p.kept_changed(&r.id)) {
                hideout_shell::modules_list::kept_changed_words(r);
            }
        }
        for r in &mut rows {
            r.removal = self.ask.state(&r.id);
            let own_file = self.discover.as_ref().and_then(|d| d.state.dev.get(&r.id));
            match own_file {
                Some(crate::discover::DevFile::Changed(c)) => {
                    let older = Some(c.version.as_str()).filter(|v| c.older && !v.is_empty());
                    hideout_shell::modules_list::app_file_changed_words(r, older);
                }
                Some(crate::discover::DevFile::Unreadable(line)) => {
                    hideout_shell::modules_list::app_file_unreadable_words(r, line);
                }
                None => {}
            }
            // A refused Start again says nothing once the Off is saved or the app runs; a
            // refused Turn on, once the app is on, however it got there.
            use hideout_supervisor::words::{START_AGAIN_BUSY, TURN_ON_BUSY};
            let on = self.installed.iter().any(|m| m.id == r.id && m.enabled);
            let over = match self.ask.turn_on_line(&r.id) {
                Some(START_AGAIN_BUSY) => r.off_unsaved.is_none(),
                Some(TURN_ON_BUSY) => on,
                _ => false,
            };
            if over {
                self.ask.clear_turn_on_failed(&r.id);
            }
            r.turn_on_note = self.ask.turn_on_line(&r.id).map(String::from);
            if r.off_unsaved.is_some() {
                let folder = hideout_shell::paths::HubPaths::from_env().map_or_else(
                    || "Hideout's folder".to_string(),
                    |p| p.root.display().to_string(),
                );
                hideout_shell::modules_list::off_unsaved_words(r, &folder);
            }
            if self.actions.as_deref().is_some_and(|a| a.saving(&r.id)) {
                hideout_shell::modules_list::saving_words(r);
            }
        }
        // While an app's standalone copy is being closed, a Turn on would start it beside that
        // copy: the button comes back when the hand-over is done (#1561).
        for r in &mut rows {
            if self.perm.as_ref().is_some_and(|p| p.handing_over(&r.id)) {
                r.primary
                    .take_if(|p| p.does == hideout_shell::modules_list::Does::TurnOn);
            }
        }
        // Slice 8 F15: the entries Hideout keeps running.
        if let Some(h) = self.host.as_mut() {
            use hideout_shell::host_strip::HostControl;
            let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
            let apps = h.apps(&ids);
            for r in &mut rows {
                let running = apps.running(&r.id, facts);
                hideout_shell::modules_list::host_words(r, &running);
            }
        }
        hideout_shell::modules_list::order(&mut rows);
        (rows, counting)
    }
}

/// What is installed: id, name (from its manifest), version and whether it is on. A registry
/// that can't be read is logged with its reason and reads as nothing (the page's first list).
#[cfg(windows)]
pub fn installed(home: &std::path::Path) -> Vec<hideout_shell::modules_list::Installed> {
    match read_installed(home) {
        Ok(list) => {
            // Which folder and how many, so a page without rows says why in the log (#1076).
            log::info!(
                "Modules page: {} installed module(s) in {}",
                list.len(),
                home.display()
            );
            list
        }
        Err(why) => {
            log::warn!("Modules page: the installed modules couldn't be read ({why}); no rows");
            Vec::new()
        }
    }
}

/// [`installed`], or why the registry couldn't be read (#1076): the inventory watch keeps the
/// page's last list then, so a failed read never empties the page.
#[cfg(windows)]
pub fn read_installed(
    home: &std::path::Path,
) -> Result<Vec<hideout_shell::modules_list::Installed>, String> {
    let reg = hideout_registry::Registry::open_from_env(home).map_err(|e| e.to_string())?;
    Ok(list(&reg))
}

/// The page's list from a registry already read.
#[cfg(windows)]
pub fn list(reg: &hideout_registry::Registry) -> Vec<hideout_shell::modules_list::Installed> {
    let mut out: Vec<_> = reg
        .inventory
        .modules
        .iter()
        .map(|(id, m)| {
            let dev_folder = reg.dev_folder_of(id);
            hideout_shell::modules_list::Installed {
                id: id.clone(),
                // A manifest for a newer hub is named from its head (#1096).
                name: reg.module_name(id),
                version: m.version.clone(),
                enabled: reg.hub.enabled(id),
                adopted: m.source == hideout_registry::inventory::ADOPTED,
                dev: dev_folder.is_some(),
                dev_folder,
            }
        })
        .collect();
    out.sort_by_key(|m| m.name.to_lowercase());
    out
}

#[cfg(windows)]
impl hideout_shell::Page for ModulesPage {
    fn id(&self) -> &str {
        ID
    }

    fn title(&self) -> &str {
        TITLE
    }

    /// Its own glyph among the hub pages (#953 F4): the module icon, since it lists the modules.
    fn icon(&self) -> &str {
        "module"
    }

    fn take_said(&mut self) -> Vec<String> {
        std::mem::take(&mut self.told.said)
    }

    /// A finished hand-over settles on every hub frame, not only while this page is drawn: the
    /// hold ends, a failed one included, even if the user left the page or closed the window
    /// to the tray meanwhile.
    /// The first frame also carries out the hand-overs the startup pass left: a sign-in start
    /// draws no page. A notification's Start again lands here too.
    fn background(&mut self) {
        if let Some(d) = self.discover.as_mut() {
            d.state.on_screen = std::mem::take(&mut d.state.drawn);
        }
        // Before the new reads: a rebuild settled in this frame waits for the next one.
        self.auto_update_queued();
        self.look_asked();
        self.update_when_off();
        self.hand_over_held_at_start();
        self.start_again_pending();
        self.settle_hand_over(false);
    }

    fn wake_with(&mut self, ctx: &hideout_shell::egui::Context) {
        if let Some(p) = self.perm.as_mut() {
            p.wake_with(ctx);
        }
    }

    /// Home's Connected: the keyboard row with its own switch, and the programs outside
    /// Hideout. Each is read again on the same events as on this page (no timer).
    fn connected(
        &mut self,
        ui: &mut hideout_shell::egui::Ui,
        t: &hideout_shell::theme::Tokens,
    ) -> usize {
        let mut rows = 0;
        let state = self
            .facts
            .as_ref()
            .and_then(|f| f(&format!("module.{}.state", crate::keyboard_actions::MODULE)));
        if let Some(g) = self.grant.as_mut() {
            g.sync(state);
            rows += g.connected(ui, t);
        }
        if let Some(p) = self.perm.as_mut() {
            if let Some(voided) = self.fresh.as_ref().and_then(Fresh::take_tools) {
                p.tools_changed(voided.as_deref());
            }
            rows += p.connected(ui, t);
        }
        rows
    }

    fn ui(&mut self, ui: &mut hideout_shell::egui::Ui, t: &hideout_shell::theme::Tokens) {
        use hideout_shell::modules_list::{page_ui_with_head, Banner, Click, Find, Top};
        // The Apps page opening: not drawn in the frame before.
        let opening = self.discover.as_mut().is_some_and(|d| {
            d.state.drawn = true;
            !std::mem::replace(&mut d.state.on_screen, true)
        });
        if opening {
            self.take_news();
            let ids = self.dev_apps();
            self.look(&ids);
        }
        let (rows, counting) = self.rows();
        // Review... / Set up... pressed on Settings > Developer, or Start again on a tab card:
        // open that app's dialog (the user's own click made the request; Allow is still theirs).
        let asked = crate::review_ask::take();
        if let (Some(p), Some((id, pressed))) = (self.perm.as_mut(), asked.last()) {
            use crate::permission_actions::Opener;
            use crate::review_ask::Pressed;
            let how = match pressed {
                Pressed::SetUp => Opener::Header,
                Pressed::Review => p.review_opener(id),
                Pressed::StartAgain => Opener::TurnOn,
            };
            p.open(id, how);
        }
        let state = self
            .facts
            .as_ref()
            .and_then(|f| f(&format!("module.{}.state", crate::keyboard_actions::MODULE)));
        if let Some(g) = self.grant.as_mut() {
            g.sync(state);
        }
        // A module's start voids a grant whose program changed: its state fact is the event
        // that re-reads the permissions (no timer), as is what is known of an earlier copy
        // (#1534).
        if let Some(p) = self.perm.as_mut() {
            // Something was turned off on the Access page: the sections here say so too.
            if crate::access_page::take_turned_off() {
                p.refresh();
            }
            let states: Vec<Option<serde_json::Value>> = self
                .installed
                .iter()
                .flat_map(|m| crate::permission_actions::read_again_on(&m.id))
                .map(|key| self.facts.as_ref().and_then(|f| f(&key)))
                .collect();
            p.sync(states);
        }
        let searching = self.finder.as_ref().is_some_and(|f| f.searching());
        let active = self.finder.as_ref().is_some_and(|f| f.active());
        let banner_shown = self.safe_mode() && !searching;
        // The link's words need the supervisor's list: only while the banner shows.
        let parts = self
            .finder
            .as_ref()
            .filter(|_| banner_shown)
            .map(|f| f.banner());
        let line = hideout_supervisor::words::safe_mode_line(self.safe_by_closes);
        let find = match &parts {
            None if self.finder.is_some() => Find::Nothing,
            None => Find::Later,
            Some(b) => b.find.as_deref().map_or(Find::Nothing, Find::Link),
        };
        let note = parts
            .as_ref()
            .filter(|b| b.stopped)
            .map(|_| hideout_supervisor::bisect::words::STOPPED);
        let top = Top {
            // During a search the shell's bar is the banner.
            banner: banner_shown.then_some(Banner { line, note, find }),
            // Locked while it runs; the result's buttons are the way out.
            locked: active,
            remove: self.ask.pending(),
            // Without a supervisor (a second hub) there is nothing to stop it with.
            can_remove: self.actions.is_some(),
            stored: self.ask.stored(),
            choice: self.ask.choice(),
            no_choice: Some(self.ask.rule()).filter(|r| *r != DataRule::Asks),
            leftovers: Some(self.ask.leftovers()),
        };
        let mut grant = self.grant.take();
        let mut perm = self.perm.take();
        let mut discover = self.discover.take();
        let ids: Vec<String> = self.installed.iter().map(|m| m.id.clone()).collect();
        let mut added: Option<String> = None;
        let card = self.done_card();
        let mut pressed = None;
        // The Done card lists the other found apps itself: the Found card waits.
        if let Some(d) = discover.as_mut() {
            // The Found card steps aside only while this card still offers to set an app up.
            d.quiet = card.as_ref().is_some_and(|c| {
                c.offers
                    .iter()
                    .any(|o| matches!(o.offer, hideout_shell::done_card::Offer::SetUp(_)))
            });
        }
        // After an update: the row takes the keyboard focus once, in this frame.
        let focus_key = hideout_shell::modules_list::focus_row_id();
        if let Some(id) = self.focus_row.take() {
            ui.data_mut(|d| d.insert_temp(focus_key, id));
        }
        let fresh = self.fresh.as_ref();
        // The app rows and "Programs outside Hideout" scroll together: a long list never
        // leaves rows below the window's edge with no way to reach them.
        let clicked = hideout_shell::egui::ScrollArea::vertical()
            .id_salt("hub.apps.scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let clicked = page_ui_with_head(ui, t, &rows, top, &mut |ui| {
                    if let Some(c) = &card {
                        pressed = hideout_shell::done_card::card_ui(ui, t, c);
                    }
                    if let Some(g) = grant.as_mut() {
                        g.top(ui, t);
                    }
                    if let Some(p) = perm.as_mut() {
                        p.top(ui, t);
                    }
                    if let Some(d) = discover.as_mut() {
                        added = added.take().or(d.ui(ui, t, &ids, &|id| self.gate(id)));
                    }
                });
                // Programs outside Hideout the user allowed, under the app rows (#1470). The
                // record is read again only when the hub wrote it.
                if let Some(p) = perm.as_mut() {
                    if let Some(voided) = fresh.and_then(Fresh::take_tools) {
                        p.tools_changed(voided.as_deref());
                    }
                    p.tools_ui(ui, t);
                }
                clicked
            })
            .inner;
        ui.data_mut(|d| d.remove::<String>(focus_key));
        self.grant = grant;
        self.perm = perm;
        self.discover = discover;
        self.start_again_pending();
        self.settle_hand_over(false);
        if let Some(id) = added {
            self.after_add(&id);
        }
        if let Some(id) = self
            .discover
            .as_mut()
            .and_then(|d| d.turn_off_wanted.take())
        {
            // The card's Turn off is the row's Turn off (the flag is set there).
            self.on_click(hideout_shell::modules_list::Click::Primary(
                id,
                hideout_shell::modules_list::Does::TurnOff,
            ));
        }
        if let Some(id) = self.discover.as_mut().and_then(|d| d.update_wanted.take()) {
            self.update_in_hideout(&id);
        }
        if let Some(p) = pressed {
            self.on_done(p, &ids);
        }
        if let Some(click) = clicked {
            if click == Click::CopyDiagnostics {
                if let Some(f) = &self.finder {
                    ui.ctx().copy_text(f.diagnostics());
                }
            }
            self.on_click(click);
        }
        let was_open = self.dialog_open();
        // The keyboard grant's dialog, over the page.
        if let Some(g) = self.grant.as_mut() {
            g.dialog(ui.ctx(), t);
        }
        // The module permission dialog: Allow records the grant, then the module turns on.
        let done = self
            .perm
            .as_mut()
            .map(|p| p.dialog(ui.ctx(), t))
            .unwrap_or_default();
        for done in done {
            self.after_allow(done);
        }
        if was_open && !self.dialog_open() {
            self.compare_with_saved();
        }
        // Only while a row counts down and the page is drawn (no frames while hidden).
        if counting {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
        }
    }
}

/// The hub's pages, in sidebar order: only Modules. `facts` and `actions` are `None` on a
/// second hub; `safe_by_closes` is [`ModulesPage::safe_by_closes`].
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
pub fn pages(
    installed: Vec<hideout_shell::modules_list::Installed>,
    facts: Option<Facts>,
    actions: Option<Box<dyn Actions>>,
    safe_by_closes: bool,
    finder: Option<hideout_supervisor::finder::Finder>,
    fresh: Option<Fresh>,
    grant: Option<crate::keyboard_actions::GrantUi>,
    perm: Option<crate::permission_actions::PermUi>,
    discover: Option<crate::discover::DiscoverUi>,
    host: Option<crate::host_ui::SharedHost>,
) -> Vec<Box<dyn hideout_shell::Page>> {
    // The Allow dialog asks which apps safe mode holds (#1517).
    let perm = match actions.as_deref().and_then(|a| a.held_lookup()) {
        Some(held) => perm.map(|p| p.with_held(held)),
        None => perm,
    };
    // And which apps a waiting update restarts (#1561).
    let perm = match actions.as_deref().and_then(|a| a.update_lookup()) {
        Some(updates) => perm.map(|p| p.with_updates(updates)),
        None => perm,
    };
    vec![Box::new(ModulesPage {
        installed,
        facts,
        actions,
        safe_by_closes,
        finder,
        fresh,
        grant,
        perm,
        discover,
        restarts: Default::default(),
        done: Default::default(),
        ask: Default::default(),
        told: Default::default(),
        off_for_update: Default::default(),
        focus_row: None,
        no_card: Default::default(),
        host,
    })]
}

#[cfg(all(test, windows))]
mod first_run;

#[cfg(windows)]
mod auto_update;

#[cfg(all(test, windows))]
mod tests;
