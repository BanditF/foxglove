// SPDX-License-Identifier: MIT
//! The hub's control pipe and `hideout.exe --modules <step> <id> ...` (#1178,
//! docs/hideout-permission-dialog-ux.md section 7). `permissions` is read-only and works
//! without a hub; `grant`, `deny` and `revoke` are requests over `\\.\pipe\hideout-control-<user>`
//! so the router widens from the user's act and narrows first.
//!
//! `grant` never widens by itself (#1183): a request with the current list code is queued
//! (`grant_queue`) and the user confirms it in the Modules page's permission dialog; exit 3.
//! `deny` and `revoke` only narrow and apply at once. A lab hub (`lab_control::enabled`, a folder
//! of its own) may apply a grant directly so lab runs stay headless: the `auto_confirm` seam.
//!
//! Who may ask: the hub checks the client process is **not** inside any module's Job Object
//! (a module and its children can never grant, `permission.caller`) and that its image is the
//! hub's own `hideout.exe`. Exit codes: 0 done, 1 refused (error id printed), 2 usage, 3 needs
//! approval or the list code is missing or stale, 4 busy, 5 the hub isn't running.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use hideout_contract::capability::{has_switch, SecretsAccess};
use hideout_registry::permission::{secret_ref, ItemState, Listing};
use hideout_registry::{Failure, Registry};
use hideout_supervisor::contain::{Held, Open};
use hideout_supervisor::instances::running_as;
use hideout_supervisor::policy::Staged;
use hideout_supervisor::words;

pub const DONE: i32 = 0;
pub const REFUSED: i32 = 1;
pub const USAGE: i32 = 2;
pub const NEEDS_OK: i32 = 3;
pub const BUSY: i32 = 4;
pub const NO_HUB: i32 = 5;
/// `hideout.exe --gaming`: gaming is on (the hub answers 0 when it is off), like `NEEDS_OK` in
/// the table above and like `scripts/ops/game-check.ps1`.
pub const GAMING_ON: i32 = 3;
/// `hideout.exe --gaming` (contract v1.50): Hideout can't say whether a game runs, because it is
/// still checking or can't check. Not `BUSY` (4), which is the pipe, and never read as off.
pub const GAMING_UNKNOWN: i32 = 6;

/// The request line of `hideout.exe --gaming` (contract v1.41, section 7.4): a read of the fact
/// `hub.gaming`, answered for any process of the user that reaches the pipe: a caller that may
/// not grant (an app's own process) gets a bare `on` or `off`, `hideout.exe` callers also get the
/// reason. No other verb is answered to a caller that may not grant.
pub const GAMING_VERB: &str = "gaming";

/// What the hub tells a program that asks `gaming`: `off` and 0, `on (<why>)` and 3, or
/// `unknown (<what to do>)` and 6. A caller that may not grant gets the bare word.
pub fn gaming_reply(hub: &hideout_router::server::Hub, with_reason: bool) -> (i32, String) {
    let v = hub.read(|r| r.gaming_reading());
    let line = if with_reason {
        v.line()
    } else {
        v.bare_line().to_string()
    };
    let code = if v.on {
        GAMING_ON
    } else if v.unknown() {
        GAMING_UNKNOWN
    } else {
        DONE
    };
    (
        code,
        format!(
            "{line}
"
        ),
    )
}

/// Said when no hub answers `--gaming`.
const GAMING_NO_HUB: &str = "hideout: Hideout isn't running, so there is no Gaming mode to read. Start Hideout, then run this again.
";
/// Said when `--gaming` can't be answered (a foreign pipe, an older hub that refuses the caller,
/// or a reply that couldn't be read): nothing is known about Gaming mode.
const GAMING_REFUSED: &str = "hideout: couldn't read Gaming mode from Hideout, so it isn't known. Update Hideout, then run this again.
";
/// Said when the hub doesn't know `--gaming` (it answers a usage error).
const GAMING_OLD_HUB: &str =
    "hideout: this Hideout is too old to know --gaming. Update Hideout, then run this again.
";

/// Printed, with exit 2, for any argument after `--gaming` (`--help` included): exit 0 would read
/// as "off" to every script.
const GAMING_USAGE: &str = "usage: hideout --gaming
Says whether Hideout is pausing heavy work, like loading a local AI model, because you're gaming.
  on, exit 3: paused (with the reason, when Hideout gives it). You turned Gaming mode on in the tray menu, or a game is running.
  off, exit 0: not paused. The keyboard's game layer alone never pauses anything, and neither does a game you set aside with \"I'm not gaming\".
  unknown, exit 6: Hideout is still checking for games, or can't check right now. Don't read it as off.
  Any other exit code: Hideout can't tell. Don't read it as off.
";

/// `\\.\pipe\hideout-control-<user><suffix>`.
pub fn pipe_name(paths: &hideout_shell::paths::HubPaths) -> String {
    format!(
        r"\\.\pipe\hideout-control-{}{}",
        hideout_router::server::user(),
        paths.instance_suffix()
    )
}

/// What `permissions` prints: every item with its group, raw string, state and plain line, the
/// program, and the list code. `held`: how far the app's switches reach ([`held`]), which
/// decides the lines that name the items they don't limit (#1529). Items with no switch say so
/// instead of allowed or off, and a line names them (#1534).
pub fn render(l: &Listing, granted: &[String], declined: &[String], held: Held) -> String {
    let mut s = format!(
        "{} {} asks for {}.\nProgram: {}  sha256 {}\n",
        l.name,
        l.version,
        l.items.len(),
        if l.exe_path.is_empty() {
            "(installed by Hideout)"
        } else {
            &l.exe_path
        },
        l.exe_sha256
    );
    // The whole command (#1452): every argument, cleaned as the window shows it.
    if let Some(heading) = hideout_shell::permission_dialog::args_heading(l.run_args.len()) {
        s.push_str(&format!("{heading}\n"));
        for a in &l.run_args {
            s.push_str(&format!(
                "  {}\n",
                hideout_shell::permission_dialog::arg_line(a)
            ));
        }
        if l.run_args
            .iter()
            .any(|a| hideout_shell::permission_dialog::shown_arg(a).1)
        {
            s.push_str(&format!(
                "  {}\n",
                hideout_shell::permission_dialog::ARGS_NOTE
            ));
        }
    }
    for i in &l.items {
        let saved_here = granted.contains(&i.raw) || declined.contains(&i.raw);
        let state = if saved_here
            && !has_switch(&i.raw)
            && (granted.contains(&i.raw) || i.state == ItemState::Asked)
        {
            words::PIPE_NO_SWITCH
        } else if granted.contains(&i.raw) {
            "allowed"
        } else if i.state != ItemState::Asked {
            "can't be allowed"
        } else if declined.contains(&i.raw) {
            "off"
        } else {
            "waiting"
        };
        s.push_str(&format!(
            "  {:<28} {:<36} {:<16} {}\n",
            i.group.heading(),
            i.raw,
            state,
            i.line
        ));
        // What a live stream carries, under the line column (contract §6.2).
        if let Some(carries) = &i.carries {
            s.push_str(&format!("  {:<28} {:<36} {:<16} {carries}\n", "", "", ""));
        }
    }
    let switched: Vec<&str> = l
        .items
        .iter()
        .filter(|i| i.state == ItemState::Asked || granted.contains(&i.raw))
        .map(|i| i.raw.as_str())
        .collect();
    let held = held.asking(switched.iter().copied());
    s.push_str(&open_lines(
        open_of(held, switched.iter().copied()),
        words::pipe_not_limited_listed,
    ));
    // Allowed items aren't listed: those with no switch are named all the same (#1586).
    let named: BTreeSet<&str> = switched
        .iter()
        .copied()
        .chain(granted.iter().map(String::as_str))
        .collect();
    s.push_str(&no_switch_line(named.into_iter()));
    s.push_str(&format!(
        "List code {}. To allow: hideout modules grant {} --all-listed --listed {}\n",
        l.code(),
        l.id,
        l.code()
    ));
    s
}

/// How far the switches of app `id`, allowed `granted`, reach: from the containment setting
/// and how the app runs now. Reads only.
fn held(reg: &Registry, home: &Path, id: &str, granted: &[String]) -> Held {
    Held::of(reg.hub.appcontainer(), granted).as_run(running_as(home, id))
}

/// Those of `items` whose switch isn't said to limit an app held as `held` (#1529, #1534),
/// each with why.
fn open_of<'a>(
    held: Held,
    items: impl Iterator<Item = &'a str>,
) -> impl Iterator<Item = (Open, &'a str)> {
    items.filter_map(move |raw| held.open(raw).map(|why| (why, raw)))
}

/// One line per reason for such `items`, in the pipe's words `say`; empty when there are none.
fn open_lines<'a>(
    items: impl Iterator<Item = (Open, &'a str)>,
    say: fn(Open, &str) -> String,
) -> String {
    let mut by: BTreeMap<Open, Vec<&str>> = BTreeMap::new();
    for (why, raw) in items {
        by.entry(why).or_default().push(raw);
    }
    by.into_iter()
        .map(|(why, items)| format!("{}\n", say(why, &items.join(", "))))
        .collect()
}

/// The line that names those of `items` with no switch (#1534); empty when there are none.
fn no_switch_line<'a>(items: impl Iterator<Item = &'a str>) -> String {
    let none: Vec<&str> = items.filter(|raw| !has_switch(raw)).collect();
    if none.is_empty() {
        String::new()
    } else {
        format!("{}\n", words::pipe_no_switch_listed(&none.join(", ")))
    }
}

/// What a turn-off has to know of an app's record (#1534, #1586).
struct Saved {
    granted: Vec<String>,
    /// The items with no switch that have an answer, allowed or off.
    no_switch: Vec<String>,
    /// The listed items that can't be allowed.
    cant: Vec<String>,
}

/// [`Saved`] of app `id`; `None` when its record can't be read or has no such app (the turn-off
/// then says why).
fn saved(home: &Path, id: &str) -> Option<Saved> {
    let reg = Registry::open_from_env(home).ok()?;
    let m = reg.inventory.modules.get(id)?;
    let cant: Vec<String> = reg.permission_list(id).map_or_else(
        |_| Vec::new(),
        |l| {
            let cant = l.items.into_iter().filter(|i| i.state != ItemState::Asked);
            cant.map(|i| i.raw).collect()
        },
    );
    let mut no_switch: Vec<String> = m
        .granted
        .iter()
        .chain(&m.declined_permissions)
        .filter(|g| !has_switch(g) && !cant.contains(g))
        .cloned()
        .collect();
    no_switch.sort();
    no_switch.dedup();
    Some(Saved {
        granted: m.granted.clone(),
        no_switch,
        cant,
    })
}

/// Whether the app list can be read and has no app `id`, and the running hub holds no
/// permission under that name, learnt or kept, and no keyboard permission (#1570). Asked before
/// a turn-off, which drops what is held. A list that can't be read has not said so.
fn no_app(home: &Path, hub: &hideout_router::server::Hub, id: &str) -> bool {
    Registry::open_from_env(home).is_ok_and(|r| !r.inventory.modules.contains_key(id))
        && hub.read(|r| {
            r.module_grants(id).is_empty() && !r.keeps_grants(id) && !r.holds_keyboard(id)
        })
}

/// The refusal of a revoke whose named `items` can't all be turned off (#1586): a line for each
/// kind of them, or `None` when each is allowed and has a switch. `held`: what the running app
/// holds; `keyboard_on`: the request also turns off the keyboard permission.
fn refused_revoke(
    saved: &Saved,
    held: &[String],
    items: &[String],
    keyboard_on: bool,
) -> Option<String> {
    let (mut cant, mut stuck, mut off) = (Vec::new(), Vec::new(), Vec::new());
    // Whether the request also names something that can be turned off.
    let mut more = keyboard_on;
    for i in items.iter().collect::<BTreeSet<_>>() {
        let held = held.contains(i);
        let allowed = held || saved.granted.contains(i);
        if saved.cant.contains(i) && !(allowed && has_switch(i)) {
            cant.push(i.as_str());
        } else if saved.no_switch.contains(i) || (held && !has_switch(i)) {
            stuck.push(i.as_str());
        } else if !allowed {
            off.push(i.as_str());
        } else {
            more = true;
        }
    }
    type Say = fn(&[&str], bool) -> String;
    let kinds: [(Vec<&str>, Say); 3] = [
        (cant, words::pipe_cant_be_allowed_revoke),
        (stuck, words::pipe_no_switch_revoke),
        (off, words::pipe_not_allowed_revoke),
    ];
    let said: String = kinds
        .iter()
        .filter(|(named, _)| !named.is_empty())
        .map(|(named, say)| format!("{}\n", say(named, more)))
        .collect();
    (!said.is_empty()).then_some(said)
}

fn usage(why: &str) -> (i32, String) {
    (USAGE, format!("hideout: {why}\n"))
}

/// `permissions <id>`: read-only, no hub needed.
pub fn permissions(home: &Path, id: &str) -> (i32, String) {
    let reg = match Registry::open_from_env(home) {
        Ok(r) => r,
        Err(e) => return (REFUSED, format!("hideout: registry not read ({e:?})\n")),
    };
    match reg.permission_list(id) {
        Ok(l) => {
            let m = &reg.inventory.modules[id];
            let held = held(&reg, home, id, &m.granted);
            (DONE, render(&l, &m.granted, &m.declined_permissions, held))
        }
        Err(e) => (REFUSED, format!("hideout: {id}: {e:?}\n")),
    }
}

/// What the command line says when its request never reached Hideout, so nothing changed.
const BUSY_LINE: &str = "hideout: Hideout is busy; nothing changed. Try again in a moment.\n";

/// A grant or deny refused because a list was held (#1553). An earlier step of it may have
/// saved something else, such as a changed build, so this speaks for the answer only.
const UNSAVED_BUSY_LINE: &str =
    "hideout: Hideout is busy; your answer wasn't saved. Try again in a moment.\n";

/// The exit code and the text for a grant or deny that failed with `e`.
fn failed_reply(e: &str) -> (i32, String) {
    // Both lists' writers name their lock this way when it is held.
    if e.contains(".lock is held") {
        (BUSY, UNSAVED_BUSY_LINE.into())
    } else {
        (exit_for(e), format!("hideout: {e}\n"))
    }
}

fn exit_for(e: &str) -> i32 {
    if e == "permission.list_changed" {
        NEEDS_OK
    } else if e.contains("lock") {
        BUSY
    } else {
        REFUSED
    }
}

/// What a revoke prints: what is still allowed; a line for each reason some of what was turned
/// off is not limited by that, if any (#1529); a line when the running app keeps what it read of
/// its saved secrets (#1534); and, when the turn-off changes how the app is
/// contained (#1451), one more line saying how that reached the app that runs. It waits for a
/// restart's outcome for at most `wait` (the pipe serves one request at a time: no request may
/// hold it), so the line is what is known; the exit code is the same either way. Where how the
/// app runs couldn't be checked, a restart is not said to have applied it (#1534).
fn turned_off_text(off: hideout_supervisor::driver::TurnedOff, wait: Duration) -> String {
    turned_off_after(
        format!("turned off; still allowed: {}", off.left.len()),
        off,
        wait,
    )
}

