//! Project search (C5; plan in `review\workbench\c5-plan.md`): the app gives the engine a tool
//! that searches the conversation's folder by meaning, and tells it when to pause.
//!
//! The tool is `thicket search-mcp`, a program the engine starts over stdio (one per
//! conversation, in the engine's own job, so it ends with the engine). It keeps the folder's
//! index itself, in `<data>\search\index\<key>\`, on this PC and on the CPU only. What this app
//! does:
//! - [`Search::server_for`] / [`SearchSetup::server_for`]: the `mcpServers` entry for a conversation's folder, or `None`
//!   when search is off (everywhere, or for that folder) or the program isn't installed. Nothing
//!   is said then: search is simply not offered.
//! - [`SearchSetup::write_pause`]: `<data>\search\pause.json`, `{"paused":true,"why":"gaming"}`
//!   (or `"reserved"`), written atomically whenever Gaming mode or the GPU reservation changes.
//!   The tool watches that file and pauses between two groups of work, then resumes when it says
//!   `{"paused":false,"why":""}`. Nothing polls: the app writes on the hub's fact changes, the
//!   tool wakes on the file event.
//!
//! Settings, in `<data>\workbench.toml`, read at each engine start ([`Search`]); the Workbench
//! page's "Long conversations" section (C4a) writes them:
//!
//! ```toml
//! project_search = true               # let the app search project files at all
//! project_search_off = ['C:\Games']   # folders where it is off
//! search_max_files = 20000            # the cap: more files than this and search is off for the folder
//! search_max_text_mb = 200            # the cap on the text, in MB (at most 2048)
//! search_run_limit_s = 900            # the longest one indexing run works
//! search_command = 'C:\path\thicket.exe'   # the program (default: %LOCALAPPDATA%\Programs\Thicket\thicket.exe)
//! ```

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use hideout_acp::mcp::FOLDER;
use hideout_acp::McpServer;
use serde_json::json;

use crate::settings::{Damage, FILE};

/// The cap on files. Hub decision 1 (2026-12-07).
pub const MAX_FILES: u64 = 20_000;
/// The default cap on text, in MB (Hub, 2026-12-10).
pub const MAX_TEXT_MB: u64 = 200;
/// The most a setting may raise it to, in MB (2 GB).
pub const MAX_TEXT_MB_LIMIT: u64 = 2048;
/// The longest one indexing run works, in seconds (paused time is not counted).
pub const RUN_LIMIT_S: u64 = 900;
/// The name the engine knows the tool server by.
pub const SERVER_NAME: &str = "project-search";
/// The pause file's name, in [`SearchSetup::data`].
pub const PAUSE_FILE: &str = "pause.json";

/// What `workbench.toml` says about search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchSettings {
    pub enabled: bool,
    pub off_folders: Vec<String>,
    pub max_files: u64,
    pub max_text_mb: u64,
    pub run_limit_s: u64,
    pub command: Option<PathBuf>,
}

impl Default for SearchSettings {
    fn default() -> Self {
        SearchSettings {
            enabled: true,
            off_folders: Vec::new(),
            max_files: MAX_FILES,
            max_text_mb: MAX_TEXT_MB,
            run_limit_s: RUN_LIMIT_S,
            command: None,
        }
    }
}

impl SearchSettings {
    /// Reads `<data>\workbench.toml`. A missing or broken file, a key of the wrong type or a
    /// number under 1 reads as the default for that key.
    pub fn read(data: &Path) -> SearchSettings {
        SearchSettings::read_checked(data).0
    }

    /// [`read`](Self::read), and whether the file or a key was damaged (C4a: the page says so).
    /// The file is read through the capped reader, so a file over 64 KiB or a link is not read.
    pub fn read_checked(data: &Path) -> (SearchSettings, Damage) {
        match crate::context::read_capped(&data.join(FILE)) {
            Ok(None) => (SearchSettings::default(), Damage::None),
            Err(_) => (SearchSettings::default(), Damage::File),
            Ok(Some(bytes)) => {
                let table = std::str::from_utf8(&bytes)
                    .ok()
                    .and_then(|t| toml::from_str::<toml::Table>(t).ok());
                match table {
                    None => (SearchSettings::default(), Damage::File),
                    Some(t) => {
                        let (s, bad) = SearchSettings::from_table(&t);
                        (
                            s,
                            if bad.is_empty() {
                                Damage::None
                            } else {
                                Damage::Fields
                            },
                        )
                    }
                }
            }
        }
    }

