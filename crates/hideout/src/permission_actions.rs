// SPDX-License-Identifier: MIT
//! What the module permission dialog, its header lines and the Permissions section do (#1178,
//! docs/hideout-permission-dialog-ux.md). The words and rules are `hideout_shell::permission_dialog`
//! and the drawing `permission_dialog_ui`; this is the hub's side, shaped like `keyboard_actions`:
//! it reads `Registry::permission_view`, and the only thing that ever grants is the user's Allow
//! (`grant_listed_in`, with the list code the dialog showed). Turning off narrows
//! (`revoke_items_in`, router first). Nothing here runs from a background event: the dialog opens
//! only from a click of the user's on Turn on, Review… or Change….

use std::path::Path;

use hideout_contract::capability::{has_switch, SecretsAccess};
use hideout_registry::permission::{
    Group as RGroup, ItemState, View, REASON_NEVER, REASON_OVERLAP,
};
use hideout_registry::Registry;
use hideout_router::server::Hub;
use hideout_shell::egui;
use hideout_shell::modules_list::offers_turn_off;
use hideout_shell::permission_dialog::{
    file_of, first_run_header, header, keep_allow_first, keep_changed_open, keep_history,
    keep_off_note, keep_void_line, update_no_switch_body, Allowed, ChannelClass, FirstRun, Group,
    HeaderKind, ItemWord, Keep, KeepAnswer, KeepCause, KeepConfirm, KeepRow, KeepState,
    KeyboardChoice, ListItem, PermAnswer, PermDialog, PermHeader, Reach, Reason, Section,
    SectionItem, Stream, VoidCause, BUSY, KEEP_NOT_SAVED, NOT_SAVED, QUEUED_NO_SWITCH_BODY,
};
use hideout_shell::permission_dialog_ui::{
    first_run_dialog_ui, keep_confirm_ui, perm_dialog_ui, perm_header_ui, section_ui,
    FirstRunAnswer, SectionAsk,
};
use hideout_shell::theme::Tokens;
use hideout_shell::tool_dialog::{tool_dialog_ui, ToolAnswer, ToolDialog};
use hideout_supervisor::contain::{plan_for, Held, Plan};
use hideout_supervisor::instances::{running_as, RunMode};
use hideout_supervisor::policy::Staged;

/// What the user pressed to open the dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opener {
    /// Turn on… of the module: Allow then turns it on.
    TurnOn,
    /// Review… on "Update waiting for you": Allow then lets the swap run.
    Review,
    /// Review… on a header line: Allow then turns the module on.
    Header,
    /// Change… in the Permissions section: Allow only records.
    Change,
    /// Review… on "asks for more": the module already runs, Allow only adds (#1238).
    More,
}

/// What follows a successful Allow, done by the page (it holds the supervisor).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Then {
    TurnOn,
    Review,
    Nothing,
}

impl Opener {
    fn then(self) -> Then {
        match self {
            Opener::TurnOn | Opener::Header => Then::TurnOn,
            Opener::Review => Then::Review,
            Opener::Change | Opener::More => Then::Nothing,
        }
    }
}

/// The allow that was recorded and what to do after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
    pub id: String,
    pub code: String,
    pub chosen: Vec<String>,
    pub declined: Vec<String>,
    pub then: Then,
    /// The dialog said a standalone copy would be closed (FR5): the page asks the copy to quit
    /// before it starts the app.
    pub handover: bool,
}

/// What the item says about its live stream, for the dialog and the Apps page.
fn stream(i: &hideout_registry::permission::Item) -> Option<Stream> {
    use hideout_registry::permission::ChannelClass as R;
    Some(Stream {
        class: match i.channel? {
            R::Normal => ChannelClass::Normal,
            R::Sensitive => ChannelClass::Sensitive,
            R::Keys => ChannelClass::Keys,
            R::Unknown => ChannelClass::Unknown,
        },
        carries: i.carries.clone()?,
        from: i.from.clone()?,
    })
}

fn group(g: RGroup) -> Group {
    match g {
        RGroup::Sensitive => Group::Sensitive,
        RGroup::MakeChanges => Group::MakeChanges,
        RGroup::AnswerQuestions => Group::AnswerQuestions,
        RGroup::ShareStatus => Group::ShareStatus,
        RGroup::CantBeAllowed => Group::CantBeAllowed,
    }
}

/// The accessible name of Manage on Home's "Programs outside Hideout" row.
pub const TOOLS_MANAGE: &str = "Manage programs outside Hideout";

/// Home's line for the programs outside Hideout: who is listed and how many wait for an
/// answer. None when there is nothing to say.
pub fn tools_line(names: &[String], waiting: usize) -> Option<String> {
    let listed = hideout_shell::connected::names_line(names);
    let asks = match waiting {
        0 => String::new(),
        1 => "1 waits for your answer".to_string(),
        n => format!("{n} wait for your answer"),
    };
    match (listed.is_empty(), asks.is_empty()) {
        (true, true) => None,
        (false, true) => Some(listed),
        (true, false) => Some(format!("{asks}.")),
        (false, false) => Some(format!("{listed}. {asks}.")),
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// A UTC time as the PC's local time: (year, month, day, hour, minute).
#[cfg(windows)]
fn to_local(t: (u16, u16, u16, u16, u16)) -> (u16, u16, u16, u16, u16) {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::Time::SystemTimeToTzSpecificLocalTime;
    let utc = SYSTEMTIME {
        wYear: t.0,
        wMonth: t.1,
        wDayOfWeek: 0,
        wDay: t.2,
        wHour: t.3,
        wMinute: t.4,
        wSecond: 0,
        wMilliseconds: 0,
    };
    let mut local = utc;
    // SAFETY: both pointers are to live SYSTEMTIMEs; a null zone means the current one.
    let ok = unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) };
    if ok == 0 {
        t
    } else {
        (
            local.wYear,
            local.wMonth,
            local.wDay,
            local.wHour,
            local.wMinute,
        )
    }
}

#[cfg(not(windows))]
fn to_local(t: (u16, u16, u16, u16, u16)) -> (u16, u16, u16, u16, u16) {
    t
}

/// A saved UTC stamp's day on this PC, "2026-11-17" (what the list of allowed programs shows:
/// the day the user answered, by their own clock). `None` for a stamp that is no real UTC time:
/// the caller then shows what was saved, which the list checks itself.
pub fn local_day(at: &str) -> Option<String> {
    local_day_by(at, to_local)
}

fn local_day_by(
    at: &str,
    local: impl Fn((u16, u16, u16, u16, u16)) -> (u16, u16, u16, u16, u16),
) -> Option<String> {
    if !at.is_ascii() || at.len() != 20 || !at.ends_with('Z') || &at[10..11] != "T" {
        return None;
    }
    let n = |r: std::ops::Range<usize>| -> Option<u16> {
        let s = &at[r];
        s.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| s.parse().ok())?
    };
    let seps = [(4, '-'), (7, '-'), (13, ':'), (16, ':')];
    if seps.iter().any(|(i, c)| !at[*i..].starts_with(*c)) {
        return None;
    }
    let (y, m, d, h, min, s) = (
        n(0..4)?,
        n(5..7)?,
        n(8..10)?,
        n(11..13)?,
        n(14..16)?,
        n(17..19)?,
    );
    let days = hideout_shell::tool_list::days_in(y.into(), m.into());
    if y < 2000 || d == 0 || u32::from(d) > days || h > 23 || min > 59 || s > 59 {
        return None;
    }
    let (y, m, d, _, _) = local((y, m, d, h, min));
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

/// "2026-11-13T12:00:00Z" as local time in words, "13 Nov 2026, 20:40" (the date alone when the
/// time doesn't parse).
pub fn time_words(at: &str) -> String {
    let parsed = || -> Option<(u16, u16, u16, u16, u16)> {
        let mut d = at.get(..10)?.split('-');
        let mut t = at.get(11..16)?.split(':');
        Some((
            d.next()?.parse().ok()?,
            d.next()?.parse().ok()?,
            d.next()?.parse().ok()?,
            t.next()?.parse().ok()?,
            t.next()?.parse().ok()?,
        ))
    };
    match parsed() {
        Some(p) if (1..=12).contains(&p.1) => {
            let (y, mo, d, h, mi) = to_local(p);
            format!(
                "{d} {} {y}, {h:02}:{mi:02}",
                MONTHS[usize::from(mo.clamp(1, 12)) - 1]
            )
        }
        _ => date_words(at),
    }
}

/// Whether a kept program's file was looked for and is not there. True only when Hideout
/// could tell: the path is on one of this PC's internal fixed drives, no part of it is a link
/// (a link is never followed: it could lead to another PC), and Windows says a part of it does
/// not exist. Anything else (a network name, a removable drive, no access) is "can't tell" and
/// reads as false. The file is never opened or read. Called off the window's thread
/// ([`PermUi::look_for_files`]).
fn file_missing(path: &str) -> bool {
    use std::path::Component;
    let b = path.as_bytes();
    let on_drive = b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    if !on_drive || !hideout_registry::permission::on_local_fixed_drive(path) {
        return false;
    }
    // A path that walks up or stands still is not one Hideout wrote: can't tell.
    if path.split('\\').any(|part| part == ".." || part == ".") {
        return false;
    }
    let mut at = std::path::PathBuf::new();
    for part in Path::new(path).components() {
        at.push(part);
        if !matches!(part, Component::Normal(_)) {
            continue;
        }
        match std::fs::symlink_metadata(&at) {
            Ok(m) if is_link(&m) => return false,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
            Err(_) => return false,
        }
    }
    false
}

/// A symbolic link, a junction or any other reparse point.
fn is_link(m: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}

/// The folder of the app's file (`C:\Apps\Fox\foxglove.exe` gives `C:\Apps\Fox`).
fn folder_of(path: &str) -> String {
    path.rsplit_once(['\\', '/'])
        .map_or_else(String::new, |(f, _)| f.to_string())
}

/// "2026-11-13T12:00:00Z" as "13 Nov 2026" (the input as it is when it doesn't parse).
pub fn date_words(at: &str) -> String {
    let d = at.get(..10).unwrap_or("");
    let p: Vec<&str> = d.split('-').collect();
    match p.as_slice() {
        [y, m, day] => match (m.parse::<usize>(), day.parse::<u32>()) {
            (Ok(m @ 1..=12), Ok(day)) => format!("{day} {} {y}", MONTHS[m - 1]),
            _ => at.into(),
        },
        _ => at.into(),
    }
}

/// First-run presentation (FR2): when Allow also starts the app, the button says so and the
/// keyboard-sharing section stays out of the dialog (it is still offered from the app's
/// Permissions, and nothing is recorded for it, so it is asked later, not declined now).
/// An app safe mode holds (`held`, #1517) is neither started nor taken over from its own copy,
/// so the button doesn't say "start" and an open copy gets the line that says it is left alone.
/// `cannot_close`: this hub runs as administrator and that copy is known not to, so the
/// hand-over line says so (words only; Allow does the same).
fn present_first_run(
    d: &mut PermDialog,
    how: Opener,
    standalone: bool,
    cannot_close: bool,
    starts: bool,
    held: bool,
) {
    if how.then() == Then::TurnOn {
        d.view.starts = starts && !held;
        d.view.handover = standalone && !held;
        d.view.cannot_close = standalone && !held && cannot_close;
        d.view.held_copy_open = standalone && held;
        d.keyboard = None;
        if d.reason.is_none() && d.sensitive_count() > 0 && d.items.iter().all(|i| !i.before) {
            // One "I understand" for the whole sensitive group.
            d.view.group_ack = Some(false);
        }
    }
}

/// The dialog for `id` as the registry lists it now. Normal-risk items start checked, sensitive
/// ones and items the user turned off start unchecked. After a void (a re-ask) only the
/// non-sensitive items the user allowed before, for the same file path on a local drive, start
/// checked and marked "Allowed before"; all else starts unchecked. Display only: Allow decides.
/// An item with no switch has no box and no mark: `checked` is its untouched answer (#1534).
pub fn build_dialog(home: &Path, id: &str, reason: Option<Reason>) -> Result<PermDialog, String> {
    let reg = Registry::open_from_env(home).map_err(|e| format!("{e:?}"))?;
    let v = reg.permission_view(id).map_err(|e| format!("{e:?}"))?;
    let after_void = v.void.is_some() || !v.last_choice.is_empty();
    // #1465: the app file changed under "Keep my OK": the Sensitive items that waited are shown
    // pre-checked as allowed before (still unconfirmed, so Allow counts them only after the user
    // confirms them).
    let kept = matches!(reason, None | Some(Reason::Kept)) && kept_changed(&v);
    let items: Vec<ListItem> = v
        .listing
        .items
        .iter()
        .map(|i| {
            let allowable = i.state == ItemState::Asked;
            // A re-ask (after a void) is display-only help: an item is pre-checked only when the
            // user allowed it before, it is not sensitive, and the app is at exactly the same
            // place on this PC's own drive. Everything else (new items, sensitive items, a
            // moved or network path) starts unchecked. Allow is still the user's click.
            let before = after_void
                && allowable
                && (!i.sensitive || kept)
                && v.same_place
                && v.last_choice.contains(&i.raw)
                && !v.declined.contains(&i.raw);
            let checked = if after_void {
                before
            } else {
                allowable && !i.sensitive && !v.declined.contains(&i.raw)
            };
            ListItem {
                raw: i.raw.clone(),
                line: i.line.clone(),
                group: if allowable {
                    group(i.group)
                } else {
                    Group::CantBeAllowed
                },
                allowable,
                sensitive: i.sensitive,
                reason: match i.state {
                    ItemState::Asked => None,
                    ItemState::Never => Some(REASON_NEVER.to_string()),
                    ItemState::Overlap => Some(REASON_OVERLAP.to_string()),
                },
                checked,
                confirmed: false,
                new: false,
                before: before && has_switch(&i.raw),
                asked: false,
                kept: i.kept,
                stream: stream(i),
            }
        })
        .collect();
    // An app whose OK is for one run can have nothing remembered for it, so it is not offered.
    let keyboard = (id == crate::keyboard_actions::MODULE
        && v.one_run.is_none()
        && matches!(
            reg.keyboard_state(id),
            hideout_registry::keyboard::KeyboardState::NotAsked
                | hideout_registry::keyboard::KeyboardState::Changed { .. }
        ))
    .then_some(KeyboardChoice {
        on: false,
        expanded: false,
    });
    let keep = keep_choice(&v);
    // A kept grant whose update asked for more: only what was never answered is New.
    let more =
        reason.is_none() && v.void.is_none() && v.bound.is_some() && !asked_pending(&v).is_empty();
    // A one-run app that asks again at a start did not change: no "changed" reason for it.
    let reason = reason
        .or(v.void.filter(|_| !v.asks_again).map(|_| Reason::Void))
        .or(kept.then_some(Reason::Kept))
        .or(more.then_some(Reason::More));
    let mut items = items;
    if reason == Some(Reason::More) {
        for i in items.iter_mut() {
            i.new = i.allowable && v.pending.contains(&i.raw);
        }
    }
    items.sort_by_key(|i| (i.group, i.raw.clone()));
    // #1529: what the dialog may promise, from the setting, what is allowed now and how the
    // app runs now.
    let reach = reach_of(reg.hub.appcontainer(), running_as(home, id), &v);
    Ok(PermDialog {
        id: id.into(),
        name: v.listing.name.clone(),
        code: v.listing.code().to_string(),
        path: v.listing.exe_path.clone(),
        args: v.listing.run_args.clone(),
        one_run: v.one_run,
        items,
        reason,
        keyboard,
        keep,
        removed: Vec::new(),
        same_place: v.same_place,
        view: Default::default(),
        reach,
        error: None,
    })
}

fn granted_raws(v: &View) -> Vec<String> {
    v.granted.iter().map(|i| i.raw.clone()).collect()
}

/// How far the choices of a dialog reach. `contains`: the containment setting. `runs`: how the
/// app runs now.
fn reach_of(contains: bool, runs: RunMode, v: &View) -> Reach {
    let granted = granted_raws(v);
    Reach {
        held: Held::of(contains, &granted).as_run(runs),
        online: granted.iter().any(|g| {
            g == "net" || g.starts_with("net.") || g.starts_with("ai.ask:") || g == "image.generate"
        }),
    }
}

/// Whether the OK carries to new builds now: a key (or an older folder choice) is set, and the
/// binding still holds.
fn keep_is_on(v: &View) -> bool {
    v.bound
        .as_ref()
        .is_some_and(|b| (b.follow.is_some() || b.keyed.is_some()) && !b.void)
        && v.void.is_none()
}

/// Why this app's OK does not carry to new builds, or `None` when it does.
fn keep_cause(v: &View) -> Option<KeepCause> {
    use hideout_registry::sync_root::SyncAnswer;
    if !hideout_registry::permission::on_local_fixed_drive(&v.listing.exe_path) {
        return Some(KeepCause::Drive);
    }
    match v.folder_sync {
        SyncAnswer::Synced => Some(KeepCause::Synced),
        SyncAnswer::Unknown => Some(KeepCause::SyncUnknown),
        SyncAnswer::Local if v.open_to_others => Some(KeepCause::OpenToOthers),
        SyncAnswer::Local => None,
    }
}

/// Why a kept OK went void (or is about to): where the app runs now against where it was
/// allowed, then its arguments, else the folder. `None` when nothing was kept or it is not void.
fn void_cause(v: &View) -> Option<VoidCause> {
    let b = v
        .bound
        .as_ref()
        .filter(|b| (b.follow.is_some() || b.keyed.is_some()) && (b.void || v.void.is_some()))?;
    let moved = !b.exe_path.is_empty()
        && (v.listing.exe_path.is_empty()
            || !hideout_registry::keyboard::same_path(&b.exe_path, &v.listing.exe_path)
            || !Path::new(&v.listing.exe_path).exists());
    Some(if moved {
        VoidCause::Moved
    } else if b.run_args != v.listing.run_args {
        VoidCause::Arguments
    } else {
        VoidCause::Folder
    })
}

/// What the dialog says about new builds: whether the Allow will carry to them, and why not when
/// it won't; only for an adopted app with a path (not a one-run app, #1452).
fn keep_choice(v: &View) -> Option<Keep> {
    if !v.adopted || v.listing.exe_path.is_empty() || v.one_run.is_some() {
        return None;
    }
    let mut keep = match keep_cause(v) {
        Some(why) => Keep::refused(why),
        None => Keep::offered(),
    };
    keep.void = void_cause(v);
    Some(keep)
}

/// The app file changed under "Keep my OK" (#1465): what carried over still runs, and Sensitive
/// items wait for the OK again. The newest kept step is the folder's, and a Sensitive item waits.
pub fn kept_changed(v: &View) -> bool {
    v.void.is_none()
        && v.bound.as_ref().is_some_and(|b| {
            !b.void
                && b.follow.is_some()
                && b.attested
                    .last()
                    .is_some_and(|a| a.by == hideout_registry::permission::FOLLOW_ATTESTED_BY)
        })
        && asked_pending(v)
            .iter()
            .any(|i| hideout_registry::permission::held_on_change(&i.raw))
}

/// The Permissions section of one module, or `None` when it has nothing to say. `contains`: the
/// containment setting, which decides the rows marked not limited (#1529); a caller that knows
/// how the app runs now adds that ([`Held::as_run`]).
pub fn section_for(id: &str, v: &View, contains: bool) -> Option<Section> {
    let name = v.listing.name.clone();
    let mut items: Vec<SectionItem> = v
        .granted
        .iter()
        .map(|i| SectionItem {
            raw: i.raw.clone(),
            line: i.line.clone(),
            group: group(i.group),
            word: if has_switch(&i.raw) {
                ItemWord::Allowed
            } else {
                ItemWord::NoSwitch
            },
            stream: stream(i),
        })
        .collect();
    let mut can_change = v.void.is_some();

    for i in &v.listing.items {
        let allowable = i.state == ItemState::Asked;
        let waits = v.pending.contains(&i.raw);
        // Nothing for the dialog to do with a saved answer where nothing is switched (#1534).
        can_change |= allowable && (waits || has_switch(&i.raw));
        items.push(SectionItem {
            raw: i.raw.clone(),
            line: i.line.clone(),
            group: if allowable {
                group(i.group)
            } else {
                Group::CantBeAllowed
            },
            word: if !allowable {
                ItemWord::CantBeAllowed
            } else if waits {
                ItemWord::Waits
            } else if has_switch(&i.raw) {
                ItemWord::Off
            } else {
                ItemWord::NoSwitch
            },
            stream: stream(i),
        });
    }
    if items.is_empty() {
        return None;
    }
    items.sort_by_key(|i| (i.group, i.raw.clone()));
    let allowed_on = v.bound.as_ref().filter(|b| !b.void).map(|b| {
        let when = date_words(&b.at);
        if b.by == "cli" {
            format!("Allowed from the command line on {when}")
        } else {
            format!("Allowed in Hideout on {when}")
        }
    });
    let note = hideout_shell::permission_dialog::status_note(&name, &items);
    let waiting = asked_pending(v).len();
    // Oldest first; the page shows the last few and folds the rest under "and N earlier".
    let history = v
        .bound
        .as_ref()
        .map(|b| {
            let last = b.attested.len().saturating_sub(1);
            b.attested
                .iter()
                .enumerate()
                .map(|(n, a)| {
                    let grew = if n == last { waiting } else { 0 };
                    if a.by == hideout_registry::permission::FOLLOW_ATTESTED_BY {
                        return keep_history(&time_words(&a.at), grew);
                    }
                    if a.by == hideout_registry::dev_folder::DEV_ATTESTED_BY
                        || a.by == hideout_registry::permission::IDENTITY_ATTESTED_BY
                    {
                        use hideout_supervisor::words::{new_build_line, NewBuild};
                        // TODO(S2): with the diff, `AsksMore(new_only)` when the build grew.
                        let what = if grew > 0 {
                            NewBuild::KeptWaiting(grew)
                        } else {
                            NewBuild::Kept
                        };
                        return new_build_line(&time_words(&a.at), what);
                    }
                    let mut line = format!(
                        "Updated to {} on {}. Your OK stayed",
                        a.version,
                        date_words(&a.at)
                    );
                    if n == last && waiting > 0 {
                        line.push_str(&format!(
                            "; {waiting} new thing{} wait{} for it",
                            if waiting == 1 { "" } else { "s" },
                            if waiting == 1 { "s" } else { "" }
                        ));
                    }
                    line.push('.');
                    line
                })
                .collect()
        })
        .unwrap_or_default();
    // A kept binding that went void says when and why (and that the choice is now off).
    // Only once the void is saved (then `at` is the time it went void); moved or changed comes
    // from where the app runs now against where it was allowed, never from `binding_void`.
    let kept_void = v
        .bound
        .as_ref()
        .filter(|b| (b.follow.is_some() || b.keyed.is_some()) && b.void)
        .and_then(|b| void_cause(v).map(|c| keep_void_line(c, &time_words(&b.at))));
    let keep = keep_row(&name, v);
    Some(Section {
        id: id.into(),
        name,
        items,
        allowed_on,
        history,
        kept_void,
        keep,
        can_change,
        note,
        held: Held::of(contains, &granted_raws(v)),
    })
}

/// The app has an OK to keep: something is allowed, or it asks for nothing and was allowed.
fn has_ok(v: &View) -> bool {
    !v.granted.is_empty() || (v.listing.items.is_empty() && v.bound.is_some())
}

/// Whether the choice can be turned on for this fresh view: the OK is live (not void, grants
/// stay), the app is an adopted one on this PC's own drive.
fn keep_can_turn_on(v: &View) -> bool {
    v.adopted
        && v.one_run.is_none()
        && v.void.is_none()
        && has_ok(v)
        && v.bound
            .as_ref()
            .is_some_and(|b| !b.void && b.by == hideout_registry::permission::FOLLOW_SET_BY)
        && keep_cause(v).is_none()
}

/// The Permissions section's row for the choice; `None` for a module with no app path.
fn keep_row(name: &str, v: &View) -> Option<KeepRow> {
    if !v.adopted || v.listing.exe_path.is_empty() || v.one_run.is_some() {
        return None;
    }
    let path = &v.listing.exe_path;
    let state = if keep_is_on(v) {
        let b = v.bound.as_ref();
        match keep_cause(v) {
            // Only the identity key waits on who else can change the folder.
            Some(KeepCause::OpenToOthers) if b.is_some_and(|b| b.keyed.is_none()) => {
                KeepState::OnFolder
            }
            Some(why) => KeepState::OnHeld(why),
            None if b.is_some_and(|b| b.keyed.is_some()) => KeepState::On,
            None => KeepState::OnFolder,
        }
    } else if !has_ok(v) || v.bound.is_none() || v.void.is_some() {
        KeepState::Unavailable(keep_allow_first(name))
    } else if let Some(why) = keep_cause(v) {
        KeepState::Blocked(why)
    } else if !keep_can_turn_on(v) {
        // Allowed outside the window: only a new Allow in the window can keep it.
        KeepState::Unavailable(hideout_shell::permission_dialog::keep_press_change().into())
    } else {
        KeepState::Off
    };
    Some(KeepRow {
        state,
        name: name.into(),
        file: file_of(path),
        folder: folder_of(path),
    })
}

/// The pending items that can be allowed, in the dialog's order (group, then raw).
fn asked_pending(v: &View) -> Vec<&hideout_registry::permission::Item> {
    let mut items: Vec<_> = v
        .listing
        .items
        .iter()
        .filter(|i| i.state == ItemState::Asked && v.pending.contains(&i.raw))
        .collect();
    items.sort_by_key(|i| (group(i.group), i.raw.clone()));
    items
}

/// The app's list can be allowed and has no box at all (#1534).
fn nothing_to_switch(v: &View) -> bool {
    let mut asked = v
        .listing
        .items
        .iter()
        .filter(|i| i.state == ItemState::Asked)
        .peekable();
    asked.peek().is_some() && asked.all(|i| !has_switch(&i.raw))
}

/// Whether the newest program change the grant kept was a dev-folder rebuild (rebuild R6): the
/// header then speaks of the new build, not of an update.
fn dev_build(v: &View) -> bool {
    v.bound
        .as_ref()
        .and_then(|b| b.attested.last())
        .is_some_and(|a| a.by == hideout_registry::dev_folder::DEV_ATTESTED_BY)
}

/// Which header line a module gets, if any. `enabled`: the module is on in the hub's settings.
pub fn header_kind(v: &View, enabled: bool, cli_seen: bool) -> Option<HeaderKind> {
    if v.asks_again {
        // A one-run app whose OK a start used up (#1452): the ordinary ask, nothing changed.
        Some(HeaderKind::Ask)
    } else if v.void.is_some() {
        Some(HeaderKind::Changed)
    } else if v.bound.is_none() && v.adopted && !v.pending.is_empty() {
        // Slice 2 (allow means on): an Off adopted app asks too, because Allow turns it on.
        Some(HeaderKind::Ask)
    } else if v.bound.is_some() && enabled && kept_changed(v) {
        Some(HeaderKind::ChangedKept)
    } else if v.bound.is_some() && enabled && !asked_pending(v).is_empty() {
        Some(if dev_build(v) {
            HeaderKind::MoreBuild
        } else {
            HeaderKind::More
        })
    } else if v.bound.as_ref().is_some_and(|b| b.by == "cli") && !cli_seen {
        Some(HeaderKind::Cli)
    } else {
        None
    }
}

/// Whether Turn on must go through the dialog first.
pub fn needs_ok(home: &Path, id: &str) -> bool {
    Registry::open_from_env(home)
        .ok()
        .and_then(|r| r.permission_view(id).ok())
        .is_some_and(|v| !v.pending.is_empty() || v.void.is_some())
}

/// The facts of app `id` whose change is the event that reads its permissions again: its
/// state, and what is known of an earlier copy (#1534).
pub fn read_again_on(id: &str) -> [String; 2] {
    ["state", "earlier"].map(|k| format!("module.{id}.{k}"))
}

/// Whether the app is allowed its saved secrets and a connection it has is still refused them.
fn secrets_not_yet(hub: &Hub, id: &str) -> bool {
    hub.read(|r| r.secrets_access(id)) == Some(SecretsAccess::NotYet)
}

/// Whether a copy that runs inside Windows' limits is allowed what only a start outside them
/// gives (any network, your files): it gets that when it starts again (#1570).
pub(crate) fn waits_for_restart(runs: RunMode, granted: &[String]) -> bool {
    runs == RunMode::Contained && matches!(plan_for(granted), Plan::Outside(_))
}

/// The line for a copy that [`waits_for_restart`], by what its Apps-page row offers: the
/// steps to start it again where the row has Turn off, else that it is starting again (an
/// update's swap, a planned restart). `None` in any other state, where neither is so.
fn access_line(hub: &Hub, id: &str) -> Option<fn(Option<&str>) -> String> {
    use hideout_supervisor::words;
    let fact = |key: &str| hub.read(|r| r.fact(&format!("module.{id}.{key}")).cloned());
    let state = fact("state");
    let state = state.as_ref().and_then(|v| v.as_str());
    let counted = fact("restart").is_some_and(|v| !v.is_null());
    match state {
        _ if offers_turn_off(state, counted) => Some(words::allowed_access_later),
        Some("updating" | "restarting") => Some(words::allowed_access_restarting),
        _ => None,
    }
}

/// Whether `note` is one of the lines about what a running app gets later (#1561, #1570),
/// whatever name it uses: the only notes that are written again as things change.
fn is_later_line(note: &str) -> bool {
    use hideout_supervisor::words;
    [
        words::allowed_secrets_later,
        words::allowed_secrets_with_update,
        words::allowed_access_later,
        words::allowed_access_restarting,
    ]
    .iter()
    .any(|line| {
        let shape = line(Some("\u{0}"));
        shape
            .split_once('\u{0}')
            .is_some_and(|(head, tail)| note.starts_with(head) && note.ends_with(tail))
    })
}

/// What the page keeps for one module with something to show.
#[derive(Clone)]
struct Entry {
    id: String,
    view: View,
    enabled: bool,
    note: Option<String>,
    /// The containment setting as read with the view (#1529).
    contains: bool,
    /// How the app ran when the view was read (#1534).
    runs: RunMode,
}

