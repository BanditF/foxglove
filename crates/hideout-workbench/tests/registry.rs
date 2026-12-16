//! The engine registry (plan G1): the local route's data in two shipped files
//! (`runtimes/lm-studio.toml`, `models.toml`) and the per-PC model file's version 2. Window-free:
//! nothing here starts a server, runs a tool or opens a socket; files are made in scratch folders
//! in the target folder (never %TEMP%).
//!
//! What must hold:
//! - Nothing a user sees changes: the shipped files parse to exactly what the old single file
//!   (`routes/local.toml`, kept below as it was) did, and that old layout still reads the same.
//! - A model's runtime, kind and roles are data: a runtime this app has no file for and a kind its
//!   runtime can't run are refused when the data loads; roles of any short name are carried through.
//! - The per-PC model file's version 1 reads as `lm-studio` and is never rewritten by reading; it
//!   is written back as version 1 while no note names a runtime; version 2 round-trips; a file
//!   that mixes the two shapes is set aside as odd (never guessed at), as an older build does with
//!   version 2.

use std::path::PathBuf;

use hideout_workbench::route_local::models::{self, Read, Verdict};
use hideout_workbench::route_local::{
    gpu::ARBITER_TOML, LocalSpec, LOCAL_TOML, MODELS_TOML, NEEDS_NEWER_APP, RUNTIME_LM_STUDIO,
    RUNTIME_TOML,
};

/// `routes/local.toml` as it was before G1, byte for byte.
const OLD_LOCAL_TOML: &str = include_str!("fixtures/old-routes-local.toml");

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-registry-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn with_model(extra: &str) -> String {
    format!(
        "[[model]]\nmatch = \"*x*\"\nname = \"x\"\neveryday_context = 32768\n{extra}\n{MODELS_TOML}"
    )
}

fn parts(models: &str) -> Result<LocalSpec, hideout_acp::EngineProblem> {
    LocalSpec::from_parts(RUNTIME_TOML, models)
}

/// The shipped data without what G2a added: the role table, the roles on the models, `switch_s`.
fn without_g2(mut s: LocalSpec) -> LocalSpec {
    s.role.clear();
    // G2b added the quick helper's entry (Inkling).
    s.model.retain(|m| !m.roles.iter().any(|r| r == "catcher"));
    for m in &mut s.model {
        m.roles.clear();
        m.switch_s = None;
        m.switch_min_s = None;
        m.switch_max_s = None;
    }
    s
}

// ---- the shipped data is what routes/local.toml was ----

#[test]
fn the_shipped_files_parse_to_exactly_what_the_old_single_file_did() {
    let old = LocalSpec::parse(OLD_LOCAL_TOML).unwrap();
    // G2a adds roles and a measured switch time to the shipped data; nothing else moved.
    assert_eq!(without_g2(LocalSpec::shipped()), old);
    assert_eq!(
        without_g2(LocalSpec::parse(LOCAL_TOML).unwrap()),
        old,
        "the one-text form"
    );
    assert_eq!(old.id, RUNTIME_LM_STUDIO);
    assert!(old
        .model
        .iter()
        .all(|m| m.runtime == RUNTIME_LM_STUDIO && m.kind == "chat"));
    assert!(old.model.iter().all(|m| m.roles.is_empty()));
}

#[test]
fn the_old_layout_still_reads_with_defaults_and_nothing_of_it_is_lost() {
    // Every line of the old file is in one of the two new ones (comments aside).
    // (#1874: the lock and reservation lines moved to the arbiter's data.)
    let new = format!("{RUNTIME_TOML}\n{MODELS_TOML}\n{ARBITER_TOML}");
    for line in OLD_LOCAL_TOML
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
    {
        assert!(new.contains(line.trim_end()), "missing: {line}");
    }
}

// ---- runtime, kind, roles ----

#[test]
fn a_model_naming_a_runtime_the_app_has_no_file_for_is_refused() {
    let e = parts(&with_model("runtime = \"llama-server\"")).unwrap_err();
    assert!(e.to_string().contains(NEEDS_NEWER_APP), "{e}");
    // An explicit lm-studio is the same as none.
    assert!(parts(&with_model("runtime = \"lm-studio\"")).is_ok());
}