/// [`turned_off_text`] under the first line `first`.
fn turned_off_after(
    first: String,
    off: hideout_supervisor::driver::TurnedOff,
    wait: Duration,
) -> String {
    let mut out = format!("{first}\n");
    let unchecked = off
        .not_limited
        .iter()
        .any(|(_, why)| *why == Open::Unchecked);
    out.push_str(&open_lines(
        off.not_limited
            .iter()
            .map(|(raw, why)| (*why, raw.as_str())),
        words::pipe_not_limited_turned_off,
    ));
    if off.keeps_read {
        out.push_str(words::PIPE_KEEPS_READ);
        out.push('\n');
    }
    let line = off.applies.pipe_line_within(wait);
    if let Some(line) = line.filter(|l| !(unchecked && *l == words::PIPE_RESTARTED)) {
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// What a revoke that could not be recorded prints: that it holds for now only and what to do
/// next (with the stop, when the running app was stopped for it), what the running app keeps,
/// then the error.
fn not_turned_off_text(e: &hideout_supervisor::driver::NotTurnedOff) -> String {
    let mut out = if e.stopped {
        words::PIPE_STOPPED_UNSAVED
    } else {
        words::PIPE_NOT_SAVED
    }
    .to_string();
    if e.keeps_read {
        out.push('\n');
        out.push_str(words::PIPE_KEEPS_READ);
    }
    format!("{out}\nhideout: {e}\n")
}

/// Whether `id` runs inside Windows' limits and was just allowed what only a start outside
/// them gives.
fn waits_for_restart(home: &Path, id: &str, granted: &[String]) -> bool {
    crate::permission_actions::waits_for_restart(running_as(home, id), granted)
}

/// What a grant says of saved secrets a running copy doesn't get yet (#1561). A grant here
/// is no **Review**, so only an update that swaps by itself restarts the app for it.
fn secrets_reply(staged: Option<Staged>) -> &'static str {
    match staged {
        Some(Staged::OnItsOwn) => words::PIPE_SECRETS_WITH_UPDATE,
        Some(Staged::OnReview) | None => words::PIPE_SECRETS_LATER,
    }
}

/// Runs one request line (`grant|deny|revoke <id> ...`) in the hub. `caller_ok` is the result
/// of the caller check; a caller that may not grant is refused with `permission.caller` and
/// nothing is read or written.
pub fn handle(
    home: &Path,
    hub: &hideout_router::server::Hub,
    sup: Option<&hideout_supervisor::driver::Supervisor>,
    caller_ok: bool,
    line: &str,
    queue: &crate::grant_queue::GrantQueue,
    auto_confirm: bool,
) -> (i32, String) {
    if line.trim() == GAMING_VERB {
        return gaming_reply(hub, caller_ok);
    }
    if !caller_ok {
        log::warn!(
            "permissions: control pipe: refused a client inside a module job or not hideout"
        );
        return (
            REFUSED,
            "permission.caller: this caller may not change permissions\n".into(),
        );
    }
    let words: Vec<&str> = line.split_whitespace().collect();
    let [step, id, rest @ ..] = words.as_slice() else {
        return usage("expected `<grant|deny|revoke> <id> ...`");
    };
    let (mut code, mut all, mut keyboard, mut all_items) = (None, false, false, false);
    let mut items: Vec<String> = Vec::new();
    let mut it = rest.iter();
    while let Some(w) = it.next() {
        match *w {
            "--listed" => code = it.next().map(|c| c.to_string()),
            "--all-listed" => all = true,
            "--all" => all_items = true,
            "--keyboard" => keyboard = true,
            o if o.starts_with("--") => return usage(&format!("unknown option {o}")),
            p => items.push(p.to_string()),
        }
    }
    match *step {
        "revoke" => {
            if !all_items && items.is_empty() && !keyboard {
                return usage("revoke needs items, --all or --keyboard");
            }
            // The turn-off of an unknown app still runs, as a copy of it may: "no such app"
            // is the reply only when nothing was held and nothing was stopped (#1570).
            let unknown = no_app(home, hub, id)
                .then(|| (REFUSED, format!("{}\n", words::pipe_no_app(id, true))));
            // What can't be turned off is refused before anything changes (#1534, #1586), and
            // --all leaves items with no switch as saved.
            let saved = saved(home, id);
            let held = hub.read(|r| r.module_grants(id));
            // `--keyboard` turns something off only where that permission is on.
            let keyboard_on = keyboard && crate::keyboard_actions::is_on(home, hub, id);
            if !all_items {
                if items.is_empty() && !keyboard_on {
                    if let Some(reply) = unknown {
                        return reply;
                    }
                    let named = ["the keyboard permission"];
                    let said = words::pipe_not_allowed_revoke(&named, false);
                    return (REFUSED, format!("{said}\n"));
                }
                let refused = saved
                    .as_ref()
                    .and_then(|s| refused_revoke(s, &held, &items, keyboard_on));
                if let Some(said) = refused {
                    return (REFUSED, said);
                }
            }
            // No item with a switch is on: there is nothing of that kind to turn off.
            let nothing_on = saved
                .as_ref()
                .is_some_and(|s| !s.granted.iter().chain(&held).any(|g| has_switch(g)));
            // Every turn-off of the request is applied before anything waits for a restart.
            let mut off = None;
            let mut live = false;
            if all_items || !items.is_empty() {
                let which = if all_items {
                    None
                } else {
                    Some(items.as_slice())
                };
                // Asked while it is still held (#1534).
                live = held.iter().any(|g| {
                    (g.starts_with("channel.open:") || g.starts_with("channel.offer:"))
                        && which.is_none_or(|off| off.contains(g))
                });
                let r = match sup {
                    Some(sup) => sup.revoke_items(id, which),
                    None => hideout_supervisor::driver::revoke_items_in(home, hub, id, which),
                };
                match r {
                    Ok(o) => off = Some(o),
                    // The record changed since it was read above: nothing was applied.
                    Err(e) if !e.not_allowed.is_empty() => {
                        let named: BTreeSet<&str> =
                            e.not_allowed.iter().map(String::as_str).collect();
                        let named: Vec<&str> = named.into_iter().collect();
                        let rest = items.iter().any(|i| !e.not_allowed.contains(i));
                        let more = keyboard_on || rest;
                        let said = words::pipe_not_allowed_revoke(&named, more);
                        return (REFUSED, format!("{said}\n"));
                    }
                    Err(e) => {
                        // The keyboard permission is turned off all the same: the router
                        // drops it before anything is written (#1570).
                        if keyboard_on {
                            if let Err(why) = crate::keyboard_actions::turn_off(home, hub, id) {
                                log::warn!("keyboard grant: turn off not saved ({why})");
                            }
                        }
                        if let Some(reply) = unknown.filter(|_| !e.stopped) {
                            return reply;
                        }
                        let mut said = not_turned_off_text(&e);
                        if live && !e.stopped {
                            said.push_str(words::PIPE_LIVE_STREAM);
                            said.push('\n');
                        }
                        return (exit_for(&e.why), said);
                    }
                }
            }
            if keyboard_on {
                if let Err(e) = crate::keyboard_actions::turn_off(home, hub, id) {
                    return (REFUSED, format!("hideout: {e}\n"));
                }
            }
            let mut out = String::new();
            if let Some(off) = off {
                let wait = hideout_supervisor::driver::APPLY_WAIT;
                out.push_str(&if all_items && !keyboard_on && nothing_on {
                    let first = words::pipe_nothing_turned_off(off.left.len());
                    turned_off_after(first, off, wait)
                } else {
                    turned_off_text(off, wait)
                });
                if live {
                    out.push_str(words::PIPE_LIVE_STREAM);
                    out.push('\n');
                }
                let left = saved.as_ref().filter(|s| !s.no_switch.is_empty());
                if let Some(s) = left.filter(|_| all_items) {
                    out.push_str(&words::pipe_no_switch_left(&s.no_switch.join(", ")));
                    out.push('\n');
                }
            }
            if keyboard_on {
                out.push_str("keyboard permission turned off\n");
            }
            (DONE, out)
        }
        "grant" | "deny" => {
            let reg = match Registry::open_from_env(home) {
                Ok(r) => r,
                Err(e) => return (REFUSED, format!("hideout: registry not read ({e:?})\n")),
            };
            let list = match reg.permission_list(id) {
                Ok(l) => l,
                Err(Failure::NotInstalled(_)) => {
                    return (REFUSED, format!("{}\n", words::pipe_no_app(id, false)));
                }
                Err(e) => return (REFUSED, format!("hideout: {id}: {e:?}\n")),
            };
            let Some(code) = code else {
                let m = &reg.inventory.modules[*id];
                let held = held(&reg, home, id, &m.granted);
                let mut text = render(&list, &m.granted, &m.declined_permissions, held);
                text.push_str("Not allowed: --listed <code> is needed.\n");
                return (NEEDS_OK, text);
            };
            if keyboard && *step == "deny" {
                return usage("--keyboard is for grant");
            }
            let named: Vec<String> = if all {
                list.grantable().map(|i| i.raw.clone()).collect()
            } else if items.is_empty() {
                return usage("name the items or use --all-listed");
            } else {
                items
            };
            if *step == "grant" && !auto_confirm {
                return queue_grant(home, queue, &list, &code, named, all, keyboard);
            }
            // A lab hub applies the answer itself: secret references named on their own leave
            // nothing to allow (#1586). Another code or item is refused further down.
            if *step == "grant" && !all && !keyboard && list.matches(&code) {
                let only: BTreeSet<&str> = named.iter().map(String::as_str).collect();
                if only
                    .iter()
                    .all(|n| secret_ref(n) && list.grantable().any(|i| i.raw == *n))
                {
                    let only: Vec<&str> = only.into_iter().collect();
                    return (REFUSED, format!("{}\n", words::pipe_no_switch_allow(&only)));
                }
            }
            let (chosen, declined) = if *step == "grant" {
                (named, Vec::new())
            } else {
                (Vec::new(), named)
            };
            let r = if *step == "deny" {
                hideout_supervisor::driver::deny_listed_in(home, hub, id, &code, &declined, "cli")
            } else {
                hideout_supervisor::driver::grant_listed_in(
                    home, hub, id, &code, &chosen, &declined, "cli",
                )
            };
            match r {
                Ok(o) => {
                    let mut s = String::new();
                    for g in &o.granted {
                        s.push_str(&format!("allowed   {g}\n"));
                    }
                    // Of what was allowed, what its switch doesn't limit (#1529).
                    let mut now = reg.inventory.modules[*id].granted.clone();
                    now.extend(o.granted.iter().cloned());
                    let held = held(&reg, home, id, &now);
                    s.push_str(&open_lines(
                        open_of(held, o.granted.iter().map(String::as_str)),
                        words::pipe_not_limited_allowed,
                    ));
                    for d in &o.declined {
                        s.push_str(&format!("declined  {d}\n"));
                    }
                    // A grant declines only what it can't record allowed (#1586).
                    s.push_str(&no_switch_line(o.declined.iter().map(String::as_str)));
                    for (r, e) in &o.refused {
                        s.push_str(&format!("refused   {r} ({})\n", e.id()));
                    }
                    if o.one_run.is_some() && *step == "deny" {
                        // A Deny allows no run and binds nothing: there is nothing to add.
                    } else if o.one_run.is_some() {
                        // Nothing was bound (#1452): say so, in the dialog's words.
                        s.push_str(&format!(
                            "{}\n",
                            hideout_shell::permission_dialog::one_run_reply(&o.bound_path)
                        ));
                    } else {
                        s.push_str(&format!("bound to {}\n", o.bound_path));
                    }
                    if keyboard {
                        match crate::keyboard_actions::dialog_path(home, id)
                            .and_then(|p| crate::keyboard_actions::allow(home, hub, id, &p))
                        {
                            Ok(()) => s.push_str("allowed   keyboard permission\n"),
                            Err(e) => {
                                s.push_str(&format!("refused   keyboard permission ({e})\n"))
                            }
                        }
                    }
                    // A contained copy gets any network or your files at its next start, which
                    // brings saved secrets too (#1570).
                    let restart = *step == "grant" && waits_for_restart(home, id, &o.granted);
                    if restart {
                        s.push_str(&format!("{}\n", words::PIPE_ACCESS_LATER));
                    }
                    // A copy that connected before this grant is still refused them (#1561).
                    if *step == "grant"
                        && !restart
                        && hub.read(|r| r.secrets_access(id)) == Some(SecretsAccess::NotYet)
                    {
                        let staged = sup.and_then(|s| s.staged_update(id));
                        s.push_str(&format!("{}\n", secrets_reply(staged)));
                    }
                    // A declined secret reference is no failure of the request (#1586).
                    let nothing =
                        o.granted.is_empty() && chosen.iter().any(|c| !o.declined.contains(c));
                    (if nothing { REFUSED } else { DONE }, s)
                }
                Err(e) if e == "permission.list_changed" => (
                    NEEDS_OK,
                    "Not allowed: the list changed since you read it (permission.list_changed). Read it again.\n"
                        .into(),
                ),
                Err(e) => failed_reply(&e),
            }
        }
        other => usage(&format!("unknown step {other}")),
    }
}

/// A grant from the command line: checked against the list as it is now, then queued for the
/// user's confirmation. Nothing is written and the router is not touched. `all`: the request
/// is for the whole list (`--all-listed`). An item with no switch is never queued by name
/// (#1534).
fn queue_grant(
    home: &Path,
    queue: &crate::grant_queue::GrantQueue,
    list: &Listing,
    code: &str,
    named: Vec<String>,
    all: bool,
    keyboard: bool,
) -> (i32, String) {
    if keyboard {
        return (
            REFUSED,
            "hideout: --keyboard can only be allowed in the Hideout window
"
            .into(),
        );
    }
    if code != list.code() {
        return (
            NEEDS_OK,
            "Not allowed: the list changed since you read it (permission.list_changed). Read it again.
"
                .into(),
        );
    }
    let grantable: Vec<&str> = list.grantable().map(|i| i.raw.as_str()).collect();
    if let Some(bad) = named.iter().find(|n| !grantable.contains(&n.as_str())) {
        return (
            REFUSED,
            format!("{}\n", words::pipe_cant_be_allowed_grant(bad)),
        );
    }
    let mut named = named;
    named.sort();
    named.dedup();
    let (named, none): (Vec<String>, Vec<String>) = named.into_iter().partition(|n| has_switch(n));
    if named.is_empty() && !none.is_empty() && !all {
        let none: Vec<&str> = none.iter().map(String::as_str).collect();
        return (REFUSED, format!("{}\n", words::pipe_no_switch_grant(&none)));
    }
    let n = named.len();
    queue.submit(crate::grant_queue::Queued {
        home: home.to_path_buf(),
        id: list.id.clone(),
        code: code.to_string(),
        items: named,
    });
    if n == 0 && !none.is_empty() {
        return (NEEDS_OK, words::pipe_queued_list(&list.name));
    }
    let mut said = format!(
        "Queued: {n} item(s) for {}. Nothing is allowed yet. In Hideout, open the Apps page and press Review. You choose there what to allow.",
        list.name
    );
    if !all && !none.is_empty() {
        said.push('\n');
        said.push_str(&words::pipe_no_switch_not_queued(&none.join(", ")));
    }
    (NEEDS_OK, said)
}

/// Whether a connecting process may grant: not inside any module's job (live, or retired with
/// processes still in it), and the hub's own image. The process is opened once; the same handle
/// serves both checks.
pub fn caller_ok(sup: &hideout_supervisor::driver::Supervisor, pid: u32) -> bool {
    let Ok(p) = hideout_supervisor::win::Process::open(pid) else {
        return false;
    };
    if sup.process_in_module_job(&p) {
        return false;
    }
    let me = std::env::current_exe().ok();
    match (me, p.image().ok()) {
        (Some(a), Some(b)) => {
            hideout_registry::keyboard::same_path(&a.to_string_lossy(), &b.to_string_lossy())
        }
        _ => false,
    }
}

/// How long a permitted client has to send its request line.
const READ_DEADLINE: std::time::Duration = std::time::Duration::from_secs(2);
/// A caller that may not grant can only ask `gaming`: a few bytes and a short wait, so it can
/// never hold the one-at-a-time pipe from a grant for long.
const PLAIN_READ_DEADLINE: std::time::Duration = std::time::Duration::from_millis(200);
const PLAIN_READ_MAX: usize = 16;

/// Reads one request line (at most `max` bytes) before `wait` is over; `None` when the client
/// said nothing in time or closed without a line. With no `wait` there is no clock (tests only).
fn read_line_before(
    conn: &foxglove_plugin::channel::PipeConn,
    max: usize,
    wait: Option<std::time::Duration>,
) -> Option<String> {
    let end = wait.map(|w| std::time::Instant::now() + w);
    let mut line = Vec::new();
    let mut buf = [0u8; 256];
    while line.len() < max && !line.contains(&b'\n') {
        let read = match end {
            Some(end) => conn.read_before(&mut buf, end),
            None => std::io::Read::read(&mut conn.clone(), &mut buf),
        };
        match read {
            Ok(0) | Err(_) => break,
            Ok(n) => line.extend_from_slice(&buf[..n]),
        }
    }
    if !line.contains(&b'\n') && line.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&line).into_owned())
}

