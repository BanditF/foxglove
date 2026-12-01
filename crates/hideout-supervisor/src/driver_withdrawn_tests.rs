// SPDX-License-Identifier: MIT
//! #1575: an app taken back after a hub restart is judged by the version it runs, and a
//! withdrawal ends once nothing names that version, whichever version is installed. A lab
//! module and `lab-withdrawn.json` stand in for a catalog; nothing is started.

use super::*;
use hideout_contract::capability::Holder;
use hideout_registry::lab::{LAB_MODULES_DIR, LAB_WITHDRAWN_FILE};
use hideout_router::{ModuleEntry, Origin, Out, Router, Settings};
use serde_json::json;

/// Installed as 0.5.0.
const ID: &str = "example.lab.withdrawn";
const VIEWER: &str = "example.lab.viewer";

/// A lab hub folder of its own in temp.
struct Lab {
    home: PathBuf,
}

impl Lab {
    fn new(tag: &str) -> Lab {
        let name = format!("hideout-takeback-{}-{tag}", std::process::id());
        let home = crate::scratch::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&home);
        let dir = home.join(LAB_MODULES_DIR).join(ID);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("module.toml"),
            format!(
                "id = \"{ID}\"\nname = \"Lab art\"\nversion = \"0.5.0\"\nkind = \"service\"\n\
                 family = \"third-party\"\nhub = \"1.0\"\nvisibility = \"private\"\n\
                 provides = [\"channel:previews\"]\nrun = [\"missing.exe\"]\n"
            ),
        )
        .unwrap();
        Lab { home }
    }

    /// The registry as it reads once `version`, or nothing, is withdrawn.
    fn withdraws(&self, version: Option<&str>) -> Registry {
        let doc = match version {
            Some(v) => json!({ ID: {"version": v, "reason": "placeholder reason"} }),
            None => json!({}),
        };
        std::fs::write(self.home.join(LAB_WITHDRAWN_FILE), doc.to_string()).unwrap();
        let mut reg = Registry::open(&self.home, false).unwrap();
        reg.load_lab();
        reg
    }

    /// A program in the app's folder for `version`.
    fn program(&self, version: &str) -> PathBuf {
        let versions = self.home.join("modules").join(ID);
        versions.join(version).join("app.exe")
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn hub(reg: &Registry) -> Hub {
    let mut r = Router::new(Settings::default(), Box::new(|_, a| a.to_vec()));
    r.load_registry(reg);
    let (events, rx) = mpsc::channel();
    std::mem::forget(rx);
    Hub::new(r, events)
}

fn record(version: Option<&str>, exe: PathBuf) -> Record {
    Record {
        instance: 1,
        pid: 1,
        started: None,
        token: "tok".into(),
        exe,
        sha256: String::new(),
        job: String::new(),
        image: None,
        earlier: None,
        version: version.map(String::from),
    }
}

/// The app connects and offers its channel to a viewer allowed to open it: whether it is
/// asked for one. Both leave again.
fn gets_channel(hub: &Hub) -> bool {
    let mut asked = false;
    hub.act(|r| {
        r.add_module(ModuleEntry {
            id: VIEWER.into(),
            name: "Lab viewer".into(),
            holder: Holder::FirstParty,
            granted: vec![format!("channel.open:{ID}/previews")],
            catalog_provide: None,
            channel_risk: Default::default(),
            activate_on_call: false,
            panels: None,
            settings_dir: String::new(),
            data_dir: String::new(),
            registered_version: None,
        });
        r.set_token(VIEWER, "tok");
        let now = Instant::now();
        let join = |r: &mut Router, id: &str, channels: &[&str]| {
            let c = r.connect(Origin::Bridged(id.to_string()));
            let init = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
                "id":id,"version":"0.5.0","instance":"i","token":"tok","hub":"1.5"}});
            r.receive(c, &init.to_string(), now);
            let lists = json!({"jsonrpc":"2.0","id":1,"method":"module.register","params":{
                "methods":[],"facts":[],"channels":channels,"apis":{}}});
            r.receive(c, &lists.to_string(), now);
            let ready = r#"{"jsonrpc":"2.0","method":"module.ready","params":{"instance":"i"}}"#;
            r.receive(c, ready, now);
            c
        };
        let provider = join(r, ID, &["previews"]);
        let viewer = join(r, VIEWER, &[]);
        let open = json!({"jsonrpc":"2.0","id":7,"method":"channel.open","params":{
            "module":ID,"channel":"previews"}});
        let out = r.receive(viewer, &open.to_string(), now);
        asked = out.iter().any(
            |o| matches!(o, Out::Send(to, v) if *to == provider && v["method"] == "channel.create"),
        );
        r.disconnect(viewer);
        r.disconnect(provider);
        Vec::new()
    });
    asked
}

