//! What one download is, as data, and where it may land (G4e; plan `g4-plan.md` section 3.1).
//!
//! A request is never built from the network: its name, address, size and checksum come from
//! the app's own data (G4's pin, G6's library). [`Request::validate`] refuses anything odd, and
//! the downloader checks it again before a byte is asked for.
//!
//! The destination is only ever under the app's own data folder: [`Destination`] is made from
//! the data folder the app already holds and a folder name that is in the request's data. A
//! user-typed path, a `..`, a drive or a `\\?\` form never reaches it.

use std::path::{Component, Path, PathBuf, Prefix};

use crate::route_comfy::pin::{Download, Pin};

/// The longest file name.
pub const FILE_MAX: usize = 200;
/// The most folders under the downloads folder.
pub const FOLDER_PARTS: usize = 3;
/// The most redirects one download follows.
pub const MAX_REDIRECTS: usize = 5;
/// The name of the downloads folder inside the app's data folder.
pub const FOLDER: &str = "downloads";

/// One file the app may fetch, and what it is checked against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// `[a-z0-9-]{1,48}`.
    pub id: String,
    /// The words the user sees (one line).
    pub title: String,
    /// The source's repository name (`owner/name`), kept in the record.
    pub repo: String,
    /// The pinned commit: 40 lowercase hex, never a branch name.
    pub revision: String,
    /// The exact file name: `[A-Za-z0-9._-]`, never taken from the server.
    pub file: String,
    /// The folder under the downloads folder, `/` between parts (`diffusion_models`).
    pub folder: String,
    /// The one address of the file: `https`, on one of `hosts`.
    pub url: String,
    /// Where the file and its redirects may be: a plain name or `*.` and a suffix.
    pub hosts: Vec<String>,
    /// The size from the pinned record. `None` is unknown, never 0.
    pub bytes: Option<u64>,
    /// The pinned checksum: 64 lowercase hex.
    pub sha256: String,
    /// One line of plain text, shown as written.
    pub licence: String,
}

/// Why a request or a destination is refused. Never shown as written: the card says
/// [`crate::download::words::UNUSABLE`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Invalid(pub &'static str);

impl Request {
    /// The request for a pinned file (G4's `[[download]]`), with the hosts the pin allows.
    pub fn from_pin(pin: &Pin, d: &Download) -> Request {
        Request {
            id: d.id.clone(),
            title: d.title.clone(),
            repo: d.repo.clone(),
            revision: d.revision.clone(),
            file: d.file.clone(),
            folder: d.folder.clone(),
            url: d.url(),
            hosts: pin.download_hosts.clone(),
            bytes: (d.bytes > 0).then_some(d.bytes),
            sha256: d.sha256.clone(),
            licence: d.licence.clone(),
        }
    }

    /// Whether every field is one the downloader may act on.
    pub fn validate(&self) -> Result<(), Invalid> {
        let id_ok = (1..=48).contains(&self.id.len())
            && self
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !id_ok {
            return Err(Invalid("id"));
        }
        if !file_name_ok(&self.file, FILE_MAX) {
            return Err(Invalid("file name"));
        }
        if !folder_ok(&self.folder) {
            return Err(Invalid("folder"));
        }
        if !one_line(&self.title, 80) || !one_line(&self.licence, 600) {
            return Err(Invalid("title or licence"));
        }
        if !hex_ok(&self.revision, 40) {
            return Err(Invalid("revision"));
        }
        if !hex_ok(&self.sha256, 64) {
            return Err(Invalid("checksum"));
        }
        if self.bytes == Some(0) {
            // Unknown is `None`; a zero is never a size.
            return Err(Invalid("size"));
        }
        if !plain_repo(&self.repo) {
            return Err(Invalid("repo"));
        }
        if self.hosts.is_empty() || !self.hosts.iter().all(|h| host_pattern_ok(h)) {
            return Err(Invalid("hosts"));
        }
        match https_host(&self.url) {
            Some(h) if host_allowed(&h, &self.hosts) => {}
            _ => return Err(Invalid("address")),
        }
        Ok(())
    }

