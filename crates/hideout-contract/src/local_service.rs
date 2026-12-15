//! `[[local_service]]` (spec v1.39, hub 1.15, §4.12): a program on this PC that an app uses but
//! doesn't own, such as a model server, which the hub starts for it when asked
//! (`local.service.start`, §8.13) and stops only if the hub started it. Everything about the
//! program is the manifest's data: its start and stop commands, where it answers when it is up,
//! and how long each may take. The app names only the entry's id.

use serde::{Deserialize, Serialize};

use crate::error::{fail, Error, ErrorId};
use crate::module::{clean_line, LaunchAddress};
use crate::permission::local_service_id_ok;

/// The most `[[local_service]]` entries one manifest declares.
pub const LOCAL_SERVICES_MAX: usize = 4;
/// The most commands in `start` or `stop`.
pub const LOCAL_SERVICE_COMMANDS_MAX: usize = 4;
/// The most words in one command, the program included.
pub const LOCAL_SERVICE_WORDS_MAX: usize = 16;
/// The longest word of a command, in bytes.
pub const LOCAL_SERVICE_WORD_MAX: usize = 260;
/// The longest `name`, in characters.
pub const LOCAL_SERVICE_NAME_MAX: usize = 40;
/// `start_s`: the default and the most.
pub const LOCAL_SERVICE_START_S: u32 = 90;
pub const LOCAL_SERVICE_START_S_MAX: u32 = 300;
/// `stop_s`: the default and the most.
pub const LOCAL_SERVICE_STOP_S: u32 = 60;
pub const LOCAL_SERVICE_STOP_S_MAX: u32 = 120;

/// The variables a command's program may start with (`%USERPROFILE%\...`), expanded by the hub
/// from its own environment. Nothing else is expanded, and only at the start of the program.
pub const LOCAL_SERVICE_VARS: &[&str] = &["USERPROFILE", "LOCALAPPDATA", "PROGRAMFILES"];

/// Programs a command may never be (review of #1765): shells and script hosts, whose
/// arguments would be a script. Matched on the file name, case ignored, without `.exe`.
pub const LOCAL_SERVICE_SHELLS: &[&str] = &[
    "cmd",
    "powershell",
    "pwsh",
    "wscript",
    "cscript",
    "mshta",
    "rundll32",
    "regsvr32",
    "wsl",
    "bash",
];

/// Folders under `%LOCALAPPDATA%` a program may never be in: the hub's own (where every app's
/// `settings\` and `data\` are, which a contained app may write) and AppContainer profiles.
/// The hub checks the real path again before each start and stop.
pub const LOCAL_SERVICE_APP_WRITABLE: &[&str] = &["Hideout", "Packages"];

/// The folder no program may be in (security re-check of #1765): Windows' own, whose programs
/// (conhost, forfiles, schtasks, msiexec...) can start any other from their arguments. Written
/// `X:\Windows\...` it is refused in the manifest; the hub refuses any program whose real path is
/// under `%SystemRoot%` before each start and stop.
pub const LOCAL_SERVICE_SYSTEM_FOLDER: &str = "windows";

fn default_start_s() -> u32 {
    LOCAL_SERVICE_START_S
}

fn default_stop_s() -> u32 {
    LOCAL_SERVICE_STOP_S
}

