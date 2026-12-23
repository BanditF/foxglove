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
    dialog_from(home, &reg, &v, id, reason)
}

/// [`build_dialog`] for a dialog the user is about to see and answer (only `PermUi`'s opens). A
/// changed program whose grants are still recorded as allowed (its start was refused, and nothing
/// has run the check that sends them back to waiting) would show a list without them, and the
/// Allow would then be refused as "the list changed" (the Workbench after an update, 2026-12-18:
/// "0 asked", then the list again). The same check Turn on and the Allow run is run first, so the
/// dialog shows what the Allow is checked against. It only narrows: grants go back to waiting,
/// nothing is allowed. A failure leaves it to the Allow's own check. Other callers (the keyboard
/// dialog's "Nothing leaves this PC." look) use [`build_dialog`], which writes nothing.
pub fn build_dialog_to_answer(
    home: &Path,
    id: &str,
    reason: Option<Reason>,
) -> Result<PermDialog, String> {
    let mut reg = Registry::open_from_env(home).map_err(|e| format!("{e:?}"))?;
    if reg.binding_void(id).is_some() {
        if let Err(e) = reg.void_if_changed(id, &hideout_registry::catalogs::now_utc()) {
            log::warn!("permissions: {id}: the changed app's grants were not checked ({e:?})");
        }
    }
    let v = reg.permission_view(id).map_err(|e| format!("{e:?}"))?;
    dialog_from(home, &reg, &v, id, reason)
}

fn dialog_from(
    home: &Path,
    reg: &Registry,
    v: &View,
    id: &str,
    reason: Option<Reason>,
) -> Result<PermDialog, String> {
    let after_void = v.void.is_some() || !v.last_choice.is_empty();
    // #1465: the app file changed under "Keep my OK": the Sensitive items that waited are shown
    // pre-checked as allowed before (still unconfirmed, so Allow counts them only after the user
    // confirms them).
    let kept = matches!(reason, None | Some(Reason::Kept)) && kept_changed(v);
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
                info: false,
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
    let keep = keep_choice(v);
    // A kept grant whose update asked for more: only what was never answered is New.
    let more =
        reason.is_none() && v.void.is_none() && v.bound.is_some() && !asked_pending(v).is_empty();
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
    let reach = reach_of(reg.hub.appcontainer(), running_as(home, id), v);
    // #2062: a network item nobody ever answered is information for a program that runs as an
    // ordinary program. A saved decline, allow or earlier choice (or an item kept from an
    // earlier version) keeps its box, so what the hub still enforces can be undone.
    // Decided from the setting and the grants alone, never from how the app happens to run now.
    let by_grants = Held::of(reg.hub.appcontainer(), &granted_raws(v));
    for i in items.iter_mut() {
        i.info = i.allowable && by_grants.network_info(&i.raw, answered(v, &i.raw, i.kept));
    }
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
            answered: true,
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
            answered: !waits || answered(v, &i.raw, i.kept),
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
    let section = Section {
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
        info_held: Held::of(contains, &granted_raws(v)),
    };
    Some(section)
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

/// Whether the dialog shows the asked item `raw` as information, with no box (#2062): a network
/// item nobody answered, for an app that runs as an ordinary program (`held`: as it runs now).
fn shown_as_info(v: &View, held: Held, raw: &str) -> bool {
    let kept = v.listing.items.iter().any(|i| i.raw == raw && i.kept);
    held.network_info(raw, answered(v, raw, kept))
}

/// Whether the app has a saved answer that keeps the switch of the network item `raw` (#2062):
/// one for the item itself, or any saved network answer at all (a decline survives an update
/// that words the address another way, and the item may be the same one). `kept`: the item is
/// off from an earlier version.
fn answered(v: &View, raw: &str, kept: bool) -> bool {
    let net = |r: &str| r == "net" || r.starts_with("net.connect:") || r.starts_with("net.listen:");
    kept || v.declined.iter().any(|d| d == raw || net(d))
        || v.last_choice.iter().any(|d| d == raw || net(d))
        || v.granted.iter().any(|g| g.raw == raw || net(&g.raw))
}

/// The app's list can be allowed and has no box at all (#1534, #2062). `held`: how the app runs.
fn nothing_to_switch(v: &View, held: Held) -> bool {
    let mut asked = v
        .listing
        .items
        .iter()
        .filter(|i| i.state == ItemState::Asked)
        .peekable();
    asked.peek().is_some() && asked.all(|i| !has_switch(&i.raw) || shown_as_info(v, held, &i.raw))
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

impl Entry {
    /// How the app runs by the setting and what it is allowed alone (#1529, #2062): how it
    /// happens to run now never makes a network item information.
    fn held(&self) -> Held {
        Held::of(self.contains, &granted_raws(&self.view))
    }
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
        match build_dialog_to_answer(&self.home, id, reason) {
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
            .filter_map(|id| build_dialog_to_answer(&self.home, id, None).ok())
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
                    match build_dialog_to_answer(&self.home, &d.id, Some(Reason::ListChanged)) {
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
            if nothing_to_switch(&e.view, e.held()) {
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
                    let held = e.held();
                    p.retain(|i| has_switch(&i.raw) && !shown_as_info(&e.view, held, &i.raw));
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
            s.run_as(e.runs);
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
#[path = "permission_actions_tests.rs"]
mod tests;
