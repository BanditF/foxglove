//! The pin of the picture and video maker (G4a): `runtimes/comfyui.toml` and its lock, as data.
//!
//! What must hold:
//! - The file is read strictly. An unknown key, a hash that is not lowercase hex of the right length,
//!   a commit that is not 40 hex or a folder that is not its first 12, a root or model folder that is
//!   not an absolute path or is under AppData (the hub refuses programs there), an address that is
//!   not this PC, a host that is not a plain DNS name, a URL that is not `https` on a listed host,
//!   or a number out of range refuses the whole file: nothing is half-used.
//! - Every file the pin may fetch is named with its exact bytes, SHA-256 and revision: no `main`,
//!   no hash read from the server at download time, no name taken from the network.
//! - The lock is Thicket's, byte for byte below one comment line; every requirement in it carries a
//!   hash and nothing in it can add an index, a URL or a path.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::route_local::http::loopback;

/// The most model files one pin may list.
pub const MAX_DOWNLOADS: usize = 32;
/// The most video models one pin may list.
pub const MAX_VIDEO_MODELS: usize = 8;

/// The pin, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    pub id: String,
    pub kinds: Vec<String>,
    pub service: String,
    pub address: String,
    /// Where the pinned copies live (`<root>\<folder>\`).
    pub root: PathBuf,
    /// The shared model folder (`<image_models>\<folder>\<file>`).
    pub image_models: PathBuf,
    pub generator_idle_s: u64,
    pub free_after_job: bool,
    pub job_max_s: u64,
    pub quiet_s: u64,
    pub commit: String,
    pub folder: String,
    pub version: String,
    pub archive: String,
    pub archive_file: String,
    pub archive_sha256: String,
    /// 0 = not known yet.
    pub archive_bytes: u64,
    pub archive_hosts: Vec<String>,
    pub lock: String,
    pub lock_sha256: String,
    pub wheel_hosts: Vec<String>,
    pub torch_index: String,
    pub python: String,
    pub licence: String,
    pub python_found: String,
    pub uv_built_with: String,
    pub uv_min: String,
    pub runtime_dirs: Vec<String>,
    pub start_files: Vec<String>,
    pub model_folders: Vec<String>,
    pub download_hosts: Vec<String>,
    pub downloads: Vec<Download>,
    /// The video models the video lane can use (at least one), by `rank`.
    pub video_models: Vec<VideoModel>,
}

/// One model file the pin may fetch, with what it is checked against.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Download {
    pub id: String,
    pub title: String,
    pub repo: String,
    pub revision: String,
    pub path: String,
    pub file: String,
    pub folder: String,
    pub bytes: u64,
    pub sha256: String,
    pub licence: String,
    /// The words the install question uses for the file; empty = the title.
    #[serde(default)]
    pub ask: String,
    /// An optional last sentence of the install question.
    #[serde(default)]
    pub note: String,
    /// A file that wants a sign-in. Refused in this version.
    #[serde(default)]
    pub gated: bool,
}

/// One row of a video model's time table (measured on this PC; empty until then).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Estimate {
    /// `WIDTHxHEIGHTxFRAMESxSTEPS`.
    pub size: String,
    pub seconds: u64,
    pub cold_seconds: u64,
}

/// One video model the lane can use: data only, nothing in code names one. See
/// `review\workbench\video-model-swap.md` section 2.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoModel {
    pub id: String,
    pub title: String,
    /// Unique, 1 to 1000; lower is preferred when nothing is picked.
    pub rank: u32,
    pub sound: bool,
    /// The shipped template data's id (a later slice reads it).
    pub template: String,
    /// Provenance only: the package template the graph was derived from.
    pub comfy_template: String,
    /// `[[download]]` ids; all are needed for the model to count as on this PC.
    pub files: Vec<String>,
    /// Whether Download... may be offered for it.
    pub download: bool,
    /// The one line shown with the model.
    pub licence: String,
    /// Never shown.
    #[serde(default)]
    pub licence_note: String,
    /// Card memory at the measured peak in MiB; 0 = unknown.
    pub mib: u64,
    pub mib_measured: bool,
    #[serde(default)]
    pub estimate: Vec<Estimate>,
}

impl VideoModel {
    /// The bytes of this model's own files (a file shared with another model counts here too).
    pub fn total_bytes(&self, pin: &Pin) -> u64 {
        pin.downloads
            .iter()
            .filter(|d| self.files.contains(&d.id))
            .map(|d| d.bytes)
            .sum()
    }