/// One `[[local_service]]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LocalService {
    /// What the app's calls and its `local.service:<id>` permission name.
    pub id: String,
    /// What people read: the permission line, the log ("LM Studio").
    pub name: String,
    /// The commands that start it, run in order, each a program and its fixed arguments. The
    /// hub runs them apart from every job, hidden, and stops waiting for one when it ends or the
    /// service answers.
    pub start: Vec<Vec<String>>,
    /// How the hub stops it, only ever when the hub started it: the commands that stop it, run
    /// in order, or (spec v1.47, hub 1.17) the word `"end"`, which ends the one process the hub's
    /// record names.
    #[serde(default)]
    pub stop: Stop,
    /// Where it answers once it is up: `http://127.0.0.1:<port>/<path>` (or `localhost`,
    /// `[::1]`), as a `[[launch]]` `address` is written. Up means a 2xx answer to a GET.
    pub health: String,
    /// The longest a start may take, the commands and the wait for `health` together.
    #[serde(default = "default_start_s")]
    pub start_s: u32,
    /// The longest the stop commands may take together.
    #[serde(default = "default_stop_s")]
    pub stop_s: u32,
    /// (spec v1.44, hub 1.16) Opt in: when Hideout quits, the hub stops this service if the hub
    /// itself started it (its own record), never one it found already running. Off by default.
    #[serde(default)]
    pub stop_with_app: bool,
}

/// The one word `stop` may be besides a list of commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub enum StopWord {
    /// (spec v1.47, hub 1.17) The hub ends the process it started and recorded.
    #[serde(rename = "end")]
    End,
}

/// A service's `stop` (spec v1.47): a list of commands, as before, or `"end"`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Stop {
    /// Programs the hub runs, in order, each with its fixed arguments.
    Commands(Vec<Vec<String>>),
    /// No command: the hub ends the one process its record names (the process that answered for
    /// the service when the hub started it), after checking it is still that process.
    End(StopWord),
}

impl Default for Stop {
    fn default() -> Stop {
        Stop::Commands(Vec::new())
    }
}

impl Stop {
    /// The stop commands (none for `"end"`).
    pub fn commands(&self) -> &[Vec<String>] {
        match self {
            Stop::Commands(c) => c,
            Stop::End(_) => &[],
        }
    }

    /// Whether `stop = "end"`.
    pub fn ends_process(&self) -> bool {
        matches!(self, Stop::End(_))
    }
}

impl LocalService {
    /// `health` as its parts.
    pub fn health_address(&self) -> Option<LaunchAddress> {
        LaunchAddress::parse(&self.health)
    }
}

/// A command's program as written: `C:\...\x.exe`, or one of [`LOCAL_SERVICE_VARS`] in `%`
/// followed by `\` and the rest. No `..`, no `/`, no other `%`.
pub fn program_ok(program: &str) -> bool {
    let rest = match program.strip_prefix('%') {
        Some(after) => {
            let Some((var, rest)) = after.split_once('%') else {
                return false;
            };
            if !LOCAL_SERVICE_VARS
                .iter()
                .any(|v| v.eq_ignore_ascii_case(var))
            {
                return false;
            }
            match rest.strip_prefix('\\') {
                Some(r) => r,
                None => return false,
            }
        }
        None => {
            let b = program.as_bytes();
            if !(b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\') {
                return false;
            }
            &program[3..]
        }
    };
    let lower = rest.to_ascii_lowercase();
    let stem = lower
        .rsplit('\\')
        .next()
        .and_then(|f| f.strip_suffix(".exe"))
        .unwrap_or_default();
    !rest.is_empty()
        && !rest.contains(['%', '/', ':', '"'])
        && rest
            .split('\\')
            .all(|c| !c.is_empty() && c != "." && c != "..")
        && lower.ends_with(".exe")
        && !LOCAL_SERVICE_SHELLS.contains(&stem)
        && !app_writable(program)
        && !(program.starts_with(|c: char| c != '%')
            && lower
                .split('\\')
                .next()
                .is_some_and(|f| f == LOCAL_SERVICE_SYSTEM_FOLDER))
}

/// Whether `program`, as written, is in a folder an app can write
/// ([`LOCAL_SERVICE_APP_WRITABLE`] under `%LOCALAPPDATA%` or a profile's `AppData\Local`).
fn app_writable(program: &str) -> bool {
    let lower = program.to_ascii_lowercase();
    LOCAL_SERVICE_APP_WRITABLE.iter().any(|f| {
        let f = f.to_ascii_lowercase();
        lower.starts_with(&format!("%localappdata%\\{f}\\"))
            || lower.contains(&format!("\\appdata\\local\\{f}\\"))
    })
}

