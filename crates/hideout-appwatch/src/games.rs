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
    /// Lower case words.
    not_games: Vec<String>,
}

fn norm(path: &str) -> String {
    let mut p = path.trim().replace('/', "\\").to_ascii_lowercase();
    while p.ends_with('\\') {
        p.pop();
    }
    p
}

impl GameList {
    /// The built-in list.
    pub fn shipped() -> GameList {
        GameList::parse(SHIPPED).expect("the built-in games.toml is valid")
    }

    /// Reads a games file. Every line it can't use is a refusal of the whole file.
    pub fn parse(text: &str) -> Result<GameList, String> {
        let table: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| format!("it isn't valid ({})", e.message()))?;
        if let Some(k) = table.keys().find(|k| *k != "games" && *k != "not_games") {
            return Err(format!(
                "it has a line '{k}' the app doesn't know; only games and not_games are allowed"
            ));
        }
        let strings = |key: &str| -> Result<Vec<String>, String> {
            match table.get(key) {
                None => Ok(Vec::new()),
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
        for f in strings("games")? {
            let n = norm(&f);
            let b = n.as_bytes();
            let drive = b.len() > 3 && b[0].is_ascii_alphabetic() && &n[1..3] == ":\\";
            if !drive {
                return Err(format!(
                    "'{f}' isn't a folder on a drive; write the full path, such as 'D:\\Games\\Example Game'"
                ));
            }
            if n.contains("..") || n.contains('*') || n.contains('?') || n.contains("\\\\") {
                return Err(format!(
                    "'{f}' has '..', a wildcard or an empty part; write the plain folder path"
                ));
            }
            folders.push(n);
        }
        let mut not_games = Vec::new();
        for w in strings("not_games")? {
            let w = w.trim().to_ascii_lowercase();
            if w.is_empty() || w.contains(['\\', '/']) {
                return Err(
                    "a not_games word must be part of a file name, with no folder in it".into(),
                );
            }
            not_games.push(w);
        }
        Ok(GameList { folders, not_games })
    }

    /// This list with `more` added.
    pub fn with(mut self, more: GameList) -> GameList {
        for f in more.folders {
            if !self.folders.contains(&f) {
                self.folders.push(f);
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
        let text = match std::fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(refused(&file, &format!("it can't be read ({e})")));
            }
        };
        GameList::parse(&text)
            .map(Some)
            .map_err(|why| refused(&file, &why))
    }

    /// What the hub uses: the built-in list, plus the user's file when it is good. A bad file
    /// is logged with what to do, and the built-in list is used alone.
    pub fn load(home: &Path) -> GameList {
        match GameList::user(home) {
            Ok(Some(user)) => GameList::shipped().with(user),
            Ok(None) => GameList::shipped(),
            Err(line) => {
                log::warn!("appwatch: {line}");
                GameList::shipped()
            }
        }
    }

    /// Whether a process with this exe path is a game.
    pub fn is_game(&self, exe_path: &str) -> bool {
        let p = norm(exe_path);
        let file = p.rsplit('\\').next().unwrap_or(&p);
        if self.not_games.iter().any(|w| file.contains(w.as_str())) {
            return false;
        }
        self.folders.iter().any(|f| {
            p.len() > f.len() && p.starts_with(f.as_str()) && p.as_bytes()[f.len()] == b'\\'
        })
    }
}

/// The one line for a games file that isn't used.
fn refused(file: &Path, why: &str) -> String {
    format!(
        "The games list {} isn't used: {why}. The app uses its built-in list only. \
         Fix that line or delete the file, then restart the app.",
        file.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARKOV: &str = r"C:\Program Files (x86)\Steam\steamapps\common\Escape from Tarkov";

    #[test]
    fn the_built_in_list_has_the_two_decided_games() {
        let l = GameList::shipped();
        assert!(l.is_game(&format!(r"{TARKOV}\EscapeFromTarkov.exe")));
        assert!(l.is_game(&format!(r"{TARKOV} Arena\EscapeFromTarkovArena.exe")));
        // Any depth, any case, either slash.
        assert!(l.is_game(&format!("{}/SHADERS/x.exe", TARKOV.to_uppercase())));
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
            "nothing is taken away"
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
        std::fs::write(dir.join(FILE), "games = ['Games']").unwrap();
        let line = GameList::user(&dir).unwrap_err();
        assert!(
            line.contains("isn't used")
                && line.contains("delete the file")
                && line.contains("restart the app"),
            "{line}"
        );
        assert_eq!(GameList::load(&dir), GameList::shipped());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
