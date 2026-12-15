//! G4a: the pin of the picture and video maker as data (`runtimes/comfyui.toml`, its lock, the
//! install script's host list). Window-free; nothing is run, read from the network or installed.
//!
//! What must hold:
//! - The shipped pin parses and names what Thicket runs on this PC: the commit, the archive hash,
//!   the 85 locked parts, and the five model files of the standard text-to-video set with exact
//!   sizes, hashes and revisions.
//! - Each bad key refuses the whole file; a path under AppData, a hash that isn't hex, a host that
//!   isn't a plain name, an address that isn't this PC, a revision that isn't a commit.
//! - The lock is Thicket's byte for byte under one comment line; every part is hashed and nothing in
//!   it can add an index, a URL or a path.
//! - Every host the pin names is on the install script's own allow-list.

use hideout_workbench::route_comfy::pin::{host_allowed, https_host, Lock, Pin};
use hideout_workbench::route_comfy::{LOCK_TXT, NODES_TXT, PIN_TOML};

fn bad(toml: &str) -> String {
    Pin::parse(toml, LOCK_TXT).expect_err("this pin must be refused")
}

fn with(from: &str, to: &str) -> String {
    assert!(PIN_TOML.contains(from), "the pin has no {from}");
    PIN_TOML.replacen(from, to, 1)
}

#[test]
fn the_shipped_pin_is_what_thicket_runs() {
    let pin = Pin::shipped().unwrap();
    assert_eq!(pin.commit, "ca3c529cfa8ae81da014258fe34287a02d5279c1");
    assert_eq!(pin.folder, "ca3c529cfa8a");
    assert_eq!(
        pin.archive_sha256,
        "a4ec16ad86118ad1609e93d421b0f23230193c57edeb16dfedb327db790c87f1"
    );
    assert_eq!(pin.address, "http://127.0.0.1:8189");
    assert_eq!(
        pin.root,
        std::path::PathBuf::from(r"C:\AI\runtimes\hideout\comfyui")
    );
    assert_eq!(pin.generator_idle_s, 60);
    assert_eq!(pin.downloads.len(), 5);
    let total: u64 = pin.downloads.iter().map(|d| d.bytes).sum();
    assert_eq!(
        total,
        20_970_379_616 + 15_687_142_551 + 2_811_065_184 + 605_254_808 + 1_956_193_000
    );
    assert!(pin
        .downloads
        .iter()
        .all(|d| d.revision.len() == 40 && d.sha256.len() == 64));
    assert!(pin.start_files.iter().any(|f| f == "app/main.py"));
    assert!(NODES_TXT
        .lines()
        .all(|l| l.trim().is_empty() || l.starts_with('#')));
}

#[test]
fn the_lock_is_thickets_byte_for_byte_and_every_part_is_hashed() {
    let lock = Lock::parse(LOCK_TXT).unwrap();
    assert_eq!(lock.parts.len(), 85);
    assert!(lock.parts.iter().all(|p| p.hashes >= 1));
    assert_eq!(
        lock.body_sha256, "4cf28b94278543d9acb5c1bb11cf7f0415ca987d8e314b4571bdf2b87eb63b37",
        "Thicket's locks/comfyui.txt at e12dc38"
    );
    let torch = lock.parts.iter().find(|p| p.name == "torch").unwrap();
    assert_eq!(torch.version, "2.14.0+cu130");
    // the same count a plain read finds: no requirement line the parser skipped
    let pinned = LOCK_TXT
        .lines()
        .filter(|l| l.contains("==") && !l.trim_start().starts_with('#'))
        .count();
    assert_eq!(pinned, 85);
    // CRLF checkouts read the same, and the pinned hash does not move with the line ends
    let lf = LOCK_TXT.replace("\r\n", "\n");
    let crlf = lf.replace('\n', "\r\n");
    assert_eq!(Lock::parse(&lf).unwrap(), lock);
    assert_eq!(Lock::parse(&crlf).unwrap(), lock);
    assert_eq!(Lock::parse(&crlf).unwrap().body_sha256, lock.body_sha256);
}

#[test]
fn a_doubled_or_lone_carriage_return_is_refused_not_hashed() {
    let lf = LOCK_TXT.replace("\r\n", "\n");
    // what a CRLF checkout turns into if converted again: `\r\r\n`
    let doubled = lf.replace('\n', "\r\r\n");
    assert!(Lock::parse(&doubled)
        .unwrap_err()
        .contains("carriage return"));
    let lone = lf.replacen("aiohttp==3.14.3", "aiohttp==3.14.3\r", 1);
    assert!(Lock::parse(&lone).unwrap_err().contains("carriage return"));
    // the shipped pin as a whole reads the same from a CRLF lock
    let crlf = lf.replace('\n', "\r\n");
    assert_eq!(
        Pin::parse(PIN_TOML, &crlf).unwrap(),
        Pin::parse(PIN_TOML, &lf).unwrap()
    );
}

