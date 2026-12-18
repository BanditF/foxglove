//! The local route's states (plan A3 S2, §4.2 B, E and F; the server is never started here) as the hub draws them, checked against
//! the panel contract and kept as `hideout-panels/tests/vectors/workbench-local.json` for the
//! hub's render tests (hideout-shell `workbench_local_tests.rs`). `HIDEOUT_BLESS=1` writes the
//! file again; otherwise it must match.
//!
//! What must hold: every page passes the contract's checks; Hideout's own words never say
//! module, plugin, provider, runner, vendor, adapter, ACP, session or Thicket; every refusal and
//! every Engines state that needs the user says what to do next (a press); each button's
//! accessible name is its words; no state draws a number it doesn't have.

use std::path::PathBuf;

use hideout_acp::model::Failure;
use hideout_workbench::conversation::{Conversation, Phase};
use hideout_workbench::engines;
use hideout_workbench::page::page;
use hideout_workbench::route_local::ladder::{short_words, Cause, Short};
use hideout_workbench::route_local::{step_words, Readiness, Step};
use serde_json::{json, Value};

const VECTORS: &str = "../hideout-panels/tests/vectors/workbench-local.json";
const QWEN4: &str = "qwen/qwen4-35b-a3b";

fn sent() -> Conversation {
    let mut c = Conversation::new(r"C:\dev\fox-den".into(), "Claude", "default");
    c.send("Add a second line to hello.txt.");
    c
}

fn starting(step: Step) -> Conversation {
    let mut c = sent();
    c.phase = Phase::Starting;
    c.preparing = Some(step_words(&step));
    c
}

fn refused(f: Failure) -> Conversation {
    let mut c = starting(Step::WaitingGpu);
    c.refused(f);
    assert!(c.preparing.is_none() && c.phase == Phase::Ready);
    c
}

fn conversations() -> Vec<(&'static str, Conversation)> {
    let lm = || "LM Studio".to_string();
    // As the page reads once the model is ready: the line, and Claude starting.
    let mut fallback = sent();
    fallback.phase = Phase::Starting;
    fallback.route_note = Some(
        "qwen/qwen3.8-27b is used instead of qwen/qwen4-35b-a3b: not enough graphics memory."
            .into(),
    );
    // The shorter-memory line (plan W3-1), with a reading on the context line as a real page has.
    let short = |cause, got| {
        let mut c = sent();
        c.phase = Phase::Ready;
        c.memory_short = Some(short_words(&Short {
            asked: 262_144,
            got,
            cause,
        }));
        // The real case always has a reading: the size the server says is loaded.
        c.thread.usage = Some(hideout_acp::model::Usage {
            used: Some(0),
            size: Some(got),
            cost: None,
        });
        c
    };
    vec![
        (
            "loading_model",
            starting(Step::Loading {
                model: QWEN4.into(),
            }),
        ),
        ("waiting_gpu", starting(Step::WaitingGpu)),
        (
            "refused_reserved",
            refused(Failure::GpuReserved {
                during_reply: false,
            }),
        ),
        (
            "stopped_reserved",
            refused(Failure::GpuReserved { during_reply: true }),
        ),
        ("refused_gaming", refused(Failure::Gaming)),
        (
            "refused_no_model",
            refused(Failure::ModelMissing {
                model: QWEN4.into(),
                server: lm(),
            }),
        ),
        (
            "refused_no_fit",
            refused(Failure::NoFit {
                model: QWEN4.into(),
                need_mib: 28_200,
                free_mib: 10_000,
            }),
        ),
        (
            "refused_server_down",
            refused(Failure::ServerDown { server: lm() }),
        ),
        (
            "refused_load_timed_out",
            refused(Failure::LoadTimedOut {
                model: QWEN4.into(),
                server: lm(),
                limit_s: 240,
            }),
        ),
        ("refused_gpu_busy", refused(Failure::GpuBusy)),
        (
            "refused_tool_missing",
            refused(Failure::ToolMissing { server: lm() }),
        ),
        (
            "unloading",
            starting(Step::Unloading {
                model: "unsloth/qwen3-coder-next".into(),
            }),
        ),
        ("refused_other_loaded", refused(other(1, true))),
        ("refused_others_loaded", refused(other(5, true))),
        ("refused_other_loaded_no_tool", refused(other(1, false))),
        ("refused_others_loaded_no_tool", refused(other(2, false))),
        (
            "refused_unload_failed",
            refused(Failure::UnloadFailed {
                model: "unsloth/qwen3-coder-next".into(),
                server: lm(),
                unloaded: vec![],
            }),
        ),
        (
            "refused_unload_partly",
            refused(Failure::UnloadFailed {
                model: "unsloth/qwen3-coder-next".into(),
                server: lm(),
                unloaded: vec!["google/gemma-4-12b-it-qat".into()],
            }),
        ),
        ("refused_other_in_use", refused(in_use())),
        ("fallback_line", fallback),
        ("memory_short_ours", short(Cause::Memory, 131_072)),
        ("memory_short_floor", short(Cause::Memory, 32_768)),
        ("memory_short_other_app", short(Cause::Loaded, 32_768)),
    ]
}