/// Serves the control pipe from a thread of its own, one request per connection.
pub fn serve(
    name: &str,
    home: std::path::PathBuf,
    hub: hideout_router::server::Hub,
    sup: hideout_supervisor::driver::Supervisor,
    queue: crate::grant_queue::GrantQueue,
    auto_confirm: bool,
) -> std::io::Result<()> {
    let wait = Some(READ_DEADLINE);
    serve_reading(name, home, hub, sup, queue, auto_confirm, wait)
}

/// [`serve`] with the time a permitted client has to send its line. The clock starts when the
/// server takes the connection, so it also covers the client's check of who serves the pipe: a
/// test that isn't about the deadline gives none, so a busy machine can't decide it (#1916).
fn serve_reading(
    name: &str,
    home: std::path::PathBuf,
    hub: hideout_router::server::Hub,
    sup: hideout_supervisor::driver::Supervisor,
    queue: crate::grant_queue::GrantQueue,
    auto_confirm: bool,
    wait: Option<std::time::Duration>,
) -> std::io::Result<()> {
    use foxglove_plugin::channel::ServerPipe;
    use std::io::Write;
    let first = ServerPipe::create(name, true)?;
    let name = name.to_string();
    std::thread::Builder::new()
        .name("hideout-control".into())
        .spawn(move || {
            // The next instance of the pipe exists before this one is even accepted, so a client
            // that connects while a request is handled finds the pipe, not "no hub". Made after
            // the accept it left a gap: a client that connected and hung up before the server
            // thread ran (the accept fails, closing that instance) found no instance at all.
            let mut pipe = first;
            loop {
                let next = ServerPipe::create(&name, false);
                let conn = pipe.accept();
                if let Ok(mut conn) = conn {
                    let ok = conn.client_pid().is_ok_and(|p| caller_ok(&sup, p));
                    // Every caller's line is read: `gaming` is answered to any of them. A caller
                    // that may not grant gets a few bytes and about 200 ms; `handle` refuses
                    // every other request of it without parsing it.
                    let line = if ok {
                        read_line_before(&conn, 4096, wait)
                    } else {
                        read_line_before(&conn, PLAIN_READ_MAX, Some(PLAIN_READ_DEADLINE))
                    }
                    .unwrap_or_default();
                    let (code, text) = if ok && line.is_empty() {
                        usage("no request line")
                    } else {
                        handle(&home, &hub, Some(&sup), ok, &line, &queue, auto_confirm)
                    };
                    let _ = conn.write_all(
                        format!(
                            "{code}
{text}"
                        )
                        .as_bytes(),
                    );
                }
                match next {
                    Ok(p) => pipe = p,
                    Err(e) => {
                        log::error!("control: {name}: {e}");
                        return;
                    }
                }
            }
        })?;
    Ok(())
}

/// The client: sends one request line, returns (exit code, text). No hub = exit 5. The server
/// must be this install's `hideout.exe`, same user (#1184): see [`request_to`].
#[cfg(test)]
pub fn request(pipe: &str, line: &str) -> (i32, String) {
    request_to(pipe, line, foxglove_plugin::owner::Expect::HIDEOUT)
}

/// How long a client waits for a busy pipe before giving up (the server takes one request at a
/// time and a grant touches the registry).
const WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// [`request`] against a server that must be `expect`. Before a byte is sent the kernel is
/// asked who serves the pipe (`GetNamedPipeServerProcessId`, on the connection the request then
/// uses) and the process must be that image, in this program's install folder, same user, Medium
/// integrity or above, no AppContainer (`foxglove_plugin::owner`). Anything else is a squatter:
/// nothing is sent and the exit code is 1 (`hideout.pipe.foreign`), so the grant request (the
/// module id and list code) never reaches it.
pub fn request_to(pipe: &str, line: &str, expect: foxglove_plugin::owner::Expect) -> (i32, String) {
    use foxglove_plugin::owner::{open_verified, Probe};
    use std::io::{Read, Write};
    let mut c = match open_verified(pipe, expect, WAIT) {
        Ok(c) => c,
        Err(Probe::Foreign { why, .. }) if why.starts_with("every instance busy") => {
            return (BUSY, BUSY_LINE.into());
        }
        Err(Probe::Foreign { why, .. }) => {
            return (
                REFUSED,
                format!(
                    "hideout.pipe.foreign\nhideout: something other than this hub answers on \
                     the control pipe ({why}); nothing was sent\n"
                ),
            );
        }
        Err(_) => {
            return (
                NO_HUB,
                "hideout: the hub isn't running; nothing changed\n".into(),
            );
        }
    };
    let _ = c.write_all(format!("{line}\n").as_bytes());
    let mut reply = String::new();
    let _ = c.read_to_string(&mut reply);
    match reply.split_once('\n') {
        Some((code, text)) => (code.parse().unwrap_or(REFUSED), text.to_string()),
        None => (REFUSED, "hideout: no answer\n".into()),
    }
}

/// `hideout.exe --gaming`: prints `off` (exit 0), `on (<why>)` (exit 3) or `unknown (<what to do>)`
/// (exit 6), read from the running hub; exit 5 when none runs, 2 for a usage error or a running
/// hub too old to know it. Any code other than 0 and 3 means "can't tell". `None` for any other command line.
pub fn gaming_client(
    paths: &hideout_shell::paths::HubPaths,
    args: impl Iterator<Item = std::ffi::OsString>,
) -> Option<i32> {
    gaming_client_as(paths, args, foxglove_plugin::owner::Expect::HIDEOUT)
}

/// The words a hub's answer to `gaming` is printed with. No hub: say so and what to do. A usage
/// error is an older hub, which reads the word as a malformed request.
fn gaming_answer(answer: (i32, String)) -> (i32, String) {
    match answer {
        (NO_HUB, _) => (NO_HUB, GAMING_NO_HUB.into()),
        (USAGE, _) => (USAGE, GAMING_OLD_HUB.into()),
        (REFUSED, _) => (REFUSED, GAMING_REFUSED.into()),
        (BUSY, _) => (BUSY, BUSY_LINE.into()),
        other => other,
    }
}

fn gaming_client_as(
    paths: &hideout_shell::paths::HubPaths,
    mut args: impl Iterator<Item = std::ffi::OsString>,
    expect: foxglove_plugin::owner::Expect,
) -> Option<i32> {
    if args.next()? != "--gaming" {
        return None;
    }
    let (code, text) = if args.next().is_some() {
        (USAGE, GAMING_USAGE.to_string())
    } else {
        gaming_answer(request_to(&pipe_name(paths), GAMING_VERB, expect))
    };
    crate::say(&text);
    Some(code)
}

/// `hideout.exe --modules <step> <id> ...`: `None` for any other command line.
pub fn client(
    paths: &hideout_shell::paths::HubPaths,
    args: impl Iterator<Item = std::ffi::OsString>,
) -> Option<i32> {
    client_as(paths, args, foxglove_plugin::owner::Expect::HIDEOUT)
}

/// [`client`] with the server identity to require (tests expect their own binary).
fn client_as(
    paths: &hideout_shell::paths::HubPaths,
    mut args: impl Iterator<Item = std::ffi::OsString>,
    expect: foxglove_plugin::owner::Expect,
) -> Option<i32> {
    if args.next()? != "--modules" {
        return None;
    }
    let rest: Vec<String> = args.map(|a| a.to_string_lossy().into_owned()).collect();
    let (code, text) = match rest.as_slice() {
        [s, id, flags @ ..] if s == "permissions" => {
            let (c, t) = permissions(&paths.root, id);
            if c == DONE && flags.iter().any(|f| f == "--json") {
                json(&paths.root, id)
            } else {
                (c, t)
            }
        }
        [s, _, ..] if matches!(s.as_str(), "grant" | "deny" | "revoke") => {
            request_to(&pipe_name(paths), &rest.join(" "), expect)
        }
        _ => usage("usage: --modules permissions|grant|deny|revoke <id> ..."),
    };
    crate::say(&text);
    Some(code)
}

fn json(home: &Path, id: &str) -> (i32, String) {
    let Ok(reg) = Registry::open_from_env(home) else {
        return (REFUSED, "hideout: registry not read\n".into());
    };
    let Ok(l) = reg.permission_list(id) else {
        return (REFUSED, "hideout: not installed\n".into());
    };
    let m = &reg.inventory.modules[id];
    let v = serde_json::json!({"ok": true, "list_hash": l.list_hash, "listing": l,
        "granted": m.granted, "declined": m.declined_permissions});
    (DONE, format!("{v}\n"))
}

#[cfg(test)]
mod tests {
    //! Live tests, window-free: a lab hub folder, the real control pipe served from a thread, the
    //! test process as the CLI (same image as the hub, outside every module job), and a real
    //! PowerShell as a client the pipe must refuse: once outside the hub, once as a module the
    //! supervisor runs inside its Job Object.
    use super::*;
    use hideout_router::{Router, Settings};
    use hideout_supervisor::driver::Supervisor;
    use std::path::PathBuf;
    use std::sync::mpsc;

    const NOW: &str = "2026-11-13T00:00:00Z";

    /// `permissions <id>` says what a live stream carries on its own line, under the line column
    /// (#1634). Only the text: no hub, no pipe.
    #[test]
    fn permissions_prints_what_a_stream_carries_under_its_line() {
        use hideout_registry::permission::{ChannelClass, Group, Item};
        let raw = "channel.open:lights/feed";
        let line = "Open the live stream";
        let carries = "Sensitive. It carries: Names";
        let list = Listing {
            id: "viewer".into(),
            name: "Example".into(),
            version: "1.0.0".into(),
            manifest_sha256: "0".repeat(64),
            exe_path: String::new(),
            exe_sha256: String::new(),
            run_args: Vec::new(),
            items: vec![Item {
                raw: raw.into(),
                state: ItemState::Asked,
                group: Group::Sensitive,
                line: line.into(),
                reason: None,
                sensitive: true,
                kept: false,
                channel: Some(ChannelClass::Sensitive),
                carries: Some(carries.into()),
                from: Some("Example Lights".into()),
            }],
            list_hash: "0".repeat(64),
        };
        let text = render(&list, &[], &[], Held::Unsaid);
        let want = format!(
            "  {:<28} {raw:<36} {:<16} {line}\n  {:<28} {:<36} {:<16} {carries}\n",
            "Sensitive", "waiting", "", "", ""
        );
        assert!(text.contains(&want), "{text}");
    }

    struct Fx {
        paths: hideout_shell::paths::HubPaths,
        hub: hideout_router::server::Hub,
        sup: Supervisor,
        id: String,
        pipe: String,
        base: PathBuf,
        queue: crate::grant_queue::GrantQueue,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    /// An adopted module `example.lab.ctl<name>` asking for `devices.read` and `hub.notify`, run by
    /// `run` (`{base}` is the fixture's folder); its hub folder served on a control pipe of its
    /// own.
    fn fx(name: &str, run: &[String]) -> Fx {
        fx_with(name, run, true)
    }

    /// [`fx`] with the `auto_confirm` seam off: a hub as the user runs it, where a CLI grant is
    /// queued.
    fn fx_user(name: &str, run: &[String]) -> Fx {
        fx_with(name, run, false)
    }

    fn fx_with(name: &str, run: &[String], auto_confirm: bool) -> Fx {
        fx_asking(name, run, auto_confirm, &["devices.read", "hub.notify"])
    }

    /// [`fx_with`] for an app that asks for `permissions`.
    fn fx_asking(name: &str, run: &[String], auto_confirm: bool, permissions: &[&str]) -> Fx {
        fx_reading(name, run, auto_confirm, permissions, None)
    }