#[test]
fn a_lock_that_could_fetch_from_elsewhere_or_leaves_a_part_unhashed_is_refused() {
    let first = LOCK_TXT.lines().next().unwrap();
    let hdr = |body: &str| format!("{first}\n{body}");
    let h = "a".repeat(64);
    assert!(Lock::parse(&hdr(&format!("x==1 \\\n    --hash=sha256:{h}\n"))).is_ok());
    for body in [
        "x==1\n".to_string(),
        format!("x==1 \\\n    --hash=sha256:{}\n", "A".repeat(64)),
        format!("x==1 \\\n    --hash=sha256:{}\n", &h[..60]),
        format!("--extra-index-url https://evil.example/simple\nx==1 \\\n    --hash=sha256:{h}\n"),
        format!("-e .\nx==1 \\\n    --hash=sha256:{h}\n"),
        format!("x @ https://evil.example/x.whl \\\n    --hash=sha256:{h}\n"),
        format!("x>=1 \\\n    --hash=sha256:{h}\n"),
        format!("--hash=sha256:{h}\n"),
        String::new(),
    ] {
        assert!(Lock::parse(&hdr(&body)).is_err(), "{body}");
    }
    assert!(Lock::parse("x==1\n").is_err(), "no source line first");
    // a changed body no longer matches the pin's hash
    let altered = LOCK_TXT.replacen("aiohttp==3.14.3", "aiohttp==3.14.4", 1);
    assert!(Pin::parse(PIN_TOML, &altered)
        .unwrap_err()
        .contains("lock_sha256"));
}

#[test]
fn each_bad_key_refuses_the_whole_pin() {
    let cases = [
        ("unknown key", with("quiet_s = 600", "quiet_s = 600\nlisten = \"0.0.0.0\"")),
        ("root under the hub's folder", with(r"root = 'C:\AI\runtimes\hideout\comfyui'", r"root = 'C:\Users\x\AppData\Local\Hideout\comfyui'")),
        ("root under packages", with(r"root = 'C:\AI\runtimes\hideout\comfyui'", r"root = 'C:\Users\x\AppData\Local\Packages\p\comfyui'")),
        ("root under roaming", with(r"root = 'C:\AI\runtimes\hideout\comfyui'", r"root = 'C:\Users\x\AppData\Roaming\comfyui'")),
        ("root on another valid folder", with(r"root = 'C:\AI\runtimes\hideout\comfyui'", r"root = 'C:\AI\runtimes'")),
        ("root on another drive", with(r"root = 'C:\AI\runtimes\hideout\comfyui'", r"root = 'D:\AI\runtimes\hideout\comfyui'")),
        ("models on another valid folder", with(r"image_models = 'C:\AI\image-models'", r"image_models = 'C:\Users\x\models'")),
        ("root relative", with(r"root = 'C:\AI\runtimes\hideout\comfyui'", r"root = 'runtimes\comfyui'")),
        ("root with ..", with(r"root = 'C:\AI\runtimes\hideout\comfyui'", r"root = 'C:\AI\..\Users\comfyui'")),
        ("root with a percent", with(r"root = 'C:\AI\runtimes\hideout\comfyui'", r"root = '%LOCALAPPDATA%\comfyui'")),
        ("models under packages", with(r"image_models = 'C:\AI\image-models'", r"image_models = 'D:\AppData\Local\Packages\m'")),
        ("address elsewhere", with("http://127.0.0.1:8189", "http://192.168.1.5:8189")),
        ("address not http", with("http://127.0.0.1:8189", "https://127.0.0.1:8189")),
        ("idle too small", with("generator_idle_s = 60", "generator_idle_s = 5")),
        ("job too long", with("job_max_s = 3600", "job_max_s = 999999")),
        ("short commit", with("commit = \"ca3c529cfa8ae81da014258fe34287a02d5279c1\"", "commit = \"ca3c529\"")),
        ("folder is not the commit's head", with("folder = \"ca3c529cfa8a\"", "folder = \"000000000000\"")),
        ("upper-case archive hash", with("a4ec16ad86118ad1609e93d421b0f23230193c57edeb16dfedb327db790c87f1", "A4EC16AD86118AD1609E93D421B0F23230193C57EDEB16DFEDB327DB790C87F1")),
        ("short archive hash", with("a4ec16ad86118ad1609e93d421b0f23230193c57edeb16dfedb327db790c87f1", "a4ec16ad")),
        ("archive of another commit", with("archive/ca3c529cfa8ae81da014258fe34287a02d5279c1.zip", "archive/main.zip")),
        ("archive on http", with("archive = \"https://github.com", "archive = \"http://github.com")),
        ("archive host not listed", with("archive_hosts = [\"github.com\", \"codeload.github.com\"]", "archive_hosts = [\"codeload.github.com\"]")),
        ("host with a port", with("archive_hosts = [\"github.com\"", "archive_hosts = [\"github.com:443\"")),
        ("host that is not a name", with("wheel_hosts = [\"pypi.org\"", "wheel_hosts = [\"pypi.org/x\"")),
        ("host with a star where none is allowed", with("wheel_hosts = [\"pypi.org\"", "wheel_hosts = [\"*.org\"")),
        ("host without a dot", with("wheel_hosts = [\"pypi.org\"", "wheel_hosts = [\"localhost\"")),
        ("torch index off the list", with("wheel_hosts = [\"pypi.org\", \"files.pythonhosted.org\", \"download.pytorch.org\"]", "wheel_hosts = [\"pypi.org\"]")),
        ("start file outside app", with("\"app/main.py\",", "\"../main.py\",")),
        ("a download revision of main", with("revision = \"4b53a35191437de05370da548e59aeabe2a5a09a\"", "revision = \"main\"")),
        ("a download hash not hex", with("e889202c41dafb67b10d67b97f0d8541508036a6090af23425a5c2615d03c47a", "e889202c41dafb67b10d67b97f0d8541508036a6090af23425a5c2615d03c47z")),
        ("a download with no size", with("bytes = 605254808", "bytes = 0")),
        ("a download in a folder that isn't a model folder", with("folder = \"loras\"", "folder = \"..\\\\x\"")),
        ("a download file that isn't the path's last part", with("file = \"minimax_h3_audio_vae_fp32.safetensors\"", "file = \"other.safetensors\"")),
        ("a download path that leaves the repo", with("path = \"vae/minimax_h3_audio_vae_fp32.safetensors\"", "path = \"../x/minimax_h3_audio_vae_fp32.safetensors\"")),
        ("a download host not allowed", with("download_hosts = [\"huggingface.co\", \"*.huggingface.co\", \"*.hf.co\"]", "download_hosts = [\"*.hf.co\"]")),
        ("the same id twice", with("id = \"minimax-h3-text-reader\"", "id = \"minimax-h3-video-model\"")),
    ];
    for (name, text) in cases {
        let e = Pin::parse(&text, LOCK_TXT).expect_err(name);
        println!("{name}: {e}");
        // refused for its own reason, not because the test broke the file's syntax
        assert!(
            !e.contains("TOML parse error") || e.contains("unknown field"),
            "{name}: {e}"
        );
    }
    assert!(bad("id = \"x\"").contains("comfyui.toml"));
}

