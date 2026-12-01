// SPDX-License-Identifier: MIT
//! Old answers don't count once a switch appears (#1586, contract §6.1). An item listed with no
//! switch may carry a saved answer nobody could act on; the build that gives it a switch has to
//! ask again, once.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::path::PathBuf;

use hideout_contract::capability::has_switch;
use hideout_registry::Registry;

const NOW: &str = "2026-11-29T12:00:00Z";
const ID: &str = "example.guard";
const OTHER: &str = "hub.notify";

/// The items that have shipped with no switch. Written out here, and never read from
/// [`has_switch`]: an item stays on this list after it gets one.
const SHIPPED_WITHOUT_A_SWITCH: [&str; 2] = ["ui.window", "secrets.ref:vault"];

const RULE: &str = "has a switch now, so an answer saved while it had none may not count: saved \
allowed, saved off, `last_choice` and any outside program's answer are ignored once (with a mark, \
so it is asked once), and the item waits for the user's OK. See docs/hideout-contract.md, \
\"Giving a listed item a switch\"";

#[derive(Clone, Copy, Debug)]
enum Saved {
    Allowed,
    Off,
    LastChoice,
}

fn temp(name: &str) -> PathBuf {
    let dir = crate::scratch::temp_dir()
        .join("hideout-no-switch-guard")
        .join(format!("{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A hub folder whose one app asks for `item` and has `saved` as its record of it.
fn seeded(name: &str, item: &str, saved: Saved) -> PathBuf {
    let install = temp(&format!("{name}-install"));
    let exe = install.join("app.exe");
    std::fs::write(&exe, b"placeholder, not a program").unwrap();
    let folder = temp(&format!("{name}-manifest"));
    let exe = exe.display().to_string().replace('\\', "/");
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Example\"\nversion = \"1.0.0\"\nkind = \"adopted\"\n\
             family = \"arete\"\nhub = \"1.0\"\nrun = [\"{exe}\"]\napi = {{ arete = \"1.0\" }}\n\
             permissions = [\"{item}\", \"{OTHER}\"]\n"
        ),
    )
    .unwrap();
    let home = temp(&format!("{name}-home"));
    let mut reg = Registry::open(&home, true).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    // A real Allow first, so the record has the binding a saved answer comes with.
    let code = reg.permission_list(ID).unwrap().code().to_string();
    let other = [OTHER.to_string()];
    reg.approve_listed(ID, &code, &other, &[], NOW, "dialog", false)
        .unwrap();
    let m = reg.inventory.modules.get_mut(ID).unwrap();
    m.pending_permissions.retain(|p| p != item);
    m.declined_permissions.retain(|p| p != item);
    match saved {
        Saved::Allowed => {
            m.granted.push(item.into());
            m.granted.sort();
        }
        Saved::Off => m.declined_permissions.push(item.into()),
        Saved::LastChoice => {
            m.pending_permissions.push(item.into());
            m.last_choice.push(item.into());
        }
    }
    reg.inventory.save(&home.join("inventory.json")).unwrap();
    home
}

#[test]
fn an_answer_saved_with_no_switch_does_not_count_once_there_is_one() {
    for (n, item) in SHIPPED_WITHOUT_A_SWITCH.iter().enumerate() {
        for saved in [Saved::Allowed, Saved::Off, Saved::LastChoice] {
            let home = seeded(&format!("{n}-{saved:?}"), item, saved);
            let reg = Registry::open(&home, true).unwrap();
            let m = &reg.inventory.modules[ID];
            let has = |list: &[String]| list.iter().any(|i| i == item);
            let (allowed, off, last) = (
                has(&m.granted),
                has(&m.declined_permissions),
                has(&m.last_choice),
            );
            if has_switch(item) {
                assert!(
                    !allowed && !off && !last && has(&m.pending_permissions),
                    "{item} (saved {saved:?}) {RULE}"
                );
            } else {
                // No switch: nothing asks again, and the saved answer stays as it is.
                let kept = match saved {
                    Saved::Allowed => allowed && !off,
                    Saved::Off => off && !allowed,
                    Saved::LastChoice => last && !allowed && !off,
                };
                assert!(kept, "{item} (saved {saved:?}) was not kept: {m:?}");
            }
        }
    }
}
