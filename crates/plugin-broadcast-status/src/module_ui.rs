//! OBS's Hideout tile and page (docs/hideout-plugin-modules-ux.md). It only listens, so the
//! tile has no Start or Stop: only "How to" while OBS can't be reached, "Enter password", and
//! "How to allow" while Hideout doesn't let it connect to OBS or read the saved password
//! (#1534). "Try again", on the "Needs password" page and on both "How to allow it" pages, asks
//! again, since Hideout gives a running app what was just allowed (#1558); nothing is asked on
//! a timer. A
//! "Try again" that is still refused says how to start the app again. On a port other than
//! [`LISTED_PORT`], a refused connection says "How to fix" instead, with no "Try again".

use foxglove_plugin::ui::{self, Button, Press, Tile};
use serde_json::{json, Value};

use crate::obs::Status;

/// OBS's usual port, and the one the app files list `net.connect` for: the only one Hideout
/// can allow.
pub const LISTED_PORT: u16 = 4455;
/// The node of the page's "Try again" button.
pub const RETRY: &str = "retry";
/// "Try again" while Hideout doesn't let this app read the password.
const STILL_NOT_ALLOWED: &str = "Can't read the password. Allow “Keep its own secrets” for OBS \
     on the Apps page, then press Try again. If you already allowed it, on the Apps page open \
     More actions on OBS's row, choose Turn off, then choose Turn on. This doesn't close OBS or \
     stop a stream or recording.";
/// "Try again" when reading the password failed for another reason.
const NOT_READ: &str = "Couldn't read the password. Press Try again.";
/// The log's line for [`Link::NotAllowed`].
pub const NOT_ALLOWED_LOG: &str =
    "not allowed to read the password: allow \"Keep its own secrets\" for OBS in Hideout, \
     then press Try again on OBS's page";
const ALLOW_STEPS: &str = "If you already allowed it, start at step 6.\n\
    1. In Hideout, open Apps.\n\
    2. Under “OBS · Permissions”, press Change….\n\
    3. If you don't see “Keep its own secrets”, press Show.\n\
    4. Tick “Keep its own secrets” if it isn't ticked.\n\
    5. Press the Allow button at the bottom.\n\
    6. Come back to this page and press Try again.";

#[cfg(test)]
thread_local! {
    /// A port counted as listed on this thread besides [`LISTED_PORT`]: hub_test.rs's stand-in.
    pub static ALSO_LISTED: std::cell::Cell<Option<u16>> = const { std::cell::Cell::new(None) };
}

/// Whether the app files list `net.connect` for `port`, so Hideout can allow it.
fn listed(port: u16) -> bool {
    #[cfg(test)]
    {
        if ALSO_LISTED.get() == Some(port) {
            return true;
        }
    }
    port == LISTED_PORT
}

/// The log's line for [`Link::CantConnect`], for the `port` in use.
pub fn cant_connect_log(port: u16) -> String {
    if !listed(port) {
        return format!(
            "not allowed to connect to OBS on port {port}: Hideout can only allow port \
             {LISTED_PORT} for it; set OBS's Server Port to {LISTED_PORT} and remove --port \
             {port} from the run line in OBS's app file"
        );
    }
    format!(
        "not allowed to connect to OBS: allow \"Connect to 127.0.0.1 on port {port}\" for OBS \
         in Hideout, then press Try again on OBS's page"
    )
}

/// "Try again" while Hideout still refuses the connection to `port`.
fn still_cant_connect(port: u16) -> String {
    format!(
        "Can't connect to OBS. Allow “Connect to 127.0.0.1 on port {port}” for OBS on the Apps \
         page, then press Try again. If you already allowed it, on the Apps page open More \
         actions on OBS's row, choose Turn off, then choose Turn on. This doesn't close OBS or \
         stop a stream or recording."
    )
}

/// How to allow the connection to `port`, the one in use.
fn connect_steps(port: u16) -> String {
    format!(
        "If you already allowed it, start at step 6.\n\
         1. In Hideout, open Apps.\n\
         2. Under “OBS · Permissions”, press Change….\n\
         3. Tick “Connect to 127.0.0.1 on port {port}”.\n\
         4. Tick “I understand” under it.\n\
         5. Press the Allow button at the bottom.\n\
         6. Come back to this page and press Try again."
    )
}

