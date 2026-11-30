// SPDX-License-Identifier: MIT
//! App › Other apps on this PC (#1449): the apps outside Foxglove waiting to be allowed, and
//! what the user allowed, from [`super::outside_apps`]. Inline rows only: no popup, no tray
//! notice, nothing that takes focus from another window.
//!
//! What must hold: an app's name and path are shown as plain text and never as Foxglove's own
//! words; **Allow** works only a moment after its row is drawn where it is, so a click meant for
//! something else can't answer it; **Not now**, the answer that allows nothing, has the focus.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use egui::RichText;

use super::outside_apps::{self, is_red, shown_text, Apps, Done, Waiting};
use super::theme;
use foxglove_plugin_api::permission::Permission;

const LEAD: &str = "Apps on this PC can read basic state, like whether your keyboard is \
                    connected. To see more or change anything, you allow each app here. Foxglove \
                    knows each app by its file, and asks again if the file changes. An app \
                    Foxglove can't confirm can only read basic state, even if it's listed below.";
const EMPTY: &str = "No app is waiting. An app that asks shows up here if Foxglove can confirm it.";
const WANTS: &str = "It wants to:";
const OTHERS_TOO: &str = "Other apps that start this one can use what you allow too.";
const SCRIPT: &str = "This app runs scripts or is part of Windows, so you can allow it only until \
                      Foxglove closes.";
const NOT_NOW: &str = "Not now";
const ALLOW: &str = "Allow";
const ALLOW_SCRIPT: &str = "Allow until Foxglove closes";
/// The allowed row of an app whose yes isn't saved.
const UNTIL_CLOSE: &str = "Allowed until Foxglove closes";
const FORGET: &str = "Forget";
const ALLOWED: &str = "Allowed. Run the app again.";
const NOT_NOW_DONE: &str = "Not allowed. To allow it after all, open this page again, then run \
                            the app.";
const FORGOTTEN: &str = "Forgotten.";
const NOT_SAVED: &str =
    "Foxglove couldn't save this. Check that its settings file can be written, \
                         then try again.";
const FULL: &str = "The list is full. Forget one, then try again.";
const UNREADABLE: &str =
    "Foxglove couldn't read your saved apps, so for now they can only read basic \
     state. Check that its settings file can be read, then open this page again.";

/// How long a waiting row is drawn in place before it can be allowed, in seconds.
const ARM_S: f64 = 1.0;

/// What a button asked for.
enum Act {
    NotNow(String),
    Allow(String, u64),
    Forget(String),
}

/// Since when a row has been drawn as it is, and in which pass it was last drawn.
#[derive(Clone, Copy)]
struct Armed {
    place: u64,
    since: f64,
    pass: u64,
}

/// The Settings page's card.
pub fn group(ui: &mut egui::Ui) {
    super::settings_ui::section(ui, "Other apps on this PC", |ui| {
        let apps = outside_apps::apps();
        apps.watch(ui.ctx());
        draw(ui, apps);
    });
}

fn line(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) {
    ui.add(egui::Label::new(text).wrap());
}

fn warn_line(ui: &mut egui::Ui, text: &str) {
    let warn = theme::palette(ui).warn;
    line(ui, RichText::new(text).color(warn));
}

/// What an app may do, one line each, the risky ones in the warning colour (they come first).
fn items(ui: &mut egui::Ui, items: &[Permission]) {
    ui.indent("outside-app-items", |ui| {
        for item in items {
            let text = shown_text(&item.describe());
            if is_red(item) {
                warn_line(ui, &text);
            } else {
                line(ui, text);
            }
        }
    });
}

/// Whether `pass` is the pass `last` or the next one, so what was drawn then is still being
/// drawn. A window closed and opened again counts its passes from zero.
fn follows(pass: u64, last: u64) -> bool {
    pass.checked_sub(last).is_some_and(|passed| passed <= 1)
}

