//! What a change on the Keyboard card does, apart from drawing it: [`act`] sends it to the
//! keyboard (and, while Windows holds the lights, to its LampArray), and marks it on the draft
//! as sent. The Settings Lights page calls it; it needs no window.

use super::keyboard_settings as ks;
use super::lights_page::{card_pick, Draft, Intent, View};

/// What [`act`] did with an intent.
#[derive(Debug, PartialEq)]
pub enum Acted {
    /// A change to the keyboard's lights, and what became of it as it was asked.
    Sent(ks::Sending),
    /// Anything else, carried out.
    Done,
    /// It opens or belongs to something of a page's own: the caller's to do.
    Window(Intent),
}

/// Carries out `intent`, picked on the card that showed `view`. `ctx`, when the caller has a
/// window, is repainted as the answers come in.
pub fn act(intent: Intent, view: &View, draft: &mut Draft, ctx: Option<&egui::Context>) -> Acted {
    // While Windows Dynamic Lighting holds the keyboard's lights, its own LampArray shows the
    // pick (#749 b); the keyboard still gets it over its link, for when Windows lets go.
    let through = super::lights_owner::through_windows();
    if !matches!(
        intent,
        Intent::Refresh
            | Intent::AskFollow
            | Intent::ForgetCheck
            | Intent::Palette(_)
            | Intent::PaletteEffect(_)
            | Intent::PaletteStop
    ) {
        // The user acted on the lights: while Windows holds them, a running scene tries
        // the keyboard once (#749).
        super::lights_owner::retry("the user changed the keyboard's lights");
    }
    if let Some(key) = through {
        draw_through_windows(&intent, view, key);
    }
    // The drawing shows what was asked until the keyboard reports it (L3).
    if let Some(change) = super::lights_draft::change_of(&intent) {
        draft.refused_at = None;
        draft.sent = Some(super::lights_draft::Sent {
            change,
            at: std::time::Instant::now(),
        });
    }
    let own = || ctx.cloned();
    let repaint = || {
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
    };
    match intent {
        Intent::Lights(on) => return Acted::Sent(ks::set_lights(on, own())),
        Intent::Effect(e) => return Acted::Sent(ks::set_effect(e, own())),
        Intent::Speed(s) => return Acted::Sent(ks::set_speed(s, own())),
        Intent::Apply {
            hue,
            sat,
            brightness,
        } => return Acted::Sent(ks::set_color(hue, sat, brightness, own())),
        Intent::Accent(on) => {
            super::accent::set_enabled(on);
            ks::refresh_rgb_state();
        }
        Intent::Wallpaper(on) => {
            super::accent::set_wallpaper(on);
            ks::refresh_rgb_state();
        }
        Intent::Palette(name) => {
            super::lights_palette::set(&name);
            repaint();
        }
        Intent::PaletteEffect(kind) => {
            let p = super::lights_palette::chosen();
            super::scenes_ui::start_look(super::lights_palette::look(p, kind));
            repaint();
        }
        Intent::PaletteStop => {
            super::scenes_ui::stop_look();
            repaint();
        }
        Intent::Follow(on) => ks::ask_rgb_sync(Some(on), own()),
        Intent::AskFollow => ks::ask_rgb_sync(None, own()),
        Intent::Refresh => {
            ks::refresh_rgb_state();
            repaint();
        }
        Intent::FindLeds | Intent::ForgetCheck | Intent::Calibrate | Intent::Lamp(_) => {
            return Acted::Window(intent)
        }
    }
    Acted::Done
}

