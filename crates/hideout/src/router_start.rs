// SPDX-License-Identifier: MIT
//! Starts the router (H2.3, contract §8) before the shell: the registry's modules and grants, the
//! router pipe `\\.\pipe\hideout-<user><suffix>`, and the `foxglove-<user><suffix>` alias when
//! `foxglove.exe` doesn't own it; `<suffix>` names a hub folder other than the default (#1010). Then the supervisor (H2.5, §7.7): it takes back what the last hub left
//! running and starts the enabled modules. No window.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc;

use hideout_contract::capability::{tool_class, Capability, ToolClass};
use hideout_router::server::Hub;
use hideout_router::{Router, Settings};
use hideout_supervisor::driver::Supervisor;

use crate::panel_feed::{self, HubFeed};

/// An app added from its own file (`kind = "adopted"`): the ones whose installed file may name
/// pages Hideout's copy lacks (#1743).
fn adopted(m: &hideout_contract::module::Module) -> bool {
    m.kind == hideout_contract::module::Kind::Adopted
}

/// What an outside tool is granted when it connects (S1): only the free set
/// (`capability::tool_class`: read-only state, nothing personal). Everything else is left out;
/// the router says so in words when the tool then calls it. A lab hub (`lab`: own folder, own
/// pipe, lab switches on, said once at start) keeps the old rule so window-free lab runs work:
/// whatever is not sensitive is granted without asking.
pub(crate) fn approve(tool: &str, asked: &[Capability], lab: bool) -> Vec<Capability> {
    if lab {
        let (yes, no): (Vec<_>, Vec<_>) = asked.iter().cloned().partition(|c| !c.sensitive());
        if !no.is_empty() {
            log::warn!(
                "router: {} asked for sensitive {}; left out",
                Router::log_name(tool),
                asked_for_log(&no)
            );
        }
        return yes;
    }
    let (yes, no): (Vec<_>, Vec<_>) = asked
        .iter()
        .cloned()
        .partition(|c| tool_class(c, None) == ToolClass::Free);
    if !no.is_empty() {
        log::info!(
            "router: outside tool {} not granted {}",
            Router::log_name(tool),
            asked_for_log(&no)
        );
    }
    yes
}

/// The most permissions [`asked_for_log`] names; the rest are counted.
const ASKED_LOG_MAX: usize = 8;

/// What an outside tool asked for, for a log line. Each permission is the tool's own text, so
/// each goes through [`Router::log_text`] (cleaned, one line, cut); at most [`ASKED_LOG_MAX`]
/// are named and the rest counted, so the line has a fixed longest length.
pub(crate) fn asked_for_log(asked: &[Capability]) -> String {
    let mut line = asked
        .iter()
        .take(ASKED_LOG_MAX)
        .map(|c| Router::log_text(&c.to_string()))
        .collect::<Vec<_>>()
        .join(", ");
    if asked.len() > ASKED_LOG_MAX {
        line.push_str(&format!(" and {} more", asked.len() - ASKED_LOG_MAX));
    }
    line
}

/// The most characters of one router event the debug log keeps.
const EVENT_LOG_MAX: usize = 300;

/// One router event for the debug log. An event can carry what an outside tool sent (its name,
/// a status key, a message), so the line is cleaned, one line and cut to [`EVENT_LOG_MAX`]
/// characters.
pub(crate) fn event_for_log(event: &impl std::fmt::Debug) -> String {
    hideout_contract::module::clean_line(&format!("{event:?}"), EVENT_LOG_MAX).unwrap_or_default()
}

fn approver(lab: bool) -> hideout_router::Approver {
    Box::new(move |tool, asked| approve(tool, asked, lab))
}

/// What the tab strip asks of the supervisor.
pub struct Hooks(pub Supervisor);

impl hideout_shell::TabHooks for Hooks {
    fn start_again(&mut self, module: &str) {
        self.0.start_again(module);
    }

    fn start_with_defaults(&mut self, module: &str) {
        self.0.start_with_defaults(module);
    }

    fn go_back(&mut self, module: &str) {
        self.0.go_back(module);
    }

    fn turn_off(&mut self, module: &str) {
        // An unsaved off is logged by the supervisor.
        let _ = self.0.turn_off(module);
    }

    fn turn_on(&mut self, module: &str) -> Result<(), String> {
        turn_on_from_card(&self.0, module, |id| {
            crate::review_ask::push(id, crate::review_ask::Pressed::StartAgain);
            hideout_shell::open_module(crate::modules_page::ID);
        })
    }

    fn check_for_updates(&mut self, module: &str) {
        self.0.check_for_updates(module);
    }

    fn update_hub(&mut self) {
        hideout_shell::open_update_page();
    }

    fn update_hub_for(&mut self, module: &str) {
        hideout_shell::open_update_page_at(&self.0.update_hideout_url(module));
    }

    fn force_update(&mut self, module: &str) {
        self.0.force_update(module);
    }

    fn not_now(&mut self, module: &str) {
        self.0.not_now(module);
    }

    fn quarantine(&mut self, module: &str) {
        self.0.quarantine(module);
    }

    fn diagnostics(&mut self, module: &str) -> Option<String> {
        Some(self.0.diagnostics(module, env!("CARGO_PKG_VERSION")))
    }
}

/// **Start again** on a tab card (#1553): the app is turned on. One that needs the user's OK
/// first gets the Allow dialog (`allow`), as from its Apps row; any other refusal is the card's
/// line.
fn turn_on_from_card(
    sup: &Supervisor,
    module: &str,
    allow: impl FnOnce(&str),
) -> Result<(), String> {
    let Err(why) = sup.turn_on(module) else {
        return Ok(());
    };
    if crate::permission_actions::needs_ok(sup.home(), module) {
        allow(module);
        return Ok(());
    }
    Err(if sup.take_on_busy(module) {
        hideout_supervisor::words::START_AGAIN_BUSY.into()
    } else {
        let name = sup.name_of(module);
        hideout_shell::modules_list::turn_on_failed(name.as_deref(), &why)
    })
}

/// What a notification button hands back: `start-again:<id>`, `open:<id>` (a click on the
/// toast itself opens the module too) or `open-log:<id>` (`logs\<id>.log`, as the crash bar's
/// Open log). OK only closes the toast.
pub fn on_toast(sup: &Supervisor, home: &Path, arg: &str) {
    match toast_does(arg, |id| sup.held(id)) {
        ToastDoes::StartAgain(id) => sup.start_again(id),
        // The withdrawn notification (#1026): the check runs, and the page shows its result.
        ToastDoes::CheckUpdates(id) => {
            sup.check_for_updates(id);
            hideout_shell::open_module(id);
        }
        ToastDoes::Open(id) => hideout_shell::open_module(id),
        ToastDoes::OpenLog(id) => hideout_shell::open_module_log(home, id),
        ToastDoes::Nothing => {}
    }
}