    /// The files of this model, in the order the entry lists them.
    pub fn download_files<'a>(&self, pin: &'a Pin) -> Vec<&'a Download> {
        self.files
            .iter()
            .filter_map(|id| pin.downloads.iter().find(|d| &d.id == id))
            .collect()
    }
}

impl Download {
    /// The one address of this file: Hugging Face, this repo, this revision, this path.
    pub fn url(&self) -> String {
        format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            self.repo, self.revision, self.path
        )
    }
}

impl Pin {
    /// The pin the app ships, with the lock it ships.
    pub fn shipped() -> Result<Pin, String> {
        Pin::parse(super::PIN_TOML, super::LOCK_TXT)
    }

    /// The same pin with its copies under `root` (a test's scratch folder).
    pub fn with_root(mut self, root: PathBuf) -> Pin {
        self.root = root;
        self
    }

    /// `<root>\<folder>`: where this pin's copy is.
    pub fn dir(&self) -> PathBuf {
        self.root.join(&self.folder)
    }

    /// Every address the pin may fetch from: the archive, the torch index and each model file.
    pub fn urls(&self) -> Vec<String> {
        let mut v = vec![self.archive.clone(), self.torch_index.clone()];
        v.extend(self.downloads.iter().map(Download::url));
        v
    }

    /// The video model with this id.
    pub fn video_model(&self, id: &str) -> Option<&VideoModel> {
        self.video_models.iter().find(|m| m.id == id)
    }

    /// The model used when nothing is picked: the lowest `rank` among those whose files are all on
    /// this PC (`on_pc` says so for one file); when none is, the lowest rank overall, so the form
    /// can name what to get. A pure function, shared by the UI and the tests.
    pub fn default_video_model(&self, on_pc: &dyn Fn(&Download) -> bool) -> Option<&VideoModel> {
        let all_here = |m: &&VideoModel| m.download_files(self).iter().all(|d| on_pc(d));
        self.video_models
            .iter()
            .filter(all_here)
            .min_by_key(|m| m.rank)
            .or_else(|| self.video_models.iter().min_by_key(|m| m.rank))
    }

