// SPDX-License-Identifier: MIT
//! The pages an app's installed file declares, for the ribbon before the app runs (#1743).
//!
//! Hideout draws a hub-made page, with a ribbon item, for each `page` panel in its own copy of an
//! app's file (the cold page, contract §2.4). That copy is taken when the app is added or
//! updated, and an update is offered only when the installed file names another version or
//! program. An app that adds a page in a rebuild with the same version (Thicket's Workbench) had
//! no item until it ran and registered the page itself, and it starts only on demand.
//!
//! So at Hideout start, and when an app joins, the panel host is handed Hideout's copy plus the
//! `page` panels (id, slot, title, icon; never one with a `when` clause) that the installed file
//! declares and the copy does not, when that file names the same app, version and program.
//! And the other way round (#1700): a `page` panel of the copy that the installed file no longer
//! declares is left out, when that file names the same app and program, whatever its version
//! (Thicket's old "AI" page, gone in a rebuild of the same version). Nothing else is taken from
//! it: the record, the grants and how the app starts are the copy's, and every start of it still
//! runs the Allow and program checks. Nothing is written.

use std::path::Path;

use hideout_contract::module::{clean_line, Context, Module, Slot};

/// The most characters of a page title taken from an installed file.
const TITLE_CHARS: usize = 40;
/// The most characters of an icon name taken from it (a name the hub maps to a glyph).
const ICON_CHARS: usize = 32;

use crate::discover::{self, Candidate, Origin};
use crate::find_installed::{self, Machine};

/// Every app's installed file Hideout can find on this PC, as the Found card finds them, read
/// once. Lab mode reads its own fake records (`find_installed::machine_for`).
pub fn found(home: &Path) -> Vec<Candidate> {
    discover::discover(machine(home).as_ref(), home, &[])
}

/// This PC's records and files, read only (lab mode: its own fake records). Tests see a PC with
/// nothing installed: they never read the real registry.
fn machine(home: &Path) -> Box<dyn Machine> {
    #[cfg(not(test))]
    {
        find_installed::machine_for(home, Box::new(find_installed::RealMachine))
    }
    #[cfg(test)]
    {
        let _ = home;
        Box::new(find_installed::NoFiles)
    }
}

/// The text of a found app's file: the one read from its folder, else its product's manifest
/// made for this PC.
fn text_of(m: &dyn Machine, c: &Candidate) -> Option<String> {
    match &c.origin {
        Origin::Folder(_) => c.text.clone(),
        Origin::Product(f) => {
            let p = find_installed::product(&f.id)?;
            find_installed::manifest_text(m, p, f).ok()
        }
    }
}

/// A path as compared here: forward slashes, no `\\?\`, ASCII lower case.
fn norm(p: &str) -> String {
    hideout_contract::path::strip_verbatim(p)
        .replace('\\', "/")
        .to_ascii_lowercase()
}

/// `held` (Hideout's copy) with its pages as the installed file `text` declares them, when that
/// file names the same id and its program is the copy's (`program`: where the finder found it,
/// if known): a page of the copy the file no longer declares is left out (unless the file names
/// another version and none of the copy's pages would stay: they wait for the update), and, when the file
/// also names the same version, a page the file adds is taken. Otherwise `held` unchanged.
/// Pages both have are never changed.
pub fn add_pages(mut held: Module, text: &str, program: Option<&Path>) -> Module {
    let parsed = Module::parse(text, &Context::default())
        .or_else(|_| Module::parse(text, &Context::app_file()));
    let Ok(file) = parsed else {
        return held;
    };
    let Some(run0) = held.run.as_ref().and_then(|r| r.first()).map(|r| norm(r)) else {
        return held;
    };
    let same_program = file
        .run
        .as_ref()
        .and_then(|r| r.first())
        .is_some_and(|r| norm(r) == run0)
        || program.is_some_and(|p| norm(&p.to_string_lossy()) == run0);
    if file.id != held.id || !same_program {
        return held;
    }
    let declared = |id: &str| {
        file.panels
            .iter()
            .any(|p| p.slot == Slot::Page && p.id == id)
    };
    let before = held.panels.len();
    let newer = file.version.trim() != held.version.trim();
    let keeps_a_page = held
        .panels
        .iter()
        .any(|p| p.slot == Slot::Page && declared(&p.id));
    // An update that would leave the app with no page until it is made keeps the old ones.
    if keeps_a_page || !newer {
        held.panels
            .retain(|p| p.slot != Slot::Page || declared(&p.id));
    }
    if held.panels.len() < before {
        log::info!(
            "pages: {}: {} page(s) its installed file no longer lists left out",
            held.id,
            before - held.panels.len()
        );
    }
    if newer {
        return held;
    }
    let new: Vec<_> = file
        .panels
        .into_iter()
        .filter(|p| p.slot == Slot::Page && p.when.is_none())
        .filter(|p| !held.panels.iter().any(|h| h.id == p.id))
        // The user never saw this file: its words are cleaned and cut like other text another
        // program wrote, and a page whose title is nothing once cleaned is not taken.
        .filter_map(|mut p| {
            p.title = clean_line(&p.title, TITLE_CHARS)?;
            p.icon = clean_line(&p.icon, ICON_CHARS).unwrap_or_default();
            Some(p)
        })
        .collect();
    if !new.is_empty() {
        log::info!(
            "pages: {}: {} page(s) from its installed file",
            held.id,
            new.len()
        );
        held.panels.extend(new);
    }
    held
}

