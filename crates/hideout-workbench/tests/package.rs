//! (A3 S6) The Workbench's package beside Hideout: `scripts/ops/shipped-apps.json` names exactly
//! the program and the manifest, and both agree with this crate. The deploy script ships those two
//! files and nothing else (scripts/ops/test-deploy-hideout.ps1 checks the copying).

use std::path::PathBuf;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn shipped() -> serde_json::Value {
    let text = std::fs::read_to_string(repo().join("scripts/ops/shipped-apps.json")).unwrap();
    let all: serde_json::Value = serde_json::from_str(&text).unwrap();
    let apps = all["apps"].as_array().unwrap();
    let mine: Vec<_> = apps
        .iter()
        .filter(|a| a["id"] == hideout_workbench::service::ID)
        .collect();
    assert_eq!(mine.len(), 1, "the Workbench is listed once");
    mine[0].clone()
}

#[test]
fn the_package_names_this_crates_program_manifest_and_mark() {
    let app = shipped();
    assert_eq!(app["folder"], "workbench");
    assert_eq!(app["crate"], env!("CARGO_PKG_NAME"));
    assert_eq!(app["workspace"], "crates/hideout-acp/Cargo.toml");
    assert_eq!(app["manifest"], "crates/hideout-workbench/module.toml");
    // Deploy ships a release build only.
    assert_eq!(app["mark"], hideout_workbench::PACKAGE_MARK_RELEASE);
    assert!(hideout_workbench::PACKAGE_MARK_DEBUG
        .starts_with("hideout-app: hideout.workbench; profile="));
    assert!(hideout_workbench::PACKAGE_MARK_RELEASE
        .starts_with("hideout-app: hideout.workbench; profile="));
    // Only these keys: a file list can't creep in beside the two named files.
    let keys: Vec<&str> = app
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys.len(),
        7,
        "folder, id, crate, workspace, program, mark, manifest: {keys:?}"
    );

    // The program is this crate's [[bin]] and the manifest's run[0].
    let cargo: toml::Table = toml::from_str(
        &std::fs::read_to_string(repo().join("crates/hideout-workbench/Cargo.toml")).unwrap(),
    )
    .unwrap();
    let bins = cargo["bin"].as_array().unwrap();
    assert_eq!(bins.len(), 1, "one program ships");
    let bin = bins[0]["name"].as_str().unwrap();
    assert_eq!(app["program"], format!("{bin}.exe"));
    let manifest: toml::Table = toml::from_str(
        &std::fs::read_to_string(repo().join(app["manifest"].as_str().unwrap())).unwrap(),
    )
    .unwrap();
    assert_eq!(
        manifest["id"].as_str(),
        Some(hideout_workbench::service::ID)
    );
    assert_eq!(manifest["kind"].as_str(), Some("service"));
    let run = manifest["run"].as_array().unwrap();
    assert_eq!(run.len(), 1);
    assert_eq!(run[0].as_str(), app["program"].as_str());
}

#[test]
fn the_program_keeps_its_mark_and_test_programs_dont_carry_it() {
    let bin = std::fs::read_to_string(
        repo().join("crates/hideout-workbench/src/bin/hideout-workbench.rs"),
    )
    .unwrap();
    assert!(bin.contains("#[used]") && bin.contains("hideout_workbench::PACKAGE_MARK"));
    // The test programs that could sit in the same target folder never name the mark.
    for test_program in [
        "crates/hideout-acp/src/bin/fake_acp.rs",
        "crates/hideout-workbench/tests/fake_lms.rs",
    ] {
        let text = std::fs::read_to_string(repo().join(test_program)).unwrap();
        assert!(
            !text.contains("PACKAGE_MARK") && !text.contains("hideout-app: hideout.workbench"),
            "{test_program}"
        );
    }
}