    /// Reads and checks the pin and its lock.
    pub fn parse(toml_text: &str, lock_text: &str) -> Result<Pin, String> {
        let raw: Raw = toml::from_str(toml_text).map_err(|e| format!("comfyui.toml: {e}"))?;
        let pin = raw.check()?;
        let lock = Lock::parse(lock_text)?;
        if lock.body_sha256 != pin.lock_sha256 {
            return Err("comfyui.toml: lock_sha256 is not the lock's hash".into());
        }
        Ok(pin)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    id: String,
    kinds: Vec<String>,
    service: String,
    address: String,
    root: String,
    image_models: String,
    generator_idle_s: u64,
    free_after_job: bool,
    job_max_s: u64,
    quiet_s: u64,
    pin: RawPin,
    install: RawInstall,
    download_hosts: Vec<String>,
    #[serde(default)]
    download: Vec<Download>,
    #[serde(default)]
    video_model: Vec<VideoModel>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPin {
    commit: String,
    folder: String,
    version: String,
    archive: String,
    archive_file: String,
    archive_sha256: String,
    archive_bytes: u64,
    archive_hosts: Vec<String>,
    lock: String,
    lock_sha256: String,
    wheel_hosts: Vec<String>,
    torch_index: String,
    python: String,
    licence: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawInstall {
    python_found: String,
    uv_built_with: String,
    uv_min: String,
    runtime_dirs: Vec<String>,
    start_files: Vec<String>,
    model_folders: Vec<String>,
}

impl Raw {
    fn check(self) -> Result<Pin, String> {
        let p = self.pin;
        let i = self.install;
        if !plain_name(&self.id, 32) || !plain_name(&self.service, 32) {
            return Err("comfyui.toml: id and service are plain names".into());
        }
        if self.id != "comfyui" {
            return Err("comfyui.toml: id is comfyui".into());
        }
        if self.kinds.is_empty() || self.kinds.iter().any(|k| k != "image" && k != "video") {
            return Err("comfyui.toml: kinds are image and video".into());
        }
        if loopback(&self.address).is_none() {
            return Err("comfyui.toml: address is not this PC".into());
        }
        dir_path("root", &self.root)?;
        dir_path("image_models", &self.image_models)?;
        // The data can't move the install: the script deletes and unpacks under `root`.
        if !self.root.eq_ignore_ascii_case(ROOT) {
            return Err(format!("comfyui.toml: root is not {ROOT}"));
        }
        if !self.image_models.eq_ignore_ascii_case(MODELS) {
            return Err(format!("comfyui.toml: image_models is not {MODELS}"));
        }
        range("generator_idle_s", self.generator_idle_s, 10, 3600)?;
        range("job_max_s", self.job_max_s, 60, 86_400)?;
        range("quiet_s", self.quiet_s, 30, 3600)?;
        hex("commit", &p.commit, 40)?;
        if p.folder != p.commit[..12] {
            return Err("comfyui.toml: folder is not the first 12 of commit".into());
        }
        if p.version.is_empty() || !p.version.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            return Err("comfyui.toml: version".into());
        }
        hex("archive_sha256", &p.archive_sha256, 64)?;
        hex("lock_sha256", &p.lock_sha256, 64)?;
        hosts("archive_hosts", &p.archive_hosts, false)?;
        hosts("wheel_hosts", &p.wheel_hosts, false)?;
        hosts("download_hosts", &self.download_hosts, true)?;
        let want = format!("{}.zip", p.commit);
        if p.archive_file != want || !p.archive.ends_with(&format!("/{want}")) {
            return Err("comfyui.toml: archive is not this commit's zip".into());
        }
        let ahost = https_host("archive", &p.archive)?;
        if !p.archive_hosts.contains(&ahost) {
            return Err("comfyui.toml: archive host is not in archive_hosts".into());
        }
        let thost = https_host("torch_index", &p.torch_index)?;
        if !p.wheel_hosts.contains(&thost) {
            return Err("comfyui.toml: torch_index host is not in wheel_hosts".into());
        }
        if p.lock != "comfyui-lock.txt" {
            return Err("comfyui.toml: lock is comfyui-lock.txt".into());
        }
        if p.python != "3.12" || p.licence.is_empty() {
            return Err("comfyui.toml: python or licence".into());
        }
        for (name, v) in [
            ("python_found", &i.python_found),
            ("uv_built_with", &i.uv_built_with),
            ("uv_min", &i.uv_min),
        ] {
            if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
                return Err(format!("comfyui.toml: {name}"));
            }
        }
        if i.runtime_dirs.is_empty() || i.runtime_dirs.iter().any(|d| !plain_part(d)) {
            return Err("comfyui.toml: runtime_dirs".into());
        }
        if i.start_files.is_empty() || i.start_files.len() > 16 {
            return Err("comfyui.toml: start_files".into());
        }
        for f in &i.start_files {
            if !rel_path(f) || !f.starts_with("app/") {
                return Err(format!("comfyui.toml: start file {f}"));
            }
        }
        if i.model_folders.is_empty() || i.model_folders.iter().any(|d| !plain_part(d)) {
            return Err("comfyui.toml: model_folders".into());
        }
        if self.download.len() > MAX_DOWNLOADS {
            return Err("comfyui.toml: too many downloads".into());
        }
        let mut ids = BTreeSet::new();
        // Two ids must not name one file on disk, where the case of a name makes no difference:
        // what is shared between models is told by id.
        let mut places = BTreeMap::new();
        for d in &self.download {
            if !ids.insert(d.id.clone()) {
                return Err(format!("comfyui.toml: download {} twice", d.id));
            }
            check_download(d, &i.model_folders, &self.download_hosts)?;
            let place = format!("{}/{}", d.folder, d.file).to_ascii_lowercase();
            if let Some(other) = places.insert(place, &d.id) {
                return Err(format!(
                    "comfyui.toml: download {} is the same file as {other}",
                    d.id
                ));
            }
        }
        check_video_models(&self.video_model, &self.download)?;
        Ok(Pin {
            id: self.id,
            kinds: self.kinds,
            service: self.service,
            address: self.address,
            root: PathBuf::from(self.root),
            image_models: PathBuf::from(self.image_models),
            generator_idle_s: self.generator_idle_s,
            free_after_job: self.free_after_job,
            job_max_s: self.job_max_s,
            quiet_s: self.quiet_s,
            commit: p.commit,
            folder: p.folder,
            version: p.version,
            archive: p.archive,
            archive_file: p.archive_file,
            archive_sha256: p.archive_sha256,
            archive_bytes: p.archive_bytes,
            archive_hosts: p.archive_hosts,
            lock: p.lock,
            lock_sha256: p.lock_sha256,
            wheel_hosts: p.wheel_hosts,
            torch_index: p.torch_index,
            python: p.python,
            licence: p.licence,
            python_found: i.python_found,
            uv_built_with: i.uv_built_with,
            uv_min: i.uv_min,
            runtime_dirs: i.runtime_dirs,
            start_files: i.start_files,
            model_folders: i.model_folders,
            download_hosts: self.download_hosts,
            downloads: self.download,
            video_models: self.video_model,
        })
    }
}

/// One line of printable ASCII: no newline, tab, other control character or non-ASCII.
fn one_line(s: &str) -> bool {
    s.bytes().all(|b| (0x20..0x7f).contains(&b))
}

/// Words a person-facing title never carries (whole word, any case).
const BANNED_WORDS: [&str; 10] = [
    "module", "plugin", "hash", "grant", "provider", "runner", "vendor", "token", "sdk", "acp",
];

fn has_banned_word(s: &str) -> bool {
    let low = s.to_ascii_lowercase();
    let words: Vec<&str> = low
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    words.iter().any(|w| BANNED_WORDS.contains(w))
        || words.windows(2).any(|w| w == ["lm", "studio"])
        || words.contains(&"vram")
}

fn check_video_models(models: &[VideoModel], downloads: &[Download]) -> Result<(), String> {
    if models.is_empty() {
        return Err("comfyui.toml: no video model".into());
    }
    if models.len() > MAX_VIDEO_MODELS {
        return Err("comfyui.toml: too many video models".into());
    }
    let mut ids = BTreeSet::new();
    let mut ranks = BTreeSet::new();
    let mut templates = BTreeSet::new();
    for m in models {
        let at = |what: &str| format!("comfyui.toml: video model {} {what}", m.id);
        let id_ok = plain_name(&m.id, 40);
        if !id_ok || !ids.insert(m.id.clone()) {
            return Err(format!(
                "comfyui.toml: video model id {} is odd or twice",
                m.id
            ));
        }
        if !(1..=40).contains(&m.title.len()) || m.title.trim() != m.title {
            return Err(at("title is 1 to 40 bytes"));
        }
        if !one_line(&m.title) || has_banned_word(&m.title) {
            return Err(at("title is one line of plain text with no banned word"));
        }
        if !(1..=1000).contains(&m.rank) || !ranks.insert(m.rank) {
            return Err(at("rank is not unique 1 to 1000"));
        }
        if !templates.insert(m.template.clone()) {
            return Err(at("template is used by another model"));
        }
        if !plain_name(&m.template, 48) || !(1..=64).contains(&m.comfy_template.len()) {
            return Err(at("template"));
        }
        if !m
            .comfy_template
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(at("comfy_template"));
        }
        if !(1..=200).contains(&m.licence.len()) || m.licence_note.len() > 400 {
            return Err(at("licence is 1 to 200 bytes"));
        }
        if !one_line(&m.licence) || !one_line(&m.licence_note) {
            return Err(at("licence or licence_note is not one line of plain text"));
        }
        if m.files.is_empty() || m.files.len() > 8 {
            return Err(at("files is 1 to 8 ids"));
        }
        let mut seen = BTreeSet::new();
        for f in &m.files {
            if !seen.insert(f) {
                return Err(at(&format!("lists {f} twice")));
            }
            let Some(d) = downloads.iter().find(|d| &d.id == f) else {
                return Err(at(&format!("names {f}, which is not a download")));
            };
            // a pinned file always has both; stated here so the rule survives a looser Download
            if m.download && (d.bytes == 0 || d.sha256.len() != 64) {
                return Err(at(&format!("is downloadable but {f} has no size or hash")));
            }
        }
        if m.mib != 0 && !(1024..=262_144).contains(&m.mib) {
            return Err(at("mib is 0 or 1024 to 262144"));
        }
        if m.mib == 0 && m.mib_measured {
            return Err(at("is measured with no mib"));
        }
        for e in &m.estimate {
            let parts: Vec<&str> = e.size.split('x').collect();
            let ok = parts.len() == 4
                && parts.iter().all(|p| {
                    !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit())
                });
            if !ok || e.seconds == 0 {
                return Err(at("estimate row"));
            }
        }
    }
    Ok(())
}