    /// The settings in `table`, and the keys that were wrong (each reads as its default).
    pub(crate) fn from_table(table: &toml::Table) -> (SearchSettings, Vec<&'static str>) {
        let d = SearchSettings::default();
        let mut bad = Vec::new();
        let mut num = |k: &'static str, dflt: u64| match table.get(k) {
            None => dflt,
            Some(v) => match v.as_integer().filter(|n| *n >= 1) {
                Some(n) => n as u64,
                None => {
                    bad.push(k);
                    dflt
                }
            },
        };
        let max_files = num("search_max_files", d.max_files);
        let max_text_mb = num("search_max_text_mb", d.max_text_mb).min(MAX_TEXT_MB_LIMIT);
        let run_limit_s = num("search_run_limit_s", d.run_limit_s);
        let enabled = match table.get("project_search") {
            None => d.enabled,
            Some(v) => v.as_bool().unwrap_or_else(|| {
                bad.push("project_search");
                d.enabled
            }),
        };
        let off_folders = match table.get("project_search_off") {
            None => Vec::new(),
            Some(v) => match v.as_array() {
                Some(a) => {
                    if a.iter().any(|v| !v.is_str()) {
                        bad.push("project_search_off");
                    }
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                }
                None => {
                    bad.push("project_search_off");
                    Vec::new()
                }
            },
        };
        let command = match table.get("search_command") {
            None => None,
            Some(v) => match v.as_str() {
                Some(c) => Some(c.trim()).filter(|c| !c.is_empty()).map(PathBuf::from),
                None => {
                    bad.push("search_command");
                    None
                }
            },
        };
        (
            SearchSettings {
                enabled,
                off_folders,
                max_files,
                max_text_mb,
                run_limit_s,
                command,
            },
            bad,
        )
    }
}

/// `%LOCALAPPDATA%`, where Thicket installs its program (the only variable read here).
pub fn local_app_data() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Where Thicket installs its program, under `local_app_data`.
pub fn default_command(local_app_data: &Path) -> PathBuf {
    local_app_data
        .join("Programs")
        .join("Thicket")
        .join("thicket.exe")
}