    /// [`fx_asking`] with the server's wait for a permitted client's line (#1916: none, unless
    /// the test is about that wait).
    fn fx_reading(
        name: &str,
        run: &[String],
        auto_confirm: bool,
        permissions: &[&str],
        wait: Option<std::time::Duration>,
    ) -> Fx {
        std::env::set_var("HIDEOUT_DEV_UNSIGNED", "1");
        let base =
            crate::scratch::temp_dir().join(format!("hideout-ctl-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let folder = base.join("manifest");
        std::fs::create_dir_all(&folder).unwrap();
        // A program file of the app's own for [`own`]: plain text, never run.
        std::fs::write(base.join("app.exe"), "placeholder, not a program").unwrap();
        let id = format!("example.lab.ctl{name}");
        let b = base.display().to_string();
        let run: Vec<String> = run
            .iter()
            .map(|a| format!("\"{}\"", a.replace("{base}", &b).replace('\\', "/")))
            .collect();
        let permissions: Vec<String> = permissions.iter().map(|p| format!("\"{p}\"")).collect();
        std::fs::write(
            folder.join("module.toml"),
            format!(
                "id = \"{id}\"\nname = \"Ctl\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
                 family = \"arete\"\nhub = \"1.0\"\nrun = [{}]\napi = {{ arete = \"1.0\" }}\n\
                 permissions = [{}]\n",
                run.join(", "),
                permissions.join(", ")
            ),
        )
        .unwrap();
        let root = base.join("home");
        let mut reg = Registry::open(&root, true).unwrap();
        reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
        let paths = hideout_shell::paths::HubPaths {
            root: root.clone(),
            overridden: true,
        };
        let router = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
        let (events, _rx) = mpsc::channel();
        let hub = hideout_router::server::Hub::new(router, events);
        hub.set_folder_suffix(&hideout_router::server::folder_suffix(&root));
        let sup = Supervisor::start(&root, hub.clone());
        let pipe = pipe_name(&paths);
        let queue = crate::grant_queue::GrantQueue::default();
        serve_reading(
            &pipe,
            root,
            hub.clone(),
            sup.clone(),
            queue.clone(),
            auto_confirm,
            wait,
        )
        .expect("control pipe");
        Fx {
            queue,
            paths,
            hub,
            sup,
            id,
            pipe,
            base,
        }
    }

    /// This test binary's own file name: the identity of the real server in these tests (the
    /// server runs in this process, which is not `hideout.exe`).
    fn own_exe() -> foxglove_plugin::owner::Expect {
        let n = std::env::current_exe()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        foxglove_plugin::owner::Expect {
            exe: Box::leak(n.into_boxed_str()),
        }
    }

    /// The client as the product uses it, but expecting this test binary as the server.
    fn ask(pipe: &str, line: &str) -> (i32, String) {
        request_to(pipe, line, own_exe())
    }

    fn cli(
        paths: &hideout_shell::paths::HubPaths,
        args: impl Iterator<Item = std::ffi::OsString>,
    ) -> Option<i32> {
        client_as(paths, args, own_exe())
    }

    fn windir() -> String {
        std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())
    }

    fn ping() -> Vec<String> {
        vec![
            format!(r"{}\System32\PING.EXE", windir()),
            "-n".into(),
            "60".into(),
            "127.0.0.1".into(),
        ]
    }

    /// An app with a program file of its own (the fixture's stand-in; these tests never start
    /// it), so its OK is remembered. [`ping`] is a part of Windows: allowed for one run (#1452).
    fn own() -> Vec<String> {
        vec![r"{base}\app.exe".into(), "--quiet".into()]
    }

    fn state(f: &Fx) -> (Vec<String>, Vec<String>) {
        let r = Registry::open_from_env(&f.paths.root).unwrap();
        let m = &r.inventory.modules[&f.id];
        (m.granted.clone(), m.pending_permissions.clone())
    }

    fn code(f: &Fx) -> String {
        Registry::open_from_env(&f.paths.root)
            .unwrap()
            .permission_list(&f.id)
            .unwrap()
            .code()
            .to_string()
    }

    /// `hideout.exe --gaming` (v1.41): `off` and 0, `on (<why>)` and 3, read from the hub's own
    /// router; any caller is answered (the fact is free to read), while every other request of a
    /// caller that may not grant stays refused. Isolated hub folder, no window.
    #[test]
    fn gaming_is_read_over_the_pipe_with_exit_codes_0_and_3() {
        let f = fx("gaming", &own());
        assert_eq!(
            ask(&f.pipe, "gaming"),
            (
                DONE,
                "off
"
                .to_string()
            )
        );
        f.hub.act(|r| r.set_gaming_toggle(true));
        assert_eq!(
            ask(&f.pipe, "gaming"),
            (
                GAMING_ON,
                "on (you turned it on)
"
                .to_string()
            )
        );
        // The command line as the product runs it.
        let args = |a: &[&str]| a.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        assert_eq!(
            gaming_client_as(&f.paths, args(&["--gaming"]).into_iter(), own_exe()),
            Some(GAMING_ON)
        );
        f.hub.act(|r| r.set_gaming_toggle(false));
        assert_eq!(
            gaming_client_as(&f.paths, args(&["--gaming"]).into_iter(), own_exe()),
            Some(DONE)
        );
        // Another word is not this verb; an extra argument is a usage error.
        assert_eq!(
            gaming_client_as(&f.paths, args(&["--modules"]).into_iter(), own_exe()),
            None
        );
        for extra in ["x", "--help"] {
            assert_eq!(
                gaming_client_as(&f.paths, args(&["--gaming", extra]).into_iter(), own_exe()),
                Some(USAGE),
                "{extra}"
            );
        }
        // The pipe's read is read-only: the router holds what it held.
        assert!(!f.hub.read(|r| r.gaming().on));
    }

    /// The usage block says what 0, 3 and every other code mean, in the owner's words.
    #[test]
    fn the_gaming_usage_block_says_what_each_exit_code_means() {
        assert!(GAMING_USAGE.starts_with("usage: hideout --gaming"));
        assert!(GAMING_USAGE.contains("exit 3: paused"));
        assert!(GAMING_USAGE.contains("exit 0: not paused"));
        assert!(GAMING_USAGE.contains("can't tell. Don't read it as off."));
        assert!(GAMING_USAGE.ends_with(char::from(10)));
        for bad in [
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
            "lm studio",
            "vram",
        ] {
            assert!(!GAMING_USAGE.to_lowercase().contains(bad), "{bad}");
        }
    }

    /// Exit 6 is "unknown": still checking, or can't check. The hub's own words reach the screen
    /// (not the pipe-busy line of 4), a caller that may not grant gets a bare `unknown`, and the
    /// toggle still wins over an unknown check (row 10 of the plan's table).
    #[test]
    fn an_unknown_check_exits_6_with_the_hubs_words_and_never_reads_as_off() {
        assert_eq!(GAMING_UNKNOWN, 6);
        assert_ne!(GAMING_UNKNOWN, BUSY);
        let f = fx("gamingunknown", &own());
        let q = &f.queue;
        f.hub.act(|r| r.set_gaming_watch_expected());
        let checking = "unknown (Hideout is still checking for games. Run this again in a moment.)
";
        assert_eq!(
            ask(&f.pipe, "gaming"),
            (GAMING_UNKNOWN, checking.to_string())
        );
        // A caller that may not grant: no reason, still `unknown` and 6.
        let (c, t) = handle(&f.paths.root, &f.hub, None, false, "gaming", q, false);
        assert_eq!(
            (c, t.as_str()),
            (
                GAMING_UNKNOWN,
                "unknown
"
            )
        );
        // The command line keeps the hub's text; the busy line is only for exit 4.
        let (c, t) = gaming_answer((GAMING_UNKNOWN, checking.into()));
        assert_eq!((c, t.as_str()), (GAMING_UNKNOWN, checking));
        assert_ne!(t, BUSY_LINE);
        assert_eq!(gaming_answer((BUSY, "x".into())).1, BUSY_LINE);
        // The first scan ends it: off, 0.
        f.hub.act(|r| r.set_gaming_games(Vec::new()));
        assert_eq!(
            ask(&f.pipe, "gaming"),
            (
                DONE,
                "off
"
                .to_string()
            )
        );
        // The watch ended: unknown again, with what to do.
        f.hub.act(|r| r.set_gaming_watch_ended());
        let (c, t) = ask(&f.pipe, "gaming");
        assert_eq!(c, GAMING_UNKNOWN);
        assert!(
            t.contains("Turn on Gaming mode in the tray menu while you play."),
            "{t}"
        );
        // The toggle holds through an unknown check: on, 3.
        f.hub.act(|r| r.set_gaming_toggle(true));
        assert_eq!(
            ask(&f.pipe, "gaming"),
            (
                GAMING_ON,
                "on (you turned it on)
"
                .to_string()
            )
        );
    }

    /// A game that runs, the tray's "I'm not gaming", and the exit codes.
    #[test]
    fn a_game_is_named_and_set_aside_over_the_pipe() {
        let f = fx("gamingaside", &own());
        let game = |pid| hideout_router::gaming::Proc {
            pid,
            created: 7,
            exe: "EscapeFromTarkov.exe".into(),
            name: "Escape from Tarkov".into(),
        };
        f.hub.act(|r| r.set_gaming_games(vec![game(10)]));
        assert_eq!(
            ask(&f.pipe, "gaming"),
            (
                GAMING_ON,
                "on (Escape from Tarkov is running)
"
                .to_string()
            )
        );
        crate::gaming_toggle::not_gaming(&f.hub);
        assert_eq!(
            ask(&f.pipe, "gaming"),
            (
                DONE,
                "off (you said you're not gaming; Escape from Tarkov stays set aside until it closes)
"
                    .to_string()
            )
        );
        // The game ends, and starts again: it holds again.
        f.hub.act(|r| r.set_gaming_games(Vec::new()));
        assert_eq!(
            ask(&f.pipe, "gaming"),
            (
                DONE,
                "off
"
                .to_string()
            )
        );
        f.hub.act(|r| r.set_gaming_games(vec![game(11)]));
        assert_eq!(ask(&f.pipe, "gaming").0, GAMING_ON);
        // Nothing was saved: not_gaming leaves the toggle alone.
        assert!(!f.hub.read(|r| r.gaming_toggle()));
    }

    /// The usage block bytes, as the plan words them.
    #[test]
    fn the_gaming_usage_block_is_exactly_the_plans() {
        assert_eq!(
            GAMING_USAGE,
            "usage: hideout --gaming
Says whether Hideout is pausing heavy work, like loading a local AI model, because you're gaming.
  on, exit 3: paused (with the reason, when Hideout gives it). You turned Gaming mode on in the tray menu, or a game is running.
  off, exit 0: not paused. The keyboard's game layer alone never pauses anything, and neither does a game you set aside with \"I'm not gaming\".
  unknown, exit 6: Hideout is still checking for games, or can't check right now. Don't read it as off.
  Any other exit code: Hideout can't tell. Don't read it as off.
"
        );
    }

    /// A caller inside a module's job (a program an app runs) may read gaming but nothing else.
    #[test]
    fn a_caller_that_may_not_grant_still_reads_gaming_and_nothing_else() {
        let f = fx("gamingcaller", &own());
        let q = &f.queue;
        // On: a bare `on`, never the reason.
        f.hub.act(|r| r.set_gaming_toggle(true));
        let (c, t) = handle(&f.paths.root, &f.hub, None, false, "gaming", q, false);
        assert_eq!(
            (c, t.as_str()),
            (
                GAMING_ON, "on
"
            )
        );
        f.hub.act(|r| r.set_gaming_toggle(false));
        let (c, t) = handle(&f.paths.root, &f.hub, None, false, "gaming", q, false);
        assert_eq!(
            (c, t.as_str()),
            (
                DONE, "off
"
            )
        );
        let (c, t) = handle(
            &f.paths.root,
            &f.hub,
            None,
            false,
            " gaming 
",
            q,
            false,
        );
        assert_eq!(
            (c, t.as_str()),
            (
                DONE, "off
"
            )
        );
        for line in [
            format!("grant {} --all-listed", f.id),
            "gaming x".to_string(),
        ] {
            let (c, t) = handle(&f.paths.root, &f.hub, None, false, &line, q, false);
            assert_eq!(c, REFUSED, "{line}: {t}");
            assert!(t.contains("permission.caller"), "{t}");
        }
    }

    /// No hub on the folder: exit 5 with words that say what to do; an older hub's usage error
    /// (it doesn't know the word) is exit 2 with its own words.
    #[test]
    fn gaming_without_a_hub_exits_5_and_an_older_hub_exits_2_each_with_what_to_do() {
        let root = crate::scratch::temp_dir().join("hideout-gaming-nohub");
        std::fs::create_dir_all(&root).unwrap();
        let paths = hideout_shell::paths::HubPaths {
            root,
            overridden: true,
        };
        let args = ["--gaming"].map(std::ffi::OsString::from);
        assert_eq!(
            gaming_client_as(&paths, args.into_iter(), own_exe()),
            Some(NO_HUB)
        );
        let (c, t) = gaming_answer((
            NO_HUB,
            "hideout: the hub isn't running; nothing changed
"
            .into(),
        ));
        assert_eq!(c, NO_HUB);
        assert!(t.contains("Start Hideout"), "{t}");
        let (c, t) = gaming_answer((
            USAGE,
            "hideout: expected `<grant|deny|revoke> <id> ...`
"
            .into(),
        ));
        assert_eq!(c, USAGE);
        assert!(t.contains("Update Hideout"), "{t}");
        assert_eq!(
            gaming_answer((
                GAMING_ON,
                "on
"
                .into()
            ))
            .0,
            GAMING_ON
        );
    }

    #[test]
    fn permissions_reads_without_a_hub_and_names_the_list_code() {
        let f = fx("read", &ping());
        let (c, text) = permissions(&f.paths.root, &f.id);
        assert_eq!(c, DONE, "{text}");
        assert!(
            text.contains("hub.notify") && text.contains("devices.read"),
            "{text}"
        );
        assert!(text.contains(&format!("List code {}", code(&f))), "{text}");
        assert!(text.contains("waiting"), "{text}");
        assert_eq!(permissions(&f.paths.root, "no.such.module").0, REFUSED);
        let (c, j) = json(&f.paths.root, &f.id);
        assert_eq!(c, DONE);
        assert!(j.contains("\"list_hash\""), "{j}");
        assert!(state(&f).0.is_empty());
    }

    #[test]
    fn the_pipe_grants_only_the_listed_code_and_exit_codes_say_what_happened() {
        let f = fx("grant", &own());
        // No code: the list is printed, exit 3, nothing granted.
        let (c, t) = ask(&f.pipe, &format!("grant {} --all-listed", f.id));
        assert_eq!(c, NEEDS_OK, "{t}");
        assert!(t.contains("--listed <code> is needed"), "{t}");
        // A stale code: exit 3, nothing granted.
        let (c, t) = ask(
            &f.pipe,
            &format!("grant {} --all-listed --listed {}", f.id, "0".repeat(16)),
        );
        assert_eq!(c, NEEDS_OK, "{t}");
        assert!(t.contains("permission.list_changed"), "{t}");
        assert!(state(&f).0.is_empty());
        // Usage mistakes: exit 2, nothing granted.
        let good = code(&f);
        for bad in [
            format!("grant {} --listed {good}", f.id),
            format!("grant {} hub.notify --bogus --listed {good}", f.id),
            format!("deny {} hub.notify --keyboard --listed {good}", f.id),
            format!("frobnicate {}", f.id),
            "grant".to_string(),
            format!("revoke {}", f.id),
        ] {
            let (c, t) = ask(&f.pipe, &bad);
            assert_eq!(c, USAGE, "{bad}: {t}");
        }
        assert!(state(&f).0.is_empty());
        // An item that is not in the list: refused (1), nothing granted.
        let (c, t) = ask(&f.pipe, &format!("grant {} net --listed {good}", f.id));
        assert_eq!(c, REFUSED, "{t}");
        assert!(state(&f).0.is_empty());
        // The shown list, one item: it is granted and the other stays pending.
        let (c, t) = ask(
            &f.pipe,
            &format!("grant {} hub.notify --listed {good}", f.id),
        );
        assert_eq!(c, DONE, "{t}");
        assert!(
            t.contains("allowed   hub.notify") && t.contains("bound to"),
            "{t}"
        );
        let (granted, pending) = state(&f);
        assert_eq!(granted, ["hub.notify"]);
        assert_eq!(pending, ["devices.read"]);
        // The router follows the file at once.
        assert_eq!(f.hub.read(|r| r.module_grants(&f.id)), ["hub.notify"]);
        // Revoke narrows and needs no code.
        let (c, t) = ask(&f.pipe, &format!("revoke {} --all", f.id));
        assert_eq!(c, DONE, "{t}");
        assert!(state(&f).0.is_empty());
        assert!(f.hub.read(|r| r.module_grants(&f.id)).is_empty());
    }

    /// #1529: the listing, a grant and a turn-off each name the items the app can do on its
    /// own, in a line added to what they printed before; the exit codes are the same.
    #[test]
    fn the_pipe_names_what_the_app_can_do_on_its_own() {
        let asks = ["files", "hub.notify", "net"];
        let f = fx_asking("own", &own(), true, &asks);
        let (c, text) = permissions(&f.paths.root, &f.id);
        assert_eq!(c, DONE, "{text}");
        let lines: Vec<&str> = text.lines().collect();
        let at = lines
            .iter()
            .position(|l| l.starts_with("not limited by Hideout (the app can do these"))
            .unwrap_or_else(|| panic!("{text}"));
        assert!(lines[at + 1].starts_with("List code "), "{text}");
        let mut named: Vec<&str> = lines[at].rsplit(": ").next().unwrap().split(", ").collect();
        named.sort_unstable();
        assert_eq!(named, ["files", "net"]);
        // With the setting on, only an app that is let out of it is named.
        let l = Registry::open_from_env(&f.paths.root)
            .unwrap()
            .permission_list(&f.id)
            .unwrap();
        let kept = render(&l, &[], &[], Held::of(true, &[]));
        assert!(!kept.contains("not limited"), "{kept}");
        let files = ["files".to_string()];
        let out = render(&l, &files, &[], Held::of(true, &files));
        assert!(out.contains("not limited by Hideout ("), "{out}");

        let good = code(&f);
        // An item that goes through Hideout adds no line.
        let (c, t) = ask(
            &f.pipe,
            &format!("grant {} hub.notify --listed {good}", f.id),
        );
        assert_eq!(c, DONE, "{t}");
        assert!(!t.contains("not limited"), "{t}");
        // The grant changed the list, so its code is read again.
        let good = code(&f);
        let (c, t) = ask(&f.pipe, &format!("grant {} net --listed {good}", f.id));
        assert_eq!(c, DONE, "{t}");
        assert!(
            t.contains(
                "allowed   net\nnot limited by Hideout: net; the app can do these even if you \
                 don't allow them\n"
            ),
            "{t}"
        );
        let (c, t) = ask(&f.pipe, &format!("revoke {} hub.notify", f.id));
        assert_eq!((c, t.as_str()), (DONE, "turned off; still allowed: 1\n"));
        let (c, t) = ask(&f.pipe, &format!("revoke {} --all", f.id));
        assert_eq!(c, DONE, "{t}");
        assert_eq!(
            t,
            "turned off; still allowed: 0\nturned off in Hideout; not limited: net; the app can \
             still do these on its own\n"
        );
        assert!(state(&f).0.is_empty());
    }

    /// #1534: a turn-off of a permission to open or offer a live stream says one may stay
    /// open, whether or not it could be saved; any other turn-off doesn't.
    #[test]
    fn a_live_stream_turn_off_through_the_pipe_says_one_may_stay_open() {
        const OFFER: &str = "channel.offer:previews";
        let f = fx_asking("stream", &own(), true, &[OFFER, "hub.notify"]);
        let said = format!("{}\n", words::PIPE_LIVE_STREAM);

        grant_all(&f);
        let (c, t) = ask(&f.pipe, &format!("revoke {} hub.notify", f.id));
        assert_eq!((c, t.as_str()), (DONE, "turned off; still allowed: 1\n"));
        let (c, t) = ask(&f.pipe, &format!("revoke {} {OFFER}", f.id));
        assert_eq!(
            (c, t),
            (DONE, format!("turned off; still allowed: 0\n{said}"))
        );
        // Not held any more: no line, and nothing left to turn off.
        let (c, t) = ask(&f.pipe, &format!("revoke {} --all", f.id));
        assert_eq!(
            (c, t.as_str()),
            (DONE, "nothing turned off; still allowed: 0\n")
        );

        grant_all(&f);
        let (c, t) = ask(&f.pipe, &format!("revoke {} --all", f.id));
        assert_eq!(
            (c, t),
            (DONE, format!("turned off; still allowed: 0\n{said}"))
        );

        // Not saved: another writer holds the list.
        grant_all(&f);
        let lock = f.paths.root.join("inventory.lock");
        std::fs::write(&lock, "").unwrap();
        let (c, t) = ask(&f.pipe, &format!("revoke {} hub.notify", f.id));
        assert_ne!(c, DONE, "{t}");
        assert!(t.starts_with(words::PIPE_NOT_SAVED), "{t}");
        assert!(!t.contains(words::PIPE_LIVE_STREAM), "{t}");
        let (c, t) = ask(&f.pipe, &format!("revoke {} {OFFER}", f.id));
        assert_ne!(c, DONE, "{t}");
        assert!(t.starts_with(words::PIPE_NOT_SAVED), "{t}");
        assert!(t.ends_with(&said), "{t}");
        std::fs::remove_file(&lock).unwrap();
    }

    /// #1534: a listing or a turn-off through the pipe claims no limit, and not that the app
    /// isn't running, while apps left running couldn't be looked for or an earlier copy is on
    /// record. That record names this test process and has no start time, so nothing takes it
    /// for the app's own.
    #[test]
    fn the_pipe_claims_nothing_it_couldnt_check() {
        use hideout_supervisor::instances::{Instances, Left, Record};
        let mut earlier: Record = serde_json::from_value(serde_json::json!({
            "instance": 1, "pid": std::process::id(), "token": "t",
            "exe": "C:/m/a.exe", "sha256": "00",
        }))
        .unwrap();
        earlier.leave(Left::Unidentified, u64::MAX);
        let cases = [
            ("checked", None, false, None),
            ("unread", Some(Open::Unchecked), true, None::<Record>),
            ("earlier", Some(Open::Earlier), false, Some(earlier)),
        ];
        for (name, why, unread, record) in cases {
            let f = fx_asking(name, &own(), true, &["hub.notify", "net"]);
            let config = f.paths.root.join("hideout.toml");
            let mut text = std::fs::read_to_string(&config).unwrap_or_default();
            text.push_str("\n[supervisor]\nappcontainer = true\n");
            std::fs::write(&config, text).unwrap();
            let line = format!("grant {} --all-listed --listed {}", f.id, code(&f));
            let (c, t) = ask(&f.pipe, &line);
            assert_eq!(c, DONE, "{t}");
            let records = Instances {
                modules: record.map(|r| (f.id.clone(), r)).into_iter().collect(),
                unread: unread.then_some(u64::MAX),
                ..Instances::default()
            };
            records.save(&f.paths.root).unwrap();

            let (c, t) = ask(&f.pipe, &format!("revoke {} net", f.id));
            assert_eq!(c, DONE, "{t}");
            let (c, listed) = permissions(&f.paths.root, &f.id);
            assert_eq!(c, DONE, "{listed}");
            let Some(why) = why else {
                // Nothing on record and nothing unread: the usual lines.
                assert!(t.contains(words::PIPE_NOT_RUNNING), "{t}");
                assert!(!listed.contains("couldn't check"), "{listed}");
                continue;
            };
            let said = words::pipe_not_limited_turned_off(why, "net");
            assert!(t.lines().any(|l| l == said), "{name}: {t}");
            assert!(!t.contains(words::PIPE_NOT_RUNNING), "{name}: {t}");
            // The listing names it with the same reason.
            let (start, end) = words::pipe_not_limited_listed(why, "|")
                .split_once('|')
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .unwrap();
            assert!(
                listed
                    .lines()
                    .any(|l| l.starts_with(&start) && l.ends_with(&end) && l.contains("net")),
                "{name}: {listed}"
            );
        }
    }

    /// #1529: one line per reason, the app's own first, then devices. A contained app's saved
    /// secrets get none; an ordinary app's are listed with its own (#1534).
    #[test]
    fn the_pipe_says_each_reason_on_its_own_line() {
        let items = ["secrets", "device.hid:keyboard", "net", "ui.window"];
        let held = Held::of(true, &["device.hid:keyboard".to_string()]);
        let lines = open_lines(
            open_of(held, items.into_iter()),
            words::pipe_not_limited_listed,
        );
        assert_eq!(
            lines.lines().collect::<Vec<_>>(),
            [
                words::pipe_not_limited_listed(Open::Own, "ui.window"),
                words::pipe_not_limited_listed(Open::Devices, "device.hid:keyboard"),
            ]
        );
        assert!(open_lines(
            open_of(held, ["hub.notify"].into_iter()),
            words::pipe_not_limited_listed
        )
        .is_empty());
        let ordinary = open_lines(
            open_of(Held::Off, ["secrets"].into_iter()),
            words::pipe_not_limited_listed,
        );
        assert_eq!(
            ordinary.lines().collect::<Vec<_>>(),
            [words::pipe_not_limited_listed(Open::Own, "secrets")]
        );
    }

    /// #1451, checklist 5: every revoke that changes containment prints one of the three
    /// lines after the usual one; one that doesn't prints the usual line alone.
    #[test]
    fn a_revoke_that_changes_containment_says_how_it_reached_the_app() {
        use hideout_supervisor::driver::{Applies, TurnedOff};
        let brief = Duration::from_millis(20);
        let text = |applies| {
            turned_off_text(
                TurnedOff {
                    left: vec!["hub.notify".into()],
                    not_limited: Vec::new(),
                    applies,
                    keeps_read: false,
                },
                brief,
            )
        };
        let usual = "turned off; still allowed: 1\n";
        assert_eq!(text(Applies::Unchanged), usual);
        // #1534: saved secrets turned off under a running app say what it keeps.
        let keeps = TurnedOff {
            left: vec!["hub.notify".into()],
            not_limited: Vec::new(),
            applies: Applies::Unchanged,
            keeps_read: true,
        };
        assert_eq!(
            turned_off_text(keeps, brief),
            format!("{usual}the running app keeps what it already read until it stops\n")
        );
        assert_eq!(
            text(Applies::NotRunning),
            format!("{usual}not running; applies at the next start\n")
        );
        let restart = |answer: Option<bool>| {
            let (tx, rx) = mpsc::channel();
            if let Some(a) = answer {
                tx.send(a).unwrap();
            }
            drop(tx);
            text(Applies::Restarting(rx))
        };
        assert_eq!(restart(Some(true)), format!("{usual}restarted to apply\n"));
        let stopped = format!(
            "{usual}stopped: couldn't restart to apply; start it again from the Apps page\n"
        );
        assert_eq!(restart(Some(false)), stopped);
        // The app went away before it answered: it does not run, so it reads as stopped.
        assert_eq!(restart(None), stopped);
        // No answer within the wait: the pipe is not held, and the line claims no outcome.
        let (_held, rx) = mpsc::channel();
        let began = std::time::Instant::now();
        assert_eq!(
            text(Applies::Restarting(rx)),
            format!("{usual}still restarting to apply; check the Apps page\n")
        );
        assert!(began.elapsed() < Duration::from_secs(5));
        // #1534: how the app runs couldn't be checked: the restart isn't said to have applied
        // it, and one that failed is still said.
        let unchecked = |answer: bool| {
            let (tx, rx) = mpsc::channel();
            tx.send(answer).unwrap();
            turned_off_text(
                TurnedOff {
                    left: vec!["hub.notify".into()],
                    not_limited: vec![("net".into(), Open::Unchecked)],
                    applies: Applies::Restarting(rx),
                    keeps_read: false,
                },
                brief,
            )
        };
        let said = words::pipe_not_limited_turned_off(Open::Unchecked, "net");
        assert_eq!(unchecked(true), format!("{usual}{said}\n"));
        assert_eq!(
            unchecked(false),
            format!(
                "{usual}{said}\nstopped: couldn't restart to apply; start it again from the Apps \
                 page\n"
            )
        );
        // Nothing could tell whether it runs: never "not running".
        let unreached = text(Applies::Unreached);
        assert!(unreached.starts_with(usual) && unreached.contains("if it is, choose Turn off"));
        assert!(!unreached.contains("next start"), "{unreached}");
        // Not recorded: the error, and the stop when the running app was stopped.
        let e = |stopped| hideout_supervisor::driver::NotTurnedOff {
            why: "Io".into(),
            stopped,
            not_allowed: Vec::new(),
            keeps_read: false,
        };
        let kept = hideout_supervisor::driver::NotTurnedOff {
            keeps_read: true,
            ..e(false)
        };
        assert_eq!(
            not_turned_off_text(&kept),
            "not saved: turned off for now; it may be on again after a restart; turn it off again\nthe running app keeps what it already read until it stops\nhideout: Io\n"
        );
        assert_eq!(
            not_turned_off_text(&e(false)),
            "not saved: turned off for now; it may be on again after a restart; turn it off again\nhideout: Io\n"
        );
        assert_eq!(
            not_turned_off_text(&e(true)),
            "stopped: the change couldn't be saved; it may be on again after a restart; turn it off again\nhideout: Io\n"
        );
        for l in [
            words::PIPE_RESTARTED,
            words::PIPE_STOPPED,
            words::PIPE_NOT_RUNNING,
            words::PIPE_STILL_RESTARTING,
            words::PIPE_UNREACHED,
            words::PIPE_STOPPED_UNSAVED,
            words::PIPE_NOT_SAVED,
        ] {
            assert!(!l.is_empty() && !l.contains('\n'), "{l:?}");
        }
    }

    #[test]
    fn no_hub_is_exit_5_and_the_cli_words_are_parsed() {
        let f = fx("cli", &ping());
        let gone = r"\\.\pipe\hideout-control-nobody-here-1178";
        let (c, t) = ask(gone, "grant x --all-listed --listed 0");
        assert_eq!(c, NO_HUB, "{t}");
        assert!(t.contains("nothing changed"), "{t}");

        let os = |a: &[&str]| a.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        // Not a `--modules` command line: not ours.
        assert_eq!(cli(&f.paths, os(&["--adopt", "x"]).into_iter()), None);
        assert_eq!(cli(&f.paths, os(&[]).into_iter()), None);
        // Unknown step and a bare `--modules`: usage.
        assert_eq!(
            cli(&f.paths, os(&["--modules", "frobnicate", "x"]).into_iter()),
            Some(USAGE)
        );
        assert_eq!(cli(&f.paths, os(&["--modules"]).into_iter()), Some(USAGE));
        // permissions works through the CLI front end.
        assert_eq!(
            cli(
                &f.paths,
                os(&["--modules", "permissions", &f.id]).into_iter()
            ),
            Some(DONE)
        );
        assert_eq!(
            cli(
                &f.paths,
                os(&["--modules", "permissions", "nope"]).into_iter()
            ),
            Some(REFUSED)
        );
        // grant and revoke through the CLI go over the served pipe.
        let good = code(&f);
        assert_eq!(
            cli(
                &f.paths,
                os(&[
                    "--modules",
                    "grant",
                    &f.id,
                    "--all-listed",
                    "--listed",
                    &good
                ])
                .into_iter()
            ),
            Some(DONE)
        );
        assert_eq!(state(&f).0.len(), 2);
        assert_eq!(
            cli(
                &f.paths,
                os(&["--modules", "revoke", &f.id, "devices.read"]).into_iter()
            ),
            Some(DONE)
        );
        assert_eq!(state(&f).0, ["hub.notify"]);
    }

    #[test]
    fn a_caller_that_may_not_grant_is_refused_before_anything_is_read() {
        let f = fx("caller", &ping());
        let good = code(&f);
        let (c, t) = handle(
            &f.paths.root,
            &f.hub,
            None,
            false,
            &format!("grant {} --all-listed --listed {good}", f.id),
            &f.queue,
            true,
        );
        assert_eq!(c, REFUSED);
        assert!(t.starts_with("permission.caller"), "{t}");
        assert!(state(&f).0.is_empty());
        // Even an unparsable line is answered with the caller refusal, not usage.
        assert!(
            handle(&f.paths.root, &f.hub, None, false, "???", &f.queue, true)
                .1
                .starts_with("permission.caller")
        );
        assert!(f.queue.for_home(&f.paths.root).is_empty());
    }

    #[test]
    fn cli_grant_leaves_permission_unchanged_until_confirmed() {
        let f = fx_user("queue", &ping());
        let good = code(&f);
        let (c, t) = ask(
            &f.pipe,
            &format!("grant {} hub.notify --listed {good}", f.id),
        );
        assert_eq!(c, NEEDS_OK, "{t}");
        assert!(
            t.contains("Queued")
                && t.contains("Nothing is allowed yet")
                && t.contains("open the Apps page and press Review")
                && !t.to_lowercase().contains("module"),
            "{t}"
        );
        // Nothing was written and the router did not widen.
        let (granted, pending) = state(&f);
        assert!(granted.is_empty(), "{granted:?}");
        assert_eq!(pending.len(), 2);
        assert!(f.hub.read(|r| r.module_grants(&f.id)).is_empty());
        // The request waits for the user, with exactly the named items and the list code.
        let q = f.queue.get(&f.paths.root, &f.id).expect("queued");
        assert_eq!(
            (q.code.as_str(), q.items.as_slice()),
            (good.as_str(), ["hub.notify".to_string()].as_slice())
        );
        // --all-listed queues too; a newer request replaces the older one.
        let (c, _) = ask(
            &f.pipe,
            &format!("grant {} --all-listed --listed {good}", f.id),
        );
        assert_eq!(c, NEEDS_OK);
        assert_eq!(f.queue.for_home(&f.paths.root).len(), 1);
        assert_eq!(f.queue.get(&f.paths.root, &f.id).unwrap().items.len(), 2);
        assert!(state(&f).0.is_empty());
        // A stale code, an item outside the list and --keyboard are not queued at all.
        f.queue.clear(&f.paths.root, &f.id);
        for bad in [
            format!("grant {} hub.notify --listed {}", f.id, "0".repeat(16)),
            format!("grant {} net --listed {good}", f.id),
            format!("grant {} hub.notify --keyboard --listed {good}", f.id),
        ] {
            let (c, t) = ask(&f.pipe, &bad);
            assert_ne!(c, DONE, "{bad}: {t}");
            assert!(f.queue.for_home(&f.paths.root).is_empty(), "{bad}");
        }
        assert!(state(&f).0.is_empty());
    }

    /// The follow-folder grant ("Keep my OK after updates in this folder") is the dialog's
    /// alone: no pipe word sets it, and a pipe grant binds without one.
    #[test]
    fn the_pipe_cannot_set_a_follow_folder_grant() {
        let f = fx("follow", &own());
        let good = code(&f);
        for word in ["--follow", "--follow-folder", "--keep-folder", "--keep-ok"] {
            let line = format!("grant {} --all-listed {word} --listed {good}", f.id);
            let (c, t) = ask(&f.pipe, &line);
            assert_eq!(c, USAGE, "{line}: {t}");
        }
        assert!(state(&f).0.is_empty());
        let (c, t) = ask(
            &f.pipe,
            &format!("grant {} --all-listed --listed {good}", f.id),
        );
        assert_eq!(c, DONE, "{t}");
        let r = Registry::open_from_env(&f.paths.root).unwrap();
        let b = r.inventory.modules[&f.id].bound.clone().unwrap();
        assert_eq!(b.by, "cli");
        assert!(b.follow.is_none(), "{b:?}");
    }

    /// #1452: the list names the whole command, and a grant for an app whose program is a part
    /// of Windows is for one run: the reply says so in the dialog's words and nothing is stored
    /// as remembered.
    #[test]
    fn the_pipe_shows_the_whole_command_and_allows_a_windows_program_for_one_run() {
        let f = fx("onerun", &ping());
        let (c, text) = permissions(&f.paths.root, &f.id);
        assert_eq!(c, DONE, "{text}");
        assert!(
            text.contains(
                "Runs with 3 arguments:\n  \u{201c}-n\u{201d}\n  \u{201c}60\u{201d}\n  \
                 \u{201c}127.0.0.1\u{201d}\n"
            ),
            "{text}"
        );
        let good = code(&f);
        let (c, t) = ask(
            &f.pipe,
            &format!("grant {} --all-listed --listed {good}", f.id),
        );
        assert_eq!(c, DONE, "{t}");
        let r = Registry::open_from_env(&f.paths.root).unwrap();
        let m = &r.inventory.modules[&f.id];
        let said = hideout_shell::permission_dialog::one_run_reply(
            &m.one_run.as_ref().expect("allowed for one run").exe_path,
        );
        assert!(
            said.to_lowercase()
                .contains("ping.exe runs whatever it is given"),
            "{said}"
        );
        assert!(t.contains(&said) && !t.contains("bound to"), "{t}");
        assert!(m.bound.is_none(), "{:?}", m.bound);
        assert_eq!(m.granted.len(), 2);
        // An app with a program file of its own keeps the old answer.
        let o = fx("onerun-own", &own());
        let (_, text) = permissions(&o.paths.root, &o.id);
        assert!(
            text.contains("Runs with 1 argument:\n  \u{201c}--quiet\u{201d}\n"),
            "{text}"
        );
        // The list is never cut here: a long argument is there whole.
        let long: String = ('a'..='z').cycle().take(300).collect();
        let l = fx(
            "onerun-long",
            &[r"{base}\app.exe".to_string(), long.clone()],
        );
        let (_, text) = permissions(&l.paths.root, &l.id);
        assert!(
            text.contains(&format!(
                "Runs with 1 argument:\n  \u{201c}{long}\u{201d}\n"
            )),
            "{text}"
        );
        assert!(!text.contains("more characters"), "{text}");
        // A deny allows no run: the reply does not say one was allowed, and no OK is written.
        let d = fx("onerun-deny", &ping());
        let good = code(&d);
        let (c, t) = ask(
            &d.pipe,
            &format!("deny {} --all-listed --listed {good}", d.id),
        );
        assert_eq!(c, DONE, "{t}");
        assert!(t.contains("declined  hub.notify"), "{t}");
        assert!(
            !t.to_lowercase().contains("this run") && !t.contains("bound to"),
            "{t}"
        );
        let r = Registry::open_from_env(&d.paths.root).unwrap();
        let m = &r.inventory.modules[&d.id];
        assert!(m.one_run.is_none() && m.bound.is_none() && m.granted.is_empty());
    }

    #[test]
    fn deny_and_revoke_still_apply_directly_and_only_narrow() {
        let f = fx("narrow", &ping());
        grant_all(&f);
        let (c, t) = ask(&f.pipe, &format!("revoke {} devices.read", f.id));
        assert_eq!(c, DONE, "{t}");
        assert_eq!(state(&f).0, ["hub.notify"]);
        let user = fx_user("narrow2", &ping());
        let good = code(&user);
        let (c, t) = ask(
            &user.pipe,
            &format!("deny {} devices.read --listed {good}", user.id),
        );
        assert_eq!(c, DONE, "{t}");
        assert!(state(&user).0.is_empty());
        assert!(user.queue.for_home(&user.paths.root).is_empty());
    }

    const NO_SWITCH: [&str; 2] = ["secrets.ref:vault", "ui.window"];

    /// The saved list of `f`'s hub folder, byte for byte.
    fn saved_bytes(f: &Fx) -> Vec<u8> {
        std::fs::read(f.paths.root.join("inventory.json")).unwrap()
    }

    /// The state column `permissions` prints for `raw`.
    fn column(listed: &str, raw: &str) -> String {
        let line = listed
            .lines()
            .find(|l| l.starts_with("  ") && l.split_whitespace().any(|w| w == raw))
            .unwrap_or_else(|| panic!("{raw}: {listed}"));
        let rest = line.split_once(raw).unwrap().1.trim_start();
        ["can't be allowed", "no switch", "allowed", "off", "waiting"]
            .into_iter()
            .find(|s| rest.starts_with(s))
            .unwrap_or_else(|| panic!("{line}"))
            .to_string()
    }

    /// The items the no-switch line of a reply names, sorted.
    fn named_without_switch(text: &str) -> Vec<String> {
        let start = words::pipe_no_switch_listed("");
        let mut named: Vec<String> = text
            .lines()
            .filter_map(|l| l.strip_prefix(start.as_str()))
            .flat_map(|l| l.split(", ").map(str::to_string))
            .collect();
        named.sort();
        named
    }

    /// #1534: items with no switch are listed as such, a turn-off that names a saved one
    /// changes nothing at all, and a turn-off of everything leaves them as saved.
    #[test]
    fn the_pipe_turns_nothing_off_where_there_is_no_switch() {
        let f = fx_asking(
            "noswitch",
            &own(),
            true,
            &["hub.notify", NO_SWITCH[0], NO_SWITCH[1]],
        );
        let (_, listed) = permissions(&f.paths.root, &f.id);
        for raw in ["hub.notify", NO_SWITCH[0], NO_SWITCH[1]] {
            assert_eq!(column(&listed, raw), "waiting", "{raw}: {listed}");
        }
        assert_eq!(named_without_switch(&listed), NO_SWITCH, "{listed}");
        let waiting = Registry::open_from_env(&f.paths.root)
            .unwrap()
            .permission_list(&f.id)
            .unwrap();
        // A waiting item: nothing to say but that it is not allowed.
        let (c, t) = ask(&f.pipe, &format!("revoke {} ui.window", f.id));
        assert_ne!(c, DONE, "{t}");
        assert!(t.contains("ui.window is not allowed"), "{t}");

        let (c, t) = ask(
            &f.pipe,
            &format!("grant {} --all-listed --listed {}", f.id, code(&f)),
        );
        assert_eq!(c, DONE, "{t}");
        // The secret reference is never recorded allowed (#1586).
        assert_eq!(state(&f).0, ["hub.notify", "ui.window"]);
        // `permissions` lists what waits or is off, so an allowed item isn't in it. A list that
        // does carry one says it has no switch.
        let off = [NO_SWITCH[0].to_string()];
        let drawn = render(&waiting, &state(&f).0, &off, Held::Unsaid);
        assert_eq!(column(&drawn, "hub.notify"), "allowed", "{drawn}");
        for raw in NO_SWITCH {
            assert_eq!(column(&drawn, raw), "no switch", "{raw}: {drawn}");
        }
        assert_eq!(named_without_switch(&drawn), NO_SWITCH, "{drawn}");

        let before = (saved_bytes(&f), f.hub.read(|r| r.module_grants(&f.id)));
        let alone = words::pipe_no_switch_revoke(&["ui.window"], false);
        let one = words::pipe_no_switch_revoke(&["ui.window"], true);
        let two = words::pipe_no_switch_revoke(&NO_SWITCH, true);
        for (line, said) in [
            (format!("revoke {} ui.window", f.id), &alone),
            (format!("revoke {} ui.window --keyboard", f.id), &alone),
            (format!("revoke {} hub.notify ui.window", f.id), &one),
            (
                format!(
                    "revoke {} ui.window hub.notify secrets.ref:vault ui.window",
                    f.id
                ),
                &two,
            ),
        ] {
            let (c, t) = ask(&f.pipe, &line);
            assert_eq!((c, t), (REFUSED, format!("{said}\n")), "{line}");
            assert_eq!(
                (saved_bytes(&f), f.hub.read(|r| r.module_grants(&f.id))),
                before,
                "{line}"
            );
        }

        let left = format!("{}\n", words::pipe_no_switch_left(&NO_SWITCH.join(", ")));
        let (c, t) = ask(&f.pipe, &format!("revoke {} --all", f.id));
        assert_eq!(
            (c, t),
            (DONE, format!("turned off; still allowed: 1\n{left}"))
        );
        assert_eq!(state(&f).0, ["ui.window"]);
        assert_eq!(routed(&f), ["ui.window"]);

        // Only such items are allowed now.
        let (c, t) = ask(&f.pipe, &format!("revoke {} --all", f.id));
        assert_eq!(
            (c, t),
            (
                DONE,
                format!("nothing turned off; still allowed: 1\n{left}")
            )
        );
        assert_eq!(state(&f).0, ["ui.window"]);
        assert_eq!(routed(&f), ["ui.window"]);
    }

    /// #1586: a grant a lab hub applies itself never records a secret reference allowed. Named
    /// alone it is refused with nothing written; with others, or the whole list, it is declined.
    #[test]
    fn a_lab_grant_never_records_a_secret_reference_allowed() {
        const REFS: [&str; 2] = ["secrets.ref:env", "secrets.ref:vault"];
        let f = fx_asking("secretref", &own(), true, &["hub.notify", REFS[0], REFS[1]]);
        let good = code(&f);
        let before = (saved_bytes(&f), routed(&f));
        for (items, named) in [
            (REFS[1].to_string(), &REFS[1..]),
            (format!("{} {} {}", REFS[1], REFS[0], REFS[1]), &REFS[..]),
        ] {
            let (c, t) = ask(&f.pipe, &format!("grant {} {items} --listed {good}", f.id));
            let said = format!("{}\n", words::pipe_no_switch_allow(named));
            assert_eq!((c, t), (REFUSED, said), "{items}");
            assert_eq!((saved_bytes(&f), routed(&f)), before, "{items}");
        }
        // Named among others.
        let (c, t) = ask(
            &f.pipe,
            &format!("grant {} hub.notify {} --listed {good}", f.id, REFS[1]),
        );
        assert_eq!(c, DONE, "{t}");
        assert!(t.starts_with("allowed   hub.notify\n"), "{t}");
        let said = words::pipe_no_switch_listed(REFS[1]);
        assert!(
            t.contains(&format!("declined  {}\n{said}\n", REFS[1])),
            "{t}"
        );
        assert!(!t.contains("refused"), "{t}");
        assert_eq!(state(&f).0, ["hub.notify"]);
        assert_eq!(routed(&f), ["hub.notify"]);
        assert_eq!(
            column(&permissions(&f.paths.root, &f.id).1, REFS[1]),
            "no switch"
        );
        // The whole list, which is secret references alone.
        let only = fx_asking("secretrefonly", &own(), true, &REFS);
        let (c, t) = ask(
            &only.pipe,
            &format!("grant {} --all-listed --listed {}", only.id, code(&only)),
        );
        assert_eq!(c, DONE, "{t}");
        let said = words::pipe_no_switch_listed(&REFS.join(", "));
        assert!(
            t.contains(&format!(
                "declined  {}\ndeclined  {}\n{said}\n",
                REFS[0], REFS[1]
            )),
            "{t}"
        );
        assert!(!t.contains("allowed   ") && !t.contains("refused"), "{t}");
        assert!(state(&only).0.is_empty() && routed(&only).is_empty());
    }

    /// #1534: a deny records an item with no switch as before and says it has none; a saved
    /// "off" reads "no switch" too, and a turn-off naming it is refused.
    #[test]
    fn a_deny_through_the_pipe_names_the_items_with_no_switch() {
        let f = fx_asking("noswitchdeny", &own(), false, &["hub.notify", "ui.window"]);
        let (c, t) = ask(
            &f.pipe,
            &format!("deny {} hub.notify ui.window --listed {}", f.id, code(&f)),
        );
        assert_eq!(c, DONE, "{t}");
        assert!(
            t.contains("declined  hub.notify\n") && t.contains("declined  ui.window\n"),
            "{t}"
        );
        assert_eq!(named_without_switch(&t), ["ui.window"], "{t}");
        let (_, listed) = permissions(&f.paths.root, &f.id);
        assert_eq!(column(&listed, "hub.notify"), "off", "{listed}");
        assert_eq!(column(&listed, "ui.window"), "no switch", "{listed}");
        let before = saved_bytes(&f);
        let (c, t) = ask(&f.pipe, &format!("revoke {} ui.window", f.id));
        assert_eq!(c, REFUSED, "{t}");
        assert_eq!(
            t,
            format!("{}\n", words::pipe_no_switch_revoke(&["ui.window"], false))
        );
        assert_eq!(saved_bytes(&f), before);
    }

    /// What the running app of `f` holds, sorted.
    fn routed(f: &Fx) -> Vec<String> {
        let mut held = f.hub.read(|r| r.module_grants(&f.id));
        held.sort();
        held
    }

    /// `step` (`grant` or `deny`) of `items` through the pipe of a lab hub.
    fn answer(f: &Fx, step: &str, items: &str) {
        let (c, t) = ask(
            &f.pipe,
            &format!("{step} {} {items} --listed {}", f.id, code(f)),
        );
        assert_eq!(c, DONE, "{t}");
    }

    /// #1561: a grant of saved secrets under a copy that connected without them says when it
    /// gets them; with no copy connected the reply doesn't.
    #[test]
    fn the_pipe_says_when_a_running_app_gets_its_saved_secrets() {
        let said = format!("{}\n", words::PIPE_SECRETS_LATER);
        for (name, running) in [("secretslater", true), ("secretsoff", false)] {
            let f = fx_asking(name, &own(), true, &["secrets"]);
            let reg = Registry::open_from_env(&f.paths.root).unwrap();
            f.hub.act(|r| {
                r.load_registry(&reg);
                if !running {
                    return Vec::new();
                }
                let c = r.connect(hideout_router::Origin::Bridged(f.id.clone()));
                let hello = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize",
                    "params":{"api":"1.3","version":"1.0.0",
                        "client":{"name":"ctl","version":"1.0.0"}}});
                r.receive(c, &hello.to_string(), std::time::Instant::now())
            });
            let line = format!("grant {} secrets --listed {}", f.id, code(&f));
            let (c, t) = ask(&f.pipe, &line);
            assert_eq!(c, DONE, "{t}");
            assert_eq!(t.contains(&said), running, "{t}");
        }
    }