/// The dialog, header lines and Permissions sections of the Modules page.
pub struct PermUi {
    home: std::path::PathBuf,
    hub: Hub,
    entries: Vec<Entry>,
    pub dialog: Option<PermDialog>,
    opener: Option<Opener>,
    opener_id: Option<egui::Id>,
    drawn: bool,
    /// Header lines the user answered with Not now / OK, until the next hub start.
    hidden: Vec<(String, HeaderKind, String)>,
    seen: Vec<Option<serde_json::Value>>,
    /// CLI grant requests waiting for the user (#1183).
    queue: crate::grant_queue::GrantQueue,
    /// The small confirm of Turn on for "Keep my OK after updates in this folder".
    pub keep_confirm: Option<KeepConfirm>,
    keep_drawn: bool,
    /// The first-run review: one dialog, a section per app (UX cut 3).
    pub first_run: Option<FirstRun>,
    first_run_drawn: bool,
    /// The dialog for a program outside Hideout that asks for more than it may have (S1).
    pub tool: Option<ToolDialog>,
    tool_drawn: bool,
    /// The programs outside Hideout the user allowed, at the bottom of the page (#1470).
    pub(crate) tools: hideout_shell::tool_list::ToolList,
    /// The listed program files that were looked for and are not there, as last found.
    tool_files_missing: Vec<String>,
    /// The list was read again: the files are looked for again at the next draw.
    tool_files_stale: bool,
    /// The one worker that looks for the files, while it runs.
    tool_files_look: Option<std::sync::mpsc::Receiver<Vec<String>>>,
    /// The first-run header the user answered Not now, by (app, list code), until a list changes.
    first_hidden: Vec<(String, String)>,
    /// What the hub can see of standalone copies (FR5); none in tests that do not need it.
    standalone: Option<std::sync::Arc<dyn crate::handover::Standalone>>,
    /// Which apps safe mode holds (#1517); none without a supervisor.
    held: Option<HeldLookup>,
    /// How an app's update waits (#1561); none without a supervisor.
    updates: Option<UpdateLookup>,
    /// The note after a hand-over that did not happen, with Start again.
    pub(crate) retry: Option<String>,
    /// The app whose standalone copy is being closed, and the worker's answer when it comes.
    handing: Vec<(String, std::sync::mpsc::Receiver<Handed>)>,
    /// The window's context, to ask for a redraw when the worker is done.
    ctx: Option<egui::Context>,
    /// One note per app whose copy stayed (two apps can each have one).
    pub(crate) handover_notes: Vec<hideout_shell::handover::Note>,
    /// The notification of a copy that stayed while the window is hidden; none in tests that
    /// do not need it.
    stay_toast: Option<(Hidden, Toaster)>,
    /// Apps whose notification's Start again was pressed (put from the notification's thread).
    toast_again: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

/// What a hand-over worker found. `started` is the app's start, done on the worker itself when
/// the page gave it a way to (so it happens even when the Apps page is not on screen).
#[derive(Debug)]
pub struct Handed {
    pub went: bool,
    /// The copy stays and this hub, running as administrator, can't close it (see
    /// [`crate::handover::Standalone::cannot_close`]).
    pub cannot_close: bool,
    pub started: Option<Result<(), String>>,
}

/// Whether the hub window is hidden now.
pub type Hidden = Box<dyn Fn() -> bool + Send>;

/// Shows a notification ([`hideout_shell::notify::toast`]'s arguments; tests record them).
pub type Toaster = Box<
    dyn Fn(String, String, Vec<(String, String)>, String, hideout_shell::notify::OnClick) + Send,
>;

/// The notification's argument for its **Start again** button, before the app's id.
const TOAST_AGAIN: &str = "start-again:";

/// Starts one app from any thread (the supervisor's Turn on).
pub type Starter = std::sync::Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// Whether safe mode holds an app (#1517): asked when a dialog is built, which can be before
/// the app has any fact (it was added a moment ago).
pub type HeldLookup = std::sync::Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// How an app's update waits to be swapped in (#1561): the supervisor's answer.
pub type UpdateLookup = std::sync::Arc<dyn Fn(&str) -> Option<Staged> + Send + Sync>;

impl PermUi {
    pub fn new(home: &Path, hub: Hub) -> PermUi {
        let mut p = PermUi {
            home: home.to_path_buf(),
            hub,
            entries: Vec::new(),
            dialog: None,
            opener: None,
            opener_id: None,
            drawn: false,
            hidden: Vec::new(),
            seen: Vec::new(),
            queue: crate::grant_queue::GrantQueue::default(),
            keep_confirm: None,
            keep_drawn: false,
            first_run: None,
            first_run_drawn: false,
            tool: None,
            tool_drawn: false,
            tools: Default::default(),
            tool_files_missing: Vec::new(),
            tool_files_stale: false,
            tool_files_look: None,
            first_hidden: Vec::new(),
            standalone: None,
            held: None,
            updates: None,
            handover_notes: Vec::new(),
            retry: None,
            handing: Vec::new(),
            ctx: None,
            stay_toast: None,
            toast_again: Default::default(),
        };
        p.refresh();
        p.reload_tools();
        p
    }

    /// Lets the dialog offer to close a standalone copy of an app (first-run FR5).
    pub fn with_standalone(mut self, s: std::sync::Arc<dyn crate::handover::Standalone>) -> PermUi {
        self.standalone = Some(s);
        self
    }

    /// Says a copy that stayed as a notification too, while `hidden` answers true.
    pub fn with_stay_toast(mut self, hidden: Hidden, toast: Toaster) -> PermUi {
        self.stay_toast = Some((hidden, toast));
        self
    }

    /// The window's context, so a worker or a notification's press can wake a hub whose page
    /// was never drawn (a start in the tray).
    pub(crate) fn wake_with(&mut self, ctx: &egui::Context) {
        if self.ctx.is_none() {
            self.ctx = Some(ctx.clone());
        }
    }

    /// The notification for `id`'s note, only while the window is hidden: the app's name, the
    /// note's line and Start again, which does what the note's button does.
    pub(crate) fn toast_stayed(&self, id: &str) {
        let Some((hidden, toast)) = &self.stay_toast else {
            return;
        };
        let Some(note) = self.handover_notes.iter().find(|n| n.id == id) else {
            return;
        };
        if self.held(id) || !hidden() {
            return;
        }
        let (again, ctx) = (self.toast_again.clone(), self.ctx.clone());
        toast(
            note.name.clone().unwrap_or_else(|| "Hideout".into()),
            note.line(),
            vec![(
                hideout_shell::handover::START_AGAIN.into(),
                format!("{TOAST_AGAIN}{id}"),
            )],
            "open".into(),
            std::sync::Arc::new(move |arg: &str| match arg.strip_prefix(TOAST_AGAIN) {
                Some(id) => {
                    again.lock().unwrap().push(id.to_string());
                    if let Some(c) = &ctx {
                        hideout_shell::wake_for_background(c);
                    }
                }
                None if arg == "open" => hideout_shell::open_module(crate::modules_page::ID),
                None => {}
            }),
        );
    }

    /// Lets the dialog know which apps safe mode holds (#1517).
    pub fn with_held(mut self, held: HeldLookup) -> PermUi {
        self.held = Some(held);
        self
    }

    fn held(&self, id: &str) -> bool {
        self.held.as_ref().is_some_and(|h| h(id))
    }

    /// Lets the page know which apps an update is about to restart (#1561).
    pub fn with_updates(mut self, updates: UpdateLookup) -> PermUi {
        self.updates = Some(updates);
        self
    }

    fn staged(&self, id: &str) -> Option<Staged> {
        self.updates.as_ref().and_then(|u| u(id))
    }

    /// Whether a verified standalone copy of `id` is open now (an unsure case is not one).
    pub(crate) fn copy_open(&self, id: &str) -> bool {
        self.standalone
            .as_ref()
            .is_some_and(|s| s.seen(id) == crate::handover::Seen::Standalone)
    }

    /// Whether anything holds the app's own name now: a verified copy, or one that does not
    /// check out. A start beside either would not run, so it goes through the hand-over, which
    /// asks only a verified copy.
    pub(crate) fn name_taken(&self, id: &str) -> bool {
        self.standalone
            .as_ref()
            .is_some_and(|s| s.seen(id) != crate::handover::Seen::No)
    }

    /// See [`crate::handover::Standalone::cannot_close`]; false with no standalone support.
    fn cannot_close(&self, id: &str) -> bool {
        self.standalone.as_ref().is_some_and(|s| s.cannot_close(id))
    }

    /// Starts closing the standalone copy of `id` on a worker (the wait can take seconds, so the
    /// window never blocks on it). True: a hand-over is under way (or already was) and the page
    /// starts the app only when [`PermUi::finished_hand_over`] says yes. False: nothing to hand
    /// over to (no standalone support here), so the app starts at once.
    pub fn start_hand_over(&mut self, id: &str, starter: Option<Starter>) -> bool {
        self.start_worker(id, starter, |s, app| crate::handover::hand_over(s, app))
    }

    /// Allow without a promised hand-over: looks once more, on a worker, for a copy that opened
    /// after the dialog. Same contract as [`PermUi::start_hand_over`]: the page starts the app
    /// only when [`PermUi::finished_hand_over`] says yes (no copy now); a copy, or one that cannot be
    /// verified (`Unsure`, as `hand_over` reads it), gives the note.
    /// Nothing is ever closed by this.
    pub fn start_late_check(&mut self, id: &str, starter: Option<Starter>) -> bool {
        self.start_worker(id, starter, |s, app| {
            s.seen(app) == crate::handover::Seen::No
        })
    }

    fn start_worker(
        &mut self,
        id: &str,
        starter: Option<Starter>,
        work: impl FnOnce(&dyn crate::handover::Standalone, &str) -> bool + Send + 'static,
    ) -> bool {
        let Some(s) = self.standalone.clone() else {
            return false;
        };
        // One slot per app: a second app's Allow never waits behind (or is dropped by) the first.
        if self.handing_over(id) {
            return true;
        }
        self.handover_notes.retain(|n| n.id != id);
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.ctx.clone();
        let app = id.to_string();
        let spawned = std::thread::Builder::new()
            .name("hand-over-ui".into())
            .spawn(move || {
                let went = work(s.as_ref(), &app);
                let started = if went { starter.map(|f| f(&app)) } else { None };
                let cannot_close = !went && s.cannot_close(&app);
                let _ = tx.send(Handed {
                    went,
                    cannot_close,
                    started,
                });
                // The hub runs a frame at once, even with its window hidden in the tray, so
                // `background` settles the result (an event, no timer).
                if let Some(c) = ctx {
                    hideout_shell::wake_for_background(&c);
                }
            })
            .is_ok();
        if spawned {
            self.handing.push((id.to_string(), rx));
        } else {
            self.stays(id, false);
        }
        true
    }

    /// Whether `id`'s standalone copy is still being closed or looked for: its row offers no
    /// Turn on meanwhile.
    pub(crate) fn handing_over(&self, id: &str) -> bool {
        self.handing.iter().any(|(h, _)| h == id)
    }

    /// The copy stays: a note with Start again, nothing started.
    pub(crate) fn stays(&mut self, id: &str, cannot_close: bool) {
        let name = self.name_of(id);
        let why = if cannot_close {
            " (this hub runs as administrator, the copy doesn't)"
        } else {
            ""
        };
        log::warn!("hand-over: {id}: the standalone copy stays open{why}; not starting");
        self.handover_notes.retain(|n| n.id != id);
        self.handover_notes.push(hideout_shell::handover::Note {
            id: id.to_string(),
            name,
            cannot_close,
        });
    }

    /// A finished hand-over, once: the app's id and what the worker found. `wait` blocks for the
    /// oldest worker (tests); the page passes false and takes whatever is done. Call it until it
    /// answers `None`: every app that was allowed gets its turn.
    pub fn finished_hand_over(&mut self, wait: bool) -> Option<(String, Handed)> {
        use std::sync::mpsc::TryRecvError;
        let gone = || Handed {
            went: false,
            cannot_close: false,
            started: None,
        };
        let (id, handed) = if wait {
            if self.handing.is_empty() {
                return None;
            }
            let (id, rx) = self.handing.remove(0);
            (id, rx.recv().unwrap_or_else(|_| gone()))
        } else {
            let mut found = None;
            for (i, (_, rx)) in self.handing.iter().enumerate() {
                match rx.try_recv() {
                    Ok(v) => {
                        found = Some((i, v));
                        break;
                    }
                    Err(TryRecvError::Disconnected) => {
                        found = Some((i, gone()));
                        break;
                    }
                    Err(TryRecvError::Empty) => {}
                }
            }
            let (i, v) = found?;
            (self.handing.remove(i).0, v)
        };
        if !handed.went {
            self.stays(&id, handed.cannot_close);
        }
        Some((id, handed))
    }

    /// The app whose Start again was pressed, once: the note's, or a notification's while
    /// its note still stands (an old notification starts nothing the user already settled).
    pub fn take_retry(&mut self) -> Option<String> {
        if let Some(id) = self.retry.take() {
            return Some(id);
        }
        loop {
            let id = self.toast_again.lock().unwrap().pop()?;
            if self.handover_notes.iter().any(|n| n.id == id) {
                self.handover_notes.retain(|n| n.id != id);
                return Some(id);
            }
        }
    }

    /// Uses the hub's shared CLI grant queue.
    pub fn with_queue(mut self, queue: crate::grant_queue::GrantQueue) -> PermUi {
        self.queue = queue;
        self
    }

    /// Opens the dialog for a queued CLI grant (only from the user's click). It opens checked
    /// as the normal dialog would be, whatever the command named; an item the command named
    /// that is left unchecked (turned off before, or sensitive) is marked "Asked by a
    /// command". Allow then records exactly what the dialog shows. A list that changed since
    /// the command drops the request and opens the normal dialog with the reason.
    pub fn open_queued(&mut self, id: &str) {
        let Some(q) = self.queue.get(&self.home, id) else {
            return self.open(id, Opener::Change);
        };
        self.open_with(id, Opener::Change, None, None);
        let Some(d) = self.dialog.as_mut().filter(|d| d.id == id) else {
            return;
        };
        if d.code != q.code {
            self.queue.clear(&self.home, id);
            self.open_with(id, Opener::Change, Some(Reason::ListChanged), None);
            return;
        }
        for i in d.items.iter_mut() {
            i.asked = i.switchable() && !i.checked && q.items.contains(&i.raw);
        }
    }

    /// The module ids with a CLI grant waiting.
    #[cfg(test)]
    pub fn queued(&self) -> Vec<String> {
        self.queue
            .for_home(&self.home)
            .into_iter()
            .map(|q| q.id)
            .collect()
    }

    /// Whether one of the dialogs the user answers is open.
    pub(crate) fn dialog_open(&self) -> bool {
        self.dialog.is_some() || self.first_run.is_some() || self.tool.is_some()
    }

    /// The apps whose permissions the page holds differently from what is saved now
    /// (HUB-UI-001). A registry or app file that can't be read says nothing, so it is never a
    /// difference.
    pub(crate) fn differing(&self) -> Vec<String> {
        fn grants(v: &View) -> (Vec<String>, &[String], &[String], bool) {
            (granted_raws(v), &v.pending, &v.declined, v.void.is_some())
        }
        let Ok(reg) = Registry::open_from_env(&self.home) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for id in reg.inventory.modules.keys() {
            let Ok(view) = reg.permission_view(id) else {
                continue;
            };
            let saved =
                (!view.granted.is_empty() || !view.listing.items.is_empty() || view.void.is_some())
                    .then(|| grants(&view));
            let page = self.entries.iter().find(|e| &e.id == id);
            if page.map(|e| grants(&e.view)) != saved {
                out.push(id.clone());
            }
        }
        // An app the page still shows that is no longer saved at all.
        out.extend(
            self.entries
                .iter()
                .filter(|e| !reg.inventory.modules.contains_key(&e.id))
                .map(|e| e.id.clone()),
        );
        out
    }

    /// Reads every module's permissions from the registry again (on a change of the inventory
    /// and after each action; never per frame).
    pub fn refresh(&mut self) {
        // The Access page shows the same permissions: it re-reads too.
        crate::access_page::perms_read();
        let Ok(reg) = Registry::open_from_env(&self.home) else {
            self.entries.clear();
            return;
        };
        // A line about what an app gets later is not carried over: it is written again below.
        let notes: Vec<(String, Option<String>)> = self
            .entries
            .iter()
            .map(|e| {
                let note = e.note.clone().filter(|n| !is_later_line(n));
                (e.id.clone(), note)
            })
            .collect();
        self.entries = reg
            .inventory
            .modules
            .keys()
            .filter_map(|id| {
                let Ok(view) = reg.permission_view(id) else {
                    // A busy app file says nothing about what is saved: the last entry stays,
                    // as long as what it shows of the record is what is saved now (#1644).
                    if !reg.app_file_unreadable(id) {
                        return None;
                    }
                    let m = &reg.inventory.modules[id];
                    let e = self.entries.iter().find(|e| &e.id == id)?;
                    let run = || m.one_run.as_ref().map(|r| r.as_bound());
                    let same = e.view.granted.len() == m.granted.len()
                        && e.view.granted.iter().all(|i| m.granted.contains(&i.raw))
                        && e.view.pending == m.pending_permissions
                        && e.view.declined == m.declined_permissions
                        && e.view.bound == m.bound.clone().or_else(run);
                    return same.then(|| Entry {
                        enabled: reg.hub.enabled(id),
                        contains: reg.hub.appcontainer(),
                        runs: running_as(&self.home, id),
                        note: e.note.clone().filter(|n| !is_later_line(n)),
                        ..e.clone()
                    });
                };
                let any = !view.granted.is_empty()
                    || !view.listing.items.is_empty()
                    || view.void.is_some();
                any.then(|| Entry {
                    id: id.clone(),
                    enabled: reg.hub.enabled(id),
                    contains: reg.hub.appcontainer(),
                    runs: running_as(&self.home, id),
                    note: notes
                        .iter()
                        .find(|(n, _)| n == id)
                        .and_then(|(_, n)| n.clone()),
                    view,
                })
            })
            .collect();
        // That line is written again as things stand now (#1561).
        let ids: Vec<String> = self.entries.iter().map(|e| e.id.clone()).collect();
        for id in ids {
            self.note_later(&id, false);
        }
    }

    /// Says when a running copy gets what an Allow gave it, only on an entry with no other
    /// line. Any network or your files under a contained copy: at its next start (#1570,
    /// worded by [`access_line`]), which covers saved secrets too. Else saved secrets (#1561),
    /// only where the router says a copy that connected before the Allow doesn't get them
    /// yet: with its update when a swap restarts it, by itself or on the **Review** that
    /// `review` says this Allow was; else at its next start.
    fn note_later(&mut self, id: &str, review: bool) {
        use hideout_supervisor::words;
        let with_update = match self.staged(id) {
            Some(Staged::OnItsOwn) => true,
            Some(Staged::OnReview) => review,
            None => false,
        };
        let restart = self.entries.iter().any(|e| {
            let granted: Vec<String> = e.view.granted.iter().map(|i| i.raw.clone()).collect();
            e.id == id && e.enabled && waits_for_restart(e.runs, &granted)
        });
        let access = restart.then(|| access_line(&self.hub, id)).flatten();
        if access.is_none() && !secrets_not_yet(&self.hub, id) {
            return;
        }
        let name = self.name_of(id);
        let Some(e) = self.entries.iter_mut().find(|e| e.id == id) else {
            return;
        };
        if e.note.as_ref().is_some_and(|n| !is_later_line(n)) {
            return;
        }
        let line = match access {
            Some(line) => line,
            None if with_update => words::allowed_secrets_with_update,
            None => words::allowed_secrets_later,
        };
        e.note = Some(line(name.as_deref()));
    }

    /// The name a line uses for `id` (#1561): the app file's, else the app list's. `None`:
    /// neither has one, and a line never shows the id.
    pub(crate) fn name_of(&self, id: &str) -> Option<String> {
        if let Some(name) = self.listed_name(id) {
            return Some(name.to_string());
        }
        let name = Registry::open_from_env(&self.home).ok()?.module_name(id);
        hideout_supervisor::words::app_name(id, &name).map(str::to_owned)
    }

    /// [`Self::name_of`] from what is already read: for what is drawn each frame.
    fn listed_name(&self, id: &str) -> Option<&str> {
        let e = self.entries.iter().find(|e| e.id == id)?;
        hideout_supervisor::words::app_name(id, &e.view.listing.name)
    }

    /// Whether the module still waits for the user's OK (pending items or a void binding).
    pub fn needs_ok(&self, id: &str) -> bool {
        needs_ok(&self.home, id)
    }

    /// Re-reads when a module's state fact changed (no timer).
    pub fn sync(&mut self, states: Vec<Option<serde_json::Value>>) {
        if self.seen != states {
            self.seen = states;
            self.refresh();
        }
    }

    /// Whether `id` is on and its file changed under "Keep my OK": Sensitive items wait (#1465).
    pub fn kept_changed(&self, id: &str) -> bool {
        self.entries
            .iter()
            .any(|e| e.id == id && e.enabled && kept_changed(&e.view))
    }

    /// Opens the dialog for `id` (only from the user's click).
    /// The opener the header line of `id` would use (More when it asks for more, Header when it
    /// waits for its first or a voided OK), else the Modules page's own Review...: Settings >
    /// Developer's Review... then has the same Allow as the Modules page for that app.
    pub fn review_opener(&self, id: &str) -> Opener {
        let kind = self
            .entries
            .iter()
            .find(|e| e.id == id)
            .and_then(|e| header_kind(&e.view, e.enabled, false));
        match kind {
            Some(HeaderKind::More | HeaderKind::MoreBuild | HeaderKind::ChangedKept) => {
                Opener::More
            }
            Some(_) => Opener::Header,
            None => Opener::Review,
        }
    }

    pub fn open(&mut self, id: &str, how: Opener) {
        self.open_with(id, how, None, None);
    }

    fn open_with(
        &mut self,
        id: &str,
        how: Opener,
        reason: Option<Reason>,
        prev: Option<&PermDialog>,
    ) {
        match build_dialog(&self.home, id, reason) {
            Ok(mut d) => {
                if let Some(p) = prev {
                    d.mark_changes(p);
                }
                let copy = how.then() == Then::TurnOn && self.copy_open(id);
                let cannot_close = copy && self.cannot_close(id);
                let starts = self.starts_at_enable(id);
                present_first_run(&mut d, how, copy, cannot_close, starts, self.held(id));
                let asked = d.items.iter().filter(|i| i.allowable).count();
                log::info!(
                    "permissions: {id}: dialog shown, list {}, {asked} asked, {} can't be allowed",
                    d.code,
                    d.items.len() - asked
                );
                self.dialog = Some(d);
                self.opener = Some(how);
                self.drawn = false;
            }
            Err(e) => {
                log::warn!("permissions: {id}: the dialog can't open ({e})");
                let name = self.name_of(id);
                let said = hideout_supervisor::words::permissions_unread(name.as_deref());
                self.note(id, said);
            }
        }
    }