    /// A digest of everything the user said yes to: id, checksum, address, host list, folder,
    /// file name, size and revision, each length-prefixed. An approval is bound to it, so a
    /// request edited after the press (another host, another folder, another name) is not covered.
    pub fn consent_key(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        let mut put = |s: &str| {
            h.update((s.len() as u64).to_le_bytes());
            h.update(s.as_bytes());
        };
        put("hideout-download-consent-1");
        for f in [
            &self.id,
            &self.sha256,
            &self.url,
            &self.folder,
            &self.file,
            &self.revision,
            &self.repo,
        ] {
            put(f);
        }
        let mut hosts = self.hosts.clone();
        hosts.sort();
        put(&hosts.len().to_string());
        for x in &hosts {
            put(x);
        }
        put(&self.bytes.map_or("unknown".into(), |b| b.to_string()));
        h.finalize().into()
    }

    /// The host the file is asked from first.
    pub fn host(&self) -> String {
        https_host(&self.url).unwrap_or_default()
    }
}

fn one_line(s: &str, max: usize) -> bool {
    !s.is_empty() && s.chars().count() <= max && s.chars().all(|c| !c.is_control())
}

fn hex_ok(v: &str, len: usize) -> bool {
    v.len() == len
        && v.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A file or folder name: letters, digits and `._-`, no leading dot, never made only of dots, no
/// trailing dot, and not one of Windows' device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1` to
/// `COM9`, `LPT1` to `LPT9`), with or without an extension, in any case.
pub fn plain_name(s: &str, max: usize) -> bool {
    (1..=max).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !s.starts_with('.')
        && !s.ends_with('.')
        && !s.contains("..")
        && !reserved(s)
}

/// Whether the part of `s` before its first dot is a Windows device name.
pub fn reserved(s: &str) -> bool {
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p)
                .is_some_and(|n| n.len() == 1 && matches!(n.as_bytes()[0], b'1'..=b'9'))
        })
}

/// A file name: a plain name that can never be another request's partial file or sidecar.
pub fn file_name_ok(s: &str, max: usize) -> bool {
    let l = s.to_ascii_lowercase();
    plain_name(s, max) && !l.ends_with(".part") && !l.ends_with(".part.json")
}

fn folder_ok(s: &str) -> bool {
    let parts: Vec<&str> = s.split('/').collect();
    (1..=FOLDER_PARTS).contains(&parts.len()) && parts.iter().all(|p| plain_name(p, 64))
}

fn plain_repo(s: &str) -> bool {
    let parts: Vec<&str> = s.split('/').collect();
    parts.len() == 2 && parts.iter().all(|p| plain_name(p, 96))
}

/// `*.name` (one or more labels under it, and `name` itself at least two labels) or a plain
/// name; lowercase, labels of `[a-z0-9-]`. Never an address: the last label is not all digits.
pub fn host_pattern_ok(p: &str) -> bool {
    match p.strip_prefix("*.") {
        Some(rest) => rest.split('.').count() >= 2 && host_name_ok(rest),
        None => host_name_ok(p),
    }
}

fn host_name_ok(h: &str) -> bool {
    (3..=253).contains(&h.len())
        && h.contains('.')
        && h.split('.').all(|l| {
            (1..=63).contains(&l.len())
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && !l.starts_with('-')
                && !l.ends_with('-')
                // No punycode: a host is named in plain ASCII.
                && !l.starts_with("xn--")
        })
        // An address (1.2.3.4, 0x7f.1, 2130706433) is not a name.
        && !h
            .rsplit('.')
            .next()
            .is_some_and(|last| last.bytes().all(|b| b.is_ascii_digit()))
}

/// The one parser of an `https` address, used by the allow-list and by the network code alike:
/// its host and the path with query that is asked for. `None` for anything odd: no `https`, a
/// fragment, a backslash, a space or control character, `%` or userinfo in the host, any port
/// but 443, an IP address, an IDN or punycode name. The host ends at the first `/` or `?`
/// (`https://a.example?@b.example/` is host `a.example`, path `/?@b.example/`).
pub fn https_parts(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://")?;
    if url
        .chars()
        .any(|c| c.is_control() || c == ' ' || c == '\\' || c == '#')
        || !url.is_ascii()
    {
        return None;
    }
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let host = authority.strip_suffix(":443").unwrap_or(authority);
    if host.contains(['@', ':', '%', '[', ']']) {
        return None;
    }
    let host = host.to_ascii_lowercase();
    if !host_name_ok(&host) {
        return None;
    }
    let tail = &rest[end..];
    let path = if tail.is_empty() {
        "/".to_string()
    } else if tail.starts_with('?') {
        format!("/{tail}")
    } else {
        tail.to_string()
    };
    Some((host, path))
}

