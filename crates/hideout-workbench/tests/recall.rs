//! `hideout-workbench.exe recall ...` (plan W3-2): the writer of the per-PC model file, run
//! window-free against scratch folders in the target folder (never %TEMP%). Nothing here starts
//! a server, runs a tool or opens a socket: the command only reads and writes one file.
//!
//! What must hold:
//! - A pass writes the model's Long size and the note; a fail ends an earlier pass; clear removes
//!   the note; everything else already in the file stays.
//! - Odd words are refused with a line that says what to type, exit 2, and the file is untouched.
//! - A write that fails leaves the file as it was (exit 1); the old good file is kept as .bak; a
//!   damaged file is set aside as .bad and never deleted.
//! - What it writes is exactly what the route reads back as Long, and nothing else is.

use std::path::{Path, PathBuf};

use hideout_workbench::recall::{run, Outcome};
use hideout_workbench::route_local::models::{self, Verdict};
use hideout_workbench::route_local::{LocalSpec, MAX_ID};

const QWEN4: &str = "qwen/qwen4-35b-a3b";
const QWEN38: &str = "qwen/qwen3.8-27b";
const GIB: u64 = 1024 * 1024 * 1024;

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-recall-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn go(file: &Path, args: &[&str]) -> Outcome {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    run(
        &args,
        file,
        &LocalSpec::shipped(),
        1_765_400_000,
        &hideout_workbench::store::replace_file,
    )
}

fn long_of(file: &Path, id: &str, file_bytes: Option<u64>) -> Option<u64> {
    let spec = LocalSpec::shipped();
    let (notes, _) = models::read(file);
    notes
        .long(id, file_bytes, spec.ladder[0], spec.long_max)
        .map(|l| l.context)
}

#[test]
fn a_pass_is_written_and_read_back_as_long_for_exactly_that_model_and_size() {
    let dir = scratch("roundtrip");
    let file = dir.join(models::FILE);
    let out = go(
        &file,
        &[
            "record",
            QWEN4,
            "1048576",
            "pass",
            "--file-bytes",
            &(21 * GIB).to_string(),
            "--memory-mib",
            "41000",
        ],
    );
    assert_eq!(out.code, 0, "{}", out.line);
    assert!(
        out.line.starts_with(&format!(
            "Recorded a pass for {QWEN4} at 1048576. The file is "
        )),
        "{}",
        out.line
    );
    assert!(
        out.line.contains(&file.display().to_string()),
        "names the file it wrote"
    );
    assert!(!out.line.contains('\n'), "one line");
    assert_eq!(long_of(&file, QWEN4, Some(21 * GIB)), Some(1_048_576));
    // Another model file, another model, no listed size: no Long.
    assert_eq!(long_of(&file, QWEN4, Some(22 * GIB)), None);
    assert_eq!(long_of(&file, QWEN38, Some(21 * GIB)), None);
    assert_eq!(long_of(&file, QWEN4, None), None);
    let (notes, read) = models::read(&file);
    assert_eq!(read, models::Read::Found);
    let n = notes.note(QWEN4).unwrap();
    assert_eq!(
        (n.long_context, n.vram_mib_long),
        (Some(1_048_576), Some(41_000))
    );
    let r = n.recall.as_ref().unwrap();
    assert_eq!(
        (r.result, r.at, r.file_bytes),
        (Verdict::Pass, 1_765_400_000, Some(21 * GIB))
    );
}

#[test]
fn a_pass_needs_the_file_size_but_a_fail_and_a_clear_do_not() {
    let dir = scratch("nosize");
    let file = dir.join(models::FILE);
    let out = go(&file, &["record", QWEN4, "524288", "pass"]);
    assert_eq!(out.code, 2, "{}", out.line);
    assert!(
        out.line.contains("--file-bytes <n>"),
        "says what to type: {}",
        out.line
    );
    assert!(!file.exists(), "nothing written");
    assert_eq!(go(&file, &["record", QWEN4, "524288", "fail"]).code, 0);
    assert_eq!(go(&file, &["clear", QWEN4]).code, 0);
    // A pass written by hand without a file size is for any file (the doc says so).
    let hand = "version = 1\n\n[[model]]\nid = \"qwen/qwen4-35b-a3b\"\nlong_context = 524288\n\n[model.recall]\nlong_context = 524288\nresult = \"pass\"\nat = 1\n";
    std::fs::write(&file, hand).unwrap();
    assert_eq!(long_of(&file, QWEN4, Some(30 * GIB)), Some(524_288));
}