fn check_download(d: &Download, folders: &[String], hosts: &[String]) -> Result<(), String> {
    let id_ok = (1..=48).contains(&d.id.len())
        && d.id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !id_ok {
        return Err(format!("comfyui.toml: download id {}", d.id));
    }
    let name = |s: &str| {
        (1..=200).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            && !s.starts_with('.')
    };
    if !name(&d.file) || !d.file.ends_with(".safetensors") {
        return Err(format!("comfyui.toml: download {} file name", d.id));
    }
    if d.path.rsplit('/').next() != Some(d.file.as_str()) || !rel_path(&d.path) {
        return Err(format!("comfyui.toml: download {} path", d.id));
    }
    let repo_ok = d.repo.split('/').count() == 2 && d.repo.split('/').all(name);
    if !repo_ok {
        return Err(format!("comfyui.toml: download {} repo", d.id));
    }
    hex("download revision", &d.revision, 40)?;
    hex("download sha256", &d.sha256, 64)?;
    if d.bytes == 0 {
        return Err(format!("comfyui.toml: download {} has no size", d.id));
    }
    if !folders.contains(&d.folder) {
        return Err(format!("comfyui.toml: download {} folder", d.id));
    }
    if d.gated {
        return Err(format!(
            "comfyui.toml: download {} wants a sign-in, which is not supported",
            d.id
        ));
    }
    if d.ask.len() > 120 || d.note.len() > 120 || !one_line(&d.ask) || !one_line(&d.note) {
        return Err(format!("comfyui.toml: download {} ask or note", d.id));
    }
    if d.title.is_empty() || d.title.len() > 80 || d.licence.is_empty() || d.licence.len() > 600 {
        return Err(format!("comfyui.toml: download {} title or licence", d.id));
    }
    if !one_line(&d.title) || !one_line(&d.licence) {
        return Err(format!(
            "comfyui.toml: download {} title or licence is not one line of plain text",
            d.id
        ));
    }
    let host = https_host("download", &d.url())?;
    if !hosts.contains(&host) {
        return Err(format!("comfyui.toml: download {} host", d.id));
    }
    Ok(())
}