/// The host of an `https` address ([`https_parts`]).
pub fn https_host(url: &str) -> Option<String> {
    https_parts(url).map(|p| p.0)
}

/// Whether `host` is one of `patterns`.
pub fn host_allowed(host: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|p| match p.strip_prefix("*.") {
        Some(suffix) => host.len() > suffix.len() + 1 && host.ends_with(&format!(".{suffix}")),
        None => host == p,
    })
}

/// Where downloads land: `<app data>\downloads\<folder>\<file>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    root: PathBuf,
}

impl Destination {
    /// The downloads folder of the app's data folder. The data folder must be a plain absolute
    /// path on a drive: no `..`, no short (8.3) name, no network or device prefix and no
    /// `\\?\` form (the repo's `odd_path` plus the verbatim forms it lets by).
    pub fn under(data_dir: &Path) -> Result<Destination, Invalid> {
        if !data_dir.is_absolute() || foxglove_plugin::hideout::odd_path(data_dir) {
            return Err(Invalid("data folder"));
        }
        let verbatim = data_dir
            .components()
            .any(|c| matches!(c, Component::Prefix(p) if !matches!(p.kind(), Prefix::Disk(_))));
        if verbatim || data_dir.to_string_lossy().contains("\\\\?\\") {
            return Err(Invalid("data folder"));
        }
        Ok(Destination {
            root: data_dir.join(FOLDER),
        })
    }

    /// A shared model folder that is not under the app's data (G4f: the pin's `image_models`, where
    /// Thicket's files already are): the files land at `<folder>\<model folder>\<file>`. The same
    /// plain-path rules as [`Destination::under`]; the caller confines the folder to the one the
    /// pin names, and a user-typed path never reaches it.
    pub fn at(folder: &Path) -> Result<Destination, Invalid> {
        // `under` judges the path; its `downloads` leaf is dropped again.
        let probe = Destination::under(folder)?;
        Ok(Destination {
            root: probe
                .root
                .parent()
                .map(Path::to_path_buf)
                .ok_or(Invalid("data folder"))?,
        })
    }

    /// The downloads folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder a request lands in. The request must be valid (a folder of plain names).
    pub fn dir_for(&self, r: &Request) -> Result<PathBuf, Invalid> {
        if !folder_ok(&r.folder) {
            return Err(Invalid("folder"));
        }
        let mut p = self.root.clone();
        for part in r.folder.split('/') {
            p.push(part);
        }
        Ok(p)
    }

    fn name<'a>(&self, r: &'a Request) -> Result<&'a str, Invalid> {
        if file_name_ok(&r.file, FILE_MAX) {
            Ok(&r.file)
        } else {
            Err(Invalid("file name"))
        }
    }

    /// The final file.
    pub fn file_for(&self, r: &Request) -> Result<PathBuf, Invalid> {
        if !file_name_ok(&r.file, FILE_MAX) {
            return Err(Invalid("file name"));
        }
        Ok(self.dir_for(r)?.join(&r.file))
    }

    /// `<file>.part`, in the same folder.
    pub fn part_for(&self, r: &Request) -> Result<PathBuf, Invalid> {
        Ok(self.dir_for(r)?.join(format!("{}.part", self.name(r)?)))
    }

    /// `<file>.part.json`, in the same folder.
    pub fn sidecar_for(&self, r: &Request) -> Result<PathBuf, Invalid> {
        Ok(self
            .dir_for(r)?
            .join(format!("{}.part.json", self.name(r)?)))
    }

    /// The finished downloads' record file.
    pub fn records(&self) -> PathBuf {
        self.root.join("records.json")
    }

    /// The drive letter the downloads are on, as `C:`.
    pub fn drive(&self) -> Option<String> {
        self.root.components().find_map(|c| match c {
            Component::Prefix(p) => match p.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                    Some(format!("{}:", char::from(d).to_ascii_uppercase()))
                }
                _ => None,
            },
            _ => None,
        })
    }
}