/// The card's content.
fn draw(ui: &mut egui::Ui, apps: &Apps) {
    let notice_id = egui::Id::new("outside-apps-notice");
    let seen_id = egui::Id::new("outside-apps-seen");
    let pass = ui.ctx().cumulative_pass_nr();
    let seen: Option<(u64, u64)> = ui.data(|d| d.get_temp(seen_id));
    // `visit` is the pass the page was last opened in.
    let visit = match seen {
        Some((last, visit)) if follows(pass, last) => visit,
        _ => {
            apps.opened();
            ui.data_mut(|d| d.remove::<&'static str>(notice_id));
            pass
        }
    };
    ui.data_mut(|d| d.insert_temp(seen_id, (pass, visit)));
    let view = apps.view();
    let mut act = None;

    line(ui, LEAD);
    if view.unreadable {
        warn_line(ui, UNREADABLE);
    }
    let notice = ui.data(|d| d.get_temp::<&'static str>(notice_id));
    if let Some(notice) = notice {
        ui.add_space(4.0);
        if notice == NOT_SAVED || notice == FULL {
            warn_line(ui, notice);
        } else {
            line(ui, notice);
        }
    }
    if view.waiting.is_empty() {
        ui.add_space(6.0);
        line(ui, RichText::new(EMPTY).color(theme::palette(ui).muted));
    }
    // A row's place changes when it, a row above it, or the line above them all changes.
    let mut place = DefaultHasher::new();
    notice.hash(&mut place);
    for (n, row) in view.waiting.iter().enumerate() {
        (row.file.as_str(), row.version).hash(&mut place);
        ui.separator();
        ui.push_id(("outside-app-waiting", &row.file), |ui| {
            if let Some(a) = waiting_row(ui, row, (n == 0).then_some(visit), place.finish()) {
                act = Some(a);
            }
        });
    }
    for app in &view.allowed {
        ui.separator();
        ui.push_id(("outside-app-allowed", &app.file, app.script), |ui| {
            line(ui, shown_text(&app.file));
            items(ui, &app.items);
            if app.script {
                line(ui, UNTIL_CLOSE);
            } else if !app.date.is_empty() {
                line(ui, format!("Allowed on {}", shown_text(&app.date)));
            }
            if ui.button(FORGET).clicked() {
                act = Some(Act::Forget(app.file.clone()));
            }
        });
    }

    let Some(act) = act else {
        return;
    };
    let notice = match act {
        Act::NotNow(file) => {
            apps.not_now(&file);
            Some(NOT_NOW_DONE)
        }
        Act::Allow(file, version) => match apps.allow(&file, version) {
            Done::Allowed => Some(ALLOWED),
            // The row now asks for something else, and shows it.
            Done::Changed => None,
            Done::Full => Some(FULL),
            Done::NotSaved => Some(NOT_SAVED),
        },
        Act::Forget(file) => Some(if apps.forget(&file) {
            FORGOTTEN
        } else {
            NOT_SAVED
        }),
    };
    ui.data_mut(|d| match notice {
        Some(notice) => {
            d.insert_temp(notice_id, notice);
        }
        None => d.remove::<&'static str>(notice_id),
    });
    ui.ctx().request_repaint();
}

/// One waiting app. `focus` is set on the first row: its **Not now** takes the focus once per
/// visit and change, if nothing else has it.
fn waiting_row(ui: &mut egui::Ui, row: &Waiting, focus: Option<u64>, place: u64) -> Option<Act> {
    line(
        ui,
        format!(
            "An app calls itself \"{}\". Foxglove can't confirm that name.",
            row.name
        ),
    );
    line(ui, format!("App file: {}", shown_text(&row.file)));
    line(ui, WANTS);
    items(ui, &row.items);
    line(ui, OTHERS_TOO);
    if row.script {
        line(ui, SCRIPT);
    }
    let ready = armed(ui, place);
    ui.horizontal_wrapped(|ui| {
        let mut act = None;
        let not_now = ui.button(NOT_NOW);
        if let Some(visit) = focus {
            let id = ui.id().with("focused");
            let due = (visit, row.version);
            if ui.data(|d| d.get_temp::<(u64, u64)>(id)) != Some(due)
                && ui.memory(|m| m.focused().is_none())
            {
                not_now.request_focus();
                ui.data_mut(|d| d.insert_temp(id, due));
            }
        }
        if not_now.clicked() {
            act = Some(Act::NotNow(row.file.clone()));
        }
        let label = if row.script { ALLOW_SCRIPT } else { ALLOW };
        if ui.add_enabled(ready, egui::Button::new(label)).clicked() {
            act = Some(Act::Allow(row.file.clone(), row.version));
        }
        act
    })
    .inner
}

/// Whether this row has been in this place long enough to be allowed; asks for one frame at the
/// moment it will be.
fn armed(ui: &mut egui::Ui, place: u64) -> bool {
    let id = ui.id().with("armed");
    let (now, pass) = (ui.input(|i| i.time), ui.ctx().cumulative_pass_nr());
    let since = ui
        .data(|d| d.get_temp::<Armed>(id))
        .filter(|a| a.place == place && follows(pass, a.pass))
        .map_or(now, |a| a.since);
    ui.data_mut(|d| d.insert_temp(id, Armed { place, since, pass }));
    let left = ARM_S - (now - since);
    if left > 0.0 {
        ui.ctx()
            .request_repaint_after(Duration::from_secs_f64(left));
    }
    left <= 0.0
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use egui::epaint::Shape;
    use egui::{Color32, Event, Key, Pos2};

    use super::super::outside_apps::{fake, words, Refusal, Why};
    use super::super::theme::{headless, Choice};
    use super::*;

    const APP: &str = r"C:\Apps\Example\example.exe";

    /// One painted text: where it starts, and its colour if it set one.
    struct Text {
        text: String,
        at: Pos2,
        colour: Option<Color32>,
    }

    /// The card drawn headless, over a list of its own.
    struct Page {
        ctx: egui::Context,
        apps: Apps,
        time: f64,
        shown: Vec<Text>,
        warn: Color32,
    }

    impl Page {
        fn new(section: &'static str) -> Page {
            Page {
                ctx: headless::ctx(Choice::Dark),
                apps: Apps::for_test(section),
                time: 0.0,
                shown: Vec::new(),
                warn: Color32::TRANSPARENT,
            }
        }

        fn ask(&self, name: &str, file: &str, asked: &[Permission]) -> fake::Fake {
            let peer = fake::app(file, "aa");
            self.apps.answer(name, asked, &peer);
            peer
        }

        /// A frame `after` seconds on; `open` false is another page showing.
        fn frame_of(&mut self, after: f64, events: Vec<Event>, open: bool) {
            self.time += after;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(700.0, 3000.0),
                )),
                time: Some(self.time),
                predicted_dt: 0.01,
                focused: true,
                events,
                ..Default::default()
            };
            let (apps, warn) = (&self.apps, &mut self.warn);
            let mut out = self.ctx.run_ui(raw, |ui| {
                *warn = theme::palette(ui).warn;
                if open {
                    draw(ui, apps);
                }
            });
            out.textures_delta.clear();
            fn flat(shape: Shape, out: &mut Vec<Text>) {
                match shape {
                    Shape::Vec(v) => v.into_iter().for_each(|s| flat(s, out)),
                    Shape::Text(t) => out.push(Text {
                        text: t.galley.text().to_owned(),
                        at: t.pos,
                        colour: t.galley.job.sections.first().map(|s| s.format.color),
                    }),
                    _ => {}
                }
            }
            self.shown.clear();
            for clipped in out.shapes {
                flat(clipped.shape, &mut self.shown);
            }
        }

        fn frame(&mut self, after: f64) {
            self.frame_of(after, Vec::new(), true);
        }

        /// Two frames, so what changed has been laid out.
        fn settle(&mut self) {
            self.frame(0.01);
            self.frame(0.01);
        }

        fn texts(&self) -> Vec<&str> {
            self.shown.iter().map(|t| t.text.as_str()).collect()
        }

        fn has(&self, text: &str) -> bool {
            self.texts().contains(&text)
        }

        fn count(&self, text: &str) -> usize {
            self.texts().iter().filter(|t| **t == text).count()
        }

        /// Clicks the `n`th thing reading `text`.
        fn click_nth(&mut self, text: &str, n: usize) {
            let at = self
                .shown
                .iter()
                .filter(|t| t.text == text)
                .nth(n)
                .unwrap_or_else(|| panic!("no {text:?} in {:?}", self.texts()))
                .at;
            self.frame_of(0.01, headless::click(at + egui::vec2(2.0, 4.0)), true);
            self.settle();
        }

        fn click(&mut self, text: &str) {
            self.click_nth(text, 0);
        }
    }

    fn lights() -> Vec<Permission> {
        vec![Permission::LightingWrite]
    }

    #[test]
    fn with_nothing_to_answer_it_says_so() {
        let mut page = Page::new("outside_apps_ui_empty");
        page.settle();
        assert!(page.has(LEAD) && page.has(EMPTY), "{:?}", page.texts());
        for button in [NOT_NOW, ALLOW, FORGET] {
            assert!(!page.has(button), "{button}");
        }
    }

    /// A waiting row's words, the risky item first and in the warning colour, then Allow after a
    /// second, the allowed row, and Forget.
    #[test]
    fn a_waiting_app_is_allowed_and_forgotten() {
        let mut page = Page::new("outside_apps_ui_allow");
        let asked = [Permission::LightingWrite, Permission::BehaviorsInvoke];
        let peer = page.ask("Example", APP, &asked);
        page.settle();
        let rows = [
            "An app calls itself \"Example\". Foxglove can't confirm that name.",
            r"App file: C:\Apps\Example\example.exe",
            WANTS,
            &Permission::BehaviorsInvoke.describe(),
            &Permission::LightingWrite.describe(),
            OTHERS_TOO,
            NOT_NOW,
            ALLOW,
        ];
        let from = page.texts().iter().position(|t| *t == rows[0]);
        let from = from.unwrap_or_else(|| panic!("{:?}", page.texts()));
        assert_eq!(&page.texts()[from..from + rows.len()], rows);
        assert_eq!(page.shown[from + 3].colour, Some(page.warn));
        assert_ne!(page.shown[from + 4].colour, Some(page.warn));
        assert!(!page.has(EMPTY) && !page.has(SCRIPT));

        // At once: nothing happens.
        page.click(ALLOW);
        assert_eq!(page.apps.view().waiting.len(), 1);
        assert!(page.apps.view().allowed.is_empty());

        page.frame(ARM_S);
        page.click(ALLOW);
        assert!(page.has(ALLOWED), "{:?}", page.texts());
        assert!(page.has(EMPTY));
        assert!(page.has(APP));
        assert!(page.has("Allowed on 2026-01-02") && !page.has(UNTIL_CLOSE));
        assert_eq!(peer.closed.load(Ordering::SeqCst), 0);

        page.click(FORGET);
        assert!(page.has(FORGOTTEN), "{:?}", page.texts());
        assert!(!page.has(APP) && !page.has(FORGET));
        assert_eq!(peer.closed.load(Ordering::SeqCst), 1);

        // Opened anew, the notice is gone.
        page.frame_of(1.0, Vec::new(), false);
        page.frame_of(1.0, Vec::new(), false);
        page.settle();
        assert!(!page.has(FORGOTTEN));
    }

    /// Not now has the focus: Enter answers it, and nothing is allowed.
    #[test]
    fn not_now_has_the_focus() {
        let mut page = Page::new("outside_apps_ui_focus");
        page.ask("Example", APP, &lights());
        page.settle();
        page.frame(ARM_S);
        page.frame_of(0.01, headless::tap(Key::Enter), true);
        page.settle();
        assert!(page.apps.view().waiting.is_empty());
        assert!(page.apps.view().allowed.is_empty());
        assert!(page.has(EMPTY));
    }

    /// A row that moves under the pointer can't be allowed at once.
    #[test]
    fn a_row_that_moved_waits_again() {
        let mut page = Page::new("outside_apps_ui_moved");
        page.ask("One", r"C:\Apps\one.exe", &lights());
        page.ask("Two", r"C:\Apps\two.exe", &lights());
        page.settle();
        page.frame(ARM_S);
        page.click(NOT_NOW);
        assert_eq!(page.apps.view().waiting.len(), 1);
        page.click(ALLOW);
        assert!(page.apps.view().allowed.is_empty(), "moved up just now");
        page.frame(ARM_S);
        page.click(ALLOW);
        assert_eq!(page.apps.view().allowed.len(), 1);
    }

    /// The line a Not now lower down adds moves the rows above it, so they wait again too.
    #[test]
    fn a_row_pushed_down_by_a_notice_waits_again() {
        let mut page = Page::new("outside_apps_ui_pushed");
        page.ask("One", r"C:\Apps\one.exe", &lights());
        page.ask("Two", r"C:\Apps\two.exe", &lights());
        page.settle();
        page.frame(ARM_S);
        page.click_nth(NOT_NOW, 1);
        assert_eq!(page.apps.view().waiting.len(), 1);
        page.click(ALLOW);
        assert!(page.apps.view().allowed.is_empty(), "moved down just now");
        page.frame(ARM_S);
        page.click(ALLOW);
        assert_eq!(page.apps.view().allowed.len(), 1);
    }

    /// Not now keeps the app off the card while the page stays open; opened anew, from another
    /// page or in a window opened again, it shows up when it next asks.
    #[test]
    fn a_dismissed_app_shows_again_after_the_page_is_opened_anew() {
        let mut page = Page::new("outside_apps_ui_not_now");
        page.ask("Example", APP, &lights());
        page.settle();
        for another_window in [false, true] {
            page.click(NOT_NOW);
            let said = page.shown.iter().find(|t| t.text == NOT_NOW_DONE);
            let said = said.unwrap_or_else(|| panic!("{:?}", page.texts()));
            assert_ne!(said.colour, Some(page.warn));
            page.ask("Example", APP, &lights());
            page.settle();
            assert!(page.has(EMPTY) && !page.has(NOT_NOW), "{:?}", page.texts());
            if another_window {
                // What was last drawn is then ahead of the new window's count.
                let seen = egui::Id::new("outside-apps-seen");
                page.ctx
                    .data_mut(|d| d.insert_temp(seen, (u64::MAX - 1, 0_u64)));
            } else {
                page.frame_of(1.0, Vec::new(), false);
                page.frame_of(1.0, Vec::new(), false);
            }
            page.settle();
            assert!(!page.has(NOT_NOW), "it asks again first");
            assert!(!page.has(NOT_NOW_DONE));
            page.ask("Example", APP, &lights());
            page.settle();
            assert!(page.has(NOT_NOW), "{:?}", page.texts());
        }
        assert!(page.apps.view().allowed.is_empty());
        assert!(follows(7, 7) && follows(8, 7) && !follows(9, 7) && !follows(0, 7));
    }

    #[test]
    fn an_app_that_runs_scripts_says_how_long() {
        let mut page = Page::new("outside_apps_ui_script");
        page.ask("Script", r"C:\Python\python.exe", &lights());
        page.settle();
        assert!(page.has(SCRIPT) && page.has(ALLOW_SCRIPT) && !page.has(ALLOW));
        page.frame(ARM_S);
        page.click(ALLOW_SCRIPT);
        assert!(page.has(ALLOWED), "{:?}", page.texts());
        assert!(page.apps.view().allowed[0].script);
        // Its allowed row says how long it lasts, not the day.
        assert!(page.has(UNTIL_CLOSE), "{:?}", page.texts());
        assert!(!page.has("Allowed on 2026-01-02"));
    }

    /// A yes that can't be saved allows nothing, keeps the row and says what to do.
    #[test]
    fn a_save_that_fails_is_said() {
        #[derive(serde::Serialize)]
        struct Broken {
            app: &'static str,
        }
        let mut page = Page::new("outside_apps_ui_broken");
        super::super::store::test_section("outside_apps_ui_broken")
            .save(&Broken { app: "not a list" })
            .unwrap();
        page.ask("Example", APP, &lights());
        page.settle();
        assert!(page.has(UNREADABLE), "{:?}", page.texts());
        page.frame(ARM_S);
        page.click(ALLOW);
        assert!(page.has(NOT_SAVED), "{:?}", page.texts());
        assert_eq!(page.count(ALLOW), 1);
        assert!(page.apps.view().allowed.is_empty());
    }

    /// A name or path can't add lines or reorder the card's words.
    #[test]
    fn untrusted_text_stays_plain() {
        let mut page = Page::new("outside_apps_ui_plain");
        page.ask("A\nB\u{202e}\"", "C:\\Apps\\\u{202e}x.exe", &lights());
        page.settle();
        assert!(page.has("An app calls itself \"AB\". Foxglove can't confirm that name."));
        assert!(page.has("App file: C:\\Apps\\\u{fffd}x.exe"));
    }

    /// One noun, "app", and none of the words the user needn't know.
    #[test]
    fn the_words_are_plain() {
        let mut all: Vec<String> = [
            LEAD,
            EMPTY,
            WANTS,
            OTHERS_TOO,
            SCRIPT,
            NOT_NOW,
            ALLOW,
            ALLOW_SCRIPT,
            UNTIL_CLOSE,
            FORGET,
            ALLOWED,
            NOT_NOW_DONE,
            FORGOTTEN,
            NOT_SAVED,
            FULL,
            UNREADABLE,
        ]
        .map(String::from)
        .to_vec();
        for why in [Why::Waiting, Why::Unknown, Why::Full] {
            let refusal = Refusal {
                pending: lights(),
                why,
            };
            all.extend(words(Some(&refusal), &Permission::LightingWrite));
        }
        all.extend(words(None, &Permission::KeyEvents));
        assert_eq!(all.len(), 20);
        for text in all {
            let lower = text.to_lowercase();
            for banned in [
                "module", "hash", "grant", "plugin", "tool", "client", "program", "corsair",
                "logitech", "openrgb", "claude",
            ] {
                assert!(!lower.contains(banned), "{banned:?} in {text:?}");
            }
        }
    }
}