/// How to get back to [`LISTED_PORT`] from a `port` Hideout can't allow.
fn fix_steps(port: u16) -> String {
    format!(
        "OBS was started with port {port}, but Hideout can only allow port {LISTED_PORT} for it.\n\
         1. In OBS, open Tools > WebSocket Server Settings.\n\
         2. Set Server Port to {LISTED_PORT}.\n\
         3. In Hideout, open OBS's app file and remove “--port {port}” from its run line.\n\
         4. On Hideout's Apps page, open More actions on OBS's row and choose Turn off.\n\
         5. Choose Turn on. This doesn't close OBS or stop a stream or recording."
    )
}

/// Where the link to OBS stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    /// OBS isn't open (the app watch says so).
    Closed,
    /// OBS is open but its WebSocket server didn't answer.
    Unreachable,
    /// Hideout doesn't let this app connect to OBS.
    CantConnect,
    /// OBS refused the password, or asks for one and none is set.
    NeedsPassword,
    /// OBS asks for a password and Hideout doesn't let this app read the saved one.
    NotAllowed,
    /// "Try again" read the password; the connection attempt follows.
    Connecting,
    On(Status),
}

impl Link {
    /// Whether the page has the "Try again" button; `port` is where OBS is expected.
    pub fn offers_retry(&self, port: u16) -> bool {
        match self {
            Link::NeedsPassword | Link::NotAllowed => true,
            Link::CantConnect => listed(port),
            _ => false,
        }
    }
}

/// What reading the saved password again came to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Read {
    /// Read, whether or not one is saved.
    Allowed,
    /// Hideout refused it: not allowed.
    Denied,
    Failed,
}

/// Where the link stands once a connection got OBS's status, or ended for `why` before another
/// try. `denied`: Hideout refused this connection's read of the password.
pub fn link_after(ended: Result<&Status, &str>, denied: bool) -> Link {
    match ended {
        Ok(status) => Link::On(status.clone()),
        // Both of OBS's password answers say "password" (obs.rs).
        Err(why) if why.contains("password") && denied => Link::NotAllowed,
        Err(why) if why.contains("password") => Link::NeedsPassword,
        Err(_) => Link::Unreachable,
    }
}

/// The answer to "Try again" where it reads the password: what to show next, or the refusal
/// Hideout shows with the page unchanged. `obs_open`: whether OBS has a window open, if the app
/// watch can say.
pub fn retry(read: Read, obs_open: Option<bool>) -> Result<Link, &'static str> {
    match read {
        Read::Denied => Err(STILL_NOT_ALLOWED),
        Read::Failed => Err(NOT_READ),
        Read::Allowed => Ok(trying(obs_open)),
    }
}

/// The same on a refused connection to `port`; `refused`: Hideout still refuses it.
pub fn retry_connect(refused: bool, port: u16, obs_open: Option<bool>) -> Result<Link, String> {
    if refused {
        return Err(still_cant_connect(port));
    }
    Ok(trying(obs_open))
}

/// What a "Try again" that was let through shows.
fn trying(obs_open: Option<bool>) -> Link {
    match obs_open {
        Some(false) => Link::Closed,
        _ => Link::Connecting,
    }
}