/// Another program holds `n` models (made-up names) that leave no room.
fn other(n: usize, can_unload: bool) -> Failure {
    let models: Vec<String> = [
        "unsloth/qwen3-coder-next",
        "google/gemma-4-12b-it-qat",
        "mistralai/devstral-small",
        "openai/gpt-oss-20b",
        "nvidia/nemotron-nano",
    ]
    .iter()
    .take(n)
    .map(|m| m.to_string())
    .collect();
    Failure::OtherLoaded {
        loads: models.iter().map(|m| (m.clone(), m.clone())).collect(),
        models,
        can_unload,
        server: "LM Studio".into(),
        in_use: None,
    }
}

/// The card when another conversation is replying with the model.
fn in_use() -> Failure {
    let mut f = other(1, true);
    if let Failure::OtherLoaded { in_use, .. } = &mut f {
        *in_use = Some("unsloth/qwen3-coder-next".into());
    }
    f
}

/// The Engines section on a stand-in for the Workbench page (S1 draws the real one).
fn engines_page(r: Readiness, reserved: bool) -> Value {
    engines_page_in(r, reserved, false)
}

fn engines_page_in(r: Readiness, reserved: bool, gaming: bool) -> Value {
    json!({"type": "column", "id": "workbench", "children": [
        {"type": "label", "id": "wb-heading", "props": {"text": "Workbench"}},
        {"type": "label", "id": "wb-line",
         "props": {"text": "Start a conversation with Claude about a folder on this PC."}},
        engines::section(&r, reserved, gaming, "Claude", None),
    ]})
}

fn engine_states() -> Vec<(&'static str, Value)> {
    let lm = || "LM Studio".to_string();
    vec![
        (
            "engines_not_checked",
            engines_page(Readiness::NotChecked, false),
        ),
        ("engines_checking", engines_page(Readiness::Checking, false)),
        ("engines_ready", engines_page(Readiness::Ready, false)),
        (
            "engines_server_stopped",
            engines_page(
                Readiness::ServerStopped {
                    server: "LM Studio".into(),
                },
                false,
            ),
        ),
        (
            "engines_needs_server",
            engines_page(Readiness::NeedsServer { server: lm() }, false),
        ),
        (
            "engines_needs_model",
            engines_page(
                Readiness::NeedsModel {
                    model: QWEN4.into(),
                    server: lm(),
                },
                false,
            ),
        ),
        (
            "engines_tool_missing",
            engines_page(Readiness::ToolMissing { server: lm() }, false),
        ),
        (
            "engines_not_installed",
            engines_page(
                Readiness::NotInstalled {
                    why: hideout_acp::model::EngineFilesWhy::NoProgram,
                },
                false,
            ),
        ),
        ("engines_reserved", engines_page(Readiness::Ready, true)),
        (
            "engines_gaming",
            engines_page_in(Readiness::Ready, false, true),
        ),
        (
            "engines_gaming_and_reserved",
            engines_page_in(Readiness::Ready, true, true),
        ),
    ]
}