/// The file name of every program a service's start and stop commands run, each once, in order
/// ("lms.exe"), for the permission line.
pub fn program_files(s: &LocalService) -> Vec<&str> {
    let mut files: Vec<&str> = Vec::new();
    for p in programs(s) {
        let f = p.rsplit('\\').next().unwrap_or(p);
        if !files.iter().any(|g| g.eq_ignore_ascii_case(f)) {
            files.push(f);
        }
    }
    files
}

/// The programs of a service's start and stop commands, in order.
pub fn programs(s: &LocalService) -> Vec<&str> {
    s.start
        .iter()
        .chain(s.stop.commands())
        .filter_map(|c| c.first().map(String::as_str))
        .collect()
}

/// `program` with its leading variable taken from `var`; `None` when the variable is unset or
/// the result isn't an absolute path.
pub fn expand_program(program: &str, var: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    if !program_ok(program) {
        return None;
    }
    let Some(after) = program.strip_prefix('%') else {
        return Some(program.to_string());
    };
    let (name, rest) = after.split_once('%')?;
    let base = var(&name.to_ascii_uppercase()).filter(|b| {
        let b = b.as_bytes();
        b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
    })?;
    Some(format!("{}{rest}", base.trim_end_matches('\\')))
}

fn check_commands(id: &str, what: &str, commands: &[Vec<String>]) -> Result<(), Error> {
    let bad = |why: String| {
        fail(
            ErrorId::ManifestLocalService,
            format!("local_service {id}: {what}: {why}"),
        )
    };
    if commands.len() > LOCAL_SERVICE_COMMANDS_MAX {
        return bad(format!("at most {LOCAL_SERVICE_COMMANDS_MAX} commands"));
    }
    for c in commands {
        let Some(program) = c.first() else {
            return bad("a command is empty".into());
        };
        if c.len() > LOCAL_SERVICE_WORDS_MAX {
            return bad(format!(
                "a command has at most {LOCAL_SERVICE_WORDS_MAX} words"
            ));
        }
        if c.iter()
            .any(|w| w.len() > LOCAL_SERVICE_WORD_MAX || w.chars().any(|ch| ch.is_control()))
        {
            return bad(format!(
                "a word is plain text of at most {LOCAL_SERVICE_WORD_MAX} bytes"
            ));
        }
        if c[1..].iter().any(|w| w.contains('%')) {
            return bad("an argument never has % in it".into());
        }
        if !program_ok(program) {
            return bad(format!(
                "{program:?} is not an .exe written as C:\\...\\x.exe or %USERPROFILE%\\...\\x.exe \
                 (or %LOCALAPPDATA%, %PROGRAMFILES%), outside the hub's and app containers' \
                 folders and Windows' own, and not a shell or script host"
            ));
        }
    }
    Ok(())
}

/// `stop_with_app` as the file wrote it (spec v1.44): a boolean or absent. Anything else is
/// refused here, before the entry is read, with words that say what to write.
pub fn check_stop_with_app(entry: &toml::Value) -> Result<(), Error> {
    let Some(v) = entry.get("stop_with_app") else {
        return Ok(());
    };
    if v.is_bool() {
        return Ok(());
    }
    let id = entry.get("id").and_then(|i| i.as_str()).unwrap_or("?");
    fail(
        ErrorId::ManifestLocalService,
        format!(
            "local_service {id}: stop_with_app must be true or false, with no quotes. Write \
             stop_with_app = true, or remove the line to keep the service running after Hideout \
             quits."
        ),
    )
}

