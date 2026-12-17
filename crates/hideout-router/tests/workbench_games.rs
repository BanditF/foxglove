// SPDX-License-Identifier: MIT
//! #2022: the Workbench's own `module.toml`, registered the ways the real hub registers it (an
//! adopted file beside Hideout; a lab folder), is not first-party there. Its read of
//! `hub.gaming.games` must still be an ordinary ask that the user's Allow grants, and the names
//! must then reach it (PR 2021's feature). Window-free, no pipe.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::path::PathBuf;
use std::time::Instant;

use hideout_contract::capability::{Holder, Source};
use hideout_contract::module::{Context, Module};
use hideout_registry::lab::LAB_MODULES_DIR;
use hideout_registry::permission::{Group, ItemState};
use hideout_registry::Registry;
use hideout_router::gaming::Proc;
use hideout_router::{ModuleEntry, Origin, Out, Router, Settings};
use serde_json::{json, Value};

const REAL: &str = include_str!("../../hideout-workbench/module.toml");
const ID: &str = "hideout.workbench";
const GAMES: &str = "facts.read:hub.gaming.games";
const NOW: &str = "2026-12-16T12:00:00Z";

fn temp(name: &str) -> PathBuf {
    let dir = crate::scratch::temp_dir()
        .join("hideout-workbench-games-tests")
        .join(format!("{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn real_permissions() -> Vec<String> {
    let m = Module::parse(REAL, &Context::default()).expect("the Workbench's manifest reads");
    let p: Vec<String> = m.permissions.iter().map(|c| c.to_string()).collect();
    assert!(p.iter().any(|s| s == GAMES), "{p:?}");
    p
}

/// A router with `reg`'s Workbench entry connected as a module; returns it with the connection.
fn connect(reg: &Registry) -> (Router, hideout_router::ConnId) {
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    let e = ModuleEntry::from_registry(reg, ID).expect("the entry");
    assert_eq!(e.holder, Holder::ThirdParty(Source::Sideload));
    r.add_module(e);
    let c = r.connect(Origin::Pipe);
    r.set_token(ID, "tok");
    let init = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
        "id":ID,"version":"0.1.0","instance":"i","token":"tok","hub":"1.3",
        "api":{"foxglove":"1.13"}}});
    let out = r.receive(c, &init.to_string(), Instant::now());
    assert!(
        out.iter()
            .any(|o| matches!(o, Out::Send(x, v) if *x == c && v.get("result").is_some())),
        "{out:?}"
    );
    (r, c)
}

fn names_read(r: &mut Router, c: hideout_router::ConnId) -> Value {
    r.set_gaming_games(vec![Proc {
        pid: 10,
        created: 1,
        exe: "tarkov.exe".into(),
        name: "Escape from Tarkov".into(),
    }]);
    let m =
        json!({"jsonrpc":"2.0","id":5,"method":"facts.get","params":{"key":"hub.gaming.games"}});
    let out = r.receive(c, &m.to_string(), Instant::now());
    out.into_iter()
        .find_map(|o| match o {
            Out::Send(x, v) if x == c && v.get("id") == Some(&json!(5)) => Some(v),
            _ => None,
        })
        .expect("an answer")
}

/// Adopted beside Hideout (`kind = "adopted"`, the Workbench's real permissions): the review lists
/// the games read as an ordinary ask, and after Allow the names reach the app.
#[test]
fn the_adopted_workbench_is_asked_and_after_allow_reads_the_games() {
    let install = temp("adopted-install");
    std::fs::write(install.join("hideout-workbench.exe"), b"stand-in").unwrap();
    let exe = install
        .join("hideout-workbench.exe")
        .display()
        .to_string()
        .replace('\\', "/");
    let perms: Vec<String> = real_permissions()
        .iter()
        // The service the real file declares is not part of an adopted file.
        .filter(|p| !p.starts_with("local.service:"))
        .map(|p| format!("\"{p}\""))
        .collect();
    let folder = temp("adopted-manifest");
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Workbench\"\nversion = \"0.1.0\"\nkind = \"adopted\"\nfamily = \"hideout\"\nhub = \"1.16\"\nrun = ['{exe}']\npermissions = [{}]\n",
            perms.join(", ")
        ),
    )
    .unwrap();
    let mut reg = Registry::open(&temp("adopted-home"), true).unwrap();
    reg.register_adopted(&folder, NOW, &|_, _| Ok(())).unwrap();
    assert_eq!(
        reg.inventory.modules[ID].holder(),
        Holder::ThirdParty(Source::Sideload)
    );
    let list = reg.permission_list(ID).unwrap();
    let item = list.items.iter().find(|i| i.raw == GAMES).expect("listed");
    assert_eq!(item.state, ItemState::Asked, "{item:?}");
    assert_ne!(item.group, Group::CantBeAllowed);
    assert_eq!(item.line, "See which games are running");
    // Nothing is granted by asking: the app is refused until the Allow.
    reg.approve_listed(
        ID,
        list.code(),
        &list
            .items
            .iter()
            .filter(|i| i.state == ItemState::Asked)
            .map(|i| i.raw.clone())
            .collect::<Vec<_>>(),
        &[],
        NOW,
        "dialog",
        false,
    )
    .unwrap();
    assert!(reg.inventory.modules[ID].granted.iter().any(|g| g == GAMES));
    let (mut r, c) = connect(&reg);
    let v = names_read(&mut r, c);
    assert_eq!(
        v["result"]["value"]["running"],
        json!(["Escape from Tarkov"]),
        "{v}"
    );
}

/// A lab folder with the real manifest as it ships: granted as asked, and the names reach it.
#[test]
fn the_lab_workbench_is_granted_the_games_read_and_reads_the_names() {
    let home = temp("lab-home");
    let dir = home.join(LAB_MODULES_DIR).join(ID);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("module.toml"), REAL).unwrap();
    std::fs::write(dir.join("hideout-workbench.exe"), b"stand-in").unwrap();
    let mut reg = Registry::open(&home, false).unwrap();
    reg.load_lab();
    assert!(
        reg.inventory.modules.contains_key(ID),
        "{:?}",
        reg.lab_report
    );
    assert!(reg.inventory.modules[ID].granted.iter().any(|g| g == GAMES));
    let (mut r, c) = connect(&reg);
    let v = names_read(&mut r, c);
    assert_eq!(
        v["result"]["value"]["running"],
        json!(["Escape from Tarkov"]),
        "{v}"
    );
}