/// A folder as compared in `project_search_off`: lower-case (all of Unicode, as NTFS and the
/// search program's folder key do), `\` for `/`, no trailing slash.
pub fn norm(p: &str) -> String {
    p.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// What the app needs to offer search and to pause it.
#[derive(Debug)]
pub struct SearchSetup {
    /// `<Workbench data>\search`: the tool's index folder and the pause file.
    pub data: PathBuf,
    exe: PathBuf,
    settings: SearchSettings,
    home: Option<PathBuf>,
    pause: PauseFile,
}

impl SearchSetup {
    /// `None` when search is off, or its program isn't a file (nothing is offered then).
    pub fn new(
        workbench_data: &Path,
        settings: SearchSettings,
        local_app_data: Option<&Path>,
    ) -> Option<SearchSetup> {
        if !settings.enabled {
            return None;
        }
        let exe = settings
            .command
            .clone()
            .or_else(|| local_app_data.map(default_command))?;
        if let Err(why) = check_program(&exe) {
            log::info!(
                "workbench: project search is not offered: {} {why}",
                exe.display()
            );
            return None;
        }
        log::info!("workbench: project search uses {}", exe.display());
        Some(SearchSetup {
            data: workbench_data.join("search"),
            exe,
            settings,
            home: None,
            pause: PauseFile::new(workbench_data.join("search")),
        })
    }

    /// The user's profile folder, so the tool is not offered for it or its `AppData`.
    pub fn with_home(mut self, home: Option<PathBuf>) -> SearchSetup {
        self.home = home;
        self
    }

    /// The tool server for a conversation in `folder`, unless search is off there.
    pub fn server_for(&self, folder: &Path) -> Option<McpServer> {
        if too_broad(folder, self.home.as_deref()) {
            return None;
        }
        let here = norm(&folder.to_string_lossy());
        if self.settings.off_folders.iter().any(|f| norm(f) == here) {
            return None;
        }
        let s = &self.settings;
        let args = [
            "search-mcp".to_string(),
            "--folder".into(),
            FOLDER.into(),
            "--data".into(),
            self.data.to_string_lossy().into_owned(),
            "--max-files".into(),
            s.max_files.to_string(),
            "--max-text-mb".into(),
            s.max_text_mb.to_string(),
            "--run-limit-s".into(),
            s.run_limit_s.to_string(),
        ];
        match McpServer::new(SERVER_NAME, self.exe.clone(), args.to_vec(), Vec::new()) {
            Ok(s) => Some(s),
            Err(e) => {
                log::warn!("workbench: project search is not offered: {e}");
                None
            }
        }
    }

    /// The pause file's writer ([`PauseFile::write_pause`]).
    pub fn write_pause(&self, gaming: bool, reserved: bool) {
        self.pause.write_pause(gaming, reserved);
    }

    /// [`PauseFile::rewrite_pause`].
    pub fn rewrite_pause(&self, gaming: bool, reserved: bool) {
        self.pause.rewrite_pause(gaming, reserved);
    }
}

/// The pause file, `<data>\search\pause.json`, and what was last written to it. It exists
/// whether search is on or off: the tool that reads it may still be running.
#[derive(Debug)]
pub struct PauseFile {
    data: PathBuf,
    /// The last text written to the pause file, so an unchanged state writes nothing.
    last: Mutex<Option<String>>,
}

impl PauseFile {
    pub fn new(data: PathBuf) -> PauseFile {
        PauseFile {
            data,
            last: Mutex::new(None),
        }
    }

    /// Writes the pause file: paused with the reason while Gaming mode (first) or the GPU
    /// reservation is on, else not paused. Atomic; nothing is written when it says what it
    /// already said. A write that fails is tried again (the tool may hold the file for a
    /// moment), then written in place; if that fails too the state is unknown, so the next
    /// call writes again.
    pub fn write_pause(&self, gaming: bool, reserved: bool) {
        self.write(gaming, reserved, false);
    }

    /// [`write_pause`](Self::write_pause) even when the last write said the same: before each
    /// engine starts, so the file is right for the tool that is about to read it.
    pub fn rewrite_pause(&self, gaming: bool, reserved: bool) {
        self.write(gaming, reserved, true);
    }

    fn write(&self, gaming: bool, reserved: bool, force: bool) {
        let text = pause_text(gaming, reserved);
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if !force && last.as_deref() == Some(text.as_str()) {
            return;
        }
        match self.put(&text) {
            Ok(()) => *last = Some(text),
            Err(e) => {
                log::warn!("workbench: couldn't write the search pause file: {e}");
                *last = None;
            }
        }
    }

    fn put(&self, text: &str) -> io::Result<()> {
        std::fs::create_dir_all(&self.data)?;
        let (tmp, to) = (
            self.data.join(format!("{PAUSE_FILE}.tmp")),
            self.data.join(PAUSE_FILE),
        );
        hideout_acl::write_temp(&tmp, text.as_bytes())?;
        // The tool reads the file on the event of the last write, without delete sharing: a
        // rename that lands then is refused. Ten tries, 20 ms apart, only after a failure.
        let last = replace_retrying(&crate::store::replace_file, &tmp, &to);
        if last.is_ok() {
            return Ok(());
        }
        // Still held: say it in place (a reader that shares writing lets this through).
        let in_place = std::fs::write(&to, text);
        let _ = std::fs::remove_file(&tmp);
        in_place.or(last)
    }
}

/// What the app holds for project search (C4a): where things are, never the settings. The
/// settings are read from `<data>\workbench.toml` at each engine start ([`Search::server_for`]),
/// so turning search off or back on, or changing a cap, needs no restart of the app.
#[derive(Debug)]
pub struct Search {
    workbench_data: PathBuf,
    local_app_data: Option<PathBuf>,
    home: Option<PathBuf>,
    pause: PauseFile,
}

impl Search {
    pub fn new(
        workbench_data: &Path,
        local_app_data: Option<PathBuf>,
        home: Option<PathBuf>,
    ) -> Search {
        Search {
            workbench_data: workbench_data.to_path_buf(),
            local_app_data,
            home,
            pause: PauseFile::new(workbench_data.join("search")),
        }
    }

    /// The search folder: the tool's index folder and the pause file.
    pub fn data(&self) -> PathBuf {
        self.workbench_data.join("search")
    }

    /// The setup for this start: the settings are read now. `None` when search is off or the
    /// program isn't there ([`SearchSetup::new`]).
    pub fn setup(&self) -> Option<SearchSetup> {
        let (settings, damage) = SearchSettings::read_checked(&self.workbench_data);
        // A settings file that can't be read may say search is off: not knowing is off, never on.
        if damage == Damage::File {
            log::info!("workbench: project search is off: the settings file can't be read");
            return None;
        }
        SearchSetup::new(
            &self.workbench_data,
            settings,
            self.local_app_data.as_deref(),
        )
        .map(|s| s.with_home(self.home.clone()))
    }

    /// The tool server for a conversation's engine start in `folder`, from the settings as they
    /// are now.
    pub fn server_for(&self, folder: &Path) -> Option<McpServer> {
        self.setup()?.server_for(folder)
    }

    /// Whether `folder` is never searched (a drive, a share, the user's profile folder), as
    /// [`SearchSetup::server_for`] decides it.
    pub fn too_broad(&self, folder: &Path) -> bool {
        too_broad(folder, self.home.as_deref())
    }

    /// Whether the search program is on this PC, whether search is on or not (the settings
    /// page says when it isn't).
    pub fn program_found(&self) -> bool {
        let settings = SearchSettings::read(&self.workbench_data);
        settings
            .command
            .or_else(|| self.local_app_data.as_deref().map(default_command))
            .is_some_and(|exe| check_program(&exe).is_ok())
    }

    /// [`PauseFile::write_pause`]: written whether search is on or off.
    pub fn write_pause(&self, gaming: bool, reserved: bool) {
        self.pause.write_pause(gaming, reserved);
    }

    /// [`PauseFile::rewrite_pause`].
    pub fn rewrite_pause(&self, gaming: bool, reserved: bool) {
        self.pause.rewrite_pause(gaming, reserved);
    }
}

/// `replace(from, to)`, tried again (ten tries, 20 ms apart) while it fails: another program may
/// hold the file for a moment. Nothing waits when the first try works. The last error is
/// returned.
pub(crate) fn replace_retrying(
    replace: &dyn Fn(&Path, &Path) -> io::Result<()>,
    from: &Path,
    to: &Path,
) -> io::Result<()> {
    let mut last = Ok(());
    for n in 0..REPLACE_TRIES {
        if n > 0 {
            std::thread::sleep(REPLACE_BACKOFF);
        }
        last = replace(from, to);
        if last.is_ok() {
            break;
        }
    }
    last
}

const REPLACE_TRIES: u32 = 10;
const REPLACE_BACKOFF: std::time::Duration = std::time::Duration::from_millis(20);

/// Why a folder gets no search: a drive root, a network share, the user's profile folder or its
/// `AppData`. Each would be walked and watched whole, with other programs' tokens and caches in
/// it.
pub fn too_broad(folder: &Path, home: Option<&Path>) -> bool {
    use std::path::{Component, Prefix};
    let mut parts = folder.components();
    let prefix = match parts.next() {
        Some(Component::Prefix(p)) => Some(p.kind()),
        _ => None,
    };
    if matches!(
        prefix,
        Some(Prefix::UNC(..) | Prefix::VerbatimUNC(..) | Prefix::DeviceNS(_))
    ) {
        return true;
    }
    // `C:\`, `C:`, `\`: nothing below the root.
    if parts.all(|c| matches!(c, Component::RootDir | Component::CurDir)) {
        return true;
    }
    let here = norm(&folder.to_string_lossy());
    home.is_some_and(|h| {
        let h = norm(&h.to_string_lossy());
        here == h || here == format!("{h}\\appdata")
    })
}

/// The search program must be what Thicket installs: a regular file named `thicket.exe` on a
/// local fixed drive, with no link or junction in its path. (`search_command` in the
/// Workbench's own settings file is the user's own, like `engine_install`; this keeps a path
/// that is a share, a link or another program from being run by the engine.)
pub fn check_program(exe: &Path) -> Result<(), &'static str> {
    use std::path::{Component, Prefix};
    let name_ok = exe
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("thicket.exe"));
    if !name_ok {
        return Err("isn't named thicket.exe");
    }
    match exe.components().next() {
        Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) => {}
        _ => return Err("isn't on a local drive"),
    }
    #[cfg(windows)]
    if !on_fixed_drive(exe) {
        return Err("isn't on a fixed local drive");
    }
    for p in exe.ancestors() {
        if p.parent().is_none() {
            break;
        }
        match std::fs::symlink_metadata(p) {
            Ok(m) if is_reparse(&m) => return Err("is reached through a link"),
            Ok(_) => {}
            Err(_) => return Err("isn't there"),
        }
    }
    match std::fs::symlink_metadata(exe) {
        Ok(m) if m.is_file() => Ok(()),
        _ => Err("isn't a file"),
    }
}

