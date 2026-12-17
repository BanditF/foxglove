// SPDX-License-Identifier: MIT
//! The games list (contract section 8.8, v1.42): data, not code. A process is a game when its
//! exe lies inside one of the listed folders and its file name has none of the `not_games` words.
//! Pure: no I/O but the optional user file, so the matching is tested without a window.
//!
//! The built-in list is `games.toml` in this crate; the user's own `games.toml` in the hub's
//! folder adds to it. A user file that can't be used is refused whole, with one plain line, and
//! the built-in list stays in force.

use std::path::Path;

/// The built-in list.
const SHIPPED: &str = include_str!("../games.toml");
/// The user's file, in the hub's folder.
pub const FILE: &str = "games.toml";

/// The folders and words that decide what a game is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameList {
    /// Normalised: lower case, `\`, no trailing `\`.
    folders: Vec<String>,
    /// The name of each folder, as the line wrote it: its last part (`Escape from Tarkov`).
    labels: Vec<String>,
    /// Lower case words.
    not_games: Vec<String>,
}

/// The last folder of a `games` line, in the case the line wrote it: the game's name.
fn label(path: &str) -> String {
    let p = path.trim().replace('/', "\\");
    p.trim_end_matches('\\')
        .rsplit('\\')
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

fn norm(path: &str) -> String {
    let mut p = path.trim().replace('/', "\\").to_ascii_lowercase();
    while p.ends_with('\\') {
        p.pop();
    }
    p
}

/// The most a games file may hold: bytes, `games` lines, `not_games` words.
const MAX_BYTES: u64 = 64 * 1024;
const MAX_GAMES: usize = 256;
const MAX_WORDS: usize = 64;

/// A user's text as the log may echo it: control characters (a forged log line) become `?`.
fn show(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .take(80)
        .collect()
}

/// Whether `n` (normalised) is too broad or too plain to name a game's folder.
fn too_broad(n: &str) -> bool {
    let b = n.as_bytes();
    // Bytes, never a string slice: the line may hold any character.
    let drive = b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    if !drive {
        return true;
    }
    let parts: Vec<&str> = n[3..].split('\\').collect();
    let first = parts[0];
    // A bare Program Files, ProgramData or Windows folder, or a user's own profile folder, would
    // make ordinary programs games.
    parts.len() < 2 || first == "windows" || (first == "users" && parts.len() < 3)
}

impl GameList {
    /// The built-in list.
    pub fn shipped() -> GameList {
        GameList::parse(SHIPPED).expect("the built-in games.toml is valid")
    }

    /// Reads a games file. Every line it can't use is a refusal of the whole file.
    pub fn parse(text: &str) -> Result<GameList, String> {
        if text.len() as u64 > MAX_BYTES {
            return Err("it is longer than 64 KiB".into());
        }
        let table: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| format!("it isn't valid ({})", show(e.message())))?;
        if let Some(k) = table.keys().find(|k| *k != "games" && *k != "not_games") {
            return Err(format!(
                "it has a line '{}' Hideout doesn't know; only games and not_games are allowed",
                show(k)
            ));
        }
        let strings = |key: &str, max: usize| -> Result<Vec<String>, String> {
            match table.get(key) {
                None => Ok(Vec::new()),
                Some(toml::Value::Array(a)) if a.len() > max => {
                    Err(format!("{key} has more than {max} lines"))
                }
                Some(toml::Value::Array(a)) => a
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .map(str::to_string)
                            .ok_or_else(|| format!("{key} must be a list of text in quotes"))
                    })
                    .collect(),
                Some(_) => Err(format!("{key} must be a list of text in quotes")),
            }
        };
        let mut folders = Vec::new();
        let mut labels = Vec::new();
        for f in strings("games", MAX_GAMES)? {
            let n = norm(&f);
            if too_broad(&n) {
                return Err(format!(
                    "'{}' isn't a folder of one game; write the full path, at least two folders \
                     deep, such as 'D:\\Games\\Example Game'",
                    show(&f)
                ));
            }
            if n.split('\\').any(|c| c.is_empty() || c == "." || c == "..")
                || n.contains(['*', '?'])
            {
                return Err(format!(
                    "'{}' has '.', '..', a wildcard or an empty part; write the plain folder path",
                    show(&f)
                ));
            }
            folders.push(n);
            labels.push(label(&f));
        }
        let mut not_games = Vec::new();
        for w in strings("not_games", MAX_WORDS)? {
            let w = w.trim().to_ascii_lowercase();
            if w.chars().count() < 4 || w.contains(['\\', '/', '.']) {
                return Err(format!(
                    "the not_games word '{}' must be at least four letters of a file name, \
                     with no folder and no dot in it",
                    show(&w)
                ));
            }
            not_games.push(w);
        }
        Ok(GameList {
            folders,
            labels,
            not_games,
        })
    }

    /// This list with `more` added.
    pub fn with(mut self, more: GameList) -> GameList {
        for (f, l) in more.folders.into_iter().zip(more.labels) {
            if !self.folders.contains(&f) {
                self.folders.push(f);
                self.labels.push(l);
            }
        }
        for w in more.not_games {
            if !self.not_games.contains(&w) {
                self.not_games.push(w);
            }
        }
        self
    }

    /// The built-in list plus `home`'s `games.toml`. A file that can't be used is refused whole;
    /// the `Err` is the plain line for the log, and the built-in list is what to use.
    pub fn user(home: &Path) -> Result<Option<GameList>, String> {
        let file = home.join(FILE);
        let f = match std::fs::File::open(&file) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(refused(&file, &format!("it can't be read ({e})")));
            }
        };
        // At most one byte over the cap is read, so a huge file never fills memory.
        let mut bytes = Vec::new();
        let read =
            std::io::Read::read_to_end(&mut std::io::Read::take(f, MAX_BYTES + 1), &mut bytes);
        if let Err(e) = read {
            return Err(refused(&file, &format!("it can't be read ({e})")));
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| refused(&file, "it is longer than 64 KiB or isn't plain text"))?;
        GameList::parse(&text)
            .map(Some)
            .map_err(|why| refused(&file, &why))
    }

    /// What the hub uses: the built-in list, plus the user's file when it is good. A bad file
    /// is logged with what to do, and the built-in list is used alone.
    pub fn load(home: &Path) -> GameList {
        // A bug in reading the user's file must never keep the hub from starting.
        match std::panic::catch_unwind(|| GameList::user(home)) {
            Ok(Ok(Some(user))) => GameList::shipped().with(user),
            Ok(Ok(None)) => GameList::shipped(),
            Ok(Err(line)) => {
                log::warn!("appwatch: {line}");
                GameList::shipped()
            }
            Err(_) => {
                log::warn!("appwatch: the games list could not be read; Hideout uses its built-in list only.");
                GameList::shipped()
            }
        }
    }

    /// Whether a process with this exe path is a game.
    pub fn is_game(&self, exe_path: &str) -> bool {
        self.matched(exe_path).is_some()
    }

    /// The name of the game a process with this exe path is: the last folder of the `games`
    /// line it matched (the deepest line, when lines nest), as the line wrote it. `None` when
    /// it is no game.
    pub fn game_name(&self, exe_path: &str) -> Option<String> {
        self.matched(exe_path).map(|i| self.labels[i].clone())
    }

    /// The line `exe_path` matched: the longest folder that holds it, unless a `not_games` word
    /// is in the file name.
    fn matched(&self, exe_path: &str) -> Option<usize> {
        let p = norm(exe_path);
        let file = p.rsplit('\\').next().unwrap_or(&p);
        if self.not_games.iter().any(|w| file.contains(w.as_str())) {
            return None;
        }
        self.folders
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                p.len() > f.len() && p.starts_with(f.as_str()) && p.as_bytes()[f.len()] == b'\\'
            })
            .max_by_key(|(_, f)| f.len())
            .map(|(i, _)| i)
    }
}