    /// An AppContainer profile of this test run's own and the job of the one process in it.
    /// Dropping ends the process and removes the profile.
    struct Suspended {
        profile: String,
        job: hideout_supervisor::win::Job,
    }

    impl Drop for Suspended {
        fn drop(&mut self) {
            self.job.kill(1);
            hideout_supervisor::sandbox::delete_profile(&self.profile);
        }
    }

    /// A process that really runs in an AppContainer, and its record: started suspended and
    /// never resumed, so none of its code runs.
    fn contained_copy() -> (Suspended, hideout_supervisor::instances::Record) {
        use hideout_supervisor::sandbox::Container;
        use hideout_supervisor::win::{Caps, Job};
        // Profiles and jobs are named for the whole PC: no test run shares them (#1207).
        let run = std::process::id();
        let profile = format!("example.lab.ac-ctl-{run}");
        let job = Job::create(
            &Job::name_for("test", &profile, run.into()),
            Caps::default(),
        )
        .unwrap();
        let copy = Suspended { profile, job };
        let system = PathBuf::from(windir()).join("System32");
        let exe = system.join("PING.EXE");
        let child = Container::for_module(&copy.profile, &[])
            .unwrap()
            .spawn(&copy.job, &exe, &[], &system, &[], None)
            .unwrap();
        let record = serde_json::from_value(serde_json::json!({
            "instance": 1, "pid": child.pid, "started": child.process.started().unwrap(),
            "token": "t", "exe": exe, "sha256": "00",
            "image": child.process.native_image().unwrap(),
        }))
        .unwrap();
        (copy, record)
    }