fn all() -> Vec<(&'static str, Value)> {
    let mut out: Vec<(&'static str, Value)> = conversations()
        .into_iter()
        .map(|(n, c)| (n, page(&c)))
        .collect();
    out.extend(engine_states());
    out
}

fn panel(tree: &Value) -> hideout_contract::panel::Panel {
    serde_json::from_value(
        json!({"id": "workbench", "slot": "page", "title": "Workbench",
        "icon": "chat", "tree": tree}),
    )
    .unwrap()
}

/// Every string a node shows: `(node id, kind, words)`.
fn words(n: &Value, out: &mut Vec<(String, String, String)>) {
    let id = n["id"].as_str().unwrap_or_default().to_string();
    let kind = n["type"].as_str().unwrap_or_default().to_string();
    fn strings(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) => out.push(s.clone()),
            Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
            Value::Object(o) => o.values().for_each(|x| strings(x, out)),
            _ => {}
        }
    }
    let mut s = Vec::new();
    strings(&n["props"], &mut s);
    out.extend(s.into_iter().map(|w| (id.clone(), kind.clone(), w)));
    for c in n["children"].as_array().into_iter().flatten() {
        words(c, out);
    }
}

fn find<'a>(n: &'a Value, id: &str) -> Option<&'a Value> {
    if n["id"] == id {
        return Some(n);
    }
    n["children"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|c| find(c, id))
}

fn find_all<'a>(n: &'a Value, id: &str) -> Vec<&'a Value> {
    let mut out = vec![];
    if n["id"] == id {
        out.push(n);
    }
    for c in n["children"].as_array().into_iter().flatten() {
        out.extend(find_all(c, id));
    }
    out
}

/// Every node's id, in drawing order.
fn child_ids(n: &Value) -> Vec<String> {
    let mut out = vec![n["id"].as_str().unwrap_or_default().to_string()];
    for c in n["children"].as_array().into_iter().flatten() {
        out.extend(child_ids(c));
    }
    out
}

#[test]
fn the_local_pages_pass_the_contract_and_say_only_what_they_may() {
    let mut kept = serde_json::Map::new();
    for (name, tree) in all() {
        hideout_contract::panel::validate(&panel(&tree), &hideout_contract::panel::LIMITS)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let mut w = Vec::new();
        words(&tree, &mut w);
        for (id, kind, text) in &w {
            let lower = text.to_lowercase();
            for banned in [
                "module", "plugin", "provider", "runner", "vendor", "adapter", "acp", "session",
                "thicket",
            ] {
                assert!(
                    !lower
                        .split(|c: char| !c.is_alphanumeric())
                        .any(|x| x == banned),
                    "{name} {id} ({kind}): {text:?}"
                );
            }
            assert!(!lower.contains(" 0 gb"), "{name}: a missing reading as 0");
        }
        kept.insert(name.into(), tree);
    }
    let v = json!({"reply": {"panel": "none", "text": ""}, "pages": kept});
    let text = serde_json::to_string_pretty(&v).unwrap() + "\n";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(VECTORS);
    if std::env::var_os("HIDEOUT_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        on_disk.replace("\r\n", "\n") == text,
        "{} is not what the pages are now; run with HIDEOUT_BLESS=1 and review the diff",
        path.display()
    );
}