fn range(name: &str, v: u64, lo: u64, hi: u64) -> Result<(), String> {
    if (lo..=hi).contains(&v) {
        Ok(())
    } else {
        Err(format!("comfyui.toml: {name} is not {lo} to {hi}"))
    }
}

fn hex(name: &str, v: &str, len: usize) -> Result<(), String> {
    if v.len() == len
        && v.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        Ok(())
    } else {
        Err(format!("comfyui.toml: {name} is not {len} lowercase hex"))
    }
}

fn plain_name(s: &str, max: usize) -> bool {
    (1..=max).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// One folder or file name: letters, digits and `._-`, no leading dot except a few known ones.
fn plain_part(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && s != "."
        && s != ".."
}

/// A path inside the pin's folder, written with `/`: no drive, no leading slash, no `..`, no odd bytes.
pub fn rel_path(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 260
        && !s.starts_with('/')
        && !s.ends_with('/')
        && s.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.contains(['\\', ':', '"', '<', '>', '|', '?', '*', '\0'])
                && !part.ends_with(['.', ' '])
                && !part.bytes().any(|b| b < 0x20)
        })
}

/// The one folder Hideout's own copy lives in, and the shared model folder (the script holds the same two).
pub const ROOT: &str = r"C:\AI\runtimes\hideout\comfyui";
pub const MODELS: &str = r"C:\AI\image-models";

/// An absolute Windows folder, with `\`, that is not under AppData (the hub refuses programs there,
/// and the app's data and packaged apps' private copies live there).
fn dir_path(name: &str, s: &str) -> Result<(), String> {
    let b = s.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    let low = s.to_ascii_lowercase();
    let bad = !drive
        || s.len() > 240
        || s.contains(['/', '%', '"', '<', '>', '|', '?', '*'])
        || s.bytes().any(|c| c < 0x20)
        || s.split('\\').skip(1).any(|p| p == ".." || p == ".")
        || low.contains("\\\\")
        || low.contains("\\appdata\\")
        || low.ends_with("\\appdata");
    if bad {
        Err(format!(
            "comfyui.toml: {name} is not an absolute folder outside AppData"
        ))
    } else {
        Ok(())
    }
}