/// `held` with its pages as its installed file declares them (see [`add_pages`]), from `found`.
pub fn with_installed(m: &dyn Machine, held: Module, found: &[Candidate]) -> Module {
    let Some(c) = found.iter().find(|c| c.id == held.id) else {
        return held;
    };
    match text_of(m, c) {
        Some(text) => add_pages(held, &text, c.program.as_deref()),
        None => held,
    }
}

/// [`with_installed`] on this PC's machine (lab mode: its fake records).
pub fn with_installed_here(home: &Path, held: Module, found: &[Candidate]) -> Module {
    with_installed(machine(home).as_ref(), held, found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const EXE: &str = "C:/Users/me/AppData/Local/Programs/Thicket/thicket.exe";

    /// Thicket's file as Hideout added it (no Workbench yet) or as installed now.
    fn file(version: &str, exe: &str, workbench: bool, extra: &str) -> String {
        let wb = if workbench {
            "[[ui.panels]]\nid = \"workbench\"\nslot = \"page\"\ntitle = \"Workbench\"\nicon = \"chat\"\n"
        } else {
            ""
        };
        format!(
            "id = \"thicket\"\nname = \"AI\"\nversion = \"{version}\"\nkind = \"adopted\"\n\
             family = \"vulpes\"\nhub = \"1.6\"\nrun = [\"{exe}\", \"hub\"]\n\n\
             [activation]\non = [\"open\", \"call\"]\n\n\
             [[ui.panels]]\nid = \"page\"\nslot = \"page\"\ntitle = \"AI\"\nicon = \"sparkle\"\n\n\
             {wb}\n{extra}"
        )
    }

    fn held() -> Module {
        Module::parse(&file("0.1.0", EXE, false, ""), &Context::default()).unwrap()
    }

    fn pages(m: &Module) -> Vec<&str> {
        m.panels.iter().map(|p| p.id.as_str()).collect()
    }

    #[test]
    fn a_page_the_installed_file_adds_is_drawn_from_the_start() {
        let m = add_pages(held(), &file("0.1.0", EXE, true, ""), None);
        assert_eq!(pages(&m), ["page", "workbench"]);
        let wb = &m.panels[1];
        assert_eq!((wb.title.as_str(), wb.icon.as_str()), ("Workbench", "chat"));
        // The panel host draws its page (the cold page, §2.4) before the app runs.
        let mut host = hideout_shell::hideout_panels::PanelHost::default();
        host.set_manifest(m.clone());
        let page = host.panel(&hideout_shell::hideout_panels::PanelKey::new(
            "thicket",
            "workbench",
        ));
        assert!(page.is_some_and(|p| p.cold));
        // Nothing else comes from the file.
        let mut back = m.clone();
        back.panels.truncate(1);
        assert_eq!(back, held());
    }

    #[test]
    fn another_version_or_program_or_app_adds_nothing() {
        for text in [
            file("0.2.0", EXE, true, ""),
            file("0.1.0", "C:/Elsewhere/thicket.exe", true, ""),
            file("0.1.0", EXE, true, "").replace("id = \"thicket\"", "id = \"other\""),
            "not toml [".to_string(),
        ] {
            assert_eq!(add_pages(held(), &text, None), held(), "{text}");
        }
    }

    /// Thicket's old "AI" page: the installed file of the same app and program lists only the
    /// Workbench now, so the copy's page goes, at the same version or another one (#1700).
    #[test]
    fn a_page_the_installed_file_no_longer_lists_is_left_out() {
        const OLD_PAGE: &str =
            "[[ui.panels]]\nid = \"page\"\nslot = \"page\"\ntitle = \"AI\"\nicon = \"sparkle\"\n\n";
        let only_workbench = |version: &str| file(version, EXE, true, "").replace(OLD_PAGE, "");
        let same = add_pages(held(), &only_workbench("0.1.0"), None);
        assert_eq!(pages(&same), ["workbench"]);
        // Another version that would leave no page: the held pages stay until the update.
        let newer = add_pages(held(), &only_workbench("0.2.0"), None);
        assert_eq!(pages(&newer), ["page"]);
        // Another version that keeps one: only the page it no longer lists goes.
        let two = Module::parse(&file("0.1.0", EXE, true, ""), &Context::default()).unwrap();
        assert_eq!(
            pages(&add_pages(two, &only_workbench("0.2.0"), None)),
            ["workbench"]
        );
        // Another program or another app: nothing changes.
        let elsewhere = only_workbench("0.1.0").replace(EXE, "C:/Elsewhere/thicket.exe");
        assert_eq!(add_pages(held(), &elsewhere, None), held());
        let other = only_workbench("0.1.0").replace("id = \"thicket\"", "id = \"other\"");
        assert_eq!(add_pages(held(), &other, None), held());
        // A page with a `when` clause is still listed.
        let later = file("0.1.0", EXE, false, "").replace(
            "icon = \"sparkle\"\n",
            "icon = \"sparkle\"\nwhen = \"gpu.reserved\"\n",
        );
        assert_eq!(add_pages(held(), &later, None), held());
    }

    #[test]
    fn the_found_program_counts_when_the_file_names_it_otherwise() {
        let text = file("0.1.0", "C:/Elsewhere/thicket.exe", true, "");
        let found = PathBuf::from(r"C:\Users\me\AppData\Local\Programs\Thicket\thicket.exe");
        assert_eq!(
            pages(&add_pages(held(), &text, Some(&found))),
            ["page", "workbench"]
        );
    }

    #[test]
    fn only_pages_without_a_when_and_never_a_changed_one() {
        let extra =
            "[[ui.panels]]\nid = \"tile\"\nslot = \"tile\"\ntitle = \"AI\"\nicon = \"x\"\n\n\
                     [[ui.panels]]\nid = \"later\"\nslot = \"page\"\ntitle = \"Later\"\n\
                     icon = \"x\"\nwhen = \"gpu.reserved\"\n";
        let text = file("0.1.0", EXE, false, extra).replace(
            "title = \"AI\"\nicon = \"sparkle\"",
            "title = \"Renamed\"\nicon = \"x\"",
        );
        let m = add_pages(held(), &text, None);
        assert_eq!(m, held());
    }

    #[test]
    fn a_title_from_the_installed_file_is_cleaned_and_cut() {
        // TOML escapes: a right-to-left override and a line break in one title, a zero-width
        // space alone in another.
        let extra = format!(
            "[[ui.panels]]\nid = \"long\"\nslot = \"page\"\ntitle = \"Work\\u202Ebench\\n{}\"\n\
             icon = \"chat\"\n\n[[ui.panels]]\nid = \"blank\"\nslot = \"page\"\n\
             title = \"\\u200B \"\nicon = \"x\"\n",
            "x".repeat(80)
        );
        let m = add_pages(held(), &file("0.1.0", EXE, false, &extra), None);
        assert_eq!(pages(&m), ["page", "long"], "a blank title is not taken");
        let t = &m.panels[1].title;
        assert!(t.starts_with("Workbench x"), "{t}");
        assert_eq!(t.chars().count(), TITLE_CHARS);
        assert!(t.ends_with('\u{2026}'));
    }

    #[test]
    fn a_found_folder_app_is_matched_by_id() {
        let c = Candidate {
            id: "thicket".into(),
            name: "AI".into(),
            version: "0.1.0".into(),
            origin: Origin::Folder(PathBuf::from("C:/Users/me/AppData/Local/Programs/Thicket")),
            program: Some(PathBuf::from(EXE)),
            text: Some(file("0.1.0", EXE, true, "")),
            update_of: None,
            older: false,
        };
        let m = with_installed(&find_installed::NoFiles, held(), std::slice::from_ref(&c));
        assert_eq!(pages(&m), ["page", "workbench"]);
        let mut other = c.clone();
        other.id = "someone-else".into();
        assert_eq!(
            with_installed(&find_installed::NoFiles, held(), &[other]),
            held()
        );
    }
}
