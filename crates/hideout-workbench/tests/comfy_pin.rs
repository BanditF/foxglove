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
    assert_eq!(pin.downloads.len(), 10);
    let h3 = pin.video_model("minimax-h3").unwrap();
    assert_eq!(
        h3.total_bytes(&pin),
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

use hideout_workbench::route_comfy::pin::MAX_VIDEO_MODELS;

const H3_LINE: &str = "MiniMax H3 Community License: not open source. Its licence names territory limits; you confirmed you hold permission.";

#[test]
fn the_three_video_models_ship_with_their_ranks_and_files() {
    let pin = Pin::shipped().unwrap();
    let ids: Vec<(&str, u32, bool)> = pin
        .video_models
        .iter()
        .map(|m| (m.id.as_str(), m.rank, m.sound))
        .collect();
    assert_eq!(
        ids,
        [
            ("minimax-h3", 10, true),
            ("wan-2-1-small", 90, false),
            ("wan-2-2-5b", 91, false)
        ]
    );
    let h3 = pin.video_model("minimax-h3").unwrap();
    assert_eq!(h3.licence, H3_LINE);
    assert_eq!(h3.total_bytes(&pin), 42_030_035_159);
    let small = pin.video_model("wan-2-1-small").unwrap();
    assert_eq!(small.total_bytes(&pin), 9_828_025_775);
    assert_eq!(small.licence, "Apache-2.0: open source.");
    let big = pin.video_model("wan-2-2-5b").unwrap();
    assert_eq!(big.total_bytes(&pin), 18_144_966_705);
    // every model is downloadable only because every file is pinned (nothing invented)
    for m in &pin.video_models {
        assert!(m.download && m.mib == 0 && !m.mib_measured && m.estimate.is_empty());
        for d in m.download_files(&pin) {
            assert_eq!(d.sha256.len(), 64, "{}", d.id);
            assert!(d.bytes > 0 && !d.gated);
        }
    }
    // the five H3 downloads carry the one licence line; the Wan files say Apache-2.0
    for d in &pin.downloads {
        let want = if d.id.starts_with("minimax-h3") {
            H3_LINE
        } else {
            "Apache-2.0: open source."
        };
        assert_eq!(d.licence, want, "{}", d.id);
    }
    assert!(!PIN_TOML.contains("European Union"));
}

#[test]
fn the_wan_pins_are_the_values_from_the_facts_file() {
    let pin = Pin::shipped().unwrap();
    let want = [
        (
            "wan-2-1-t2v-1-3b-model",
            "Comfy-Org/Wan-2.1",
            "d6258323e18f14c60d37899da97ca555f3118259",
            "split_files/diffusion_models/wan2.1_t2v_1.3B_fp16.safetensors",
            2_838_303_560u64,
            "be531024cd9018cb5b48c40cfbb6a6191645b1c792eb8bf4f8c1c6e10f924dc5",
        ),
        (
            "wan-text-reader",
            "Comfy-Org/Wan-2.1",
            "d6258323e18f14c60d37899da97ca555f3118259",
            "split_files/text_encoders/umt5_xxl_fp8_e4m3fn_scaled.safetensors",
            6_735_906_897,
            "c3355d30191f1f066b26d93fba017ae9809dce6c627dda5f6a66eaa651204f68",
        ),
        (
            "wan-2-1-picture-decoder",
            "Comfy-Org/Wan-2.1",
            "d6258323e18f14c60d37899da97ca555f3118259",
            "split_files/vae/wan_2.1_vae.safetensors",
            253_815_318,
            "2fc39d31359a4b0a64f55876d8ff7fa8d780956ae2cb13463b0223e15148976b",
        ),
        (
            "wan-2-2-ti2v-5b-model",
            "Comfy-Org/Wan-2.2",
            "5df3a4a3ed0628002308022198249dbbbd045d09",
            "split_files/diffusion_models/wan2.2_ti2v_5B_fp16.safetensors",
            9_999_658_848,
            "456f901338bd9eadbded3828b819109a9b68e8a525ca5cf8d0049a69fcfeca1e",
        ),
        (
            "wan-2-2-picture-decoder",
            "Comfy-Org/Wan-2.2",
            "5df3a4a3ed0628002308022198249dbbbd045d09",
            "split_files/vae/wan2.2_vae.safetensors",
            1_409_400_960,
            "e40321bd36b9709991dae2530eb4ac303dd168276980d3e9bc4b6e2b75fed156",
        ),
    ];
    // the order of the downloads is the order of the questions: Q-D3..Q-D7 are H3's, Q-D8..Q-D12 these
    let order: Vec<&str> = pin.downloads.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(order.len(), 10);
    assert_eq!(&order[5], &"wan-2-1-t2v-1-3b-model");
    assert_eq!(&order[6], &"wan-text-reader");
    assert_eq!(&order[7], &"wan-2-1-picture-decoder");
    assert_eq!(&order[8], &"wan-2-2-ti2v-5b-model");
    assert_eq!(&order[9], &"wan-2-2-picture-decoder");
    for (id, repo, rev, path, bytes, sha) in want {
        let d = pin.downloads.iter().find(|d| d.id == id).expect(id);
        assert_eq!(
            (
                d.repo.as_str(),
                d.revision.as_str(),
                d.path.as_str(),
                d.bytes,
                d.sha256.as_str()
            ),
            (repo, rev, path, bytes, sha),
            "{id}"
        );
        assert!(d.url().ends_with(&format!("/{repo}/resolve/{rev}/{path}")));
    }
    // the text reader is shared: both Wan models list it, it counts in each model's own total
    let a = pin.video_model("wan-2-1-small").unwrap();
    let b = pin.video_model("wan-2-2-5b").unwrap();
    assert!(
        a.files.contains(&"wan-text-reader".to_string())
            && b.files.contains(&"wan-text-reader".to_string())
    );
    assert_eq!(b.total_bytes(&pin) - 6_735_906_897, 11_409_059_808);
}

fn model(id: &str, rank: u32, files: &str) -> String {
    format!(
        "[[video_model]]\nid = \"{id}\"\ntitle = \"T {id}\"\nrank = {rank}\nsound = false\ntemplate = \"t-{id}\"\ncomfy_template = \"c_{id}\"\nfiles = [{files}]\ndownload = true\nlicence = \"x\"\nmib = 0\nmib_measured = false\n"
    )
}

#[test]
fn two_downloads_of_one_place_on_disk_are_refused_whatever_their_case() {
    let at = PIN_TOML.find("id = \"wan-2-1-picture-decoder\"").unwrap();
    let start = PIN_TOML[..at].rfind("[[download]]").unwrap();
    let end = at + PIN_TOML[at..].find("[[download]]").unwrap();
    let block = &PIN_TOML[start..end];
    let again = |file: &str, folder: &str| {
        let copy = block
            .replace("id = \"wan-2-1-picture-decoder\"", "id = \"a-second-id\"")
            .replace("wan_2.1_vae.safetensors", file)
            .replace("folder = \"vae\"", &format!("folder = \"{folder}\""));
        assert!(copy.contains("a-second-id") && copy.contains(folder));
        format!("{PIN_TOML}\n{copy}")
    };
    for file in ["wan_2.1_vae.safetensors", "Wan_2.1_VAE.safetensors"] {
        let e = bad(&again(file, "vae"));
        assert_eq!(
            e,
            "comfyui.toml: download a-second-id is the same file as wan-2-1-picture-decoder"
        );
    }
    // The same name in another folder is another file.
    let r = Pin::parse(&again("wan_2.1_vae.safetensors", "loras"), LOCK_TXT);
    assert!(r.is_ok(), "{r:?}");
}

#[test]
fn each_bad_video_model_is_refused_for_its_own_reason() {
    let strip = || {
        // the shipped pin with its three entries removed
        let i = PIN_TOML
            .find(
                "
[[video_model]]",
            )
            .unwrap()
            + 1;
        PIN_TOML[..i].to_string()
    };
    let ok = model("m1", 5, "\"wan-text-reader\"");
    let r = Pin::parse(&format!("{}{ok}", strip()), LOCK_TXT);
    assert!(r.is_ok(), "{r:?}");
    let cases: Vec<(&str, String, &str)> = vec![
        ("zero entries", strip(), "no video model"),
        (
            "an unknown file id",
            format!("{}{}", strip(), model("m1", 5, "\"nope\"")),
            "not a download",
        ),
        (
            "a repeated file id",
            format!(
                "{}{}",
                strip(),
                model("m1", 5, "\"wan-text-reader\", \"wan-text-reader\"")
            ),
            "twice",
        ),
        (
            "an entry with zero files",
            format!("{}{}", strip(), model("m1", 5, "")),
            "files is 1 to 8",
        ),
        (
            "a duplicate id",
            format!(
                "{}{}{}",
                strip(),
                model("m1", 5, "\"wan-text-reader\""),
                model("m1", 6, "\"wan-text-reader\"")
            ),
            "odd or twice",
        ),
        (
            "a duplicate rank",
            format!(
                "{}{}{}",
                strip(),
                model("m1", 5, "\"wan-text-reader\""),
                model("m2", 5, "\"wan-text-reader\"")
            ),
            "rank",
        ),
        (
            "rank 0",
            format!("{}{}", strip(), model("m1", 0, "\"wan-text-reader\"")),
            "rank",
        ),
        (
            "rank 1001",
            format!("{}{}", strip(), model("m1", 1001, "\"wan-text-reader\"")),
            "rank",
        ),
        (
            "an id with a capital",
            format!("{}{}", strip(), model("M1", 5, "\"wan-text-reader\"")),
            "odd or twice",
        ),
        (
            "mib too small",
            format!(
                "{}{}",
                strip(),
                model("m1", 5, "\"wan-text-reader\"").replace("mib = 0", "mib = 100")
            ),
            "mib",
        ),
        (
            "measured with no mib",
            format!(
                "{}{}",
                strip(),
                model("m1", 5, "\"wan-text-reader\"")
                    .replace("mib_measured = false", "mib_measured = true")
            ),
            "measured",
        ),
        (
            "a licence that is empty",
            format!(
                "{}{}",
                strip(),
                model("m1", 5, "\"wan-text-reader\"").replace("licence = \"x\"", "licence = \"\"")
            ),
            "licence",
        ),
        (
            "a licence over 200 bytes",
            format!(
                "{}{}",
                strip(),
                model("m1", 5, "\"wan-text-reader\"").replace(
                    "licence = \"x\"",
                    &format!("licence = \"{}\"", "x".repeat(201))
                )
            ),
            "licence",
        ),
        (
            "an unknown key",
            format!(
                "{}{}",
                strip(),
                model("m1", 5, "\"wan-text-reader\"")
                    .replace("sound = false", "sound = false\nowner = \"x\"")
            ),
            "unknown field",
        ),
        (
            "a bad estimate row",
            format!(
                "{}{}estimate = [{{ size = \"big\", seconds = 5, cold_seconds = 9 }}]\n",
                strip(),
                model("m1", 5, "\"wan-text-reader\"")
            ),
            "estimate",
        ),
        (
            "an estimate of zero seconds",
            format!(
                "{}{}estimate = [{{ size = \"832x480x33x30\", seconds = 0, cold_seconds = 9 }}]\n",
                strip(),
                model("m1", 5, "\"wan-text-reader\"")
            ),
            "estimate",
        ),
        (
            "a banned word in a model title",
            format!(
                "{}{}",
                strip(),
                model("m1", 5, "\"wan-text-reader\"").replace("T m1", "A Hash model")
            ),
            "banned word",
        ),
        (
            "LM Studio in a model title, any case",
            format!(
                "{}{}",
                strip(),
                model("m1", 5, "\"wan-text-reader\"").replace("T m1", "Runs in lm STUDIO")
            ),
            "banned word",
        ),
        (
            "a newline in a model licence",
            format!(
                "{}{}",
                strip(),
                model("m1", 5, "\"wan-text-reader\"")
                    .replace("licence = \"x\"", "licence = \"x\\ny\"")
            ),
            "one line",
        ),
        (
            "a non-ASCII character in a model licence note",
            format!(
                "{}{}licence_note = \"caf\u{e9}\"\n",
                strip(),
                model("m1", 5, "\"wan-text-reader\"")
            ),
            "one line",
        ),
        (
            "two models sharing a template",
            format!(
                "{}{}{}",
                strip(),
                model("m1", 5, "\"wan-text-reader\""),
                model("m2", 6, "\"wan-text-reader\"").replace("t-m2", "t-m1")
            ),
            "template",
        ),
        (
            "a non-ASCII download title",
            with(
                "title = \"Wan text reader\"",
                "title = \"Wan text reader \u{e9}\"",
            ),
            "one line",
        ),
        (
            "a non-ASCII download licence",
            with(
                "licence = \"Apache-2.0: open source.\"",
                "licence = \"Apache-2.0: open source. \u{e9}\"",
            ),
            "one line",
        ),
        (
            "a download marked gated",
            with(
                "revision = \"d6258323e18f14c60d37899da97ca555f3118259\"",
                "gated = true\nrevision = \"d6258323e18f14c60d37899da97ca555f3118259\"",
            ),
            "sign-in",
        ),
    ];
    for (name, text, reason) in cases {
        let e = Pin::parse(&text, LOCK_TXT).expect_err(name);
        println!("{name}: {e}");
        assert!(e.contains(reason), "{name}: {e}");
    }
    // more than the most entries
    let mut many = strip();
    for n in 0..=MAX_VIDEO_MODELS {
        many.push_str(&model(
            &format!("m{n}"),
            100 + n as u32,
            "\"wan-text-reader\"",
        ));
    }
    assert!(Pin::parse(&many, LOCK_TXT)
        .unwrap_err()
        .contains("too many video models"));
    // a shipped entry with a sound flag that is not a bool
    assert!(Pin::parse(&with("sound = true", "sound = \"yes\""), LOCK_TXT).is_err());
}

#[test]
fn a_shared_file_counts_once_in_a_pc_total_and_in_each_models_own() {
    let pin = Pin::shipped().unwrap();
    let a = pin.video_model("wan-2-1-small").unwrap();
    let b = pin.video_model("wan-2-2-5b").unwrap();
    let each = a.total_bytes(&pin) + b.total_bytes(&pin);
    let union: u64 = pin
        .downloads
        .iter()
        .filter(|d| a.files.contains(&d.id) || b.files.contains(&d.id))
        .map(|d| d.bytes)
        .sum();
    assert_eq!(each - union, 6_735_906_897);
}

#[test]
fn the_default_model_is_the_lowest_rank_among_those_on_this_pc() {
    let pin = Pin::shipped().unwrap();
    let ids = |on: &dyn Fn(&str) -> bool| {
        pin.default_video_model(&|d| on(&d.id))
            .map(|m| m.id.clone())
    };
    // nothing on this PC: the lowest rank overall, so the form names what to get
    assert_eq!(ids(&|_| false).as_deref(), Some("minimax-h3"));
    // only the placeholder's files: the placeholder
    let small = pin.video_model("wan-2-1-small").unwrap().files.clone();
    assert_eq!(
        ids(&|f| small.iter().any(|s| s == f)).as_deref(),
        Some("wan-2-1-small")
    );
    // only part of H3 and all of the small: still the small
    let part_h3 = |f: &str| f == "minimax-h3-video-model" || small.iter().any(|s| s == f);
    assert_eq!(ids(&part_h3).as_deref(), Some("wan-2-1-small"));
    // both: the lowest rank
    assert_eq!(ids(&|_| true).as_deref(), Some("minimax-h3"));
    // only the 5B's files (it shares the reader with the small one): the 5B
    let big = pin.video_model("wan-2-2-5b").unwrap().files.clone();
    assert_eq!(
        ids(&|f| big.iter().any(|s| s == f)).as_deref(),
        Some("wan-2-2-5b")
    );
    // the rule is data: ranks swapped in the file, the answer swaps
    let swapped = with("rank = 10", "rank = 95");
    let p2 = Pin::parse(&swapped, LOCK_TXT).unwrap();
    assert_eq!(
        p2.default_video_model(&|_| true).unwrap().id,
        "wan-2-1-small"
    );
    assert!(pin.video_model("nope").is_none());
}

#[test]
fn every_licence_line_is_there_and_banned_words_are_whole_words() {
    let pin = Pin::shipped().unwrap();
    for d in &pin.downloads {
        assert!(!d.licence.trim().is_empty(), "{} has no licence line", d.id);
    }
    for m in &pin.video_models {
        assert!(!m.licence.trim().is_empty(), "{} has no licence line", m.id);
    }
    // a word that merely contains a banned one is fine
    let ok = model("m1", 5, "\"wan-text-reader\"").replace("T m1", "Hashimoto Tokens");
    let i = PIN_TOML.find("\n[[video_model]]").unwrap() + 1;
    assert!(Pin::parse(&format!("{}{ok}", &PIN_TOML[..i]), LOCK_TXT).is_ok());
}

#[test]
fn no_user_words_of_a_model_carry_the_internal_note_or_old_territory_text() {
    let pin = Pin::shipped().unwrap();
    for m in &pin.video_models {
        assert!(!m.licence.contains("hold permission") || m.licence == H3_LINE);
        if !m.licence_note.is_empty() {
            assert!(!m.licence.contains(&m.licence_note));
            assert!(!m.title.contains(&m.licence_note));
        }
    }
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
