//! L3a of #2123: what a delete leaves in the legacy store, window-free (no helper, no GPU, no
//! network). A synthetic unique marker sits in the title, folder and transcript text; a byte scan
//! of the data folder says where it can still be read.
//!
//! What must hold:
//! - A delete (and its settle) writes the new index to `.bak` first, then to the main file: a
//!   damaged main file never reads back a `.bak` that lists the conversation as live.
//! - An interrupt between the delete and the settle keeps the cleanup recorded, in both copies,
//!   and runs it once.
//! - The cleanup and the settle can run again: the second run changes nothing.
//! - Stale `.tmp` and `.bak.tmp` files are removed when the store opens (never when another
//!   Workbench holds it).

use std::path::{Path, PathBuf};

use hideout_workbench::delete::{cleanup, Cleanup};
use hideout_workbench::store::{replace_file, Entry, ModelPin, Opened, Pending, Store, TitleFrom};

const INDEX: &str = "conversations.json";

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-l3a-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A synthetic marker no real data holds.
fn marker(name: &str) -> String {
    format!(
        "zq-{name}-{}-{:x}",
        std::process::id(),
        hideout_workbench::store::now_ms()
    )
}

fn id(n: u8) -> String {
    format!("{n:032x}")
}

fn entry(n: u8, folder: &str, title: &str) -> Entry {
    Entry {
        id: id(n),
        title: title.into(),
        title_from: TitleFrom::Message,
        folder: folder.into(),
        route: "local".into(),
        engine: "claude-agent".into(),
        engine_version: "0.115.1".into(),
        model: ModelPin {
            pin: Some("default".into()),
            name: "m".into(),
        },
        session: None,
        user_mode: None,
        memory: Default::default(),
        role: None,
        ws: None,
        created: 1,
        last_active: 1 + u64::from(n),
    }
}

fn pending_of(e: &Entry) -> Pending {
    Pending {
        id: e.id.clone(),
        title: e.title.clone(),
        folder: e.folder.clone(),
        session: e.session.clone(),
        since: 5,
    }
}

/// The transcript the conversation wrote, with the marker in a message.
fn write_transcript(data: &Path, e: &Entry, marker: &str) -> PathBuf {
    let t = data.join("transcripts");
    std::fs::create_dir_all(&t).unwrap();
    let p = t.join(format!("{}.jsonl", e.id));
    std::fs::write(
        &p,
        format!("{{\"dir\":\"out\",\"kind\":\"prompt\",\"text\":\"{marker}\"}}\n"),
    )
    .unwrap();
    p
}

fn job(data: &Path, e: &Entry) -> Cleanup {
    Cleanup {
        id: e.id.clone(),
        transcript: data.join("transcripts").join(format!("{}.jsonl", e.id)),
        undo_dir: data.join("undo").join(&e.id),
        engine: None,
        old: None,
    }
}