#[test]
fn starting_steps_show_in_the_status_line_while_working_toned() {
    for (name, c) in conversations().into_iter().take(2) {
        let tree = page(&c);
        let status = find(&tree, "wb-state").unwrap();
        assert_eq!(status["props"]["tone"], "active", "{name}");
        assert_eq!(
            status["props"]["value"].as_str(),
            c.preparing.as_deref(),
            "{name}"
        );
    }
    let c = conversations()
        .into_iter()
        .find(|(n, _)| *n == "fallback_line")
        .unwrap()
        .1;
    let tree = page(&c);
    let note = find(&tree, "wb-route-note").unwrap();
    assert_eq!(note["props"]["tone"], "off", "the fallback is a quiet line");
}

#[test]
fn the_shorter_memory_line_is_one_attention_line_under_the_context_with_a_next_step() {
    for (name, c) in conversations() {
        let tree = page(&c);
        let lines = find_all(&tree, "wb-memory-short");
        if !name.starts_with("memory_short") {
            assert!(lines.is_empty(), "{name}");
            continue;
        }
        assert_eq!(lines.len(), 1, "{name}: shown once");
        let words = lines[0]["props"]["text"].as_str().unwrap();
        assert_eq!(lines[0]["type"], "label");
        assert_eq!(lines[0]["props"]["tone"], "attention", "{name}");
        assert!(!words.to_lowercase().contains("error"), "{name}");
        assert!(
            words.contains("then start a new conversation")
                || words.contains("start a new conversation.")
                || words.contains("then send your next message here."),
            "{name}: {words}"
        );
        // Under the context line, and never an error row with Retry.
        let ids = child_ids(&tree);
        let at = |id: &str| ids.iter().position(|i| i == id).unwrap();
        assert_eq!(at("wb-memory-short"), at("wb-context") + 1, "{name}");
        assert!(find(&tree, "t0-retry").is_none(), "{name}");
    }
}

#[test]
fn every_refusal_has_retry_and_names_the_next_step() {
    for (name, c) in conversations() {
        let tree = page(&c);
        let Some(why) = find(&tree, "t0-why") else {
            continue;
        };
        let text = why["props"]["text"].as_str().unwrap().to_lowercase();
        assert!(
            text.contains("press") || text.contains("turn off gaming mode in the tray menu"),
            "{name}"
        );
        assert_eq!(why["props"]["tone"], "attention");
        let (node, label) = match name {
            "refused_other_loaded" | "refused_other_in_use" => {
                ("t0-unload", "Unload it and try again")
            }
            "refused_others_loaded" => ("t0-unload", "Unload them and try again"),
            _ => ("t0-retry", "Retry"),
        };
        let button = find(&tree, node).unwrap();
        assert_eq!(button["props"]["label"], label, "{name}");
        assert_eq!(button["props"]["focus_after"], "wb-state", "{name}");
        // The press the words name is the button that is there.
        assert!(
            text.contains(&format!("press {}", label.to_lowercase())),
            "{name}: {text}"
        );
        let row = find(&tree, "t0-failed-buttons").unwrap();
        assert_eq!(row["children"].as_array().unwrap().len(), 1, "{name}");
    }
}