/// The pick as the keyboard's own LampArray (`key`) shows it.
fn draw_through_windows(intent: &Intent, view: &View, key: String) {
    let left = view.state.map(|s| s.left);
    let Some((look, speed)) = card_pick(intent, left.as_ref()) else {
        return;
    };
    // The keyboard's report doesn't change meanwhile: the lighting facts (and the live feed's
    // lights) follow the pick (#789).
    super::keyboard_facts::card_drawn(look);
    // Breathe, Spectrum and Swirl run on the scene engine (#768); the rest is the Lights
    // worker's steady colour.
    let in_colour = look
        .and_then(|l| super::effect_controls::underglow_in(view.state.as_ref(), l.effect))
        .is_some_and(|e| e.band);
    let animated = super::scene_card::show(look.map(|lights| super::scene_card::CardLook {
        lights,
        speed,
        in_colour,
    }));
    // The speed is only an effect's pace: a steady colour has none.
    if animated || !matches!(intent, Intent::Speed(_)) {
        super::pc_lights::send(super::pc_lights::Msg::KeyboardLamp {
            key,
            look,
            calibration: super::devices::keyboard_key(),
            animated,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foxglove::devices::{self, describe};
    use crate::foxglove::lights_draft::Change;
    use foxglove_devices::{BackendId, DeviceError, DeviceId, DeviceInfo, DeviceKind, EventBus};
    use foxglove_link::devices::FoxgloveLinkDevice;
    use foxglove_link::link::{Bus, Connected, Link, RawHid, Report};
    use foxglove_link::protocol::{self, capabilities, Hello, REPORT};
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{channel, Sender};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    const WAIT: Duration = Duration::from_secs(5);
    /// The mock keymap's `&rgb_ug`.
    const UNDERGLOW: u16 = 7;

    /// An in-memory keyboard: it notes each underglow command, and holds its answer to the
    /// first one until told to give it.
    #[derive(Default)]
    struct Board {
        inbox: (Mutex<VecDeque<Report>>, Condvar),
        /// `&rgb_ug`'s (command, parameter), as they arrived.
        commands: Mutex<Vec<(u32, u32)>>,
        arrived: Mutex<Option<Sender<()>>>,
        held: Mutex<Option<Report>>,
        /// The held answer says no.
        refuse_first: AtomicBool,
    }

    impl Board {
        fn reply(&self, r: Report) {
            self.inbox.0.lock().unwrap().push_back(r);
            self.inbox.1.notify_all();
        }

        fn answer_the_held_one(&self) {
            let r = self.held.lock().unwrap().take().expect("a held answer");
            self.reply(r);
        }
    }

    /// One connection to the board.
    struct Conn {
        board: Arc<Board>,
        interrupted: AtomicBool,
    }

    impl RawHid for Conn {
        fn read(&self, buf: &mut Report) -> anyhow::Result<usize> {
            let mut inbox = self.board.inbox.0.lock().unwrap();
            loop {
                if self.interrupted.load(Ordering::Relaxed) {
                    return Ok(0);
                }
                if let Some(r) = inbox.pop_front() {
                    *buf = r;
                    return Ok(REPORT);
                }
                inbox = self.board.inbox.1.wait(inbox).unwrap();
            }
        }

        fn interrupt(&self) {
            let _inbox = self.board.inbox.0.lock().unwrap();
            self.interrupted.store(true, Ordering::Relaxed);
            self.board.inbox.1.notify_all();
        }

        fn write(&self, out: &[u8]) -> anyhow::Result<()> {
            let mut r = [0u8; REPORT];
            match (out[0], out[1]) {
                (protocol::SETTINGS, protocol::settings::INVOKE) => {
                    assert_eq!(u16::from_le_bytes([out[2], out[3]]), UNDERGLOW);
                    let word = |at: usize| u32::from_le_bytes(out[at..at + 4].try_into().unwrap());
                    let mut commands = self.board.commands.lock().unwrap();
                    commands.push((word(4), word(8)));
                    r[..3].copy_from_slice(&[0xD7, 0x82, 0]);
                    if commands.len() == 1 {
                        r[2] = u8::from(self.board.refuse_first.load(Ordering::Relaxed));
                        *self.board.held.lock().unwrap() = Some(r);
                        if let Some(arrived) = &*self.board.arrived.lock().unwrap() {
                            let _ = arrived.send(());
                        }
                        return Ok(());
                    }
                }
                (protocol::SETTINGS, protocol::settings::RGB_STATE) => {
                    r[..2].copy_from_slice(&[0xD7, 0x83]);
                    r[9] = 0xff;
                }
                _ => return Ok(()),
            }
            self.board.reply(r);
            Ok(())
        }
    }

    fn keyboard(board: Arc<Board>) -> Arc<FoxgloveLinkDevice> {
        let hello = Hello {
            version: 1,
            capabilities: capabilities::SETTINGS_RGB,
            ..Hello::default()
        };
        let link = Arc::new(Link::start(Box::new(move || {
            let connected = Connected {
                product: "Fake".into(),
                hello: Some(hello),
                bus: Bus::Unknown,
            };
            let conn = Conn {
                board: board.clone(),
                interrupted: AtomicBool::new(false),
            };
            Ok((Box::new(conn) as Box<dyn RawHid>, connected))
        })));
        link.wait_connected(WAIT).unwrap();
        let id = DeviceId::new(BackendId("zmk".into()), 0xF169, 6, None, "fake");
        let info = DeviceInfo {
            id: id.clone(),
            backend: id.backend.clone(),
            name: "Fake".into(),
            kind: DeviceKind::Keyboard,
            firmware: None,
        };
        let device = Arc::new(FoxgloveLinkDevice::new(
            info,
            link,
            hello,
            EventBus::default().sink(id),
        ));
        device.set_underglow(Some(UNDERGLOW));
        device
    }

    /// A keymap with one RGB key, learned: the page offers changes only through `&rgb_ug`.
    fn learn_rgb_key() {
        use zmk_studio_api::proto::zmk::keymap::{BehaviorBinding, Keymap, Layer};
        use zmk_studio_api::{Behavior, ResolvedLayer, UnderglowCommand};

        let resolved = [ResolvedLayer {
            id: 0,
            name: "Base".into(),
            bindings: vec![Behavior::Underglow(UnderglowCommand::On)],
        }];
        let raw = Keymap {
            layers: vec![Layer {
                id: 0,
                name: String::new(),
                bindings: vec![BehaviorBinding {
                    behavior_id: i32::from(UNDERGLOW),
                    param1: 1,
                    param2: 0,
                }],
            }],
            ..Default::default()
        };
        crate::foxglove::keyboard_actions::learn(&resolved, &raw, None);
    }

    fn view() -> View {
        crate::foxglove::lights_page::live_view(None)
    }

    #[test]
    fn a_change_made_on_hideouts_lighting_page_reaches_the_keyboard() {
        use crate::foxglove::hub_lights::{App, Lights};
        use crate::foxglove::hub_panels::Source;

        let _state = devices::STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::foxglove::store::test_config_dir();
        let board = Arc::new(Board::default());
        let (arrived, first) = channel();
        *board.arrived.lock().unwrap() = Some(arrived);
        let _pinned = devices::pin_fake(keyboard(board.clone()));
        learn_rgb_key();
        let (told, changes) = channel();
        let _listening = ks::on_lights_changed(move || {
            let _ = told.send(());
        });
        let mut page = Lights::default();
        page.set_desk(Box::new(App));
        let (woke, reads) = channel();
        page.set_wake(Arc::new(move || {
            let _ = woke.send(());
        }));
        page.page(Some(true), None, Some(Source::Keyboard), None);
        reads.recv_timeout(WAIT).expect("the page reads the lights");
        page.read_done();

        assert_eq!(
            page.event("lt-on", "change", &serde_json::json!(true)),
            Ok(())
        );
        first.recv_timeout(WAIT).expect("the change goes out");
        board.answer_the_held_one();
        while ks::invoking() {
            changes.recv_timeout(WAIT).expect("the change ends");
        }
        // `&rgb_ug` 1 switches the lights on.
        assert_eq!(*board.commands.lock().unwrap(), [(1, 0)]);
        crate::foxglove::keyboard_actions::forget();
    }

    #[test]
    fn changes_asked_while_one_is_sent_all_arrive_newest_of_each_kind() {
        let _state = devices::STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::foxglove::store::test_config_dir();
        let board = Arc::new(Board::default());
        let (arrived, first) = channel();
        *board.arrived.lock().unwrap() = Some(arrived);
        let view = view();
        let _pinned = devices::pin_fake(keyboard(board.clone()));
        let (told, changes) = channel();
        let _listening = ks::on_lights_changed(move || {
            let _ = told.send(());
        });
        let mut draft = Draft::default();
        let mut ask = |intent| act(intent, &view, &mut draft, None);

        assert_eq!(ask(Intent::Effect(1)), Acted::Sent(ks::Sending::Started));
        first.recv_timeout(WAIT).expect("the first change goes out");
        assert!(ks::invoking());
        for intent in [Intent::Effect(2), Intent::Lights(false), Intent::Effect(3)] {
            assert_eq!(ask(intent), Acted::Sent(ks::Sending::Waiting));
        }
        board.answer_the_held_one();
        for _ in 0..3 {
            changes.recv_timeout(WAIT).expect("each change is told");
        }
        while ks::invoking() {
            changes.recv_timeout(WAIT).expect("the line empties");
        }
        assert_eq!(
            ks::lights_result(),
            Some(("Set effect".to_string(), ks::Outcome::Done))
        );
        // `&rgb_ug`: 13 sets the effect, 2 switches off. Effect 2 was replaced by 3.
        assert_eq!(*board.commands.lock().unwrap(), [(13, 1), (2, 0), (13, 3)]);
        assert_eq!(draft.sent.map(|s| s.change), Some(Change::Effect(3)));
    }

    /// Sends `Effect(1)`, whose answer the board holds, with `behind` waiting for it; runs
    /// `meanwhile` and returns once the line is empty.
    fn behind_a_held_change(
        board: &Arc<Board>,
        device: &Arc<FoxgloveLinkDevice>,
        behind: Intent,
        meanwhile: impl FnOnce(),
    ) {
        let (arrived, first) = channel();
        *board.arrived.lock().unwrap() = Some(arrived);
        let view = view();
        let (told, changes) = channel();
        let _listening = ks::on_lights_changed(move || {
            let _ = told.send(());
        });
        let mut draft = Draft::default();
        let mut ask = |intent| act(intent, &view, &mut draft, None);
        assert_eq!(device.link().state().generation, 1);
        assert_eq!(ask(Intent::Effect(1)), Acted::Sent(ks::Sending::Started));
        first.recv_timeout(WAIT).expect("the first change goes out");
        assert_eq!(ask(behind), Acted::Sent(ks::Sending::Waiting));
        meanwhile();
        while ks::invoking() {
            changes.recv_timeout(WAIT).expect("the line empties");
        }
    }

    #[test]
    fn a_waiting_change_never_reaches_another_keyboard() {
        let _state = devices::STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::foxglove::store::test_config_dir();
        let (board, other) = (Arc::new(Board::default()), Arc::new(Board::default()));
        let (device, second) = (keyboard(board.clone()), keyboard(other.clone()));
        let mut pinned = Some(devices::pin_fake(device.clone()));
        behind_a_held_change(&board, &device, Intent::Lights(false), || {
            drop(pinned.take());
            pinned = Some(devices::pin_fake(second.clone()));
            board.answer_the_held_one();
        });
        assert_eq!(*board.commands.lock().unwrap(), [(13, 1)]);
        assert_eq!(*other.commands.lock().unwrap(), []);
        assert_eq!(
            ks::lights_result(),
            Some(("Lights off".to_string(), ks::Outcome::NoKeyboard))
        );
    }

    #[test]
    fn a_waiting_change_does_not_outlive_its_connection() {
        let _state = devices::STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::foxglove::store::test_config_dir();
        let board = Arc::new(Board::default());
        let device = keyboard(board.clone());
        let _pinned = devices::pin_fake(device.clone());
        behind_a_held_change(&board, &device, Intent::Lights(false), || {
            device.link().reconnect();
        });
        assert_eq!(*board.commands.lock().unwrap(), [(13, 1)]);
        // The first failure stays, over the waiting change's "no keyboard".
        let gone = describe(&DeviceError::Disconnected);
        assert_eq!(
            ks::lights_result(),
            Some(("Set effect".to_string(), ks::Outcome::Failed(gone.clone())))
        );
        assert_eq!(ks::last_action(), Some(("Set effect".to_string(), gone)));
    }

    #[test]
    fn a_failure_is_not_hidden_by_the_change_behind_it() {
        let _state = devices::STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::foxglove::store::test_config_dir();
        let board = Arc::new(Board::default());
        board.refuse_first.store(true, Ordering::Relaxed);
        let device = keyboard(board.clone());
        let _pinned = devices::pin_fake(device.clone());
        behind_a_held_change(&board, &device, Intent::Lights(false), || {
            board.answer_the_held_one();
        });
        assert_eq!(*board.commands.lock().unwrap(), [(13, 1), (2, 0)]);
        let Some((label, ks::Outcome::Failed(why))) = ks::lights_result() else {
            panic!("{:?}", ks::lights_result());
        };
        assert_eq!(label, "Set effect");
        assert_eq!(ks::last_action(), Some((label, why)));
    }

    #[test]
    fn a_waiting_change_writes_nothing_under_a_pause() {
        let _state = devices::STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::foxglove::store::test_config_dir();
        let board = Arc::new(Board::default());
        let device = keyboard(board.clone());
        let _pinned = devices::pin_fake(device.clone());
        behind_a_held_change(&board, &device, Intent::Lights(false), || {
            ks::pause_for_this_test(true);
            board.answer_the_held_one();
        });
        ks::pause_for_this_test(false);
        assert_eq!(*board.commands.lock().unwrap(), [(13, 1)]);
        assert_eq!(
            ks::lights_result(),
            Some(("Lights off".to_string(), ks::Outcome::Paused))
        );
    }

    #[test]
    fn what_belongs_to_a_page_is_handed_back() {
        let _state = devices::STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::foxglove::store::test_config_dir();
        let mut draft = Draft::default();
        for intent in [Intent::FindLeds, Intent::ForgetCheck, Intent::Calibrate] {
            assert_eq!(
                act(intent.clone(), &view(), &mut draft, None),
                Acted::Window(intent)
            );
        }
        assert_eq!(draft, Draft::default());
    }
}