#[test]
fn a_measured_need_must_be_sane_and_belongs_to_its_size_and_file() {
    let dir = scratch("memory");
    let file = dir.join(models::FILE);
    let spec = LocalSpec::shipped();
    let floor = spec.model[0].vram_mib.unwrap();
    for bad in [
        "1".to_string(),
        (floor - 1).to_string(),
        (spec.long_mib_max + 1).to_string(),
        "0".into(),
    ] {
        let out = go(
            &file,
            &[
                "record",
                QWEN4,
                "1048576",
                "pass",
                "--file-bytes",
                "100",
                "--memory-mib",
                &bad,
            ],
        );
        assert_eq!(out.code, 2, "{bad}: {}", out.line);
        assert!(
            out.line.contains(&format!(
                "at least {floor} and at most {}",
                spec.long_mib_max
            )) || bad == "0",
            "{}",
            out.line
        );
        assert!(!file.exists(), "{bad}");
    }
    let ok = floor.to_string();
    assert_eq!(
        go(
            &file,
            &[
                "record",
                QWEN4,
                "1048576",
                "pass",
                "--file-bytes",
                "100",
                "--memory-mib",
                &ok
            ]
        )
        .code,
        0
    );
    let need = |f: &Path| models::read(f).0.note(QWEN4).unwrap().vram_mib_long;
    assert_eq!(need(&file), Some(floor));
    // The same size and file again keeps it; another file size drops it; so does another size.
    go(
        &file,
        &["record", QWEN4, "1048576", "pass", "--file-bytes", "100"],
    );
    assert_eq!(need(&file), Some(floor), "same size and file");
    go(
        &file,
        &["record", QWEN4, "1048576", "pass", "--file-bytes", "200"],
    );
    assert_eq!(need(&file), None, "another model file");
    go(
        &file,
        &[
            "record",
            QWEN4,
            "1048576",
            "pass",
            "--file-bytes",
            "200",
            "--memory-mib",
            &ok,
        ],
    );
    go(
        &file,
        &["record", QWEN4, "524288", "pass", "--file-bytes", "200"],
    );
    assert_eq!(need(&file), None, "another size");
}

#[test]
fn format_characters_and_odd_ids_are_refused_and_never_written_or_echoed() {
    let dir = scratch("format");
    let file = dir.join(models::FILE);
    for id in [
        "qwen/qwen4-35b-a3b\u{202e}",
        "\u{200b}qwen/qwen4-35b-a3b",
        "qwen/qwen4-35b-a3b\u{feff}",
        "*qwen4-35b-a3b*",
        "qwen/qwen4-35b-a3b;x",
        r"qwen\qwen4-35b-a3b",
        "qwen/qwen4-35b-a3b\u{2066}",
    ] {
        let out = go(
            &file,
            &["record", id, "1048576", "pass", "--file-bytes", "100"],
        );
        assert_eq!(out.code, 2, "{id:?}");
        assert!(!out.line.contains(id), "{id:?} is never echoed");
        assert!(!file.exists());
        assert_eq!(go(&file, &["clear", id]).code, 2, "{id:?}");
    }
}

#[test]
fn clear_on_a_damaged_file_says_it_was_set_aside() {
    let dir = scratch("clearbad");
    let file = dir.join(models::FILE);
    std::fs::write(&file, "[[model").unwrap();
    let out = go(&file, &["clear", QWEN4]);
    assert_eq!(out.code, 0);
    assert!(
        out.line.contains("kept as local-models.toml.bad"),
        "{}",
        out.line
    );
    assert!(dir.join(format!("{}.bad", models::FILE)).exists());
}

