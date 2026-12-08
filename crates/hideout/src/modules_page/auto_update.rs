// SPDX-License-Identifier: MIT
//! A dev-folder app's update applies on its own after a rebuild settles (slice 8b, #1700),
//! when its changed app file asks for nothing new.
//!
//! No new watch and no timer: the rebuild watch's settle is the event (it already asks the Apps
//! page to read the app's own file again, F16), and the compare is F16's
//! ([`crate::discover::dev_file`]). This only decides whether the update needs the user: it
//! does when the new file asks for a permission or a secret the user never answered, when
//! something already waits for their OK, or when it is an older version. Then the row keeps
//! **Update in Hideout** (or **Go back to ...**), and Allow stays the only thing that grants.
//! Otherwise the page runs the same update a press would.

use hideout_contract::module::{Context, Module};
use hideout_registry::Registry;

use crate::discover::Candidate;

/// Whether the changed app file `c` of an app Hideout holds asks for nothing the user has not
/// answered: every permission it asks for is granted or was declined, every secret it declares
/// the held file declared too, it runs the same program with the same arguments and hosts the
/// same entries ([`same_programs`]), nothing waits for an OK now, and it is not an older
/// version. Reads only.
pub(crate) fn asks_nothing_new(reg: &Registry, c: &Candidate) -> bool {
    if c.older || c.update_of.is_none() {
        return false;
    }
    let Some(text) = c.text.as_deref() else {
        return false;
    };
    let Ok(new) = Module::parse(text, &Context::app_file()) else {
        return false;
    };
    let Some(entry) = reg.inventory.modules.get(&c.id) else {
        return false;
    };
    let clear = reg
        .permission_view(&c.id)
        .is_ok_and(|v| v.pending.is_empty() && v.void.is_none());
    if !clear || !entry.pending_permissions.is_empty() {
        return false;
    }
    let answered = |p: &str| {
        entry.granted.iter().any(|g| g == p) || entry.declined_permissions.iter().any(|d| d == p)
    };
    if !new.permissions.iter().all(|p| answered(&p.to_string())) {
        return false;
    }
    let Some(held) = reg.manifest(&c.id) else {
        return false;
    };
    if !same_programs(&held, &new, c.program.as_deref()) {
        return false;
    }
    let names: Vec<&str> = held.secrets.iter().map(|s| s.name.as_str()).collect();
    new.secrets.iter().all(|s| names.contains(&s.name.as_str()))
}

/// The same program line as the held file: `run[0]` is the same program on disk (`program`,
/// as the add resolves it, against the held absolute path), the arguments are equal, and every
/// hosted entry has the same id, arguments and address, and every `[[local_service]]` is the
/// same. A changed line voids what was allowed
/// (the binding names the program and its arguments), so it waits for the user's press.
fn same_programs(held: &Module, new: &Module, program: Option<&std::path::Path>) -> bool {
    let (Some(h), Some(n)) = (held.run.as_deref(), new.run.as_deref()) else {
        return false;
    };
    let same_exe = match (h.first(), program) {
        (Some(h), Some(p)) => match (std::fs::canonicalize(h), std::fs::canonicalize(p)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        },
        _ => false,
    };
    if !same_exe || h.get(1..) != n.get(1..) {
        return false;
    }
    // An entry's `run[0]` that is the file's own program is rewritten by the add: it counts as
    // "the app's program" on both sides.
    let hosted = |m: &Module| -> Vec<(String, Vec<String>, Option<String>)> {
        let own = m.run.as_ref().and_then(|r| r.first());
        m.launches
            .iter()
            .filter(|l| l.hosted)
            .map(|l| {
                let mut run = l.run.clone();
                if let Some(first) = run
                    .first_mut()
                    .filter(|f| own.is_some_and(|o| o.as_str() == f.as_str()))
                {
                    first.clear();
                }
                (l.id.clone(), run, l.address.clone())
            })
            .collect()
    };
    // (v1.39) What the hub would start for the app is part of the line too: a changed
    // `[[local_service]]` waits for the user's press like a changed program.
    hosted(held) == hosted(new) && held.local_services == new.local_services
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discover::tests::{dev_app, Disk, DEV_APP};
    use crate::discover::{dev_file, DevFile};

    fn changed(d: &crate::discover::tests::DevApp) -> Candidate {
        match dev_file(&Disk, &d.home, DEV_APP) {
            Some(DevFile::Changed(c)) => *c,
            _ => panic!("the app file should differ"),
        }
    }

    /// A rebuild whose file asks for what was allowed applies by itself; one that asks for a
    /// new permission or a new secret keeps the button.
    #[test]
    fn only_a_file_that_asks_for_nothing_new_applies_by_itself() {
        let d = dev_app("auto-same", false);
        d.write("Foxglove Two", "\"hub.notify\"");
        let c = changed(&d);
        assert!(asks_nothing_new(&d.registry(), &c));
        // Asks for a permission nobody answered.
        d.write("Foxglove Two", "\"hub.notify\", \"ui.window\"");
        let c = changed(&d);
        assert!(!asks_nothing_new(&d.registry(), &c));
        // An older version is a press (Go back to ...).
        let mut older = changed(&d);
        older.older = true;
        assert!(!asks_nothing_new(&d.registry(), &older));
        // No text: nothing is decided from a file that wasn't read.
        let mut blank = changed(&d);
        blank.text = None;
        assert!(!asks_nothing_new(&d.registry(), &blank));
    }

    /// One more argument on the program line voids what was allowed: it keeps the button.
    #[test]
    fn an_extra_argument_keeps_the_button() {
        let d = dev_app("auto-args", false);
        d.write("Foxglove Two", "\"hub.notify\"");
        let mut c = changed(&d);
        let text = c.text.clone().unwrap();
        let run = text.lines().find(|l| l.starts_with("run = [")).unwrap();
        let more = run.replace("\"]", "\", \"--extra\"]");
        c.text = Some(text.replace(run, &more));
        assert!(!asks_nothing_new(&d.registry(), &c));
        // Another program keeps it too.
        let mut other = changed(&d);
        other.program = Some(d.app.join("module.toml"));
        assert!(!asks_nothing_new(&d.registry(), &other));
    }

    /// A new secret needs the user too.
    #[test]
    fn a_new_secret_keeps_the_button() {
        let d = dev_app("auto-secret", false);
        d.write("Foxglove Two", "\"hub.notify\"");
        let mut c = changed(&d);
        let text = c.text.clone().unwrap();
        c.text = Some(format!(
            "{text}\n[[secrets]]\nname = \"token\"\nlabel = \"Token\"\n"
        ));
        assert!(!asks_nothing_new(&d.registry(), &c));
    }
}