/// A plain DNS name (lowercase letters, digits, `-`, dots), or `*.name` when `star` allows it.
fn host_ok(h: &str, star: bool) -> bool {
    let rest = match h.strip_prefix("*.") {
        Some(r) if star => r,
        Some(_) => return false,
        None => h,
    };
    rest.len() <= 253
        && rest.contains('.')
        && rest.split('.').all(|l| {
            (1..=63).contains(&l.len())
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

fn hosts(name: &str, v: &[String], star: bool) -> Result<(), String> {
    if v.is_empty() || v.len() > 8 || v.iter().any(|h| !host_ok(h, star)) {
        return Err(format!("comfyui.toml: {name} are plain DNS names"));
    }
    Ok(())
}

/// The host of an `https` address with no user, port, query or fragment, or an error.
pub fn https_host(name: &str, url: &str) -> Result<String, String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| format!("comfyui.toml: {name} is not https"))?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let odd = path.contains(['?', '#', '\\', ' ', '@']) || path.contains("..");
    if odd || !host_ok(host, false) || url.bytes().any(|b| b <= 0x20 || b >= 0x7f) {
        return Err(format!("comfyui.toml: {name} is not a plain https address"));
    }
    Ok(host.to_string())
}

/// Whether `host` is named by one of `allowed` (`*.x.y` = one or more labels under `x.y`).
pub fn host_allowed(host: &str, allowed: &[String]) -> bool {
    allowed.iter().any(|a| match a.strip_prefix("*.") {
        Some(suffix) => host
            .strip_suffix(suffix)
            .is_some_and(|p| p.ends_with('.') && p.len() > 1),
        None => a == host,
    })
}

/// One locked Python part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub version: String,
    pub hashes: usize,
}

/// The lock, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lock {
    pub parts: Vec<Part>,
    /// SHA-256 of everything after the first line, with line ends as `\n`.
    pub body_sha256: String,
}

impl Lock {
    /// Reads the lock: a first comment line (where it came from), then Thicket's file. Every
    /// requirement is `name==version` with at least one `--hash=sha256:<64 hex>`; a comment, a blank
    /// line or a continuation of those is all that else may be in it: no option, index, URL or path.
    pub fn parse(text: &str) -> Result<Lock, String> {
        let text = text.replace("\r\n", "\n");
        // a CRLF checkout reads as LF; a carriage return left over (`\r\r\n`, a lone `\r`) is a
        // file that was converted twice or tampered with, and would change the body's hash
        if text.contains('\r') {
            return Err("lock: a stray carriage return (line ends must be LF or CRLF)".into());
        }
        let (first, body) = text
            .split_once('\n')
            .ok_or_else(|| "lock: empty".to_string())?;
        if !first.starts_with("# ") {
            return Err("lock: the first line is a comment naming its source".into());
        }
        let mut parts: Vec<Part> = Vec::new();
        for (n, line) in body.lines().enumerate() {
            let at = n + 2;
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            let t = t.strip_suffix('\\').map_or(t, str::trim_end);
            if let Some(h) = t.strip_prefix("--hash=sha256:") {
                if h.len() != 64
                    || !h
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    return Err(format!("lock: line {at}: a hash that is not 64 hex"));
                }
                parts
                    .last_mut()
                    .ok_or_else(|| format!("lock: line {at}: a hash before any part"))?
                    .hashes += 1;
                continue;
            }
            let (name, version) = t
                .split_once("==")
                .ok_or_else(|| format!("lock: line {at}: not a pinned part"))?;
            let name_ok = !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
            let version_ok = !version.is_empty()
                && version.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'!' | b'_' | b'-')
                });
            if !name_ok || !version_ok {
                return Err(format!("lock: line {at}: not a plain name==version"));
            }
            parts.push(Part {
                name: name.to_string(),
                version: version.to_string(),
                hashes: 0,
            });
        }
        if parts.is_empty() {
            return Err("lock: no parts".into());
        }
        if let Some(p) = parts.iter().find(|p| p.hashes == 0) {
            return Err(format!("lock: {} has no hash", p.name));
        }
        let mut h = Sha256::new();
        h.update(body.as_bytes());
        Ok(Lock {
            parts,
            body_sha256: h
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
        })
    }
}