#[test]
fn a_taken_back_withdrawn_version_is_refused_until_nothing_withdraws_it() {
    let lab = Lab::new("old");
    // A record names its version; an older hub's is told by the folder its program is in.
    for named in [true, false] {
        // Not the installed version.
        let reg = lab.withdraws(Some("0.4.0"));
        let hub = hub(&reg);
        let rec = record(named.then_some("0.4.0"), lab.program("0.4.0"));
        let_back_in(&hub, Some(&reg), &lab.home, ID, &rec);
        assert!(!gets_channel(&hub), "{named}");
        rejudge_versions(&hub, &reg);
        assert!(!gets_channel(&hub), "{named}: still withdrawn");
        rejudge_versions(&hub, &lab.withdraws(None));
        assert!(gets_channel(&hub), "{named}: no longer withdrawn");
    }
}

#[test]
fn an_older_records_version_folder_is_found_however_its_path_is_spelled() {
    let lab = Lab::new("spelling");
    let program = lab.program("0.4.0-Beta");
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    std::fs::write(&program, b"not a program").unwrap();
    let written = program.display().to_string();
    for spelled in [
        written.to_uppercase(),
        written.replace('\\', "/"),
        format!(r"\\?\{written}"),
    ] {
        // The version is named as the file system names its folder.
        let found = version_folder(&lab.home, ID, Path::new(&spelled));
        assert_eq!(found.as_deref(), Some("0.4.0-Beta"), "{spelled}");
    }
    // With no file to ask about, the case of the folders above the version still doesn't count.
    let head = lab.home.display().to_string().to_uppercase();
    let gone = format!(r"{head}\MODULES\{}\0.4.0\app.exe", ID.to_uppercase());
    let found = version_folder(&lab.home, ID, Path::new(&gone));
    assert_eq!(found.as_deref(), Some("0.4.0"), "{gone}");
    // A program straight in the app's folder is in no version folder.
    let loose = lab.home.join("modules").join(ID).join("app.exe");
    assert_eq!(version_folder(&lab.home, ID, &loose), None);
}

#[test]
fn a_taken_back_instance_gets_no_channel_until_its_version_is_judged() {
    let lab = Lab::new("unjudged");
    let reg = lab.withdraws(None);
    let rec = record(Some("0.5.0"), lab.program("0.5.0"));
    for (now_withdrawn, allowed) in [(None, true), (Some("0.5.0"), false)] {
        let hub = hub(&reg);
        // The registry can't be read at the take-back.
        let_back_in(&hub, None, &lab.home, ID, &rec);
        assert!(!gets_channel(&hub), "not judged");
        rejudge_versions(&hub, &lab.withdraws(now_withdrawn));
        assert_eq!(gets_channel(&hub), allowed, "{now_withdrawn:?}");
    }
    // No version, and a program outside the app's folders: nothing says which one runs.
    let hub = hub(&reg);
    let unnamed = record(None, lab.home.join("elsewhere").join("app.exe"));
    let_back_in(&hub, Some(&reg), &lab.home, ID, &unnamed);
    rejudge_versions(&hub, &reg);
    assert!(!gets_channel(&hub), "version unknown");
}