#[test]
fn an_unknown_kind_is_refused_and_a_known_kind_the_runtime_cannot_run_is_too() {
    assert!(parts(&with_model("kind = \"audio\"")).is_err());
    assert!(
        parts(&with_model("kind = \"image\"")).is_err(),
        "known, but lm-studio runs chat only"
    );
    // A runtime that lists the kind accepts it: image and video are known and unused so far.
    let rt = RUNTIME_TOML.replace("kinds = [\"chat\"]", "kinds = [\"chat\", \"image\"]");
    let s = LocalSpec::from_parts(&rt, &with_model("kind = \"image\"")).unwrap();
    assert_eq!(s.model[0].kind, "image");
    assert!(LocalSpec::from_parts(&rt, &with_model("kind = \"video\"")).is_err());
    // A runtime can't list a kind the app doesn't know.
    let odd = RUNTIME_TOML.replace("kinds = [\"chat\"]", "kinds = [\"chat\", \"audio\"]");
    assert!(LocalSpec::from_parts(&odd, MODELS_TOML).is_err());
}

#[test]
fn roles_are_carried_through_as_data_and_must_be_short_names() {
    let s = parts(&with_model(
        "roles = [\"catcher\", \"reasoner\", \"my-role_2\"]",
    ))
    .unwrap();
    assert_eq!(s.model[0].roles, ["catcher", "reasoner", "my-role_2"]);
    assert_eq!(
        s.model[1].roles,
        ["reasoner"],
        "the shipped Qwen is the deep thinker"
    );
    for bad in [
        "roles = [\"Has Space\"]",
        "roles = [\"\"]",
        "roles = [\"a\", \"b\", \"c\", \"d\", \"e\", \"f\", \"g\", \"h\", \"i\"]",
        &format!("roles = [\"{}\"]", "x".repeat(33)),
    ] {
        assert!(parts(&with_model(bad)).is_err(), "{bad}");
    }
}

#[test]
fn the_shipped_quick_helper_carries_the_measured_numbers_and_is_a_swap_in() {
    let s = LocalSpec::shipped();
    let q = s
        .model
        .iter()
        .find(|m| m.roles == ["catcher"])
        .expect("the quick helper");
    assert_eq!(q.pattern, "*inkling-2-mini*");
    assert_eq!(q.everyday_context, 262_144);
    assert_eq!(q.vram_mib, Some(28_033));
    let at: Vec<(&str, u64)> = q
        .vram_mib_at
        .iter()
        .map(|(k, v)| (k.as_str(), *v))
        .collect();
    assert_eq!(
        at,
        [("131072", 23_550), ("32768", 20_193), ("65536", 21_311)]
    );
    assert!(q.mib_measured);
    assert_eq!(q.swap_only, [262_144]);
    assert_eq!(q.switch_s, Some(30));
    assert_eq!(q.switch_min_s, Some(25));
    assert_eq!(q.switch_max_s, Some(115));
    // Every size it is tried at has a reading.
    for r in s.rungs(q) {
        assert!(s.need_at(q, None, r).is_some(), "{r}");
    }
}

#[test]
fn a_measured_model_with_a_missing_reading_or_a_bad_swap_in_size_is_refused() {
    let base = "[[model]]
match = \"*x*\"
name = \"x\"
everyday_context = 131072
vram_mib = 20000
mib_measured = true
";
    let all = "vram_mib_at = { 65536 = 18000, 32768 = 17000 }
";
    assert!(parts(&format!("{base}{all}{MODELS_TOML}")).is_ok());
    // A rung with no reading is never left to a guess.
    let gap = "vram_mib_at = { 32768 = 17000 }
";
    assert!(parts(&format!("{base}{gap}{MODELS_TOML}")).is_err());
    // No peak at the everyday size either.
    let nopeak = base.replace(
        "vram_mib = 20000
",
        "",
    );
    assert!(parts(&format!("{nopeak}{all}{MODELS_TOML}")).is_err());
    // Unmeasured data keeps today's rules.
    let loose = base.replace(
        "mib_measured = true
",
        "",
    );
    assert!(parts(&format!("{loose}{MODELS_TOML}")).is_ok());
    // A swap-in size must be one the model is tried at.
    assert!(parts(&format!(
        "{base}{all}swap_only = [131072]
{MODELS_TOML}"
    ))
    .is_ok());
    assert!(parts(&format!(
        "{base}{all}swap_only = [100000]
{MODELS_TOML}"
    ))
    .is_err());
}