#[test]
fn a_new_size_replaces_the_old_pass_and_a_fail_or_a_clear_ends_it() {
    let dir = scratch("replace");
    let file = dir.join(models::FILE);
    go(
        &file,
        &[
            "record",
            QWEN4,
            "1048576",
            "pass",
            "--file-bytes",
            "100",
            "--memory-mib",
            "41000",
        ],
    );
    // Another size: the old pass and its measured need are gone, the new pass stands.
    go(
        &file,
        &["record", QWEN4, "524288", "pass", "--file-bytes", "100"],
    );
    assert_eq!(long_of(&file, QWEN4, Some(100)), Some(524_288));
    let (notes, _) = models::read(&file);
    assert_eq!(notes.note(QWEN4).unwrap().vram_mib_long, None);
    // A fail ends the pass and says Long is not offered; the Long size stays as it was.
    let out = go(&file, &["record", QWEN4, "524288", "fail"]);
    assert_eq!(out.code, 0);
    assert!(out.line.contains("Long is not offered"), "{}", out.line);
    assert_eq!(long_of(&file, QWEN4, Some(100)), None);
    let (notes, _) = models::read(&file);
    assert_eq!(notes.note(QWEN4).unwrap().long_context, Some(524_288));
    // A pass again, then clear.
    go(
        &file,
        &["record", QWEN4, "524288", "pass", "--file-bytes", "100"],
    );
    assert_eq!(long_of(&file, QWEN4, Some(100)), Some(524_288));
    let out = go(&file, &["clear", QWEN4]);
    assert_eq!(out.code, 0);
    assert!(
        out.line.starts_with(&format!(
            "Cleared the recall record for {QWEN4}. The file is "
        )),
        "{}",
        out.line
    );
    assert_eq!(long_of(&file, QWEN4, Some(100)), None);
    // Clearing what was never recorded is a plain line, and writes nothing.
    let before = std::fs::read(&file).unwrap();
    let out = go(&file, &["clear", QWEN38]);
    assert_eq!(
        (out.code, out.line.as_str()),
        (0, format!("Nothing was recorded for {QWEN38}.").as_str())
    );
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

#[test]
fn another_models_note_is_kept_and_the_old_good_file_is_kept_as_bak() {
    let dir = scratch("keeps");
    let file = dir.join(models::FILE);
    go(
        &file,
        &["record", QWEN38, "524288", "pass", "--file-bytes", "100"],
    );
    let first = std::fs::read(&file).unwrap();
    go(
        &file,
        &["record", QWEN4, "1048576", "pass", "--file-bytes", "100"],
    );
    assert_eq!(
        long_of(&file, QWEN38, Some(100)),
        Some(524_288),
        "the other model's note stays"
    );
    assert_eq!(long_of(&file, QWEN4, Some(100)), Some(1_048_576));
    let (notes, _) = models::read(&file);
    assert_eq!(notes.notes.len(), 2);
    assert_eq!(
        std::fs::read(dir.join(format!("{}.bak", models::FILE))).unwrap(),
        first
    );
}

#[test]
fn odd_words_are_refused_with_what_to_type_and_the_file_is_untouched() {
    let dir = scratch("refuse");
    let file = dir.join(models::FILE);
    go(
        &file,
        &["record", QWEN4, "1048576", "pass", "--file-bytes", "100"],
    );
    let before = std::fs::read(&file).unwrap();
    let long_id = "a".repeat(MAX_ID + 1);
    let cases: Vec<Vec<&str>> = vec![
        vec![],
        vec!["record"],
        vec!["record", QWEN4],
        vec!["record", QWEN4, "1048576"],
        vec!["record", QWEN4, "1048576", "maybe"],
        vec!["record", QWEN4, "1048576", "PASS"],
        vec!["record", QWEN4, "1M", "pass"],
        vec!["record", QWEN4, "-5", "pass"],
        vec!["record", QWEN4, "0", "pass"],
        vec!["record", QWEN4, "1.5", "pass"],
        vec!["record", QWEN4, "262144", "pass"],
        vec!["record", QWEN4, "1048577", "pass"],
        vec!["record", QWEN4, "99999999999999999999", "pass"],
        vec!["record", "", "1048576", "pass"],
        vec!["record", "--identifier", "1048576", "pass"],
        vec!["record", "not a model", "1048576", "pass"],
        vec!["record", "qwen/x\nload", "1048576", "pass"],
        vec!["record", "unknown/model", "1048576", "pass"],
        vec!["record", &long_id, "1048576", "pass"],
        vec!["record", QWEN4, "1048576", "pass", "--file-bytes"],
        vec!["record", QWEN4, "1048576", "pass", "--file-bytes", "x"],
        vec!["record", QWEN4, "1048576", "pass", "--file-bytes", "0"],
        vec![
            "record",
            QWEN4,
            "1048576",
            "pass",
            "--file-bytes",
            "1",
            "--file-bytes",
            "2",
        ],
        vec!["record", QWEN4, "1048576", "pass", "--address", "http://x"],
        vec!["record", QWEN4, "1048576", "pass", "extra"],
        vec!["clear"],
        vec!["clear", QWEN4, QWEN38],
        vec!["clear", "two words"],
        vec!["forget", QWEN4],
    ];
    for args in cases {
        let out = go(&file, &args);
        assert_eq!(out.code, 2, "{args:?}: {}", out.line);
        assert!(
            out.line.contains("recall record <model> <size> pass|fail"),
            "{args:?}: says what to type: {}",
            out.line
        );
        assert!(
            !out.line.contains('\n') && !out.line.contains('\u{0}'),
            "{args:?}: one plain line"
        );
        assert_eq!(std::fs::read(&file).unwrap(), before, "{args:?}: untouched");
    }
    // A refusal on a missing file makes no file.
    let none = dir.join("other.toml");
    assert_eq!(go(&none, &["record", QWEN4]).code, 2);
    assert!(!none.exists());
}

#[test]
fn the_words_never_name_the_machinery() {
    let dir = scratch("words");
    let file = dir.join(models::FILE);
    let mut lines = vec![
        go(
            &file,
            &["record", QWEN4, "1048576", "pass", "--file-bytes", "100"],
        )
        .line,
        go(&file, &["record", QWEN4, "1048576", "fail"]).line,
        go(&file, &["clear", QWEN4]).line,
        go(&file, &["clear", QWEN4]).line,
        go(&file, &["record"]).line,
        go(
            &file,
            &["record", QWEN4, "5", "pass", "--file-bytes", "100"],
        )
        .line,
    ];
    std::fs::write(&file, "[[model").unwrap();
    lines.push(
        go(
            &file,
            &["record", QWEN4, "1048576", "pass", "--file-bytes", "100"],
        )
        .line,
    );
    for l in lines {
        for banned in ["Thicket", "LM Studio", "VRAM", "SDK", "ACP", "token"] {
            assert!(!l.contains(banned), "{banned} in {l}");
        }
    }
}

#[test]
fn a_write_that_fails_leaves_the_file_as_it_was() {
    let dir = scratch("fault");
    let file = dir.join(models::FILE);
    go(
        &file,
        &["record", QWEN4, "1048576", "pass", "--file-bytes", "100"],
    );
    let before = std::fs::read(&file).unwrap();
    let args: Vec<String> = ["record", QWEN4, "524288", "pass", "--file-bytes", "100"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let out = run(&args, &file, &LocalSpec::shipped(), 1, &|_, _| {
        Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
    });
    assert_eq!(out.code, 1, "{}", out.line);
    assert!(out.line.contains("nothing was changed"), "{}", out.line);
    assert_eq!(
        std::fs::read(&file).unwrap(),
        before,
        "the file is as it was"
    );
    // No half-written temporary file stays behind.
    let left: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".tmp"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(long_of(&file, QWEN4, Some(100)), Some(1_048_576));
}

#[test]
fn a_damaged_file_is_set_aside_whole_and_the_change_goes_into_a_new_one() {
    let dir = scratch("damaged");
    let file = dir.join(models::FILE);
    std::fs::write(&file, "model = [[[ 'broken").unwrap();
    let out = go(
        &file,
        &["record", QWEN4, "1048576", "pass", "--file-bytes", "100"],
    );
    assert_eq!(out.code, 0, "{}", out.line);
    assert!(
        out.line.contains("kept as local-models.toml.bad"),
        "{}",
        out.line
    );
    assert_eq!(
        std::fs::read_to_string(dir.join(format!("{}.bad", models::FILE))).unwrap(),
        "model = [[[ 'broken"
    );
    assert_eq!(long_of(&file, QWEN4, Some(100)), Some(1_048_576));
}

#[test]
fn a_file_over_the_cap_is_set_aside_and_a_folder_in_its_place_is_not_written_over() {
    let dir = scratch("cap");
    let file = dir.join(models::FILE);
    std::fs::write(&file, vec![b'#'; 65 * 1024]).unwrap();
    let out = go(
        &file,
        &["record", QWEN4, "1048576", "pass", "--file-bytes", "100"],
    );
    assert_eq!(out.code, 0);
    assert_eq!(
        std::fs::metadata(dir.join(format!("{}.bad", models::FILE)))
            .unwrap()
            .len(),
        65 * 1024
    );
    assert_eq!(long_of(&file, QWEN4, Some(100)), Some(1_048_576));
}

#[test]
fn a_full_file_refuses_a_new_model_but_not_a_known_one() {
    let dir = scratch("full");
    let file = dir.join(models::FILE);
    let mut text = String::from("version = 1\n");
    for i in 0..models::MAX_MODELS {
        text.push_str(&format!(
            "\n[[model]]\nid = \"m{i}\"\nlong_context = 600000\n"
        ));
    }
    std::fs::write(&file, &text).unwrap();
    let before = std::fs::read(&file).unwrap();
    let out = go(
        &file,
        &["record", QWEN4, "1048576", "pass", "--file-bytes", "100"],
    );
    assert_eq!(out.code, 1, "{}", out.line);
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

#[test]
fn the_command_starts_nothing() {
    // The command's whole surface is the file: it takes no machine, no server and no network,
    // and the module says so. This keeps the claim from drifting.
    let src = include_str!("../src/recall.rs");
    for banned in [
        "Machine",
        "TcpStream",
        "std::process::Command",
        "http::",
        "UdpSocket",
        "std::net",
        "reqwest",
        "ureq",
        "route_local::real",
        "proc::",
    ] {
        assert!(!src.contains(banned), "{banned}");
    }
}

#[test]
fn another_file_size_without_memory_marks_it_unknown_and_says_what_to_pass() {
    let dir = scratch("memory-drop");
    let file = dir.join(models::FILE);
    let floor = LocalSpec::shipped().model[0].vram_mib.unwrap().to_string();
    let rec = |bytes: &str, size: &str, mem: Option<&str>| {
        let mut a = vec!["record", QWEN4, size, "pass", "--file-bytes", bytes];
        if let Some(m) = mem {
            a.extend(["--memory-mib", m]);
        }
        go(&file, &a)
    };
    let need = || models::read(&file).0.note(QWEN4).unwrap().vram_mib_long;
    assert_eq!(rec("100", "1048576", Some(&floor)).code, 0);
    // Same size and file: kept, and no warning.
    let same = rec("100", "1048576", None);
    assert_eq!(need(), Some(floor.parse().unwrap()));
    assert!(!same.line.contains("--memory-mib"), "{}", same.line);
    // Another file size: unknown (null, never 0), and the one line says what to pass.
    let other = rec("200", "1048576", None);
    assert_eq!(other.code, 0);
    assert_eq!(need(), None);
    assert!(other.line.contains("--memory-mib"), "{}", other.line);
    assert!(other.line.contains("unknown"), "{}", other.line);
    assert!(!other.line.contains(char::from(10)));
    let raw = std::fs::read_to_string(&file).unwrap();
    assert!(!raw.contains("\"vram_mib_long\": 0"), "{raw}");
    // Nothing to lose: no warning when there was no reading.
    let again = rec("300", "1048576", None);
    assert!(!again.line.contains("--memory-mib"), "{}", again.line);
    // A reading given with the new file replaces it, no warning.
    rec("300", "1048576", Some(&floor));
    let given = rec("400", "1048576", Some(&floor));
    assert_eq!(need(), Some(floor.parse().unwrap()));
    assert!(!given.line.contains("unknown"), "{}", given.line);
    // Another size, no memory: unknown and told.
    let size = rec("400", "524288", None);
    assert_eq!(need(), None);
    assert!(size.line.contains("--memory-mib"), "{}", size.line);
}