/// The tile for `link`; `port` is where OBS is expected.
pub fn tile(link: &Link, port: u16) -> Tile {
    match link {
        Link::Closed => Tile {
            value: "OBS isn't open".into(),
            tone: "off",
            sub: Some("Shows here when you open it".into()),
            ..Tile::default()
        },
        Link::Unreachable => Tile {
            value: "Can't reach OBS".into(),
            tone: "attention",
            sub: Some("Turn on its WebSocket server".into()),
            button: Some(Button::new("How to", Press::Opens("page#connect"))),
            ..Tile::default()
        },
        Link::CantConnect => {
            let (sub, button) = if listed(port) {
                let sub = format!("Allow “Connect to 127.0.0.1 on port {port}” in Hideout");
                (sub, "How to allow")
            } else {
                let sub = format!("Port {port} can't be allowed. Use port {LISTED_PORT}");
                (sub, "How to fix")
            };
            Tile {
                value: "Can't connect to OBS".into(),
                tone: "attention",
                sub: Some(sub),
                button: Some(Button::new(button, Press::Opens("page#allow"))),
                ..Tile::default()
            }
        }
        Link::NeedsPassword => Tile {
            value: "Needs password".into(),
            tone: "attention",
            sub: Some("OBS asks for one".into()),
            button: Some(Button::new("Enter password", Press::Opens("settings"))),
            ..Tile::default()
        },
        Link::NotAllowed => Tile {
            value: "Can't read the password".into(),
            tone: "attention",
            sub: Some("Allow “Keep its own secrets” for OBS in Hideout".into()),
            button: Some(Button::new("How to allow", Press::Opens("page#allow"))),
            ..Tile::default()
        },
        Link::Connecting => Tile {
            value: "Connecting…".into(),
            tone: "neutral",
            ..Tile::default()
        },
        Link::On(s) => {
            let (value, tone) = match (s.streaming, s.recording, s.paused) {
                (true, true, _) => ("Live · Recording", "live"),
                (true, false, _) => ("Live", "live"),
                (false, true, true) => ("Recording paused", "attention"),
                (false, true, false) => ("Recording", "live"),
                (false, false, _) => ("Off air", "neutral"),
            };
            Tile {
                value: value.into(),
                tone,
                sub: s.scene.as_ref().map(|sc| format!("Scene: {sc}")),
                ..Tile::default()
            }
        }
    }
}

/// The tile and the page, for `ui.register`. Scene names are cut to fit the tile's text cap.
pub fn panels(link: &Link, port: u16) -> Vec<Value> {
    let mut t = tile(link, port);
    if let Some(sub) = &mut t.sub {
        if sub.len() > 60 {
            let mut end = 57;
            while !sub.is_char_boundary(end) {
                end -= 1;
            }
            sub.truncate(end);
            sub.push('…');
        }
    }
    let mut now = ui::now_section(&t, vec![]);
    // Announced when it changes, and where focus goes after "Try again".
    now["children"][0]["props"]["live"] = json!(true);
    let mut page = vec![now];
    let button = link.offers_retry(port).then(try_again);
    let allow = |title: &str, steps: &str, button: Option<Value>| {
        let mut children = vec![ui::markdown("allow-steps", steps)];
        children.extend(button);
        ui::section("allow", title, children)
    };
    match link {
        Link::NotAllowed => page.push(allow("How to allow it", ALLOW_STEPS, button)),
        Link::CantConnect if listed(port) => {
            page.push(allow("How to allow it", &connect_steps(port), button))
        }
        Link::CantConnect => page.push(allow("How to fix it", &fix_steps(port), button)),
        Link::Unreachable => page.push(connect(port, "\n\nHideout connects by itself.", None)),
        Link::NeedsPassword => page.push(connect(
            port,
            "\n5. Come back to this page and press Try again.",
            button,
        )),
        Link::Closed | Link::Connecting | Link::On(_) => {}
    }
    page.push(ui::section(
        "keyboard",
        "On your keyboard",
        vec![
            ui::label("keyboard-screen", "Info screen: REC or LIVE and the scene"),
            ui::label("keyboard-lights", "Lights: red while recording or live"),
        ],
    ));
    page.push(ui::section(
        "about",
        "About",
        vec![ui::markdown(
            "about-text",
            "Hideout only listens to OBS. It never starts, stops or switches anything.",
        )],
    ));
    vec![
        ui::panel("tile", "tile", "OBS", "video", t.tree()),
        ui::panel("page", "page", "OBS", "video", ui::column("page", page)),
    ]
}

