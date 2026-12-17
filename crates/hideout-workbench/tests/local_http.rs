//! The local route's real machine against a model server stand-in on a loopback port (a
//! `TcpListener` in this test), with its lock and reservation files in a scratch folder and a
//! tool path that doesn't exist. No GPU reading is taken: every model here is already loaded.
//!
//! What must hold:
//! - The list is read with one bounded GET; a server that doesn't answer, or answers with
//!   something else than 200, reads as down within its limit.
//! - Test says Ready with the server up, and Needs LM Studio with no server and no tool.
//! - A model the server already has loaded is used with the context it was loaded with, and
//!   nothing is run or locked.
//! - The reservation file refuses a Send.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use hideout_acp::model::Failure;
use hideout_workbench::route_local::real::RealMachine;
use hideout_workbench::route_local::{
    http, LocalRoute, LocalSpec, Machine, NotPrepared, Readiness,
};

fn scratch(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Answers `n` requests with `status` and `body`, then stops. Returns the port.
fn serve(n: usize, status: &'static str, body: String) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().take(n) {
            let mut s = s.unwrap();
            let mut req = [0u8; 4096];
            let got = s.read(&mut req).unwrap();
            assert!(std::str::from_utf8(&req[..got])
                .unwrap()
                .starts_with("GET /api/v1/models HTTP/1.1\r\n"));
            let answer = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            s.write_all(answer.as_bytes()).unwrap();
        }
    });
    port
}

fn models() -> String {
    serde_json::json!({"models": [{"key": "qwen/qwen4-35b-a3b", "size_bytes": 21474836480u64,
        "loaded_instances": [{"id": "qwen/qwen4-35b-a3b", "config": {"context_length": 131072}}]}]})
    .to_string()
}

fn spec(port: u16, dir: &std::path::Path) -> LocalSpec {
    // The lock and reservation files are the arbiter's data; a scratch run names its own, as an
    // older route file could (top-level lines, before the first table).
    let own = format!(
        "gpu_lock = '{}'\nreservation = '{}'\n",
        dir.join("test.lock").display(),
        dir.join("test.reserved").display()
    );
    let text = hideout_workbench::route_local::LOCAL_TOML
        .replace("127.0.0.1:1234", &format!("127.0.0.1:{port}"))
        .replace(
            r"%USERPROFILE%\.lmstudio\bin\lms.exe",
            &dir.join("no-lms.exe").display().to_string(),
        );
    LocalSpec::parse(&(own + &text)).unwrap()
}

#[test]
fn reads_the_list_once_and_bounded() {
    let port = serve(1, "200 OK", models());
    let v = http::get_json(
        &format!("http://127.0.0.1:{port}"),
        "/api/v1/models",
        Duration::from_secs(3),
    )
    .unwrap();
    assert_eq!(v["models"][0]["key"], "qwen/qwen4-35b-a3b");

    let port = serve(1, "500 Internal Server Error", "{}".into());
    assert!(http::get_json(
        &format!("http://127.0.0.1:{port}"),
        "/api/v1/models",
        Duration::from_secs(3)
    )
    .is_none());

    // Accepts and never answers: down at the limit, not later.
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let t = Instant::now();
    assert!(http::get_json(
        &format!("http://127.0.0.1:{port}"),
        "/api/v1/models",
        Duration::from_millis(500)
    )
    .is_none());
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    drop(l);
}

#[test]
fn the_real_machine_reads_tests_and_uses_a_loaded_model() {
    let dir = scratch("local-http-ready");
    let port = serve(2, "200 OK", models());
    let s = spec(port, &dir);
    let m = RealMachine::new(&s);
    assert!(!m.tool_present());
    let mut r = LocalRoute::new(s);
    assert_eq!(r.test(&m, None), Readiness::Ready);
    let p = r
        .prepare(&m, false, &AtomicBool::new(false), &mut |_| {
            panic!("no step")
        })
        .unwrap();
    assert_eq!(
        (p.model.as_str(), p.context),
        ("qwen/qwen4-35b-a3b", 131_072)
    );
    assert!(!dir.join("test.lock").exists(), "no lock without a load");
    assert_eq!(r.ours().count(), 0);
}

#[test]
fn the_real_machine_with_nothing_there_needs_the_server_and_honours_the_reservation() {
    let dir = scratch("local-http-down");
    // A port nothing listens on.
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let s = spec(port, &dir);
    let m = RealMachine::new(&s);
    let mut r = LocalRoute::new(s);
    assert_eq!(
        r.test(&m, None),
        Readiness::NeedsServer {
            server: "LM Studio".into()
        }
    );
    assert_eq!(
        r.prepare(&m, false, &AtomicBool::new(false), &mut |_| {})
            .unwrap_err(),
        NotPrepared::Refused(Failure::ServerMissing {
            server: "LM Studio".into()
        })
    );
    std::fs::write(dir.join("test.reserved"), "since 2026-12-08 21:04 (hub)").unwrap();
    assert!(m.reserved_file());
    assert_eq!(
        r.prepare(&m, false, &AtomicBool::new(false), &mut |_| {})
            .unwrap_err(),
        NotPrepared::Refused(Failure::GpuReserved {
            during_reply: false
        })
    );
}
