// SPDX-License-Identifier: MIT
//! Which sources name the user's own credential store (#1541). Everything else is handed a store
//! or a closure by its caller, so no test can reach the real one. Reads source files only.

use std::path::{Path, PathBuf};

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != "target") {
                sources(&path, found);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

/// What must hold: only the store's own source and the hub's `main.rs` name the real store.
#[test]
fn only_the_hubs_main_names_the_real_secret_store() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    sources(crates, &mut files);
    let mut named: Vec<String> = files
        .iter()
        .filter(|f| {
            let text = String::from_utf8_lossy(&std::fs::read(f).unwrap()).into_owned();
            text.contains("system_store") || text.contains("CredentialSecrets")
        })
        .map(|f| {
            let rel = f.strip_prefix(crates).unwrap();
            rel.to_string_lossy().replace('\\', "/")
        })
        .filter(|f| f != "hideout-router/tests/real_store.rs")
        .collect();
    named.sort();
    assert_eq!(
        named,
        ["hideout-router/src/secrets.rs", "hideout/src/main.rs"]
    );
}