/// "How to connect", with its last line and, while a password is missing, "Try again".
fn connect(port: u16, last: &str, button: Option<Value>) -> Value {
    let steps = format!(
        "1. In OBS, open Tools > WebSocket Server Settings.\n\
         2. Tick Enable WebSocket server.\n\
         3. Set Server Port to {port}.\n\
         4. If Enable Authentication is ticked, copy the password, then enter it in \
         Settings below.{last}"
    );
    let mut children = vec![ui::markdown("connect-steps", &steps)];
    children.extend(button);
    ui::section("connect", "How to connect", children)
}

fn try_again() -> Value {
    let mut button = ui::event_button(RETRY, "Try again");
    button["props"]["focus_after"] = json!("now-value");
    button
}

#[cfg(test)]
mod tests {
    use super::*;
    use hideout_contract::module::{Context, Module};

    fn status(streaming: bool, recording: bool, paused: bool) -> Status {
        Status {
            streaming,
            recording,
            paused,
            scene: Some("Gameplay".into()),
        }
    }

    /// The node `id` of `link`'s page.
    fn node(link: &Link, id: &str) -> Option<Value> {
        fn find<'a>(n: &'a Value, id: &str) -> Option<&'a Value> {
            if n["id"] == id {
                return Some(n);
            }
            n["children"].as_array()?.iter().find_map(|c| find(c, id))
        }
        find(&panels(link, 4455)[1]["tree"], id).cloned()
    }

    #[test]
    fn the_panels_match_the_hub_vectors() {
        let m = Module::parse(include_str!("../module.toml"), &Context::default()).unwrap();
        let declared: Vec<String> = m.panels.iter().map(|p| p.id.clone()).collect();
        let actions: Vec<String> = m.actions.iter().map(|a| a.decl.id.clone()).collect();
        let on = |s, r, p| Link::On(status(s, r, p));
        foxglove_plugin::ui::check_vectors(
            "broadcast-status.json",
            (&m.id, &m.name, &declared, &actions),
            vec![
                ("Off air", panels(&on(false, false, false), 4455)),
                ("Recording", panels(&on(false, true, false), 4455)),
                ("Recording paused", panels(&on(false, true, true), 4455)),
                ("Live", panels(&on(true, false, false), 4455)),
                ("Live and recording", panels(&on(true, true, false), 4455)),
                ("OBS closed", panels(&Link::Closed, 4455)),
                ("Can't reach", panels(&Link::Unreachable, 4455)),
                ("Needs password", panels(&Link::NeedsPassword, 4455)),
                ("Not allowed", panels(&Link::NotAllowed, 4455)),
                ("Can't connect", panels(&Link::CantConnect, 4455)),
                ("Connecting", panels(&Link::Connecting, 4455)),
            ],
        );
    }

    #[test]
    fn a_refused_read_is_not_allowed_only_when_obs_asks_for_the_password() {
        let password = "OBS asks for a password: set the OBS WebSocket password in the Plugins tab";
        let other = "the connection closed: refused";
        assert_eq!(link_after(Err(password), true), Link::NotAllowed);
        assert_eq!(link_after(Err(password), false), Link::NeedsPassword);
        assert_eq!(link_after(Err(other), true), Link::Unreachable);
        assert_eq!(link_after(Err(other), false), Link::Unreachable);
        // Authentication off: OBS connects and nothing is said about the password.
        let s = status(false, false, false);
        assert_eq!(link_after(Ok(&s), true), Link::On(s.clone()));
    }

    #[test]
    fn try_again_on_a_refused_connection_answers_both_ways() {
        for open in [Some(true), Some(false), None] {
            assert_eq!(
                retry_connect(true, 4455, open).unwrap_err(),
                "Can't connect to OBS. Allow “Connect to 127.0.0.1 on port 4455” for OBS on the \
                 Apps page, then press Try again. If you already allowed it, on the Apps page \
                 open More actions on OBS's row, choose Turn off, then choose Turn on. This \
                 doesn't close OBS or stop a stream or recording."
            );
        }
        assert_eq!(retry_connect(false, 4455, Some(true)), Ok(Link::Connecting));
        assert_eq!(retry_connect(false, 4455, None), Ok(Link::Connecting));
        assert_eq!(retry_connect(false, 4455, Some(false)), Ok(Link::Closed));
    }

    #[test]
    fn try_again_answers_each_way_the_read_can_go() {
        for open in [Some(true), Some(false), None] {
            assert_eq!(
                retry(Read::Denied, open),
                Err(
                    "Can't read the password. Allow “Keep its own secrets” for OBS on the Apps \
                     page, then press Try again. If you already allowed it, on the Apps page \
                     open More actions on OBS's row, choose Turn off, then choose Turn on. This \
                     doesn't close OBS or stop a stream or recording."
                )
            );
            assert_eq!(
                retry(Read::Failed, open),
                Err("Couldn't read the password. Press Try again.")
            );
        }
        assert_eq!(retry(Read::Allowed, Some(true)), Ok(Link::Connecting));
        assert_eq!(retry(Read::Allowed, None), Ok(Link::Connecting));
        assert_eq!(retry(Read::Allowed, Some(false)), Ok(Link::Closed));
    }

    #[test]
    fn not_allowed_says_how_to_allow_it() {
        let t = tile(&Link::NotAllowed, 4455);
        assert_eq!(t.value, "Can't read the password");
        let sub = "Allow “Keep its own secrets” for OBS in Hideout";
        assert_eq!(
            panels(&Link::NotAllowed, 4455)[0]["tree"]["children"][1]["props"]["text"],
            sub
        );
        assert_eq!(t.tone, "attention");
        assert_eq!(
            t.button,
            Some(Button::new("How to allow", Press::Opens("page#allow")))
        );
        let section = node(&Link::NotAllowed, "allow").expect("page#allow names a node");
        assert_eq!(section["props"]["title"], "How to allow it");
        assert_eq!(
            section["children"][0]["props"]["text"],
            "If you already allowed it, start at step 6.\n\
             1. In Hideout, open Apps.\n\
             2. Under “OBS · Permissions”, press Change….\n\
             3. If you don't see “Keep its own secrets”, press Show.\n\
             4. Tick “Keep its own secrets” if it isn't ticked.\n\
             5. Press the Allow button at the bottom.\n\
             6. Come back to this page and press Try again."
        );
        assert_eq!(section["children"].as_array().unwrap().len(), 2);
        assert_eq!(section["children"][1]["id"], RETRY);
        assert_eq!(
            NOT_ALLOWED_LOG,
            "not allowed to read the password: allow \"Keep its own secrets\" for OBS in \
             Hideout, then press Try again on OBS's page"
        );
        assert!(node(&Link::NotAllowed, "connect").is_none());
        let t = tile(&Link::Connecting, 4455);
        assert_eq!(
            (t.value.as_str(), t.tone, t.sub, t.button),
            ("Connecting…", "neutral", None, None)
        );
    }

    #[test]
    fn a_refused_connection_says_how_to_allow_it() {
        let t = tile(&Link::CantConnect, 4455);
        assert_eq!(t.value, "Can't connect to OBS");
        assert_eq!(t.tone, "attention");
        // Whole on the tile, which cuts a longer line.
        let sub = "Allow “Connect to 127.0.0.1 on port 4455” in Hideout";
        assert_eq!(
            panels(&Link::CantConnect, 4455)[0]["tree"]["children"][1]["props"]["text"],
            sub
        );
        assert_eq!(
            t.button,
            Some(Button::new("How to allow", Press::Opens("page#allow")))
        );
        let section = node(&Link::CantConnect, "allow").expect("page#allow names a node");
        assert_eq!(section["props"]["title"], "How to allow it");
        assert_eq!(
            section["children"][0]["props"]["text"],
            "If you already allowed it, start at step 6.\n\
             1. In Hideout, open Apps.\n\
             2. Under “OBS · Permissions”, press Change….\n\
             3. Tick “Connect to 127.0.0.1 on port 4455”.\n\
             4. Tick “I understand” under it.\n\
             5. Press the Allow button at the bottom.\n\
             6. Come back to this page and press Try again."
        );
        assert_eq!(section["children"].as_array().unwrap().len(), 2);
        assert_eq!(section["children"][1]["id"], RETRY);
        assert!(node(&Link::CantConnect, "connect").is_none());
        assert_eq!(
            cant_connect_log(4455),
            "not allowed to connect to OBS: allow \"Connect to 127.0.0.1 on port 4455\" for OBS in \
             Hideout, then press Try again on OBS's page"
        );
    }

    #[test]
    fn the_app_files_list_the_port_hideout_can_allow() {
        let listed = format!("\"net.connect:127.0.0.1:{LISTED_PORT}\"");
        for file in [
            include_str!("../module.toml"),
            include_str!("../plugin.toml"),
        ] {
            assert!(file.contains(&listed), "{file}");
            assert_eq!(file.matches("\"net.connect:").count(), 1, "{file}");
        }
    }

    #[test]
    fn another_port_says_how_to_get_back_to_the_listed_one() {
        let t = tile(&Link::CantConnect, 4460);
        assert_eq!(t.value, "Can't connect to OBS");
        assert_eq!(t.tone, "attention");
        assert_eq!(
            t.button,
            Some(Button::new("How to fix", Press::Opens("page#allow")))
        );
        let page = panels(&Link::CantConnect, 4460);
        assert_eq!(
            page[0]["tree"]["children"][1]["props"]["text"],
            "Port 4460 can't be allowed. Use port 4455"
        );
        // Whole on the tile with the longest port.
        let longest = tile(&Link::CantConnect, u16::MAX).sub.unwrap();
        assert!(longest.len() <= 44, "{longest}");
        let section = &page[1]["tree"]["children"][1];
        assert_eq!(section["id"], "allow");
        assert_eq!(section["props"]["title"], "How to fix it");
        assert_eq!(
            section["children"][0]["props"]["text"],
            "OBS was started with port 4460, but Hideout can only allow port 4455 for it.\n\
             1. In OBS, open Tools > WebSocket Server Settings.\n\
             2. Set Server Port to 4455.\n\
             3. In Hideout, open OBS's app file and remove “--port 4460” from its run line.\n\
             4. On Hideout's Apps page, open More actions on OBS's row and choose Turn off.\n\
             5. Choose Turn on. This doesn't close OBS or stop a stream or recording."
        );
        assert_eq!(section["children"].as_array().unwrap().len(), 1);
        assert_eq!(
            cant_connect_log(4460),
            "not allowed to connect to OBS on port 4460: Hideout can only allow port 4455 for \
             it; set OBS's Server Port to 4455 and remove --port 4460 from the run line in OBS's \
             app file"
        );
    }

    #[test]
    fn try_again_is_where_asking_again_can_help_and_moves_the_focus_to_the_outcome() {
        let all = [
            Link::Closed,
            Link::Unreachable,
            Link::CantConnect,
            Link::NeedsPassword,
            Link::NotAllowed,
            Link::Connecting,
            Link::On(status(true, false, false)),
        ];
        for link in all {
            let asks = matches!(
                link,
                Link::CantConnect | Link::NeedsPassword | Link::NotAllowed
            );
            assert_eq!(node(&link, RETRY).is_some(), asks, "{link:?}");
            assert_eq!(link.offers_retry(4455), asks, "{link:?}");
            assert_eq!(node(&link, "now-value").unwrap()["props"]["live"], true);
            let Some(button) = node(&link, RETRY) else {
                continue;
            };
            assert_eq!(
                button["props"],
                json!({"label": "Try again", "focus_after": "now-value"})
            );
        }
        let steps = |link: &Link| node(link, "connect-steps").unwrap()["props"]["text"].clone();
        let needs = steps(&Link::NeedsPassword);
        assert!(needs
            .as_str()
            .unwrap()
            .ends_with("Settings below.\n5. Come back to this page and press Try again."));
        let unreachable = steps(&Link::Unreachable);
        assert!(unreachable
            .as_str()
            .unwrap()
            .ends_with("Settings below.\n\nHideout connects by itself."));
        // A port Hideout can't allow: asking again can't help.
        assert!(!Link::CantConnect.offers_retry(4460));
        let other = panels(&Link::CantConnect, 4460)[1].to_string();
        assert!(!other.contains("Try again"), "{other}");
    }
}