#[test]
fn the_cards_about_another_programs_model_say_exactly_what_the_plan_says() {
    let why = |name: &str| {
        let c = conversations()
            .into_iter()
            .find(|(n, _)| *n == name)
            .unwrap()
            .1;
        let tree = page(&c);
        let node = if name == "unloading" {
            "wb-state"
        } else {
            "t0-why"
        };
        let key = if name == "unloading" { "value" } else { "text" };
        find(&tree, node).unwrap()["props"][key]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(
        why("refused_other_loaded"),
        "Another program on this PC has unsloth/qwen3-coder-next loaded, and it's using the \
         graphics memory Claude needs. Press Unload it and try again. The model stays on this PC."
    );
    assert_eq!(
        why("refused_others_loaded"),
        "Another program on this PC has unsloth/qwen3-coder-next, google/gemma-4-12b-it-qat, \
         mistralai/devstral-small and 2 more loaded, and they're using the graphics memory Claude \
         needs. Press Unload them and try again. The models stay on this PC."
    );
    assert_eq!(
        why("refused_other_loaded_no_tool"),
        "Another program on this PC has unsloth/qwen3-coder-next loaded, and it's using the \
         graphics memory Claude needs. Unload it in LM Studio, then press Retry."
    );
    assert_eq!(
        why("refused_others_loaded_no_tool"),
        "Another program on this PC has unsloth/qwen3-coder-next and google/gemma-4-12b-it-qat \
         loaded, and they're using the graphics memory Claude needs. Unload them in LM Studio, \
         then press Retry."
    );
    assert_eq!(
        why("refused_unload_failed"),
        "LM Studio couldn't unload unsloth/qwen3-coder-next. Unload it in LM Studio, then press \
         Retry."
    );
    assert_eq!(
        why("unloading"),
        "Unloading unsloth/qwen3-coder-next\u{2026}"
    );
    assert_eq!(
        why("refused_other_in_use"),
        "Another conversation here is using unsloth/qwen3-coder-next. Press Unload it and try \
         again when its reply ends."
    );
    assert_eq!(
        why("refused_unload_partly"),
        "Unloaded google/gemma-4-12b-it-qat, but LM Studio couldn't unload \
         unsloth/qwen3-coder-next. Unload it in LM Studio, then press Retry."
    );
    for name in [
        "refused_other_loaded",
        "refused_others_loaded",
        "refused_other_loaded_no_tool",
        "refused_others_loaded_no_tool",
        "refused_unload_failed",
        "refused_unload_partly",
        "refused_other_in_use",
        "unloading",
    ] {
        let text = why(name);
        for banned in [
            "vram",
            "instance",
            "identifier",
            " gb",
            "token",
            "sdk",
            "hub",
        ] {
            assert!(!text.to_lowercase().contains(banned), "{name}: {text}");
        }
        // Named only where the user must act in it.
        let act_there = name.ends_with("no_tool") || name.starts_with("refused_unload");
        assert_eq!(text.contains("LM Studio"), act_there, "{name}: {text}");
    }
}

#[test]
fn the_engines_section_says_its_state_and_offers_test() {
    for (name, tree) in engine_states() {
        let value = find(&tree, engines::LOCAL).unwrap();
        assert_eq!(value["props"]["label"], "Claude on this PC", "{name}");
        let words = value["props"]["value"].as_str().unwrap();
        let held = name.starts_with("engines_reserved") || name.starts_with("engines_gaming");
        if value["props"]["tone"] == "attention" && !held {
            assert!(
                words.contains("press Test") || words.contains("Press Test"),
                "{name}"
            );
        }
        let test = find(&tree, engines::TEST).unwrap();
        assert_eq!(test["props"]["label"], "Test");
        assert_eq!(test["props"]["focus_after"], engines::LOCAL);
        if name == "engines_reserved" {
            assert_eq!(
                words, "Ready after the game.",
                "never Ready in green beside it"
            );
            assert_eq!(value["props"]["tone"], "attention");
        }
        let reserved = find(&tree, "wb-engine-reserved");
        assert_eq!(reserved.is_some(), name == "engines_reserved", "{name}");
        // Gaming mode's words win; its value is Paused, never Ready in green.
        let gaming = find(&tree, engines::GAMING_LINE);
        assert_eq!(
            gaming.is_some(),
            name.starts_with("engines_gaming"),
            "{name}"
        );
        if let Some(g) = gaming {
            assert_eq!(g["props"]["text"], engines::GAMING_WORDS, "{name}");
            assert_eq!(g["props"]["tone"], "attention");
            assert_eq!(words, "Paused", "{name}");
        }
    }
    let tree = engines_page(
        Readiness::ServerStopped {
            server: "LM Studio".into(),
        },
        false,
    );
    assert_eq!(
        find(&tree, engines::LOCAL).unwrap()["props"]["value"],
        "LM Studio's server isn't running. Start it in LM Studio, or set it to start at login, then press Test."
    );
}