fn is_reparse(m: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0 || m.file_type().is_symlink()
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}

#[cfg(windows)]
fn on_fixed_drive(exe: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_FIXED: u32 = 3;
    let mut root: Vec<u16> = exe
        .components()
        .next()
        .map_or_else(Vec::new, |c| c.as_os_str().encode_wide().collect());
    // `C:` or `\\?\C:` as the prefix; the call wants `C:\`.
    if root.starts_with(&[92, 92, 63, 92]) {
        root.drain(..4);
    }
    root.extend([92, 0]);
    // SAFETY: a NUL-terminated UTF-16 string that lives across the call.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
}

/// The user's profile folder (`USERPROFILE`), to refuse it as a project.
pub fn user_home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The pause file's text. Gaming mode names itself first when both are on.
pub fn pause_text(gaming: bool, reserved: bool) -> String {
    let why = if gaming {
        "gaming"
    } else if reserved {
        "reserved"
    } else {
        ""
    };
    json!({"paused": gaming || reserved, "why": why}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let dir = exe
            .parent()
            .unwrap()
            .join(format!("wb-search-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn setup(dir: &Path, settings: SearchSettings) -> SearchSetup {
        let exe = dir.join("thicket.exe");
        std::fs::write(&exe, b"x").unwrap();
        SearchSetup::new(
            &dir.join("data"),
            SearchSettings {
                command: Some(exe),
                ..settings
            },
            None,
        )
        .unwrap()
    }

    #[test]
    fn the_defaults_are_the_hubs_cap_and_on() {
        let d = scratch("defaults");
        assert_eq!(SearchSettings::read(&d), SearchSettings::default());
        let s = SearchSettings::default();
        assert!(s.enabled && s.off_folders.is_empty());
        assert_eq!((s.max_files, s.max_text_mb), (20_000, 200));
    }

    #[test]
    fn the_settings_file_is_read_and_a_bad_value_reads_as_the_default() {
        let d = scratch("read");
        std::fs::write(
            d.join(FILE),
            "engine_install = 'C:\\e'\nproject_search = false\nproject_search_off = ['C:\\Games', 3]\n\
             search_max_files = 500\nsearch_max_text_mb = 0\nsearch_run_limit_s = 'soon'\n\
             search_command = '  C:\\t\\thicket.exe '\n",
        )
        .unwrap();
        let s = SearchSettings::read(&d);
        assert!(!s.enabled);
        assert_eq!(s.off_folders, ["C:\\Games"]);
        assert_eq!(s.max_files, 500);
        assert_eq!(s.max_text_mb, MAX_TEXT_MB, "0 is not a limit");
        std::fs::write(
            d.join(FILE),
            "search_max_text_mb = 1024
",
        )
        .unwrap();
        assert_eq!(SearchSettings::read(&d).max_text_mb, 1024);
        std::fs::write(
            d.join(FILE),
            "search_max_text_mb = 2048
",
        )
        .unwrap();
        assert_eq!(SearchSettings::read(&d).max_text_mb, 2048);
        std::fs::write(
            d.join(FILE),
            "search_max_text_mb = 99999
",
        )
        .unwrap();
        assert_eq!(
            SearchSettings::read(&d).max_text_mb,
            2048,
            "above the most is the most"
        );
        assert_eq!(s.run_limit_s, RUN_LIMIT_S);
        assert_eq!(s.command, Some(PathBuf::from("C:\\t\\thicket.exe")));
        std::fs::write(d.join(FILE), "project_search = [").unwrap();
        assert_eq!(SearchSettings::read(&d), SearchSettings::default());
    }

    #[test]
    fn search_is_offered_only_when_on_and_the_program_is_there() {
        let d = scratch("offered");
        let none = SearchSettings::default();
        // No program at the default place, none named: not offered.
        assert!(SearchSetup::new(&d, none.clone(), Some(&d)).is_none());
        assert!(SearchSetup::new(&d, none.clone(), None).is_none());
        // The default place is under Programs\Thicket.
        let exe = default_command(&d);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"x").unwrap();
        assert!(SearchSetup::new(&d, none.clone(), Some(&d)).is_some());
        // Off everywhere.
        let off = SearchSettings {
            enabled: false,
            ..none
        };
        assert!(SearchSetup::new(&d, off, Some(&d)).is_none());
    }

    #[test]
    fn the_server_is_the_search_program_with_the_folder_the_data_and_the_limits() {
        let d = scratch("server");
        let s = setup(&d, SearchSettings::default());
        let w = s
            .server_for(Path::new("C:\\Users\\me\\proj"))
            .unwrap()
            .wire(Path::new("C:\\Users\\me\\proj"));
        assert_eq!(w["name"], SERVER_NAME);
        assert_eq!(w["command"], json!(d.join("thicket.exe")));
        assert_eq!(
            w["args"],
            json!([
                "search-mcp",
                "--folder",
                "C:\\Users\\me\\proj",
                "--data",
                d.join("data").join("search").to_string_lossy(),
                "--max-files",
                "20000",
                "--max-text-mb",
                "200",
                "--run-limit-s",
                "900"
            ])
        );
        assert_eq!(w["env"], json!([]), "no variable goes to the tool");
    }

    #[test]
    fn a_folder_search_is_off_for_gets_no_server_however_it_is_written() {
        let d = scratch("off-folder");
        let s = setup(
            &d,
            SearchSettings {
                off_folders: vec!["C:/Games/".into(), "d:\\work".into()],
                ..SearchSettings::default()
            },
        );
        assert!(s.server_for(Path::new("c:\\games")).is_none());
        assert!(s.server_for(Path::new("C:\\Games\\")).is_none());
        assert!(s.server_for(Path::new("D:\\Work")).is_none());
        assert!(s.server_for(Path::new("C:\\Games\\sub")).is_some());
        assert!(s.server_for(Path::new("C:\\other")).is_some());
    }

    #[test]
    fn the_pause_text_is_what_the_tool_reads() {
        assert_eq!(pause_text(true, false), r#"{"paused":true,"why":"gaming"}"#);
        assert_eq!(
            pause_text(false, true),
            r#"{"paused":true,"why":"reserved"}"#
        );
        assert_eq!(pause_text(true, true), r#"{"paused":true,"why":"gaming"}"#);
        assert_eq!(pause_text(false, false), r#"{"paused":false,"why":""}"#);
    }

    #[test]
    fn the_pause_file_follows_the_facts_is_atomic_and_unchanged_writes_nothing() {
        let d = scratch("pause");
        let s = setup(&d, SearchSettings::default());
        let file = s.data.join(PAUSE_FILE);
        let read = || std::fs::read_to_string(&file).unwrap();
        s.write_pause(false, false);
        assert_eq!(read(), r#"{"paused":false,"why":""}"#);
        s.write_pause(true, false);
        assert_eq!(read(), r#"{"paused":true,"why":"gaming"}"#);
        s.write_pause(false, true);
        assert_eq!(read(), r#"{"paused":true,"why":"reserved"}"#);
        s.write_pause(false, false);
        assert_eq!(read(), r#"{"paused":false,"why":""}"#);
        assert!(
            !s.data.join("pause.json.tmp").exists(),
            "the temporary file is gone"
        );
        // The same state again touches nothing.
        std::fs::write(&file, "edited by hand").unwrap();
        s.write_pause(false, false);
        assert_eq!(read(), "edited by hand");
    }

    #[test]
    fn a_drive_a_share_the_home_folder_and_appdata_get_no_tool() {
        let home = PathBuf::from(r"C:\Users\me");
        for bad in [
            r"C:\",
            r"C:/",
            r"C:",
            r"D:\",
            r"\\server\share",
            r"\\server\share\proj",
            r"\\?\UNC\server\share\proj",
            r"C:\Users\me",
            r"c:\users\ME\",
            r"C:\Users\me\AppData",
        ] {
            assert!(too_broad(Path::new(bad), Some(&home)), "{bad}");
        }
        for ok in [
            r"C:\Users\me\proj",
            r"C:\Users\me\AppData\Local\app",
            r"D:\work\proj",
        ] {
            assert!(!too_broad(Path::new(ok), Some(&home)), "{ok}");
        }
        assert!(too_broad(Path::new(r"C:\"), None));
        assert!(
            !too_broad(Path::new(r"C:\Users\me"), None),
            "no home known: only the roots"
        );
        // And the server entry follows it.
        let d = scratch("broad");
        let s = setup(&d, SearchSettings::default()).with_home(Some(home));
        assert!(s.server_for(Path::new(r"C:\Users\me")).is_none());
        assert!(s.server_for(Path::new(r"C:\")).is_none());
        assert!(s.server_for(Path::new(r"\\host\share\p")).is_none());
        assert!(s.server_for(Path::new(r"C:\Users\me\proj")).is_some());
    }

    fn junction(link: &Path, target: &Path) -> bool {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd")
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .is_ok_and(|o| o.status.success())
    }

    #[test]
    fn the_program_must_be_a_plain_local_thicket_exe() {
        let d = scratch("program");
        let good = d.join("thicket.exe");
        std::fs::write(&good, b"x").unwrap();
        assert_eq!(check_program(&good), Ok(()));
        assert_eq!(
            check_program(&d.join("THICKET.EXE.")),
            Err("isn't named thicket.exe")
        );
        let other = d.join("tool.exe");
        std::fs::write(&other, b"x").unwrap();
        assert_eq!(check_program(&other), Err("isn't named thicket.exe"));
        assert_eq!(
            check_program(Path::new(r"\\host\share\thicket.exe")),
            Err("isn't on a local drive")
        );
        assert_eq!(
            check_program(Path::new(r"\\?\UNC\host\share\thicket.exe")),
            Err("isn't on a local drive")
        );
        assert_eq!(
            check_program(Path::new("thicket.exe")),
            Err("isn't on a local drive")
        );
        assert!(check_program(&d.join("missing").join("thicket.exe")).is_err());
        // A folder named thicket.exe is not a file.
        let dir = d.join("sub").join("thicket.exe");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(check_program(&dir), Err("isn't a file"));
        // A junction in its path: the program is whatever the link points at.
        let real = d.join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("thicket.exe"), b"x").unwrap();
        if junction(&d.join("via"), &real) {
            assert_eq!(
                check_program(&d.join("via").join("thicket.exe")),
                Err("is reached through a link")
            );
        }
        // A file symlink (needs a privilege some accounts lack).
        let l = d.join("sym");
        std::fs::create_dir_all(&l).unwrap();
        if std::os::windows::fs::symlink_file(&other, l.join("thicket.exe")).is_ok() {
            assert_eq!(
                check_program(&l.join("thicket.exe")),
                Err("is reached through a link")
            );
        }
        // The setup says nothing offered for any of them.
        let bad = SearchSettings {
            command: Some(other),
            ..SearchSettings::default()
        };
        assert!(SearchSetup::new(&d, bad, None).is_none());
    }

    #[test]
    fn a_pause_write_that_meets_a_reader_is_tried_again_then_written_in_place() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = scratch("held");
        let s = setup(&d, SearchSettings::default());
        s.write_pause(false, false);
        let file = s.data.join(PAUSE_FILE);
        // A reader that shares reading and writing but not deleting, as the tool opens it.
        let hold = |n: u64| {
            let f = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(3)
                .open(&file)
                .unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(n));
                drop(f);
            })
        };
        // Let go after a moment: the rename goes through on a retry.
        let h = hold(60);
        s.write_pause(true, false);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            r#"{"paused":true,"why":"gaming"}"#
        );
        h.join().unwrap();
        // Held for longer than every retry: the text is still written, in place.
        let h = hold(600);
        s.write_pause(false, true);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            r#"{"paused":true,"why":"reserved"}"#
        );
        assert!(!s.data.join("pause.json.tmp").exists());
        h.join().unwrap();
        // A forced write says it again even when nothing changed (before an engine starts).
        std::fs::write(&file, "edited").unwrap();
        s.write_pause(false, true);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "edited");
        s.rewrite_pause(false, true);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            r#"{"paused":true,"why":"reserved"}"#
        );
    }
}