/// `stop` as the file wrote it (spec v1.47): a list of commands, the word `"end"`, or absent.
/// Any other value is refused here, before the entry is read, with words that say what to write.
pub fn check_stop(entry: &toml::Value) -> Result<(), Error> {
    let Some(v) = entry.get("stop") else {
        return Ok(());
    };
    if v.as_array().is_some_and(|a| a.iter().all(|c| c.is_array())) || v.as_str() == Some("end") {
        return Ok(());
    }
    let id = entry.get("id").and_then(|i| i.as_str()).unwrap_or("?");
    fail(
        ErrorId::ManifestLocalService,
        format!(
            "local_service {id}: stop is a list of commands, or the word \"end\" (the hub ends \
             the program it started). Write stop = \"end\", or a list of commands such as \
             stop = [[\"C:\\\\tool\\\\tool.exe\", \"stop\"]]."
        ),
    )
}

/// The `[[local_service]]` rules: unique ids, a name, one to four start commands and at most
/// four stop commands of absolute `.exe` programs, a `health` address on this PC, and time
/// limits in range.
pub fn check(services: &[LocalService]) -> Result<(), Error> {
    use ErrorId::ManifestLocalService as E;
    if services.len() > LOCAL_SERVICES_MAX {
        return fail(E, format!("at most {LOCAL_SERVICES_MAX} [[local_service]]"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for s in services {
        if !local_service_id_ok(&s.id) {
            return fail(
                E,
                format!(
                    "local_service id {:?}: lowercase letters, digits and -, at most 32",
                    s.id
                ),
            );
        }
        if !seen.insert(s.id.as_str()) {
            return fail(E, format!("local_service {}: the id is used twice", s.id));
        }
        let shown = clean_line(&s.name, LOCAL_SERVICE_NAME_MAX);
        if shown.as_deref() != Some(s.name.as_str()) {
            return fail(
                E,
                format!(
                    "local_service {}: name is plain text, 1 to {LOCAL_SERVICE_NAME_MAX} characters",
                    s.id
                ),
            );
        }
        if s.start.is_empty() {
            return fail(E, format!("local_service {}: start needs a command", s.id));
        }
        check_commands(&s.id, "start", &s.start)?;
        check_commands(&s.id, "stop", s.stop.commands())?;
        if s.health_address().is_none() {
            return fail(
                E,
                format!(
                    "local_service {}: health is http://127.0.0.1:<port>/<path> (or localhost, \
                     [::1]) with a port of 1024 to 65535",
                    s.id
                ),
            );
        }
        if !(1..=LOCAL_SERVICE_START_S_MAX).contains(&s.start_s) {
            return fail(
                E,
                format!(
                    "local_service {}: start_s is 1 to {LOCAL_SERVICE_START_S_MAX}",
                    s.id
                ),
            );
        }
        if !(1..=LOCAL_SERVICE_STOP_S_MAX).contains(&s.stop_s) {
            return fail(
                E,
                format!(
                    "local_service {}: stop_s is 1 to {LOCAL_SERVICE_STOP_S_MAX}",
                    s.id
                ),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::module::{Context, Module};
    use crate::permission::Permission;

    const APP: &str = r#"
id = "org.example.bench"
name = "Bench"
version = "1.0.0"
kind = "service"
family = "third-party"
hub = "1.15"
run = ["bench.exe"]
permissions = ["local.service:model-server"]

[[local_service]]
id = "model-server"
name = "Model Server"
start = [['%USERPROFILE%\.models\bin\tool.exe', "daemon", "up"],
         ['%USERPROFILE%\.models\bin\tool.exe', "server", "start"]]
stop = [['%USERPROFILE%\.models\bin\tool.exe', "server", "stop"]]
health = "http://127.0.0.1:1234/api/v1/models"
"#;

    fn read(text: &str) -> Result<Module, Error> {
        Module::parse(text, &Context::default())
    }

    #[test]
    fn a_declared_service_reads_and_its_permission_says_its_name() {
        let m = read(APP).unwrap();
        let s = &m.local_services[0];
        assert_eq!(s.id, "model-server");
        assert_eq!(s.start.len(), 2);
        assert_eq!(
            (s.start_s, s.stop_s),
            (LOCAL_SERVICE_START_S, LOCAL_SERVICE_STOP_S)
        );
        assert_eq!(
            m.describe_permission(&Permission::LocalService("model-server".into())),
            "start Model Server (tool.exe) on this PC when it needs it. It runs outside Bench's \
             limits and can keep running after Bench closes. Hideout stops it only if Hideout \
             started it"
        );
    }

    #[test]
    fn each_needs_the_other_and_a_newer_hub() {
        let id = |r: Result<Module, Error>| r.unwrap_err().id;
        assert_eq!(
            id(read(&APP.replace("\"1.15\"", "\"1.14\""))),
            ErrorId::ManifestHub
        );
        assert_eq!(
            id(read(&APP.replace("[\"local.service:model-server\"]", "[]"))),
            ErrorId::ManifestLocalService
        );
        assert_eq!(
            id(read(&APP.replace(
                "[\"local.service:model-server\"]",
                "[\"local.service:model-server\", \"local.service:other\"]"
            ))),
            ErrorId::ManifestLocalService
        );
        assert_eq!(
            id(read(&APP.replace(
                "http://127.0.0.1:1234",
                "http://example.com:1234"
            ))),
            ErrorId::ManifestLocalService
        );
        assert_eq!(
            id(read(&APP.replace("stop = [['%USERPROFILE%", "stop = [['"))),
            ErrorId::ManifestLocalService
        );
        assert_eq!(
            id(read(&APP.replace("start = [[", "start_s = 0\nstart = [["))),
            ErrorId::ManifestLocalService
        );
        assert_eq!(
            id(read(&APP.replace(
                "name = \"Model Server\"",
                "name = \"Model\\u0007Server\""
            ))),
            ErrorId::ManifestLocalService
        );
        assert_eq!(
            id(read(&APP.replace("health =", "port = 1\nhealth ="))),
            ErrorId::ManifestUnknownKey
        );
    }

    /// Spec v1.44: `stop_with_app` is a boolean, off when absent, and needs hub 1.16.
    #[test]
    fn stop_with_app_is_a_boolean_that_needs_hub_1_16() {
        let with = |value: &str| {
            read(&APP.replace("\"1.15\"", "\"1.16\"").replace(
                "health =",
                &format!(
                    "stop_with_app = {value}
health ="
                ),
            ))
        };
        // Absent: off, and nothing changes for anyone who doesn't write it.
        assert!(!read(APP).unwrap().local_services[0].stop_with_app);
        assert!(read(&APP.replace("\"1.15\"", "\"1.16\""))
            .map(|m| !m.local_services[0].stop_with_app)
            .unwrap());
        assert!(with("true").unwrap().local_services[0].stop_with_app);
        assert!(!with("false").unwrap().local_services[0].stop_with_app);
        // Only a boolean: a string, a number, a table or a list refuses the manifest, and the
        // words say what to write.
        for bad in ["\"true\"", "1", "0", "[true]", "{ on = true }", "1.5"] {
            let e = with(bad).unwrap_err();
            assert_eq!(e.id, ErrorId::ManifestLocalService, "{bad}: {e}");
            assert_eq!(
                e.to_string().split_once(": ").map(|(_, w)| w),
                Some(
                    "local_service model-server: stop_with_app must be true or false, with no quotes. \
                     Write stop_with_app = true, or remove the line to keep the service running \
                     after Hideout quits."
                ),
                "{bad}"
            );
        }
        // Written for hub 1.15 it is refused as needing 1.16 (an older hub would call the key
        // unknown), and the words say what to change.
        let e = read(&APP.replace(
            "health =",
            "stop_with_app = true
health =",
        ))
        .unwrap_err();
        assert_eq!(e.id, ErrorId::ManifestHub, "{e}");
        assert!(e.to_string().contains("hub = \"1.16\""), "{e}");
        // Off at hub 1.15 is the same as absent: fine.
        assert!(read(&APP.replace(
            "health =",
            "stop_with_app = false
health ="
        ))
        .is_ok());
    }

    /// Spec v1.47: `stop = "end"` has the hub end the process it started. It needs hub 1.17, is
    /// the only word `stop` takes, runs no program of its own, and its absence changes nothing.
    #[test]
    fn stop_end_is_one_word_that_needs_hub_1_17() {
        let stop_line = r#"stop = [['%USERPROFILE%\.models\bin\tool.exe', "server", "stop"]]"#;
        assert!(APP.contains(stop_line));
        let with = |hub: &str, stop: &str| {
            read(
                &APP.replace("\"1.15\"", hub)
                    .replace(stop_line, &format!("stop = {stop}")),
            )
        };
        // A list of commands reads as before, at any hub that has the section.
        let m = read(APP).unwrap();
        assert!(!m.local_services[0].stop.ends_process());
        assert_eq!(m.local_services[0].stop.commands().len(), 1);
        // No stop at all is an empty list of commands, not "end".
        let m = read(&APP.replace(stop_line, "")).unwrap();
        assert!(!m.local_services[0].stop.ends_process());
        assert!(m.local_services[0].stop.commands().is_empty());
        // "end": no command, so it runs no program of its own and no stop program is named.
        let m = with("\"1.17\"", "\"end\"").unwrap();
        let s = &m.local_services[0];
        assert!(s.stop.ends_process());
        assert!(s.stop.commands().is_empty());
        assert_eq!(program_files(s), ["tool.exe"]);
        // Written for hub 1.16 or older it is refused as needing 1.17, with words that say what
        // to change; an older hub reads the `hub` field first and says it needs a newer one.
        for old in ["\"1.15\"", "\"1.16\""] {
            let e = with(old, "\"end\"").unwrap_err();
            assert_eq!(e.id, ErrorId::ManifestHub, "{e}");
            assert!(e.to_string().contains("hub = \"1.17\""), "{e}");
        }
        // Any other value is a data error that says what to write: another word, a different
        // case, a boolean, a number, a table, a list that holds a string.
        for bad in [
            "\"kill\"",
            "\"End\"",
            "\"\"",
            "true",
            "1",
            "{ end = true }",
            "[\"end\"]",
        ] {
            let e = with("\"1.17\"", bad).unwrap_err();
            assert_eq!(e.id, ErrorId::ManifestLocalService, "{bad}: {e}");
            assert!(e.to_string().contains("stop = \"end\""), "{bad}: {e}");
        }
    }

    #[test]
    fn programs_are_absolute_exes() {
        assert!(program_ok(r"%USERPROFILE%\.lmstudio\bin\lms.exe"));
        assert!(program_ok(r"%userprofile%\.lmstudio\bin\lms.exe"));
        assert!(program_ok(r"C:\Program Files\Ollama\ollama.exe"));
        assert!(!program_ok(r"lms.exe"));
        assert!(!program_ok(r"%TEMP%\x.exe"));
        assert!(!program_ok(r"%USERPROFILE%\..\x.exe"));
        assert!(!program_ok(r"%USERPROFILE%x.exe"));
        assert!(!program_ok(r"C:\x\run.bat"));
        assert!(!program_ok(r"C:/x/x.exe"));
        assert!(!program_ok(r"\\server\share\x.exe"));
        assert!(!program_ok(r"C:\x\%PATH%\x.exe"));
    }

    #[test]
    fn shells_and_folders_an_app_can_write_are_never_programs() {
        for shell in LOCAL_SERVICE_SHELLS {
            assert!(!program_ok(&format!(r"C:\tools\{shell}.exe")), "{shell}");
        }
        assert!(!program_ok(r"D:\tools\CMD.EXE"));
        assert!(!program_ok(r"C:\Program Files\PowerShell\7\pwsh.exe"));
        assert!(
            program_ok(r"C:\tools\bashful.exe"),
            "a name, not a part of one"
        );
        assert!(!program_ok(
            r"%LOCALAPPDATA%\Hideout\modules\org.example.bench\1.0.0\data\x.exe"
        ));
        assert!(!program_ok(r"%localappdata%\packages\some.app\x.exe"));
        assert!(!program_ok(
            r"C:\Users\me\AppData\Local\Hideout\modules\x\1.0.0\data\x.exe"
        ));
        assert!(program_ok(r"%LOCALAPPDATA%\Programs\Ollama\ollama.exe"));
    }

    /// Security re-check of #1765: Windows' own programs can start any other from their
    /// arguments (conhost, forfiles, schtasks, msiexec), and `%` in an argument could expand.
    #[test]
    fn windows_own_programs_and_percent_in_arguments_are_refused() {
        for launcher in ["conhost", "forfiles", "schtasks", "msiexec"] {
            assert!(
                !program_ok(&format!(r"C:\Windows\System32\{launcher}.exe")),
                "{launcher}"
            );
        }
        assert!(!program_ok(r"D:\WINDOWS\SysWOW64\msiexec.exe"));
        assert!(!program_ok(r"C:\Windows\x.exe"));
        assert!(
            program_ok(r"C:\Windowsish\x.exe"),
            "a folder, not a part of one"
        );
        let with = |arg: &str| {
            read(&APP.replace("\"daemon\", \"up\"", &format!("\"daemon\", \"{arg}\"")))
                .map(|_| ())
                .map_err(|e| e.id)
        };
        assert_eq!(with("up"), Ok(()));
        assert_eq!(with("%COMSPEC%"), Err(ErrorId::ManifestLocalService));
        assert_eq!(with("a%b"), Err(ErrorId::ManifestLocalService));
    }

    #[test]
    fn the_permission_names_every_program_file_start_and_stop() {
        let m = read(APP).unwrap();
        let s = &m.local_services[0];
        assert_eq!(program_files(s), ["tool.exe"]);
        assert_eq!(programs(s).len(), 3);
        let two = read(&APP.replace(
            r"stop = [['%USERPROFILE%\.models\bin\tool.exe'",
            r"stop = [['%PROGRAMFILES%\Stopper\stopper.exe'",
        ))
        .unwrap();
        assert_eq!(
            program_files(&two.local_services[0]),
            ["tool.exe", "stopper.exe"]
        );
        assert!(two
            .describe_permission(&Permission::LocalService("model-server".into()))
            .starts_with("start Model Server (tool.exe and stopper.exe) on this PC"));
        assert_eq!(
            crate::permission::local_service_words(
                "S",
                &["a.exe", "b.exe", "c.exe"],
                "Bench",
                false
            ),
            "start S (a.exe, b.exe and c.exe) on this PC when it needs it. It runs outside \
             Bench's limits and can keep running after Bench closes. Hideout stops it only if \
             Hideout started it"
        );
        // `stop = "end"` (v1.47) adds the one sentence, and only for it.
        assert_eq!(
            crate::permission::local_service_words("S", &["a.exe"], "Bench", true),
            "start S (a.exe) on this PC when it needs it. It runs outside Bench's limits and can \
             keep running after Bench closes. Hideout stops it only if Hideout started it. \
             When Bench no longer needs it, Hideout stops it at once, like End task in Task Manager, so it gets no chance to save first"
        );
    }

    #[test]
    fn a_leading_variable_is_expanded_from_the_hub() {
        let var = |n: &str| (n == "USERPROFILE").then(|| r"C:\Users\me\".to_string());
        assert_eq!(
            expand_program(r"%UserProfile%\.lmstudio\bin\lms.exe", &var).as_deref(),
            Some(r"C:\Users\me\.lmstudio\bin\lms.exe")
        );
        assert_eq!(expand_program(r"%LOCALAPPDATA%\x.exe", &var), None);
        let relative = |_: &str| Some("here".to_string());
        assert_eq!(expand_program(r"%USERPROFILE%\x.exe", &relative), None);
        assert_eq!(
            expand_program(r"D:\x\y.exe", &var).as_deref(),
            Some(r"D:\x\y.exe")
        );
    }
}