    /// #1570: a grant of any network under a contained running copy says it gets it at its next
    /// start, which brings saved secrets too; a grant that needs no new start doesn't.
    #[test]
    fn the_pipe_says_when_a_contained_app_gets_its_new_access() {
        use hideout_supervisor::instances::{Instances, RunMode};
        let asked = ["hub.notify", "net", "secrets"];
        let f = fx_asking("accesslater", &own(), true, &asked);
        let (_copy, record) = contained_copy();
        let records = Instances {
            modules: [(f.id.clone(), record)].into_iter().collect(),
            ..Instances::default()
        };
        records.save(&f.paths.root).unwrap();
        assert_eq!(running_as(&f.paths.root, &f.id), RunMode::Contained);
        let later = format!("{}\n", words::PIPE_ACCESS_LATER);
        let grant = |items: &str| {
            let line = format!("grant {} {items} --listed {}", f.id, code(&f));
            let (c, t) = ask(&f.pipe, &line);
            assert_eq!(c, DONE, "{t}");
            t
        };

        let t = grant("hub.notify");
        assert!(!t.contains(&later), "{t}");

        // The copy connects without its saved secrets.
        let reg = Registry::open_from_env(&f.paths.root).unwrap();
        f.hub.act(|r| {
            r.load_registry(&reg);
            let c = r.connect(hideout_router::Origin::Bridged(f.id.clone()));
            let hello = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize",
                "params":{"api":"1.3","version":"1.0.0",
                    "client":{"name":"ctl","version":"1.0.0"}}});
            r.receive(c, &hello.to_string(), std::time::Instant::now())
        });
        let t = grant("net secrets");
        assert!(t.contains(&later), "{t}");
        // The one line covers the saved secrets, which the copy is still refused.
        let access = f.hub.read(|r| r.secrets_access(&f.id));
        assert!(access == Some(SecretsAccess::NotYet), "{t}");
        assert!(!t.contains(words::PIPE_SECRETS_LATER), "{t}");
    }

    /// #1561: the reply names the update only when it restarts the app by itself.
    #[test]
    fn a_grant_reply_names_an_update_that_restarts_the_app() {
        assert_eq!(
            secrets_reply(Some(Staged::OnItsOwn)),
            "the running app gets its saved secrets when it restarts for its update, or, if you \
             choose Not now on the update, when you turn it off and on again on the Apps page"
        );
        for staged in [Some(Staged::OnReview), None] {
            assert_eq!(
                secrets_reply(staged),
                words::PIPE_SECRETS_LATER,
                "{staged:?}"
            );
        }
    }

    /// #1586: a turn-off that names something that isn't allowed, or can't be, changes nothing
    /// at all, also for what else it names.
    #[test]
    fn the_pipe_refuses_to_turn_off_what_is_not_allowed() {
        let f = fx_asking(
            "notallowed",
            &own(),
            true,
            &["devices.read", "hub.notify", "modules.manage"],
        );
        let off =
            |items: &[&str], more| format!("{}\n", words::pipe_not_allowed_revoke(items, more));
        let cant = |more| {
            let said = words::pipe_cant_be_allowed_revoke(&["modules.manage"], more);
            format!("{said}\n")
        };
        let refused = |items: &str, said: String| {
            let before = (saved_bytes(&f), routed(&f));
            let (c, t) = ask(&f.pipe, &format!("revoke {} {items}", f.id));
            assert!(
                !t.contains("turned off for now") && !t.starts_with("turned off"),
                "{t}"
            );
            assert_eq!((c, t), (REFUSED, said), "{items}");
            assert_eq!((saved_bytes(&f), routed(&f)), before, "{items}");
        };
        // Waiting, and not on the list at all.
        refused("hub.notify", off(&["hub.notify"], false));
        refused("lighting.write", off(&["lighting.write"], false));
        refused(
            "lighting.write hub.notify lighting.write",
            off(&["hub.notify", "lighting.write"], false),
        );
        refused("modules.manage", cant(false));
        // Off.
        answer(&f, "deny", "hub.notify");
        refused("hub.notify", off(&["hub.notify"], false));
        // Allowed beside it: the next step is to leave the other out.
        answer(&f, "grant", "devices.read");
        refused("devices.read hub.notify", off(&["hub.notify"], true));
        refused("hub.notify --keyboard", off(&["hub.notify"], false));
        refused("devices.read modules.manage", cant(true));
        // A line for each kind.
        refused(
            "lighting.write modules.manage",
            cant(false) + &off(&["lighting.write"], false),
        );
        assert_eq!(state(&f).0, ["devices.read"]);
        // The hub's own turn-off refuses the same way, whoever asks.
        let named = ["devices.read".to_string(), "hub.notify".to_string()];
        let before = (saved_bytes(&f), routed(&f));
        let e =
            hideout_supervisor::driver::revoke_items_in(&f.paths.root, &f.hub, &f.id, Some(&named))
                .expect_err("refused");
        assert_eq!((e.not_allowed, e.stopped), (vec![named[1].clone()], false));
        assert_eq!((saved_bytes(&f), routed(&f)), before);
        // Only allowed items: turned off.
        let (c, t) = ask(&f.pipe, &format!("revoke {} devices.read", f.id));
        assert_eq!(c, DONE, "{t}");
        assert!(t.starts_with("turned off; still allowed: 0\n"), "{t}");
        assert!(state(&f).0.is_empty() && routed(&f).is_empty());
    }

    /// #1586: what the running app still holds counts as allowed, though the record no longer
    /// says so.
    #[test]
    fn the_pipe_turns_off_what_only_the_running_app_holds() {
        let f = fx("heldonly", &own());
        grant_all(&f);
        let mut reg = Registry::open_from_env(&f.paths.root).unwrap();
        let m = reg.inventory.modules.get_mut(&f.id).unwrap();
        m.granted.retain(|g| g != "hub.notify");
        reg.inventory
            .save(&f.paths.root.join("inventory.json"))
            .unwrap();
        assert_eq!(routed(&f), ["devices.read", "hub.notify"]);
        let (c, t) = ask(&f.pipe, &format!("revoke {} hub.notify", f.id));
        assert_eq!(c, DONE, "{t}");
        assert!(t.starts_with("turned off; still allowed: 1\n"), "{t}");
        assert_eq!(routed(&f), ["devices.read"]);
        assert_eq!(state(&f).0, ["devices.read"]);
    }

    /// #1586: a turn-off of everything says "turned off" only when something with a switch was
    /// allowed.
    #[test]
    fn a_turn_off_of_everything_says_when_nothing_was_turned_off() {
        let all = |f: &Fx| ask(&f.pipe, &format!("revoke {} --all", f.id));
        let nothing = "nothing turned off; still allowed: 0\n";
        let f = fx_asking("alloff", &own(), true, &["hub.notify", "ui.window"]);
        // Nothing saved.
        assert_eq!(all(&f), (DONE, nothing.to_string()));
        // Only an item with no switch has an answer, and it is off.
        answer(&f, "deny", "ui.window");
        let left = format!("{}\n", words::pipe_no_switch_left("ui.window"));
        assert_eq!(all(&f), (DONE, format!("{nothing}{left}")));
        assert_eq!(
            column(&permissions(&f.paths.root, &f.id).1, "ui.window"),
            "no switch"
        );
        // Something with a switch is allowed.
        answer(&f, "grant", "hub.notify");
        let (c, t) = all(&f);
        assert_eq!(c, DONE, "{t}");
        assert!(t.starts_with("turned off; still allowed: 0\n"), "{t}");
        assert!(t.ends_with(&left), "{t}");
        // Only an item that can't be allowed: no switch line.
        let never = fx_asking("allcant", &own(), true, &["modules.manage"]);
        answer(&never, "deny", "modules.manage");
        assert_eq!(all(&never), (DONE, nothing.to_string()));
    }

    /// #1570: a request that names an app Hideout doesn't have says so, and changes nothing.
    #[test]
    fn the_pipe_says_there_is_no_such_app_and_changes_nothing() {
        let f = fx("noapp", &own());
        grant_all(&f);
        let before = (saved_bytes(&f), routed(&f));
        let refused = |line: &str, revoke| {
            let said = format!("{}\n", words::pipe_no_app("typo", revoke));
            assert_eq!(ask(&f.pipe, line), (REFUSED, said), "{line}");
            assert_eq!((saved_bytes(&f), routed(&f)), before, "{line}");
        };
        for line in [
            "revoke typo hub.notify",
            "revoke typo --all",
            "revoke typo --keyboard",
            "revoke typo hub.notify --keyboard",
        ] {
            refused(line, true);
        }
        for line in [
            "grant typo --listed x",
            "grant typo",
            "deny typo hub.notify --listed x",
        ] {
            refused(line, false);
        }
        // A hub as the user runs it, where a grant would be queued.
        let user = fx_user("noappqueue", &own());
        let said = format!("{}\n", words::pipe_no_app("typo", false));
        assert_eq!(ask(&user.pipe, "grant typo --listed x"), (REFUSED, said));
        assert!(user.queue.for_home(&user.paths.root).is_empty());
    }

    /// Takes the fixture's app `id` off the saved list; the running hub is not told.
    fn unlist(f: &Fx, id: &str) {
        let mut reg = Registry::open_from_env(&f.paths.root).unwrap();
        assert!(reg.inventory.modules.remove(id).is_some(), "{id}");
        reg.inventory
            .save(&f.paths.root.join("inventory.json"))
            .unwrap();
    }

    /// The reply of a turn-off that ran for an app that is not on the list: it is the turn-off's
    /// own, not "no such app".
    fn ran(f: &Fx, line: &str, starts: &str) {
        let (c, t) = ask(&f.pipe, line);
        assert_eq!(c, REFUSED, "{line}: {t}");
        assert!(t.starts_with(starts), "{line}: {t}");
    }

    /// The reply of a turn-off that found no such app.
    fn unknown(f: &Fx, line: &str, id: &str) {
        let said = format!("{}\n", words::pipe_no_app(id, true));
        assert_eq!(ask(&f.pipe, line), (REFUSED, said), "{line}");
    }

    /// #1570: an app that left the list is still turned off while the router holds permissions
    /// for it.
    #[test]
    fn the_pipe_turns_off_what_an_unlisted_app_still_holds() {
        let f = fx("unlisted", &own());
        grant_all(&f);
        unlist(&f, &f.id);
        assert_eq!(routed(&f), ["devices.read", "hub.notify"]);
        let line = format!("revoke {} hub.notify", f.id);
        ran(&f, &line, words::PIPE_NOT_SAVED);
        assert_eq!(routed(&f), ["devices.read"]);
        ran(&f, &format!("revoke {} --all", f.id), words::PIPE_NOT_SAVED);
        assert!(routed(&f).is_empty());
        unknown(&f, &line, &f.id);
    }

    /// #1570: so is one the router has not learnt, while an Allow is kept for it.
    #[test]
    fn the_pipe_turns_off_what_is_kept_for_an_app_not_learnt_yet() {
        const ID: &str = "example.lab.notlearnt";
        let f = fx("kept", &own());
        f.hub
            .act(|r| r.set_module_grants(ID, vec!["hub.notify".into()]));
        assert!(f.hub.read(|r| r.module_grants(ID).is_empty()));
        assert!(f.hub.read(|r| r.keeps_grants(ID)));
        let line = format!("revoke {ID} hub.notify");
        ran(&f, &line, words::PIPE_NOT_SAVED);
        assert!(!f.hub.read(|r| r.keeps_grants(ID)));
        unknown(&f, &line, ID);
    }

    /// #1570: a copy still running after its app left the list, and after the router's grants
    /// for it were narrowed to none, is still stopped.
    #[test]
    fn the_pipe_stops_what_still_runs_of_an_unlisted_app() {
        let f = fx("unlistedruns", &ping());
        grant_all(&f);
        f.sup.turn_on(&f.id).expect("turn on");
        let pid = f.sup.pid(&f.id).expect("module not started");
        let process = hideout_supervisor::win::Process::open(pid).unwrap();
        // Contained from here on, so a turn-off that can't be saved stops what runs.
        let config = f.paths.root.join("hideout.toml");
        let mut text = std::fs::read_to_string(&config).unwrap_or_default();
        text.push_str("\n[supervisor]\nappcontainer = true\n");
        std::fs::write(&config, text).unwrap();
        unlist(&f, &f.id);
        f.hub.act(|r| r.narrow_module_grants(&Default::default()));
        assert!(routed(&f).is_empty());
        let line = format!("revoke {} hub.notify", f.id);
        ran(&f, &line, words::PIPE_STOPPED_UNSAVED);
        // Returns once the copy has ended; it would run for a minute otherwise.
        let began = std::time::Instant::now();
        let _ = process.wait();
        assert!(began.elapsed() < Duration::from_secs(30));
    }

    /// #1570: a list that can't be read hasn't said the app is unknown.
    #[test]
    fn the_pipe_does_not_call_an_app_unknown_when_the_list_cant_be_read() {
        let f = fx("badlist", &own());
        std::fs::write(f.paths.root.join("inventory.json"), "{").unwrap();
        assert!(Registry::open_from_env(&f.paths.root).is_err());
        ran(&f, "revoke typo hub.notify", words::PIPE_NOT_SAVED);
    }

    /// The legacy app, the only one with the keyboard permission, listed with a program file of
    /// its own (never started), then allowed everything and that permission; the reply.
    fn allow_legacy_keyboard(f: &Fx) -> (i32, String) {
        let folder = f.base.join("legacy");
        std::fs::create_dir_all(&folder).unwrap();
        let exe = f.base.join("foxglove.exe");
        std::fs::write(&exe, "placeholder, not a program").unwrap();
        let run = exe.display().to_string().replace('\\', "/");
        std::fs::write(
            folder.join("module.toml"),
            format!(
                "id = \"foxglove\"\nname = \"Foxglove\"\nversion = \"0.1.0\"\n\
                 kind = \"adopted\"\nfamily = \"foxglove\"\nhub = \"1.0\"\nrun = ['{run}']\n\
                 api = {{ foxglove = \"1.0\" }}\npermissions = [\"hub.notify\"]\n"
            ),
        )
        .unwrap();
        Registry::open(&f.paths.root, true)
            .unwrap()
            .register_adopted(&folder, NOW, &|_, _| Ok(()))
            .unwrap();
        let listed = Registry::open_from_env(&f.paths.root)
            .unwrap()
            .permission_list("foxglove")
            .unwrap()
            .code()
            .to_string();
        let line = format!("grant foxglove --all-listed --listed {listed} --keyboard");
        ask(&f.pipe, &line)
    }

    /// #1570: an app that left the list while only its keyboard permission is held is still
    /// turned off.
    #[test]
    fn the_pipe_turns_off_the_keyboard_permission_of_an_unlisted_app() {
        let f = fx("unlistedkeys", &own());
        let (c, t) = allow_legacy_keyboard(&f);
        assert_eq!(c, DONE, "{t}");
        unlist(&f, "foxglove");
        f.hub.act(|r| r.narrow_module_grants(&Default::default()));
        assert!(f.hub.read(|r| r.module_grants("foxglove").is_empty()));
        assert!(f.hub.read(|r| r.holds_keyboard("foxglove")));
        let line = "revoke foxglove --all --keyboard";
        ran(&f, line, words::PIPE_NOT_SAVED);
        assert!(!f.hub.read(|r| r.holds_keyboard("foxglove")));
        unknown(&f, line, "foxglove");
    }

    /// #1570: the `--keyboard` lines name the keyboard permission.
    #[test]
    fn the_pipe_names_the_keyboard_permission() {
        let f = fx_asking("keyboardwords", &own(), true, &["hub.notify"]);
        // Only the legacy app has that permission: any other is refused it.
        let line = format!(
            "grant {} --all-listed --listed {} --keyboard",
            f.id,
            code(&f)
        );
        let (_, t) = ask(&f.pipe, &line);
        assert!(
            t.lines()
                .any(|l| l.starts_with("refused   keyboard permission (")),
            "{t}"
        );
        let (c, t) = allow_legacy_keyboard(&f);
        assert_eq!(c, DONE, "{t}");
        assert!(
            t.lines().any(|l| l == "allowed   keyboard permission"),
            "{t}"
        );
        let (c, t) = ask(&f.pipe, "revoke foxglove --keyboard");
        assert_eq!((c, t.as_str()), (DONE, "keyboard permission turned off\n"));
    }

    /// #1586: `--keyboard` counts only where that permission is on.
    #[test]
    fn the_pipe_says_nothing_of_a_keyboard_permission_that_is_off() {
        let f = fx_asking("keyboardoff", &own(), true, &["hub.notify"]);
        let all = || ask(&f.pipe, &format!("revoke {} --all --keyboard", f.id));
        let before = (saved_bytes(&f), routed(&f));
        // Named alone: refused, and nothing changes.
        let (c, t) = ask(&f.pipe, &format!("revoke {} --keyboard", f.id));
        let said = "hideout: the keyboard permission is not allowed, so nothing was turned \
                    off. To see what is allowed, check the Apps page.\n";
        assert_eq!((c, t.as_str()), (REFUSED, said));
        assert_eq!((saved_bytes(&f), routed(&f)), before);
        // With everything: it reads as a turn-off of everything alone.
        let nothing = "nothing turned off; still allowed: 0\n";
        assert_eq!(all(), (DONE, nothing.to_string()));
        answer(&f, "grant", "hub.notify");
        let off = "turned off; still allowed: 0\n";
        assert_eq!(all(), (DONE, off.to_string()));
    }

    /// #1586: `permissions` names an allowed item with no switch, though it lists no row for it.
    #[test]
    fn permissions_names_the_allowed_items_with_no_switch() {
        let start = words::pipe_no_switch_listed("");
        let lines = |f: &Fx| -> Vec<String> {
            let (c, listed) = permissions(&f.paths.root, &f.id);
            assert_eq!(c, DONE, "{listed}");
            let named = listed.lines().filter(|l| l.starts_with(&start));
            named.map(str::to_string).collect()
        };
        let only = fx_asking("allowednoswitch", &own(), true, &["ui.window"]);
        answer(&only, "grant", "ui.window");
        assert_eq!(lines(&only), [words::pipe_no_switch_listed("ui.window")]);
        // One allowed, one waiting: one line, each named once.
        let both = fx_asking("bothnoswitch", &own(), true, &NO_SWITCH);
        answer(&both, "grant", "ui.window");
        let said = words::pipe_no_switch_listed(&NO_SWITCH.join(", "));
        assert_eq!(lines(&both), [said]);
    }

    /// #1534: an item with no switch is never queued by name; the whole list still is.
    #[test]
    fn the_pipe_queues_no_item_with_no_switch_by_name() {
        let f = fx_asking(
            "noswitchqueue",
            &own(),
            false,
            &["hub.notify", NO_SWITCH[0], NO_SWITCH[1]],
        );
        let good = code(&f);
        for (items, said) in [
            ("ui.window", words::pipe_no_switch_grant(&["ui.window"])),
            (
                "ui.window secrets.ref:vault",
                words::pipe_no_switch_grant(&NO_SWITCH),
            ),
        ] {
            let (c, t) = ask(&f.pipe, &format!("grant {} {items} --listed {good}", f.id));
            assert_eq!((c, t), (REFUSED, format!("{said}\n")), "{items}");
            assert!(f.queue.for_home(&f.paths.root).is_empty(), "{items}");
        }
        // An item outside the list is refused first, as before.
        let (c, t) = ask(
            &f.pipe,
            &format!("grant {} ui.window net --listed {good}", f.id),
        );
        assert_eq!(c, REFUSED, "{t}");
        let said = words::pipe_cant_be_allowed_grant("net");
        assert_eq!(t, format!("{said}\n"));
        assert!(f.queue.for_home(&f.paths.root).is_empty());

        let (c, t) = ask(
            &f.pipe,
            &format!("grant {} hub.notify ui.window --listed {good}", f.id),
        );
        assert_eq!(c, NEEDS_OK, "{t}");
        assert!(t.starts_with("Queued: 1 item(s) for Ctl. "), "{t}");
        assert!(
            t.trim_end()
                .ends_with(&words::pipe_no_switch_not_queued("ui.window")),
            "{t}"
        );
        let queued = |f: &Fx| f.queue.get(&f.paths.root, &f.id).expect("queued").items;
        assert_eq!(queued(&f), ["hub.notify"]);

        let (c, t) = ask(
            &f.pipe,
            &format!("grant {} --all-listed --listed {good}", f.id),
        );
        assert_eq!(c, NEEDS_OK, "{t}");
        assert!(
            t.starts_with("Queued: 1 item(s) for Ctl. ") && !t.contains("no switch"),
            "{t}"
        );
        assert_eq!(queued(&f), ["hub.notify"]);
        assert!(state(&f).0.is_empty());

        // Nothing to turn on or off at all: the list is queued and the reply says so.
        let only = fx_asking("noswitchonly", &own(), false, &NO_SWITCH);
        let (c, t) = ask(
            &only.pipe,
            &format!("grant {} --all-listed --listed {}", only.id, code(&only)),
        );
        assert_eq!(c, NEEDS_OK, "{t}");
        assert_eq!(t.trim_end(), words::pipe_queued_list("Ctl"));
        assert!(queued(&only).is_empty());
        assert!(state(&only).0.is_empty());
    }

    /// A PowerShell script that sends `revoke <id> --all` over the control pipe and writes the
    /// whole reply to a file; returns (script, reply file). Written after the fixture exists.
    fn script(f: &Fx) -> (PathBuf, PathBuf) {
        let out = f.base.join("reply.txt");
        let ps1 = f.base.join("client.ps1");
        let pipe = f.pipe.rsplit('\\').next().unwrap();
        std::fs::write(
            &ps1,
            format!(
                "$p = New-Object System.IO.Pipes.NamedPipeClientStream('.', '{pipe}', 'InOut')\n\
                 $p.Connect(10000)\n\
                 $w = New-Object System.IO.StreamWriter($p)\n\
                 $w.WriteLine('revoke {} --all')\n$w.Flush()\n\
                 $r = New-Object System.IO.StreamReader($p)\n\
                 [System.IO.File]::WriteAllText('{}', $r.ReadToEnd())\n",
                f.id,
                out.display()
            ),
        )
        .unwrap();
        (ps1, out)
    }

    fn powershell() -> String {
        format!(
            r"{}\System32\WindowsPowerShell\v1.0\powershell.exe",
            windir()
        )
    }

    fn grant_all(f: &Fx) {
        let good = code(f);
        let (c, t) = ask(
            &f.pipe,
            &format!("grant {} --all-listed --listed {good}", f.id),
        );
        assert_eq!(c, DONE, "{t}");
        assert_eq!(state(f).0.len(), 2);
    }

    #[test]
    fn a_foreign_process_outside_the_hub_cannot_use_the_pipe() {
        use std::os::windows::process::CommandExt as _;
        let f = fx("foreign", &ping());
        grant_all(&f);
        let (ps1, out) = script(&f);
        let status = std::process::Command::new(powershell())
            .creation_flags(0x0800_0000)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&ps1)
            .status()
            .expect("powershell");
        assert!(status.success());
        let reply = std::fs::read_to_string(&out).expect("no reply");
        assert!(reply.starts_with("1\npermission.caller"), "{reply}");
        assert_eq!(state(&f).0.len(), 2, "a refused caller changed a grant");
    }

    #[test]
    fn a_module_running_in_its_job_cannot_use_the_pipe() {
        // The module itself is the client: a PowerShell the supervisor starts in its Job Object.
        let f = fx(
            "job",
            &[
                powershell(),
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-ExecutionPolicy".into(),
                "Bypass".into(),
                "-File".into(),
                "{base}/client.ps1".into(),
            ],
        );
        let (_, out) = script(&f);
        grant_all(&f);
        f.sup.turn_on(&f.id).expect("turn on");
        let pid = f.sup.pid(&f.id).expect("module not started");
        assert!(
            f.sup.in_module_job(pid),
            "the module is not in its Job Object"
        );
        let p = hideout_supervisor::win::Process::open(pid).unwrap();
        let _ = p.wait();
        f.sup.turn_off(&f.id).unwrap();
        let reply = std::fs::read_to_string(&out).expect("the module got no reply");
        assert!(reply.starts_with("1\npermission.caller"), "{reply}");
        assert_eq!(state(&f).0.len(), 2, "a module changed its own grants");
    }

    #[test]
    fn this_process_is_not_in_a_module_job_and_is_the_hubs_image() {
        use std::os::windows::process::CommandExt as _;
        let f = fx("self", &ping());
        assert!(!f.sup.in_module_job(std::process::id()));
        assert!(caller_ok(&f.sup, std::process::id()));
        // A process that is not hideout.exe (any other image) may not grant.
        let mut other = std::process::Command::new(windir() + r"\System32\PING.EXE")
            .creation_flags(0x0800_0000)
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        assert!(!caller_ok(&f.sup, other.id()));
        let _ = other.kill();
        let _ = other.wait();
    }

    #[test]
    fn a_silent_client_does_not_stall_the_pipe() {
        // The product's wait: this is the test of it.
        let f = fx_reading(
            "silent",
            &ping(),
            true,
            &["hub.notify"],
            Some(READ_DEADLINE),
        );
        // Connects and says nothing, and stays connected.
        let silent = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&f.pipe)
            .unwrap();
        // The server makes its next pipe instance right after it accepts.
        std::thread::sleep(std::time::Duration::from_millis(200));
        let t = std::time::Instant::now();
        let (c, text) = ask(&f.pipe, "frobnicate x");
        assert_eq!(c, USAGE, "{text}");
        assert!(
            t.elapsed() < std::time::Duration::from_secs(8),
            "the pipe was held by a client that sent nothing"
        );
        drop(silent);
    }

    /// A server that is not `hideout.exe` (here: this test binary under another expected name)
    /// that records every byte it is sent.
    fn squatter(name: &str) -> (std::thread::JoinHandle<Vec<u8>>, String) {
        use std::io::Read;
        let pipe = format!(
            r"\\.\pipe\hideout-control-squat-{name}-{}",
            std::process::id()
        );
        let first = foxglove_plugin::channel::ServerPipe::create(&pipe, true).expect("squat");
        let h = std::thread::spawn(move || {
            let mut got = Vec::new();
            // Waits for a connection; the refused client closes it without a byte.
            if let Ok(mut c) = first.accept() {
                let _ = c.read_to_end(&mut got);
            }
            got
        });
        (h, pipe)
    }

    #[test]
    fn a_squatting_server_is_refused_and_gets_nothing() {
        let (h, pipe) = squatter("refuse");
        // The squatter runs as the right user in the right folder, but is not hideout.exe:
        // the product's own identity (`Expect::HIDEOUT`) refuses it.
        let (c, t) = request(&pipe, "grant example.x --all-listed --listed 1234");
        assert_eq!(c, REFUSED, "{t}");
        assert!(t.starts_with("hideout.pipe.foreign"), "{t}");
        assert!(t.contains("nothing was sent"), "{t}");
        // File name only in the text: no folder, no pid.
        assert!(
            !t.contains('\\') && !t.contains(&std::process::id().to_string()),
            "{t}"
        );
        // The connection was closed unread: the squatter saw no request bytes.
        assert!(h.join().unwrap().is_empty(), "the squatter was sent bytes");
    }

    #[test]
    fn the_cli_front_end_refuses_a_squatter_too() {
        let f = fx("squatcli", &ping());
        // The real control server runs in this process (not hideout.exe): the product client
        // must refuse it before sending, so nothing is granted.
        let os = |a: &[&str]| a.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        let good = code(&f);
        let rc = client(
            &f.paths,
            os(&[
                "--modules",
                "grant",
                &f.id,
                "--all-listed",
                "--listed",
                &good,
            ])
            .into_iter(),
        );
        assert_eq!(rc, Some(REFUSED));
        assert!(
            state(&f).0.is_empty(),
            "a refused server still got the grant"
        );
        // The same server with the matching identity is used as before.
        assert_eq!(
            request_to(&f.pipe, &format!("revoke {} --all", f.id), own_exe()).0,
            DONE
        );
    }

    #[test]
    fn no_server_is_still_exit_5_and_the_expected_identity_is_served() {
        assert_eq!(
            request(r"\\.\pipe\hideout-control-squat-none-1184", "x").0,
            NO_HUB
        );
        let f = fx("ident", &ping());
        let (c, t) = ask(&f.pipe, "frobnicate x");
        assert_eq!(c, USAGE, "{t}");
    }

    /// What a grant or deny says while a list is held.
    const UNSAVED_BUSY: &str =
        "hideout: Hideout is busy; your answer wasn't saved. Try again in a moment.\n";

    /// #1553: a grant and a Deny through the pipe while the list of apps is held answer busy
    /// and save no answer; the grant sent again then saves.
    #[test]
    fn an_answer_while_the_list_is_held_is_not_saved() {
        let f = fx_asking("heldlist", &own(), true, &["hub.notify", "net"]);
        let good = code(&f);
        let before = state(&f);
        let list = f.paths.root.join("inventory.json");
        let held = hideout_registry::inventory::Inventory::hold(&list).unwrap();
        for line in [
            format!("grant {} --all-listed --listed {good}", f.id),
            format!("deny {} net --listed {good}", f.id),
        ] {
            let (c, t) = ask(&f.pipe, &line);
            assert_eq!((c, t.as_str()), (BUSY, UNSAVED_BUSY), "{line}");
        }
        assert_eq!(state(&f), before);
        drop(held);
        grant_all(&f);
    }

    /// #1553: a held list is answered as busy with exit 4, claiming only that the answer wasn't
    /// saved; any other failure keeps its own text. The errors are the real locks' own.
    #[test]
    fn a_held_list_says_hideout_is_busy() {
        use hideout_registry::inventory::Inventory;
        let dir =
            crate::scratch::temp_dir().join(format!("hideout-ctl-{}-locks", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let list = dir.join("inventory.json");
        let held = Inventory::hold(&list).unwrap();
        let apps = Inventory::hold(&list).err().unwrap();
        drop(held);
        let config = dir.join("hideout.toml");
        let now = std::time::Duration::ZERO;
        let settings = hideout_acl::hold_hub_file(&config, now, |_| -> std::io::Result<_> {
            let again = hideout_acl::hold_hub_file(&config, now, |_| -> std::io::Result<_> {
                Ok((None, ()))
            });
            Ok((None, again.unwrap_err()))
        })
        .unwrap();
        for e in [apps, settings] {
            // As a grant or deny hands it on.
            let e = format!("{:?}", hideout_registry::Failure::Io(e));
            let said = super::failed_reply(&e);
            assert_eq!(said, (super::BUSY, UNSAVED_BUSY.to_string()), "{e}");
        }
        let other = super::failed_reply("Io(disk full)");
        assert_eq!(
            other,
            (super::REFUSED, "hideout: Io(disk full)\n".to_string())
        );
    }
}