/// The one line for a games file that isn't used.
fn refused(file: &Path, why: &str) -> String {
    format!(
        "The games list {} isn't used: {why}. Hideout uses its built-in list only. \
         Fix that line or delete the file, then restart Hideout.",
        file.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARKOV: &str = r"C:\Program Files (x86)\Steam\steamapps\common\Escape from Tarkov";

    const STEAM: &str = r"C:\Program Files (x86)\Steam\steamapps\common";

    #[test]
    fn the_built_in_list_holds_exactly_the_decided_games_and_no_non_games() {
        let l = GameList::shipped();
        let want: Vec<String> = [
            "Escape from Tarkov",
            "Escape from Tarkov Arena",
            "Arc Raiders",
            "Call of Duty HQ",
            "Deep Rock Galactic",
            "Destiny 2",
            "Rust",
            "ZERO Sievert",
            "Zenless Zone Zero",
        ]
        .iter()
        .map(|n| norm(&format!(r"{STEAM}\{n}")))
        .collect();
        assert_eq!(l.folders, want, "exactly these, in this order");
        for g in &want {
            assert!(l.is_game(&format!(r"{g}\Game.exe")), "{g}");
        }
        for not in [
            "BsgLauncher",
            "TarkovTools",
            "Project Zomboid Modding Tools",
            "wallpaper_engine",
            "Steamworks Shared",
            "Steam Controller Configs",
        ] {
            assert!(!l.is_game(&format!(r"{STEAM}\{not}\{not}.exe")), "{not}");
            assert!(!l
                .folders
                .iter()
                .any(|f| f.ends_with(&not.to_ascii_lowercase())));
        }
    }

    #[test]
    fn the_built_in_list_has_the_two_tarkov_games() {
        let l = GameList::shipped();
        assert!(l.is_game(&format!(r"{TARKOV}\EscapeFromTarkov.exe")));
        assert!(l.is_game(&format!(r"{TARKOV} Arena\EscapeFromTarkovArena.exe")));
        // Any depth, any case, either slash.
        assert!(l.is_game(&format!("{}/SHADERS/x.exe", TARKOV.to_uppercase())));
    }

    /// B1: a line with any character in any place is refused or taken, never a panic.
    #[test]
    fn non_ascii_lines_are_refused_not_a_panic() {
        for bad in [
            "games = ['a\u{20ac}x']",
            "games = ['\u{e9}:\\x']",
            "games = ['a\u{1f600}']",
            "games = ['\u{20ac}\u{20ac}\u{20ac}\u{20ac}']",
            "games = ['D:\u{20ac}\\a\\b']",
            "not_games = ['\u{20ac}\u{20ac}']",
        ] {
            assert!(GameList::parse(bad).is_err(), "{bad}");
        }
        // A real non-ASCII folder is fine.
        let l = GameList::parse("games = ['D:\\Spiele\\Gr\u{fc}n Spiel']").unwrap();
        assert!(l.is_game("D:\\Spiele\\Gr\u{fc}n Spiel\\x.exe"));
    }

    /// S1 and S4: size, count, broad roots and tiny words.
    #[test]
    fn limits_broad_roots_and_tiny_words_are_refused() {
        let many: String = (0..257).map(|i| format!("'D:\\G\\{i}',")).collect();
        assert!(GameList::parse(&format!("games = [{many}]")).is_err());
        let words: String = (0..65).map(|i| format!("'word{i}',")).collect();
        assert!(GameList::parse(&format!("not_games = [{words}]")).is_err());
        assert!(GameList::parse(&format!("# {}\ngames = []", "x".repeat(70_000))).is_err());
        for bad in [
            "games = ['C:\\Windows']",
            "games = ['C:\\Windows\\System32']",
            "games = ['C:\\Program Files']",
            "games = ['C:\\Program Files (x86)']",
            "games = ['C:\\ProgramData']",
            "games = ['C:\\Users']",
            "games = ['C:\\Users\\me']",
            "games = ['D:\\Games']",
            "games = ['D:\\Games\\.\\x']",
            "not_games = ['e']",
            "not_games = ['exe']",
            "not_games = ['.exe']",
        ] {
            assert!(GameList::parse(bad).is_err(), "{bad}");
        }
        for ok in [
            "games = ['D:\\Games\\Vol..2']",
            "games = ['C:\\Program Files\\Foo']",
            "games = ['C:\\Users\\me\\Games']",
        ] {
            assert!(GameList::parse(ok).is_ok(), "{ok}");
        }
        // A word can keep a program out, never remove a folder.
        let l = GameList::shipped().with(GameList::parse("not_games = ['tarkov']").unwrap());
        assert!(!l.is_game(&format!(r"{TARKOV}\EscapeFromTarkov.exe")));
        assert!(l.folders.contains(&norm(TARKOV)));
    }

    #[test]
    fn a_log_line_cannot_be_forged_by_the_file() {
        let err = GameList::parse("games = [\"a\\nHACK: forged\"]").unwrap_err();
        assert!(!err.contains('\n'), "{err:?}");
    }

    #[test]
    fn a_launcher_alone_is_not_a_game() {
        let l = GameList::shipped();
        assert!(!l
            .is_game(r"C:\Program Files (x86)\Steam\steamapps\common\BsgLauncher\BsgLauncher.exe"));
        // Also a launcher that sits inside a game folder.
        assert!(!l.is_game(&format!(r"{TARKOV}\BsgLauncher.exe")));
        // A folder that only starts like a game folder is another folder.
        assert!(!l.is_game(&format!(r"{TARKOV}Extra\x.exe")));
    }

    #[test]
    fn helpers_inside_a_game_folder_are_not_games() {
        let l = GameList::shipped();
        for helper in [
            "UnityCrashHandler64.exe",
            "steamwebhelper.exe",
            "GameOverlayUI.exe",
            "steam.exe",
            "vc_redist.x64.exe",
            "CrashReporter.exe",
        ] {
            assert!(!l.is_game(&format!(r"{TARKOV}\{helper}")), "{helper}");
        }
        assert!(!l.is_game(r"C:\Program Files (x86)\Steam\steam.exe"));
        assert!(!l.is_game(
            r"C:\Program Files (x86)\Steam\steamapps\common\wallpaper_engine\wallpaper64.exe"
        ));
    }

    #[test]
    fn a_user_file_adds_and_a_bad_one_is_refused_with_what_to_do() {
        let l = GameList::shipped().with(
            GameList::parse("games = ['D:\\Games\\Example Game']\nnot_games = ['Patcher']")
                .unwrap(),
        );
        assert!(l.is_game(r"d:\games\example game\ex.exe"));
        assert!(!l.is_game(r"D:\Games\Example Game\Patcher.exe"));
        assert!(
            l.is_game(&format!(r"{TARKOV}\EscapeFromTarkov.exe")),
            "the built-in folders stay"
        );
        for bad in [
            "games = 'D:\\Games'",
            "games = ['Games']",
            "games = ['C:\\']",
            "games = ['D:\\Games\\..\\Windows']",
            "games = ['D:\\*']",
            "not_games = ['a\\b']",
            "extra = 1",
            "games = [",
        ] {
            assert!(GameList::parse(bad).is_err(), "{bad}");
        }
        let dir = crate::scratch::temp_dir().join(format!("hideout-games-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(GameList::user(&dir), Ok(None));
        // A huge file is refused by its first 64 KiB, not read whole.
        std::fs::write(dir.join(FILE), vec![b'#'; 200_000]).unwrap();
        assert!(GameList::user(&dir)
            .unwrap_err()
            .contains("restart Hideout"));
        assert_eq!(GameList::load(&dir), GameList::shipped());
        std::fs::write(dir.join(FILE), "games = ['Games']").unwrap();
        let line = GameList::user(&dir).unwrap_err();
        assert!(
            line.contains("isn't used")
                && line.contains("delete the file")
                && line.contains("restart Hideout"),
            "{line}"
        );
        assert_eq!(GameList::load(&dir), GameList::shipped());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