/// Every file under `dir` whose bytes hold `marker`.
fn scan(dir: &Path, marker: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if p.file_name().is_some_and(|n| n == "conversations.lock") {
                // Held open with no sharing by the store: can't be read, holds no text.
            } else {
                let b = std::fs::read(&p)
                    .unwrap_or_else(|e| panic!("the scan can't read {}: {e}", p.display()));
                if b.windows(marker.len()).any(|w| w == marker.as_bytes()) {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// What a crash in the middle of a write leaves in the main file.
fn damage_main(data: &Path) {
    std::fs::write(data.join(INDEX), b"{\"version\":1,\"conv").unwrap();
}

#[test]
fn damaged_main_after_remove_does_not_resurrect_from_bak() {
    let dir = scratch("resurrect");
    let m = marker("res");
    let e = entry(1, &format!("C:\\dev\\{m}"), &m);
    let (mut s, _) = Store::open(&dir);
    s.put(e.clone()).unwrap();
    s.put(entry(2, "C:\\dev\\keep", "Keep")).unwrap();
    s.remove(&e.id, pending_of(&e)).unwrap();
    drop(s);
    damage_main(&dir);
    let (s, opened) = Store::open(&dir);
    assert!(matches!(opened, Opened::FromBackup(_)), "{opened:?}");
    assert!(
        s.get(&e.id).is_none(),
        "the deleted conversation came back from the .bak"
    );
    assert_eq!(s.entries().len(), 1);
    assert_eq!(
        s.pending().len(),
        1,
        "its cleanup is still recorded, so it is retried"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn delete_settle_restart_damaged_index_no_marker() {
    let dir = scratch("settled");
    let m = marker("set");
    let e = entry(1, &format!("C:\\dev\\{m}"), &m);
    let (mut s, _) = Store::open(&dir);
    s.put(entry(2, "C:\\dev\\keep", "Keep")).unwrap();
    s.put(e.clone()).unwrap();
    write_transcript(&dir, &e, &m);
    assert!(!scan(&dir, &m).is_empty());
    s.remove(&e.id, pending_of(&e)).unwrap();
    cleanup(&job(&dir, &e)).unwrap();
    s.settle(&e.id).unwrap();
    drop(s);
    damage_main(&dir);
    let (s, opened) = Store::open(&dir);
    assert!(matches!(opened, Opened::FromBackup(_)), "{opened:?}");
    assert!(s.get(&e.id).is_none());
    assert!(s.pending().is_empty());
    assert_eq!(
        scan(&dir, &m),
        Vec::<PathBuf>::new(),
        "the marker is still readable somewhere in the data folder"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn interrupt_between_remove_and_settle_resumes_once() {
    let dir = scratch("interrupt");
    let m = marker("int");
    let e = entry(1, &format!("C:\\dev\\{m}"), &m);
    let (mut s, _) = Store::open(&dir);
    s.put(e.clone()).unwrap();
    let transcript = write_transcript(&dir, &e, &m);
    s.remove(&e.id, pending_of(&e)).unwrap();
    drop(s); // the app ends here: no cleanup, no settle
    assert!(transcript.is_file());
    for round in 0..2 {
        if round == 1 {
            damage_main(&dir);
        }
        let (s, _) = Store::open(&dir);
        assert!(s.get(&e.id).is_none(), "never listed in between ({round})");
        assert_eq!(s.pending(), vec![pending_of(&e)], "kept ({round})");
        assert!(transcript.is_file(), "nothing ran yet ({round})");
    }
    // The next start: the cleanup runs once, then it settles.
    let (mut s, _) = Store::open(&dir);
    let mut runs = 0;
    for p in s.pending() {
        if s.get(&p.id).is_none() {
            cleanup(&job(&dir, &e)).unwrap();
            runs += 1;
            s.settle(&p.id).unwrap();
        }
    }
    assert_eq!(runs, 1);
    assert!(!transcript.exists());
    drop(s);
    let (s, _) = Store::open(&dir);
    assert!(s.pending().is_empty());
    assert!(s.get(&e.id).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cleanup_and_settle_twice_idempotent() {
    let dir = scratch("twice");
    let m = marker("twice");
    let e = entry(1, "C:\\dev\\x", &m);
    let (mut s, _) = Store::open(&dir);
    s.put(e.clone()).unwrap();
    write_transcript(&dir, &e, &m);
    s.remove(&e.id, pending_of(&e)).unwrap();
    cleanup(&job(&dir, &e)).unwrap();
    s.settle(&e.id).unwrap();
    let main = std::fs::read(dir.join(INDEX)).unwrap();
    let bak = std::fs::read(dir.join(format!("{INDEX}.bak"))).unwrap();
    // Again: Ok, and no index write (both copies byte for byte as they were).
    cleanup(&job(&dir, &e)).unwrap();
    s.settle(&e.id).unwrap();
    assert_eq!(std::fs::read(dir.join(INDEX)).unwrap(), main);
    assert_eq!(
        std::fs::read(dir.join(format!("{INDEX}.bak"))).unwrap(),
        bak
    );
    assert!(s.pending().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stale_temp_files_are_removed_at_open() {
    let dir = scratch("tmp");
    let m = marker("tmp");
    let (mut s, _) = Store::open(&dir);
    s.put(entry(1, "C:\\dev\\x", "One")).unwrap();
    drop(s);
    let leftovers = [format!("{INDEX}.tmp"), format!("{INDEX}.bak.tmp")];
    for f in &leftovers {
        std::fs::write(dir.join(f), format!("{{\"title\":\"{m}\"}}")).unwrap();
    }
    // Opening takes the lock, then removes them.
    let (first, _) = Store::open(&dir);
    for f in &leftovers {
        assert!(!dir.join(f).exists(), "{f} stays after an open");
    }
    // Another Workbench holds the folder: it is read and nothing is touched.
    for f in &leftovers {
        std::fs::write(dir.join(f), m.as_bytes()).unwrap();
    }
    let (second, opened) = Store::open(&dir);
    assert_eq!(opened, Opened::InUse);
    for f in &leftovers {
        assert!(dir.join(f).exists(), "{f} is another Workbench's to move");
    }
    drop(second);
    drop(first);
    let (_s, _) = Store::open(&dir);
    assert!(scan(&dir, &m).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn leftover_inventory_matches_policy() {
    // The files that may still hold a deleted conversation's marker after delete, settle and a
    // damaged-index restart: only the set-aside copy of the damaged index (never deleted, by
    // design), and only if it was written while the conversation was live. Engine copies marked
    // not-ours are outside this store and listed in the plan, not here. (#2123 L3e) The old pre-F6
    // folder's transcript and Undo copies of it, and its entry in a list copy set aside earlier,
    // go with the cleanup; the copy made of it in the conversation layer is checked end to end in
    // `copy_l3e.rs` (after deleting the original the marker is only in the copy's rows, after
    // deleting both nowhere).
    let dir = scratch("inventory");
    let m = marker("inv");
    let e = entry(1, &format!("C:\\dev\\{m}"), &m);
    let (mut s, _) = Store::open(&dir);
    s.put(e.clone()).unwrap();
    write_transcript(&dir, &e, &m);
    let old = dir.parent().unwrap().join(format!(
        "{}-old",
        dir.file_name().unwrap().to_string_lossy()
    ));
    let _ = std::fs::remove_dir_all(&old);
    std::fs::create_dir_all(old.join("transcripts")).unwrap();
    std::fs::write(old.join("transcripts").join(format!("{}.jsonl", e.id)), &m).unwrap();
    std::fs::create_dir_all(old.join("undo").join(&e.id)).unwrap();
    std::fs::write(old.join("undo").join(&e.id).join("f.bin"), &m).unwrap();
    std::fs::write(old.join(INDEX), std::fs::read(dir.join(INDEX)).unwrap()).unwrap();
    std::fs::write(dir.join("migrated.json"), "{}").unwrap();
    std::fs::write(
        dir.join(format!("{INDEX}.broken-1")),
        std::fs::read(dir.join(INDEX)).unwrap(),
    )
    .unwrap();
    // The index as a crash leaves it: the live index, torn at the end.
    let live = std::fs::read(dir.join(INDEX)).unwrap();
    s.remove(&e.id, pending_of(&e)).unwrap();
    let mut j = job(&dir, &e);
    j.old = Some(old.clone());
    cleanup(&j).unwrap();
    s.settle(&e.id).unwrap();
    drop(s);
    assert!(
        scan(&old, &m).is_empty(),
        "the older folder still holds it: {:?}",
        scan(&old, &m)
    );
    assert!(
        scan(&dir, &m).is_empty(),
        "the set-aside copy still names it"
    );
    std::fs::write(dir.join(INDEX), &live[..live.len() - 3]).unwrap();
    let (_s, opened) = Store::open(&dir);
    let Opened::FromBackup(aside) = opened else {
        panic!("{opened:?}")
    };
    assert_eq!(scan(&dir, &m), vec![aside]);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&old);
}

/// Fails the move onto the main index only.
fn main_refused(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.file_name().is_some_and(|n| n == INDEX) {
        return Err(std::io::Error::other("the main index is locked"));
    }
    replace_file(from, to)
}

#[test]
fn a_delete_whose_main_write_fails_stays_failed_after_a_damaged_index() {
    let dir = scratch("failed-main");
    let m = marker("fm");
    let e = entry(1, &format!("C:\\dev\\{m}"), &m);
    let (mut s, _) = Store::open(&dir);
    s.put(e.clone()).unwrap();
    s.put(entry(2, "C:\\dev\\keep", "Keep")).unwrap();
    drop(s);
    let (mut s, _) = Store::open_with(&dir, main_refused);
    assert!(s.remove(&e.id, pending_of(&e)).is_err());
    assert!(s.get(&e.id).is_some());
    drop(s);
    damage_main(&dir);
    let (s, opened) = Store::open(&dir);
    assert!(matches!(opened, Opened::FromBackup(_)), "{opened:?}");
    assert!(s.get(&e.id).is_some(), "a failed delete went through");
    assert!(s.pending().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// (#2123 L3e) A list copy that names the conversation and can't be edited is never deleted or
/// rewritten: the cleanup keeps it and says so. Also in the older folder, whose own list loses
/// the entry (the marker's fingerprint of it follows), and only when this folder was migrated.
#[test]
fn a_damaged_list_copy_that_names_it_is_kept_and_said_and_the_older_list_is_edited() {
    use hideout_workbench::delete::{Kept, ListFile, ListNamed, NamesWhy};
    let dir = scratch("listcopies");
    let m = marker("lc");
    let e = entry(1, &format!("C:\\dev\\{m}"), &m);
    let keep = entry(2, "C:\\dev\\keep", "Keep");
    let (mut s, _) = Store::open(&dir);
    s.put(e.clone()).unwrap();
    s.put(keep.clone()).unwrap();
    write_transcript(&dir, &e, &m);
    let old = dir.parent().unwrap().join(format!(
        "{}-old",
        dir.file_name().unwrap().to_string_lossy()
    ));
    let _ = std::fs::remove_dir_all(&old);
    std::fs::create_dir_all(&old).unwrap();
    let live = std::fs::read(dir.join(INDEX)).unwrap();
    // The older folder's list names both; its fingerprint is in the marker.
    std::fs::write(old.join(INDEX), &live).unwrap();
    write_marker(&dir, &old, Some(&live));
    // A set-aside copy that no longer reads as a list but holds the marker.
    let damaged = format!("{{\"version\":1,\"conv {} {m}", e.id).into_bytes();
    std::fs::write(dir.join(format!("{INDEX}.broken-9")), &damaged).unwrap();
    s.remove(&e.id, pending_of(&e)).unwrap();
    let mut j = job(&dir, &e);
    j.old = Some(old.clone());
    let kept = cleanup(&j).unwrap_err();
    assert!(matches!(kept, Kept::ListCopy { .. }), "{kept:?}");
    assert_eq!(kept.action(), hideout_workbench::KeptAction::ShowFolder);
    assert_eq!(kept.path(), dir.join(format!("{INDEX}.broken-9")));
    assert!(kept
        .words("Claude", "T")
        .contains("damaged copy of the conversation list"));
    assert!(matches!(
        kept,
        Kept::ListCopy {
            what: ListNamed {
                file: ListFile::SetAside,
                why: NamesWhy::Damaged
            },
            ..
        }
    ));
    // Never deleted, never rewritten.
    assert_eq!(
        std::fs::read(dir.join(format!("{INDEX}.broken-9"))).unwrap(),
        damaged
    );
    // The older list lost the entry and kept the other; the marker follows the new bytes.
    let old_list: serde_json::Value =
        serde_json::from_slice(&std::fs::read(old.join(INDEX)).unwrap()).unwrap();
    let ids: Vec<_> = old_list["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, vec![keep.id.clone()]);
    let marker_now: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("migrated.json")).unwrap()).unwrap();
    assert_eq!(
        marker_now["old_index"]["len"].as_u64().unwrap(),
        std::fs::metadata(old.join(INDEX)).unwrap().len()
    );
    assert!(
        hideout_workbench::migrate::old_unchanged(&dir, &old),
        "our own edit reads as a newer older folder"
    );
    // Without the marker, the older folder is not this folder's to clean.
    std::fs::write(old.join(INDEX), &live).unwrap();
    std::fs::remove_file(dir.join("migrated.json")).unwrap();
    let _ = std::fs::remove_file(dir.join(format!("{INDEX}.broken-9")));
    cleanup(&j).unwrap();
    assert_eq!(std::fs::read(old.join(INDEX)).unwrap(), live);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&old);
}

/// `migrated.json` in `dir` as the migration writes it: the older list's fingerprint when `list`
/// is given (its bytes, and the file's real date), none otherwise.
fn write_marker(dir: &Path, old: &Path, list: Option<&[u8]>) {
    use sha2::{Digest, Sha256};
    let mut m = serde_json::json!({"from": null});
    if let Some(bytes) = list {
        let ms = std::fs::metadata(old.join(INDEX))
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let sha: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        m["old_index"] = serde_json::json!({"len": bytes.len(), "modified_ms": ms, "sha256": sha});
    }
    std::fs::write(dir.join("migrated.json"), serde_json::to_vec(&m).unwrap()).unwrap();
}

/// A data folder and an older one, both listing the conversation `e` (and `keep`), the older one
/// with its transcript too; the marker records the older list.
fn two_folders(name: &str) -> (PathBuf, PathBuf, Entry, String, Vec<u8>) {
    let dir = scratch(name);
    let m = marker(name);
    let e = entry(1, &format!("C:\\dev\\{m}"), &m);
    let (mut s, _) = Store::open(&dir);
    s.put(e.clone()).unwrap();
    s.put(entry(2, "C:\\dev\\keep", "Keep")).unwrap();
    write_transcript(&dir, &e, &m);
    let old = dir.parent().unwrap().join(format!(
        "{}-old",
        dir.file_name().unwrap().to_string_lossy()
    ));
    let _ = std::fs::remove_dir_all(&old);
    std::fs::create_dir_all(&old).unwrap();
    let live = std::fs::read(dir.join(INDEX)).unwrap();
    std::fs::write(old.join(INDEX), &live).unwrap();
    s.remove(&e.id, pending_of(&e)).unwrap();
    drop(s);
    (dir, old, e, m, live)
}

fn held(path: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(path)
        .unwrap()
}

#[test]
fn an_entry_an_older_workbench_added_keeps_the_older_folder_note() {
    let (dir, old, e, _m, live) = two_folders("newer-entry");
    write_marker(&dir, &old, Some(&live));
    // An older Workbench ran on the older folder after the copy and added conversation X.
    let mut v: serde_json::Value = serde_json::from_slice(&live).unwrap();
    let mut x = v["conversations"][0].clone();
    x["id"] = serde_json::json!(id(9));
    v["conversations"].as_array_mut().unwrap().push(x);
    std::fs::write(old.join(INDEX), serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    assert!(!hideout_workbench::migrate::old_unchanged(&dir, &old));
    let mut j = job(&dir, &e);
    j.old = Some(old.clone());
    cleanup(&j).unwrap();
    // Our entry is out of it, X is still there, and the note stays true.
    let now = std::fs::read_to_string(old.join(INDEX)).unwrap();
    assert!(!now.contains(&e.id) && now.contains(&id(9)));
    assert!(
        !hideout_workbench::migrate::old_unchanged(&dir, &old),
        "the note about a newer older folder was hidden"
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&old);
}

#[test]
fn a_marker_without_a_fingerprint_gets_one_with_our_edit_and_a_locked_backup_stays_owed() {
    let (dir, old, e, m, live) = two_folders("locked-bak");
    std::fs::write(old.join(format!("{INDEX}.bak")), &live).unwrap();
    // Dates compare as before: the list is older than the marker.
    std::thread::sleep(std::time::Duration::from_millis(50));
    write_marker(&dir, &old, None);
    assert!(hideout_workbench::migrate::old_unchanged(&dir, &old));
    let lock = held(&old.join(format!("{INDEX}.bak")));
    let mut j = job(&dir, &e);
    j.old = Some(old.clone());
    let kept = cleanup(&j).unwrap_err();
    assert!(
        matches!(kept, hideout_workbench::delete::Kept::Busy { .. }),
        "{kept:?}"
    );
    // The list was rewritten and recorded before the backup was tried: no newer-folder note.
    assert!(!std::fs::read_to_string(old.join(INDEX))
        .unwrap()
        .contains(&e.id));
    let marker_now: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("migrated.json")).unwrap()).unwrap();
    assert!(
        marker_now["old_index"]["len"].as_u64().is_some(),
        "{marker_now}"
    );
    assert!(hideout_workbench::migrate::old_unchanged(&dir, &old));
    // Try again once it is free: clean, and still no note.
    drop(lock);
    cleanup(&j).unwrap();
    assert!(scan(&old, &m).is_empty());
    assert!(hideout_workbench::migrate::old_unchanged(&dir, &old));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&old);
}

#[test]
fn an_older_folder_held_by_another_workbench_is_not_written_and_stays_owed() {
    let (dir, old, e, _m, live) = two_folders("old-lock");
    write_marker(&dir, &old, Some(&live));
    let lock = held(&{
        let p = old.join("conversations.lock");
        std::fs::write(&p, b"").unwrap();
        p
    });
    let mut j = job(&dir, &e);
    j.old = Some(old.clone());
    let kept = cleanup(&j).unwrap_err();
    assert!(
        matches!(kept, hideout_workbench::delete::Kept::Busy { .. }),
        "{kept:?}"
    );
    assert_eq!(std::fs::read(old.join(INDEX)).unwrap(), live);
    drop(lock);
    cleanup(&j).unwrap();
    assert!(!std::fs::read_to_string(old.join(INDEX))
        .unwrap()
        .contains(&e.id));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&old);
}

#[test]
fn a_leftover_temp_of_a_set_aside_copy_is_not_a_list_copy() {
    let (dir, _old, e, m, _live) = two_folders("tmpname");
    std::fs::write(dir.join(format!("{INDEX}.broken-1.tmp")), m.as_bytes()).unwrap();
    std::fs::write(dir.join(format!("{INDEX}.broken-x")), m.as_bytes()).unwrap();
    cleanup(&job(&dir, &e)).unwrap();
    assert!(dir.join(format!("{INDEX}.broken-1.tmp")).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn each_list_file_that_still_names_it_is_said_in_its_own_words() {
    use hideout_workbench::delete::{Kept, ListFile, NamesWhy};
    let (dir, old, e, m, live) = two_folders("kinds");
    write_marker(&dir, &old, Some(&live));
    // The id is in the backup, but not as an entry's own: not for Hideout to guess at.
    std::fs::write(
        old.join(format!("{INDEX}.bak")),
        format!(
            "{{\"version\":1,\"conversations\":[],\"note\":\"{}\"}}",
            e.id
        ),
    )
    .unwrap();
    let mut j = job(&dir, &e);
    j.old = Some(old.clone());
    let kept = cleanup(&j).unwrap_err();
    let Kept::ListCopy { what, path, .. } = &kept else {
        panic!("{kept:?}")
    };
    assert_eq!(
        (what.file, what.why),
        (ListFile::Backup, NamesWhy::Elsewhere)
    );
    assert_eq!(path, &old.join(format!("{INDEX}.bak")));
    let words = kept.words("Claude", "T");
    assert!(
        words.contains("backup") && words.contains("somewhere"),
        "{words}"
    );
    assert!(!words.contains("Claude") && !words.to_lowercase().contains("memory"));
    assert!(!words.contains("set aside"), "{words}");
    let _ = (m,);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&old);
}

#[test]
fn a_kept_engine_copy_is_not_hidden_by_a_list_copy_that_names_it() {
    use hideout_acp::forget::{project_key, real_path};
    use hideout_workbench::delete::{EngineCopy, Kept, KeptAction};
    let (dir, _old, mut e, m, _live) = two_folders("engine-busy");
    e.session = Some("sess-1".into());
    let work = dir.join("fox den");
    let config = dir.join("engine");
    std::fs::create_dir_all(&work).unwrap();
    let proj = config
        .join("projects")
        .join(project_key(&real_path(&work).to_string_lossy()));
    std::fs::create_dir_all(&proj).unwrap();
    let file = proj.join("sess-1.jsonl");
    std::fs::write(&file, "{}").unwrap();
    // A set-aside copy that names it and can't be edited.
    std::fs::write(
        dir.join(format!("{INDEX}.broken-5")),
        format!("{{\"torn {} {m}", e.id),
    )
    .unwrap();
    let mut j = job(&dir, &e);
    j.engine = Some(EngineCopy {
        config_dir: config.clone(),
        folder: work.clone(),
        session: "sess-1".into(),
        in_use: Default::default(),
        parent: None,
    });
    let lock = held(&file);
    let kept = cleanup(&j).unwrap_err();
    // The part that can be tried again wins: Try again, not Show folder.
    assert!(matches!(kept, Kept::Busy { .. }), "{kept:?}");
    assert_eq!(kept.action(), KeptAction::TryAgain);
    drop(lock);
    // Free: the engine's copy goes, and the list copy is what is left, said on its own.
    let kept = cleanup(&j).unwrap_err();
    assert!(
        matches!(kept, Kept::ListCopy { other: None, .. }),
        "{kept:?}"
    );
    assert!(!file.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