/// What one notification argument does, apart from doing it.
#[derive(Debug, PartialEq, Eq)]
enum ToastDoes<'a> {
    StartAgain(&'a str),
    CheckUpdates(&'a str),
    Open(&'a str),
    OpenLog(&'a str),
    Nothing,
}

/// `held`: whether safe mode holds the module now. A toast already sent keeps its Start again
/// button, so a held module's page opens instead (#1517): it says why nothing starts.
fn toast_does(arg: &str, held: impl Fn(&str) -> bool) -> ToastDoes<'_> {
    match arg.split_once(':') {
        Some(("start-again", id)) if held(id) => ToastDoes::Open(id),
        Some(("start-again", id)) => ToastDoes::StartAgain(id),
        Some(("check-updates", id)) => ToastDoes::CheckUpdates(id),
        Some(("open", id)) => ToastDoes::Open(id),
        Some(("open-log", id)) => ToastDoes::OpenLog(id),
        _ => ToastDoes::Nothing,
    }
}

/// The buttons of a supervisor notification with what each hands back: Start again, Open
/// <Module> (the stopped one), Open log (the rollback one); anything else (OK) closes it.
pub fn toast_buttons(id: &str, actions: &[String]) -> Vec<(String, String)> {
    use hideout_supervisor::words;
    let open = actions
        .first()
        .is_some_and(|a| a == words::START_AGAIN || a == words::CHECK_FOR_UPDATES);
    actions
        .iter()
        .enumerate()
        .map(|(i, label)| {
            let arg = if label == words::START_AGAIN {
                format!("start-again:{id}")
            } else if label == words::CHECK_FOR_UPDATES {
                format!("check-updates:{id}")
            } else if label == words::OPEN_LOG {
                format!("open-log:{id}")
            } else if i == 1 && open {
                format!("open:{id}")
            } else {
                String::from("dismiss")
            };
            (label.clone(), arg)
        })
        .collect()
}

/// The supervisor's notifications as Windows toasts (§7.7: once per module per sign-in, never
/// for a restart; the policy decides).
fn notifier(sup: Supervisor, home: &Path) -> hideout_supervisor::driver::Notifier {
    hideout_shell::notify::set_home(home);
    let home = home.to_path_buf();
    Box::new(move |id, title, body, actions| {
        let (sup, home) = (sup.clone(), home.clone());
        hideout_shell::notify::toast(
            title.into(),
            body.into(),
            toast_buttons(id, actions),
            format!("open:{id}"),
            std::sync::Arc::new(move |arg| on_toast(&sup, &home, arg)),
        );
    })
}

/// A lab switch's value: the variable in a build with `lab-switches`, never one in the
/// installed build (which logs a set one, `hideout_registry::lab::log_ignored_switches`).
fn lab_switch(name: &str) -> Option<String> {
    if cfg!(feature = "lab-switches") {
        std::env::var(name).ok()
    } else {
        None
    }
}

/// Whether `HIDEOUT_DISABLE`'s comma list names the microphone service.
fn mic_disabled(list: Option<&str>) -> bool {
    list.unwrap_or_default()
        .split(',')
        .any(|s| s.trim().eq_ignore_ascii_case("mic"))
}

/// The hub's saved secrets: in `store`, under this folder's own names (`suffix`,
/// `HubPaths::secrets_suffix`; only the installed folder's are the installed hub's), for the
/// addition of each app that the saved list of apps holds when a secret is used.
fn keep_secrets(
    router: &mut Router,
    home: &Path,
    suffix: &str,
    store: Box<dyn hideout_router::secrets::SecretStore>,
) {
    let at = home.to_path_buf();
    let additions = move |id: &str| hideout_registry::secrets_addition(&at, id);
    router.keep_secrets(store, home, suffix, Box::new(additions));
}

/// Sets the secrets saved earlier under `id` aside through the running hub, all but the
/// addition `keep`'s ([`hideout_registry::SetAside`]). After every try, whatever it came to,
/// the settings form asks again which secrets are saved: a try that failed may have moved some.
pub fn set_earlier_aside(hub: &Hub, id: &str, keep: &str) -> Result<(), String> {
    let mut done = Err("the router did not answer".to_string());
    hub.act(|router| {
        done = router.set_aside_secrets(id, keep);
        vec![hideout_router::Out::SecretsStale(id.to_string())]
    });
    done
}

/// (v1.44) Registers what Hideout does at a quit for the local services that asked to stop
/// with the app: the tray's Quit, a console signal and the session's end all run it, each
/// within its own limit. Nothing is registered without local services (a lab hub has none). A
/// crashed hub stops nothing.
pub(crate) fn register_quit_stop(hub: &Hub, local: Option<hideout_services::local::LocalServices>) {
    let Some(local) = local else {
        return;
    };
    let hub = hub.clone();
    hideout_shell::session_end::on_quit(std::sync::Arc::new(move |within| {
        quit_stop(&hub, &local, within);
    }));
}

/// The quit's stop: the services the router says asked for it (their grant on file still holds
/// and the version isn't withdrawn), stopped by the local services within `within`.
pub(crate) fn quit_stop(
    hub: &Hub,
    local: &hideout_services::local::LocalServices,
    within: std::time::Duration,
) -> Vec<(String, hideout_services::local::QuitStop)> {
    let services = hub.read(|r| r.local_services_stopping_with_app());
    if services.is_empty() {
        return Vec::new();
    }
    local.stop_with_app(services, within)
}

/// Starts the router and the supervisor; the panel feed is for the shell (§5): every module's
/// manifest is loaded into the router (`ui.register` checked against its panels and actions)
/// and handed to the panel host (tiles, `when`, Keys and Settings). The pipes and the modules'
/// `HIDEOUT_PIPE` carry the folder's suffix (`HubPaths::instance_suffix`). `fresh` is the
/// Modules page's list, which the inventory watch keeps current. `secrets` is where the apps'
/// saved secrets live: the hub gives Windows' credential store, a test one in memory. `copies`
/// gives, for this hub's router, what it can see of standalone copies (`None`: nothing); an app
/// about to start beside an open one is held for a hand-over instead.
pub fn start(
    paths: &hideout_shell::paths::HubPaths,
    fresh: crate::modules_page::Fresh,
    secrets: Box<dyn hideout_router::secrets::SecretStore>,
    copies: impl FnOnce(&Hub) -> Option<std::sync::Arc<dyn crate::handover::Standalone>>,
) -> (Hub, Supervisor, HubFeed) {
    let home = paths.root.as_path();
    let suffix = paths.instance_suffix();
    let suffix = suffix.as_str();
    // Lab mode (#1001, docs/hideout-lab.md): said once, refused with its reason. A build
    // without `lab-switches` has none.
    let lab_mode = hideout_registry::lab::lab_mode_from_env(home);
    let lab = matches!(lab_mode, hideout_registry::lab::LabMode::On);
    match lab_mode {
        hideout_registry::lab::LabMode::On => {
            log::warn!(
                "lab: lab mode on; loading lab modules from {}",
                hideout_registry::lab::LabMode::modules_dir(home).display()
            );
            log::warn!("lab: outside tools keep the lab approver: everything not sensitive is granted without asking");
        }
        hideout_registry::lab::LabMode::Refused(why) => {
            log::warn!("lab: lab mode refused: {why}; no lab modules loaded")
        }
        hideout_registry::lab::LabMode::Off => {}
    }
    // A lab hub may opt into the installed hub's rule for outside tools (free set only, the rest waits
    // for the Allow dialog) so a lab run can see that dialog. Only read when lab mode is on, which a
    // build without `lab-switches` never is.
    let tools_ask = lab && lab_switch("HIDEOUT_LAB_TOOL_ASK").is_some_and(|v| v == "1");
    if tools_ask {
        log::warn!(
            "lab: HIDEOUT_LAB_TOOL_ASK=1; outside tools get the free set and ask for the rest"
        );
    }
    let mut router = Router::new(Settings::default(), approver(lab && !tools_ask));
    keep_secrets(&mut router, home, &paths.secrets_suffix(), secrets);
    // What the user allowed to programs outside Hideout, kept by program file (S1).
    router.load_tools(
        hideout_registry::tools::ToolStore::at(home)
            .load_at_start()
            .unwrap_or_else(|e| {
                // The programs ask again in this run; the file keeps what it says.
                log::warn!("router: tools.json could not be read at start: {e}");
                Vec::new()
            })
            .into_iter()
            .map(|t| (t.image_path, t.image_sha256, t.granted))
            .collect(),
    );
    let mut manifests = Vec::new();
    match hideout_registry::Registry::open_from_env(home) {
        Ok(reg) => {
            for line in &reg.lab_report {
                log::info!("lab: {line}");
            }
            // §7.10: the flag in hideout.toml; Start normally clears it.
            if reg.hub.safe_mode() {
                log::warn!("router: safe mode (hideout.toml); no module starts by itself");
                router.set_safe_mode(true);
            }
            // (v1.41) The user's Gaming mode survives a restart, also a hub update in a game.
            if reg.hub.gaming_on() {
                log::info!("router: Gaming mode is on (hideout.toml)");
                router.set_gaming_toggle(true);
            }
            router.load_registry(&reg);
            manifests.extend(
                reg.inventory
                    .modules
                    .keys()
                    .filter_map(|id| reg.manifest(id)),
            );
            note_needs_hub_names(&reg);
        }
        Err(e) => log::warn!("router: registry not read ({e:?}); no modules"),
    }
    log::info!("router: {} module manifest(s) loaded", manifests.len());
    // Foxglove is not an app of this hub: a copy waiting at sign-in is told at once.
    crate::signin_signal::on_inventory(&manifests.iter().map(|m| m.id.clone()).collect::<Vec<_>>());
    // The panel host draws from every fact it may need: module states, `when` facts such as
    // `apps.seen.<name>`, and bindings. Facts that exist already come out first.
    // Games (v1.42): the list the app watch uses. The user's own list and the built-in one on the
    // user's hub; on a lab hub only its own `games.toml` (never the built-in list or the user's
    // folder), so a lab run can start a program of its own folder and see the tray say so. A lab
    // hub with no such file watches no games. Said to the router before the first snapshot of
    // facts, so no reader is ever told "ok" before the first scan.
    let games = if lab {
        match hideout_appwatch::GameList::user(home) {
            Ok(list) => list,
            Err(e) => {
                log::warn!("appwatch: {e}");
                None
            }
        }
    } else {
        Some(hideout_appwatch::GameList::load(home))
    };
    expect_game_watch(&mut router, games.is_some());
    let early = router.watch_facts(vec![String::new()]);
    let (events, rx) = mpsc::channel();
    let hub = Hub::new(router, events);
    hub.set_folder_suffix(suffix);
    // The host services (§8.10, §8.11, #1102): the network broker, and the microphone unless
    // HIDEOUT_DISABLE lists `mic` (a lab switch: the installed build doesn't read it) or this hub
    // may not touch the real one (#1526: a folder of its own or lab mode; the services say why).
    // Its first facts are in before any module starts.
    let mic = !mic_disabled(lab_switch("HIDEOUT_DISABLE").as_deref());
    // (v1.39) Local services an app declares, started apart from every job; the record of
    // what the hub started is in its folder. Never on a lab hub (#1765 review): it would start
    // and stop the user's real programs, such as LM Studio, from a record of its own.
    let local = (!lab).then(|| crate::local_runner::local_services(home));
    // (v1.44) What an app asked to stop with Hideout (`stop_with_app`) stops when Hideout quits.
    register_quit_stop(&hub, local.clone());
    let mic = hideout_services::start_with_local(&hub, mic, lab, local)
        .mic
        .is_some();
    log::info!(
        "router: host services: net{}",
        if mic { ", mic" } else { " (mic off)" }
    );
    let (side, feed) = panel_feed::feed(hub.clone());
    // `hideout.appwatch` (§4.6, v1.7): only the apps the manifests ask about, by name from the
    // manifests; with none it doesn't run. Its facts go through the router like any hub fact.
    let apps = hideout_appwatch::Control::new(home, {
        let h = hub.clone();
        Box::new(move |changes| {
            h.act(|r| {
                changes
                    .into_iter()
                    .flat_map(|(k, v)| r.publish(&k, v))
                    .collect()
            })
        })
    });
    // The same watch also tells the hub whether a game from the list runs.
    let apps = match games {
        Some(list) => {
            let h = hub.clone();
            apps.with_games(
                list,
                Box::new(move |report| h.act(|r| gaming_report(r, report))),
            )
        }
        None => apps,
    };
    // Modules that join or leave later add and drop their names through the same control
    // (the inventory watch, #1111).
    apps.set_modules(manifests.iter().map(|m| (m.id.clone(), m.watched_apps())));
    // An app's pages are drawn from the start, also one its installed file added since it was
    // added to Hideout (#1743). One look for every app, at start only.
    let found = if manifests.iter().any(adopted) {
        crate::installed_pages::found(home)
    } else {
        Vec::new()
    };
    for m in manifests {
        side.manifest(crate::installed_pages::with_installed_here(home, m, &found));
    }
    // The inventory watch starts at the end, once the supervisor runs (#1054).
    let gone = side.clone();
    for o in &early {
        crate::signin_signal::on_event(o);
        side.on_router(o);
    }
    #[cfg(windows)]
    {
        let name = hub.router_pipe();
        match hub.serve_pipe(&name) {
            Ok(_) => log::info!("router: serving {name}"),
            Err(e) => log::error!("router: {name}: {e}"),
        }
        // §8.2, §8.6: the alias only once foxglove.exe no longer owns the name. A probe checks the
        // server's process first (#1143 P4): a live foxglove.exe keeps the name, and so does an
        // unverified server (ignored, never trusted).
        let alias = hub.alias_pipe();
        match hub.serve_alias(&alias) {
            hideout_router::AliasOutcome::Served => {
                log::info!("router: serving the alias {alias}")
            }
            hideout_router::AliasOutcome::Left(why) => log::warn!("router: alias: {why}"),
            hideout_router::AliasOutcome::Failed(e) => {
                log::info!("router: alias {alias} not served (owned elsewhere): {e}")
            }
        }
    }
    // After the pipe is served, so modules it starts or takes back can connect. Router events
    // wait in the channel until then.
    let copies = copies(&hub);
    let copy_open = |id: &str| {
        copies
            .as_ref()
            .is_some_and(|s| s.seen(id) != crate::handover::Seen::No)
    };
    let sup = Supervisor::start_beside(home, hub.clone(), Some(&copy_open));
    // A `launch` button on an app's page (v1.29): only the panel host's press reaches this.
    {
        let sup = sup.clone();
        let held_by = sup.clone();
        side.set_launcher(crate::app_launch::launcher(
            paths.clone(),
            std::sync::Arc::new(move |app| held_by.held(app)),
            std::sync::Arc::new(move |app, launch| sup.launch_declared(app, launch)),
        ));
    }
    // Activation facts already set (§4.6, v1.10): once the supervisor knows its modules. The
    // Activate events wait in the channel for the events thread below.
    hub.act(|r| r.activation_due(None));
    sup.set_notifier(notifier(sup.clone(), home));
    // Programs an app's page keeps running (§4.11, v1.37): nothing starts from a page under lab
    // control; the switch pass reads the saved settings on a thread of its own.
    {
        let paths = paths.clone();
        sup.set_host_gate(std::sync::Arc::new(move || {
            hideout_shell::lab_control::enabled(&paths)
        }));
        let sup = sup.clone();
        let started = std::thread::Builder::new()
            .name("hosted-at-start".into())
            .spawn(move || sup.host_at_start());
        if let Err(e) = started {
            log::warn!("router: kept programs not started with Hideout: {e}");
        }
    }
    // Check for updates (#1026) and the catalog fetch (#1049): a normal hub fetches each
    // source once now and the module's source on Check for updates (no source configured:
    // nothing is fetched and the check reads "Couldn't check"). A lab hub reads no trust; its
    // check re-reads lab-withdrawn.json (the registry reads it again on every open), the lab's
    // stand-in for a fresh catalog.
    if hideout_registry::lab::lab_mode_from_env(home).on() {
        sup.set_refresh(std::sync::Arc::new(|id: &str| {
            log::info!("lab: check for updates for {id}: lab-withdrawn.json read again");
            Ok(())
        }));
    } else {
        let fetch: crate::catalog_fetch::Fetcher =
            std::sync::Arc::new(crate::https::WinHttp::default());
        sup.set_refresh(crate::catalog_fetch::refresh(home, fetch.clone()));
        crate::catalog_fetch::fetch_at_start(home, sup.clone(), fetch);
    }
    // An answer the Apps page waits for from another thread asks for a frame.
    {
        let side = side.clone();
        fresh.set_waker(move || side.wake());
    }
    // An app's page coming on screen: the Apps page reads a dev-folder app's own file again.
    {
        let fresh = fresh.clone();
        side.on_opened(move |id| fresh.put_look(id));
    }
    // A Remove that waited for its module to stop and then failed: the page shows the error.
    {
        let (fresh, side) = (fresh.clone(), side.clone());
        sup.set_remove_done(std::sync::Arc::new(move |id: &str, r| {
            if r.is_err() && fresh.put_failed(id) {
                side.wake();
            }
        }));
    }
    let s = sup.clone();
    let tools = hideout_registry::tools::ToolStore::at(home);
    let tools_fresh = fresh.clone();
    let tools_hub = hub.clone();
    std::thread::Builder::new()
        .name("hideout-router-events".into())
        .spawn(move || {
            for event in rx {
                // The Apps page lists what is kept: it reads the record again when it changed.
                let held = || tools_hub.read(kept_tools);
                if let Some(voided) =
                    keep_tools(&tools, held, &event, &hideout_supervisor::now_utc())
                {
                    tools_fresh.put_tools(voided.as_deref());
                    side.wake();
                }
                crate::signin_signal::on_event(&event);
                s.on_router(&event);
                side.on_router(&event);
                log::debug!("router: {}", event_for_log(&event));
            }
        })
        .expect("router events thread");
    // The apps that can also run on their own: the tray offers that while they are on (#1705).
    let own = copies.as_ref().map(|c| c.apps()).unwrap_or_default();
    watch_inventory(home, gone, hub.clone(), sup.clone(), fresh, apps, own);
    (hub, sup, feed)
}

/// What the router holds of programs outside Hideout, as `tools.json` keeps it: oldest first.
pub(crate) fn kept_tools(r: &Router) -> Vec<hideout_registry::tools::Kept> {
    r.approved_tools()
        .into_iter()
        .map(|(id, granted)| (id.image_path, id.image_sha256, granted))
        .collect()
}

/// Makes `tools.json` say what the router holds after the user allowed an outside program
/// (stamped `now`) or a program's answer went void. `held` reads the router while the record's
/// lock is held, so the file never says more than the router: an Allow written late does not
/// bring back a program the user forgot meanwhile. Answers `Some` when the event was about
/// that record, with the path of a program whose file changed (its record is void).
///
/// In a run whose start could not read `tools.json` the router does not hold what the file
/// says, so only the one record the event is about is changed: the other programs' records
/// stay as they are.
pub(crate) fn keep_tools(
    store: &hideout_registry::tools::ToolStore,
    held: impl FnOnce() -> Vec<hideout_registry::tools::Kept>,
    event: &hideout_router::Out,
    now: &str,
) -> Option<Option<String>> {
    use hideout_router::Out;
    let (done, voided) = match event {
        Out::ToolRemembered {
            image_path,
            image_sha256,
            granted,
        } if store.unread() => {
            // Still only what the router holds now: a program forgotten meanwhile stays out.
            let still = held().iter().any(|(p, h, _)| {
                hideout_registry::tools::same_path(p, image_path) && h == image_sha256
            });
            let done = if still {
                store.remember(image_path, image_sha256, granted, Some(now))
            } else {
                Ok(())
            };
            (done, None)
        }
        Out::ToolVoided(path) if store.unread() => (store.void_path(path), Some(path.clone())),
        Out::ToolRemembered {
            image_path,
            image_sha256,
            ..
        } => (
            store.sync(held, Some((image_path, image_sha256, now))),
            None,
        ),
        Out::ToolVoided(path) => (store.sync(held, None), Some(path.clone())),
        _ => return None,
    };
    if let Err(e) = done {
        log::warn!("router: tools.json not written: {e}");
    }
    Some(voided)
}

/// The inventory watch (§7.1, #1012.4, #1054): a module that leaves the inventory has its
/// tabs and pop-outs closed and is dropped by the supervisor and the router (the registry
/// refuses to remove a running module); on any change the Modules page gets the list again.
fn watch_inventory(
    home: &Path,
    side: panel_feed::RouterSide,
    hub: Hub,
    sup: Supervisor,
    fresh: crate::modules_page::Fresh,
    apps: hideout_appwatch::Control,
    own: Vec<String>,
) {
    let at = home.to_path_buf();
    // Added ids the registry didn't hold yet (a lab folder copied before its manifest): while
    // any waits, a change of only files inside `lab-modules\` is read too (#1076).
    let mut waiting = std::collections::BTreeSet::new();
    // Ids learnt that way: asked again at each change, so an install that enables the module
    // in a second write (`hideout.toml` after `inventory.json`) still starts it.
    let mut late = std::collections::BTreeSet::<String>::new();
    // R3: the rebuild watches follow the enrolled apps; synced at start and at each change.
    let mut rebuilds = <crate::rebuild_start::Watches>::default();
    let settled: crate::rebuild_start::Settled = {
        let fresh = fresh.clone();
        // A changed app file that asks for nothing new is used at once (slice 8b).
        std::sync::Arc::new(move |id: &str| fresh.put_settled(id))
    };
    // Which addition of each app the last read held (`Installed::addition`).
    let mut additions = BTreeMap::new();
    // The last read here failed: what a form was told meanwhile may be old.
    let mut unread = false;
    // A marker `--adopt` left while no hub watched: every form starts fresh anyway.
    let _ = std::fs::remove_file(at.join(crate::adopt::RECHECK_MARKER));
    if let Ok(reg) = hideout_registry::Registry::open_from_env(&at) {
        rebuilds.sync(&reg, &sup, &settled);
        additions = additions_of(&reg);
        note_on_its_own(&reg, &own);
    }
    let watched = crate::inventory_watch::start(
        home,
        Box::new(move |change| {
            if change.files_only && waiting.is_empty() {
                // Only files inside a lab module's folder changed: nothing to read again.
                return;
            }
            // The router and the supervisor forget first, so whoever the shell's removal
            // message wakes already sees the module gone.
            for id in &change.removed {
                waiting.remove(id);
                late.remove(id);
                sup.forget(id);
                hub.act(|r| r.forget_module(id));
                side.removed(id);
                apps.remove_module(id);
            }
            // One read for the supervisor and the page, so the page never lists what the
            // supervisor hasn't seen (#1076). A failed read keeps the page's last list.
            // Noted before the read: an Allow after this count is newer than what is read below,
            // so the narrow pass leaves that module alone (#1375), and an asked list taken after
            // it is only added to.
            let (allow_seq, asked_seq) = hub.read(|r| (r.allow_seq(), r.asked_seq()));
            let mut reg = match hideout_registry::Registry::open_from_env(&at) {
                Ok(r) => r,
                Err(e) => {
                    log::warn!(
                        "Modules page: the installed modules couldn't be read ({e}); the last list stays"
                    );
                    waiting.extend(change.added.iter().cloned());
                    unread = true;
                    return;
                }
            };
            // An app added anew has none of the earlier saved secrets: its form asks again. So
            // does every app's after a failed read, or after `--adopt` tried to set some aside
            // (its marker is taken away here, so that one try asks once).
            let now = additions_of(&reg);
            let marker = std::fs::remove_file(at.join(crate::adopt::RECHECK_MARKER)).is_ok();
            for id in ask_again(&additions, &now, std::mem::take(&mut unread), marker) {
                side.secrets_stale(&id);
            }
            additions = now;
            // A dev-folder move whose chain no longer holds goes void on disk before the file is
            // read for the grants, so a refused build is never left `on` (re-ask, not a revive).
            let _ = reg.void_unchained_dev_keyboards(&hideout_supervisor::now_utc());
            // The keyboard grants as the file says now (#1155-B): a turn-off or a void closes the
            // legacy module's areas at once.
            let grants = hideout_supervisor::driver::keyboard_grants(&reg)
                .into_iter()
                .collect();
            // A kept build moved the record to a new hash of the same file (attested update or
            // follow-folder, #1267): follow that first, then narrow as ever.
            let moves = reg.attested_keyboard_moves();
            // One act: no module request is served between the follow and the narrow.
            hub.act(|r| {
                let mut out = r.adopt_keyboard_moves(&moves);
                // The file can only narrow a grant; widening is the user's Allow or the hub's start.
                out.extend(r.narrow_keyboard_grants_read_at(&grants, allow_seq));
                out
            });
            // Every other grant the same way: effective = in memory ∩ file (#1178).
            let files: std::collections::HashMap<String, Vec<String>> = reg
                .inventory
                .modules
                .iter()
                .map(|(k, m)| (k.clone(), m.granted.clone()))
                .collect();
            // What each app asks for comes from the same read: an update that newly asks for a
            // permission takes the matching declaration back until it is allowed (#1534).
            let asked = hideout_router::Asked::read(&reg);
            hub.act(|r| {
                r.set_asked(asked, asked_seq);
                r.narrow_module_grants_read_at(&files, allow_seq)
            });
            // Joined after the start (#1076): the router and the supervisor learn it, so an
            // enabled module starts now; the panel host gets its manifest. Taken from this read,
            // not from the watch's ids: those came from a read a moment earlier, which a write
            // landing in between makes older than the page's list.
            for id in &late {
                let _ = sup.learn_from(&reg, id);
            }
            waiting.extend(change.added.iter().cloned());
            let new: Vec<String> = reg
                .inventory
                .modules
                .keys()
                .filter(|id| !late.contains(*id) && !hub.read(|r| r.knows_module(id)))
                .cloned()
                .collect();
            for id in new {
                waiting.remove(&id);
                if let Some(m) = sup.learn_from(&reg, &id) {
                    if let Some(m) = m {
                        apps.set_module(&m.id, m.watched_apps());
                        let m = if adopted(&m) {
                            let found = crate::installed_pages::found(&at);
                            crate::installed_pages::with_installed_here(&at, m, &found)
                        } else {
                            m
                        };
                        side.manifest(m);
                    }
                    late.insert(id);
                }
            }
            // An app saved as off by now no longer has an unsaved Off; for one still saved as
            // on, a change of the app list tries to save its Off once more (#1553, #1561).
            sup.reread_off();
            note_needs_hub_names(&reg);
            note_on_its_own(&reg, &own);
            rebuilds.sync(&reg, &sup, &settled);
            // Added but not in the registry yet (a lab folder whose manifest isn't written):
            // kept, so a change of only files inside it is read again.
            waiting.retain(|id| !reg.inventory.modules.contains_key(id));
            if fresh.put(crate::modules_page::list(&reg)) {
                side.wake();
            }
        }),
    );
    if let Err(e) = watched {
        log::warn!(
            "inventory watch not started: {e}; installs and removals show at the next start"
        );
    }
}

/// Each app's id and the addition of it that `reg` holds.
fn additions_of(reg: &hideout_registry::Registry) -> BTreeMap<String, Option<String>> {
    reg.inventory
        .modules
        .iter()
        .map(|(id, m)| (id.clone(), m.addition.clone()))
        .collect()
}

/// The ids whose settings forms ask again which secrets are saved: every one of `now` after a
/// failed read (`unread`) or `--adopt`'s marker (`marker`), else those whose addition is not
/// the one `before` held.
fn ask_again(
    before: &BTreeMap<String, Option<String>>,
    now: &BTreeMap<String, Option<String>>,
    unread: bool,
    marker: bool,
) -> Vec<String> {
    now.iter()
        .filter(|(id, addition)| unread || marker || before.get(*id) != Some(*addition))
        .map(|(id, _)| id.clone())
        .collect()
}

/// Tells the tray which of `own`, the apps that can also run on their own, are saved on in
/// Hideout: running or not, it offers each of those a way back (#1705).
fn note_on_its_own(reg: &hideout_registry::Registry, own: &[String]) {
    for id in own {
        let on = reg.inventory.modules.contains_key(id) && reg.hub.enabled(id);
        hideout_shell::marks::note_on_its_own(id, on);
    }
}

/// The tray names a module whose manifest asks for a newer hub by its head's name (#1096): the
/// panel feed gets no manifest for it, so it would otherwise say the id.
fn note_needs_hub_names(reg: &hideout_registry::Registry) {
    for id in reg.inventory.modules.keys() {
        if let Some(h) = reg.manifest_head(id) {
            hideout_shell::marks::note_name(id, &h.name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hideout_shell::hideout_panels::PanelFeed;
    use hideout_supervisor::words;

    /// An app watch control whose facts go nowhere.
    fn no_apps(home: &Path) -> hideout_appwatch::Control {
        hideout_appwatch::Control::new(home, Box::new(|_| {}))
    }

    /// Secrets in memory that the test shares with its routers. Never the user's own
    /// credential store.
    #[derive(Clone, Default)]
    struct Saved(std::sync::Arc<std::sync::Mutex<hideout_router::secrets::MemorySecrets>>);

    impl hideout_router::secrets::SecretStore for Saved {
        fn get(&self, target: &str) -> Option<String> {
            self.0.lock().unwrap().get(target)
        }
        fn set(&mut self, target: &str, value: Option<&str>) -> Result<(), String> {
            self.0.lock().unwrap().set(target, value)
        }
        fn remove_all(&mut self, root: &str, module: &str) -> Result<(), String> {
            self.0.lock().unwrap().remove_all(root, module)
        }
    }

    impl Saved {
        fn names(&self) -> Vec<String> {
            let mut v: Vec<String> = self.0.lock().unwrap().0.keys().cloned().collect();
            v.sort();
            v
        }
    }

    const VAULT: &str = "example.side.vault";

    /// Adds version `version` of a service app with one declared secret, from the folder `src`,
    /// to the hub folder `home`. It is not turned on, and its program does not exist.
    fn add_vault(home: &Path, src: &Path, version: &str) {
        std::fs::create_dir_all(src).unwrap();
        std::fs::write(
            src.join("module.toml"),
            format!(
                "id = \"{VAULT}\"\nname = \"Vault\"\nversion = \"{version}\"\n\
                 kind = \"service\"\nfamily = \"third-party\"\nhub = \"1.0\"\n\
                 visibility = \"private\"\nrun = [\"missing.exe\"]\n\
                 permissions = [\"secrets\"]\n\
                 [[secrets]]\nname = \"token\"\nlabel = \"Token\"\n"
            ),
        )
        .unwrap();
        hideout_registry::Registry::open(home, true)
            .unwrap()
            .install(src, "2026-11-28T00:00:00Z", &|_, _| Ok(()))
            .unwrap();
    }

    /// #1496, window-free, the hub's start itself on a temp folder: the router it builds keeps
    /// secrets in the store it is given, under this folder's own names and the app's addition.
    #[cfg(windows)]
    #[test]
    fn the_started_hub_keeps_secrets_under_its_folders_names() {
        let base =
            crate::scratch::temp_dir().join(format!("hideout-rs-started-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        add_vault(&home, &base.join("app"), "0.1.0");
        let paths = hideout_shell::paths::HubPaths::in_folder(&home);
        let saved = Saved::default();
        let (hub, _sup, _feed) = start(&paths, Default::default(), Box::new(saved.clone()), |_| {
            None
        });
        hub.act(|r| r.set_secret(VAULT, "token", Some("one".into()), 1));
        let suffix = paths.secrets_suffix();
        assert_eq!(suffix.len(), 17, "{suffix}");
        let addition = hideout_registry::secrets_addition(&home, VAULT)
            .unwrap()
            .unwrap();
        assert_eq!(
            saved.names(),
            [format!("Hideout{suffix}/{VAULT}/@{addition}/token")]
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #1496, window-free, the hub's own wiring on a temp folder: an app keeps its secrets over
    /// an update and a restart; a hub with another folder suffix has its own names; and an app
    /// added again after a removal that deleted nothing reads none of the old values.
    #[test]
    fn saved_secrets_belong_to_one_hub_folder_and_one_addition() {
        let base =
            crate::scratch::temp_dir().join(format!("hideout-rs-secrets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        let id = VAULT;
        let open = || hideout_registry::Registry::open(&home, true).unwrap();
        // One source folder: the same app each time.
        let add = |version: &str| add_vault(&home, &base.join("app"), version);
        let saved = Saved::default();
        let start = |suffix: &str| {
            let mut router = Router::new(Settings::default(), approver(false));
            keep_secrets(&mut router, &home, suffix, Box::new(saved.clone()));
            router.load_registry(&open());
            router
        };
        let none: [&str; 0] = [];

        add("0.1.0");
        let mut installed = start("");
        installed.set_secret(id, "token", Some("one".into()), 1);
        let addition = open().inventory.modules[id].addition.clone().unwrap();
        let first = format!("Hideout/{id}/@{addition}/token");
        assert_eq!(saved.names(), [first.as_str()]);
        add("0.2.0");
        assert_eq!(installed.secrets_saved(id), ["token"], "after an update");
        assert_eq!(start("").secrets_saved(id), ["token"], "after a restart");

        // The same app record in a hub with another folder.
        let mut other = start(".0123456789abcdef");
        assert_eq!(other.secrets_saved(id), none);
        other.set_secret(id, "token", Some("two".into()), 2);
        let theirs = format!("Hideout.0123456789abcdef/{id}/@{addition}/token");
        assert_eq!(saved.names(), [theirs.as_str(), first.as_str()]);
        other.set_secret(id, "token", None, 3);
        assert_eq!(saved.names(), [first.as_str()]);

        // Removed with no hub deleting anything, then added again.
        open().remove(id).unwrap();
        assert_eq!(installed.secrets_saved(id), none, "while removed");
        add("0.2.0");
        assert_eq!(
            installed.secrets_saved(id),
            none,
            "the same run reads them again"
        );
        assert_eq!(start("").secrets_saved(id), none, "a new run reads them");
        assert_eq!(saved.names(), [first.as_str()]);

        // A list that can't be read: nothing is written.
        std::fs::write(home.join("inventory.json"), b"{ not json").unwrap();
        let out = installed.set_secret(id, "token", Some("three".into()), 4);
        assert!(
            matches!(
                &out[..],
                [hideout_router::Out::HubResult { result: Err(_), .. }]
            ),
            "{out:?}"
        );
        assert_eq!(saved.names(), [first.as_str()]);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #1496, window-free: a settings form that showed a saved secret keeps it over an update,
    /// and asks again once the watch reads that the app was added anew, with no restart. Start
    /// event: each add; stop event: the feed's wake; 10 s is the fallback only.
    #[cfg(windows)]
    #[test]
    fn a_form_asks_about_secrets_again_when_its_app_is_added_anew() {
        use hideout_shell::hideout_panels::{Inbound, PanelFeed, PanelHost};
        let base =
            crate::scratch::temp_dir().join(format!("hideout-rs-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        add_vault(&home, &base.join("app"), "0.1.0");
        let mut router = Router::new(Settings::default(), approver(false));
        keep_secrets(&mut router, &home, "", Box::new(Saved::default()));
        router.load_registry(&hideout_registry::Registry::open_from_env(&home).unwrap());
        let (events, rx) = mpsc::channel();
        let hub = Hub::new(router, events);
        hub.set_folder_suffix(&hideout_router::server::folder_suffix(&home));
        let (side, mut feed) = panel_feed::feed(hub.clone());
        let (woke, wakes) = mpsc::channel::<()>();
        let woke = std::sync::Mutex::new(woke);
        feed.set_waker(Box::new(move || {
            let _ = woke.lock().unwrap().send(());
        }));
        let answers = side.clone();
        std::thread::spawn(move || {
            for o in rx {
                answers.on_router(&o);
            }
        });
        let sup = Supervisor::start(&home, hub.clone());
        let fresh = crate::modules_page::Fresh::default();
        watch_inventory(
            &home,
            side,
            hub.clone(),
            sup,
            fresh.clone(),
            no_apps(&home),
            Vec::new(),
        );
        hub.act(|r| r.set_secret(VAULT, "token", Some("one".into()), 1));

        let mut host = PanelHost::default();
        assert!(
            form_shows(&mut host, &mut feed, &wakes, true),
            "the form never showed it"
        );

        // An update of the same app: its secrets stay, and the form is left alone.
        add_vault(&home, &base.join("app"), "0.2.0");
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !fresh
            .take()
            .is_some_and(|l| l.iter().any(|m| m.version == "0.2.0"))
        {
            assert!(std::time::Instant::now() < until, "the update wasn't read");
            let _ = wakes.recv_timeout(std::time::Duration::from_millis(200));
        }
        let seen = feed.drain();
        let stale = Inbound::SecretsStale {
            module: VAULT.into(),
        };
        assert!(!seen.contains(&stale), "{seen:?}");

        // Added from another folder: another app under the same id.
        add_vault(&home, &base.join("other"), "0.3.0");
        assert!(
            form_shows(&mut host, &mut feed, &wakes, false),
            "the form still says saved"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The settings form's draws until it shows `want` for the vault's secret: each asks, then
    /// sends what was queued. Stop event: the feed's wake; 10 s is the fallback only.
    #[cfg(windows)]
    fn form_shows(
        host: &mut hideout_shell::hideout_panels::PanelHost,
        feed: &mut panel_feed::HubFeed,
        wakes: &mpsc::Receiver<()>,
        want: bool,
    ) -> bool {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < until {
            let _ = host.pump(feed, std::time::Instant::now());
            let saved = host.secret_saved(VAULT, "token");
            host.send_out(feed);
            if saved == want {
                return true;
            }
            let _ = wakes.recv_timeout(std::time::Duration::from_millis(200));
        }
        false
    }

    /// #1541, window-free: after a try at setting aside, also one that stopped part-way, the
    /// settings form asks again which secrets are saved.
    #[cfg(windows)]
    #[test]
    fn a_form_asks_about_secrets_again_after_a_try_at_setting_aside() {
        use hideout_shell::hideout_panels::PanelHost;
        let base =
            crate::scratch::temp_dir().join(format!("hideout-rs-aside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        add_vault(&home, &base.join("app"), "0.1.0");
        let saved = Saved::default();
        let mut router = Router::new(Settings::default(), approver(false));
        keep_secrets(&mut router, &home, "", Box::new(saved.clone()));
        router.load_registry(&hideout_registry::Registry::open_from_env(&home).unwrap());
        let (events, rx) = mpsc::channel();
        let hub = Hub::new(router, events);
        let (side, mut feed) = panel_feed::feed(hub.clone());
        let (woke, wakes) = mpsc::channel::<()>();
        let woke = std::sync::Mutex::new(woke);
        feed.set_waker(Box::new(move || {
            let _ = woke.lock().unwrap().send(());
        }));
        std::thread::spawn(move || {
            for o in rx {
                side.on_router(&o);
            }
        });
        hub.act(|r| r.set_secret(VAULT, "token", Some("one".into()), 1));
        let mut host = PanelHost::default();
        assert!(
            form_shows(&mut host, &mut feed, &wakes, true),
            "the form never showed it"
        );

        // What a try that stops part-way leaves: the value gone from its name, the app's record
        // as it was. This store can set nothing aside, so the try itself fails.
        let moved = saved.names().remove(0);
        hideout_router::secrets::SecretStore::set(&mut saved.clone(), &moved, None).unwrap();
        assert!(set_earlier_aside(&hub, VAULT, "another").is_err());
        assert!(
            form_shows(&mut host, &mut feed, &wakes, false),
            "the form still says saved"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #1553: after `--adopt`'s marker or a failed read every listed app is asked about again,
    /// else only one whose addition changed.
    #[test]
    fn the_marker_has_every_listed_app_ask_again() {
        let held = |second: &str| {
            BTreeMap::from([
                ("example.one".to_string(), Some("1".to_string())),
                ("example.two".to_string(), Some(second.to_string())),
            ])
        };
        let before = held("2");
        let every = ["example.one", "example.two"];
        assert_eq!(ask_again(&before, &before, false, true), every);
        assert_eq!(ask_again(&before, &before, true, false), every);
        assert!(ask_again(&before, &before, false, false).is_empty());
        assert_eq!(
            ask_again(&before, &held("3"), false, false),
            ["example.two"]
        );
    }

    /// #1553, window-free, the watch's own wiring on a temp folder: a marker found at the start
    /// goes, and one written later has a form that showed a saved secret ask again, though the
    /// list of apps did not change. Stop event: the feed's wake; 10 s is the fallback only.
    #[cfg(windows)]
    #[test]
    fn a_form_asks_about_secrets_again_after_the_adopt_marker() {
        use hideout_shell::hideout_panels::PanelHost;
        let base =
            crate::scratch::temp_dir().join(format!("hideout-rs-marker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        add_vault(&home, &base.join("app"), "0.1.0");
        let saved = Saved::default();
        let mut router = Router::new(Settings::default(), approver(false));
        keep_secrets(&mut router, &home, "", Box::new(saved.clone()));
        router.load_registry(&hideout_registry::Registry::open_from_env(&home).unwrap());
        let (events, rx) = mpsc::channel();
        let hub = Hub::new(router, events);
        hub.set_folder_suffix(&hideout_router::server::folder_suffix(&home));
        let (side, mut feed) = panel_feed::feed(hub.clone());
        let (woke, wakes) = mpsc::channel::<()>();
        let woke = std::sync::Mutex::new(woke);
        feed.set_waker(Box::new(move || {
            let _ = woke.lock().unwrap().send(());
        }));
        let answers = side.clone();
        std::thread::spawn(move || {
            for o in rx {
                answers.on_router(&o);
            }
        });
        let sup = Supervisor::start(&home, hub.clone());
        let fresh = crate::modules_page::Fresh::default();
        let marker = home.join(crate::adopt::RECHECK_MARKER);
        std::fs::write(&marker, b"").unwrap();
        watch_inventory(
            &home,
            side,
            hub.clone(),
            sup,
            fresh,
            no_apps(&home),
            Vec::new(),
        );
        assert!(!marker.exists(), "the marker found at the start stayed");
        hub.act(|r| r.set_secret(VAULT, "token", Some("one".into()), 1));
        let mut host = PanelHost::default();
        assert!(
            form_shows(&mut host, &mut feed, &wakes, true),
            "the form never showed it"
        );

        // What `--adopt` leaves after a try: the value gone from its name, the app's record as
        // it was, and the marker.
        let moved = saved.names().remove(0);
        hideout_router::secrets::SecretStore::set(&mut saved.clone(), &moved, None).unwrap();
        std::fs::write(&marker, b"").unwrap();
        assert!(
            form_shows(&mut host, &mut feed, &wakes, false),
            "the form still says saved"
        );
        assert!(!marker.exists(), "the marker stayed");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #1496, window-free: after the watch could not read the hub's files, the next good read
    /// has every app's settings form ask about its secrets again. The two removals are the
    /// events that show the failed read is over: the second is seen only after the first's
    /// read. Stop event: the feed's wake; 10 s is the fallback only.
    #[cfg(windows)]
    #[test]
    fn a_form_asks_about_secrets_again_after_a_failed_read() {
        use hideout_shell::hideout_panels::{Inbound, PanelFeed};
        let base =
            crate::scratch::temp_dir().join(format!("hideout-rs-unread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        add_vault(&home, &base.join("app"), "0.1.0");
        let inventory = home.join("inventory.json");
        let replace = |path: &Path, bytes: &[u8]| {
            let temp = path.with_extension("tmp");
            std::fs::write(&temp, bytes).unwrap();
            std::fs::rename(&temp, path).unwrap();
        };
        let change_apps = |change: &dyn Fn(&mut serde_json::Map<String, serde_json::Value>)| {
            let mut list: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&inventory).unwrap()).unwrap();
            change(list["modules"].as_object_mut().unwrap());
            replace(&inventory, &serde_json::to_vec(&list).unwrap());
        };
        change_apps(&|apps| {
            for id in ["a.art", "b.beat"] {
                apps.insert(
                    id.into(),
                    serde_json::json!({"version": "1.0.0", "kind": "service",
                        "family": "foxglove", "visibility": "public", "source": "sideload",
                        "channel": "stable", "installed": "2026-11-10T00:00:00Z", "files": {}}),
                );
            }
        });
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        let mut router = Router::new(Settings::default(), approver(false));
        router.load_registry(&reg);
        let (events, _rx) = mpsc::channel();
        let hub = Hub::new(router, events);
        hub.set_folder_suffix(&hideout_router::server::folder_suffix(&home));
        let (side, mut feed) = panel_feed::feed(hub.clone());
        let (woke, wakes) = mpsc::channel::<()>();
        let woke = std::sync::Mutex::new(woke);
        feed.set_waker(Box::new(move || {
            let _ = woke.lock().unwrap().send(());
        }));
        let sup = Supervisor::start(&home, hub.clone());
        watch_inventory(
            &home,
            side,
            hub.clone(),
            sup,
            Default::default(),
            no_apps(&home),
            Vec::new(),
        );
        let mut seen = Vec::new();
        let mut until_seen = |want: Inbound, seen: &mut Vec<Inbound>| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !seen.contains(&want) {
                assert!(std::time::Instant::now() < until, "{want:?}: {seen:?}");
                let _ = wakes.recv_timeout(std::time::Duration::from_millis(200));
                seen.extend(feed.drain());
            }
        };

        let settings = home.join("hideout.toml");
        let good = std::fs::read(&settings).unwrap_or_default();
        replace(&settings, b"not = [settings");
        assert!(hideout_registry::Registry::open_from_env(&home).is_err());
        for id in ["a.art", "b.beat"] {
            change_apps(&|apps| {
                apps.remove(id);
            });
            until_seen(Inbound::ModuleRemoved { module: id.into() }, &mut seen);
        }
        let stale = Inbound::SecretsStale {
            module: VAULT.into(),
        };
        assert!(!seen.contains(&stale), "{seen:?}");
        replace(&settings, &good);
        until_seen(stale, &mut seen);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #1054.1–2, window-free: the watch's chain on a temp hub folder with a real router,
    /// supervisor and feed. A removal tells the shell, and the router forgets the module; an
    /// install and the removal both give the Modules page a fresh list. Start event: the
    /// inventory write; stop event: the feed's wake; 10 s is the fallback only.
    #[cfg(windows)]
    #[test]
    fn a_removal_and_an_install_reach_the_router_and_the_modules_page() {
        use hideout_shell::hideout_panels::{Inbound, PanelFeed};
        let home =
            crate::scratch::temp_dir().join(format!("hideout-rs-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let entry = |id: &str| {
            format!(
                r#""{id}": {{"version": "1.0.0", "kind": "service", "family": "foxglove",
                   "visibility": "public", "source": "sideload", "channel": "stable",
                   "installed": "2026-11-10T00:00:00Z", "files": {{}}}}"#
            )
        };
        let save = |ids: &[&str]| {
            let m: Vec<_> = ids.iter().map(|id| entry(id)).collect();
            let text = format!(
                r#"{{"format": "hideout-inventory-v1", "modules": {{{}}}}}"#,
                m.join(",")
            );
            std::fs::write(home.join("inventory.json.tmp"), text).unwrap();
            std::fs::rename(home.join("inventory.json.tmp"), home.join("inventory.json")).unwrap();
        };
        save(&["a.art", "b.beat"]);
        let reg = hideout_registry::Registry::open_from_env(&home).unwrap();
        let mut router = Router::new(Settings::default(), approver(false));
        router.load_registry(&reg);
        assert!(router.knows_module("b.beat"));
        let (events, _rx) = mpsc::channel();
        let hub = Hub::new(router, events);
        hub.set_folder_suffix(&hideout_router::server::folder_suffix(&home));
        let (side, mut feed) = panel_feed::feed(hub.clone());
        let (woke, wakes) = mpsc::channel::<()>();
        let woke = std::sync::Mutex::new(woke);
        feed.set_waker(Box::new(move || {
            let _ = woke.lock().unwrap().send(());
        }));
        let sup = Supervisor::start(&home, hub.clone());
        let fresh = crate::modules_page::Fresh::default();
        watch_inventory(
            &home,
            side,
            hub.clone(),
            sup,
            fresh.clone(),
            no_apps(&home),
            Vec::new(),
        );
        let mut ids_after = |want: &[&str]| -> Vec<Inbound> {
            let mut seen = Vec::new();
            loop {
                wakes
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .expect("no wake from the watch");
                seen.extend(feed.drain());
                if let Some(list) = fresh.take() {
                    let ids: Vec<_> = list.iter().map(|m| m.id.as_str()).collect();
                    if ids == want {
                        return seen;
                    }
                }
            }
        };
        save(&["a.art", "b.beat", "c.chat"]);
        ids_after(&["a.art", "b.beat", "c.chat"]);
        save(&["a.art", "c.chat"]);
        let mut seen = ids_after(&["a.art", "c.chat"]);
        // The removal reaches the feed on its own path; the list can land first (flaky on a
        // loaded gate, 11/11). Wait, bounded, for the removal too.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !seen.contains(&Inbound::ModuleRemoved {
            module: "b.beat".into(),
        }) && std::time::Instant::now() < until
        {
            let _ = wakes.recv_timeout(std::time::Duration::from_millis(200));
            seen.extend(feed.drain());
        }
        assert!(
            seen.contains(&Inbound::ModuleRemoved {
                module: "b.beat".into()
            }),
            "the shell wasn't told: {seen:?}"
        );
        assert!(!hub.read(|r| r.knows_module("b.beat")));
        assert!(hub.read(|r| r.knows_module("a.art")));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// #1534, window-free, the hub's own watch on a temp folder: an update that newly asks
    /// to write what the app declares takes that back in the running hub, with no restart.
    /// Start event: the second install; stop event: the feed's wake; 10 s is the fallback
    /// only.
    #[cfg(windows)]
    #[test]
    fn an_update_that_newly_asks_takes_the_declaration_back_in_a_running_hub() {
        use hideout_router::{ConnId, Origin, Out};
        use hideout_shell::hideout_panels::PanelFeed;
        use serde_json::{json, Value};
        use std::time::{Duration, Instant};
        const ID: &str = "example.side.weather";
        const KEY: &str = "weather.temp";
        let base =
            crate::scratch::temp_dir().join(format!("hideout-rs-asked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        let src = base.join("src");
        // Installed and never turned on, so nothing is started; its program does not exist.
        let install = |version: &str, permissions: &str| {
            std::fs::create_dir_all(&src).unwrap();
            std::fs::write(
                src.join("module.toml"),
                format!(
                    "id = \"{ID}\"\nname = \"Weather\"\nversion = \"{version}\"\n\
                     kind = \"service\"\nfamily = \"third-party\"\nhub = \"1.0\"\n\
                     visibility = \"private\"\nrun = [\"missing.exe\"]\n\
                     provides = [\"facts:weather.*\"]\n{permissions}"
                ),
            )
            .unwrap();
            hideout_registry::Registry::open(&home, true)
                .unwrap()
                .install(&src, "2026-11-28T00:00:00Z", &|_, _| Ok(()))
                .unwrap();
        };
        install("0.1.0", "");
        let mut router = Router::new(Settings::default(), approver(false));
        router.load_registry(&hideout_registry::Registry::open_from_env(&home).unwrap());
        let (events, _rx) = mpsc::channel();
        let hub = Hub::new(router, events);
        hub.set_folder_suffix(&hideout_router::server::folder_suffix(&home));
        let (side, mut feed) = panel_feed::feed(hub.clone());
        let (woke, wakes) = mpsc::channel::<()>();
        let woke = std::sync::Mutex::new(woke);
        feed.set_waker(Box::new(move || {
            let _ = woke.lock().unwrap().send(());
        }));
        let sup = Supervisor::start(&home, hub.clone());
        let fresh = crate::modules_page::Fresh::default();
        watch_inventory(
            &home,
            side,
            hub.clone(),
            sup,
            fresh,
            no_apps(&home),
            Vec::new(),
        );

        // The app, connected in this process: it writes what it declares.
        let mut conn = None;
        // The supervisor's launch check is for a program it started; this one it did not.
        hub.act(|r| {
            r.set_launch_check(Box::new(|_, _| Ok(())));
            r.set_token(ID, "token");
            conn = Some(r.connect(Origin::Pipe));
            Vec::new()
        });
        let conn: ConnId = conn.unwrap();
        let say = |message: Value| -> Vec<Value> {
            let mut got = Vec::new();
            hub.act(|r| {
                let out = r.receive(conn, &message.to_string(), Instant::now());
                got = out
                    .iter()
                    .filter_map(|o| match o {
                        Out::Send(c, v) if *c == conn => Some(v.clone()),
                        _ => None,
                    })
                    .collect();
                out
            });
            got
        };
        let hello = say(
            json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
            "id":ID,"version":"0.1.0","instance":"i","token":"token","hub":"1.3",
            "api":{"foxglove":"1.13"}}}),
        );
        assert!(hello[0].get("result").is_some(), "{hello:?}");
        let registered = say(json!({"jsonrpc":"2.0","id":1,"method":"module.register",
            "params":{"methods":[],"facts":["weather.*"],"channels":[],"apis":{}}}));
        assert_eq!(registered[0]["result"]["rejected"], json!([]));
        say(json!({"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}));
        let set = || {
            say(json!({"jsonrpc":"2.0","id":9,"method":"facts.set",
                "params":{"key":KEY,"value":true}}))
            .remove(0)
        };
        assert!(set()["result"].is_object());
        let written = || hub.read(|r| r.fact(KEY).is_some());
        assert!(written());

        // The update asks to write it, and nobody allowed that.
        install("0.2.0", "permissions = [\"facts.write:weather.*\"]\n");
        let until = Instant::now() + Duration::from_secs(10);
        while written() && Instant::now() < until {
            let _ = wakes.recv_timeout(Duration::from_secs(1));
            let _ = feed.drain();
        }
        assert!(!written(), "what it wrote is still read");
        assert_eq!(set()["error"]["code"], 5);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #1076, window-free, on a normal hub's real files (`inventory.json`, `hideout.toml`,
    /// `modules\<id>\<version>\module.toml`, installed by the registry): the Modules page lists
    /// what is installed; a module installed after the start is learnt by the router and the
    /// supervisor, which tries to start it (its exe is missing, so no process starts: its
    /// state fact comes); an unreadable `hideout.toml` keeps the page's list instead of
    /// emptying it. Start event: each write; stop event: the feed's wake or the state fact;
    /// 10 s is the fallback only.
    #[cfg(windows)]
    #[test]
    fn a_normal_hub_lists_and_starts_a_module_installed_after_the_start() {
        use hideout_shell::hideout_panels::PanelFeed;
        let base =
            crate::scratch::temp_dir().join(format!("hideout-rs-late-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        let install = |id: &str, name: &str, on: bool| {
            let src = base.join("src").join(id);
            std::fs::create_dir_all(&src).unwrap();
            std::fs::write(
                src.join("module.toml"),
                format!(
                    "id = \"{id}\"\nname = \"{name}\"\nversion = \"0.1.0\"\nkind = \"service\"\n\
                     family = \"third-party\"\nhub = \"1.0\"\nvisibility = \"private\"\n\
                     run = [\"missing.exe\"]\n"
                ),
            )
            .unwrap();
            let mut reg = hideout_registry::Registry::open(&home, true).unwrap();
            reg.install(&src, "2026-11-10T00:00:00Z", &|_, _| Ok(()))
                .unwrap();
            if on {
                reg.set_enabled(id, true).unwrap();
            }
        };
        install("example.side.art", "Art", true);
        assert!(home
            .join("modules")
            .join("example.side.art")
            .join("0.1.0")
            .join("module.toml")
            .is_file());
        let names = |l: &[hideout_shell::modules_list::Installed]| -> Vec<String> {
            l.iter().map(|m| m.name.clone()).collect()
        };
        assert_eq!(names(&crate::modules_page::installed(&home)), ["Art"]);

        let mut router = Router::new(Settings::default(), approver(false));
        router.load_registry(&hideout_registry::Registry::open_from_env(&home).unwrap());
        let _ = router.watch_facts(vec![String::new()]);
        let (events, _rx) = mpsc::channel();
        let hub = Hub::new(router, events);
        hub.set_folder_suffix(&hideout_router::server::folder_suffix(&home));
        let (side, mut feed) = panel_feed::feed(hub.clone());
        let (woke, wakes) = mpsc::channel::<()>();
        let woke = std::sync::Mutex::new(woke);
        feed.set_waker(Box::new(move || {
            let _ = woke.lock().unwrap().send(());
        }));
        let sup = Supervisor::start(&home, hub.clone());
        let fresh = crate::modules_page::Fresh::default();
        watch_inventory(
            &home,
            side,
            hub.clone(),
            sup.clone(),
            fresh.clone(),
            no_apps(&home),
            Vec::new(),
        );
        let late = "example.side.beat";
        assert!(!sup.knows(late) && !hub.read(|r| r.knows_module(late)));

        // The page's next list that `want` accepts (each list comes with a wake).
        let mut list_where = |want: &dyn Fn(&[hideout_shell::modules_list::Installed]) -> bool| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while std::time::Instant::now() < until {
                let _ = wakes.recv_timeout(std::time::Duration::from_secs(1));
                let _ = feed.drain();
                if fresh.take().is_some_and(|l| want(&l)) {
                    return true;
                }
            }
            false
        };
        let state = |hub: &Hub| hub.read(|r| r.fact(&format!("module.{late}.state")).cloned());
        // Installed while the hub runs, as an installer does it: `inventory.json` first (the
        // watch reads it as off), then turned on in a second write to `hideout.toml`.
        install(late, "Beat", false);
        assert!(
            list_where(&|l| names(l) == ["Art", "Beat"]),
            "the page never got Beat"
        );
        assert!(
            sup.knows(late),
            "the supervisor didn't learn the late module"
        );
        assert!(
            hub.read(|r| r.knows_module(late)),
            "the router didn't learn it"
        );
        assert_eq!(state(&hub).as_ref().and_then(|v| v.as_str()), Some("off"));
        let mut reg = hideout_registry::Registry::open(&home, true).unwrap();
        reg.set_enabled(late, true).unwrap();
        assert!(
            list_where(&|l| l.iter().any(|m| m.id == late && m.enabled)),
            "the page never read Beat as on"
        );
        let s = state(&hub);
        assert!(
            s.as_ref().is_some_and(|s| s != "off"),
            "no start was tried after it was turned on: state {s:?}"
        );

        // An unreadable hideout.toml mid-run: the watch wakes (a new file), the page keeps Art
        // and Beat. Before #1076 it got an empty list.
        std::fs::write(home.join("hideout.toml.tmp"), "[modules\nbroken").unwrap();
        std::fs::rename(home.join("hideout.toml.tmp"), home.join("hideout.toml")).unwrap();
        std::fs::write(home.join("nudge.txt"), "x").unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_millis(1500);
        while std::time::Instant::now() < until {
            let _ = wakes.recv_timeout(std::time::Duration::from_millis(200));
            if let Some(l) = fresh.take() {
                panic!(
                    "the page got {:?} from an unreadable hideout.toml",
                    names(&l)
                );
            }
        }
        drop(sup);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The child half of the test below: waits until it is ended (at most 60 s).
    #[test]
    #[ignore = "run by a_module_installed_after_the_start_gets_its_app_followed"]
    fn late_probe_child_waits() {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }

    /// #1111, window-free: a stand-in exe (a copy of this test binary under a unique name, no
    /// window) runs; a module naming it by `apps.watch` is installed while the hub runs, and
    /// the watch reports it running. A second module names it too: removing the first keeps
    /// it followed, removing the second retracts the fact. Start event: each registry write;
    /// stop event: the watch's fact message; 10 s is the fallback only.
    #[cfg(windows)]
    #[test]
    fn a_module_installed_after_the_start_gets_its_app_followed() {
        use std::os::windows::process::CommandExt;
        use std::time::Duration;
        let base =
            crate::scratch::temp_dir().join(format!("hideout-rs-apps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        let label = format!("hideout-late-probe-{}", std::process::id());
        let install = |id: &str| {
            let src = base.join("src").join(id);
            std::fs::create_dir_all(&src).unwrap();
            std::fs::write(
                src.join("module.toml"),
                format!(
                    "id = \"{id}\"
name = \"{id}\"
version = \"0.1.0\"
kind = \"service\"
                     family = \"third-party\"
hub = \"1.0\"
visibility = \"private\"
                     run = [\"missing.exe\"]
permissions = [\"apps.watch:{label}.exe\"]
"
                ),
            )
            .unwrap();
            let mut reg = hideout_registry::Registry::open(&home, true).unwrap();
            reg.install(&src, "2026-11-10T00:00:00Z", &|_, _| Ok(()))
                .unwrap();
        };
        let remove = |id: &str| {
            let mut reg = hideout_registry::Registry::open(&home, true).unwrap();
            reg.remove(id).unwrap();
        };
        install("example.side.one");
        std::fs::create_dir_all(&base).unwrap();
        let exe = base.join(format!("{label}.exe"));
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let mut child = std::process::Command::new(&exe)
            .args([
                "--ignored",
                "--exact",
                "router_start::tests::late_probe_child_waits",
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(0x0800_0000)
            .spawn()
            .unwrap();

        let router = Router::new(Settings::default(), approver(false));
        let (events, _rx) = mpsc::channel();
        let hub = Hub::new(router, events);
        hub.set_folder_suffix(&hideout_router::server::folder_suffix(&home));
        let (side, mut feed) = panel_feed::feed(hub.clone());
        let (tx, facts) = mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let h = hub.clone();
        let apps = hideout_appwatch::Control::new(
            &home,
            Box::new(move |changes| {
                // The hub first, then the test's channel: what the test hears of, the hub
                // already holds.
                let told = changes.clone();
                h.act(|r| {
                    changes
                        .into_iter()
                        .flat_map(|(k, v)| r.publish(&k, v))
                        .collect()
                });
                let _ = tx.lock().unwrap().send(told);
            }),
        );
        // No module names an app at the start: nothing is watched.
        apps.set_modules(std::iter::empty());
        let (woke, _wakes) = mpsc::channel::<()>();
        let woke = std::sync::Mutex::new(woke);
        feed.set_waker(Box::new(move || {
            let _ = woke.lock().unwrap().send(());
        }));
        let sup = Supervisor::start(&home, hub.clone());
        watch_inventory(
            &home,
            side,
            hub.clone(),
            sup.clone(),
            crate::modules_page::Fresh::default(),
            apps,
            Vec::new(),
        );
        let key = format!("apps.running.{label}");
        let next = |what: &str| -> Vec<(String, serde_json::Value)> {
            facts
                .recv_timeout(Duration::from_secs(10))
                .unwrap_or_else(|_| panic!("no app fact: {what}"))
        };
        // The first module is already installed but the watch only hears of it with a change:
        // a second install is the change; both name the app.
        install("example.side.two");
        let first = next("install");
        assert!(
            first.contains(&(key.clone(), serde_json::json!(true))),
            "{first:?}"
        );
        assert_eq!(
            hub.read(|r| r.fact(&key).cloned()),
            Some(serde_json::json!(true))
        );
        // One of the two leaves: the other still needs the name, so it stays followed.
        remove("example.side.one");
        assert!(
            facts.recv_timeout(Duration::from_millis(1500)).is_err(),
            "the app was dropped while a module still names it"
        );
        // The last one leaves: the name is no longer followed, and the fact reads false.
        remove("example.side.two");
        let gone = next("removal");
        assert!(
            gone.contains(&(key.clone(), serde_json::json!(false))),
            "{gone:?}"
        );
        child.kill().unwrap();
        child.wait().unwrap();
        drop(sup);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn every_toast_button_does_what_it_says() {
        let (_, _, stopped) = words::stopped_notification("Art");
        assert_eq!(
            toast_buttons("m.art", &stopped),
            vec![
                ("Start again".to_string(), "start-again:m.art".to_string()),
                ("Open Art".into(), "open:m.art".into()),
            ]
        );
        let (_, _, withdrawn) = words::withdrawn_notification("Art", "0.5.0");
        assert_eq!(
            toast_buttons("m.art", &withdrawn),
            vec![
                (
                    "Check for updates".to_string(),
                    "check-updates:m.art".to_string()
                ),
                ("Open Art".into(), "open:m.art".into()),
            ]
        );
        let rollback = vec![words::OK.to_string(), words::OPEN_LOG.to_string()];
        assert_eq!(
            toast_buttons("m.art", &rollback),
            vec![
                ("OK".to_string(), "dismiss".to_string()),
                ("Open log".into(), "open-log:m.art".into()),
            ]
        );
    }

    /// #1553: a tab card's Start again for an app that needs the user's OK asks for its Allow
    /// dialog and shows no line; any other refusal is the card's line and asks for nothing.
    #[cfg(windows)]
    #[test]
    fn a_cards_start_again_that_needs_the_ok_asks_for_the_allow_dialog() {
        const ID: &str = "example.side.asks";
        let base =
            crate::scratch::temp_dir().join(format!("hideout-rs-card-ok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        let src = base.join("src");
        std::fs::create_dir_all(&src).unwrap();
        // Installed and never allowed, so nothing is started; its program does not exist.
        std::fs::write(
            src.join("module.toml"),
            format!(
                "id = \"{ID}\"\nname = \"Asks\"\nversion = \"1.0.0\"\n\
                 kind = \"service\"\nfamily = \"third-party\"\nhub = \"1.0\"\n\
                 visibility = \"private\"\nrun = [\"missing.exe\"]\n\
                 permissions = [\"devices.read\"]\n"
            ),
        )
        .unwrap();
        hideout_registry::Registry::open(&home, true)
            .unwrap()
            .install(&src, "2026-11-28T00:00:00Z", &|_, _| Ok(()))
            .unwrap();
        let router = Router::new(Settings::default(), approver(false));
        let (events, _rx) = mpsc::channel();
        let hub = Hub::new(router, events);
        hub.set_folder_suffix(&hideout_router::server::folder_suffix(&home));
        let sup = Supervisor::start(&home, hub);

        let mut asked = Vec::new();
        let got = turn_on_from_card(&sup, ID, |id| asked.push(id.to_string()));
        assert_eq!(got, Ok(()), "the card names a button it does not have");
        assert_eq!(asked, [ID]);
        assert_eq!(sup.pid(ID), None, "started without the user's OK");

        asked.clear();
        let got = turn_on_from_card(&sup, "example.side.absent", |id| asked.push(id.to_string()));
        assert!(got.is_err(), "{got:?}");
        assert!(asked.is_empty(), "{asked:?}");

        let _ = std::fs::remove_dir_all(&base);
    }

    /// #1517: while safe mode holds the module, a toast's Start again opens its page and starts
    /// nothing. Unheld, and every other button, as before.
    #[test]
    fn a_held_modules_start_again_toast_opens_its_page() {
        let held = |id: &str| id == "m.art";
        for (arg, does) in [
            ("start-again:m.art", ToastDoes::Open("m.art")),
            ("start-again:m.other", ToastDoes::StartAgain("m.other")),
            ("open:m.art", ToastDoes::Open("m.art")),
            ("check-updates:m.art", ToastDoes::CheckUpdates("m.art")),
            ("open-log:m.art", ToastDoes::OpenLog("m.art")),
            ("dismiss", ToastDoes::Nothing),
        ] {
            assert_eq!(toast_does(arg, held), does, "{arg}");
        }
    }

    fn caps(list: &[&str]) -> Vec<Capability> {
        list.iter().map(|s| Capability::parse(s).unwrap()).collect()
    }

    /// S1: a tool is granted the free set and nothing else.
    #[test]
    fn approver_grants_only_free() {
        let asked = caps(&[
            "devices.read",
            "facts.read:keyboard.connected",
            "facts.read:module.foxglove.state",
            "audio.inputs.read",
            "gpu.status",
            "facts.read:*",
            "facts.read:keyboard.layer",
            "lighting.write",
            "art.write",
            "profiles.write",
            "app.windows",
            "hub.notify",
        ]);
        let granted = approve("some-tool", &asked, false);
        assert_eq!(
            granted,
            caps(&[
                "devices.read",
                "facts.read:keyboard.connected",
                "facts.read:module.foxglove.state",
                "gpu.status",
            ])
        );
        let mut boxed = approver(false);
        assert_eq!(
            boxed("t", &caps(&["devices.read", "lighting.write"])),
            caps(&["devices.read"])
        );
    }

    #[test]
    fn approver_refuses_keys_channel_secrets_behaviors_mute_wallpaper() {
        for s in [
            "key.events",
            "hid.raw",
            "channel.open:keyboard.keys/events",
            "secrets",
            "secrets.ref:vault",
            "behaviors.invoke",
            "audio.inputs.mute",
            "wallpaper.control",
            "net",
            "net.connect:127.0.0.1:80",
            "files",
            "ai.ask:*",
            "facts.write:media.now",
        ] {
            assert!(
                approve("some-tool", &caps(&[s]), false).is_empty(),
                "{s} was granted"
            );
        }
    }

    /// Decision 1: a lab hub keeps the frictionless approver; sensitive items stay out.
    #[test]
    fn lab_hub_keeps_old_approver() {
        let asked = caps(&[
            "devices.read",
            "lighting.write",
            "art.write",
            "app.windows",
            "secrets",
            "behaviors.invoke",
            "key.events",
            "net",
        ]);
        let granted = approve("lab-script", &asked, true);
        assert_eq!(
            granted,
            caps(&[
                "devices.read",
                "lighting.write",
                "art.write",
                "app.windows",
                "secrets",
                "behaviors.invoke",
            ])
        );
        // The same list on a normal hub gets only the free item.
        assert_eq!(
            approve("lab-script", &asked, false),
            caps(&["devices.read"])
        );
    }
}

#[cfg(test)]
mod log_line_tests {
    use super::*;

    /// What must hold (#1492 d): what an outside tool asked for reaches the log cleaned, on
    /// one line and with a fixed longest length, however much it asked for.
    #[test]
    fn what_a_tool_asked_for_is_logged_short_and_on_one_line() {
        let odd = format!("notes.a\nb\u{7}\u{202e}\u{201d}{}", "k".repeat(500));
        let mut asked = vec![Capability::Provide(odd)];
        asked.extend((0..40).map(|i| Capability::Provide(format!("p{i}.*"))));
        let line = asked_for_log(&asked);
        assert!(!line.chars().any(char::is_control), "{line:?}");
        assert!(!line.contains('\u{202e}'), "{line:?}");
        assert!(line.starts_with("\u{201c}provide:notes.a b"), "{line}");
        assert!(line.ends_with(" and 33 more"), "{line}");
        let longest = ASKED_LOG_MAX * (Router::LOG_TEXT_MAX + 4) + " and 99999 more".len();
        assert!(line.chars().count() <= longest, "{line}");
        assert_eq!(
            asked_for_log(&asked[1..3]),
            "\u{201c}provide:p0.*\u{201d}, \u{201c}provide:p1.*\u{201d}"
        );
    }

    /// What must hold (#1492 f): the debug dump of a router event is one cleaned, cut line,
    /// whatever a tool put in its name or its message.
    #[test]
    fn a_router_event_is_logged_as_one_short_clean_line() {
        #[derive(Debug)]
        #[allow(dead_code)]
        struct Event {
            name: String,
            note: &'static str,
        }
        let event = Event {
            name: format!("ab\ncd\u{202e}\u{200b}{}", "x".repeat(2000)),
            note: "end",
        };
        let line = event_for_log(&event);
        assert!(line.chars().count() <= EVENT_LOG_MAX, "{}", line.len());
        assert!(line.ends_with('\u{2026}'), "{line}");
        assert!(!line.chars().any(char::is_control), "{line:?}");
        assert!(
            !line.chars().any(hideout_contract::module::hidden_in_name),
            "{line:?}"
        );
        assert!(line.starts_with("Event { name: "), "{line}");
        let source = include_str!("router_start.rs");
        let dump = ["log::debug!(\"router: ", "{event:?}\")"].concat();
        assert!(!source.contains(&dump));
    }
}

#[cfg(test)]
#[path = "router_start_quit_tests.rs"]
mod quit_tests;

/// Until the first scan the hub says "checking", not "no game". Must run before the first
/// snapshot of facts (`watch_facts`), or the tray is told "ok" first and shows "off" for a moment.
/// Windows only: elsewhere the watch never starts, so nothing would end the check.
fn expect_game_watch(router: &mut Router, watching: bool) {
    #[cfg(windows)]
    if watching {
        let _ = router.set_gaming_watch_expected();
    }
    #[cfg(not(windows))]
    let _ = (router, watching);
}

#[cfg(all(test, windows))]
mod gaming_order_tests {
    use super::*;

    fn games_check(out: &[hideout_router::Out]) -> Vec<String> {
        out.iter()
            .filter_map(|o| match o {
                hideout_router::Out::Fact { key, value } if key == "hub.gaming.games" => {
                    value["check"].as_str().map(str::to_string)
                }
                _ => None,
            })
            .collect()
    }

    /// The first snapshot a reader gets already says "checking" when the hub will watch games, so
    /// the tray never shows "off" at start; a hub that watches none says "ok".
    #[test]
    fn the_first_facts_say_checking_before_any_scan() {
        let mut r = Router::new(Settings::default(), approver(false));
        expect_game_watch(&mut r, true);
        assert_eq!(
            games_check(&r.watch_facts(vec![String::new()])),
            ["checking"]
        );
        let mut r = Router::new(Settings::default(), approver(false));
        expect_game_watch(&mut r, false);
        assert_eq!(games_check(&r.watch_facts(vec![String::new()])), ["ok"]);
    }

    /// What the tray shows from that first snapshot: never the plain "Gaming mode" (which reads as
    /// off), whatever order the facts come in.
    #[test]
    fn the_tray_never_reads_off_from_the_first_snapshot() {
        let mut r = Router::new(Settings::default(), approver(false));
        expect_game_watch(&mut r, true);
        let mut facts: Vec<_> = r
            .watch_facts(vec![String::new()])
            .into_iter()
            .filter_map(|o| match o {
                hideout_router::Out::Fact { key, value } => Some((key, value)),
                _ => None,
            })
            .collect();
        for _ in 0..2 {
            let mut m = hideout_shell::marks::Marks::default();
            for (k, v) in &facts {
                m.fact(k, v);
                assert_ne!(m.gaming_item().text, "Gaming mode", "after {k}");
            }
            assert_eq!(
                m.gaming_item().text,
                "Gaming mode: checking for games\u{2026}"
            );
            facts.reverse();
        }
    }
}

/// What the app watch tells the router about games (contract v1.42, v1.50): the processes that
/// run, or that the watch ended.
fn gaming_report(
    r: &mut hideout_router::Router,
    report: hideout_appwatch::GameReport,
) -> Vec<hideout_router::Out> {
    match report {
        hideout_appwatch::GameReport::Scanned(procs) => r.set_gaming_games(
            procs
                .into_iter()
                .map(|p| hideout_router::gaming::Proc {
                    pid: p.pid,
                    created: p.created,
                    exe: p.exe,
                    name: p.name,
                })
                .collect(),
        ),
        hideout_appwatch::GameReport::Ended => r.set_gaming_watch_ended(),
    }
}
