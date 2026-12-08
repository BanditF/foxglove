//! The tool runner (`route_local::tool`) against a stand-in for the model server's tool: this
//! test program itself, started with `--as-fake-lms`. No other program is built for it, so
//! nothing test-only can be packaged. `harness = false`: `main` runs the checks.
//!
//! What must hold:
//! - The tool's arguments arrive as given, one each.
//! - It gets only the ordinary Windows variables: never a key or a variable of the parent's.
//! - Its exit code comes back; one still running at its limit is ended and said as timed out,
//!   with no sleep in the waiting side.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hideout_workbench::route_local::{tool, Ran};

/// One check: this program's path and its scratch folder.
type Check = fn(&Path, &Path);

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--as-fake-lms") {
        fake(&args[2..]);
        return;
    }
    let me = std::env::current_exe().unwrap();
    let dir = me.parent().unwrap().join("scratch").join("fake-lms");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let checks: [(&str, Check); 3] = [
        ("arguments_and_variables", arguments_and_variables),
        ("exit_codes", exit_codes),
        ("a_hang_is_ended_at_its_limit", a_hang_is_ended_at_its_limit),
    ];
    for (name, check) in checks {
        check(&me, &dir);
        println!("test {name} ... ok");
    }
    println!("fake_lms: {} passed", checks.len());
}

/// The stand-in: `<log> <what> [words...]`. Writes its words and variable names to `<log>`.
fn fake(args: &[String]) {
    let log = PathBuf::from(&args[0]);
    let what = args[1].as_str();
    let mut names: Vec<String> = std::env::vars_os()
        .map(|(k, _)| k.to_string_lossy().into_owned())
        .collect();
    names.sort();
    let record = serde_json::json!({"args": &args[2..], "env": names});
    std::fs::write(&log, record.to_string()).unwrap();
    match what {
        "hang" => std::thread::sleep(Duration::from_secs(60)),
        "exit" => std::process::exit(args[2].parse().unwrap()),
        _ => {}
    }
}

fn run(me: &Path, log: &Path, words: &[&str], limit: Duration) -> Ran {
    let mut args = vec!["--as-fake-lms".to_string(), log.display().to_string()];
    args.extend(words.iter().map(|w| w.to_string()));
    tool::run(me, &args, limit)
}

fn record(log: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(log).unwrap()).unwrap()
}

fn arguments_and_variables(me: &Path, dir: &Path) {
    // SAFETY (edition 2021): set before any other thread of this program reads variables.
    std::env::set_var("ANTHROPIC_API_KEY", "sk-ant-canary");
    std::env::set_var("HIDEOUT_TOKEN", "canary");
    let log = dir.join("args.json");
    let ran = run(
        me,
        &log,
        &[
            "ok",
            "load",
            "qwen/qwen4-35b-a3b",
            "--ttl",
            "600",
            "--context-length",
            "262144",
            "--gpu",
            "1.0",
        ],
        Duration::from_secs(30),
    );
    assert_eq!(ran, Ran::Exited(0));
    let r = record(&log);
    assert_eq!(
        r["args"],
        serde_json::json!([
            "load",
            "qwen/qwen4-35b-a3b",
            "--ttl",
            "600",
            "--context-length",
            "262144",
            "--gpu",
            "1.0"
        ])
    );
    for name in r["env"].as_array().unwrap() {
        let name = name.as_str().unwrap().to_ascii_uppercase();
        assert!(
            hideout_acp::env::WINDOWS_VARS.contains(&name.as_str()),
            "{name} reached the tool"
        );
    }
}

fn exit_codes(me: &Path, dir: &Path) {
    let log = dir.join("exit.json");
    let ran = run(me, &log, &["exit", "3"], Duration::from_secs(30));
    assert_eq!(ran, Ran::Exited(3));
    let missing = tool::run(&dir.join("no-such-tool.exe"), &[], Duration::from_secs(5));
    assert_eq!(missing, Ran::NotStarted);
}

fn a_hang_is_ended_at_its_limit(me: &Path, dir: &Path) {
    let log = dir.join("hang.json");
    let t = Instant::now();
    let ran = run(me, &log, &["hang"], Duration::from_millis(1500));
    assert_eq!(ran, Ran::TimedOut);
    assert!(t.elapsed() < Duration::from_secs(20), "{:?}", t.elapsed());
}