#[test]
fn the_two_files_keep_to_their_halves() {
    assert!(LocalSpec::from_parts(&format!("{RUNTIME_TOML}\n{MODELS_TOML}"), MODELS_TOML).is_err());
    assert!(LocalSpec::from_parts(RUNTIME_TOML, &format!("ttl_s = 5\n{MODELS_TOML}")).is_err());
    assert!(
        LocalSpec::from_parts(RUNTIME_TOML, "").is_err(),
        "no model at all"
    );
    assert!(
        parts("[[model]]\nmatch = \"*\"\nname = \"x\"\neveryday_context = 1\nroll = 1\n").is_err()
    );
}

// ---- the per-PC model file ----

const V1: &str = "version = 1\n\n[[model]]\nid = \"qwen/qwen4-35b-a3b\"\nlong_context = 524288\n\n\
[model.recall]\nlong_context = 524288\nresult = \"pass\"\nat = 1765400000\n";

fn v2(runtime: &str) -> String {
    V1.replace("version = 1", "version = 2").replace(
        "[[model]]\n",
        &format!("[[model]]\nruntime = \"{runtime}\"\n"),
    )
}

#[test]
fn version_1_reads_as_lm_studio_and_is_never_rewritten_by_reading() {
    let dir = scratch("v1");
    let file = dir.join(models::FILE);
    std::fs::write(&file, V1).unwrap();
    let (m, read) = models::read(&file);
    assert_eq!(read, Read::Found);
    let note = m.note("qwen/qwen4-35b-a3b").unwrap();
    assert_eq!(
        (note.runtime(), note.runtime.as_deref()),
        (RUNTIME_LM_STUDIO, None)
    );
    assert_eq!(
        m.long("qwen/qwen4-35b-a3b", None, 262_144, 1_048_576)
            .unwrap()
            .context,
        524_288
    );
    models::peek(&file);
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        V1,
        "read and peek write nothing"
    );
    assert!(!dir.join("local-models.toml.bad").exists());
}

#[test]
fn a_version_1_file_the_app_writes_back_stays_version_1() {
    let dir = scratch("v1-back");
    let file = dir.join(models::FILE);
    std::fs::write(&file, V1).unwrap();
    let (mut m, _) = models::read(&file);
    m.note_mut("qwen/qwen3.8-27b").long_context = Some(400_000);
    models::write(&file, &m, &hideout_workbench::store::replace_file).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("version = 1") && !text.contains("runtime"),
        "{text}"
    );
    let (back, read) = models::read(&file);
    assert_eq!((read, back), (Read::Found, m));
}