#[test]
fn a_pin_may_point_its_copies_at_a_scratch_folder() {
    let p = Pin::shipped().unwrap().with_root(r"C:\scratch\root".into());
    assert_eq!(
        p.dir(),
        std::path::PathBuf::from(r"C:\scratch\root\ca3c529cfa8a")
    );
}

#[test]
fn hosts_match_by_name_or_one_star_label_prefix() {
    let allowed: Vec<String> = ["huggingface.co", "*.huggingface.co", "*.hf.co"]
        .map(String::from)
        .to_vec();
    assert!(host_allowed("huggingface.co", &allowed));
    assert!(host_allowed("cdn-lfs.huggingface.co", &allowed));
    assert!(host_allowed("us.aws.cdn.hf.co", &allowed));
    assert!(!host_allowed("hf.co", &allowed));
    assert!(!host_allowed("evilhf.co", &allowed));
    assert!(!host_allowed("huggingface.co.evil.example", &allowed));
    assert!(!host_allowed("xhuggingface.co", &allowed));
    assert!(https_host("u", "https://github.com/a/b.zip").is_ok());
    assert!(https_host("u", "https://github.com:443/a").is_err());
    assert!(https_host("u", "https://user@github.com/a").is_err());
    assert!(https_host("u", "https://github.com/a?x=1").is_err());
}

/// The install script's own list of hosts (code, so a changed pin file can't widen it), read from
/// its text: every address and host list in the pin must be inside it.
#[test]
fn every_host_in_the_pin_is_on_the_install_scripts_allow_list() {
    let script = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/comfyui-install.ps1"
    ))
    .unwrap();
    let line = script
        .lines()
        .find(|l| l.trim_start().starts_with("$HardAllow = @("))
        .expect("the script has a $HardAllow line");
    let allow: Vec<String> = line
        .split('\'')
        .skip(1)
        .step_by(2)
        .map(String::from)
        .collect();
    assert!(allow.len() >= 6, "{allow:?}");
    let pin = Pin::shipped().unwrap();
    for url in pin.urls() {
        let host = https_host("url", &url).unwrap();
        assert!(
            host_allowed(&host, &allow),
            "{host} is not on the script's list"
        );
    }
    for h in pin
        .archive_hosts
        .iter()
        .chain(&pin.wheel_hosts)
        .chain(&pin.download_hosts)
    {
        assert!(
            allow.contains(h),
            "{h} (a host the pin names) is not on the script's list"
        );
    }
}