    fn note(&mut self, id: &str, text: String) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.note = Some(text);
        }
    }

    /// The user's answer. Not now writes nothing. Allow records the grant for the list the
    /// dialog showed; on success the dialog closes and the page does what `then` says; a list
    /// that changed reopens the dialog with the new list and the reason on top, nothing allowed.
    pub fn answer(&mut self, a: PermAnswer) -> Option<Done> {
        let d = self.dialog.take()?;
        let handover = d.view.handover;
        let how = self.opener.take().unwrap_or(Opener::Change);
        let PermAnswer::Allow(Allowed {
            code,
            chosen,
            declined,
            keyboard,
            keep,
        }) = a
        else {
            return None;
        };
        // Whatever the dialog decides answers a command waiting for this module.
        self.queue.clear(&self.home, &d.id);
        // Only this path can set the choice; every Allow restates it (unchecked clears it).
        let r = hideout_supervisor::driver::grant_listed_dialog_in(
            &self.home, &self.hub, &d.id, &code, &chosen, &declined, keep,
        );
        match r {
            Ok(_) => {
                // A line left by an earlier turn-off no longer describes the app.
                if let Some(e) = self.entries.iter_mut().find(|e| e.id == d.id) {
                    e.note = None;
                }
                if d.keyboard.is_some() {
                    self.keyboard(&d.id, keyboard);
                }
                self.refresh();
                // Review... with no update waiting (Access > Change...) restarts nothing.
                self.note_later(&d.id, how.then() == Then::Review);
                Some(Done {
                    id: d.id,
                    code,
                    chosen,
                    declined,
                    then: how.then(),
                    handover,
                })
            }
            Err(e) if e.contains("list_changed") => {
                log::warn!(
                    "permissions: {}: not allowed: list changed (shown {code})",
                    d.id
                );
                self.open_with(&d.id, how, Some(Reason::ListChanged), Some(&d));
                None
            }
            Err(e) => {
                log::warn!("permissions: {}: allow failed ({e})", d.id);
                let mut d = d;
                d.error = Some(
                    if e.contains("lock") || e.contains("busy") {
                        BUSY
                    } else {
                        NOT_SAVED
                    }
                    .into(),
                );
                self.dialog = Some(d);
                self.opener = Some(how);
                None
            }
        }
    }

    /// The apps that wait for their first OK: adopted, never allowed, with something to allow.
    fn first_run_ids(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| {
                e.view.adopted
                    && e.view.bound.is_none()
                    && e.view.void.is_none()
                    && !e.view.pending.is_empty()
            })
            .map(|e| e.id.clone())
            .collect()
    }

    /// Whether the one first-run header shows: two or more apps wait and the user has not
    /// answered Not now for this very set of lists.
    fn first_run_shown(&self) -> bool {
        let ids = self.first_run_ids();
        ids.len() >= 2 && self.first_run_key(&ids) != self.first_hidden
    }

    fn first_run_key(&self, ids: &[String]) -> Vec<(String, String)> {
        ids.iter()
            .filter_map(|i| self.entries.iter().find(|e| &e.id == i))
            .map(|e| (e.id.clone(), e.view.listing.code().to_string()))
            .collect()
    }

    /// Whether turning the app on launches it (activation `enable`, the default), not only on
    /// demand. Unreadable manifest: true, as before.
    fn starts_at_enable(&self, id: &str) -> bool {
        Registry::open_from_env(&self.home)
            .ok()
            .and_then(|r| r.manifest(id))
            .is_none_or(|m| {
                m.activation_on.is_empty() || m.activation_on.iter().any(|a| a == "enable")
            })
    }

    /// Opens the first-run review (only from the user's click). Each section is the app's own
    /// dialog, checked exactly as the single dialog would check it.
    pub fn open_first_run(&mut self) {
        let ids = self.first_run_ids();
        let sections: Vec<PermDialog> = ids
            .iter()
            .filter_map(|id| build_dialog(&self.home, id, None).ok())
            .map(|mut d| {
                let copy = self.copy_open(&d.id);
                let cannot_close = copy && self.cannot_close(&d.id);
                let starts = self.starts_at_enable(&d.id);
                let held = self.held(&d.id);
                present_first_run(&mut d, Opener::Header, copy, cannot_close, starts, held);
                d
            })
            .collect();
        if sections.is_empty() {
            return;
        }
        log::info!(
            "permissions: first run: dialog shown for {} apps",
            sections.len()
        );
        self.first_run = Some(FirstRun {
            sections,
            error: None,
        });
        self.first_run_drawn = false;
    }

    /// The answer to the first-run review. Not now grants nothing. Allow records each section
    /// with that section's own list code and counted items, one by one; a section whose list
    /// changed is not granted and stays with the reason, the others are recorded and returned.
    pub fn answer_first_run(&mut self, a: FirstRunAnswer) -> Vec<Done> {
        let FirstRunAnswer::Allow(each) = a else {
            if let Some(f) = self.first_run.take() {
                let ids: Vec<String> = f.sections.iter().map(|d| d.id.clone()).collect();
                self.first_hidden = self.first_run_key(&ids);
            }
            return Vec::new();
        };
        let Some(mut f) = self.first_run.take() else {
            return Vec::new();
        };
        f.error = None;
        let mut done = Vec::new();
        let mut left: Vec<PermDialog> = Vec::new();
        for d in std::mem::take(&mut f.sections) {
            let Some((_, al)) = each.iter().find(|(i, _)| i == &d.id) else {
                left.push(d);
                continue;
            };
            let Allowed {
                code,
                chosen,
                declined,
                keyboard,
                keep,
            } = al.clone();
            self.queue.clear(&self.home, &d.id);
            let r = hideout_supervisor::driver::grant_listed_dialog_in(
                &self.home, &self.hub, &d.id, &code, &chosen, &declined, keep,
            );
            match r {
                Ok(_) => {
                    // A line left by an earlier turn-off no longer describes the app.
                    if let Some(e) = self.entries.iter_mut().find(|e| e.id == d.id) {
                        e.note = None;
                    }
                    if d.keyboard.is_some() {
                        self.keyboard(&d.id, keyboard);
                    }
                    done.push(Done {
                        id: d.id,
                        code,
                        chosen,
                        declined,
                        then: Then::TurnOn,
                        handover: d.view.handover,
                    });
                }
                Err(e) if e.contains("list_changed") => {
                    log::warn!(
                        "permissions: {}: not allowed: list changed (shown {code})",
                        d.id
                    );
                    match build_dialog(&self.home, &d.id, Some(Reason::ListChanged)) {
                        Ok(mut n) => {
                            n.mark_changes(&d);
                            left.push(n);
                        }
                        Err(_) => left.push(d),
                    }
                }
                Err(e) => {
                    log::warn!("permissions: {}: allow failed ({e})", d.id);
                    f.error = Some(
                        if e.contains("lock") || e.contains("busy") {
                            BUSY
                        } else {
                            NOT_SAVED
                        }
                        .into(),
                    );
                    left.push(d);
                }
            }
        }
        self.refresh();
        for d in &done {
            self.note_later(&d.id, false);
        }
        if !left.is_empty() {
            f.sections = left;
            self.first_run = Some(f);
            self.first_run_drawn = false;
        }
        done
    }

    /// The keyboard section: ticked is the #1155-B Allow for the same program; left off is its
    /// Not now, so the keyboard dialog does not follow.
    fn keyboard(&self, id: &str, on: bool) {
        let r = if on {
            crate::keyboard_actions::dialog_path(&self.home, id)
                .and_then(|p| crate::keyboard_actions::allow(&self.home, &self.hub, id, &p))
        } else {
            crate::keyboard_actions::decline(&self.home, id)
        };
        if let Err(e) = r {
            log::warn!("permissions: {id}: keyboard choice not saved ({e})");
        }
    }

    /// Opens the small confirm of Turn on for "Keep my OK after updates in this folder" (only
    /// from the user's click). It takes the list code as it is now, which covers the app's file.
    pub fn open_keep_confirm(&mut self, id: &str) {
        let Ok(reg) = Registry::open_from_env(&self.home) else {
            return;
        };
        let Ok(v) = reg.permission_view(id) else {
            return self.note(id, KEEP_NOT_SAVED.into());
        };
        // A rebuilt, never-checked app must not get the old OK bound to it by this switch.
        if !keep_can_turn_on(&v) {
            self.refresh();
            return self.note(id, keep_allow_first(&v.listing.name));
        }
        let path = v.listing.exe_path.clone();
        self.keep_confirm = Some(KeepConfirm {
            id: id.into(),
            name: v.listing.name.clone(),
            file: file_of(&path),
            folder: folder_of(&path),
            code: v.listing.code().to_string(),
            error: None,
        });
        self.keep_drawn = false;
    }

    /// The answer of the confirm. Keep my OK records the choice for the list the confirm took
    /// (the grants stay as they are); a list that changed meanwhile changes nothing and says so.
    pub fn answer_keep(&mut self, a: KeepAnswer) {
        let Some(mut k) = self.keep_confirm.take() else {
            return;
        };
        if a == KeepAnswer::Cancel {
            return;
        }
        // Looked at again: the app may have been rebuilt while the confirm was open.
        let fresh = Registry::open_from_env(&self.home)
            .ok()
            .and_then(|r| r.permission_view(&k.id).ok());
        if !fresh.as_ref().is_some_and(keep_can_turn_on) {
            self.refresh();
            self.note(&k.id, keep_allow_first(&k.name));
            return;
        }
        let r = hideout_supervisor::driver::keep_keyed_in(&self.home, &k.id, &k.code);
        match r {
            Ok(_) => self.refresh(),
            Err(e) if e.contains("list_changed") => {
                log::warn!("permissions: {}: keep not saved: list changed", k.id);
                self.refresh();
                self.note(&k.id, keep_changed_open(&k.name));
            }
            Err(e) => {
                log::warn!("permissions: {}: keep not saved ({e})", k.id);
                k.error = Some(KEEP_NOT_SAVED.into());
                self.keep_confirm = Some(k);
            }
        }
    }

    /// Turn off "Keep my OK after updates in this folder". Narrows, so it never asks.
    pub fn keep_off(&mut self, id: &str) {
        let r = hideout_supervisor::driver::stop_keeping_in(&self.home, id);
        self.refresh();
        let name = self.name_of(id);
        match r {
            Ok(_) => self.note(id, keep_off_note(name.as_deref())),
            Err(e) => {
                log::warn!("permissions: {id}: turning off keep not saved ({e})");
                self.note(id, KEEP_NOT_SAVED.into());
            }
        }
    }

    /// Turn off one allowed item: the router first, then the file. Never asks.
    pub fn turn_off(&mut self, id: &str, raw: &str) {
        self.narrow(id, Some(std::slice::from_ref(&raw.to_string())));
    }

    pub fn turn_all_off(&mut self, id: &str) {
        self.narrow(id, None);
    }

    /// Whether turning off `items` (everything, if none are named) takes from `id` a permission
    /// to open or offer a live stream that it holds now.
    fn takes_a_live_stream(&self, id: &str, items: Option<&[String]>) -> bool {
        let mut held = self.hub.read(|r| r.module_grants(id));
        if let Some(e) = self.entries.iter().find(|e| e.id == id) {
            held.extend(granted_raws(&e.view));
        }
        held.iter().any(|g| {
            (g.starts_with("channel.open:") || g.starts_with("channel.offer:"))
                && items.is_none_or(|off| off.contains(g))
        })
    }

    fn narrow(&mut self, id: &str, items: Option<&[String]>) {
        // Asked while it is still held (#1534).
        let live_stream = self.takes_a_live_stream(id, items);
        let r = hideout_supervisor::driver::revoke_items_in(&self.home, &self.hub, id, items);
        // Cleared first: only a failure leaves a note; the status line comes from the state.
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.note = None;
        }
        self.refresh();
        let name = self.name_of(id);
        let name = name.as_deref();
        match r {
            Ok(off) if off.keeps_read || live_stream => {
                let said = if live_stream {
                    hideout_supervisor::words::turned_off_live_stream(off.keeps_read, name)
                } else {
                    hideout_supervisor::words::turned_off_keeps_read(name)
                };
                self.note(id, said);
            }
            Ok(_) => {}
            // Already off: nothing moved, and the refreshed row shows how it is (#1586).
            Err(e) if !e.not_allowed.is_empty() => {}
            Err(e) => {
                log::warn!("permissions: {id}: turn off not saved ({e})");
                // Stopped so it doesn't keep running as it was allowed before: said with it.
                let note = if e.stopped {
                    hideout_supervisor::words::NOT_SAVED_STOPPED.to_string()
                } else if live_stream {
                    hideout_supervisor::words::not_saved_live_stream(e.keeps_read, name)
                } else if e.keeps_read {
                    hideout_supervisor::words::not_saved_keeps_read(name)
                } else {
                    hideout_supervisor::words::NOT_SAVED.to_string()
                };
                self.note(id, note);
            }
        }
    }

    /// The header lines (at most one per module) and the Permissions sections, at the top of the
    /// Modules page.
    pub fn top(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        self.ctx = Some(ui.ctx().clone());
        let mut open: Option<(String, Opener, egui::Id)> = None;
        let mut hide: Option<(String, HeaderKind, String)> = None;
        let mut off: Option<(String, Option<String>)> = None;
        let mut open_queued: Option<(String, egui::Id)> = None;
        let mut keep_on: Option<(String, egui::Id)> = None;
        let mut keep_stop: Option<String> = None;
        let mut open_first: Option<egui::Id> = None;
        for (id, _) in &self.handing {
            hideout_shell::handover::closing_ui(ui, t, self.listed_name(id));
        }
        let mut again = None;
        // A held app's note is kept but not drawn (#1517): its Start again would start
        // nothing. It comes back when the hold lifts.
        for n in self.handover_notes.iter().filter(|n| !self.held(&n.id)) {
            if hideout_shell::handover::note_ui(ui, t, n) {
                again = Some(n.id.clone());
            }
            ui.add_space(8.0);
        }
        if let Some(id) = again {
            self.handover_notes.retain(|n| n.id != id);
            self.retry = Some(id);
        }
        for q in self.queue.for_home(&self.home) {
            let Some(e) = self.entries.iter().find(|e| e.id == q.id) else {
                continue;
            };
            let mut h = header(
                HeaderKind::Queued,
                &q.id,
                &e.view.listing.name,
                Some((q.items.len(), "")),
            );
            if nothing_to_switch(&e.view) {
                h.body = QUEUED_NO_SWITCH_BODY.into();
            }
            match perm_header_ui(ui, t, &h) {
                Some((true, id)) => open_queued = Some((q.id.clone(), id)),
                // Not now: the command's request is dropped; nothing was allowed.
                Some((false, _)) => self.queue.clear(&self.home, &q.id),
                None => {}
            }
            ui.add_space(8.0);
        }
        // A program outside Hideout waits for the user (S1): the newest ask, one line. It
        // never opens a dialog by itself.
        let waiting = self.hub.read(|r| r.tool_asks()).into_iter().next();
        let mut open_tool: Option<egui::Id> = None;
        let mut drop_tool: Option<hideout_router::ToolId> = None;
        if let Some(a) = &waiting {
            let n = ToolDialog::from_ask(a).items.len();
            if n > 0 {
                let h = header(HeaderKind::Tool, "", &a.name, Some((n, "")));
                match perm_header_ui(ui, t, &h) {
                    Some((true, id)) => open_tool = Some(id),
                    Some((false, _)) => drop_tool = Some(a.id.clone()),
                    None => {}
                }
                ui.add_space(8.0);
            }
        }
        if let (Some(id), Some(a)) = (open_tool, &waiting) {
            self.opener_id = Some(id);
            self.open_tool(&a.id);
        }
        if let Some(id) = drop_tool {
            self.hub.act(|r| {
                r.dismiss_tool(&id);
                Vec::new()
            });
        }
        let first_ids = if self.first_run_shown() {
            self.first_run_ids()
        } else {
            Vec::new()
        };
        if !first_ids.is_empty() {
            let h = first_run_header(first_ids.len(), first_ids.iter().any(|i| self.held(i)));
            match perm_header_ui(ui, t, &h) {
                Some((true, id)) => open_first = Some(id),
                Some((false, _)) => {
                    self.first_hidden = self.first_run_key(&first_ids);
                }
                None => {}
            }
            ui.add_space(8.0);
        }
        for e in &self.entries {
            if first_ids.contains(&e.id) {
                continue;
            }
            let kind = header_kind(&e.view, e.enabled, false).filter(|k| {
                let code = e.view.listing.code();
                !self
                    .hidden
                    .iter()
                    .any(|(i, h, c)| i == &e.id && h == k && c == code)
            });
            if let Some(k) = kind {
                let name = &e.view.listing.name;
                // When nothing that waits has a switch, the second line says so (#1534,
                // #1586). Otherwise an update's line counts what the user can turn on, and a
                // new build's title everything that waits.
                let mut no_switch = None;
                let cli = if matches!(k, HeaderKind::More | HeaderKind::MoreBuild) {
                    let all = asked_pending(&e.view);
                    let mut p = all.clone();
                    p.retain(|i| has_switch(&i.raw));
                    if p.is_empty() {
                        let body = if k == HeaderKind::More {
                            update_no_switch_body
                        } else {
                            hideout_supervisor::words::waiting_no_switch
                        };
                        no_switch = all.first().map(|f| body(all.len(), &f.line));
                    }
                    if p.is_empty() || k == HeaderKind::MoreBuild {
                        p = all;
                    }
                    p.first().map(|f| (p.len(), f.line.clone()))
                } else {
                    e.view
                        .bound
                        .as_ref()
                        .map(|b| (e.view.granted.len(), date_words(&b.at)))
                };
                let mut h: PermHeader =
                    header(k, &e.id, name, cli.as_ref().map(|(n, w)| (*n, w.as_str())));
                if let Some(body) = no_switch {
                    h.body = body;
                }
                match perm_header_ui(ui, t, &h) {
                    Some((true, id)) => {
                        let how = if matches!(
                            k,
                            HeaderKind::More | HeaderKind::MoreBuild | HeaderKind::ChangedKept
                        ) {
                            Opener::More
                        } else {
                            Opener::Header
                        };
                        open = Some((e.id.clone(), how, id));
                    }
                    Some((false, _)) => {
                        hide = Some((e.id.clone(), k, e.view.listing.code().to_string()))
                    }
                    None => {}
                }
                ui.add_space(8.0);
            }
        }
        for e in &self.entries {
            let Some(mut s) = section_for(&e.id, &e.view, e.contains) else {
                continue;
            };
            s.note = e.note.clone().or(s.note);
            s.held = s.held.as_run(e.runs);
            match section_ui(ui, t, &s, false) {
                Some((SectionAsk::TurnOff(raw), _)) => off = Some((e.id.clone(), Some(raw))),
                Some((SectionAsk::TurnAllOff, _)) => off = Some((e.id.clone(), None)),
                Some((SectionAsk::Change, id)) => open = Some((e.id.clone(), Opener::Change, id)),
                Some((SectionAsk::KeepOn, id)) => keep_on = Some((e.id.clone(), id)),
                Some((SectionAsk::KeepOff, _)) => keep_stop = Some(e.id.clone()),
                None => {}
            }
            ui.add_space(12.0);
        }
        if let Some(btn) = open_first {
            self.opener_id = Some(btn);
            self.open_first_run();
        }
        if let Some((id, btn)) = open_queued {
            self.opener_id = Some(btn);
            self.open_queued(&id);
        }
        if let Some((id, how, btn)) = open {
            self.opener_id = Some(btn);
            self.open(&id, how);
        }
        if let Some((id, btn)) = keep_on {
            self.opener_id = Some(btn);
            self.open_keep_confirm(&id);
        }
        if let Some(id) = keep_stop {
            self.keep_off(&id);
        }
        if let Some(h) = hide {
            self.hidden.push(h);
        }
        if let Some((id, raw)) = off {
            match raw {
                Some(r) => self.turn_off(&id, &r),
                None => self.turn_all_off(&id),
            }
        }
    }

    /// Opens the dialog for the waiting program `id`. Nothing is allowed by opening it.
    pub fn open_tool(&mut self, id: &hideout_router::ToolId) {
        let ask = self
            .hub
            .read(|r| r.tool_asks())
            .into_iter()
            .find(|a| &a.id == id);
        if let Some(a) = ask {
            self.tool = Some(ToolDialog::from_ask(&a));
            self.tool_drawn = false;
        }
    }

    /// The rows of "Programs outside Hideout", oldest first: one for every answer the router
    /// holds (what a program is really given now, saved or not), and one for every record in
    /// `tools.json` the router does not hold (not allowed now; the row is there so it can be
    /// forgotten). The record gives the order and the dates; an answer that is not in the
    /// record comes last, its date not known. One row per program file. Reads `tools.json`;
    /// no program file is touched here.
    fn tool_rows(&self) -> Vec<hideout_shell::tool_list::ToolRow> {
        use hideout_registry::tools::same_path;
        use hideout_shell::tool_list::ToolRow;
        let records = hideout_registry::tools::ToolStore::at(&self.home).load();
        let mut rows: Vec<ToolRow> = self.hub.read(|r| {
            let items = |granted: &[String]| {
                r.tool_items(granted)
                    .into_iter()
                    .map(|i| hideout_shell::tool_dialog::ToolItem {
                        raw: i.raw,
                        does: i.does,
                        red: i.red,
                    })
                    .collect::<Vec<_>>()
            };
            // The router honours no answer for a program that runs scripts past its connection.
            let held: Vec<(hideout_router::ToolId, Vec<String>)> = r
                .approved_tools()
                .into_iter()
                .filter(|(id, granted)| id.remembered() && !granted.is_empty())
                .collect();
            let mut rows: Vec<ToolRow> = Vec::new();
            for rec in &records {
                if rows.iter().any(|row| same_path(&row.path, &rec.image_path)) {
                    continue;
                }
                let now = held
                    .iter()
                    .find(|(id, _)| same_path(&id.image_path, &rec.image_path));
                rows.push(match now {
                    Some((id, granted)) => {
                        // The date is the record's only when it is this very answer.
                        let at = (id.image_sha256 == rec.image_sha256)
                            .then_some(rec.allowed_at.as_deref())
                            .flatten();
                        let day = at.and_then(local_day);
                        ToolRow::new(&id.image_path, items(granted), day.as_deref().or(at))
                    }
                    None => {
                        let at = rec.allowed_at.as_deref();
                        let day = at.and_then(local_day);
                        let mut row = ToolRow::new(
                            &rec.image_path,
                            items(&rec.granted),
                            day.as_deref().or(at),
                        );
                        row.unsaved = true;
                        row
                    }
                });
            }
            for (id, granted) in &held {
                if !rows.iter().any(|row| same_path(&row.path, &id.image_path)) {
                    rows.push(ToolRow::new(&id.image_path, items(granted), None));
                }
            }
            rows
        });
        for row in &mut rows {
            row.missing = self.tool_files_missing.contains(&row.path);
        }
        rows
    }

    /// Reads what is kept of programs outside Hideout again: at page creation, when the hub
    /// wrote the record or the list of apps changed, and after Forget. Never per frame.
    pub fn reload_tools(&mut self) {
        let rows = self.tool_rows();
        self.tools.set_rows(rows);
        self.tool_files_stale = true;
    }

    /// Looks for the listed program files on one worker thread, never on the window's thread
    /// and never while the router is held: a slow disk can't freeze the page. One worker at a
    /// time; it looks at each listed path once and ends. `ctx` is redrawn when it is done.
    fn look_for_files(&mut self, ctx: Option<egui::Context>) {
        if self.tool_files_look.is_some() {
            return;
        }
        self.tool_files_stale = false;
        let paths: Vec<String> = self.tools.rows().iter().map(|r| r.path.clone()).collect();
        if paths.is_empty() {
            self.tool_files_missing.clear();
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("hideout-tool-files".into())
            .spawn(move || {
                let missing: Vec<String> = paths.into_iter().filter(|p| file_missing(p)).collect();
                let _ = tx.send(missing);
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
            });
        match spawned {
            Ok(_) => self.tool_files_look = Some(rx),
            Err(e) => log::warn!("permissions: the program files were not looked for: {e}"),
        }
    }

    /// Takes the worker's answer when it has one (`wait`: tests wait for it).
    pub(crate) fn files_looked_for(&mut self, wait: bool) {
        let Some(rx) = self.tool_files_look.as_ref() else {
            return;
        };
        let got = if wait {
            rx.recv().ok()
        } else {
            match rx.try_recv() {
                Ok(m) => Some(m),
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
            }
        };
        self.tool_files_look = None;
        if let Some(missing) = got {
            self.tool_files_missing = missing;
            self.tools.set_missing(&self.tool_files_missing);
        }
    }

    /// The hub wrote the record; `voided` is the program whose file changed, so its answer
    /// went.
    pub fn tools_changed(&mut self, voided: Option<&str>) {
        if let Some(path) = voided {
            self.tools.file_changed(path);
        }
        self.reload_tools();
    }

    /// "Programs outside Hideout" in Home's Connected section: who is listed and how many
    /// wait for an answer, with a button to the Apps page (Forget and the dialog are there).
    /// Returns how many rows it drew.
    pub fn connected(&mut self, ui: &mut egui::Ui, t: &Tokens) -> usize {
        let names: Vec<String> = self
            .tools
            .rows()
            .iter()
            .map(|r| hideout_shell::tool_list::file_name(&r.path))
            .collect();
        let waiting = self.hub.read(|r| r.tool_asks().len());
        let Some(line) = tools_line(&names, waiting) else {
            return 0;
        };
        let row = hideout_shell::connected::Row {
            title: hideout_shell::tool_list::HEADING,
            state: None,
            line: &line,
            button: hideout_shell::connected::MANAGE,
            button_name: TOOLS_MANAGE,
            main: false,
        };
        if hideout_shell::connected::row_ui(ui, t, &row).is_some() {
            hideout_shell::open_module(crate::modules_page::ID);
        }
        1
    }

    /// "Programs outside Hideout", under the app rows; nothing when none is kept.
    pub fn tools_ui(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        self.files_looked_for(false);
        if self.tool_files_stale {
            self.look_for_files(Some(ui.ctx().clone()));
        }
        if let Some(path) = hideout_shell::tool_list::tool_list_ui(ui, t, &mut self.tools) {
            self.forget_tool(&path);
        }
    }

    /// Forget on a program's row: the router first (every open connection of that file keeps
    /// only what any program may have, and what it held under more ends), then the record, as
    /// an app's Turn off. The record is written from what the router holds then, under the
    /// record's lock, so an Allow of the same moment can't put the program back. A record that
    /// can't be saved keeps its row, marked not allowed now, and the page says to press Forget
    /// again; what the router took away is not given back. Only this page calls it.
    pub(crate) fn forget_tool(&mut self, path: &str) {
        self.hub.act(|r| r.forget_tool(path));
        let hub = self.hub.clone();
        let store = hideout_registry::tools::ToolStore::at(&self.home);
        let saved = if store.unread() {
            // The start could not read the record: only this program's entry is taken out.
            store.forget(path)
        } else {
            store.sync(|| hub.read(crate::router_start::kept_tools), None)
        };
        let name = hideout_shell::tool_list::file_name(path);
        match &saved {
            Ok(()) => log::info!("permissions: the user forgot the outside program {name}"),
            Err(e) => {
                log::warn!("permissions: the forgotten program {name} was not saved: {e}")
            }
        }
        let rows = self.tool_rows();
        self.tools.after_forget(path, saved.is_ok(), rows);
    }

    /// The tool dialog's answer: Allow hands exactly the items it drew to the router; Not now
    /// drops the ask (the program asks again when it next connects).
    pub fn answer_tool(&mut self, a: ToolAnswer) {
        let Some(d) = self.tool.take() else { return };
        match a {
            ToolAnswer::Allow => {
                let allowed = d.allowed();
                self.hub.act(|r| r.set_tool_grants(&d.id, &allowed));
            }
            ToolAnswer::NotNow => self.hub.act(|r| {
                r.dismiss_tool(&d.id);
                Vec::new()
            }),
        }
    }

    /// Draws the dialog while it is open. An Allow that was recorded comes back so the page can
    /// turn the module on; the focus goes back to the button that opened it.
    pub fn dialog(&mut self, ctx: &egui::Context, t: &Tokens) -> Vec<Done> {
        self.ctx = Some(ctx.clone());
        if self.tool.is_some() {
            let first = !self.tool_drawn;
            self.tool_drawn = true;
            let a = self
                .tool
                .as_mut()
                .and_then(|d| tool_dialog_ui(ctx, t, d, first));
            if let Some(a) = a {
                self.answer_tool(a);
                if let Some(id) = self.opener_id.take() {
                    ctx.memory_mut(|m| m.request_focus(id));
                }
            }
            return Vec::new();
        }
        if self.first_run.is_some() {
            let first = !self.first_run_drawn;
            self.first_run_drawn = true;
            let a = self
                .first_run
                .as_mut()
                .and_then(|d| first_run_dialog_ui(ctx, t, d, first));
            let done = a.map(|a| self.answer_first_run(a)).unwrap_or_default();
            if self.first_run.is_none() {
                if let Some(id) = self.opener_id.take() {
                    ctx.memory_mut(|m| m.request_focus(id));
                }
            }
            return done;
        }
        if self.dialog.is_none() {
            return self.keep_dialog(ctx, t).into_iter().collect();
        }
        let first = !self.drawn;
        self.drawn = true;
        let Some(a) = self
            .dialog
            .as_mut()
            .and_then(|d| perm_dialog_ui(ctx, t, d, first))
        else {
            return Vec::new();
        };
        let done = self.answer(a);
        if self.dialog.is_none() {
            if let Some(id) = self.opener_id.take() {
                ctx.memory_mut(|m| m.request_focus(id));
            }
        }
        done.into_iter().collect()
    }

    /// Draws the Turn on confirm while it is open; the focus goes back to Turn on when it closes.
    fn keep_dialog(&mut self, ctx: &egui::Context, t: &Tokens) -> Option<Done> {
        let k = self.keep_confirm.as_ref()?;
        let first = !self.keep_drawn;
        self.keep_drawn = true;
        let a = keep_confirm_ui(ctx, t, k, first)?;
        self.answer_keep(a);
        if self.keep_confirm.is_none() {
            if let Some(id) = self.opener_id.take() {
                ctx.memory_mut(|m| m.request_focus(id));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hideout_router::{Router, Settings};
    use std::sync::mpsc;

    const NOW: &str = "2026-11-13T12:00:00Z";
    const ID: &str = "vulpes";

    fn manifest(exe: &Path, perms: &[&str]) -> String {
        let run = exe.display().to_string().replace('\\', "/");
        let perms: Vec<String> = perms.iter().map(|p| format!("\"{p}\"")).collect();
        format!(
            "id = \"{ID}\"\nname = \"Vulpes\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
             family = \"arete\"\nhub = \"1.0\"\nrun = ['{run}']\napi = {{ arete = \"1.0\" }}\n\
             permissions = [{}]\n",
            perms.join(", ")
        )
    }

    struct Fx {
        home: std::path::PathBuf,
        exe: std::path::PathBuf,
        folder: std::path::PathBuf,
        ui: PermUi,
    }

    fn fx(tag: &str, perms: &[&str]) -> Fx {
        fx_from(tag, |exe| manifest(exe, perms))
    }

    fn fx_from(tag: &str, text: impl Fn(&Path) -> String) -> Fx {
        let base =
            crate::scratch::temp_dir().join(format!("hideout-pact-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let install = base.join("install");
        std::fs::create_dir_all(&install).unwrap();
        let exe = install.join("vulpes.exe");
        std::fs::write(&exe, b"program v1").unwrap();
        let folder = base.join("manifest");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("module.toml"), text(&exe)).unwrap();
        let home = base.join("home");
        let mut reg = Registry::open(&home, false).unwrap();
        reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
        let router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
        let (events, _rx) = mpsc::channel();
        let ui = PermUi::new(&home, Hub::new(router, events));
        Fx {
            home,
            exe,
            folder,
            ui,
        }
    }

    /// A program change that voids the OK is what many tests below are about; the identity key
    /// (keeps it across rebuilds) has its own tests, so it is cleared before the file changes.
    fn unkey(f: &Fx) {
        let path = f.home.join("inventory.json");
        let mut v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        if let Some(b) = v["modules"][ID]["bound"].as_object_mut() {
            b.remove("keyed");
        }
        std::fs::write(&path, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    }

    /// Turns the identity key into the older folder choice (what an earlier build saved), so the
    /// tests of that path still have one to look at.
    fn legacy_follow(f: &Fx) {
        let path = f.home.join("inventory.json");
        let mut v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        if let Some(b) = v["modules"][ID]["bound"].as_object_mut() {
            if let Some(k) = b.remove("keyed") {
                b.insert("follow".into(), k);
            }
        }
        std::fs::write(&path, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    }

    fn view(f: &Fx) -> View {
        Registry::open_from_env(&f.home)
            .unwrap()
            .permission_view(ID)
            .unwrap()
    }

    fn view_of(f: &Fx, id: &str) -> View {
        Registry::open_from_env(&f.home)
            .unwrap()
            .permission_view(id)
            .unwrap()
    }

    fn allow_all(f: &mut Fx, how: Opener) -> Option<Done> {
        f.ui.open(ID, how);
        let a = f.ui.dialog.as_ref().unwrap().allowed();
        f.ui.answer(PermAnswer::Allow(a))
    }

    /// #1178 as the supervised run saw it: foxglove's own shipped manifest adopted, nothing
    /// granted, everything pending, module off. Turn on must lead to the dialog (never a dead
    /// end), the user's Allow records the shown list, and only then does Turn on go through.
    #[test]
    fn the_shipped_foxglove_manifest_adopted_is_started_through_the_dialog() {
        const FX: &str = "foxglove";
        let mut f = fx_from("foxglove", |exe| {
            include_str!("../../../app/src/foxglove/hub_link/module.toml")
                .replace("@VERSION@", "0.3.0")
                .replace("@EXE@", &exe.display().to_string().replace('\\', "/"))
        });
        let v = view_of(&f, FX);
        let asked = v.pending.len();
        assert!(asked >= 13, "the manifest asks for {asked}");
        assert!(v.granted.is_empty(), "adopt grants nothing");
        assert!(v.bound.is_none() && v.adopted);
        // What Supervisor::turn_on refuses on, and what routes Turn on to the dialog.
        assert!(f.ui.needs_ok(FX));
        // Off or on, still unanswered: the first-run Ask header (Allow turns the app on).
        assert_eq!(header_kind(&v, false, true), Some(HeaderKind::Ask));
        assert_eq!(header_kind(&v, true, true), Some(HeaderKind::Ask));
        // Turn on opens the dialog, listing every ask; the user's Allow records them all.
        f.ui.open(FX, Opener::TurnOn);
        let d = f.ui.dialog.clone().expect("Turn on opens the dialog");
        assert_eq!(d.items.iter().filter(|i| i.allowable).count(), asked);
        // What Foxglove does itself (HID classes, `net`) is drawn red and starts unchecked: the
        // user ticks each one.
        let red = [
            "device.hid:keyboard",
            "device.hid:lighting",
            "device.hid:vendor",
            "net",
        ];
        for r in red {
            let i = d.items.iter().find(|i| i.raw == r).unwrap();
            assert!(i.sensitive && !i.checked, "{r}");
        }
        let done = {
            f.ui.open(FX, Opener::TurnOn);
            let dlg = f.ui.dialog.as_mut().unwrap();
            for r in red {
                dlg.set_checked(r, true);
                dlg.items.iter_mut().find(|i| i.raw == r).unwrap().confirmed = true;
            }
            let a = dlg.allowed();
            f.ui.answer(PermAnswer::Allow(a))
        }
        .unwrap();
        assert_eq!(done.then, Then::TurnOn);
        let v = view_of(&f, FX);
        assert_eq!(v.granted.len(), asked);
        assert!(v.pending.is_empty());
        // turn_on's gate is open now, and the header is gone.
        assert!(!f.ui.needs_ok(FX));
        assert_eq!(header_kind(&v, true, true), None);
    }

    /// HUB-UI-001: what the page holds is told apart from what is saved, and matches again once
    /// read.
    #[test]
    fn a_page_that_missed_a_change_differs_from_what_is_saved() {
        let mut f = fx("differs", &["hub.notify", "screens.write"]);
        assert!(f.ui.differing().is_empty());
        allow_all(&mut f, Opener::Change).unwrap();
        assert!(f.ui.differing().is_empty(), "{:?}", f.ui.differing());
        // Saved by someone else; this page was not told.
        let router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
        let (events, _rx) = mpsc::channel();
        let mut other = PermUi::new(&f.home, Hub::new(router, events));
        other.turn_all_off(ID);
        assert!(view(&f).granted.is_empty());
        assert_eq!(f.ui.differing(), [ID]);
        f.ui.refresh();
        assert!(f.ui.differing().is_empty());
    }

    #[test]
    fn allow_records_the_shown_list_and_turn_on_follows_it() {
        let mut f = fx("allow", &["hub.notify", "screens.write", "provide:a.read"]);
        assert!(f.ui.needs_ok(ID));
        f.ui.open(ID, Opener::TurnOn);
        let d = f.ui.dialog.clone().unwrap();
        assert_eq!(d.items.len(), 3);
        assert!(
            d.items.iter().all(|i| i.checked),
            "normal items start checked"
        );
        // Not now writes nothing.
        f.ui.answer(PermAnswer::NotNow);
        assert!(f.ui.dialog.is_none());
        assert!(view(&f).granted.is_empty());
        let done = allow_all(&mut f, Opener::TurnOn).unwrap();
        assert_eq!(done.then, Then::TurnOn);
        assert_eq!(done.chosen.len(), 3);
        assert_eq!(view(&f).granted.len(), 3);
        assert!(!f.ui.needs_ok(ID));
        // Review on an update waiting for the user lets the swap run; Change only records.
        assert_eq!(Opener::Review.then(), Then::Review);
        assert_eq!(Opener::Change.then(), Then::Nothing);
    }

    /// Slice 2, allow means on: an adopted app that is Off gets the Ask header, its Allow (from
    /// the header) says turn on, Not now says nothing and grants nothing, and a re-Allow of an
    /// app that is already allowed never asks again (no header, nothing pending).
    #[test]
    fn allow_on_an_adopted_off_app_means_turn_on_and_not_now_does_not() {
        let mut f = fx("allowon", &["hub.notify", "screens.write"]);
        let v = view(&f);
        assert!(!Registry::open_from_env(&f.home).unwrap().hub.enabled(ID));
        assert_eq!(header_kind(&v, false, true), Some(HeaderKind::Ask));
        // Not now: nothing is allowed and nothing says turn on.
        f.ui.open(ID, Opener::Header);
        assert!(f.ui.answer(PermAnswer::NotNow).is_none());
        assert!(view(&f).granted.is_empty());
        assert!(f.ui.needs_ok(ID));
        // Allow: recorded, and the page is told to turn it on.
        let done = allow_all(&mut f, Opener::Header).unwrap();
        assert_eq!(done.then, Then::TurnOn);
        assert!(!f.ui.needs_ok(ID));
        let v = view(&f);
        assert_eq!(header_kind(&v, false, true), None);
        // Opened again from Change (the section): records only, never turns on.
        let again = allow_all(&mut f, Opener::Change).unwrap();
        assert_eq!(again.then, Then::Nothing);
    }

    /// A list that changed while the dialog was open grants nothing and says nothing to turn on.
    #[test]
    fn a_refused_allow_does_not_turn_anything_on() {
        let mut f = fx("allowrefused", &["hub.notify", "screens.write"]);
        f.ui.open(ID, Opener::Header);
        let mut a = f.ui.dialog.as_ref().unwrap().allowed();
        a.code = "0".repeat(16);
        assert!(f.ui.answer(PermAnswer::Allow(a)).is_none());
        assert!(view(&f).granted.is_empty());
        assert!(f.ui.needs_ok(ID));
    }

    /// #1553: an Allow while another writer holds the list says Hideout is busy, keeps the
    /// dialog open and allows nothing. The same answer is saved once the list is free.
    #[test]
    fn an_allow_while_the_list_is_held_says_busy_and_allows_nothing() {
        let mut f = fx("allowheld", &["hub.notify", "screens.write"]);
        f.ui.open(ID, Opener::Header);
        let a = f.ui.dialog.as_ref().unwrap().allowed();
        let lock = f.home.join("inventory.lock");
        std::fs::write(&lock, "").unwrap();
        assert!(f.ui.answer(PermAnswer::Allow(a.clone())).is_none());
        assert_eq!(f.ui.dialog.as_ref().unwrap().error.as_deref(), Some(BUSY));
        assert!(view(&f).granted.is_empty());
        std::fs::remove_file(&lock).unwrap();
        assert!(f.ui.answer(PermAnswer::Allow(a)).is_some());
        assert_eq!(view(&f).granted.len(), 2);
    }

    fn queue_for(f: &mut Fx, items: &[&str]) -> crate::grant_queue::GrantQueue {
        let q = crate::grant_queue::GrantQueue::default();
        let code = view(f).listing.code().to_string();
        q.submit(crate::grant_queue::Queued {
            home: f.home.clone(),
            id: ID.into(),
            code,
            items: items.iter().map(|s| s.to_string()).collect(),
        });
        let ui = PermUi::new(&f.home, f.ui.hub.clone()).with_queue(q.clone());
        f.ui = ui;
        q
    }

    #[test]
    fn a_queued_cli_grant_opens_with_the_normal_ticks_and_confirming_applies_what_is_ticked() {
        let mut f = fx("queued", &["hub.notify", "screens.write", "provide:a.read"]);
        let q = queue_for(&mut f, &["hub.notify", "screens.write"]);
        assert_eq!(f.ui.queued(), [ID]);
        // Queued is not allowed.
        assert!(view(&f).granted.is_empty());
        let normal = build_dialog(&f.home, ID, None).unwrap();
        f.ui.open_queued(ID);
        let mut d = f.ui.dialog.clone().unwrap();
        // The command does not decide the ticks: the dialog opens as it normally would, so the
        // item the command did not name is checked like the others.
        assert_eq!(d.items.len(), normal.items.len());
        for (i, n) in d.items.iter().zip(&normal.items) {
            assert_eq!((&i.raw, i.checked), (&n.raw, n.checked));
        }
        assert!(d.items.iter().all(|i| i.checked));
        // A named item that is checked anyway and an item the command did not name: no mark.
        assert!(d.items.iter().all(|i| !i.asked));
        // The user unticks one; Allow records exactly what is ticked, for the list code the
        // command named.
        d.set_checked("provide:a.read", false);
        let a = d.allowed();
        assert_eq!(a.code, q.get(&f.home, ID).unwrap().code);
        let done = f.ui.answer(PermAnswer::Allow(a)).expect("allowed");
        assert_eq!(done.then, Then::Nothing);
        let mut granted = view(&f)
            .granted
            .iter()
            .map(|g| g.raw.clone())
            .collect::<Vec<_>>();
        granted.sort();
        assert_eq!(granted, ["hub.notify", "screens.write"]);
        assert!(
            q.for_home(&f.home).is_empty(),
            "the answered request stays queued"
        );
    }

    /// A command cannot turn back on what the user turned off: the item opens unchecked and
    /// marked, and Allow without touching it leaves it off.
    #[test]
    fn a_queued_item_the_user_declined_before_opens_unticked_and_marked_asked() {
        let mut f = fx("queueddeclined", &["hub.notify", "screens.write"]);
        f.ui.open(ID, Opener::Header);
        f.ui.dialog
            .as_mut()
            .unwrap()
            .set_checked("screens.write", false);
        let a = f.ui.dialog.as_ref().unwrap().allowed();
        f.ui.answer(PermAnswer::Allow(a)).expect("allowed");
        assert!(view(&f).declined.contains(&"screens.write".to_string()));
        queue_for(&mut f, &["screens.write"]);
        f.ui.open_queued(ID);
        let d = f.ui.dialog.clone().unwrap();
        let w = item(&d, "screens.write");
        assert!(!w.checked && w.asked);
        f.ui.answer(PermAnswer::Allow(d.allowed()))
            .expect("allowed");
        let v = view(&f);
        assert!(v.granted.iter().all(|g| g.raw != "screens.write"));
    }

    /// A sensitive item a command named opens as in the normal dialog: unchecked, unconfirmed,
    /// and marked so the user sees who asked.
    #[test]
    fn a_queued_sensitive_item_opens_unticked_and_marked_asked() {
        let mut f = fx("queuedsensitive", &["hub.notify", "net"]);
        queue_for(&mut f, &["hub.notify", "net"]);
        f.ui.open_queued(ID);
        let d = f.ui.dialog.clone().unwrap();
        let net = item(&d, "net");
        assert!(net.sensitive && !net.checked && !net.confirmed && net.asked);
        // The named item that is checked anyway is not marked.
        let n = item(&d, "hub.notify");
        assert!(n.checked && !n.asked);
    }

    /// The mark is only for what the command named: an unchecked item it did not name has none.
    #[test]
    fn an_item_the_command_did_not_name_is_never_marked_asked() {
        let mut f = fx("queuedunnamed", &["hub.notify", "screens.write", "net"]);
        queue_for(&mut f, &["hub.notify"]);
        f.ui.open_queued(ID);
        let d = f.ui.dialog.clone().unwrap();
        assert!(item(&d, "hub.notify").checked && !item(&d, "hub.notify").asked);
        assert!(item(&d, "screens.write").checked && !item(&d, "screens.write").asked);
        assert!(!item(&d, "net").checked && !item(&d, "net").asked);
    }

    #[test]
    fn a_queued_request_for_an_old_list_is_dropped_and_grants_nothing() {
        let mut f = fx("queuedstale", &["hub.notify", "screens.write"]);
        let q = queue_for(&mut f, &["hub.notify"]);
        std::fs::write(
            f.folder.join("module.toml"),
            manifest(&f.exe, &["hub.notify", "screens.write", "lighting.lease"]),
        )
        .unwrap();
        Registry::open(&f.home, false)
            .unwrap()
            .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
            .unwrap();
        f.ui.open_queued(ID);
        let d = f.ui.dialog.clone().unwrap();
        assert_eq!(d.reason, Some(Reason::ListChanged));
        assert!(
            d.items.iter().all(|i| !i.asked),
            "a dropped request marks nothing"
        );
        assert!(q.for_home(&f.home).is_empty());
        assert!(view(&f).granted.is_empty());
    }

    /// The first-run group "I understand" covers the items on screen when it is ticked, and
    /// nothing else: an item added by a changed list comes back unticked and unconfirmed, with
    /// its own "I understand" and no group box.
    #[test]
    fn the_group_i_understand_never_covers_items_added_later() {
        let mut f = fx("grpadded", &["hub.notify", "net"]);
        f.ui.open(ID, Opener::TurnOn);
        let mut shown = f.ui.dialog.clone().unwrap();
        assert_eq!(
            shown.view.group_ack,
            Some(false),
            "fresh first run offers it"
        );
        shown.set_group_ack(true);
        assert!(item(&shown, "net").confirmed);
        // The app now also asks for a second sensitive thing.
        std::fs::write(
            f.folder.join("module.toml"),
            manifest(&f.exe, &["hub.notify", "net", "key.events"]),
        )
        .unwrap();
        Registry::open(&f.home, false)
            .unwrap()
            .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
            .unwrap();
        assert!(f.ui.answer(PermAnswer::Allow(shown.allowed())).is_none());
        assert!(view(&f).granted.is_empty(), "nothing was allowed");
        let d = f.ui.dialog.clone().expect("reopened");
        assert_eq!(d.reason, Some(Reason::ListChanged));
        assert_eq!(d.view.group_ack, None, "no group box on a changed list");
        for raw in ["net", "key.events"] {
            let i = item(&d, raw);
            assert!(i.sensitive && !i.checked && !i.confirmed, "{raw}");
        }
        assert!(item(&d, "key.events").new);
        let chosen = d.allowed().chosen;
        assert!(
            !chosen.iter().any(|r| r == "net" || r == "key.events"),
            "{chosen:?}"
        );
        // Ticking the group box on a dialog without it does nothing.
        let mut d = d;
        d.set_group_ack(true);
        assert_eq!(d.count(), 1);
    }

    /// An update or a move never carries the group "I understand": a rebuild (void) and an
    /// update that asks for more both open with every sensitive item unticked, unconfirmed and
    /// with its own "I understand".
    #[test]
    fn an_update_or_move_never_carries_the_group_i_understand() {
        let mut f = fx("grpgone", &["hub.notify", "net"]);
        f.ui.open(ID, Opener::TurnOn);
        let mut d = f.ui.dialog.clone().unwrap();
        d.set_group_ack(true);
        f.ui.answer(PermAnswer::Allow(d.allowed())).unwrap();
        assert!(view(&f).granted.iter().any(|g| g.raw == "net"));
        // A rebuilt file at the same place, then the same app moved to a new place.
        unkey(&f);
        std::fs::write(&f.exe, b"program v2").unwrap();
        Registry::open_from_env(&f.home)
            .unwrap()
            .void_if_changed(ID, NOW)
            .unwrap();
        f.ui.refresh();
        for how in [Opener::Header, Opener::TurnOn] {
            f.ui.open(ID, how);
            let d = f.ui.dialog.clone().unwrap();
            assert_eq!(d.reason, Some(Reason::Void));
            assert_eq!(d.view.group_ack, None, "{how:?}");
            let net = item(&d, "net");
            assert!(net.sensitive && !net.checked && !net.confirmed, "{how:?}");
            assert!(!d.allowed().chosen.iter().any(|r| r == "net"));
        }
        let mut m = fx("grpmoved", &["hub.notify", "net"]);
        m.ui.open(ID, Opener::TurnOn);
        let mut d = m.ui.dialog.clone().unwrap();
        d.set_group_ack(true);
        m.ui.answer(PermAnswer::Allow(d.allowed())).unwrap();
        // Same app, different path on this PC: its file is new for the grant.
        let moved = m.exe.with_file_name("moved").join("vulpes.exe");
        std::fs::create_dir_all(moved.parent().unwrap()).unwrap();
        std::fs::write(&moved, b"program v1").unwrap();
        std::fs::write(
            m.folder.join("module.toml"),
            manifest(&moved, &["hub.notify", "net"]),
        )
        .unwrap();
        let mut reg = Registry::open(&m.home, false).unwrap();
        reg.register_adopted(&m.folder, NOW, &|_, _| Ok(()))
            .unwrap();
        reg.void_if_changed(ID, NOW).unwrap();
        m.ui.refresh();
        m.ui.open(ID, Opener::TurnOn);
        let d = m.ui.dialog.clone().unwrap();
        assert_eq!(d.reason, Some(Reason::Void), "the move voided the OK");
        assert_eq!(d.view.group_ack, None, "a moved app gets no group box");
        let net = item(&d, "net");
        assert!(!net.checked && !net.confirmed);
        // An update that asks for more: only the new items, with no group box.
        let mut u = updated_with_more("grpmore", &["net"]);
        u.ui.open(ID, Opener::More);
        let d = u.ui.dialog.clone().unwrap();
        assert_eq!(d.reason, Some(Reason::More));
        assert_eq!(d.view.group_ack, None);
        assert!(d.items.iter().filter(|i| i.sensitive).all(|i| !i.confirmed));
    }

    #[test]
    fn a_list_that_changed_while_the_dialog_was_open_is_refused_and_reopens() {
        let mut f = fx("changed", &["hub.notify", "screens.write"]);
        f.ui.open(ID, Opener::TurnOn);
        let shown = f.ui.dialog.clone().unwrap();
        // The manifest asks for more while the dialog is open (a re-adopt).
        std::fs::write(
            f.folder.join("module.toml"),
            manifest(&f.exe, &["hub.notify", "screens.write", "lighting.lease"]),
        )
        .unwrap();
        Registry::open(&f.home, false)
            .unwrap()
            .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
            .unwrap();
        let a = shown.allowed();
        assert!(f.ui.answer(PermAnswer::Allow(a)).is_none());
        // Nothing was allowed; the dialog is back with the new list and the reason on top.
        assert!(view(&f).granted.is_empty());
        let d = f.ui.dialog.clone().expect("reopened");
        assert_eq!(d.reason, Some(Reason::ListChanged));
        assert_eq!(d.items.len(), 3);
        assert_ne!(d.code, shown.code);
        assert_eq!(f.ui.opener, Some(Opener::TurnOn));
        // Choosing again on the new list works.
        let a = d.allowed();
        assert!(f.ui.answer(PermAnswer::Allow(a)).is_some());
        assert_eq!(view(&f).granted.len(), 3);
    }

    #[test]
    fn a_voided_grant_goes_back_through_review_then_allow() {
        let mut f = fx("void", &["hub.notify", "screens.write"]);
        // Allow only one of the two.
        f.ui.open(ID, Opener::TurnOn);
        f.ui.dialog
            .as_mut()
            .unwrap()
            .set_checked("screens.write", false);
        let a = f.ui.dialog.as_ref().unwrap().allowed();
        f.ui.answer(PermAnswer::Allow(a)).unwrap();
        assert_eq!(view(&f).granted.len(), 1);
        // The program file changes: the next launch voids the grant.
        unkey(&f);
        std::fs::write(&f.exe, b"program v2").unwrap();
        Registry::open_from_env(&f.home)
            .unwrap()
            .void_if_changed(ID, NOW)
            .unwrap();
        f.ui.refresh();
        let v = view(&f);
        assert!(v.void.is_some() && v.granted.is_empty());
        assert_eq!(header_kind(&v, false, false), Some(HeaderKind::Changed));
        assert!(f.ui.needs_ok(ID));
        // Review opens with the void line and the old choice as the default.
        f.ui.open(ID, Opener::Header);
        let d = f.ui.dialog.clone().unwrap();
        assert_eq!(d.reason, Some(Reason::Void));
        let checked: Vec<_> = d
            .items
            .iter()
            .filter(|i| i.checked)
            .map(|i| &i.raw[..])
            .collect();
        assert_eq!(checked, ["hub.notify"]);
        // Declined items start unchecked and the button count follows.
        assert!(
            !d.items
                .iter()
                .find(|i| i.raw == "screens.write")
                .unwrap()
                .checked
        );
        assert_eq!(d.allow_label(), "Allow and start");
        assert_eq!(d.all_state(), hideout_shell::permission_dialog::All::Some);
        let done = f.ui.answer(PermAnswer::Allow(d.allowed())).unwrap();
        assert_eq!(done.then, Then::TurnOn);
        let v = view(&f);
        assert!(v.void.is_none());
        assert_eq!(v.granted.len(), 1);
        assert!(!f.ui.needs_ok(ID));
    }

    /// Allows `hub.notify` + `lighting.lease` + sensitive `net` (understood), then changes the
    /// program file so the next launch voids the grant.
    fn allowed_then_rebuilt(tag: &str) -> Fx {
        let mut f = fx(tag, &["hub.notify", "lighting.lease", "net"]);
        f.ui.open(ID, Opener::TurnOn);
        {
            let d = f.ui.dialog.as_mut().unwrap();
            for i in d.items.iter_mut().filter(|i| i.raw == "net") {
                i.checked = true;
                i.confirmed = true;
            }
        }
        let a = f.ui.dialog.as_ref().unwrap().allowed();
        assert_eq!(a.chosen.len(), 3);
        f.ui.answer(PermAnswer::Allow(a)).unwrap();
        unkey(&f);
        std::fs::write(&f.exe, b"program v2").unwrap();
        Registry::open_from_env(&f.home)
            .unwrap()
            .void_if_changed(ID, NOW)
            .unwrap();
        f.ui.refresh();
        f
    }

    fn item<'a>(d: &'a PermDialog, raw: &str) -> &'a ListItem {
        d.items.iter().find(|i| i.raw == raw).unwrap()
    }

    #[test]
    fn a_rebuild_prechecks_only_non_sensitive_items_allowed_before() {
        let mut f = allowed_then_rebuilt("cut4-same");
        assert!(view(&f).same_place);
        f.ui.open(ID, Opener::Header);
        let d = f.ui.dialog.clone().unwrap();
        for raw in ["hub.notify", "lighting.lease"] {
            let i = item(&d, raw);
            assert!(i.checked && i.before && !i.sensitive, "{raw}");
        }
        // Sensitive: unchecked, unconfirmed, not marked, though it was allowed before.
        let net = item(&d, "net");
        assert!(net.sensitive && !net.checked && !net.confirmed && !net.before);
        assert!(d.void_line().contains("file changed since"));
        assert_eq!(d.allow_label(), "Allow 2");
        assert!(d.before_lines()[0].contains("Allowed before"));
        // Allow grants the two, never the sensitive one.
        let a = d.allowed();
        assert!(!a.chosen.contains(&"net".to_string()));
        assert!(a.declined.contains(&"net".to_string()));
    }

    #[test]
    fn a_new_item_after_a_rebuild_starts_unchecked() {
        let mut f = allowed_then_rebuilt("cut4-new");
        std::fs::write(
            f.folder.join("module.toml"),
            manifest(
                &f.exe,
                &["hub.notify", "lighting.lease", "net", "screens.write"],
            ),
        )
        .unwrap();
        Registry::open(&f.home, false)
            .unwrap()
            .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
            .unwrap();
        f.ui.refresh();
        f.ui.open(ID, Opener::Header);
        let d = f.ui.dialog.clone().unwrap();
        let w = item(&d, "screens.write");
        assert!(!w.checked && !w.before);
        assert!(item(&d, "hub.notify").checked && item(&d, "hub.notify").before);
    }

    #[test]
    fn a_moved_app_gets_the_full_ask_with_nothing_prechecked() {
        let mut f = allowed_then_rebuilt("cut4-moved");
        let moved = f.exe.parent().unwrap().parent().unwrap().join("other");
        std::fs::create_dir_all(&moved).unwrap();
        let exe2 = moved.join("vulpes.exe");
        std::fs::write(&exe2, b"program v2").unwrap();
        std::fs::write(
            f.folder.join("module.toml"),
            manifest(&exe2, &["hub.notify", "lighting.lease", "net"]),
        )
        .unwrap();
        Registry::open(&f.home, false)
            .unwrap()
            .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
            .unwrap();
        f.ui.refresh();
        assert!(!view(&f).same_place);
        f.ui.open(ID, Opener::Header);
        let d = f.ui.dialog.clone().unwrap();
        assert!(d.items.iter().all(|i| !i.checked && !i.before));
        assert_eq!(d.allow_label(), "Allow none");
        assert!(d.before_lines().is_empty());
    }

    #[test]
    fn a_network_or_other_host_path_is_never_the_same_place() {
        use hideout_registry::permission::reask_same_place as same;
        assert!(!same(
            r"\\server\share\a\vulpes.exe",
            r"\\server\share\a\vulpes.exe"
        ));
        assert!(!same(
            r"\\?\UNC\server\share\vulpes.exe",
            r"\\?\UNC\server\share\vulpes.exe"
        ));
        assert!(!same("", ""));
        assert!(!same(r"C:\a\vulpes.exe", r"C:\b\vulpes.exe"));
        assert!(!same(r"C:\a\vulpes.exe", ""));
    }

    #[test]
    fn not_now_after_a_rebuild_grants_nothing_and_keep_stays_off() {
        let mut f = allowed_then_rebuilt("cut4-cancel");
        f.ui.open(ID, Opener::Header);
        let d = f.ui.dialog.clone().unwrap();
        // Keep is never pre-set, and sending Allow does not turn it on.
        assert_eq!(d.keep, Some(Keep::offered()));
        assert!(!d.allowed().keep);
        assert!(f.ui.answer(PermAnswer::NotNow).is_none());
        let v = view(&f);
        assert!(v.granted.is_empty(), "Not now grants nothing");
        assert!(v.void.is_some());
        assert!(f.ui.needs_ok(ID));
    }

    fn rebuilt_dialog(f: &mut Fx) -> PermDialog {
        unkey(f);
        std::fs::write(&f.exe, b"program v2").unwrap();
        Registry::open_from_env(&f.home)
            .unwrap()
            .void_if_changed(ID, NOW)
            .unwrap();
        f.ui.refresh();
        f.ui.open(ID, Opener::Header);
        f.ui.dialog.clone().unwrap()
    }

    fn with_args(exe: &Path, args: &str) -> String {
        manifest(exe, &["hub.notify", "lighting.lease"]).replace(
            &format!("run = ['{}']", exe.display().to_string().replace('\\', "/")),
            &format!(
                "run = ['{}'{args}]",
                exe.display().to_string().replace('\\', "/")
            ),
        )
    }

    fn readopt(f: &Fx, text: String) {
        std::fs::write(f.folder.join("module.toml"), text).unwrap();
        Registry::open(&f.home, false)
            .unwrap()
            .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
            .unwrap();
    }

    /// An app whose program is a script runner (a plain-text stand-in named like one), run with
    /// two arguments.
    fn runner_fx(tag: &str) -> Fx {
        fx_from(tag, |exe| {
            let runner = exe.with_file_name("python.exe");
            std::fs::write(&runner, b"placeholder, not a program").unwrap();
            with_args(&runner, ", '-m', 'vulpes'")
        })
    }

    /// #1452: the dialog carries the whole command; for an app whose program runs whatever it
    /// is given, Allow is for one run, the keep box is not offered anywhere, nothing is stored
    /// as remembered, and the next start is the ordinary ask, not "changed".
    #[test]
    fn an_app_run_by_a_script_runner_is_asked_with_its_whole_command_for_one_run() {
        use hideout_contract::permission::OneRun;
        let mut f = runner_fx("one-run");
        f.ui.open(ID, Opener::TurnOn);
        let d = f.ui.dialog.clone().unwrap();
        assert!(d.path.ends_with("python.exe"), "{}", d.path);
        assert_eq!(d.args, ["-m", "vulpes"]);
        assert_eq!(d.one_run, Some(OneRun::Scripts));
        assert!(d.keep.is_none());
        assert_eq!(d.binding_text().len(), 4);
        let v = view(&f);
        assert!(keep_choice(&v).is_none() && keep_row("Vulpes", &v).is_none());
        assert!(!keep_can_turn_on(&v));
        // An answer that asks to keep the OK anyway is refused whole.
        let mut kept = d.allowed();
        kept.keep = true;
        let _ = f.ui.answer(PermAnswer::Allow(kept));
        let m = Registry::open_from_env(&f.home).unwrap().inventory.modules[ID].clone();
        assert!(m.granted.is_empty() && m.bound.is_none() && m.one_run.is_none());
        // Allow: on for this run, nothing remembered.
        f.ui.open(ID, Opener::TurnOn);
        let d = f.ui.dialog.clone().unwrap();
        assert!(f.ui.answer(PermAnswer::Allow(d.allowed())).is_some());
        let m = Registry::open_from_env(&f.home).unwrap().inventory.modules[ID].clone();
        assert_eq!(m.granted.len(), 2);
        assert!(m.bound.is_none() && m.one_run.is_some());
        assert!(!f.ui.needs_ok(ID));
        // The start that uses the OK, then the next start.
        for _ in 0..2 {
            let mut reg = Registry::open_from_env(&f.home).unwrap();
            reg.keep_followed(ID, NOW).unwrap();
        }
        f.ui.refresh();
        let v = view(&f);
        assert!(v.asks_again && v.granted.is_empty());
        assert!(f.ui.needs_ok(ID));
        assert_eq!(header_kind(&v, true, false), Some(HeaderKind::Ask));
        f.ui.open(ID, Opener::Header);
        let d = f.ui.dialog.clone().unwrap();
        assert_eq!(d.reason, None, "asked again, not changed");
        assert_eq!(d.one_run, Some(OneRun::Scripts));
        assert!(d.keep.is_none());
    }

    /// #1452: an app with a program file of its own shows its arguments and keeps the
    /// remembered OK and the keep box.
    #[test]
    fn an_app_with_its_own_program_shows_its_arguments_and_keeps_its_ok() {
        let mut f = fx("args-own", &["hub.notify", "lighting.lease"]);
        f.ui.open(ID, Opener::TurnOn);
        let d = f.ui.dialog.clone().unwrap();
        assert!(d.args.is_empty() && d.one_run.is_none());
        f.ui.answer(PermAnswer::NotNow);
        readopt(&f, with_args(&f.exe, ", '--profile', 'work files', ''"));
        f.ui.refresh();
        f.ui.open(ID, Opener::TurnOn);
        let d = f.ui.dialog.clone().unwrap();
        assert_eq!(d.args, ["--profile", "work files", ""]);
        assert!(d.one_run.is_none() && d.keep.is_some());
        assert!(d.binding_lines()[0].ends_with("(the file and arguments above):"));
        assert!(f.ui.answer(PermAnswer::Allow(d.allowed())).is_some());
        let b = view(&f).bound.expect("remembered");
        assert_eq!(b.run_args, ["--profile", "work files", ""]);
        for _ in 0..2 {
            let mut reg = Registry::open_from_env(&f.home).unwrap();
            reg.keep_followed(ID, NOW).unwrap();
        }
        assert_eq!(view(&f).granted.len(), 2);
        assert!(!f.ui.needs_ok(ID));
    }

    #[test]
    fn changed_run_args_after_the_void_get_the_full_ask_bound_empty_or_not() {
        // Bound with no args, then the manifest adds one.
        let mut f = fx("cut4-args-empty", &["hub.notify", "lighting.lease"]);
        allow_all(&mut f, Opener::TurnOn).unwrap();
        readopt(&f, with_args(&f.exe, ", '--new-flag'"));
        let d = rebuilt_dialog(&mut f);
        assert!(!view(&f).same_place);
        assert!(d.items.iter().all(|i| !i.checked && !i.before));
        // Bound with args, then they change.
        let mut f = fx("cut4-args-set", &["hub.notify", "lighting.lease"]);
        readopt(&f, with_args(&f.exe, ", '--a'"));
        allow_all(&mut f, Opener::TurnOn).unwrap();
        readopt(&f, with_args(&f.exe, ", '--b'"));
        let d = rebuilt_dialog(&mut f);
        assert!(d.items.iter().all(|i| !i.checked && !i.before));
    }

    #[test]
    fn an_item_turned_off_before_the_rebuild_is_not_prechecked_or_marked() {
        let mut f = fx("cut4-revoked", &["hub.notify", "lighting.lease"]);
        allow_all(&mut f, Opener::TurnOn).unwrap();
        f.ui.turn_off(ID, "lighting.lease");
        let d = rebuilt_dialog(&mut f);
        let off = item(&d, "lighting.lease");
        assert!(!off.checked && !off.before);
        assert!(item(&d, "hub.notify").before);
    }

    #[test]
    fn an_unknown_item_kind_counts_as_sensitive_so_it_is_never_prechecked() {
        let (_, _, sensitive) = hideout_registry::permission::describe("mystery.kind:x");
        assert!(sensitive);
        // The pre-check rule needs `!sensitive`, so such an item stays unchecked and unmarked.
    }

    /// #1573: a network item reads the same in the dialog, in the pipe's list (which has only
    /// what isn't allowed), and on the app's rows and the Access page, waiting or allowed. Each
    /// accessible name carries the line.
    #[test]
    fn a_network_item_reads_the_same_in_every_place() {
        const WANT: [(&str, &str); 4] = [
            (
                "net.connect:127.0.0.1:4000",
                "Connect to 127.0.0.1 on port 4000",
            ),
            (
                "net.connect:*.example.com:*",
                "Connect to *.example.com on any port",
            ),
            (
                "net.listen:tcp:127.0.0.1:4001",
                "Accept connections from this PC on port 4001",
            ),
            (
                "net.listen:udp:127.0.0.1:4002",
                "Receive network messages from this PC on port 4002",
            ),
        ];
        let raws: Vec<&str> = WANT.iter().map(|w| w.0).collect();
        let mut f = fx("net-rows", &raws);
        let check = |f: &Fx, word: ItemWord| {
            let (_, pipe) = crate::control::permissions(&f.home, ID);
            let s = section_for(ID, &view(f), false).unwrap();
            let groups = hideout_shell::access_view::group(std::slice::from_ref(&s));
            let rows: Vec<_> = groups.iter().flat_map(|g| &g.rows).collect();
            assert_eq!((s.items.len(), rows.len()), (WANT.len(), WANT.len()));
            for (raw, line) in WANT {
                let listed = pipe.contains(&format!(" {line}\n"));
                assert_eq!(listed, word == ItemWord::Waits, "{pipe}");
                let i = s.items.iter().find(|i| i.raw == raw).unwrap();
                assert_eq!((i.line.as_str(), i.word), (line, word), "{raw}");
                assert!(s.row_said(i).contains(&format!(": {line}, ")), "{raw}");
                let r = rows.iter().find(|r| r.raw == raw).unwrap();
                assert_eq!(r.line, line);
                assert!(r.sensitive, "{raw}");
                let said = r.said(hideout_shell::access_view::thing_of(raw));
                assert!(said.contains(&format!(", {line}, ")), "{said}");
            }
        };
        check(&f, ItemWord::Waits);
        f.ui.open(ID, Opener::TurnOn);
        let mut d = f.ui.dialog.clone().unwrap();
        for (raw, line) in WANT {
            let i = item(&d, raw);
            assert_eq!(i.line, line);
            assert!(i.sensitive && !i.checked, "{raw}");
            assert!(
                i.said()
                    .starts_with(&format!("Sensitive: {line}, sensitive")),
                "{}",
                i.said()
            );
            assert!(i.confirm_line("Vulpes").starts_with(&format!("{line}. ")));
        }
        for raw in &raws {
            d.set_checked(raw, true);
            d.items
                .iter_mut()
                .find(|i| i.raw == *raw)
                .unwrap()
                .confirmed = true;
        }
        let a = d.allowed();
        f.ui.answer(PermAnswer::Allow(a));
        check(&f, ItemWord::Allowed);
    }

    #[test]
    fn another_module_at_the_same_exe_path_inherits_no_earlier_answer() {
        let mut f = fx("cut4-other", &["hub.notify", "lighting.lease"]);
        allow_all(&mut f, Opener::TurnOn).unwrap();
        // A second module, its own id and folder, adopted with the very same exe.
        let other = f.folder.parent().unwrap().join("manifest2");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(
            other.join("module.toml"),
            manifest(&f.exe, &["hub.notify", "lighting.lease"])
                .replace(&format!("id = \"{ID}\""), "id = \"fennec\""),
        )
        .unwrap();
        Registry::open(&f.home, false)
            .unwrap()
            .register_adopted(&other, NOW, &|_, _| Ok(()))
            .unwrap();
        f.ui.refresh();
        f.ui.open("fennec", Opener::TurnOn);
        let d = f.ui.dialog.clone().unwrap();
        assert!(d.items.iter().all(|i| !i.before));
        assert!(!view_of(&f, "fennec").same_place);
        assert!(view_of(&f, "fennec").last_choice.is_empty());
    }

    #[test]
    fn turning_off_only_narrows_and_change_offers_it_again_through_the_full_dialog() {
        let mut f = fx("narrow", &["hub.notify", "screens.write"]);
        allow_all(&mut f, Opener::TurnOn).unwrap();
        f.ui.turn_off(ID, "screens.write");
        let v = view(&f);
        assert_eq!(
            v.granted.iter().map(|i| &i.raw[..]).collect::<Vec<_>>(),
            ["hub.notify"]
        );
        let s = section_for(ID, &v, false).unwrap();
        let word = |raw: &str| s.items.iter().find(|i| i.raw == raw).unwrap().word;
        assert_eq!(word("hub.notify"), ItemWord::Allowed);
        assert_eq!(word("screens.write"), ItemWord::Off);
        assert!(s.can_change);
        assert!(s
            .allowed_on
            .as_deref()
            .is_some_and(|l| l.starts_with("Allowed in Hideout on ")));
        // Change… lists only what is off, unchecked; nothing widens without Allow.
        f.ui.open(ID, Opener::Change);
        let d = f.ui.dialog.clone().unwrap();
        assert_eq!(d.items.len(), 1);
        assert!(!d.items[0].checked);
        assert!(f.ui.answer(PermAnswer::NotNow).is_none());
        assert_eq!(view(&f).granted.len(), 1);
        // An item that is not allowed can't be turned off, and no failed save is claimed
        // (#1586); Turn all off empties the grant.
        f.ui.turn_off(ID, "screens.write");
        assert_eq!(view(&f).granted.len(), 1);
        assert!(f.ui.entries.iter().all(|e| e.note.is_none()));
        f.ui.turn_all_off(ID);
        assert!(view(&f).granted.is_empty());
    }

    /// #1534: turning saved secrets off while a contained app runs says it keeps what it
    /// already read; the next Allow takes the line away. A stopped app gets no line, and an app
    /// that runs as an ordinary program gets none either: its row is marked instead.
    #[test]
    fn turning_saved_secrets_off_while_the_app_runs_says_what_it_keeps() {
        let mut f = fx("keeps-read", &["secrets", "hub.notify"]);
        let again = |f: &mut Fx| {
            f.ui.open(ID, Opener::Change);
            let d = f.ui.dialog.as_mut().unwrap();
            d.set_checked("secrets", true);
            for i in &mut d.items {
                i.confirmed = i.checked;
            }
            let a = d.allowed();
            f.ui.answer(PermAnswer::Allow(a)).unwrap();
        };
        let state = |f: &Fx, word: &str| {
            let word = serde_json::Value::from(word);
            f.ui.hub
                .act(|r| r.publish(&format!("module.{ID}.state"), word));
        };
        let note = |f: &Fx| {
            let entry = f.ui.entries.iter().find(|e| e.id == ID).unwrap();
            entry.note.clone()
        };
        let allowed = |f: &Fx| view(f).granted.iter().any(|i| i.raw == "secrets");
        allow_all(&mut f, Opener::TurnOn).unwrap();
        assert!(allowed(&f));
        state(&f, "running");
        f.ui.turn_off(ID, "secrets");
        assert!(!allowed(&f));
        assert_eq!(note(&f), None);
        let marked = section_for(ID, &view(&f), false).unwrap();
        assert!(marked.held.not_limited("secrets"));

        let config = f.home.join("hideout.toml");
        let mut text = std::fs::read_to_string(&config).unwrap_or_default();
        text.push_str("\n[supervisor]\nappcontainer = true\n");
        std::fs::write(&config, text).unwrap();
        again(&mut f);
        assert!(allowed(&f));
        f.ui.turn_off(ID, "secrets");
        assert!(!allowed(&f));
        assert_eq!(
            note(&f).as_deref(),
            Some("Turned off. Vulpes keeps anything it already read until it stops.")
        );
        let contained = section_for(ID, &view(&f), true).unwrap();
        assert!(!contained.held.not_limited("secrets"));

        again(&mut f);
        assert!(allowed(&f));
        assert_eq!(note(&f), None);

        state(&f, "off");
        f.ui.turn_off(ID, "secrets");
        assert!(!allowed(&f));
        assert_eq!(note(&f), None);
    }

    /// A copy of the app that connects before it is allowed anything.
    fn connect_early(f: &mut Fx) -> hideout_router::ConnId {
        let reg = Registry::open_from_env(&f.home).unwrap();
        let mut conn = None;
        f.ui.hub.act(|r| {
            // A copy Hideout can't tell is the allowed program (as one taken back from an
            // earlier Hideout): it takes a wider grant only when it starts again.
            r.set_identity_lookup(Box::new(|_, _| None));
            r.load_registry(&reg);
            let c = r.connect(hideout_router::Origin::Bridged(ID.into()));
            let hello = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize",
                "params":{"api":"1.3","version":"1.0.0",
                    "client":{"name":"vulpes","version":"1.0.0"}}});
            conn = Some(c);
            r.receive(c, &hello.to_string(), std::time::Instant::now())
        });
        conn.unwrap()
    }

    /// #1561: the first-run Allow says it too.
    #[test]
    fn a_first_run_allow_under_a_running_app_says_when_it_gets_its_saved_secrets() {
        let mut f = fx("secrets-later-first", &["secrets"]);
        connect_early(&mut f);
        f.ui.open_first_run();
        let d = &mut f.ui.first_run.as_mut().unwrap().sections[0];
        d.set_checked("secrets", true);
        for i in &mut d.items {
            i.confirmed = i.checked;
        }
        let each = vec![(d.id.clone(), d.allowed())];
        let done = f.ui.answer_first_run(FirstRunAnswer::Allow(each));
        assert_eq!(done.len(), 1);
        let entry = f.ui.entries.iter().find(|e| e.id == ID).unwrap();
        let later = hideout_supervisor::words::allowed_secrets_later(Some("Vulpes"));
        assert_eq!(entry.note.as_ref(), Some(&later));
    }

    /// #1570: an Allow of any network under a contained running copy says to start it again,
    /// and the line goes once that copy no longer runs.
    #[test]
    fn an_allow_under_a_contained_app_says_when_it_gets_it() {
        use hideout_supervisor::words;
        let net = ["net".to_string()];
        let files = ["files".to_string()];
        assert!(waits_for_restart(RunMode::Contained, &net));
        assert!(waits_for_restart(RunMode::Contained, &files));
        assert!(!waits_for_restart(
            RunMode::Contained,
            &["secrets".to_string()]
        ));
        for runs in [RunMode::Ordinary, RunMode::NotRunning, RunMode::Unknown] {
            assert!(!waits_for_restart(runs, &net), "{runs:?}");
        }

        let mut f = fx("access-later", &["net"]);
        f.ui.open(ID, Opener::Change);
        let d = f.ui.dialog.as_mut().unwrap();
        d.set_checked("net", true);
        for i in &mut d.items {
            i.confirmed = i.checked;
        }
        let a = d.allowed();
        f.ui.answer(PermAnswer::Allow(a)).unwrap();
        let note = |f: &Fx| {
            let entry = f.ui.entries.iter().find(|e| e.id == ID).unwrap();
            entry.note.clone()
        };
        // Nothing runs here, so there is nothing to say.
        assert_eq!(note(&f), None);
        let e = f.ui.entries.iter_mut().find(|e| e.id == ID).unwrap();
        e.enabled = true;
        e.runs = RunMode::Contained;
        f.ui.note_later(ID, false);
        assert_eq!(note(&f), Some(words::allowed_access_later(Some("Vulpes"))));
        // The line follows what the app's row offers.
        let later = Some(words::allowed_access_later(Some("Vulpes")));
        let starting = Some(words::allowed_access_restarting(Some("Vulpes")));
        let counted = serde_json::json!({"delay_s": 4, "crash": 2, "of": 5});
        let none = serde_json::Value::Null;
        for (state, restart, line) in [
            ("running", &none, &later),
            ("starting", &none, &later),
            ("restarting", &counted, &later),
            ("restarting", &none, &starting),
            ("update-busy", &none, &None),
            ("update-waiting", &none, &None),
            ("updating", &none, &starting),
        ] {
            let state_fact = serde_json::Value::from(state);
            for (key, value) in [("state", state_fact), ("restart", restart.clone())] {
                f.ui.hub
                    .act(|r| r.publish(&format!("module.{ID}.{key}"), value));
            }
            let e = f.ui.entries.iter_mut().find(|e| e.id == ID).unwrap();
            e.note = None;
            f.ui.note_later(ID, false);
            assert_eq!(&note(&f), line, "{state} {restart}");
        }
        // Read again with no such copy: the line is gone.
        f.ui.refresh();
        assert_eq!(note(&f), None);
    }

    /// #1561: an Allow of saved secrets under a copy that connected without them says when
    /// it gets them, for as long as that is so: with its update when a swap restarts it (by
    /// itself, or on the **Review** this Allow is), else at its next start. No other line is
    /// replaced, and a stopped app gets none.
    #[test]
    fn an_allow_under_a_running_app_says_when_it_gets_its_saved_secrets() {
        use hideout_supervisor::words;
        let mut f = fx("secrets-later", &["secrets"]);
        let conn = connect_early(&mut f);
        let staged = std::sync::Arc::new(std::sync::Mutex::new(None));
        let read = staged.clone();
        f.ui = f.ui.with_updates(std::sync::Arc::new(move |id: &str| {
            (id == ID).then(|| *read.lock().unwrap()).flatten()
        }));
        let waits = |s: Option<Staged>| *staged.lock().unwrap() = s;
        let note = |f: &Fx| {
            let entry = f.ui.entries.iter().find(|e| e.id == ID).unwrap();
            entry.note.clone()
        };
        // An Allow with saved secrets ticked: they are sensitive, so never ticked by itself.
        let allow = |f: &mut Fx, how: Opener| {
            f.ui.open(ID, how);
            let d = f.ui.dialog.as_mut().unwrap();
            d.set_checked("secrets", true);
            for i in &mut d.items {
                i.confirmed = i.checked;
            }
            let a = d.allowed();
            f.ui.answer(PermAnswer::Allow(a)).unwrap();
        };
        // A state fact of the app changed: what the page re-reads on.
        let changed = |f: &mut Fx, state: &str| f.ui.sync(vec![Some(state.into())]);
        let later = Some(words::allowed_secrets_later(Some("Vulpes")));
        let with_update = Some(words::allowed_secrets_with_update(Some("Vulpes")));
        assert_eq!(
            with_update.as_deref(),
            Some("Allowed. Vulpes gets its saved secrets when it restarts for its update.")
        );
        allow(&mut f, Opener::Change);
        assert_eq!(note(&f), later);
        f.ui.refresh();
        assert_eq!(note(&f), later);
        // Review... with no update waiting (Access > Change...) restarts nothing.
        allow(&mut f, Opener::Review);
        assert_eq!(note(&f), later);
        // An update waiting for Review: that Allow swaps it, another one doesn't.
        waits(Some(Staged::OnReview));
        allow(&mut f, Opener::Review);
        assert_eq!(note(&f), with_update);
        allow(&mut f, Opener::Change);
        assert_eq!(note(&f), later);
        // Update ready, which swaps by itself: the line says so, and an Allow says it too.
        waits(Some(Staged::OnItsOwn));
        changed(&mut f, "update-busy");
        assert_eq!(note(&f), with_update);
        for how in [Opener::Change, Opener::Review] {
            allow(&mut f, how);
            assert_eq!(note(&f), with_update, "{how:?}");
        }
        // Not now on the update.
        waits(Some(Staged::OnReview));
        changed(&mut f, "update-waiting");
        assert_eq!(note(&f), later);
        // The update failed, or none waits any more.
        waits(Some(Staged::OnItsOwn));
        changed(&mut f, "update-busy");
        waits(None);
        changed(&mut f, "running");
        assert_eq!(note(&f), later);
        // Another line is never replaced.
        waits(Some(Staged::OnItsOwn));
        f.ui.note(ID, words::NOT_SAVED.into());
        changed(&mut f, "update-busy");
        assert_eq!(note(&f).as_deref(), Some(words::NOT_SAVED));
        allow(&mut f, Opener::Change);
        assert_eq!(note(&f), with_update);
        // The swap: the copy that was refused is gone, and so is the line.
        f.ui.hub.act(|r| r.disconnect(conn));
        changed(&mut f, "starting");
        assert_eq!(note(&f), None);
        allow(&mut f, Opener::Change);
        assert_eq!(note(&f), None);
    }

    /// #1561: a line never shows an app's id. An app whose only name is its id is "this app".
    #[test]
    fn an_app_with_no_name_is_never_called_by_its_id() {
        use crate::discover::words as found;
        use hideout_supervisor::words;
        // The same lines with a name, as they were, and with none.
        let table = [
            (
                found::updated_after(Some("Art"), true, true),
                "Updated Art. It stays off until you choose what it may do.",
                found::updated_after(None, true, true),
                "Updated the app. It stays off until you choose what it may do.",
            ),
            (
                found::updated_after(Some("Art"), false, true),
                "Updated Art. Choose what it may do.",
                found::updated_after(None, false, true),
                "Updated the app. Choose what it may do.",
            ),
            (
                found::updated_after(Some("Art"), false, false),
                "Updated Art.",
                found::updated_after(None, false, false),
                "Updated the app.",
            ),
            (
                found::updated_after(Some("Art"), true, false),
                "Updated Art. It's off until you turn it on.",
                found::updated_after(None, true, false),
                "Updated the app. It's off until you turn it on.",
            ),
            (
                found::secrets_before_no_page(Some("Art")),
                " Hideout can't be sure it's the same app (for example, an update put it in a \
                 new folder), so it won't use secrets saved before. If you saved any, set them \
                 up again in Art. If you go back to the earlier one, you'll need to enter them \
                 again.",
                found::secrets_before_no_page(None),
                " Hideout can't be sure it's the same app (for example, an update put it in a \
                 new folder), so it won't use secrets saved before. If you saved any, set them \
                 up again in the app. If you go back to the earlier one, you'll need to enter \
                 them again.",
            ),
            (
                words::permissions_unread(Some("Art")),
                "Hideout couldn't read Art's permissions. Try again in a moment. If it keeps \
                 happening, choose Quit Hideout in the tray menu, then open Hideout again.",
                words::permissions_unread(None),
                "Hideout couldn't read this app's permissions. Try again in a moment. If it \
                 keeps happening, choose Quit Hideout in the tray menu, then open Hideout again.",
            ),
        ];
        for (named, says, nameless, says_nameless) in table {
            assert_eq!(named, says);
            assert_eq!(nameless, says_nameless);
        }

        let mut f = fx_from("noname", |exe| {
            let named = manifest(exe, &["secrets"]);
            named.replace("name = \"Vulpes\"", &format!("name = \"{ID}\""))
        });
        connect_early(&mut f);
        assert_eq!(f.ui.name_of(ID), None);
        assert_eq!(f.ui.name_of("com.example.idonly"), None);
        let note = |f: &Fx| {
            let entry = f.ui.entries.iter().find(|e| e.id == ID).unwrap();
            entry.note.clone().unwrap()
        };
        // Saved secrets are sensitive, so they are ticked by hand.
        f.ui.open(ID, Opener::Change);
        let d = f.ui.dialog.as_mut().unwrap();
        d.set_checked("secrets", true);
        for i in &mut d.items {
            i.confirmed = i.checked;
        }
        let a = d.allowed();
        f.ui.answer(PermAnswer::Allow(a)).unwrap();
        assert_eq!(note(&f), words::allowed_secrets_later(None));
        assert!(note(&f).starts_with("Allowed. This app is running"));
        // The app list can't be read, so the dialog can't open.
        std::fs::write(f.home.join("inventory.json"), "not json").unwrap();
        f.ui.open(ID, Opener::Change);
        assert!(f.ui.dialog.is_none());
        assert_eq!(note(&f), words::permissions_unread(None));
        assert!(!note(&f).contains(ID), "{}", note(&f));
    }

    /// What a list item says about its live stream reaches the dialog and the app's page
    /// (#1634), for an item that waits and for an allowed one.
    #[test]
    fn a_live_streams_class_and_line_reach_the_dialog_and_the_app_page() {
        use hideout_registry::permission::ChannelClass as R;
        const OPEN: &str = "channel.open:fennec/art";
        const UNKNOWN: &str = "Sensitive. Unknown data from another app. Hideout can't say what \
                               this stream carries.";
        let f = fx("stream-carried", &[OPEN]);
        // The app it comes from isn't installed.
        let d = build_dialog(&f.home, ID, None).unwrap();
        let i = d.items.iter().find(|i| i.raw == OPEN).unwrap();
        let s = i.stream.as_ref().unwrap();
        assert_eq!(
            (s.class, s.carries.as_str(), s.from.as_str()),
            (ChannelClass::Unknown, UNKNOWN, "another app")
        );
        assert!(i.sensitive && !i.checked && i.group == Group::Sensitive);

        for (said, class, carries) in [
            (R::Normal, ChannelClass::Normal, "It carries: Colours"),
            (
                R::Sensitive,
                ChannelClass::Sensitive,
                "Sensitive. It carries: Names",
            ),
            (
                R::Keys,
                ChannelClass::Keys,
                "Sensitive. It carries: Every key",
            ),
            (R::Unknown, ChannelClass::Unknown, UNKNOWN),
        ] {
            for allowed in [false, true] {
                let mut v = view(&f);
                let item = v.listing.items.iter_mut().find(|i| i.raw == OPEN).unwrap();
                item.channel = Some(said);
                item.carries = Some(carries.into());
                if allowed {
                    v.granted = std::mem::take(&mut v.listing.items);
                    v.pending.clear();
                }
                let section = section_for(ID, &v, false).unwrap();
                let row = section.items.iter().find(|i| i.raw == OPEN).unwrap();
                assert_eq!(row.stream.as_ref().map(|s| s.class), Some(class));
                assert_eq!(row.group, Group::Sensitive);
                let under = section.row_line(row).unwrap();
                assert_eq!(under.lines().next(), Some(carries), "{under}");
            }
        }
    }

    /// #1534: turning off a permission to open or offer a live stream says a stream already
    /// coming may stay open; turning off anything else doesn't. When the app also keeps saved
    /// secrets it read, one line says both.
    #[test]
    fn turning_a_live_stream_permission_off_says_a_stream_may_stay_open() {
        const OPEN: &str = "channel.open:fennec/art";
        const OFFER: &str = "channel.offer:previews";
        const ALL: [&str; 4] = [OPEN, OFFER, "secrets", "hub.notify"];
        const SAID: &str = "Turned off. A live stream already coming from an app may stay open until that app stops.";
        let mut f = fx("live-stream", &ALL);
        let again = |f: &mut Fx| {
            f.ui.open(ID, Opener::Change);
            let d = f.ui.dialog.as_mut().unwrap();
            for raw in ALL {
                d.set_checked(raw, true);
            }
            for i in &mut d.items {
                i.confirmed = i.checked;
            }
            let a = d.allowed();
            f.ui.answer(PermAnswer::Allow(a));
            assert_eq!(view(f).granted.len(), ALL.len());
        };
        let note = |f: &Fx| {
            let entry = f.ui.entries.iter().find(|e| e.id == ID).unwrap();
            entry.note.clone()
        };
        allow_all(&mut f, Opener::TurnOn).unwrap();
        again(&mut f);

        f.ui.turn_off(ID, "hub.notify");
        assert_eq!(note(&f), None);
        for raw in [OPEN, OFFER] {
            f.ui.turn_off(ID, raw);
            assert_eq!(note(&f).as_deref(), Some(SAID), "{raw}");
        }
        again(&mut f);
        assert_eq!(note(&f), None);
        f.ui.turn_all_off(ID);
        assert!(view(&f).granted.is_empty());
        assert_eq!(note(&f).as_deref(), Some(SAID));
        f.ui.turn_all_off(ID);
        assert_eq!(note(&f), None);

        // Not saved (another writer holds the list): the same sentence follows that note.
        again(&mut f);
        let lock = f.home.join("inventory.lock");
        std::fs::write(&lock, "").unwrap();
        f.ui.turn_off(ID, "hub.notify");
        assert_eq!(
            note(&f).as_deref(),
            Some(hideout_supervisor::words::NOT_SAVED)
        );
        f.ui.turn_off(ID, OPEN);
        assert_eq!(
            note(&f),
            Some(hideout_supervisor::words::not_saved_live_stream(
                false,
                Some("Vulpes")
            ))
        );
        std::fs::remove_file(&lock).unwrap();

        let config = f.home.join("hideout.toml");
        let mut text = std::fs::read_to_string(&config).unwrap_or_default();
        text.push_str("\n[supervisor]\nappcontainer = true\n");
        std::fs::write(&config, text).unwrap();
        again(&mut f);
        let running = serde_json::Value::from("running");
        f.ui.hub
            .act(|r| r.publish(&format!("module.{ID}.state"), running));
        std::fs::write(&lock, "").unwrap();
        f.ui.turn_all_off(ID);
        assert_eq!(
            note(&f),
            Some(hideout_supervisor::words::not_saved_live_stream(
                true,
                Some("Vulpes")
            ))
        );
        std::fs::remove_file(&lock).unwrap();
        f.ui.turn_all_off(ID);
        assert_eq!(
            note(&f).as_deref(),
            Some("Turned off. Vulpes keeps anything it already read until it stops. A live stream already coming from an app may stay open until that app stops.")
        );
    }

    /// #1561: a turn-off that couldn't be saved says what the running app keeps, and leaves the
    /// item's Turn off drawn, so "turn it off again" can be done and is then saved.
    #[test]
    fn an_unsaved_turn_off_says_what_is_kept_and_leaves_turn_off_there() {
        use hideout_shell::egui;
        let mut f = fx("unsaved-keeps", &["secrets", "hub.notify"]);
        let config = f.home.join("hideout.toml");
        let mut text = std::fs::read_to_string(&config).unwrap_or_default();
        text.push_str("\n[supervisor]\nappcontainer = true\n");
        std::fs::write(&config, text).unwrap();
        allow_all(&mut f, Opener::TurnOn).unwrap();
        let running = serde_json::Value::from("running");
        f.ui.hub
            .act(|r| r.publish(&format!("module.{ID}.state"), running));
        let note = |f: &Fx| {
            let entry = f.ui.entries.iter().find(|e| e.id == ID).unwrap();
            entry.note.clone()
        };
        // The Turn off buttons of the page's section, by their accessible names.
        let buttons = |f: &Fx| -> Vec<String> {
            let entry = f.ui.entries.iter().find(|e| e.id == ID).unwrap();
            let s = section_for(ID, &entry.view, entry.contains).unwrap();
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let t = hideout_shell::theme::tokens(true);
            let out = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    hideout_shell::permission_dialog_ui::section_ui(ui, &t, &s, true);
                });
            });
            let nodes = out.platform_output.accesskit_update.unwrap().nodes;
            nodes
                .iter()
                .filter_map(|(_, n)| n.label())
                .filter(|l| l.starts_with("Turn off: "))
                .map(str::to_string)
                .collect()
        };
        let before = buttons(&f);
        assert_eq!(before.len(), 2, "{before:?}");

        let lock = f.home.join("inventory.lock");
        std::fs::write(&lock, "").unwrap();
        for _ in 0..2 {
            f.ui.turn_off(ID, "secrets");
            assert_eq!(
                note(&f),
                Some(hideout_supervisor::words::not_saved_keeps_read(Some(
                    "Vulpes"
                )))
            );
            assert_eq!(buttons(&f), before);
        }
        std::fs::remove_file(&lock).unwrap();
        f.ui.turn_off(ID, "secrets");
        assert!(!view(&f).granted.iter().any(|i| i.raw == "secrets"));
        assert_eq!(buttons(&f).len(), 1);
    }

    /// An app that only starts on demand goes Idle after Allow, so its button is plain "Allow".
    #[test]
    fn an_on_demand_app_says_plain_allow() {
        let mut f = fx_from("ondemand", |exe| {
            format!(
                "{}[activation]
on = [\"open\", \"call\"]
",
                manifest(exe, &["screens.write"])
            )
        });
        f.ui.open(ID, Opener::TurnOn);
        let d = f.ui.dialog.clone().unwrap();
        assert!(!d.view.starts);
        assert_eq!(d.allow_label(), "Allow 1");
    }

    /// #1517: in safe mode the dialog's button never says "start" and no copy is taken over.
    /// An open copy gets the line that says it is left alone. Not held: as before.
    #[test]
    fn a_held_app_gets_plain_allow_and_no_hand_over() {
        struct Open;
        impl crate::handover::Standalone for Open {
            fn seen(&self, _: &str) -> crate::handover::Seen {
                crate::handover::Seen::Standalone
            }
            fn ask_to_quit(&self, _: &str) -> bool {
                panic!("a held app's own copy is never closed")
            }
        }
        for held in [true, false] {
            let mut f = fx(&format!("held-{held}"), &["screens.write"]);
            f.ui =
                f.ui.with_standalone(std::sync::Arc::new(Open))
                    .with_held(std::sync::Arc::new(move |id: &str| held && id == ID));
            f.ui.open(ID, Opener::TurnOn);
            let d = f.ui.dialog.clone().unwrap();
            assert_eq!((d.view.starts, d.view.handover), (!held, !held));
            assert_eq!(d.view.held_copy_open, held);
            let line = d.handover_line().expect("a line for the open copy");
            if held {
                assert_eq!(d.allow_label(), "Allow 1");
                assert_eq!(line, hideout_supervisor::words::held_copy_open("Vulpes"));
            } else {
                assert_eq!(d.allow_label(), "Allow and start");
                assert_eq!(line, hideout_shell::handover::dialog_line("Vulpes"));
            }
            let done = f.ui.answer(PermAnswer::Allow(d.allowed())).unwrap();
            assert_eq!((done.then, done.handover), (Then::TurnOn, !held));
        }
    }

    /// #1517: a hand-over note made before the hold (a search round changed, or Stop finding)
    /// is not drawn while held, so no "Start again" is offered. It is back when the hold lifts.
    #[test]
    fn a_held_app_shows_no_hand_over_note_until_the_hold_lifts() {
        use hideout_shell::egui;
        let held = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let mut f = fx("held-note", &["screens.write"]);
        let read = held.clone();
        f.ui = f.ui.with_held(std::sync::Arc::new(move |id: &str| {
            id == ID && read.load(std::sync::atomic::Ordering::SeqCst)
        }));
        f.ui.stays(ID, false);
        let again = hideout_shell::handover::start_again_label(Some("Vulpes"));
        for hold in [true, false] {
            held.store(hold, std::sync::atomic::Ordering::SeqCst);
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let t = hideout_shell::theme::tokens(true);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 700.0),
                )),
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| f.ui.top(ui, &t));
            });
            let nodes = out.platform_output.accesskit_update.unwrap().nodes;
            let shown = nodes.iter().any(|(_, n)| n.label() == Some(again.as_str()));
            assert_eq!(shown, !hold, "held: {hold}");
        }
        assert_eq!(f.ui.handover_notes.len(), 1, "kept");
    }

    /// #1529: the dialog and the section are built from the containment setting and from what
    /// is allowed now.
    #[test]
    fn the_dialog_and_section_follow_the_setting_and_what_is_allowed() {
        let mut f = fx("reach", &["net", "screens.write"]);
        let reach = |held, online| Reach { held, online };
        f.ui.open(ID, Opener::TurnOn);
        let d = f.ui.dialog.as_mut().unwrap();
        assert_eq!(d.reach, reach(Held::Off, false));
        d.set_checked("net", true);
        d.items
            .iter_mut()
            .find(|i| i.raw == "net")
            .unwrap()
            .confirmed = true;
        let a = d.allowed();
        f.ui.answer(PermAnswer::Allow(a)).unwrap();
        assert_eq!(view(&f).granted.len(), 2);
        assert_eq!(section_for(ID, &view(&f), false).unwrap().held, Held::Off);
        let s = section_for(ID, &view(&f), true).unwrap();
        assert_eq!(s.held, Held::Outside);

        // The setting on, as the file says it.
        let config = f.home.join("hideout.toml");
        let mut text = std::fs::read_to_string(&config).unwrap_or_default();
        text.push_str("\n[supervisor]\nappcontainer = true\n");
        std::fs::write(&config, text).unwrap();
        f.ui.open(ID, Opener::Change);
        let d = f.ui.dialog.as_ref().unwrap();
        assert_eq!(d.reach, reach(Held::Outside, true));
        f.ui.dialog = None;
        f.ui.turn_off(ID, "net");
        f.ui.open(ID, Opener::Change);
        let d = f.ui.dialog.as_ref().unwrap();
        assert_eq!(d.reach, reach(Held::Contained, false));
        let s = section_for(ID, &view(&f), true).unwrap();
        assert_eq!(s.held, Held::Contained);
        // The app still asks for the network: no promise about this PC.
        assert!(!f.ui.dialog.as_ref().unwrap().stays_local());

        // The setting on, but the app is seen running as an ordinary program: how it runs
        // counts. This test process stands in for the app; nothing is started.
        #[cfg(windows)]
        {
            use hideout_supervisor::instances::{Instances, Left, Record};
            let mut running = runs_here();
            let mut check = |record: &Record, held: Held| {
                let mut i = Instances::default();
                i.modules.insert(ID.into(), record.clone());
                i.save(&f.home).unwrap();
                f.ui.dialog = None;
                f.ui.open(ID, Opener::Change);
                let d = f.ui.dialog.as_ref().unwrap();
                assert_eq!(d.reach, reach(held, false));
                assert!(!d.stays_local());
            };
            check(&running, Held::Outside);
            // #1534: a record that identifies nothing reads as not checked, never as limited;
            // so does one left behind.
            running.started = None;
            check(&running, Held::Unchecked);
            running.leave(Left::Unidentified, hideout_supervisor::win::filetime_now());
            check(&running, Held::UncheckedEarlier);
        }
    }

    /// A record naming this test process as the running instance of an app.
    #[cfg(windows)]
    fn runs_here() -> hideout_supervisor::instances::Record {
        let me = hideout_supervisor::win::Process::open(std::process::id()).unwrap();
        hideout_supervisor::instances::Record {
            instance: 1,
            pid: std::process::id(),
            started: Some(me.started().unwrap()),
            token: "t".into(),
            exe: me.image().unwrap(),
            sha256: "00".into(),
            job: String::new(),
            image: Some(me.native_image().unwrap()),
            earlier: None,
            version: None,
        }
    }

    /// #1529: asking an AI service counts as reaching out: no promise about this PC.
    #[test]
    fn an_ai_service_allowed_counts_as_online() {
        allowed_counts_as_online("reachai", "ai.ask:chat");
    }

    /// #1529: so does making pictures.
    #[test]
    fn making_pictures_allowed_counts_as_online() {
        allowed_counts_as_online("reachimage", "image.generate");
    }

    /// With only `raw` speaking against it, the dialog drops the promise while the app asks for
    /// `raw`, and still does once it is allowed.
    fn allowed_counts_as_online(tag: &str, raw: &str) {
        let mut f = fx(tag, &[raw, "screens.write"]);
        // Kept off the network, so only `raw` speaks against the promise.
        let config = f.home.join("hideout.toml");
        let mut text = std::fs::read_to_string(&config).unwrap_or_default();
        text.push_str(
            "
[supervisor]
appcontainer = true
",
        );
        std::fs::write(&config, text).unwrap();
        f.ui.open(ID, Opener::TurnOn);
        let d = f.ui.dialog.as_mut().unwrap();
        assert!(!d.stays_local());
        d.set_checked(raw, true);
        d.items.iter_mut().find(|i| i.raw == raw).unwrap().confirmed = true;
        let a = d.allowed();
        f.ui.answer(PermAnswer::Allow(a)).unwrap();
        assert_eq!(view(&f).granted.len(), 2);
        f.ui.dialog = None;
        f.ui.open(ID, Opener::Change);
        let d = f.ui.dialog.as_ref().unwrap();
        assert!(d.reach.online);
        assert!(!d.stays_local());
    }

    /// #1529: the two permissions the line under a kept app's list quotes are quoted as their
    /// rows read.
    #[test]
    fn the_limits_line_quotes_the_rows_as_they_read() {
        let mut f = fx("reachlabels", &["files", "net"]);
        let config = f.home.join("hideout.toml");
        let mut text = std::fs::read_to_string(&config).unwrap_or_default();
        text.push_str("\n[supervisor]\nappcontainer = true\n");
        std::fs::write(&config, text).unwrap();
        f.ui.open(ID, Opener::TurnOn);
        let d = f.ui.dialog.as_ref().unwrap();
        let line = d.limits_line().unwrap();
        assert_eq!(d.items.len(), 2);
        for i in &d.items {
            assert!(
                line.contains(&format!("\u{201c}{}\u{201d}", i.line)),
                "{:?} in {line:?}",
                i.line
            );
        }
    }

    #[test]
    fn counts_agree_and_the_status_line_follows_the_item() {
        let mut f = fx(
            "counts",
            &["facts.write:keyboard.*", "screens.write", "modules.manage"],
        );
        f.ui.open(ID, Opener::TurnOn);
        let d = f.ui.dialog.clone().unwrap();
        let never = d.items.iter().filter(|i| !i.allowable).count();
        assert_eq!(never, 1);
        assert_eq!(d.items.len(), 3);
        assert!(d
            .intro()
            .starts_with("Vulpes asks for these 3 things. 1 can't be allowed."));
        assert_eq!(d.all_label(), "All 2");
        assert_eq!(d.allow_label(), "Allow and start");
        allow_all(&mut f, Opener::TurnOn).unwrap();
        // Allowed: no line about empty tiles.
        let s = section_for(ID, &view(&f), false).unwrap();
        assert!(s.note.is_none());
        // Off: the line shows, and it goes again when the item is allowed through Change.
        f.ui.turn_off(ID, "facts.write:keyboard.*");
        let s = section_for(ID, &view(&f), false).unwrap();
        assert_eq!(
            s.note.as_deref(),
            Some("Vulpes can't share its status. Its tiles stay empty.")
        );
        f.ui.open(ID, Opener::Change);
        let a = f.ui.dialog.as_mut().unwrap();
        a.set_checked("facts.write:keyboard.*", true);
        let a = a.allowed();
        f.ui.answer(PermAnswer::Allow(a)).unwrap();
        assert!(section_for(ID, &view(&f), false).unwrap().note.is_none());
    }

    #[test]
    fn the_allowed_line_follows_who_allowed_it() {
        let f = fx("by", &["hub.notify"]);
        let v = view(&f);
        let list = v.listing.code().to_string();
        let mut reg = Registry::open_from_env(&f.home).unwrap();
        reg.approve_listed(
            ID,
            &list,
            &["hub.notify".to_string()],
            &[],
            NOW,
            "cli",
            false,
        )
        .unwrap();
        let v = view(&f);
        assert_eq!(header_kind(&v, false, false), Some(HeaderKind::Cli));
        assert_eq!(
            section_for(ID, &v, false).unwrap().allowed_on.as_deref(),
            Some("Allowed from the command line on 13 Nov 2026")
        );
    }

    #[test]
    fn a_changed_list_marks_the_new_item_and_names_the_dropped_one() {
        let mut f = fx("marks", &["hub.notify", "screens.write"]);
        f.ui.open(ID, Opener::TurnOn);
        let shown = f.ui.dialog.clone().unwrap();
        std::fs::write(
            f.folder.join("module.toml"),
            manifest(&f.exe, &["hub.notify", "lighting.lease"]),
        )
        .unwrap();
        Registry::open(&f.home, false)
            .unwrap()
            .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
            .unwrap();
        assert!(f.ui.answer(PermAnswer::Allow(shown.allowed())).is_none());
        let d = f.ui.dialog.clone().unwrap();
        assert_ne!(d.code, shown.code);
        let new: Vec<_> = d
            .items
            .iter()
            .filter(|i| i.new)
            .map(|i| &i.raw[..])
            .collect();
        assert_eq!(new, ["lighting.lease"]);
        let gone = shown
            .items
            .iter()
            .find(|i| i.raw == "screens.write")
            .unwrap();
        assert_eq!(d.removed.len(), 1);
        assert_eq!(d.removed[0], gone.line);
        assert!(d
            .reason_lines()
            .contains(&format!("No longer asked: {}", gone.line)));
    }

    /// Allows two items, then a signed update (same folder, attested) brings a bigger manifest.
    fn updated_with_more(tag: &str, more: &[&str]) -> Fx {
        let mut f = fx(tag, &["hub.notify", "screens.write"]);
        allow_all(&mut f, Opener::TurnOn).unwrap();
        unkey(&f);
        std::fs::write(&f.exe, b"program v2").unwrap();
        let mut perms = vec!["hub.notify", "screens.write"];
        perms.extend_from_slice(more);
        std::fs::write(f.folder.join("module.toml"), manifest(&f.exe, &perms)).unwrap();
        let mut reg = Registry::open(&f.home, false).unwrap();
        reg.register_adopted(&f.folder, NOW, &|_, _| Ok(()))
            .unwrap();
        reg.attest_update(ID, "1.1.0", "updater", NOW).unwrap();
        f.ui.refresh();
        f
    }

    fn more_header(f: &Fx) -> Option<HeaderKind> {
        header_kind(&view(f), true, true)
    }

    /// Rebuild R6: a dev-folder rebuild that asks for more reads as a new build, counts the
    /// new things, and says the app runs with what was allowed until then.
    #[test]
    fn a_dev_rebuild_that_asks_for_more_gets_the_new_build_header_and_history_line() {
        let f = updated_with_more("more-dev", &["provide:a.read", "provide:a.set"]);
        let mut v = view(&f);
        // An update by the installer still reads as an update.
        assert_eq!(header_kind(&v, true, true), Some(HeaderKind::More));
        v.bound.as_mut().unwrap().attested.last_mut().unwrap().by =
            hideout_registry::dev_folder::DEV_ATTESTED_BY.into();
        assert_eq!(header_kind(&v, true, true), Some(HeaderKind::MoreBuild));
        // Off: no header, as for an update. A void still wins.
        assert_eq!(header_kind(&v, false, true), None);
        let p = asked_pending(&v);
        let h = header(
            HeaderKind::MoreBuild,
            ID,
            "Vulpes",
            Some((p.len(), &p[0].line)),
        );
        assert_eq!(h.title, "Vulpes has 2 things waiting for your OK");
        assert_eq!(h.body, "It runs with what you allowed until then.");
        assert_eq!(h.review, "Review\u{2026}");
        let one = header(HeaderKind::MoreBuild, ID, "Vulpes", Some((1, "x")));
        assert_eq!(one.title, "Vulpes has 1 thing waiting for your OK");
        assert!(!one.title.contains("new build asks"));
        // The history says what the plan's Details line says.
        let s = section_for(ID, &v, false).unwrap();
        let last = s.history.last().unwrap();
        assert!(
            last.starts_with("New build on ")
                && last.ends_with("What you allowed stayed; 2 things still wait for you."),
            "{:?}",
            s.history
        );
    }

    /// An item left unanswered earlier plus a plain rebuild (no growth) must not read as growth.
    #[test]
    fn a_dev_rebuild_with_only_leftover_pending_items_does_not_claim_growth() {
        // Allow only `hub.notify`; `screens.write` stays pending (neither chosen nor declined).
        let mut f = fx("leftover-dev", &["hub.notify", "screens.write"]);
        allow_all(&mut f, Opener::TurnOn).unwrap();
        let mut reg = Registry::open(&f.home, false).unwrap();
        let _ = &mut reg;
        f.ui.refresh();
        let mut v = view(&f);
        // Leave one item pending, as an earlier partial Allow would have.
        // Leave one item unanswered, as an earlier partial Allow would have.
        let mut left = v.granted.remove(0);
        left.state = ItemState::Asked;
        let item = left.raw.clone();
        v.listing.items.push(left);
        v.pending = vec![item];
        let at = v.bound.as_ref().unwrap().at.clone();
        v.bound
            .as_mut()
            .unwrap()
            .attested
            .push(hideout_registry::inventory::Attestation {
                from_sha256: "a".into(),
                to_sha256: "b".into(),
                from_path: String::new(),
                to_path: String::new(),
                version: "1.0.0".into(),
                at,
                by: hideout_registry::dev_folder::DEV_ATTESTED_BY.into(),
                held_back: false,
            });
        assert_eq!(header_kind(&v, true, true), Some(HeaderKind::MoreBuild));
        let p = asked_pending(&v);
        assert_eq!(p.len(), 1);
        let h = header(
            HeaderKind::MoreBuild,
            ID,
            "Vulpes",
            Some((p.len(), &p[0].line)),
        );
        assert_eq!(h.title, "Vulpes has 1 thing waiting for your OK");
        assert!(!h.title.contains("new build asks"));
        let s = section_for(ID, &v, false).unwrap();
        let last = s.history.last().unwrap();
        assert!(last.ends_with("1 thing still waits for you."), "{last}");
        assert!(!last.contains("asks for"), "{last}");
    }

    #[test]
    fn an_update_that_asks_for_more_gets_the_more_header_and_allow_only_adds() {
        let mut f = updated_with_more("more", &["provide:a.read", "provide:a.set"]);
        let v = view(&f);
        assert!(v.void.is_none());
        assert_eq!(v.granted.len(), 2, "the kept grant stays");
        assert_eq!(more_header(&f), Some(HeaderKind::More));
        // The module being off shows no header (Turn on goes through the dialog instead).
        assert_eq!(header_kind(&v, false, true), None);
        // The header counts the new things and quotes the first one in dialog order.
        let p = asked_pending(&v);
        assert_eq!(p.len(), 2);
        let h = header(HeaderKind::More, ID, "Vulpes", Some((p.len(), &p[0].line)));
        assert_eq!(h.title, "Vulpes's update asks for more");
        assert!(h
            .body
            .starts_with("Its update asks for 2 new things, like \u{201c}"));
        // Section: pending says Waits, the kept grant says Allowed; the history says so.
        let s = section_for(ID, &v, false).unwrap();
        let word = |raw: &str| s.items.iter().find(|i| i.raw == raw).unwrap().word;
        assert_eq!(word("provide:a.read"), ItemWord::Waits);
        assert_eq!(word("hub.notify"), ItemWord::Allowed);
        assert_eq!(
            s.history,
            ["Updated to 1.1.0 on 13 Nov 2026. Your OK stayed; 2 new things wait for it."]
        );
        // Review: only the unanswered items, all New, with the More reason.
        f.ui.open(ID, Opener::More);
        let d = f.ui.dialog.clone().unwrap();
        assert_eq!(d.reason, Some(Reason::More));
        assert_eq!(d.title(), "Let Vulpes do more?");
        assert_eq!(d.items.len(), 2);
        assert!(d.items.iter().all(|i| i.new && i.checked));
        assert!(d.items[0].said().ends_with(", new, checked"));
        assert_eq!(
            d.reason_lines()[1],
            "What you allowed before stays allowed."
        );
        // Allow one of the two: nothing is revoked, the other is declined, the header is gone.
        let mut d2 = d.clone();
        d2.set_checked("provide:a.set", false);
        let done = f.ui.answer(PermAnswer::Allow(d2.allowed())).unwrap();
        assert_eq!(done.then, Then::Nothing);
        let v = view(&f);
        let mut granted: Vec<_> = v.granted.iter().map(|g| g.raw.clone()).collect();
        granted.sort();
        assert_eq!(
            granted,
            ["hub.notify", "provide:a.read", "screens.write"],
            "grew by exactly the chosen item"
        );
        assert_eq!(more_header(&f), None);
        // The old grants never went back to pending, and the binding stayed (growth-only).
        let reg = Registry::open_from_env(&f.home).unwrap();
        let m = &reg.inventory.modules[ID];
        assert!(m.pending_permissions.is_empty());
        assert!(m.bound.as_ref().is_some_and(|b| !b.void));
        // The declined one says Off now, and the history is back to plain.
        let s = section_for(ID, &v, false).unwrap();
        assert_eq!(
            s.items
                .iter()
                .find(|i| i.raw == "provide:a.set")
                .unwrap()
                .word,
            ItemWord::Off
        );
        assert_eq!(
            s.history,
            ["Updated to 1.1.0 on 13 Nov 2026. Your OK stayed."]
        );
        // A declined item never brings the header back; Change opens without New marks.
        f.ui.open(ID, Opener::Change);
        let d = f.ui.dialog.clone().unwrap();
        assert_eq!(d.reason, None);
        assert!(d.items.iter().all(|i| !i.new));
    }

    #[test]
    fn one_new_thing_reads_in_the_singular_and_a_void_update_says_changed() {
        let f = updated_with_more("one", &["provide:a.read"]);
        let v = view(&f);
        let p = asked_pending(&v);
        let h = header(HeaderKind::More, ID, "Vulpes", Some((1, &p[0].line)));
        assert!(h.body.starts_with("Its update asks for one new thing: "));
        assert_eq!(
            section_for(ID, &v, false).unwrap().history[0],
            "Updated to 1.1.0 on 13 Nov 2026. Your OK stayed; 1 new thing waits for it."
        );
        // The program then changes without a signed update: Changed wins over More.
        unkey(&f);
        std::fs::write(&f.exe, b"another program").unwrap();
        Registry::open_from_env(&f.home)
            .unwrap()
            .void_if_changed(ID, NOW)
            .unwrap();
        assert_eq!(more_header(&f), Some(HeaderKind::Changed));
    }

    #[test]
    fn a_smaller_update_drops_only_the_item_no_longer_asked_and_shows_no_header() {
        let mut f = fx("less", &["hub.notify", "screens.write"]);
        allow_all(&mut f, Opener::TurnOn).unwrap();
        unkey(&f);
        std::fs::write(&f.exe, b"program v2").unwrap();
        std::fs::write(
            f.folder.join("module.toml"),
            manifest(&f.exe, &["hub.notify"]),
        )
        .unwrap();
        let mut reg = Registry::open(&f.home, false).unwrap();
        reg.register_adopted(&f.folder, NOW, &|_, _| Ok(()))
            .unwrap();
        reg.attest_update(ID, "1.1.0", "updater", NOW).unwrap();
        f.ui.refresh();
        let v = view(&f);
        assert!(v.void.is_none());
        let granted: Vec<_> = v.granted.iter().map(|g| g.raw.clone()).collect();
        assert_eq!(granted, ["hub.notify"], "the remaining grant stays");
        assert!(asked_pending(&v).is_empty());
        assert_eq!(more_header(&f), None);
    }

    #[test]
    fn nothing_asked_more_means_no_header() {
        let f = updated_with_more("quiet", &[]);
        assert_eq!(more_header(&f), None);
        let s = section_for(ID, &view(&f), false).unwrap();
        assert_eq!(
            s.history,
            ["Updated to 1.1.0 on 13 Nov 2026. Your OK stayed."]
        );
    }

    #[test]
    fn not_now_hides_the_header_until_the_list_changes() {
        let mut f = updated_with_more("notnow", &["provide:a.read"]);
        let code = view(&f).listing.code().to_string();
        f.ui.hidden
            .push((ID.into(), HeaderKind::More, code.clone()));
        let shown = |f: &Fx| {
            let v = view(f);
            header_kind(&v, true, true).filter(|k| {
                !f.ui
                    .hidden
                    .iter()
                    .any(|(i, h, c)| i == ID && h == k && c == v.listing.code())
            })
        };
        assert_eq!(shown(&f), None);
        // The next update asks for one more: a new list code, the header is back.
        let perms = [
            "hub.notify",
            "screens.write",
            "provide:a.read",
            "provide:a.set",
        ];
        std::fs::write(f.folder.join("module.toml"), manifest(&f.exe, &perms)).unwrap();
        Registry::open(&f.home, false)
            .unwrap()
            .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
            .unwrap();
        assert_ne!(view(&f).listing.code(), code);
        assert_eq!(shown(&f), Some(HeaderKind::More));
        // Not now in the dialog writes nothing and leaves Waits.
        f.ui.open(ID, Opener::More);
        f.ui.answer(PermAnswer::NotNow);
        assert!(f.ui.dialog.is_none());
        assert_eq!(view(&f).pending.len(), 2);
    }

    #[test]
    fn the_more_words_avoid_the_banned_ones() {
        let h = header(
            HeaderKind::More,
            ID,
            "Foxglove",
            Some((3, "Pause your live wallpaper")),
        );
        let d = PermDialog {
            id: ID.into(),
            name: "Foxglove".into(),
            code: "0".into(),
            path: String::new(),
            args: Vec::new(),
            one_run: None,
            items: Vec::new(),
            reason: Some(Reason::More),
            keyboard: None,
            keep: None,
            removed: Vec::new(),
            same_place: false,
            view: Default::default(),
            reach: Reach::default(),
            error: None,
        };
        let mut all = vec![h.title, h.body, d.title()];
        all.extend(d.reason_lines());
        all.push(hideout_shell::permission_dialog::WAITS.to_string());
        for t in all {
            let t = t.to_lowercase();
            for bad in ["program", "provide", "method", "palette", "look ", "effect"] {
                assert!(!t.contains(bad), "{t} says {bad}");
            }
        }
    }

    #[test]
    fn the_gpu_manager_words_avoid_the_banned_ones() {
        let (g, line, sensitive) = hideout_registry::permission::describe("provide:gpu.*");
        assert_eq!(g, hideout_registry::permission::Group::Sensitive);
        let item = ListItem {
            stream: None,
            raw: "provide:gpu.*".into(),
            line,
            group: Group::Sensitive,
            allowable: true,
            sensitive,
            reason: None,
            checked: false,
            confirmed: false,
            new: false,
            before: false,
            asked: false,
            kept: false,
        };
        assert!(item.sensitive);
        let said = item.said();
        let confirm = item.confirm_line("Gpu Helper");
        for t in [item.line.clone(), said, confirm] {
            let t = t.to_lowercase();
            for bad in [
                "program", "provide", "method", "palette", "look ", "effect", "broker",
            ] {
                assert!(!t.contains(bad), "{t} says {bad}");
            }
        }
    }

    #[test]
    fn dates_read_in_words() {
        assert_eq!(date_words("2026-11-13T12:00:00Z"), "13 Nov 2026");
        assert_eq!(date_words("later"), "later");
    }

    /// The key (or the older folder choice) the app carries now.
    fn kept_of(f: &Fx) -> Option<hideout_registry::inventory::FollowFolder> {
        view(f).bound.and_then(|b| b.keyed.or(b.follow))
    }

    #[test]
    fn an_allow_in_the_dialog_keeps_the_ok_for_new_builds_with_no_box() {
        let mut f = fx("keep-dialog", &["hub.notify", "screens.write"]);
        f.ui.open(ID, Opener::TurnOn);
        let d = f.ui.dialog.clone().unwrap();
        assert_eq!(d.keep, Some(Keep::offered()));
        assert!(!d.allowed().keep, "the answer never carries a keep box");
        assert!(kept_of(&f).is_none());
        assert!(f.ui.answer(PermAnswer::Allow(d.allowed())).is_some());
        // N2: the key and the Allow both say the dialog wrote them.
        let b = view(&f).bound.expect("allowed");
        let key = b.keyed.clone().expect("carried");
        assert_eq!(key.by, "dialog");
        assert_eq!(b.by, "dialog");
        assert_eq!(key.file_name, "vulpes.exe");
        assert!(b.follow.is_none());
        // Turn off clears it and leaves the grants.
        let granted = view(&f).granted.len();
        f.ui.keep_off(ID);
        assert!(kept_of(&f).is_none());
        assert_eq!(view(&f).granted.len(), granted);
        // An older folder choice is replaced by the next Allow that adds something.
        f.ui.keep_confirm = None;
        f.ui.open_keep_confirm(ID);
        f.ui.answer_keep(KeepAnswer::Keep);
        legacy_follow(&f);
        assert!(view(&f).bound.unwrap().follow.is_some());
        readopt(
            &f,
            manifest(&f.exe, &["hub.notify", "screens.write", "lighting.lease"]),
        );
        f.ui.refresh();
        assert!(allow_all(&mut f, Opener::Header).is_some());
        let b = view(&f).bound.unwrap();
        assert!(b.keyed.is_some() && b.follow.is_none());
    }

    #[test]
    fn a_dialog_that_cannot_carry_the_allow_stores_no_key() {
        use hideout_registry::dev_folder::DevProbes;
        use hideout_registry::drive::SystemDrives;
        use hideout_registry::sync_root::{SyncAnswer, SyncProbe};
        #[derive(Clone, Copy)]
        struct Fake(SyncAnswer);
        impl SyncProbe for Fake {
            fn check(&self, _: &str) -> SyncAnswer {
                self.0
            }
        }
        for answer in [SyncAnswer::Synced, SyncAnswer::Unknown] {
            let f = fx("keep-no-key", &["hub.notify", "screens.write"]);
            let mut reg = Registry::open(&f.home, false).unwrap();
            reg.set_dev_probes(DevProbes {
                drives: std::sync::Arc::new(SystemDrives),
                sync: std::sync::Arc::new(Fake(answer)),
            });
            let v = reg.permission_view(ID).unwrap();
            assert!(matches!(
                keep_choice(&v).map(|k| k.is_refused()),
                Some(true)
            ));
            let list = v.listing.code().to_string();
            let granted: Vec<String> = v.pending.to_vec();
            reg.approve_listed(ID, &list, &granted, &[], NOW, "dialog", false)
                .unwrap();
            let b = reg.permission_view(ID).unwrap().bound.expect("allowed");
            assert!(b.keyed.is_none(), "{answer:?}: no key");
        }
    }

    /// An app that asks for nothing: its dialog Allow keys it, and the row then reads On.
    #[test]
    fn an_app_that_asks_for_nothing_reads_on_after_its_allow() {
        let mut f = fx("keep-nothing", &[]);
        f.ui.open(ID, Opener::TurnOn);
        let d = f.ui.dialog.clone().expect("the dialog opens");
        assert!(d.items.is_empty());
        assert!(f.ui.answer(PermAnswer::Allow(d.allowed())).is_some());
        let v = view(&f);
        assert!(kept_of(&f).is_some(), "the Allow is kept");
        let row = keep_row(&v.listing.name, &v).expect("a row");
        assert!(matches!(row.state, KeepState::On), "{:?}", row.state);
    }

    /// An app allowed outside the window cannot be turned on from the row (the setter would
    /// refuse): the row says what to press instead and offers no button.
    #[test]
    fn an_app_allowed_outside_the_window_points_to_change_not_turn_on() {
        let f = fx("keep-cli", &["hub.notify", "screens.write"]);
        let mut reg = Registry::open(&f.home, false).unwrap();
        let v = reg.permission_view(ID).unwrap();
        let list = v.listing.code().to_string();
        let all: Vec<String> = v.pending.to_vec();
        reg.approve_listed(ID, &list, &all, &[], NOW, "cli", false)
            .unwrap();
        let v = view(&f);
        assert!(!keep_can_turn_on(&v));
        let row = keep_row(&v.listing.name, &v).expect("a row");
        match row.state {
            KeepState::Unavailable(t) => {
                assert_eq!(t, hideout_shell::permission_dialog::keep_press_change());
                assert!(t.len() <= 64);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_section_row_follows_the_state_and_turn_on_asks_first() {
        let mut f = fx("keep-row", &["hub.notify", "screens.write"]);
        let row = |f: &Fx| section_for(ID, &view(f), false).unwrap().keep.unwrap();
        // Nothing allowed yet: no button, the muted words.
        assert_eq!(
            row(&f).state,
            KeepState::Unavailable(keep_allow_first(&view(&f).listing.name))
        );
        // The Allow in the dialog carries: the row reads On, with Turn off.
        allow_all(&mut f, Opener::TurnOn).unwrap();
        assert_eq!(row(&f).state, KeepState::On);
        assert_eq!(
            row(&f).button(),
            Some(hideout_shell::permission_dialog::TURN_OFF)
        );
        let granted = view(&f).granted.clone();
        f.ui.keep_off(ID);
        assert!(kept_of(&f).is_none());
        assert_eq!(view(&f).granted, granted);
        assert_eq!(row(&f).state, KeepState::Off);
        let note =
            f.ui.entries
                .iter()
                .find(|e| e.id == ID)
                .unwrap()
                .note
                .clone();
        assert_eq!(note, Some(keep_off_note(Some(&view(&f).listing.name))));
        // Turn on… opens the confirm, which writes nothing; Cancel leaves it off.
        f.ui.open_keep_confirm(ID);
        let k = f.ui.keep_confirm.clone().expect("the confirm opens");
        assert_eq!(k.file, "vulpes.exe");
        assert_eq!(k.folder, f.exe.parent().unwrap().display().to_string());
        assert!(kept_of(&f).is_none());
        f.ui.answer_keep(KeepAnswer::Cancel);
        assert!(f.ui.keep_confirm.is_none() && kept_of(&f).is_none());
        // Keep my OK sets the key (both the key and the Allow say the dialog) and leaves every
        // grant as it was.
        f.ui.open_keep_confirm(ID);
        f.ui.answer_keep(KeepAnswer::Keep);
        assert!(f.ui.keep_confirm.is_none());
        assert_eq!(kept_of(&f).unwrap().by, "dialog");
        assert_eq!(view(&f).bound.unwrap().by, "dialog");
        assert_eq!(view(&f).granted, granted);
        assert_eq!(row(&f).state, KeepState::On);
    }

    /// The row for each cause the OK does not carry: On with the cause when a key is set, the
    /// cause and what to do when it is off, and the older folder choice reads On either way.
    #[test]
    fn the_row_names_the_cause_when_nothing_carries() {
        use hideout_registry::sync_root::SyncAnswer;
        let mut f = fx("keep-causes", &["hub.notify", "screens.write"]);
        allow_all(&mut f, Opener::TurnOn).unwrap();
        let name = view(&f).listing.name.clone();
        let on = view(&f);
        for (change, cause) in [
            (
                Box::new(|v: &mut View| v.folder_sync = SyncAnswer::Synced)
                    as Box<dyn Fn(&mut View)>,
                KeepCause::Synced,
            ),
            (
                Box::new(|v: &mut View| v.folder_sync = SyncAnswer::Unknown),
                KeepCause::SyncUnknown,
            ),
            (
                Box::new(|v: &mut View| v.open_to_others = true),
                KeepCause::OpenToOthers,
            ),
        ] {
            // Key set: On, with the cause in place of the helper, and Turn off.
            let mut v = on.clone();
            change(&mut v);
            let row = keep_row(&name, &v).unwrap();
            assert_eq!(row.state, KeepState::OnHeld(cause), "{cause:?}");
            assert_eq!(row.word(), "On");
            assert_eq!(row.helper_lines(), [cause.why()]);
            assert!(row.said().ends_with(cause.why()));
            // Key off: Off with no button, the cause and what to do.
            let mut off = v.clone();
            off.bound.as_mut().unwrap().keyed = None;
            let row = keep_row(&name, &off).unwrap();
            assert_eq!(row.state, KeepState::Blocked(cause), "{cause:?}");
            assert_eq!(row.button(), None);
            assert_eq!(row.helper_lines(), [cause.why(), cause.next()]);
        }
        // The older folder choice does not wait on who else can change the folder.
        let mut old = on.clone();
        old.open_to_others = true;
        let b = old.bound.as_mut().unwrap();
        b.follow = b.keyed.take();
        assert_eq!(keep_row(&name, &old).unwrap().state, KeepState::OnFolder);
    }

    /// #1644: an entry kept over a busy app file never outlives a change to what is saved.
    #[cfg(windows)]
    #[test]
    fn keep_turned_off_while_the_app_file_is_busy_is_not_shown_on() {
        use std::os::windows::fs::OpenOptionsExt;
        let mut f = fx("keep-busy-off", &["hub.notify", "screens.write"]);
        allow_all(&mut f, Opener::TurnOn).unwrap();
        f.ui.keep_off(ID);
        f.ui.open_keep_confirm(ID);
        f.ui.answer_keep(KeepAnswer::Keep);
        let shown_on = |f: &Fx| {
            f.ui.entries.iter().find(|e| e.id == ID).map(|e| {
                section_for(ID, &e.view, false).unwrap().keep.unwrap().state == KeepState::On
            })
        };
        let _held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&f.exe)
            .unwrap();
        f.ui.refresh();
        assert_eq!(shown_on(&f), Some(true), "nothing saved changed: kept");
        f.ui.keep_off(ID);
        assert_ne!(shown_on(&f), Some(true));
    }

    #[test]
    fn a_list_that_changed_while_the_confirm_was_open_changes_nothing() {
        let mut f = fx("keep-stale", &["hub.notify", "screens.write"]);
        allow_all(&mut f, Opener::TurnOn).unwrap();
        f.ui.keep_off(ID);
        f.ui.open_keep_confirm(ID);
        // The app asks for more while the confirm is open.
        std::fs::write(
            f.folder.join("module.toml"),
            manifest(&f.exe, &["hub.notify", "screens.write", "lighting.lease"]),
        )
        .unwrap();
        let mut reg = Registry::open(&f.home, false).unwrap();
        reg.register_adopted(&f.folder, NOW, &|_, _| Ok(()))
            .unwrap();
        f.ui.answer_keep(KeepAnswer::Keep);
        assert!(f.ui.keep_confirm.is_none());
        assert!(kept_of(&f).is_none(), "nothing was changed");
        let note =
            f.ui.entries
                .iter()
                .find(|e| e.id == ID)
                .unwrap()
                .note
                .clone();
        assert_eq!(note, Some(keep_changed_open(&view(&f).listing.name)));
    }

    /// #1465: a changed file under "Keep my OK" keeps the app running, asks again for the
    /// Sensitive items only, and shows them pre-checked as allowed before.
    #[test]
    fn a_changed_kept_build_asks_again_for_sensitive_items_and_keeps_the_rest() {
        let mut f = fx("keep-changed", &["hub.notify", "net"]);
        f.ui.open(ID, Opener::TurnOn);
        let mut d = f.ui.dialog.clone().unwrap();
        for i in d.items.iter_mut().filter(|i| i.allowable) {
            i.checked = true;
            i.confirmed = true;
        }
        assert!(f.ui.answer(PermAnswer::Allow(d.allowed())).is_some());
        assert_eq!(view(&f).granted.len(), 2);
        legacy_follow(&f);
        std::fs::write(&f.exe, b"program v2").unwrap();
        let mut reg = Registry::open(&f.home, false).unwrap();
        assert!(reg.keep_followed(ID, NOW).unwrap());
        let v = view(&f);
        assert!(v.void.is_none());
        assert_eq!(v.granted.len(), 1);
        assert!(v.granted.iter().all(|i| i.raw == "hub.notify"));
        assert!(kept_changed(&v));
        assert_eq!(header_kind(&v, true, true), Some(HeaderKind::ChangedKept));
        // Off: no header, as for any app that is not running.
        assert_eq!(header_kind(&v, false, true), None);
        let h = header(HeaderKind::ChangedKept, ID, "Vulpes", None);
        assert_eq!(h.title, "Vulpes changed since you allowed it");
        // The dialog shows the waiting item pre-checked as allowed before, not yet confirmed.
        let d = build_dialog(&f.home, ID, None).unwrap();
        assert_eq!(d.reason, Some(Reason::Kept));
        let net = d.items.iter().find(|i| i.raw == "net").unwrap();
        assert!(net.checked && net.before && !net.confirmed);
        assert!(
            d.allowed().chosen.is_empty(),
            "nothing is allowed by itself"
        );
    }

    #[test]
    fn a_kept_row_in_a_synced_folder_says_why_and_keeps_turn_off() {
        use hideout_registry::dev_folder::DevProbes;
        use hideout_registry::drive::SystemDrives;
        use hideout_registry::sync_root::{SyncAnswer, SyncProbe};
        #[derive(Clone, Copy)]
        struct Fake(SyncAnswer);
        impl SyncProbe for Fake {
            fn check(&self, _: &str) -> SyncAnswer {
                self.0
            }
        }
        let mut f = fx("keep-synced", &["hub.notify", "screens.write"]);
        allow_all(&mut f, Opener::TurnOn).unwrap();
        for (answer, cause) in [
            (SyncAnswer::Synced, KeepCause::Synced),
            (SyncAnswer::Unknown, KeepCause::SyncUnknown),
        ] {
            let mut reg = Registry::open(&f.home, false).unwrap();
            reg.set_dev_probes(DevProbes {
                drives: std::sync::Arc::new(SystemDrives),
                sync: std::sync::Arc::new(Fake(answer)),
            });
            let v = reg.permission_view(ID).unwrap();
            assert!(keep_is_on(&v));
            let row = section_for(ID, &v, false).unwrap().keep.unwrap();
            assert_eq!(row.state, KeepState::OnHeld(cause));
            assert_eq!(row.word(), "On");
            assert_eq!(
                row.button(),
                Some(hideout_shell::permission_dialog::TURN_OFF)
            );
            assert_eq!(row.helper_lines(), [cause.why()]);
            assert!(row.said().ends_with(cause.why()));
        }
    }

    #[test]
    fn a_kept_new_build_reads_in_the_history_and_a_moved_app_turns_the_choice_off() {
        let mut f = fx("keep-history", &["hub.notify", "screens.write"]);
        allow_all(&mut f, Opener::TurnOn).unwrap();
        legacy_follow(&f);
        std::fs::write(&f.exe, b"program v2").unwrap();
        let mut reg = Registry::open(&f.home, false).unwrap();
        assert!(reg.keep_followed(ID, NOW).unwrap());
        let v = view(&f);
        assert!(v.void.is_none());
        let s = section_for(ID, &v, false).unwrap();
        assert_eq!(s.history.len(), 1);
        assert!(
            s.history[0].starts_with("New build on ")
                && s.history[0].ends_with("Your OK stayed, except Sensitive and keyboard."),
            "{:?}",
            s.history
        );
        assert_eq!(s.keep.unwrap().state, KeepState::OnFolder);
        assert!(s.kept_void.is_none());
        // The app moves: the grant is void, the line says so and Turn on is gone.
        let moved = f.exe.with_file_name("vulpes2.exe");
        std::fs::copy(&f.exe, &moved).unwrap();
        std::fs::write(
            f.folder.join("module.toml"),
            manifest(&moved, &["hub.notify", "screens.write"]),
        )
        .unwrap();
        reg.register_adopted(&f.folder, NOW, &|_, _| Ok(()))
            .unwrap();
        let v = view(&f);
        assert!(v.void.is_some());
        // Not saved yet: no line (the time would be the Allow time).
        assert!(section_for(ID, &v, false).unwrap().kept_void.is_none());
        reg.void_if_changed(ID, NOW).unwrap();
        let v = view(&f);
        assert!(v.void.is_some());
        let s = section_for(ID, &v, false).unwrap();
        assert!(s.kept_void.as_deref().is_some_and(
            |l| l.starts_with("Moved or removed on ") && l.ends_with("Keeping is now off.")
        ));
        assert!(matches!(s.keep.unwrap().state, KeepState::Unavailable(_)));
    }

    #[test]
    fn local_time_words_read_the_date_and_the_clock() {
        let w = time_words("2026-11-17T12:30:00Z");
        assert!(
            w.starts_with("17 Nov 2026, ")
                || w.starts_with("16 Nov 2026, ")
                || w.starts_with("18 Nov 2026, "),
            "{w}"
        );
        assert_eq!(w.len(), "17 Nov 2026, 12:30".len());
        assert_eq!(time_words("2026-11-17"), "17 Nov 2026");
        assert_eq!(time_words("soon"), "soon");
    }

    #[test]
    fn the_allowed_day_is_the_local_day_and_only_of_a_real_time() {
        // A PC eight hours behind UTC: an answer at 03:00Z was given the evening before.
        let west = |t: (u16, u16, u16, u16, u16)| {
            assert_eq!(t, (2026, 11, 17, 3, 0));
            (2026, 11, 16, 19, 0)
        };
        assert_eq!(
            local_day_by("2026-11-17T03:00:00Z", west).as_deref(),
            Some("2026-11-16")
        );
        let same = |t| t;
        for odd in [
            "",
            "2026-11-17",
            "2026-11-17 03:00:00Z",
            "2026-11-17T03:00:00",
            "2026-11-31T03:00:00Z",
            "2027-02-29T03:00:00Z",
            "2026-11-17T24:00:00Z",
            "2026-11-17T03:60:00Z",
            "2026-11-17T03:00:61Z",
            "1999-11-17T03:00:00Z",
            "2026-11-17T+3:00:00Z",
            "2026/11/17T03:00:00Z",
            "2026-11-17T03:00:00Z and more",
            "\u{202e}026-11-17T03:00:00Z",
        ] {
            assert_eq!(local_day_by(odd, same), None, "{odd:?}");
        }
        // The real clock gives a day the list reads, within a day of the UTC one.
        let day = local_day("2028-02-29T12:00:00Z").unwrap();
        assert!(
            ["2028-02-28", "2028-02-29", "2028-03-01"].contains(&day.as_str()),
            "{day}"
        );
    }

    #[test]
    fn a_rebuilt_app_never_gets_the_old_ok_bound_by_the_switch() {
        let mut f = fx("keep-rebuilt", &["hub.notify", "screens.write"]);
        allow_all(&mut f, Opener::TurnOn).unwrap();
        let before = view(&f).bound.unwrap();
        // A new build lands while the choice is off: Turn on refuses and says Allow first.
        unkey(&f);
        std::fs::write(&f.exe, b"program v2 never checked").unwrap();
        f.ui.open_keep_confirm(ID);
        assert!(f.ui.keep_confirm.is_none());
        let name = view(&f).listing.name;
        let note =
            f.ui.entries
                .iter()
                .find(|e| e.id == ID)
                .unwrap()
                .note
                .clone();
        assert_eq!(note, Some(keep_allow_first(&name)));
        assert!(kept_of(&f).is_none());
        assert_eq!(view(&f).bound.unwrap().exe_sha256, before.exe_sha256);
        // And one that lands while the confirm is open: Keep my OK changes nothing.
        let mut g = fx("keep-rebuilt-open", &["hub.notify", "screens.write"]);
        allow_all(&mut g, Opener::TurnOn).unwrap();
        let before = view(&g).bound.unwrap();
        g.ui.open_keep_confirm(ID);
        assert!(g.ui.keep_confirm.is_some());
        unkey(&g);
        std::fs::write(&g.exe, b"program v2 never checked").unwrap();
        g.ui.answer_keep(KeepAnswer::Keep);
        assert!(kept_of(&g).is_none());
        let after = view(&g).bound.unwrap();
        assert_eq!(after.exe_sha256, before.exe_sha256);
        assert!(!after.void || after.exe_sha256 == before.exe_sha256);
    }

    #[test]
    fn the_void_line_needs_a_saved_void_and_tells_moved_from_changed() {
        let mut f = fx("keep-void-line", &["hub.notify", "screens.write"]);
        allow_all(&mut f, Opener::TurnOn).unwrap();
        let v = view(&f);
        let line = |v: &View| section_for(ID, v, false).unwrap().kept_void;
        assert!(line(&v).is_none());
        let mut saved = v.clone();
        saved.bound.as_mut().unwrap().void = true;
        // Void, same place and arguments: the folder changed.
        assert!(line(&saved).unwrap().starts_with("Folder changed on "));
        // Void, other arguments than were allowed.
        let mut args = saved.clone();
        args.listing.run_args = vec!["--other".into()];
        assert!(line(&args).unwrap().starts_with("Arguments changed on "));
        // Void, runs from elsewhere now: moved.
        saved.bound.as_mut().unwrap().exe_path = r"C:\Elsewhereulpes.exe".into();
        assert!(line(&saved).unwrap().starts_with("Moved or removed on "));
        // Not saved (the Allow time would show): no line.
        let mut unsaved = v;
        unsaved.void = Some(hideout_registry::keyboard::VoidReason::Moved);
        assert!(line(&unsaved).is_none());
    }
    const FOX: &str = "fennec";

    /// A second adopted app next to vulpes, in the same home.
    fn add_second(f: &mut Fx, perms: &[&str]) {
        let install = f.exe.parent().unwrap().to_path_buf();
        let exe = install.join("fennec.exe");
        std::fs::write(&exe, b"program v1").unwrap();
        let folder = f.folder.parent().unwrap().join("manifest2");
        std::fs::create_dir_all(&folder).unwrap();
        let text = manifest(&exe, perms)
            .replace("id = \"vulpes\"", "id = \"fennec\"")
            .replace("name = \"Vulpes\"", "name = \"Fennec\"");
        std::fs::write(folder.join("module.toml"), text).unwrap();
        Registry::open(&f.home, false)
            .unwrap()
            .register_adopted(&folder, NOW, &|_, _| Ok(()))
            .unwrap();
        f.ui.refresh();
    }

    fn two(tag: &str) -> Fx {
        let mut f = fx(tag, &["hub.notify", "net"]);
        add_second(&mut f, &["screens.write", "device.hid:lighting"]);
        f
    }

    #[test]
    fn two_apps_waiting_get_one_header_and_one_dialog_with_a_section_each() {
        let mut f = two("fr-open");
        assert_eq!(f.ui.first_run_ids().len(), 2);
        assert!(f.ui.first_run_shown());
        f.ui.open_first_run();
        let d = f.ui.first_run.clone().unwrap();
        assert_eq!(d.sections.len(), 2);
        assert_eq!(d.title(), "Let 2 apps run in Hideout?");
        // Opening grants nothing.
        assert!(view(&f).bound.is_none() && view_of(&f, FOX).bound.is_none());
    }

    /// A UI over a router where a program outside Hideout (`C:\Tools\t.exe`) asked for more
    /// than it may have, and the events the hub sends on.
    fn tool_fx(
        tag: &str,
    ) -> (
        PermUi,
        mpsc::Receiver<hideout_router::Out>,
        hideout_router::ToolId,
    ) {
        let home =
            crate::scratch::temp_dir().join(format!("hideout-pact-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        Registry::open(&home, false).unwrap();
        let mut router = Router::new(
            Settings::default(),
            Box::new(|tool, asked| crate::router_start::approve(tool, asked, false)),
        );
        let id = hideout_router::ToolId {
            image_path: r"C:\Tools\t.exe".into(),
            image_sha256: "aa".into(),
        };
        let c = router.connect(hideout_router::Origin::Pipe);
        router.set_peer_pid(c, 4242);
        router.set_peer_identity(c, Some(id.clone()));
        let msg = serde_json::json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
            "client":{"name":"Tool","version":"1"},"api":"1.1",
            "permissions":["devices.read","lighting.write","key.events"]}});
        router.receive(c, &msg.to_string(), std::time::Instant::now());
        let (events, rx) = mpsc::channel();
        let ui = PermUi::new(&home, Hub::new(router, events));
        (ui, rx, id)
    }

    #[test]
    fn a_waiting_program_opens_nothing_and_not_now_drops_the_ask() {
        let (mut ui, rx, id) = tool_fx("tool-notnow");
        assert_eq!(ui.hub.read(|r| r.tool_asks()).len(), 1);
        assert!(
            ui.tool.is_none(),
            "the header never opens a dialog by itself"
        );
        ui.open_tool(&id);
        let d = ui.tool.clone().unwrap();
        let drawn: Vec<&str> = d.items.iter().map(|i| i.raw.as_str()).collect();
        assert_eq!(
            drawn,
            ["lighting.write"],
            "the free item and the never item are not asked"
        );
        ui.answer_tool(ToolAnswer::NotNow);
        assert!(ui.tool.is_none());
        assert!(ui.hub.read(|r| r.tool_asks()).is_empty());
        assert!(
            !rx.try_iter()
                .any(|o| matches!(o, hideout_router::Out::ToolRemembered { .. })),
            "nothing was kept"
        );
    }

    #[test]
    fn allow_sends_grants_added() {
        let (mut ui, rx, id) = tool_fx("tool-allow");
        ui.open_tool(&id);
        ui.answer_tool(ToolAnswer::Allow);
        assert!(ui.hub.read(|r| r.tool_asks()).is_empty());
        let kept: Vec<_> = rx
            .try_iter()
            .filter_map(|o| match o {
                hideout_router::Out::ToolRemembered {
                    image_path,
                    granted,
                    ..
                } => Some((image_path, granted)),
                _ => None,
            })
            .collect();
        assert_eq!(
            kept,
            [(
                r"C:\Tools\t.exe".to_string(),
                vec!["lighting.write".to_string()]
            )]
        );
    }

    /// Home's line for the programs outside Hideout.
    #[test]
    fn the_home_line_names_the_programs_and_counts_the_asks() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(tools_line(&[], 0), None);
        assert_eq!(tools_line(&n(&["t.exe"]), 0).as_deref(), Some("t.exe"));
        assert_eq!(
            tools_line(&[], 1).as_deref(),
            Some("1 waits for your answer.")
        );
        assert_eq!(
            tools_line(&n(&["t.exe", "u.exe", "v.exe"]), 2).as_deref(),
            Some("t.exe and 2 more. 2 wait for your answer.")
        );
    }

    // ---- "Programs outside Hideout" and Forget (#1470) ----

    const T_EXE: &str = r"C:\Tools\t.exe";

    /// Allows the waiting program its item and writes the record as the hub's events thread
    /// does, stamped `at`.
    fn allow_and_keep(
        ui: &mut PermUi,
        rx: &mpsc::Receiver<hideout_router::Out>,
        id: &hideout_router::ToolId,
        at: &str,
    ) {
        ui.open_tool(id);
        ui.answer_tool(ToolAnswer::Allow);
        keep_events(ui, rx, at);
    }

    /// Writes the record as the hub's events thread does, stamped `at`.
    fn keep_events(ui: &mut PermUi, rx: &mpsc::Receiver<hideout_router::Out>, at: &str) {
        let store = hideout_registry::tools::ToolStore::at(&ui.home);
        for event in rx.try_iter() {
            let hub = ui.hub.clone();
            let held = || hub.read(crate::router_start::kept_tools);
            if crate::router_start::keep_tools(&store, held, &event, at).is_some() {
                ui.tools_changed(None);
            }
        }
    }

    /// The hub read these records at its start.
    fn held_at_start(ui: &PermUi, records: &[(&str, &str, &[&str])]) {
        ui.hub.act(|r| {
            r.load_tools(
                records
                    .iter()
                    .map(|(p, h, g)| {
                        (
                            p.to_string(),
                            h.to_string(),
                            g.iter().map(|s| s.to_string()).collect(),
                        )
                    })
                    .collect(),
            );
            Vec::new()
        });
    }

    /// A new connection of the program file `id`; answers the connection and what it was
    /// granted.
    fn tool_connects(
        ui: &PermUi,
        id: &hideout_router::ToolId,
    ) -> (hideout_router::ConnId, serde_json::Value) {
        let mut got = None;
        ui.hub.act(|r| {
            let c = r.connect(hideout_router::Origin::Pipe);
            r.set_peer_pid(c, 4300);
            r.set_peer_identity(c, Some(id.clone()));
            let msg = serde_json::json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
                "client":{"name":"Tool","version":"1"},"api":"1.1",
                "permissions":["devices.read","lighting.write"]}});
            let out = r.receive(c, &msg.to_string(), std::time::Instant::now());
            let granted = out
                .iter()
                .find_map(|o| match o {
                    hideout_router::Out::Send(to, v) if *to == c => {
                        Some(v["result"]["granted"].clone())
                    }
                    _ => None,
                })
                .unwrap();
            got = Some((c, granted));
            out
        });
        got.unwrap()
    }

    /// The refusal a lighting call on `c` gets, if it is refused for permission.
    fn lighting_refused(ui: &PermUi, c: hideout_router::ConnId) -> Option<String> {
        let mut why = None;
        ui.hub.act(|r| {
            let msg = serde_json::json!({"jsonrpc":"2.0","id":9,"method":"lighting.set",
                "params":{"device":"d","on":true}});
            let out = r.receive(c, &msg.to_string(), std::time::Instant::now());
            why = out.iter().find_map(|o| match o {
                hideout_router::Out::Send(to, v)
                    if *to == c && v["error"]["code"].as_i64() == Some(5) =>
                {
                    Some(
                        v["error"]["data"]["reason"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                    )
                }
                _ => None,
            });
            out
        });
        why
    }

    fn row_names(ui: &PermUi) -> Vec<String> {
        ui.tools.rows().iter().map(|r| r.name.clone()).collect()
    }

    #[test]
    fn forget_removes_the_record_and_narrows_the_open_connection() {
        let (mut ui, rx, id) = tool_fx("forget");
        assert!(!ui.tools.shown(), "nothing allowed: no section");
        allow_and_keep(&mut ui, &rx, &id, "2026-11-17T09:00:00Z");
        let store = hideout_registry::tools::ToolStore::at(&ui.home);
        // Another program the user allowed earlier.
        store
            .remember(
                r"C:\Tools\other.exe",
                "bb",
                &["lighting.write".into()],
                None,
            )
            .unwrap();
        held_at_start(&ui, &[(r"C:\Tools\other.exe", "bb", &["lighting.write"])]);
        ui.reload_tools();
        assert_eq!(
            row_names(&ui),
            ["other.exe", "t.exe"],
            "newest record first"
        );
        let row = ui.tools.rows()[1].clone();
        assert_eq!(row.date, "Allowed in Hideout on 17 Nov 2026");
        assert_eq!(row.file, r"Program file: C:\Tools\t.exe");
        assert_eq!(row.items.len(), 1, "only what was asked and allowed");
        let (open, granted) = tool_connects(&ui, &id);
        assert_eq!(
            granted,
            serde_json::json!(["devices.read", "lighting.write"])
        );
        assert!(lighting_refused(&ui, open).is_none());

        ui.forget_tool(T_EXE);
        assert_eq!(row_names(&ui), ["other.exe"]);
        assert_eq!(
            ui.tools.notes(),
            [hideout_shell::tool_list::forgot("t.exe")]
        );
        // The other program's record is as it was.
        let left = store.load();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].image_path, r"C:\Tools\other.exe");
        assert_eq!(left[0].granted, ["lighting.write"]);
        // The open connection lost the item at once and is told why.
        let why = lighting_refused(&ui, open).expect("refused after Forget");
        assert!(
            why.contains("was forgotten on Hideout's Apps page"),
            "{why}"
        );
        // It asks again the next time it connects, and can be allowed again.
        let (_, granted) = tool_connects(&ui, &id);
        assert_eq!(granted, serde_json::json!(["devices.read"]));
        assert_eq!(ui.hub.read(|r| r.tool_asks()).len(), 1);
        allow_and_keep(&mut ui, &rx, &id, "2026-11-18T09:00:00Z");
        assert!(lighting_refused(&ui, open).is_none());
        assert_eq!(row_names(&ui), ["t.exe", "other.exe"]);
        let _ = std::fs::remove_dir_all(&ui.home);
    }

    #[test]
    fn a_record_without_a_time_says_date_not_known() {
        let (mut ui, _rx, _id) = tool_fx("forget-old");
        // A `tools.json` written before the time was kept.
        std::fs::write(
            ui.home.join("tools.json"),
            r#"{"format":"hideout-tools/1","tools":[{"image_path":"C:\\Tools\\old.exe","image_sha256":"cc","granted":["lighting.write","key.events","devices.read"]}]}"#,
        )
        .unwrap();
        held_at_start(
            &ui,
            &[(
                r"C:\Tools\old.exe",
                "cc",
                &["lighting.write", "key.events", "devices.read"],
            )],
        );
        ui.reload_tools();
        let rows = ui.tools.rows();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].unsaved);
        assert_eq!(rows[0].date, "Allowed in Hideout, date not known");
        assert!(!rows[0].lines().iter().any(|l| l.contains("1970")));
        // Only what a program can be allowed is listed: not the free item, not the never item.
        assert_eq!(rows[0].items.len(), 1);
        let _ = std::fs::remove_dir_all(&ui.home);
    }

    #[test]
    fn a_row_says_when_its_file_is_not_there() {
        let (mut ui, _rx, _id) = tool_fx("forget-missing");
        let here = ui.home.join("here.exe");
        std::fs::write(&here, b"x").unwrap();
        let here = here.to_string_lossy().into_owned();
        let gone = ui.home.join("gone.exe").to_string_lossy().into_owned();
        let store = hideout_registry::tools::ToolStore::at(&ui.home);
        for path in [&here, &gone] {
            store
                .remember(path, "dd", &["lighting.write".into()], None)
                .unwrap();
            held_at_start(&ui, &[(path, "dd", &["lighting.write"])]);
        }
        // A network name is never opened to draw the page, and a path Hideout can't judge
        // never reads as missing.
        assert!(!file_missing(r"\\server\share\t.exe"));
        assert!(!file_missing(r"\\?\UNC\server\share\t.exe"));
        assert!(!file_missing(r"C:\Tools\..\t.exe"));
        assert!(!file_missing("t.exe"));
        // Nothing is looked for while the list is read: the rows start without the line.
        ui.reload_tools();
        assert!(ui.tools.rows().iter().all(|r| !r.missing));
        // The worker looks, off the window's thread; its answer marks the rows.
        ui.look_for_files(None);
        ui.files_looked_for(true);
        let rows = ui.tools.rows();
        assert_eq!(
            rows.iter().map(|r| r.missing).collect::<Vec<_>>(),
            [true, false]
        );
        assert!(rows[0]
            .lines()
            .contains(&hideout_shell::tool_list::MISSING.to_string()));
        assert!(rows[0].said().ends_with(", file not here now"));
        // Reading the list again keeps what was found.
        ui.reload_tools();
        assert!(ui.tools.rows()[0].missing && !ui.tools.rows()[1].missing);
        let _ = std::fs::remove_dir_all(&ui.home);
    }

    /// A link in the path is never followed to say "missing": where it leads is not looked at.
    #[cfg(windows)]
    #[test]
    fn a_path_through_a_link_is_never_called_missing() {
        let home =
            crate::scratch::temp_dir().join(format!("hideout-pact-{}-link", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("real")).unwrap();
        let link = home.join("link");
        // No right to make links here: nothing to check.
        if std::os::windows::fs::symlink_dir(home.join("nowhere"), &link).is_ok() {
            let through = link.join("t.exe").to_string_lossy().into_owned();
            assert!(!file_missing(&through));
        }
        let plain = home
            .join("real")
            .join("t.exe")
            .to_string_lossy()
            .into_owned();
        assert!(file_missing(&plain));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// An Allow that could not be saved is still honoured in this run, so it has a row with
    /// Forget, and Forget takes it away.
    #[test]
    fn an_allow_that_was_not_saved_still_has_a_row_with_forget() {
        let (mut ui, rx, id) = tool_fx("forget-allow-unsaved");
        let store = hideout_registry::tools::ToolStore::at(&ui.home);
        {
            // Another writer holds the record while the hub tries to save the answer.
            let _held = store.lock().unwrap();
            allow_and_keep(&mut ui, &rx, &id, "2026-11-17T09:00:00Z");
        }
        assert!(store.load().is_empty(), "the answer was not saved");
        let (open, granted) = tool_connects(&ui, &id);
        assert_eq!(
            granted,
            serde_json::json!(["devices.read", "lighting.write"]),
            "and is honoured all the same"
        );
        assert_eq!(row_names(&ui), ["t.exe"]);
        let row = ui.tools.rows()[0].clone();
        assert_eq!(row.date, "Allowed in Hideout, date not known");
        assert!(!row.unsaved);
        assert_eq!(row.items.len(), 1);
        ui.forget_tool(T_EXE);
        assert!(row_names(&ui).is_empty());
        assert!(lighting_refused(&ui, open).is_some());
        let (_, granted) = tool_connects(&ui, &id);
        assert_eq!(granted, serde_json::json!(["devices.read"]));
        let _ = std::fs::remove_dir_all(&ui.home);
    }

    /// A start that could not read the record never costs the other programs theirs: an
    /// Allow and a Forget in that run change one record each.
    #[cfg(windows)]
    #[test]
    fn a_start_that_could_not_read_the_record_keeps_the_other_programs() {
        use std::os::windows::fs::OpenOptionsExt;
        let (mut ui, rx, id) = tool_fx("forget-unread-start");
        let store = hideout_registry::tools::ToolStore::at(&ui.home);
        for (path, hash) in [(r"C:\Tools\one.exe", "11"), (r"C:\Tools\two.exe", "22")] {
            store
                .remember(path, hash, &["lighting.write".into()], None)
                .unwrap();
        }
        {
            // Another program has the file open while the hub starts.
            let _held = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(ui.home.join("tools.json"))
                .unwrap();
            assert!(store.load_at_start().is_err());
        }
        // The router was loaded with none of them. One Allow:
        allow_and_keep(&mut ui, &rx, &id, "2026-11-17T09:00:00Z");
        let paths = |s: &hideout_registry::tools::ToolStore| -> Vec<String> {
            s.load().into_iter().map(|t| t.image_path).collect()
        };
        assert_eq!(
            paths(&store),
            [r"C:\Tools\one.exe", r"C:\Tools\two.exe", T_EXE],
            "both old records are still in the file"
        );
        // A Forget takes out only its own program.
        ui.forget_tool(T_EXE);
        assert_eq!(paths(&store), [r"C:\Tools\one.exe", r"C:\Tools\two.exe"]);
        ui.forget_tool(r"C:\Tools\one.exe");
        assert_eq!(paths(&store), [r"C:\Tools\two.exe"]);
        let _ = std::fs::remove_dir_all(&ui.home);
    }

    /// An Allow whose write comes after a Forget does not bring the program back.
    #[test]
    fn a_late_allow_write_does_not_undo_forget() {
        let (mut ui, rx, id) = tool_fx("forget-late-write");
        ui.open_tool(&id);
        ui.answer_tool(ToolAnswer::Allow);
        // The user presses Forget before the hub wrote the Allow.
        ui.reload_tools();
        assert_eq!(row_names(&ui), ["t.exe"]);
        ui.forget_tool(T_EXE);
        assert!(row_names(&ui).is_empty());
        // Now the Allow's write happens.
        keep_events(&mut ui, &rx, "2026-11-17T09:00:00Z");
        let store = hideout_registry::tools::ToolStore::at(&ui.home);
        assert!(store.load().is_empty(), "the record did not come back");
        assert!(row_names(&ui).is_empty());
        let (_, granted) = tool_connects(&ui, &id);
        assert_eq!(granted, serde_json::json!(["devices.read"]));
        let _ = std::fs::remove_dir_all(&ui.home);
    }

    /// An answer with nothing Hideout can list now (the app that offered it is gone) still has
    /// a row, so it can be forgotten, and it counts as a kept program.
    #[test]
    fn an_answer_with_nothing_to_list_still_has_a_row() {
        let (mut ui, _rx, _id) = tool_fx("forget-no-items");
        let gone = "channel.open:example.gone/status";
        let store = hideout_registry::tools::ToolStore::at(&ui.home);
        store
            .remember(r"C:\Tools\feed.exe", "ee", &[gone.into()], None)
            .unwrap();
        held_at_start(&ui, &[(r"C:\Tools\feed.exe", "ee", &[gone])]);
        ui.reload_tools();
        assert_eq!(row_names(&ui), ["feed.exe"]);
        let row = ui.tools.rows()[0].clone();
        assert!(row.items.is_empty() && !row.unsaved);
        assert!(row
            .lines()
            .contains(&hideout_shell::tool_list::NO_ITEMS.to_string()));
        ui.forget_tool(r"C:\Tools\feed.exe");
        assert!(row_names(&ui).is_empty());
        assert!(store.load().is_empty());
        assert!(ui.hub.read(|r| r.approved_tools()).is_empty());
        let _ = std::fs::remove_dir_all(&ui.home);
    }

    #[test]
    fn a_forget_that_cannot_be_saved_keeps_the_row() {
        let (mut ui, rx, id) = tool_fx("forget-unsaved");
        allow_and_keep(&mut ui, &rx, &id, "2026-11-17T09:00:00Z");
        let (open, _) = tool_connects(&ui, &id);
        let store = hideout_registry::tools::ToolStore::at(&ui.home);
        // A lock file left by a writer that is gone does not stop a save for ever.
        std::fs::write(ui.home.join("tools.lock"), b"").unwrap();
        {
            // Another writer holds the record.
            let _held = store.lock().unwrap();
            ui.forget_tool(T_EXE);
            assert_eq!(row_names(&ui), ["t.exe"], "the row stays");
            assert_eq!(
                ui.tools.notes(),
                [hideout_shell::tool_list::not_saved("t.exe")]
            );
            // It says what is true now: the program can do none of it in this run.
            assert!(ui.tools.rows()[0].unsaved);
            assert_eq!(ui.tools.rows()[0].said(), "t.exe, Not allowed now");
            assert!(
                lighting_refused(&ui, open).is_some(),
                "what was taken away is not given back"
            );
            // A second failure says something new.
            ui.forget_tool(T_EXE);
            assert_eq!(
                ui.tools.notes(),
                [hideout_shell::tool_list::STILL_NOT_SAVED]
            );
            assert_eq!(row_names(&ui), ["t.exe"]);
        }
        ui.forget_tool(T_EXE);
        assert!(row_names(&ui).is_empty());
        assert_eq!(
            ui.tools.notes(),
            [hideout_shell::tool_list::forgot("t.exe")]
        );
        assert!(hideout_registry::tools::ToolStore::at(&ui.home)
            .load()
            .is_empty());
        let _ = std::fs::remove_dir_all(&ui.home);
    }

    #[test]
    fn a_changed_file_is_said_once_the_record_went() {
        let (mut ui, rx, id) = tool_fx("forget-changed");
        allow_and_keep(&mut ui, &rx, &id, "2026-11-17T09:00:00Z");
        let store = hideout_registry::tools::ToolStore::at(&ui.home);
        // The router dropped the answer and says so.
        ui.hub.act(|r| r.forget_tool(T_EXE));
        let void = hideout_router::Out::ToolVoided(T_EXE.into());
        let hub = ui.hub.clone();
        let held = || hub.read(crate::router_start::kept_tools);
        let voided = crate::router_start::keep_tools(&store, held, &void, "2026-11-19T09:00:00Z");
        assert_eq!(voided, Some(Some(T_EXE.to_string())));
        let fresh = crate::modules_page::Fresh::default();
        fresh.put_tools(voided.unwrap().as_deref());
        let taken = fresh.take_tools().unwrap();
        assert!(fresh.take_tools().is_none(), "read again once per change");
        ui.tools_changed(taken.as_deref());
        assert!(row_names(&ui).is_empty());
        assert_eq!(
            ui.tools.notes(),
            [hideout_shell::tool_list::file_changed("t.exe")]
        );
        let _ = std::fs::remove_dir_all(&ui.home);
    }

    #[test]
    fn one_app_waiting_keeps_its_own_header_and_no_first_run_header() {
        let f = fx("fr-one", &["hub.notify"]);
        assert!(!f.ui.first_run_shown());
    }

    #[test]
    fn first_run_not_now_grants_and_starts_nothing_and_hides_the_header() {
        let mut f = two("fr-notnow");
        f.ui.open_first_run();
        let done = f.ui.answer_first_run(FirstRunAnswer::NotNow);
        assert!(done.is_empty());
        assert!(f.ui.first_run.is_none());
        assert!(view(&f).bound.is_none() && view_of(&f, FOX).bound.is_none());
        assert!(view(&f).granted.is_empty() && view_of(&f, FOX).granted.is_empty());
        assert!(!f.ui.first_run_shown());
    }

    #[test]
    fn first_run_allow_grants_each_section_its_own_counted_items_only() {
        let mut f = two("fr-allow");
        f.ui.open_first_run();
        {
            let d = f.ui.first_run.as_mut().unwrap();
            // Vulpes: its sensitive item is ticked AND understood. Fennec: ticked, not understood.
            let v = d.sections.iter_mut().find(|s| s.id == ID).unwrap();
            v.set_checked("net", true);
            v.items
                .iter_mut()
                .find(|i| i.raw == "net")
                .unwrap()
                .confirmed = true;
            let n = d.sections.iter_mut().find(|s| s.id == FOX).unwrap();
            n.set_checked("device.hid:lighting", true);
        }
        // A line an earlier turn-off left goes with the Allow.
        f.ui.note(ID, "an earlier line".into());
        let a = f.ui.first_run.as_ref().unwrap().allowed();
        let done = f.ui.answer_first_run(FirstRunAnswer::Allow(a));
        assert_eq!(done.len(), 2);
        assert!(done.iter().all(|d| d.then == Then::TurnOn));
        let entry = f.ui.entries.iter().find(|e| e.id == ID).unwrap();
        assert_eq!(entry.note, None);
        let v = view(&f);
        assert!(v.granted.iter().any(|g| g.raw == "net"));
        assert!(v.granted.iter().any(|g| g.raw == "hub.notify"));
        let n = view_of(&f, FOX);
        assert!(n.granted.iter().any(|g| g.raw == "screens.write"));
        // Not understood means not counted, so not granted.
        assert!(!n.granted.iter().any(|g| g.raw == "device.hid:lighting"));
        assert!(f.ui.first_run.is_none());
    }

    #[test]
    fn a_sensitive_item_in_first_run_starts_unchecked_and_unconfirmed() {
        let mut f = two("fr-sens");
        f.ui.open_first_run();
        for s in &f.ui.first_run.as_ref().unwrap().sections {
            for i in s.items.iter().filter(|i| i.sensitive) {
                assert!(!i.checked && !i.confirmed, "{}", i.raw);
            }
        }
    }

    #[test]
    fn a_list_that_changed_in_one_section_is_not_granted_and_the_other_is() {
        let mut f = two("fr-changed");
        f.ui.open_first_run();
        // Fennec's list changes while the dialog is open.
        let folder = f.folder.parent().unwrap().join("manifest2");
        let exe = f.exe.parent().unwrap().join("fennec.exe");
        let text = manifest(
            &exe,
            &["screens.write", "device.hid:lighting", "lighting.lease"],
        )
        .replace("id = \"vulpes\"", "id = \"fennec\"")
        .replace("name = \"Vulpes\"", "name = \"Fennec\"");
        std::fs::write(folder.join("module.toml"), text).unwrap();
        Registry::open(&f.home, false)
            .unwrap()
            .register_adopted(&folder, NOW, &|_, _| Ok(()))
            .unwrap();
        let a = f.ui.first_run.as_ref().unwrap().allowed();
        let done = f.ui.answer_first_run(FirstRunAnswer::Allow(a));
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].id, ID);
        assert!(view_of(&f, FOX).granted.is_empty());
        assert!(view_of(&f, FOX).bound.is_none());
        let d = f.ui.first_run.clone().expect("stays open for the app left");
        assert_eq!(d.sections.len(), 1);
        assert_eq!(d.sections[0].id, FOX);
        assert_eq!(d.sections[0].reason, Some(Reason::ListChanged));
    }

    #[test]
    fn the_first_run_words_avoid_the_banned_ones() {
        let f = two("fr-words");
        let d = FirstRun {
            sections: Vec::new(),
            error: None,
        };
        let h = first_run_header(2, false);
        let held = first_run_header(2, true);
        // Held (#1517): no promise that allowing starts it.
        assert!(h.body.contains("starts when you do"));
        assert!(!held.body.contains("start"), "{}", held.body);
        assert_eq!(held.title, h.title);
        let all = [
            h.title,
            h.body,
            held.body,
            d.title(),
            hideout_shell::permission_dialog::FIRST_RUN_INTRO.to_string(),
            f.ui.first_run_ids().len().to_string(),
        ];
        for t in all {
            let t = t.to_lowercase();
            for bad in ["program", "provide", "method", "palette", "look ", "effect"] {
                assert!(!t.contains(bad), "{t} says {bad}");
            }
        }
    }

    #[test]
    fn first_run_allow_label_counts_items_not_apps() {
        let mut f = two("fr-label");
        f.ui.open_first_run();
        let d = f.ui.first_run.as_ref().unwrap();
        assert!(d.allow_label().ends_with(" items"), "{}", d.allow_label());
    }

    #[test]
    fn a_section_that_cannot_be_saved_stays_with_its_error_and_the_other_is_granted() {
        let mut f = two("fr-savefail");
        f.ui.open_first_run();
        // Fennec's save fails (the module is not known any more), vulpes's goes through.
        f.ui.first_run
            .as_mut()
            .unwrap()
            .sections
            .iter_mut()
            .find(|s| s.id == FOX)
            .unwrap()
            .id = "ghost".into();
        let a = f.ui.first_run.as_ref().unwrap().allowed();
        let done = f.ui.answer_first_run(FirstRunAnswer::Allow(a));
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].id, ID);
        assert!(!view(&f).granted.is_empty());
        assert!(view_of(&f, FOX).granted.is_empty());
        let d = f.ui.first_run.clone().expect("stays open");
        assert_eq!(d.sections.len(), 1);
        assert!(d.error.is_some());
    }

    #[test]
    fn one_apps_allow_never_grants_or_returns_another() {
        let mut f = two("fr-isolated");
        f.ui.open_first_run();
        let a: Vec<_> =
            f.ui.first_run
                .as_ref()
                .unwrap()
                .allowed()
                .into_iter()
                .filter(|(i, _)| i == ID)
                .collect();
        let done = f.ui.answer_first_run(FirstRunAnswer::Allow(a));
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].id, ID);
        assert!(view_of(&f, FOX).granted.is_empty() && view_of(&f, FOX).bound.is_none());
        assert_eq!(f.ui.first_run.as_ref().unwrap().sections[0].id, FOX);
    }

    /// A standalone source that says "no copy" for every app, and a copy of `slow` that takes a
    /// moment: no windows, no pipe.
    struct NoCopy;
    impl crate::handover::Standalone for NoCopy {
        fn seen(&self, _: &str) -> crate::handover::Seen {
            crate::handover::Seen::No
        }
        fn ask_to_quit(&self, _: &str) -> bool {
            true
        }
    }

    fn starter_log() -> (Starter, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let l = log.clone();
        (
            std::sync::Arc::new(move |id: &str| {
                l.lock().unwrap().push(id.to_string());
                Ok(())
            }),
            log,
        )
    }

    /// First-run Allow for two apps at once: each has its own slot, so both start (before, the
    /// second was dropped with no note).
    #[test]
    fn two_apps_allowed_together_each_get_their_own_hand_over() {
        let mut f = fx("two-slots", &[]);
        f.ui = PermUi::new(&f.home, f.ui.hub.clone()).with_standalone(std::sync::Arc::new(NoCopy));
        let (st, log) = starter_log();
        assert!(f.ui.start_late_check("app-a", Some(st.clone())));
        assert!(f.ui.start_late_check("app-b", Some(st.clone())));
        // The same app twice is still one slot.
        assert!(f.ui.start_late_check("app-b", Some(st)));
        let mut got = Vec::new();
        while let Some((id, h)) = f.ui.finished_hand_over(true) {
            assert!(h.went && matches!(h.started, Some(Ok(()))), "{id}");
            got.push(id);
        }
        got.sort();
        assert_eq!(got, ["app-a", "app-b"]);
        let mut started = log.lock().unwrap().clone();
        started.sort();
        assert_eq!(started, ["app-a", "app-b"], "both started, once each");
        assert!(f.ui.handover_notes.is_empty());
    }

    /// The worker starts the app itself: it is started although nothing ever draws the page or
    /// reads the result (the user left the Apps page or closed to the tray).
    #[test]
    fn the_app_starts_without_the_page_being_drawn() {
        let mut f = fx("undrawn", &[]);
        f.ui = PermUi::new(&f.home, f.ui.hub.clone()).with_standalone(std::sync::Arc::new(NoCopy));
        let (st, log) = starter_log();
        assert!(f.ui.start_hand_over("app-a", Some(st)));
        let t = std::time::Instant::now();
        while log.lock().unwrap().is_empty() {
            assert!(
                t.elapsed() < std::time::Duration::from_secs(5),
                "never started"
            );
            std::thread::yield_now();
        }
        assert_eq!(log.lock().unwrap().as_slice(), ["app-a"]);
    }

    /// A copy this hub can't close (it runs as administrator, the copy is known not to): the
    /// dialog's line and the note say so, after a hand-over and after the late check. Else,
    /// the ordinary words.
    #[test]
    fn a_copy_that_cannot_be_closed_gets_the_administrator_words() {
        struct Copy(bool);
        impl crate::handover::Standalone for Copy {
            fn seen(&self, _: &str) -> crate::handover::Seen {
                crate::handover::Seen::Standalone
            }
            fn ask_to_quit(&self, _: &str) -> bool {
                false
            }
            fn cannot_close(&self, _: &str) -> bool {
                self.0
            }
        }
        use hideout_shell::handover as words;
        for admin in [true, false] {
            let mut f = fx(&format!("admin-{admin}"), &["ui.window"]);
            f.ui = f.ui.with_standalone(std::sync::Arc::new(Copy(admin)));
            f.ui.open(ID, Opener::TurnOn);
            let d = f.ui.dialog.clone().unwrap();
            assert_eq!((d.view.handover, d.view.cannot_close), (true, admin));
            let (line, note) = if admin {
                (
                    words::admin_dialog_line("Vulpes"),
                    words::admin_refusal_line(Some("Vulpes")),
                )
            } else {
                (
                    words::dialog_line("Vulpes"),
                    words::refusal_line(Some("Vulpes")),
                )
            };
            assert_eq!(d.handover_line(), Some(line));
            for late in [false, true] {
                let (st, log) = starter_log();
                if late {
                    assert!(f.ui.start_late_check(ID, Some(st)));
                } else {
                    assert!(f.ui.start_hand_over(ID, Some(st)));
                }
                while f.ui.finished_hand_over(true).is_some() {}
                assert!(log.lock().unwrap().is_empty());
                let lines: Vec<String> = f.ui.handover_notes.iter().map(|n| n.line()).collect();
                assert_eq!(lines, std::slice::from_ref(&note), "late {late}");
            }
        }
    }

    /// A copy that stays gives one note per app: two apps that waited show two notes.
    #[test]
    fn each_app_whose_copy_stays_gets_its_own_note() {
        struct Stays;
        impl crate::handover::Standalone for Stays {
            fn seen(&self, _: &str) -> crate::handover::Seen {
                crate::handover::Seen::Standalone
            }
            fn ask_to_quit(&self, _: &str) -> bool {
                false
            }
        }
        let mut f = fx("two-notes", &[]);
        f.ui = PermUi::new(&f.home, f.ui.hub.clone()).with_standalone(std::sync::Arc::new(Stays));
        let (st, log) = starter_log();
        f.ui.start_hand_over("app-a", Some(st.clone()));
        f.ui.start_late_check("app-b", Some(st));
        while f.ui.finished_hand_over(true).is_some() {}
        let mut ids: Vec<_> = f.ui.handover_notes.iter().map(|n| n.id.clone()).collect();
        ids.sort();
        assert_eq!(ids, ["app-a", "app-b"]);
        assert!(
            log.lock().unwrap().is_empty(),
            "nothing started beside a copy"
        );
    }

    /// A holder that cannot be verified (`Unsure`) is read as `hand_over` reads it: the late
    /// check starts nothing beside it and the note shows.
    #[test]
    fn the_late_check_refuses_an_unverified_holder() {
        struct Unverified;
        impl crate::handover::Standalone for Unverified {
            fn seen(&self, _: &str) -> crate::handover::Seen {
                crate::handover::Seen::Unsure
            }
            fn ask_to_quit(&self, _: &str) -> bool {
                false
            }
        }
        let mut f = fx("late-unsure", &[]);
        f.ui =
            PermUi::new(&f.home, f.ui.hub.clone()).with_standalone(std::sync::Arc::new(Unverified));
        let (st, log) = starter_log();
        f.ui.start_late_check("app-a", Some(st));
        while f.ui.finished_hand_over(true).is_some() {}
        assert!(
            log.lock().unwrap().is_empty(),
            "started beside an unsure holder"
        );
        assert_eq!(f.ui.handover_notes.len(), 1);
    }

    // ---- No switch where nothing is switched (#1534) ----

    const SCHEME: &str = "secrets.ref:vault";
    const SCHEME_LINE: &str = "Pass references to saved secrets (vault)";

    /// Every line the top of the Apps page draws, by accessible text.
    fn drawn_top(f: &mut Fx) -> Vec<String> {
        use hideout_shell::egui;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = hideout_shell::theme::tokens(true);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 2000.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| f.ui.top(ui, &t));
        });
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        nodes
            .iter()
            .flat_map(|(_, n)| [n.label(), n.value()])
            .flatten()
            .map(str::to_string)
            .collect()
    }

    fn sorted(items: &[&str]) -> Vec<String> {
        let mut all: Vec<String> = items.iter().map(|s| s.to_string()).collect();
        all.sort();
        all
    }

    fn granted_of(f: &Fx, id: &str) -> Vec<String> {
        let mut all = granted_raws(&view_of(f, id));
        all.sort();
        all
    }

    /// An answer as a Hideout from before #1534 could save it: `yes` allowed, the rest of the
    /// list off.
    fn saved_answer(f: &mut Fx, yes: &[&str]) {
        f.ui.open(ID, Opener::Header);
        let mut a = f.ui.dialog.as_ref().unwrap().allowed();
        let all: Vec<String> = a.chosen.drain(..).chain(a.declined.drain(..)).collect();
        (a.chosen, a.declined) = all.into_iter().partition(|r| yes.contains(&r.as_str()));
        f.ui.answer(PermAnswer::Allow(a)).expect("saved");
        // A secret reference allowed back then is written to the record: no Allow records one
        // now (#1586).
        if yes.contains(&SCHEME) {
            let mut reg = Registry::open_from_env(&f.home).unwrap();
            let m = reg.inventory.modules.get_mut(ID).unwrap();
            m.declined_permissions.retain(|p| p != SCHEME);
            m.granted.push(SCHEME.into());
            m.granted.sort();
            reg.inventory.save(&f.home.join("inventory.json")).unwrap();
            f.ui.refresh();
        }
        assert_eq!(granted_of(f, ID), sorted(yes));
    }

    fn row<'a>(s: &'a Section, raw: &str) -> &'a SectionItem {
        s.items.iter().find(|i| i.raw == raw).unwrap()
    }

    #[test]
    fn a_saved_answer_reads_no_switch_whether_it_was_allowed_or_off() {
        use hideout_shell::permission_dialog::{
            row_unchecked_earlier, NO_SWITCH_ROW, ROW_UNCHECKED,
        };
        const OWN: &str = "Not limited: Vulpes can do this on its own.";
        for (tag, yes) in [("ns-on", &[SCHEME, "ui.window"][..]), ("ns-off", &[][..])] {
            let mut f = fx(tag, &[SCHEME, "ui.window"]);
            saved_answer(&mut f, yes);
            for contains in [false, true] {
                let s = section_for(ID, &view(&f), contains).unwrap();
                assert_eq!(s.items.len(), 2);
                assert!(s.items.iter().all(|i| i.word == ItemWord::NoSwitch));
                assert!(!s.can_change, "{tag}: nothing for Change to do");
                assert_eq!(s.counts_text(), "2 with no switch");
            }
            let mut s = section_for(ID, &view(&f), false).unwrap();
            let earlier = row_unchecked_earlier("Vulpes");
            for (held, secret) in [
                (Held::Off, OWN),
                (Held::Outside, OWN),
                (Held::Contained, NO_SWITCH_ROW),
                (Held::ContainedDevices, NO_SWITCH_ROW),
                (Held::Unsaid, NO_SWITCH_ROW),
                (Held::Unchecked, ROW_UNCHECKED),
                (Held::UncheckedEarlier, earlier.as_str()),
            ] {
                s.held = held;
                let line = |raw: &str| s.row_line(row(&s, raw));
                assert_eq!(line("ui.window").as_deref(), Some(OWN), "{held:?}");
                assert_eq!(line(SCHEME).as_deref(), Some(secret), "{held:?}");
                assert_eq!(
                    s.row_said(row(&s, SCHEME)),
                    format!("Sensitive: {SCHEME_LINE}, No switch. {secret}")
                );
            }
            let drawn = drawn_top(&mut f);
            assert!(drawn
                .iter()
                .any(|l| l == "Vulpes \u{b7} Permissions, 2 with no switch"));
            assert!(
                !drawn
                    .iter()
                    .any(|l| (l.starts_with("Turn off") && !l.contains("keep my OK"))
                        || l == "Turn all off"
                        || l == "Change\u{2026}"),
                "{tag}: {drawn:?}"
            );
        }
    }

    #[test]
    fn a_waiting_item_with_no_switch_still_offers_change() {
        let mut f = updated_with_more("ns-wait", &[SCHEME, "ui.window"]);
        let s = section_for(ID, &view(&f), true).unwrap();
        for raw in [SCHEME, "ui.window"] {
            assert_eq!(row(&s, raw).word, ItemWord::Waits, "{raw}");
        }
        assert!(s.can_change);
        // A waiting row has the mark if there is one, and no line otherwise.
        let mut s = section_for(ID, &view(&f), false).unwrap();
        s.held = Held::Off;
        assert_eq!(
            s.row_line(row(&s, "ui.window")).as_deref(),
            Some("Not limited: Vulpes can do this on its own.")
        );
        s.held = Held::Contained;
        assert_eq!(s.row_line(row(&s, SCHEME)), None);
        assert!(drawn_top(&mut f).iter().any(|l| l == "Change\u{2026}"));
    }

    #[test]
    fn a_marked_item_with_a_switch_keeps_its_mark_and_turn_off() {
        let mut f = fx("ns-marked", &["files", "hid.raw", "ui.window"]);
        saved_answer(&mut f, &["files", "hid.raw", "ui.window"]);
        let s = section_for(ID, &view(&f), false).unwrap();
        for raw in ["files", "hid.raw"] {
            assert_eq!(row(&s, raw).word, ItemWord::Allowed, "{raw}");
            assert_eq!(
                s.row_line(row(&s, raw)).as_deref(),
                Some("Not limited: Vulpes can do this on its own."),
                "{raw}"
            );
        }
        assert_eq!(row(&s, "ui.window").word, ItemWord::NoSwitch);
        f.ui.turn_off(ID, "files");
        let s = section_for(ID, &view(&f), false).unwrap();
        assert_eq!(row(&s, "files").word, ItemWord::Off);
        assert!(s.can_change);
    }

    #[test]
    fn the_section_counts_say_what_has_no_switch() {
        let perms = ["hub.notify", "screens.write", SCHEME, "ui.window"];
        for (tag, perms, yes, counts, all_off) in [
            (
                "ns-count-only",
                &perms[2..],
                &perms[2..],
                "2 with no switch",
                false,
            ),
            (
                "ns-count-mixed",
                &perms[1..],
                &perms[1..],
                "1 allowed, 2 with no switch",
                true,
            ),
            (
                "ns-count-off",
                &perms[1..],
                &perms[2..],
                "0 allowed, 2 with no switch",
                false,
            ),
            ("ns-count-none", &perms[..2], &perms[..2], "2 allowed", true),
        ] {
            let mut f = fx(tag, perms);
            saved_answer(&mut f, yes);
            let s = section_for(ID, &view(&f), false).unwrap();
            assert_eq!(s.counts_text(), counts, "{tag}");
            let drawn = drawn_top(&mut f);
            let said = format!("Vulpes \u{b7} Permissions, {counts}");
            assert!(drawn.contains(&said), "{tag}: {drawn:?}");
            assert_eq!(
                drawn.iter().any(|l| l == "Turn all off"),
                all_off,
                "{tag}: {drawn:?}"
            );
        }
    }

    #[test]
    fn allow_records_the_untouched_answer_where_there_is_no_switch() {
        let perms = ["hub.notify", SCHEME, "ui.window"];
        // A box is ticked and counted.
        let mut f = fx("ns-allow", &perms);
        f.ui.open(ID, Opener::Change);
        let d = f.ui.dialog.clone().unwrap();
        assert_eq!(d.allow_label(), "Allow 1");
        f.ui.answer(PermAnswer::Allow(d.allowed())).unwrap();
        assert_eq!(granted_of(&f, ID), ["hub.notify", "ui.window"]);
        assert_eq!(view(&f).declined, [SCHEME]);
        assert!(view(&f).pending.is_empty());

        // No box counted: nothing at all is allowed.
        let mut f = fx("ns-allow-none", &perms);
        f.ui.open(ID, Opener::Change);
        let d = f.ui.dialog.as_mut().unwrap();
        d.set_checked("hub.notify", false);
        assert_eq!(d.allow_label(), "Allow none");
        let a = d.allowed();
        f.ui.answer(PermAnswer::Allow(a)).unwrap();
        assert!(granted_of(&f, ID).is_empty());
        assert_eq!(view(&f).declined.len(), 3);

        // No box at all.
        for (tag, how, label) in [
            ("ns-allow-bare", Opener::Change, "Allow"),
            ("ns-allow-start", Opener::TurnOn, "Allow and start"),
        ] {
            let mut f = fx(tag, &[SCHEME, "ui.window"]);
            f.ui.open(ID, how);
            let d = f.ui.dialog.clone().unwrap();
            assert_eq!(d.allow_label(), label);
            f.ui.answer(PermAnswer::Allow(d.allowed())).unwrap();
            assert_eq!(granted_of(&f, ID), ["ui.window"], "{tag}");
            assert_eq!(view(&f).declined, [SCHEME], "{tag}");
            assert!(!f.ui.needs_ok(ID), "{tag}");
        }
    }

    #[test]
    fn a_saved_off_stays_off_when_the_dialog_opens_for_other_items() {
        let mut f = fx("ns-stays-off", &["hub.notify", SCHEME, "ui.window"]);
        saved_answer(&mut f, &[]);
        f.ui.open(ID, Opener::Change);
        let d = f.ui.dialog.as_mut().unwrap();
        assert!(!item(d, "ui.window").checked);
        d.set_checked("hub.notify", true);
        let a = d.allowed();
        f.ui.answer(PermAnswer::Allow(a)).unwrap();
        assert_eq!(granted_of(&f, ID), ["hub.notify"]);
    }

    /// A changed app: only what was allowed before opens ticked, so a window item that is new
    /// is not allowed by this Allow, and one allowed before is.
    #[test]
    fn a_changed_app_keeps_the_untick_rule_where_there_is_no_switch() {
        for (tag, first, window) in [
            ("ns-void-new", &["hub.notify"][..], false),
            ("ns-void-had", &["hub.notify", "ui.window"][..], true),
        ] {
            let mut f = fx(tag, first);
            allow_all(&mut f, Opener::TurnOn).unwrap();
            unkey(&f);
            std::fs::write(&f.exe, b"program v2").unwrap();
            Registry::open_from_env(&f.home)
                .unwrap()
                .void_if_changed(ID, NOW)
                .unwrap();
            let all = manifest(&f.exe, &["hub.notify", SCHEME, "ui.window"]);
            std::fs::write(f.folder.join("module.toml"), all).unwrap();
            Registry::open(&f.home, false)
                .unwrap()
                .register_adopted(&f.folder, NOW, &|_, _| Ok(()))
                .unwrap();
            f.ui.refresh();
            f.ui.open(ID, Opener::Header);
            let d = f.ui.dialog.clone().unwrap();
            let w = item(&d, "ui.window");
            assert_eq!(
                (w.checked, w.before, w.asked),
                (window, false, false),
                "{tag}"
            );
            assert!(!item(&d, SCHEME).checked, "{tag}");
            f.ui.answer(PermAnswer::Allow(d.allowed())).unwrap();
            let want: &[&str] = if window {
                &["hub.notify", "ui.window"]
            } else {
                &["hub.notify"]
            };
            assert_eq!(granted_of(&f, ID), want, "{tag}");
        }
    }

    #[test]
    fn first_run_records_the_untouched_answer_per_app() {
        let first = |tag: &str, perms: &[&str]| {
            let mut f = fx(tag, perms);
            add_second(&mut f, &[SCHEME, "ui.window"]);
            f.ui.open_first_run();
            f
        };
        let allow = |f: &mut Fx| {
            let a = f.ui.first_run.as_ref().unwrap().allowed();
            assert_eq!(f.ui.answer_first_run(FirstRunAnswer::Allow(a)).len(), 2);
        };
        let label = |f: &Fx| f.ui.first_run.as_ref().unwrap().allow_label();

        let mut f = first("ns-fr-count", &["hub.notify", "ui.window"]);
        assert_eq!(label(&f), "Allow 1 item");
        let sections = &f.ui.first_run.as_ref().unwrap().sections;
        assert!(sections.iter().all(|s| s.view.group_ack.is_none()));
        allow(&mut f);
        assert_eq!(granted_of(&f, ID), ["hub.notify", "ui.window"]);
        assert_eq!(granted_of(&f, FOX), ["ui.window"]);

        let mut f = first("ns-fr-none", &["hub.notify", "ui.window"]);
        let d = f.ui.first_run.as_mut().unwrap();
        let v = d.sections.iter_mut().find(|s| s.id == ID).unwrap();
        v.set_checked("hub.notify", false);
        assert_eq!(label(&f), "Allow none");
        allow(&mut f);
        assert!(granted_of(&f, ID).is_empty() && granted_of(&f, FOX).is_empty());

        let mut f = first("ns-fr-bare", &["ui.window"]);
        assert_eq!(label(&f), "Allow");
        allow(&mut f);
        assert_eq!(granted_of(&f, ID), ["ui.window"]);
        assert_eq!(granted_of(&f, FOX), ["ui.window"]);
    }

    #[test]
    fn an_update_header_counts_only_what_has_a_switch() {
        let drawn = |tag: &str, more: &[&str]| {
            let mut f = updated_with_more(tag, more);
            f.ui.entries[0].enabled = true;
            assert_eq!(more_header(&f), Some(HeaderKind::More));
            drawn_top(&mut f)
        };
        let body = |lines: &[String]| {
            lines
                .iter()
                .find(|l| l.starts_with("Its update asks for"))
                .cloned()
                .unwrap_or_else(|| panic!("no update line in {lines:?}"))
        };
        let mixed = body(&drawn(
            "ns-up-mixed",
            &["provide:a.set", SCHEME, "ui.window"],
        ));
        assert!(
            mixed.starts_with("Its update asks for one new thing: \u{201c}")
                && mixed.ends_with("so apps that ask for it are told no.")
                && !mixed.contains("secrets")
                && !mixed.contains("Open a window"),
            "{mixed}"
        );
        for (tag, more, want) in [
            (
                "ns-up-one",
                &["ui.window"][..],
                update_no_switch_body(1, "Open a window"),
            ),
            (
                "ns-up-two",
                &["ui.window", SCHEME][..],
                update_no_switch_body(2, SCHEME_LINE),
            ),
        ] {
            let said = body(&drawn(tag, more));
            assert_eq!(said, want, "{tag}");
            assert!(
                !said.contains("until you allow") && !said.contains("told no"),
                "{said}"
            );
        }
    }

    /// #1586: a new build whose waiting items all have no switch says that, not what was
    /// allowed.
    #[test]
    fn a_new_build_header_with_nothing_to_switch_says_so() {
        use hideout_supervisor::words::RUNS_WITH_WHAT_YOU_ALLOWED;
        for (tag, more, title, body) in [
            (
                "ns-build-one",
                &["ui.window"][..],
                "Vulpes has 1 thing waiting for your OK",
                "It is \u{201c}Open a window\u{201d}. Hideout has nothing to turn on or off for it."
                    .to_string(),
            ),
            (
                "ns-build-two",
                &["ui.window", SCHEME][..],
                "Vulpes has 2 things waiting for your OK",
                format!(
                    "They include \u{201c}{SCHEME_LINE}\u{201d}. Hideout has nothing to turn \
                     on or off for them."
                ),
            ),
            (
                "ns-build-mixed",
                &["provide:a.set", "ui.window"][..],
                "Vulpes has 2 things waiting for your OK",
                RUNS_WITH_WHAT_YOU_ALLOWED.to_string(),
            ),
        ] {
            let mut f = updated_with_more(tag, more);
            let e = &mut f.ui.entries[0];
            e.enabled = true;
            e.view.bound.as_mut().unwrap().attested.last_mut().unwrap().by =
                hideout_registry::dev_folder::DEV_ATTESTED_BY.into();
            assert_eq!(
                header_kind(&e.view, true, true),
                Some(HeaderKind::MoreBuild)
            );
            let drawn = drawn_top(&mut f);
            assert!(drawn.iter().any(|l| l == title), "{tag}: {drawn:?}");
            assert!(drawn.contains(&body), "{tag}: {drawn:?}");
            assert_eq!(
                drawn.iter().any(|l| l == RUNS_WITH_WHAT_YOU_ALLOWED),
                body == RUNS_WITH_WHAT_YOU_ALLOWED,
                "{tag}: {drawn:?}"
            );
        }
    }

    #[test]
    fn a_command_waiting_for_a_list_with_no_switch_promises_no_choice() {
        use hideout_shell::permission_dialog::QUEUED_BODY;
        let mut f = fx("ns-queued", &[SCHEME, "ui.window"]);
        queue_for(&mut f, &[]);
        let drawn = drawn_top(&mut f);
        assert!(
            drawn.iter().any(|l| l == QUEUED_NO_SWITCH_BODY),
            "{drawn:?}"
        );
        assert!(!drawn.iter().any(|l| l == QUEUED_BODY));
        f.ui.open_queued(ID);
        let d = f.ui.dialog.clone().unwrap();
        assert_eq!(d.allow_label(), "Allow");
        assert!(d.items.iter().all(|i| !i.asked));

        let mut f = fx("ns-queued-mixed", &["hub.notify", "ui.window"]);
        queue_for(&mut f, &["hub.notify"]);
        let drawn = drawn_top(&mut f);
        assert!(drawn.iter().any(|l| l == QUEUED_BODY), "{drawn:?}");
    }

    #[test]
    fn turn_all_off_leaves_saved_answers_where_there_is_no_switch() {
        let all = ["hub.notify", SCHEME, "ui.window"];
        let mut f = fx("ns-all-off", &all);
        saved_answer(&mut f, &all);
        let entry = {
            let reg = Registry::open_from_env(&f.home).unwrap();
            hideout_router::ModuleEntry::from_registry(&reg, ID).unwrap()
        };
        f.ui.hub.act(|r| {
            r.add_module(entry);
            Vec::new()
        });
        let live = |f: &Fx| {
            let mut all = f.ui.hub.read(|r| r.module_grants(ID));
            all.sort();
            all
        };
        assert_eq!(live(&f), sorted(&all));

        f.ui.turn_all_off(ID);
        assert_eq!(granted_of(&f, ID), [SCHEME, "ui.window"]);
        assert_eq!(view(&f).declined, ["hub.notify"]);
        assert_eq!(live(&f), [SCHEME, "ui.window"]);
        let note = |f: &Fx| {
            f.ui.entries
                .iter()
                .find(|e| e.id == ID)
                .unwrap()
                .note
                .clone()
        };
        assert_eq!(note(&f), None);
        // Again, with nothing left to turn off: nothing changes.
        f.ui.turn_all_off(ID);
        assert_eq!(granted_of(&f, ID), [SCHEME, "ui.window"]);
        assert_eq!(live(&f), [SCHEME, "ui.window"]);
        assert_eq!(note(&f), None);
    }
}