#[test]
fn version_2_round_trips_and_a_note_is_offered_only_to_its_runtime() {
    let dir = scratch("v2");
    let file = dir.join(models::FILE);
    std::fs::write(&file, v2("lm-studio")).unwrap();
    let (mut m, read) = models::read(&file);
    assert_eq!(read, Read::Found);
    assert_eq!(
        m.note("qwen/qwen4-35b-a3b").unwrap().runtime(),
        RUNTIME_LM_STUDIO
    );
    // A note for another runtime is carried, written as version 2, and kept apart.
    let other = m.note_mut("inkling-2-mini");
    other.runtime = Some("llama-server".into());
    other.long_context = Some(700_000);
    models::write(&file, &m, &hideout_workbench::store::replace_file).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("version = 2"), "{text}");
    assert_eq!(
        text.matches("runtime = ").count(),
        2,
        "every note names its runtime: {text}"
    );
    let (back, read) = models::read(&file);
    assert_eq!((read, &back), (Read::Found, &m));
    assert_eq!(
        back.note("inkling-2-mini").unwrap().runtime(),
        "llama-server"
    );
    // The id's runtime decides who may use the note.
    assert!(back
        .long("inkling-2-mini", None, 262_144, 1_048_576)
        .is_none());
    let note = back.note("inkling-2-mini").unwrap();
    assert_eq!(note.long_context, Some(700_000));
    let mut p = back.clone();
    p.note_mut("inkling-2-mini").recall = Some(models::Recall {
        long_context: 700_000,
        file_bytes: None,
        result: Verdict::Pass,
        at: 1,
    });
    assert!(p.long("inkling-2-mini", None, 262_144, 1_048_576).is_none());
    assert_eq!(
        p.long_for("llama-server", "inkling-2-mini", None, 262_144, 1_048_576)
            .unwrap()
            .context,
        700_000
    );
}

#[test]
fn a_file_that_mixes_the_shapes_or_has_another_version_is_set_aside_not_guessed() {
    for (what, text) in [
        (
            "v1 with a runtime",
            V1.replace("[[model]]\n", "[[model]]\nruntime = \"lm-studio\"\n"),
        ),
        (
            "v2 without a runtime",
            V1.replace("version = 1", "version = 2"),
        ),
        (
            "version 3",
            v2("lm-studio").replace("version = 2", "version = 3"),
        ),
        ("a runtime with a space", v2("lm studio")),
        ("an empty runtime", v2("")),
    ] {
        let dir = scratch("odd");
        let file = dir.join(models::FILE);
        std::fs::write(&file, &text).unwrap();
        let (m, read) = models::read(&file);
        assert!(matches!(read, Read::SetAside(_)), "{what}");
        assert!(m.notes.is_empty(), "{what}");
        assert_eq!(
            std::fs::read_to_string(dir.join("local-models.toml.bad")).unwrap(),
            text
        );
        assert!(models::peek(&file).notes.is_empty());
    }
}

#[test]
fn an_older_reader_refuses_a_version_2_file_so_it_is_set_aside_and_never_guessed() {
    // The reader before G1, in miniature: version 1 only, an unknown key refused.
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct OldNote {
        id: String,
        long_context: Option<u64>,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct OldDoc {
        version: u64,
        model: Vec<OldNote>,
    }
    let v2 = "version = 2
[[model]]
id = \"x\"
runtime = \"lm-studio\"
";
    assert!(toml::from_str::<OldDoc>(v2).is_err());
    assert!(toml::from_str::<OldDoc>("version = 1\n[[model]]\nid = \"x\"\n").is_ok());
}

// ---- #1943: gemma-4-12b-it-qat, the quick helper that reads pictures ----

fn gemma(s: &LocalSpec) -> &hideout_workbench::route_local::ModelSpec {
    s.model
        .iter()
        .find(|m| m.pattern == "*gemma-4-12b-it-qat*")
        .expect("the gemma entry")
}

#[test]
fn the_shipped_gemma_entry_parses_with_only_its_measured_numbers() {
    let s = LocalSpec::shipped();
    let g = gemma(&s);
    assert_eq!(g.roles, ["catcher"]);
    assert_eq!(g.capabilities, ["images"]);
    assert!(g.mib_measured);
    assert_eq!(g.vram_mib, Some(9_577));
    assert_eq!(g.vram_mib_at.get("65536"), Some(&10_121));
    assert_eq!(g.switch_s, None, "nobody timed a swap: no number, never 0");
    assert!(g.swap_only.is_empty(), "it pairs with Qwen: not a swap-in");
    for r in s.rungs(g) {
        assert!(s.need_at(g, None, r).is_some(), "{r}");
    }
}

#[test]
fn the_quick_helper_role_picks_gemma_and_a_picture_request_only_models_with_images() {
    let s = LocalSpec::shipped();
    let any: Vec<&str> = s
        .models_for(Some("catcher"), false)
        .iter()
        .map(|m| m.name.as_str())
        .collect();
    assert_eq!(any, ["inkling-2-mini", "gemma-4-12b-it-qat"]);
    let pics: Vec<&str> = s
        .models_for(Some("catcher"), true)
        .iter()
        .map(|m| m.name.as_str())
        .collect();
    assert_eq!(pics, ["gemma-4-12b-it-qat"]);
    // The deep thinker has no pictures measured: a picture request there gets nothing.
    assert!(s.models_for(Some("reasoner"), true).is_empty());
    // Inkling lists vision in the server's answer but was never measured reading one: no label.
    assert!(s
        .model
        .iter()
        .filter(|m| m.name != "gemma-4-12b-it-qat")
        .all(|m| m.capabilities.is_empty()));
}

#[test]
fn an_unknown_capability_is_refused() {
    let t = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/models.toml")).unwrap();
    assert!(parts(&t).is_ok());
    let bad = t.replace("capabilities = [\"images\"]", "capabilities = [\"audio\"]");
    assert!(parts(&bad).is_err());
}

#[test]
fn a_pair_row_that_names_no_model_or_has_no_plain_numbers_is_refused() {
    let base = MODELS_TOML.replace("\r\n", "\n");
    let ok = |text: &str| LocalSpec::from_parts(RUNTIME_TOML, text).is_ok();
    assert!(ok(&base));
    for (from, to) in [
        (
            "with = \"qwen/qwen4-35b-a3b\"
context = 32768",
            "with = \"nobody\"
context = 32768",
        ),
        ("with_mib = 21761", "with_mib = 0"),
        ("mib = 29684", "mib = 100"),
        // The two together equal to the other alone would admit with nothing free.
        ("mib = 29684", "mib = 21761"),
        ("mib = 29684", "mib = 0"),
        // The day must be a real date, and not one still to come.
        (
            "measured_on = \"2026-12-14\"

[[model.pair]]",
            "measured_on = \"\"

[[model.pair]]",
        ),
        (
            "measured_on = \"2026-12-14\"

[[model.pair]]",
            "measured_on = \"abcdefghij\"

[[model.pair]]",
        ),
        (
            "measured_on = \"2026-12-14\"

[[model.pair]]",
            "measured_on = \"2026-02-30\"

[[model.pair]]",
        ),
        (
            "measured_on = \"2026-12-14\"

[[model.pair]]",
            "measured_on = \"2999-01-01\"

[[model.pair]]",
        ),
    ] {
        assert!(base.contains(from), "{from}");
        assert!(!ok(&base.replacen(from, to, 1)), "{to}");
    }
}

#[test]
fn the_same_two_models_at_the_same_two_sizes_twice_is_refused_either_way_round() {
    let base = MODELS_TOML.replace("\r\n", "\n");
    let ok = |text: &str| LocalSpec::from_parts(RUNTIME_TOML, text).is_ok();
    // The same side again, with other numbers.
    let again = format!(
        "{base}
[[model.pair]]
with = \"qwen/qwen4-35b-a3b\"
context = 32768
with_context = 32768
mib = 29000
with_mib = 21000
mib_measured = true
measured_on = \"2026-12-14\"
"
    );
    assert!(!ok(&again));
    // Written on the other model's entry (Qwen's, whose last key is switch_max_s = 110).
    let reverse = base.replacen(
        "switch_max_s = 110
",
        "switch_max_s = 110

[[model.pair]]
with = \"gemma-4-12b-it-qat\"
context = 32768
with_context = 32768
mib = 29684
with_mib = 9577
mib_measured = true
measured_on = \"2026-12-14\"
",
        1,
    );
    assert_ne!(reverse, base);
    assert!(!ok(&reverse));
    // A different size pair of the same two models is a different measurement.
    let other = reverse.replace(
        "with_context = 32768
mib = 29684
with_mib = 9577",
        "with_context = 131072
mib = 40000
with_mib = 9577",
    );
    assert!(ok(&other));
}
