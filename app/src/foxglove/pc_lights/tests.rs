use super::*;
use foxglove_devices::pc_lighting::{HidEntry, ZoneSpec};
use std::sync::Arc;

type Sent = Arc<Mutex<Vec<Vec<u8>>>>;

/// The mocked HID writer: every report, in order.
struct Recorder(Sent);

impl HidWriter for Recorder {
    fn send(&mut self, reports: &[Vec<u8>]) -> foxglove_devices::Result<()> {
        self.0.lock().unwrap().extend(reports.iter().cloned());
        Ok(())
    }
}

fn worker(settings: Settings) -> (Worker, Sent) {
    worker_at(settings, None)
}

fn worker_at(settings: Settings, local: Option<PathBuf>) -> (Worker, Sent) {
    let sent: Sent = Arc::default();
    let s = sent.clone();
    let writers: Writers =
        Box::new(move |_path: &str| Ok(Box::new(Recorder(s.clone())) as Box<dyn HidWriter>));
    let lamps: LampArrays = Box::new(|| vec![g502()]);
    (
        Worker::new(Catalog::bundled(), local, settings, writers, lamps),
        sent,
    )
}

/// The mouse as Windows reports it: a mouse-kind array of 2 lamps, a logo and an accent.
fn g502() -> LampArrayDesc {
    use foxglove_devices::pc_lighting::lamp_array::purpose;
    LampArrayDesc {
        vid: 0x046d,
        pid: 0xc332,
        info: LampArrayInfo {
            lamp_count: 2,
            positions: true,
            min_update_us: 33_000,
            kind: 2,
        },
        size: Some([68, 132]),
        lamps: vec![
            pcl::Lamp {
                position: Some([34, 90]),
                purposes: purpose::BRANDING,
                colour: true,
            },
            pcl::Lamp {
                position: Some([34, 30]),
                purposes: purpose::ACCENT,
                colour: true,
            },
        ],
    }
}

fn case_hid() -> Vec<HidEntry> {
    vec![
        HidEntry {
            vid: 0x103c,
            pid: 0x84fd,
            usage_page: 1,
            path: "tracer".into(),
            ..Default::default()
        },
        HidEntry {
            vid: 0x03f0,
            pid: 0x7397,
            usage_page: 1,
            path: "pump".into(),
            ..Default::default()
        },
        HidEntry {
            vid: 0x046d,
            pid: 0xc332,
            usage_page: 0x59,
            usage: 1,
            path: "vhf".into(),
            product: Some("G502 Proteus Spectrum".into()),
            ..Default::default()
        },
    ]
}

/// A colour saved on each of the 45L's five zones.
fn case_saved() -> Settings {
    let mut settings = Settings::default();
    settings.devices.insert(
        CASE.into(),
        Saved {
            colors: ["1", "2", "5", "6", "7"]
                .map(|z| (z.to_string(), format!("#11223{z}")))
                .into(),
            match_keyboard: false,
            effect: None,
        },
    );
    settings
}

/// The reports for [`case_saved`]'s colours.
fn case_saved_reports() -> Vec<Vec<u8>> {
    [1, 2, 5, 6, 7]
        .map(|z| report(z, [0x11, 0x22, 0x30 + z]))
        .into()
}

/// What the 45L is sent for the dark: the diamond white, every other zone black, through
/// the same calibration as any colour.
fn case_dark_reports() -> Vec<Vec<u8>> {
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    let colors = (0..5)
        .map(|i| (i, if i == 0 { [255; 3] } else { [0; 3] }))
        .collect();
    let set = Msg::Set {
        key: CASE.into(),
        colors,
    };
    w.handle(set, false, &mut |_| {});
    take(&sent)
}

/// #1610: the display off darkens the case and keeps its diamond white; nothing is saved,
/// nothing relights it while dark, and the wake puts the colours back.
#[test]
fn display_off_darkens_the_case_and_the_wake_puts_it_back() {
    let settings = case_saved();
    let (mut w, sent) = worker(settings.clone());
    w.scan(&case_hid(), &mut nothing(), false, true);
    assert_eq!(take(&sent), case_saved_reports(), "on arrival");
    w.handle(dark_msg(true), false, &mut |_| {});
    assert_eq!(take(&sent), case_dark_reports());
    for msg in [
        Msg::SceneStart,
        Msg::SceneFrame {
            key: CASE.into(),
            colors: vec![(1, [9, 9, 9])],
        },
        Msg::SceneEnd,
        Msg::LeaseShow {
            key: CASE.into(),
            colors: vec![(1, [8, 8, 8])],
        },
        Msg::LeaseEnd(CASE.into()),
        Msg::Recalibrate(CASE.into()),
        Msg::Woke { settled: true },
    ] {
        w.handle(msg, false, &mut |_| {});
    }
    w.scan(&case_hid(), &mut nothing(), false, true);
    assert!(take(&sent).is_empty(), "nothing lights it while dark");
    assert_eq!(
        w.drivers[CASE].colors()[1],
        Some(rgb([0x11, 0x22, 0x32])),
        "the page still shows its colour"
    );
    assert_eq!(
        toml::to_string(&w.settings).unwrap(),
        toml::to_string(&settings).unwrap()
    );
    w.handle(dark_msg(false), false, &mut |_| {});
    assert_eq!(take(&sent), case_saved_reports(), "back");
    w.handle(Msg::Woke { settled: true }, false, &mut |_| {});
    assert_eq!(take(&sent), case_saved_reports(), "and the second pass");
    assert!(w.snapshot().results.iter().all(|r| r.place != Place::Card));
}

/// #1610: a lease's colours come back if it is still on, and a colour picked in the dark
/// is the one that comes back.
#[test]
fn the_wake_shows_what_is_current() {
    let (mut w, sent) = worker(case_saved());
    w.scan(&case_hid(), &mut nothing(), false, true);
    let lease = Msg::LeaseShow {
        key: CASE.into(),
        colors: vec![(1, [8, 8, 8])],
    };
    w.handle(lease, false, &mut |_| {});
    take(&sent);
    w.handle(Msg::Dark, false, &mut |_| {});
    assert_eq!(take(&sent), case_dark_reports(), "a leased board too");
    w.handle(dark_msg(false), false, &mut |_| {});
    assert!(take(&sent).contains(&report(2, [8, 8, 8])));
    w.handle(Msg::LeaseEnd(CASE.into()), false, &mut |_| {});
    w.handle(Msg::Dark, false, &mut |_| {});
    take(&sent);
    w.handle(Msg::Off(CASE.into()), false, &mut |_| {});
    assert!(take(&sent).is_empty());
    w.handle(dark_msg(false), false, &mut |_| {});
    let off: Vec<_> = [1, 2, 5, 6, 7].map(|z| report(z, [0; 3])).into();
    assert_eq!(take(&sent), off, "Lights off stays off");
    // An effect of its own is started again.
    w.handle(effect(Some("breathing")), false, &mut no_wait());
    w.handle(Msg::Dark, false, &mut |_| {});
    take(&sent);
    w.handle(dark_msg(false), false, &mut |_| {});
    assert!(!take(&sent).is_empty());
    assert_eq!(w.drivers[CASE].effect(), Some("breathing".into()));
    w.handle(Msg::Woke { settled: true }, false, &mut |_| {});
    assert!(w.snapshot().results.iter().all(|r| r.place != Place::Card));
}

/// #1610: no write while paused, under the vendor's app, or with nothing to bring back; a
/// pause in the dark puts the lights back and a resume darkens them; a board arriving in
/// the dark gets the dark.
#[test]
fn what_the_dark_leaves_alone() {
    // Nothing saved, nothing known.
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    let line = w.go_dark(false);
    assert!(line.contains("no colours known"), "{line}");
    w.handle(dark_msg(false), false, &mut |_| {});
    assert!(take(&sent).is_empty());
    // The vendor's app runs.
    let (mut w, sent) = worker(case_saved());
    w.scan(&case_hid(), &mut studio(), false, true);
    w.handle(Msg::Dark, false, &mut |_| {});
    w.handle(dark_msg(false), false, &mut |_| {});
    assert!(take(&sent).is_empty());
    // Paused.
    let (mut w, sent) = worker(case_saved());
    w.scan(&case_hid(), &mut nothing(), false, true);
    take(&sent);
    w.handle(Msg::Dark, true, &mut |_| {});
    assert!(take(&sent).is_empty());
    w.handle(Msg::PauseChanged, false, &mut |_| {});
    assert_eq!(take(&sent), case_dark_reports(), "resumed in the dark");
    w.handle(Msg::PauseChanged, true, &mut |_| {});
    assert_eq!(take(&sent), case_saved_reports(), "paused in the dark");
    w.handle(dark_msg(false), true, &mut |_| {});
    assert!(take(&sent).is_empty());
    // Arriving in the dark.
    let (mut w, sent) = worker(case_saved());
    w.dark = true;
    w.scan(&case_hid(), &mut nothing(), false, true);
    assert_eq!(take(&sent), case_dark_reports());
    w.handle(dark_msg(false), false, &mut |_| {});
    assert_eq!(take(&sent), case_saved_reports());
}

/// The HID writer that refuses while `fail` is set.
struct Flaky(Sent, Arc<std::sync::atomic::AtomicBool>);

impl HidWriter for Flaky {
    fn send(&mut self, reports: &[Vec<u8>]) -> foxglove_devices::Result<()> {
        if self.1.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(DeviceError::Disconnected);
        }
        self.0.lock().unwrap().extend(reports.iter().cloned());
        Ok(())
    }
}

/// The 45L's reports for one colour per zone, through the same path as any colour.
fn case_reports(colors: &[(usize, [u8; 3])]) -> Vec<Vec<u8>> {
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    let set = Msg::Set {
        key: CASE.into(),
        colors: colors.to_vec(),
    };
    w.handle(set, false, &mut |_| {});
    take(&sent)
}

fn case_white_reports() -> Vec<Vec<u8>> {
    case_reports(&[0, 1, 2, 3, 4].map(|i| (i, [255; 3])))
}

fn lease(colour: [u8; 3]) -> Msg {
    Msg::LeaseShow {
        key: CASE.into(),
        colors: (0..5).map(|i| (i, colour)).collect(),
    }
}

/// A next process on the same saved settings, as the first scan finds the case.
fn restarted(before: &Worker, display_off: bool) -> (Worker, Sent) {
    let saved = toml::to_string(&before.settings).unwrap();
    let (mut w, sent) = worker(toml::from_str(&saved).unwrap());
    w.read_display(|| display_off);
    w.scan(&case_hid(), &mut nothing(), false, true);
    (w, sent)
}

/// #1610: a restart while saved boards are dark lights them again, with the display on at
/// the start or only later.
#[test]
fn restart_parity_a_dark_board_comes_back() {
    for display_off in [false, true] {
        let (mut w, _sent) = worker(case_saved());
        w.scan(&case_hid(), &mut nothing(), false, true);
        w.handle(Msg::Dark, false, &mut |_| {});
        let (mut after, sent) = restarted(&w, display_off);
        if display_off {
            assert_eq!(take(&sent), case_dark_reports());
            after.handle(dark_msg(false), false, &mut |_| {});
        }
        assert_eq!(take(&sent), case_saved_reports(), "{display_off}");
    }
}

/// #1610: a board only a scene or a preview colours, with nothing saved, is never darkened,
/// so no restart can leave it black.
#[test]
fn restart_parity_memory_only_colours_are_left_alone() {
    let preview = Msg::Show {
        key: CASE.into(),
        colors: (0..5).map(|i| (i, [7, 7, 7])).collect(),
    };
    let frame = Msg::SceneFrame {
        key: CASE.into(),
        colors: (0..5).map(|i| (i, [9, 9, 9])).collect(),
    };
    for msgs in [vec![preview], vec![Msg::SceneStart, frame]] {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        for msg in msgs {
            w.handle(msg, false, &mut |_| {});
        }
        take(&sent);
        w.handle(Msg::Dark, false, &mut |_| {});
        w.handle(Msg::HandBack, false, &mut |_| {});
        assert!(take(&sent).is_empty());
        let (_after, sent) = restarted(&w, false);
        assert!(take(&sent).is_empty());
    }
}

/// #1610: a leased board with nothing saved goes dark, and a quit writes it back before
/// the process goes, also while paused after a failed write-back; nothing darkens after.
#[test]
fn restart_parity_a_quit_writes_a_dark_leased_board_back() {
    for ended_in_the_dark in [false, true] {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        w.handle(lease([8, 8, 8]), false, &mut |_| {});
        take(&sent);
        w.handle(Msg::Dark, false, &mut |_| {});
        assert_eq!(take(&sent), case_dark_reports());
        if ended_in_the_dark {
            w.handle(Msg::LeaseEnd(CASE.into()), false, &mut |_| {});
            assert!(take(&sent).is_empty());
        }
        w.handle(Msg::HandBack, false, &mut |_| {});
        // Nothing was known before the lease and nothing is saved: white.
        assert_eq!(take(&sent), case_white_reports(), "{ended_in_the_dark}");
        w.handle(Msg::Dark, false, &mut |_| {});
        assert!(take(&sent).is_empty(), "quitting: nothing goes dark");
    }
}

/// #1610: a board on "Match keyboard" with nothing saved goes dark with the diamond white,
/// and the keyboard's colour comes back at the wake and at a quit.
#[test]
fn a_board_on_match_keyboard_goes_dark_and_comes_back() {
    for back in [dark_msg(false), Msg::HandBack] {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        w.handle(Msg::Match(CASE.into(), true), false, &mut no_wait());
        w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
        take(&sent);
        w.handle(Msg::Dark, false, &mut |_| {});
        assert_eq!(take(&sent), case_dark_reports());
        w.handle(back, false, &mut |_| {});
        assert_eq!(
            take(&sent),
            case_reports(&[0, 1, 2, 3, 4].map(|i| (i, [0, 0, 255])))
        );
    }
}

/// What the store last took, as TOML.
type Disk = Arc<Mutex<String>>;

/// A worker saving to a fake store, which refuses while `fail` is set.
fn stored_worker(fail: bool) -> (Worker, Sent, Disk, Arc<Mutex<usize>>) {
    let (w, sent) = worker(Settings::default());
    let disk = Disk::default();
    let saves: Arc<Mutex<usize>> = Arc::default();
    let (d, n) = (disk.clone(), saves.clone());
    let w = w.with_saver(Box::new(move |s| {
        if fail {
            return Err("disk full".into());
        }
        *d.lock().unwrap() = toml::to_string(s).unwrap();
        *n.lock().unwrap() += 1;
        Ok(())
    }));
    (w, sent, disk, saves)
}

/// The case matching a blue keyboard, nothing of the user's own saved, then dark.
fn dark_on_match() -> (Worker, Sent, Disk) {
    let (mut w, sent, disk, _) = stored_worker(false);
    w.scan(&case_hid(), &mut nothing(), false, true);
    w.handle(Msg::Match(CASE.into(), true), false, &mut no_wait());
    w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
    take(&sent);
    w.handle(Msg::Dark, false, &mut |_| {});
    assert_eq!(take(&sent), case_dark_reports());
    (w, sent, disk)
}

fn case_blue_reports() -> Vec<Vec<u8>> {
    case_reports(&[0, 1, 2, 3, 4].map(|i| (i, [0, 0, 255])))
}

fn rainbow() -> Msg {
    Msg::Keyboard(KeyboardLights {
        effect: 2,
        ..solid(0)
    })
}

/// A next process on what the store holds.
fn from_disk(disk: &Disk, display_off: bool) -> (Worker, Sent) {
    let (mut w, sent) = worker(toml::from_str(&disk.lock().unwrap()).unwrap());
    w.read_display(|| display_off);
    w.scan(&case_hid(), &mut nothing(), false, true);
    (w, sent)
}

/// #1610: a restart while a board on "Match keyboard" is dark brings the last followed
/// colour back, with no keyboard report or with a rainbow one.
#[test]
fn restart_parity_a_dark_matching_board_comes_back() {
    for report in [None, Some(rainbow())] {
        for display_off in [false, true] {
            let (_before, _, disk) = dark_on_match();
            let (mut after, sent) = from_disk(&disk, display_off);
            let case = format!("{report:?}, {display_off}");
            if display_off {
                assert_eq!(take(&sent), case_dark_reports(), "{case}");
            } else {
                assert_eq!(take(&sent), case_blue_reports(), "{case}");
            }
            if let Some(msg) = report.clone() {
                after.handle(msg, false, &mut no_wait());
                assert!(take(&sent).is_empty(), "{case}");
            }
            if display_off {
                after.handle(dark_msg(false), false, &mut |_| {});
                assert_eq!(take(&sent), case_blue_reports(), "{case}");
            }
            assert!(after.settings.devices[CASE].colors.is_empty(), "{case}");
        }
    }
}

/// #1610: a matching board that arrives again in the dark, the keyboard on a rainbow,
/// stays dark and comes back at the wake.
#[test]
fn restart_parity_a_matching_board_arriving_again_in_the_dark_comes_back() {
    let (mut w, sent, _) = dark_on_match();
    w.handle(rainbow(), false, &mut no_wait());
    w.scan(&[], &mut nothing(), false, true);
    w.scan(&case_hid(), &mut nothing(), false, true);
    assert_eq!(take(&sent), case_dark_reports());
    w.handle(dark_msg(false), false, &mut |_| {});
    assert_eq!(take(&sent), case_blue_reports());
}

/// #1610: the followed colour is saved when it changes only, and one the store refused
/// darkens nothing.
#[test]
fn a_followed_colour_is_saved_once_and_must_be_saved_to_go_dark() {
    let (mut w, _sent, _, saves) = stored_worker(false);
    w.scan(&case_hid(), &mut nothing(), false, true);
    w.handle(Msg::Match(CASE.into(), true), false, &mut no_wait());
    for _ in 0..3 {
        w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
        w.save();
        w.handle(rainbow(), false, &mut no_wait());
        w.save();
    }
    w.handle(Msg::Dark, false, &mut |_| {});
    assert_eq!(*saves.lock().unwrap(), 1);

    let (mut w, sent, _, _) = stored_worker(true);
    w.scan(&case_hid(), &mut nothing(), false, true);
    w.handle(Msg::Match(CASE.into(), true), false, &mut no_wait());
    w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
    w.save();
    take(&sent);
    w.handle(Msg::Dark, false, &mut |_| {});
    assert!(take(&sent).is_empty());
}

/// #1610: what the keyboard shows during a scene is neither followed nor saved.
#[test]
fn a_scene_colour_is_not_saved_as_followed() {
    let (mut w, _sent, _, saves) = stored_worker(false);
    w.scan(&case_hid(), &mut nothing(), false, true);
    w.handle(Msg::Match(CASE.into(), true), false, &mut no_wait());
    w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
    w.save();
    w.handle(Msg::SceneStart, false, &mut no_wait());
    for hue in [0, 60, 120] {
        w.handle(Msg::Keyboard(solid(hue)), false, &mut no_wait());
        w.save();
    }
    assert_eq!(w.settings.followed[CASE], "#0000ff");
    assert_eq!(*saves.lock().unwrap(), 1);

    // The keyboard's own colour, reported after the scene, is followed again.
    w.handle(Msg::SceneEnd, false, &mut no_wait());
    w.handle(Msg::Keyboard(solid(0)), false, &mut no_wait());
    w.save();
    assert_eq!(w.settings.followed[CASE], "#ff0000");
}

/// #1610: "Match keyboard" turned off, by its box or by picking colours, drops the
/// followed colour; the user's own stay.
#[test]
fn match_keyboard_off_drops_the_followed_colour() {
    let pick = Msg::Set {
        key: CASE.into(),
        colors: (0..5).map(|i| (i, [7, 7, 7])).collect(),
    };
    for off in [Msg::Match(CASE.into(), false), pick] {
        let (mut w, sent, disk) = dark_on_match();
        w.handle(dark_msg(false), false, &mut |_| {});
        w.handle(off.clone(), false, &mut no_wait());
        w.save();
        assert!(w.settings.followed.is_empty(), "{off:?}");
        take(&sent);
        let (after, sent) = from_disk(&disk, false);
        assert!(after.settings.followed.is_empty(), "{off:?}");
        let own = if after.settings.devices[CASE].colors.is_empty() {
            Vec::new()
        } else {
            case_reports(&[0, 1, 2, 3, 4].map(|i| (i, [7, 7, 7])))
        };
        assert_eq!(take(&sent), own, "{off:?}");
    }
}

/// A settings file from before the followed colours loads, and gains nothing unasked.
#[test]
fn settings_without_followed_colours_load() {
    let old = "[devices.\"103c:84fd\"]\nmatch_keyboard = true\n\
                   [devices.\"103c:84fd\".colors]\n1 = \"#112231\"\n";
    let s: Settings = toml::from_str(old).unwrap();
    assert!(s.followed.is_empty() && s.devices[CASE].match_keyboard);
    assert_eq!(s.devices[CASE].colors["1"], "#112231");
    assert!(!toml::to_string(&s).unwrap().contains("followed"));
}

/// A wait for a request sent after a scene end waits for that request: the scene end is
/// numbered like any other. The only test that sends on a queue.
#[test]
fn a_wait_after_a_scene_end_waits_for_its_own_request() {
    let (tx, rx) = mpsc::channel();
    let q = Mutex::new(tx);
    let short = Duration::from_millis(10);
    // No worker takes it, so this only sends.
    end_scene_on(&q, Duration::ZERO);
    let later = ticketed(&q.lock().unwrap(), Msg::Scan).unwrap();
    assert_eq!(rx.recv().unwrap(), Msg::SceneEnd);
    drop(Handled(1));
    assert!(!handled(later, short), "only the scene end is done");
    assert_eq!(rx.recv().unwrap(), Msg::Scan);
    drop(Handled(1));
    assert!(handled(later, short));
}

/// #1610: a quit while dark puts a saved board's colours back, and a quit with the display
/// on writes nothing.
#[test]
fn a_quit_leaves_no_board_dark() {
    let (mut w, sent) = worker(case_saved());
    w.scan(&case_hid(), &mut nothing(), false, true);
    take(&sent);
    w.handle(Msg::HandBack, false, &mut |_| {});
    assert!(take(&sent).is_empty());
    let (mut w, sent) = worker(case_saved());
    w.scan(&case_hid(), &mut nothing(), false, true);
    w.handle(Msg::Dark, false, &mut |_| {});
    take(&sent);
    w.handle(Msg::HandBack, true, &mut |_| {});
    assert_eq!(take(&sent), case_saved_reports());
}

/// #1610: with only the fans saved, the fans go dark and nothing is written to the diamond
/// or the interior.
#[test]
fn only_the_saved_fans_go_dark() {
    let mut settings = case_saved();
    let saved = settings.devices.get_mut(CASE).unwrap();
    saved.colors.retain(|z, _| z != "1" && z != "2");
    let (mut w, sent) = worker(settings);
    w.scan(&case_hid(), &mut nothing(), false, true);
    take(&sent);
    w.handle(Msg::Dark, false, &mut |_| {});
    let dark: Vec<_> = [5, 6, 7].map(|z| report(z, [0; 3])).into();
    assert_eq!(take(&sent), dark);
    w.handle(dark_msg(false), false, &mut |_| {});
    assert_eq!(take(&sent), case_saved_reports()[2..]);
}

/// #1610: a lease that starts while dark shows at the wake, on a board that had nothing to
/// darken; so does a write to a board left to its firmware.
#[test]
fn a_write_held_in_the_dark_arrives_at_the_wake() {
    for own in [false, true] {
        let (mut w, sent) = worker(Settings::default());
        w.scan(&case_hid(), &mut nothing(), false, true);
        if own {
            for f in &mut w.found {
                f.away = pcl::DeviceAway::Own;
            }
        }
        w.handle(Msg::Dark, false, &mut |_| {});
        w.handle(lease([8, 8, 8]), false, &mut |_| {});
        assert!(take(&sent).is_empty(), "own: {own}");
        w.handle(dark_msg(false), false, &mut |_| {});
        let want = case_reports(&[0, 1, 2, 3, 4].map(|i| (i, [8, 8, 8])));
        assert_eq!(take(&sent), want, "own: {own}");
    }
}

/// #1610: a darkened board that has an effect saved, no colour, and a scene that doesn't
/// draw it at the wake goes white rather than stay black.
#[test]
fn a_darkened_board_with_nothing_to_write_goes_white() {
    let mut settings = Settings::default();
    settings.devices.insert(
        CASE.into(),
        Saved {
            colors: Default::default(),
            match_keyboard: false,
            effect: Some("breathing".into()),
        },
    );
    let (mut w, sent) = worker(settings);
    w.scan(&case_hid(), &mut nothing(), false, true);
    // As after a restart in the dark: no colour is known.
    w.drivers.clear();
    w.found.clear();
    w.scene = Some(BTreeMap::from([(CASE.to_string(), vec![None; 5])]));
    w.dark = true;
    w.scan(&case_hid(), &mut nothing(), false, false);
    take(&sent);
    w.handle(dark_msg(false), false, &mut |_| {});
    assert_eq!(take(&sent), case_white_reports());
}

/// #1610: a write-back that failed for a pause is made at the resume, and the card says
/// so if it fails again.
#[test]
fn a_resume_pays_what_is_still_owed() {
    use std::sync::atomic::Ordering::SeqCst;
    for works in [true, false] {
        let sent: Sent = Arc::default();
        let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (s, f) = (sent.clone(), fail.clone());
        let writers: Writers = Box::new(move |_path: &str| {
            Ok(Box::new(Flaky(s.clone(), f.clone())) as Box<dyn HidWriter>)
        });
        let lamps: LampArrays = Box::new(|| vec![g502()]);
        let mut w = Worker::new(Catalog::bundled(), None, case_saved(), writers, lamps);
        w.scan(&case_hid(), &mut nothing(), false, true);
        w.handle(Msg::Dark, false, &mut |_| {});
        take(&sent);
        fail.store(true, SeqCst);
        w.handle(Msg::PauseChanged, true, &mut |_| {});
        w.handle(dark_msg(false), true, &mut |_| {});
        fail.store(!works, SeqCst);
        w.handle(Msg::PauseChanged, false, &mut |_| {});
        let card = w.snapshot().results.iter().any(|r| r.place == Place::Card);
        assert_eq!(card, !works);
        if works {
            assert_eq!(take(&sent), case_saved_reports());
        }
    }
}

/// #1610: a second wake during the wait gets its own full wait, on the same waiter.
#[test]
fn a_newer_wake_is_waited_for() {
    let t = std::time::Instant::now();
    let ms = std::time::Duration::from_millis;
    let mut s = Settle {
        woke_at: None,
        waiting: false,
    };
    assert!(s.woke(t), "starts a waiter");
    assert!(!s.woke(t + ms(4900)), "the same one");
    assert_eq!(s.left(t + WAKE_SETTLE), Some(ms(4900)));
    assert_eq!(s.left(t + ms(4900) + WAKE_SETTLE), None);
    assert!(s.woke(t + ms(20_000)), "a new one");
}

/// #1610: the display state read at startup decides how the first boards arrive.
#[test]
fn a_start_reads_the_display_state() {
    for off in [true, false] {
        let (mut w, sent) = worker(case_saved());
        w.read_display(|| off);
        w.scan(&case_hid(), &mut nothing(), false, true);
        let want = if off {
            case_dark_reports()
        } else {
            case_saved_reports()
        };
        assert_eq!(take(&sent), want, "display off: {off}");
    }
}

/// #1610: a wake while the PC is still locked shows the saved colours (the lock released
/// the scene), and the scene draws again after the unlock.
#[test]
fn a_wake_while_locked_shows_the_saved_colours() {
    let (mut w, sent) = worker(case_saved());
    w.scan(&case_hid(), &mut nothing(), false, true);
    let frame = || Msg::SceneFrame {
        key: CASE.into(),
        colors: vec![(1, [9, 9, 9])],
    };
    w.handle(Msg::SceneStart, false, &mut |_| {});
    w.handle(frame(), false, &mut |_| {});
    take(&sent);
    w.handle(Msg::Dark, false, &mut |_| {});
    assert_eq!(take(&sent), case_dark_reports());
    w.handle(Msg::SceneEnd, false, &mut |_| {});
    assert!(take(&sent).is_empty(), "the lock's release writes nothing");
    // Locking is no edge for the lights, so the display coming on is the wake.
    w.handle(dark_msg(false), false, &mut |_| {});
    assert_eq!(take(&sent), case_saved_reports());
    w.handle(Msg::SceneStart, false, &mut |_| {});
    w.handle(frame(), false, &mut |_| {});
    assert!(take(&sent).contains(&report(2, [9, 9, 9])), "unlocked");
}

/// #1610: a Dynamic Lighting device nothing was set on in Foxglove is left alone, at the
/// dark and at the wake, though Windows would let Foxglove drive it.
#[test]
fn the_dark_leaves_a_lamp_array_not_set_up_alone() {
    let calls = LampCalls::default();
    let access = Arc::new(Mutex::new(pcl::LampAccess {
        available: true,
        enabled: true,
    }));
    let (w, _sent) = worker(Settings::default());
    let mut w = w.with_lamp_opener(fake_lamps_with(&calls, &access));
    w.scan(&case_hid(), &mut nothing(), false, true);
    assert!(w.drivers.contains_key("046d:c332"), "listed and open");
    let line = w.go_dark(false);
    assert!(line.contains("G502 Proteus Spectrum (no colours"), "{line}");
    w.handle(dark_msg(false), false, &mut |_| {});
    w.handle(Msg::Woke { settled: true }, false, &mut |_| {});
    assert!(calls.lock().unwrap().is_empty());
    assert!(w.snapshot().results.iter().all(|r| r.place != Place::Card));
}

/// A suspend's ask, handled on this thread; gives its log line.
fn sleep(w: &mut Worker, paused: bool) -> String {
    let ask = SleepAsk::new(lights_dark::SLEEP_WAIT);
    w.handle(Msg::Sleep(ask.clone()), paused, &mut |_| {});
    ask.wait()
}

/// A tracker whose news lands in a queue, as the worker's does.
fn tracked() -> (Arc<lights_dark::Tracker>, mpsc::Receiver<Msg>) {
    let tracker = Arc::new(lights_dark::Tracker::new());
    let (tx, rx) = mpsc::channel();
    tracker.subscribe(move |light| {
        let _ = tx.send(light_msg(light));
    });
    (tracker, rx)
}

/// Suspends on another thread (as Windows' callback) while this one is the worker.
fn suspend_and_handle(
    tracker: &Arc<lights_dark::Tracker>,
    rx: &mpsc::Receiver<Msg>,
    w: &mut Worker,
) -> String {
    let t = tracker.clone();
    let callback = std::thread::spawn(move || t.suspend(lights_dark::SLEEP_WAIT));
    let msg = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    w.handle(msg, false, &mut |_| {});
    callback.join().unwrap().expect("asked")
}

/// #1610 A15: a suspend with the display on darkens the case (diamond white); the resume
/// with the display on puts it back with no display edge.
#[test]
fn a_suspend_darkens_and_a_resume_with_the_display_on_restores() {
    let (mut w, sent) = worker(case_saved());
    w.scan(&case_hid(), &mut nothing(), false, true);
    take(&sent);
    let (tracker, rx) = tracked();
    let line = suspend_and_handle(&tracker, &rx, &mut w);
    assert!(
        line.starts_with("PC lights: dark for sleep: 1 set in "),
        "{line}"
    );
    assert!(line.ends_with("; not reached: none"), "{line}");
    assert_eq!(take(&sent), case_dark_reports());
    w.handle(Msg::Woke { settled: true }, false, &mut |_| {});
    assert!(
        take(&sent).is_empty(),
        "a settle pass in the sleep writes nothing"
    );
    tracker.resume(|| false);
    tracker.resume(|| false);
    let news: Vec<_> = rx.try_iter().collect();
    assert_eq!(
        news,
        [dark_msg(false)],
        "Windows' second resume says nothing"
    );
    w.handle(dark_msg(false), false, &mut |_| {});
    assert_eq!(take(&sent), case_saved_reports());
}

/// #1610 A15: both reasons must clear. A resume with the display off stays dark; a
/// display edge while asleep waits for the resume.
#[test]
fn the_lights_come_back_only_when_neither_reason_holds() {
    let (mut w, sent) = worker(case_saved());
    w.scan(&case_hid(), &mut nothing(), false, true);
    take(&sent);
    let (tracker, rx) = tracked();
    tracker.display(true);
    w.handle(rx.try_recv().unwrap(), false, &mut |_| {});
    assert_eq!(take(&sent), case_dark_reports());
    suspend_and_handle(&tracker, &rx, &mut w);
    take(&sent);
    tracker.resume(|| true);
    let msg = rx.try_recv().unwrap();
    assert_eq!(msg, Msg::Dark, "still dark");
    w.handle(msg, false, &mut |_| {});
    assert_eq!(take(&sent), case_dark_reports(), "and written again");
    suspend_and_handle(&tracker, &rx, &mut w);
    take(&sent);
    tracker.display(true);
    tracker.heard(super::super::away::Change::Locked, || false);
    assert!(rx.try_recv().is_err(), "asleep: off and a lock say nothing");
    tracker.resume(|| false);
    w.handle(rx.try_recv().unwrap(), false, &mut |_| {});
    assert_eq!(take(&sent), case_saved_reports());
}

/// #1610: with no resume heard, a display coming on or an unlock ends the sleep; a resume
/// after it changes nothing, and the next suspend asks again.
#[test]
fn a_missed_resume_is_made_up_by_the_display_or_an_unlock() {
    use super::super::away::Change;
    for change in [Change::DisplayOn, Change::Unlocked] {
        let (mut w, sent) = worker(case_saved());
        w.scan(&case_hid(), &mut nothing(), false, true);
        take(&sent);
        let (tracker, rx) = tracked();
        suspend_and_handle(&tracker, &rx, &mut w);
        take(&sent);
        tracker.heard(change, || false);
        assert!(!tracker.asleep(), "{change:?}");
        let news: Vec<_> = rx.try_iter().collect();
        assert_eq!(news, [dark_msg(false)], "{change:?}");
        w.handle(dark_msg(false), false, &mut |_| {});
        assert_eq!(take(&sent), case_saved_reports(), "{change:?}");
        assert!(!tracker.resume(|| false));
        tracker.heard(Change::Unlocked, || false);
        assert!(rx.try_recv().is_err(), "awake: nothing to say");
        suspend_and_handle(&tracker, &rx, &mut w);
        assert_eq!(take(&sent), case_dark_reports(), "{change:?}");
    }
}

/// #1610: `away = "own"` with `sleep = "dark"`: after a resume with the display off the
/// board gets its colours back, once, and later writes wait for the wake.
#[test]
fn away_own_gets_its_colours_back_after_a_sleep() {
    let (mut w, sent) = worker(case_saved());
    w.scan(&case_hid(), &mut nothing(), false, true);
    for f in w.found.iter_mut().filter(|f| f.key == CASE) {
        (f.away, f.sleep) = (pcl::DeviceAway::Own, pcl::DeviceAway::Dark);
    }
    take(&sent);
    sleep(&mut w, false);
    assert_eq!(take(&sent), case_dark_reports());
    w.handle(Msg::Dark, false, &mut |_| {});
    assert_eq!(take(&sent), case_saved_reports());
    w.handle(Msg::Dark, false, &mut |_| {});
    assert!(take(&sent).is_empty(), "left to its firmware again");
    w.handle(lease([9, 9, 9]), false, &mut |_| {});
    assert!(take(&sent).is_empty(), "held until the wake");
}

/// #1610: a write that fails at sleep is named as not reached.
#[test]
fn a_failed_write_at_sleep_is_not_reached() {
    let sent: Sent = Arc::default();
    let fail: Arc<std::sync::atomic::AtomicBool> = Arc::default();
    let (s, f) = (sent.clone(), fail.clone());
    let writers: Writers =
        Box::new(
            move |_path: &str| Ok(Box::new(Flaky(s.clone(), f.clone())) as Box<dyn HidWriter>),
        );
    let lamps: LampArrays = Box::new(Vec::new);
    let mut w = Worker::new(Catalog::bundled(), None, case_saved(), writers, lamps);
    w.scan(&case_hid(), &mut nothing(), false, true);
    fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let line = sleep(&mut w, false);
    assert!(line.contains(": 0 set in "), "{line}");
    assert!(!line.ends_with("not reached: none"), "{line}");
}

/// #1610: `sleep = "own"` writes nothing at sleep, and the wake still ends as it should.
/// With the display off after the resume, `away` counts again.
#[test]
fn sleep_own_leaves_a_device_to_its_firmware() {
    let (mut w, sent) = worker(case_saved());
    w.scan(&case_hid(), &mut nothing(), false, true);
    for f in w.found.iter_mut().filter(|f| f.key == CASE) {
        f.sleep = pcl::DeviceAway::Own;
    }
    take(&sent);
    let line = sleep(&mut w, false);
    assert!(line.contains(": 0 set in "), "{line}");
    assert!(line.ends_with("; not reached: none"), "{line}");
    assert!(take(&sent).is_empty());
    w.handle(Msg::Dark, false, &mut |_| {});
    assert_eq!(
        take(&sent),
        case_dark_reports(),
        "display off after the resume"
    );
    let line = sleep(&mut w, false);
    assert!(line.ends_with("; not reached: none"), "{line}");
    assert!(
        take(&sent).is_empty(),
        "stays as the display's dark left it"
    );
    w.handle(dark_msg(false), false, &mut |_| {});
    assert_eq!(take(&sent), case_saved_reports());
}

/// #1610: a suspend while paused or quitting writes nothing.
#[test]
fn a_suspend_paused_or_quitting_writes_nothing() {
    let (mut w, sent) = worker(case_saved());
    w.scan(&case_hid(), &mut nothing(), false, true);
    take(&sent);
    let line = sleep(&mut w, true);
    assert!(line.contains(": 0 set in "), "{line}");
    assert!(take(&sent).is_empty());
    w.handle(Msg::HandBack, false, &mut |_| {});
    take(&sent);
    sleep(&mut w, false);
    assert!(take(&sent).is_empty());
    let (tracker, rx) = tracked();
    tracker.quitting();
    assert_eq!(tracker.suspend(lights_dark::SLEEP_WAIT), None);
    assert!(rx.try_recv().is_err());
}

/// #1610: a worker that doesn't answer holds sleep back for the wait only, and an ask
/// that old is not written.
#[test]
fn a_stale_ask_writes_nothing() {
    let (mut w, sent) = worker(case_saved());
    w.scan(&case_hid(), &mut nothing(), false, true);
    take(&sent);
    let ask = SleepAsk::new(Duration::ZERO);
    w.handle(Msg::Sleep(ask.clone()), false, &mut |_| {});
    assert!(take(&sent).is_empty());
    assert!(!ask.wait().ends_with("not reached: none"));
    let (tracker, _rx) = tracked();
    let line = tracker.suspend(Duration::from_millis(20)).unwrap();
    assert!(line.contains("not reached: every device"), "{line}");
}

/// A HID writer whose first write after it is armed waits to be released.
struct Stuck(Sent, Arc<Mutex<Option<mpsc::Receiver<()>>>>);

impl HidWriter for Stuck {
    fn send(&mut self, reports: &[Vec<u8>]) -> foxglove_devices::Result<()> {
        let held = self.1.lock().unwrap().take();
        if let Some(release) = held {
            let _ = release.recv_timeout(Duration::from_secs(10));
        }
        self.0.lock().unwrap().extend(reports.iter().cloned());
        Ok(())
    }
}

/// #1610 A16: a board that blocks holds sleep back no longer than the wait; it and the
/// devices after it are named as not reached, and nothing more is written for that
/// suspend.
#[test]
fn a_blocked_write_does_not_hold_sleep_back() {
    let sent: Sent = Arc::default();
    let arm: Arc<Mutex<Option<mpsc::Receiver<()>>>> = Arc::default();
    let (s, a) = (sent.clone(), arm.clone());
    let writers: Writers =
        Box::new(
            move |_path: &str| Ok(Box::new(Stuck(s.clone(), a.clone())) as Box<dyn HidWriter>),
        );
    let lamps: LampArrays = Box::new(|| vec![g502()]);
    let mut settings = case_saved();
    settings.devices.insert(
        "046d:c332".into(),
        Saved {
            colors: [("0".to_string(), "#112233".to_string())].into(),
            match_keyboard: false,
            effect: None,
        },
    );
    let calls = LampCalls::default();
    let access = Arc::new(Mutex::new(pcl::LampAccess {
        available: true,
        enabled: true,
    }));
    let mut w = Worker::new(Catalog::bundled(), None, settings, writers, lamps)
        .with_lamp_opener(fake_lamps_with(&calls, &access));
    w.scan(&case_hid(), &mut nothing(), false, true);
    calls.lock().unwrap().clear();
    let (release, held) = mpsc::channel();
    *arm.lock().unwrap() = Some(held);
    let (tracker, rx) = tracked();
    let t = tracker.clone();
    let callback = std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let line = t.suspend(lights_dark::SLEEP_WAIT).unwrap();
        let took = started.elapsed();
        let _ = release.send(());
        (line, took)
    });
    let msg = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    w.handle(msg, false, &mut |_| {});
    let (line, took) = callback.join().unwrap();
    // The slack is for a loaded machine.
    assert!(
        took < lights_dark::SLEEP_WAIT + Duration::from_secs(2),
        "{took:?}"
    );
    assert!(line.contains(": 0 set in "), "{line}");
    let (_, missed) = line.split_once("not reached: ").unwrap();
    assert!(
        missed.contains(", "),
        "the stuck case and what follows: {line}"
    );
    assert!(missed.contains("G502"), "{line}");
    assert!(!missed.starts_with("G502"), "HID boards go first: {line}");
    assert!(
        calls.lock().unwrap().is_empty(),
        "nothing after the time ran out"
    );
}

/// #1610: Foxglove's own boards, then Dynamic Lighting, then OpenRGB.
#[test]
fn a_suspend_goes_quickest_first() {
    let mut order = [
        Control::OpenRgb,
        Control::LampArray,
        Control::Driver(Protocol::OmenTracer),
    ];
    order.sort_by_key(|c| sleep_rank(*c));
    assert!(matches!(
        order,
        [Control::Driver(_), Control::LampArray, Control::OpenRgb]
    ));
}

/// The 45L's report for one zone, built from #423's layout.
fn report(zone: u8, c: [u8; 3]) -> Vec<u8> {
    let mut b = vec![0u8; 59];
    b[2] = 0x12;
    b[3] = 0x01;
    b[4] = 1;
    b[5] = 1;
    let at = 0x08 + 3 * usize::from(zone - 1);
    b[at..at + 3].copy_from_slice(&c);
    b[0x30] = 0x64;
    b[0x31] = 0x02;
    b[0x36] = zone;
    b[0x37] = 0x01;
    b
}

/// No conflicting app runs.
fn nothing() -> impl FnMut(&[&str]) -> bool {
    |_| false
}

/// The 45L's vendor tool runs (the bundled catalog's conflict, by its exe name).
fn studio() -> impl FnMut(&[&str]) -> bool {
    |names: &[&str]| {
        names
            .iter()
            .any(|n| n.eq_ignore_ascii_case("lightstudio.exe"))
    }
}

fn no_wait() -> impl FnMut(std::time::Duration) {
    |_| {}
}

#[test]
fn a_scan_makes_a_board_a_lease_target_and_a_lease_gives_the_colours_back() {
    use super::super::api::AppDevices;
    use foxglove_plugin_host::Devices as _;
    struct Nop;
    impl super::super::board_sources::Sink for Nop {
        fn show(&self, _: &str, _: &[(usize, [u8; 3])]) -> foxglove_devices::Result<()> {
            Ok(())
        }
        fn release(&self, _: &str) {}
    }
    let (w, sent) = worker(Settings::default());
    let mut w = w.with_lease_sink(Arc::new(Nop));
    // A serial of its own: the registry is process-wide.
    let mut hid = case_hid();
    hid[0].serial = Some("S2WORKER".into());
    let key = "103c:84fd:S2WORKER";
    let id = super::super::board_sources::lease_id(key);
    let lease = |conn| {
        AppDevices.call_from(
            conn,
            "lighting.lease",
            serde_json::json!({"device": id, "priority": "normal",
                    "color": {"hue": 0, "saturation": 100, "brightness": 100}}),
        )
    };
    assert!(lease(7301).is_err());
    w.scan(&hid, &mut nothing(), false, true);
    assert!(
        w.drivers.contains_key(key),
        "{:?}",
        w.drivers.keys().collect::<Vec<_>>()
    );
    assert!(lease(7301).is_ok());
    // The pump cap (recognised, not controllable) and the mouse (S1's) are not boards.
    assert_eq!(w.leaseable.len(), 1);

    // The worker's side of a lease: colours before it come back at its end.
    w.handle(
        Msg::Set {
            key: key.into(),
            colors: vec![(0, [1, 2, 3])],
        },
        false,
        &mut no_wait(),
    );
    w.handle(
        Msg::LeaseShow {
            key: key.into(),
            colors: vec![(0, [255, 0, 0])],
        },
        false,
        &mut no_wait(),
    );
    assert_eq!(w.drivers[key].colors()[0], Some(rgb([255, 0, 0])));
    w.handle(Msg::LeaseEnd(key.into()), true, &mut no_wait());
    assert_eq!(w.drivers[key].colors()[0], Some(rgb([1, 2, 3])));
    drop(sent);

    w.scan(&[], &mut nothing(), false, false);
    assert!(w.leaseable.is_empty());
    assert!(lease(7301).is_err(), "gone with the board");
}

/// #617: a zone write logs one line, each zone old → new and the result; the saved
/// colour is the old one before Foxglove wrote anything.
#[test]
fn a_zone_write_logs_old_and_new_colours() {
    let mut settings = Settings::default();
    settings.devices.insert(
        "103c:84fd".into(),
        Saved {
            colors: [("1".to_string(), "#a57500".to_string())].into(),
            match_keyboard: false,
            effect: None,
        },
    );
    let (mut w, _sent) = worker(settings);
    w.scan(&case_hid(), &mut nothing(), false, true);
    let line = w.set_colors("103c:84fd", vec![(0, [0xff, 0, 0]), (1, [0, 0, 0xff])]);
    let line = line.unwrap();
    assert!(
        line.starts_with("Foxglove: zone colours of HP OMEN 45L case lights (103c:84fd): zone 1 ("),
        "{line}"
    );
    assert!(line.contains(") #a57500 → #ff0000, zone "), "{line}");
    assert!(line.contains("unset → #0000ff"), "{line}");
    assert!(
        line.ends_with("; HP OMEN 45L case lights: colours set"),
        "{line}"
    );
    assert_eq!(
        w.settings.devices["103c:84fd"].colors["1"], "#ff0000",
        "saved as the user's"
    );
    // Not found: no line, nothing saved.
    assert_eq!(w.set_colors("dead:beef", vec![(0, [1, 2, 3])]), None);
}

#[test]
fn the_page_lists_each_device_and_how_it_is_controlled() {
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut studio(), false, true);
    let s = w.snapshot();
    let rows: Vec<_> = s
        .devices
        .iter()
        .map(|r| (r.name.as_str(), r.control, r.zones.len()))
        .collect();
    assert_eq!(
        rows,
        vec![
            (
                "HP OMEN 45L case lights",
                Control::Driver(pcl::Protocol::OmenTracer),
                5
            ),
            // Its pump ring and radiator fans, listed but not driven (#614).
            ("HP OMEN liquid cooler", Control::NotYet, 2),
            ("G502 Proteus Spectrum", Control::LampArray, 2),
        ]
    );
    let names: Vec<_> = s
        .conflicts
        .iter()
        .map(|c| (c.app.as_str(), c.device.as_str(), c.key.as_str()))
        .collect();
    assert_eq!(
        names,
        [("OMEN Light Studio", "HP OMEN 45L case lights", "103c:84fd")],
        "the catalog's conflict for the 45L"
    );
    assert!(s.conflicts[0]
        .hint
        .as_deref()
        .is_some_and(|h| h.contains("Uninstall")));
    assert!(
        sent.lock().unwrap().is_empty(),
        "a scan alone writes nothing"
    );
}

#[test]
fn a_colour_pick_writes_its_zones_and_is_saved() {
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    w.handle(
        Msg::Set {
            key: "103c:84fd".into(),
            colors: vec![(0, [0xf0, 0x8a, 0x3c]), (4, [0, 0x80, 0x80])],
        },
        false,
        &mut no_wait(),
    );
    assert_eq!(
        *sent.lock().unwrap(),
        vec![report(1, [0xf0, 0x8a, 0x3c]), report(7, [0, 0x80, 0x80])]
    );
    assert!(w.dirty);
    let saved = &w.settings.devices["103c:84fd"];
    assert_eq!(saved.colors["1"], "#f08a3c");
    assert_eq!(saved.colors["7"], "#008080");
    let row = &w.snapshot().devices[0];
    assert_eq!(
        row.zones[0],
        ("Diamond display".into(), Some([0xf0, 0x8a, 0x3c]))
    );
    assert_eq!(row.zones[1].1, None, "never set");
}

#[test]
fn saved_colours_come_back_on_arrival_unless_a_conflicting_app_runs() {
    let mut settings = Settings::default();
    settings.devices.insert(
        "103c:84fd".into(),
        Saved {
            colors: [("2".to_string(), "#112233".to_string())].into(),
            match_keyboard: false,
            effect: None,
        },
    );
    let (mut w, sent) = worker(settings.clone());
    w.scan(&case_hid(), &mut studio(), false, true);
    assert!(sent.lock().unwrap().is_empty(), "Light Studio is running");
    let (mut w, sent) = worker(settings);
    w.scan(&case_hid(), &mut nothing(), false, true);
    assert_eq!(*sent.lock().unwrap(), vec![report(2, [0x11, 0x22, 0x33])]);
    w.scan(&case_hid(), &mut nothing(), false, true);
    assert_eq!(
        sent.lock().unwrap().len(),
        1,
        "still there: no second write"
    );
    w.scan(&[], &mut nothing(), false, true);
    w.scan(&case_hid(), &mut nothing(), false, true);
    assert_eq!(sent.lock().unwrap().len(), 2, "replugged: put back again");
}

/// The display coming back on (the wake) puts the saved colours on again though the board
/// never left; not while paused, during a scene, or while its vendor's app runs.
#[test]
fn a_wake_puts_the_saved_colours_back_on_a_board_that_stayed() {
    use super::super::away::Change;
    // The display is the only reason: a lock alone asks nothing of the lights.
    assert_eq!(lights_dark::edge(Change::DisplayOn), Some(false));
    assert_eq!(lights_dark::edge(Change::DisplayOff), Some(true));
    for c in [Change::Locked, Change::Unlocked] {
        assert_eq!(lights_dark::edge(c), None);
    }
    assert_eq!(dark_msg(true), Msg::Dark);
    let mut settings = Settings::default();
    settings.devices.insert(
        "103c:84fd".into(),
        Saved {
            colors: [("2".to_string(), "#112233".to_string())].into(),
            match_keyboard: false,
            effect: None,
        },
    );
    let wake = || dark_msg(false);
    let (mut w, sent) = worker(settings.clone());
    w.scan(&case_hid(), &mut nothing(), false, true);
    assert_eq!(sent.lock().unwrap().len(), 1, "on arrival");
    w.handle(wake(), false, &mut |_| {});
    assert_eq!(
        *sent.lock().unwrap(),
        vec![report(2, [0x11, 0x22, 0x33]); 2],
        "again at the wake"
    );
    w.handle(Msg::Woke { settled: true }, false, &mut |_| {});
    assert_eq!(sent.lock().unwrap().len(), 3, "and once after the wait");
    // Paused: nothing written, and nothing said about it.
    w.handle(wake(), true, &mut |_| {});
    assert_eq!(sent.lock().unwrap().len(), 3);
    assert!(w.snapshot().results.is_empty());
    // A scene has the boards: its frames draw them.
    w.handle(Msg::SceneStart, false, &mut |_| {});
    w.handle(wake(), false, &mut |_| {});
    assert_eq!(sent.lock().unwrap().len(), 3);
    // The vendor's app runs: it sets the board, as on arrival.
    let (mut w, sent) = worker(settings);
    w.scan(&case_hid(), &mut studio(), false, true);
    w.handle(wake(), false, &mut |_| {});
    assert!(sent.lock().unwrap().is_empty(), "Light Studio is running");
    // A board set to play its own effect, no colours saved: the effect is started again,
    // though the driver says it plays already, and with nothing steady written first.
    let mut settings = Settings::default();
    settings.devices.insert(
        "103c:84fd".into(),
        Saved {
            effect: Some("breathing".into()),
            ..Default::default()
        },
    );
    let (mut w, sent) = worker(settings);
    w.scan(&case_hid(), &mut nothing(), false, true);
    let arrival = take(&sent);
    assert!(!arrival.is_empty());
    w.handle(wake(), false, &mut |_| {});
    assert_eq!(take(&sent), arrival, "the same effect reports again");
    // A colour shown but not saved (a preview) is what goes back, not an older saved one.
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    assert_eq!(
        w.woke(false),
        0,
        "nothing known, nothing saved: nothing written"
    );
    assert!(take(&sent).is_empty());
}

/// The keyboard reports a solid colour at full saturation and brightness.
fn solid(hue: u16) -> KeyboardLights {
    KeyboardLights {
        hue,
        sat: 100,
        brightness: 100,
        effect: 0,
    }
}

fn grey() -> KeyboardLights {
    KeyboardLights {
        hue: 0,
        sat: 0,
        brightness: 50,
        effect: 0,
    }
}

/// #616: the effect table says which effects show the chosen colour, and that decides what
/// "Match keyboard" can copy.
#[test]
fn the_effect_table_decides_what_match_keyboard_copies() {
    use super::super::lights_page::{effect, EFFECTS};
    assert_eq!(EFFECTS, ["Solid", "Breathe", "Spectrum", "Swirl"]);
    let uses: Vec<bool> = (0..4).map(|n| effect(n).unwrap().uses_colour()).collect();
    assert_eq!(uses, [true, true, false, false]);
    assert_eq!(
        effect(3).unwrap().label(),
        "Swirl (rainbow; colour not used yet)"
    );
    assert_eq!(
        effect(2).unwrap().label(),
        "Spectrum (rainbow; colour not used yet)"
    );
    assert_eq!(effect(0).unwrap().label(), "Solid");
    // The match decision.
    let breathe = KeyboardLights {
        effect: 1,
        ..solid(240)
    };
    assert_eq!(
        breathe.colors(3),
        Some(vec![[0, 0, 255]; 3]),
        "its colour, steady"
    );
    for effect in [2, 3, 9] {
        assert_eq!(
            KeyboardLights {
                effect,
                ..solid(40)
            }
            .colors(5),
            None,
            "{effect}"
        );
    }
    // From the device layer's state (ZMK numbers its effects).
    let state = foxglove_devices::LightingState {
        on: true,
        hue: 40,
        sat: 100,
        brightness: 100,
        effect: foxglove_devices::Effect {
            id: "3".into(),
            params: vec![],
        },
        speed: 3,
        settled: true,
    };
    assert_eq!(
        KeyboardLights::from_state(&state),
        Some(KeyboardLights {
            effect: 3,
            ..solid(40)
        })
    );
}

/// #616, the sitting: the keyboard plays Swirl while its accent push failed. "Match
/// keyboard" gave the case the accent (gold); now the accent is ignored, the case keeps its
/// colours and the page says it can't match Swirl, and a solid colour is matched.
#[test]
fn match_keyboard_follows_the_keyboards_report_not_the_accent() {
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    let key = "103c:84fd".to_string();
    // Matching before any report: nothing written, and the page says why.
    w.handle(Msg::Match(key.clone(), true), false, &mut no_wait());
    assert!(sent.lock().unwrap().is_empty());
    assert!(w.status.as_deref().unwrap_or_default().contains("waiting"));
    // The accent sent toward the keyboard isn't what the keyboard shows.
    w.handle(Msg::Follow([0x9c, 0x6f, 0x05]), false, &mut no_wait());
    assert!(sent.lock().unwrap().is_empty(), "the accent isn't followed");
    let swirl = KeyboardLights {
        hue: 40,
        sat: 100,
        brightness: 100,
        effect: 3,
    };
    w.handle(Msg::Keyboard(swirl), false, &mut no_wait());
    assert!(
        sent.lock().unwrap().is_empty(),
        "nothing to copy from a rainbow"
    );
    let status = w.status.as_deref().unwrap_or_default().to_string();
    assert!(
        status.contains("plays Swirl, which")
            && !status.contains("colour not used yet")
            && status.contains("can't match"),
        "{status}"
    );
    // The keyboard goes back to a solid colour: so does the case, on every zone.
    w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
    let wrote = sent.lock().unwrap().clone();
    assert_eq!(wrote.len(), 5);
    for (r, z) in wrote.iter().zip([1, 2, 5, 6, 7]) {
        assert_eq!(*r, report(z, [0, 0, 255]), "zone {z}");
    }
}

#[test]
fn match_keyboard_follows_colour_changes_only() {
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    let key = "103c:84fd".to_string();
    w.handle(Msg::Keyboard(solid(0)), false, &mut no_wait());
    assert!(sent.lock().unwrap().is_empty(), "not matching yet");
    w.handle(Msg::Match(key.clone(), true), false, &mut no_wait());
    assert_eq!(sent.lock().unwrap().len(), 5, "the current colour, once");
    assert_eq!(sent.lock().unwrap()[4], report(7, [255, 0, 0]));
    w.handle(Msg::Keyboard(solid(0)), false, &mut no_wait());
    assert_eq!(sent.lock().unwrap().len(), 5, "same colour: nothing");
    w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
    assert_eq!(sent.lock().unwrap().len(), 10);
    // A manual pick stops matching.
    w.handle(
        Msg::Set {
            key: key.clone(),
            colors: vec![(0, [1, 2, 3])],
        },
        false,
        &mut no_wait(),
    );
    assert!(!w.settings.devices[&key].match_keyboard);
    w.handle(Msg::Keyboard(solid(120)), false, &mut no_wait());
    assert_eq!(sent.lock().unwrap().len(), 11);
    // Paused: the colour waits, and comes through once resumed.
    w.handle(Msg::Match(key.clone(), true), false, &mut no_wait());
    assert_eq!(sent.lock().unwrap().len(), 16);
    w.handle(Msg::Keyboard(grey()), true, &mut no_wait());
    assert_eq!(sent.lock().unwrap().len(), 16);
    w.handle(Msg::Keyboard(grey()), false, &mut no_wait());
    assert_eq!(sent.lock().unwrap().len(), 21);
}

const CASE: &str = "103c:84fd";

fn effect(name: Option<&str>) -> Msg {
    Msg::Effect {
        key: CASE.into(),
        effect: name.map(str::to_string),
    }
}

fn set(zone: usize, c: [u8; 3]) -> Msg {
    Msg::Set {
        key: CASE.into(),
        colors: vec![(zone, c)],
    }
}

/// One report of an effect of the board's own: the static one's layout with the effect,
/// its colour count, this colour's number, type 0x0A and the slow speed.
fn effect_report(zone: u8, mode: u8, count: u8, index: u8, c: [u8; 3]) -> Vec<u8> {
    let mut b = report(zone, c);
    b[3] = mode;
    b[4] = count;
    b[5] = index;
    b[0x31] = 0x0A;
    b[0x39] = 0x01;
    b
}

fn take(sent: &Sent) -> Vec<Vec<u8>> {
    std::mem::take(&mut *sent.lock().unwrap())
}

#[test]
fn breathing_plays_the_zone_colours_and_follows_new_ones() {
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    let row = w.snapshot_row(CASE).unwrap();
    let offered: Vec<_> = row.effects.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(offered, ["breathing", "colour cycle", "wave", "radial"]);
    assert_eq!(row.effect, None);
    // The cooler (not driven) and the mouse (Dynamic Lighting) offer none.
    let others = w.snapshot().devices;
    assert!(others
        .iter()
        .filter(|r| r.key != CASE)
        .all(|r| r.effects.is_empty()));
    w.handle(set(0, [1, 2, 3]), false, &mut no_wait());
    take(&sent);
    w.dirty = false;

    w.handle(effect(Some("breathing")), false, &mut no_wait());
    let got = take(&sent);
    assert_eq!(got.len(), 5, "one report a zone");
    assert_eq!(got[0], effect_report(1, 0x06, 1, 1, [1, 2, 3]));
    assert_eq!(got[4], effect_report(7, 0x06, 1, 1, [255, 255, 255]));
    assert_eq!(
        w.settings.devices[CASE].effect.as_deref(),
        Some("breathing")
    );
    assert!(w.dirty);
    let st = w.snapshot().status.unwrap();
    assert_eq!(
        (st.place.clone(), st.tone),
        (Place::Row(CASE.into()), Tone::Done)
    );
    assert!(st.ends_with(": breathing"), "{}", &*st);
    assert_eq!(
        w.snapshot_row(CASE).unwrap().effect.as_deref(),
        Some("breathing")
    );
    // Picked again: it plays already, nothing is sent.
    w.handle(effect(Some("breathing")), false, &mut no_wait());
    assert!(take(&sent).is_empty());

    // New colours: it breathes in them, and stays the pick.
    w.handle(set(0, [9, 9, 9]), false, &mut no_wait());
    let got = take(&sent);
    assert_eq!(got.len(), 6);
    assert_eq!(got[0], report(1, [9, 9, 9]));
    assert_eq!(got[1], effect_report(1, 0x06, 1, 1, [9, 9, 9]));
    assert_eq!(w.settings.devices[CASE].colors["1"], "#090909");
    assert_eq!(
        w.settings.devices[CASE].effect.as_deref(),
        Some("breathing")
    );
    // Identify blinks steady colours over it; it breathes again after.
    w.handle(Msg::Identify(CASE.into()), false, &mut no_wait());
    let got = take(&sent);
    assert_eq!(got[got.len() - 5], effect_report(1, 0x06, 1, 1, [9, 9, 9]));

    // Steady colours: the colours as they were, steady, and nothing more.
    w.handle(effect(None), false, &mut no_wait());
    let got = take(&sent);
    assert_eq!(got.len(), 5);
    assert_eq!(got[0], report(1, [9, 9, 9]));
    assert_eq!(w.settings.devices[CASE].effect, None);
    assert!(w.snapshot().status.unwrap().ends_with(": steady colours"));
    w.handle(effect(None), false, &mut no_wait());
    w.handle(set(1, [4, 4, 4]), false, &mut no_wait());
    assert_eq!(take(&sent), vec![report(2, [4, 4, 4])]);
}

#[test]
fn an_effect_in_its_own_colours_plays_until_colours_are_picked() {
    let mut settings = Settings::default();
    settings.devices.insert(
        CASE.into(),
        Saved {
            match_keyboard: true,
            ..Default::default()
        },
    );
    let (mut w, sent) = worker(settings);
    w.scan(&case_hid(), &mut nothing(), false, true);
    take(&sent);
    let spectrum = [
        [255, 0, 0],
        [255, 255, 0],
        [0, 255, 0],
        [0, 255, 255],
        [0, 0, 255],
        [255, 0, 255],
    ];

    w.handle(effect(Some("wave")), false, &mut no_wait());
    let got = take(&sent);
    assert_eq!(got.len(), 30, "six colours a zone");
    for (i, c) in spectrum.iter().enumerate() {
        assert_eq!(got[i], effect_report(1, 0x09, 6, i as u8 + 1, *c));
        assert_eq!(got[24 + i], effect_report(7, 0x09, 6, i as u8 + 1, *c));
    }
    let saved = &w.settings.devices[CASE];
    assert_eq!(saved.effect.as_deref(), Some("wave"));
    assert!(!saved.match_keyboard, "it can't show the keyboard's colour");
    let st = w.snapshot().status.unwrap();
    assert!(st.ends_with(": wave (Match keyboard off)"), "{}", &*st);
    // The keyboard's report doesn't draw over it.
    w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
    assert!(take(&sent).is_empty());

    // Colours picked: steady, in them.
    w.handle(set(0, [1, 2, 3]), false, &mut no_wait());
    assert_eq!(take(&sent), vec![report(1, [1, 2, 3])]);
    assert_eq!(w.settings.devices[CASE].effect, None);
    assert_eq!(w.snapshot_row(CASE).unwrap().effect, None);
    let st = w.snapshot().status.unwrap();
    assert!(
        st.ends_with(", steady"),
        "the row says the effect ended: {}",
        &*st
    );

    // Off: dark and steady.
    w.handle(effect(Some("radial")), false, &mut no_wait());
    assert_eq!(take(&sent)[0][3], 0x0A);
    assert!(w.snapshot().status.unwrap().ends_with(": radial"));
    w.handle(Msg::Off(CASE.into()), false, &mut no_wait());
    assert!(w.snapshot().status.unwrap().ends_with(": lights off"));
    assert_eq!(
        take(&sent),
        (0..5)
            .map(|i| report([1, 2, 5, 6, 7][i], [0; 3]))
            .collect::<Vec<_>>()
    );
    assert_eq!(w.settings.devices[CASE].effect, None);

    // Match keyboard turned on: steady, in the keyboard's colour.
    w.handle(effect(Some("colour cycle")), false, &mut no_wait());
    assert_eq!(take(&sent)[0][3], 0x07);
    w.handle(Msg::Match(CASE.into(), true), false, &mut no_wait());
    let got = take(&sent);
    assert_eq!(got.len(), 5, "steady colours, once");
    assert!(got.iter().all(|r| r[3] == 0x01));
    let saved = &w.settings.devices[CASE];
    assert!(saved.match_keyboard && saved.effect.is_none());
    let st = w.snapshot().status.unwrap();
    assert!(st.ends_with(": matching the keyboard, steady"), "{}", &*st);
    assert_eq!(w.drivers[CASE].effect(), None);
}

#[test]
fn breathing_with_match_keyboard_breathes_in_the_keyboards_colour() {
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    w.handle(Msg::Keyboard(solid(0)), false, &mut no_wait());
    w.handle(Msg::Match(CASE.into(), true), false, &mut no_wait());
    w.handle(effect(Some("breathing")), false, &mut no_wait());
    assert!(
        w.settings.devices[CASE].match_keyboard,
        "breathing keeps it"
    );
    take(&sent);
    w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
    let got = take(&sent);
    assert_eq!(got.len(), 10, "the new colour, then breathing in it");
    assert_eq!(got[0][3], 0x01);
    assert_eq!(got[5][3], 0x06);
    assert_eq!(&got[5][0x08..0x0B], &got[0][0x08..0x0B]);
    // Paused: the report isn't taken, and nothing is written.
    w.handle(Msg::Keyboard(solid(120)), true, &mut no_wait());
    assert!(take(&sent).is_empty());
}

#[test]
fn a_scene_and_a_lease_draw_over_the_effect_and_their_end_starts_it_again() {
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    w.handle(set(0, [1, 2, 3]), false, &mut no_wait());
    w.handle(effect(Some("breathing")), false, &mut no_wait());
    take(&sent);
    let frame = |c: [u8; 3]| (0..5).map(|i| (i, c)).collect::<Vec<_>>();

    w.handle(Msg::SceneStart, false, &mut no_wait());
    w.handle(
        Msg::SceneFrame {
            key: CASE.into(),
            colors: frame([5, 5, 5]),
        },
        false,
        &mut no_wait(),
    );
    let got = take(&sent);
    assert!(
        got.iter().all(|r| r[3] == 0x01),
        "the scene's steady colours"
    );
    assert_eq!(w.drivers[CASE].effect(), None);
    // Picked while the scene runs: saved, started at its end.
    w.handle(effect(Some("wave")), false, &mut no_wait());
    assert!(take(&sent).is_empty());
    let st = w.snapshot().status.unwrap();
    assert_eq!(st.tone, Tone::Note);
    assert!(
        st.ends_with(": wave starts when the scene ends"),
        "{}",
        &*st
    );
    // Colours picked meanwhile don't start it either.
    w.handle(effect(Some("breathing")), false, &mut no_wait());
    w.handle(set(1, [7, 7, 7]), false, &mut no_wait());
    assert!(take(&sent).iter().all(|r| r[3] == 0x01));
    // The end gives the colours back, then the effect; also while paused.
    w.handle(Msg::SceneEnd, true, &mut no_wait());
    let got = take(&sent);
    assert_eq!(got.len(), 10);
    assert_eq!(got[0], report(1, [1, 2, 3]));
    assert_eq!(got[5], effect_report(1, 0x06, 1, 1, [1, 2, 3]));
    assert_eq!(got[6], effect_report(2, 0x06, 1, 1, [7, 7, 7]));

    // A lease: the same.
    w.handle(
        Msg::LeaseShow {
            key: CASE.into(),
            colors: frame([8, 8, 8]),
        },
        false,
        &mut no_wait(),
    );
    assert!(take(&sent).iter().all(|r| r[3] == 0x01));
    w.handle(effect(Some("radial")), false, &mut no_wait());
    assert!(take(&sent).is_empty());
    assert!(w
        .snapshot()
        .status
        .unwrap()
        .ends_with(": radial starts once nothing else draws on it"));
    w.handle(Msg::LeaseEnd(CASE.into()), true, &mut no_wait());
    let got = take(&sent);
    assert_eq!(got.len(), 5 + 30);
    assert_eq!(got[0], report(1, [1, 2, 3]));
    assert_eq!(got[5][3], 0x0A);
}

#[test]
fn an_arriving_board_gets_its_colours_then_its_effect() {
    let mut settings = Settings::default();
    settings.devices.insert(
        CASE.into(),
        Saved {
            colors: [("1".to_string(), "#112233".to_string())].into(),
            effect: Some("breathing".into()),
            ..Default::default()
        },
    );
    // The vendor's app runs: nothing is written, as for colours.
    let (mut w, sent) = worker(settings.clone());
    w.scan(&case_hid(), &mut studio(), false, true);
    assert!(take(&sent).is_empty());
    // Paused: nothing either.
    let (mut w, sent) = worker(settings.clone());
    w.scan(&case_hid(), &mut nothing(), true, true);
    assert!(take(&sent).is_empty());
    w.handle(effect(Some("wave")), true, &mut no_wait());
    assert!(take(&sent).is_empty());
    assert!(w.snapshot().status.unwrap().contains("paused"));
    assert_eq!(
        w.settings.devices[CASE].effect.as_deref(),
        Some("breathing")
    );

    let (mut w, sent) = worker(settings);
    w.scan(&case_hid(), &mut nothing(), false, true);
    let got = take(&sent);
    assert_eq!(got.len(), 6);
    assert_eq!(got[0], report(1, [0x11, 0x22, 0x33]));
    assert_eq!(got[1], effect_report(1, 0x06, 1, 1, [0x11, 0x22, 0x33]));
    assert_eq!(
        w.snapshot_row(CASE).unwrap().effect.as_deref(),
        Some("breathing")
    );
    // A rescan with the board still there writes nothing.
    w.scan(&case_hid(), &mut nothing(), false, true);
    assert!(take(&sent).is_empty());
}

#[test]
fn an_effect_the_board_lacks_is_refused_and_old_settings_load() {
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    take(&sent);
    // Blinking is in the board's catalog entry, but Foxglove never starts it.
    for name in ["blinking", "strobe"] {
        w.handle(effect(Some(name)), false, &mut no_wait());
        let st = w.snapshot().status.unwrap();
        assert_eq!(st.tone, Tone::Problem);
        assert!(st.contains("no effect of its own called"), "{}", &*st);
    }
    assert!(take(&sent).is_empty());
    assert!(!w.dirty && !w.settings.devices.contains_key(CASE));
    // A device with none (the mouse), and one that's gone.
    for key in [MOUSE, "gone"] {
        w.handle(
            Msg::Effect {
                key: key.into(),
                effect: Some("breathing".into()),
            },
            false,
            &mut no_wait(),
        );
        assert_eq!(w.snapshot().status.unwrap().tone, Tone::Problem);
    }
    assert!(!w.dirty);

    // Settings from before the key load as steady colours, and steady saves no key.
    let old: Settings = toml::from_str("[devices.\"103c:84fd\"]\nmatch_keyboard = true\n").unwrap();
    assert_eq!(old.devices[CASE].effect, None);
    assert!(!toml::to_string(&old).unwrap().contains("effect"));
    let mut new = old.clone();
    new.devices.get_mut(CASE).unwrap().effect = Some("wave".into());
    let text = toml::to_string(&new).unwrap();
    assert!(text.contains("effect = \"wave\""), "{text}");
    assert_eq!(toml::from_str::<Settings>(&text).unwrap(), new);
}

#[test]
fn off_identify_and_pause() {
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    let key = "103c:84fd".to_string();
    w.handle(Msg::Off(key.clone()), true, &mut no_wait());
    assert!(sent.lock().unwrap().is_empty(), "paused: refused");
    let refused = w.snapshot().status.unwrap();
    assert!(refused.contains("paused"));
    // The refusal shows on the row that was clicked, not the card.
    assert_eq!(refused.place, Place::Row(key.clone()));
    assert_eq!(refused.tone, Tone::Problem);
    w.handle(Msg::Off(key.clone()), false, &mut no_wait());
    assert_eq!(sent.lock().unwrap()[0], report(1, [0, 0, 0]));
    sent.lock().unwrap().clear();
    let mut waits = 0;
    w.handle(Msg::Identify(key.clone()), false, &mut |_| waits += 1);
    assert_eq!(waits, pcl::IDENTIFY_STEPS);
    let sent = sent.lock().unwrap();
    assert_eq!(sent.len(), 5 * pcl::IDENTIFY_STEPS + 5);
    assert_eq!(sent[sent.len() - 1], report(7, [0, 0, 0]), "back to off");
    w.handle(Msg::Off("gone".into()), false, &mut no_wait());
    assert!(w.snapshot().status.unwrap().contains("isn't connected"));
}

/// A3b: each request's result goes where it was asked for.
#[test]
fn place_of_names_where_a_result_shows() {
    let key = "103c:84fd".to_string();
    let row = Place::Row(key.clone());
    for msg in [
        Msg::Set {
            key: key.clone(),
            colors: vec![],
        },
        Msg::Show {
            key: key.clone(),
            colors: vec![],
        },
        Msg::Off(key.clone()),
        Msg::Identify(key.clone()),
        Msg::Match(key.clone(), true),
        Msg::Recalibrate(key.clone()),
    ] {
        assert_eq!(place_of(&msg), row, "{msg:?}");
    }
    let lamp = Msg::KeyboardLamp {
        key: "1d50:615e".into(),
        look: None,
        calibration: None,
        animated: false,
    };
    assert_eq!(place_of(&lamp), Place::Keyboard);
    assert_eq!(place_of(&Msg::KeyboardLampRelease), Place::Keyboard);
    assert_eq!(place_of(&Msg::RemoveLocal(1, 2)), Place::Sources);
    assert_eq!(
        place_of(&Msg::TestZone {
            vid: 1,
            pid: 2,
            path: "p".into(),
            protocol: Protocol::OmenTracer,
            zone: 0,
        }),
        Place::Sources
    );
    for msg in [
        Msg::Scan,
        Msg::SceneStart,
        Msg::SceneEnd,
        Msg::OpenRgbConnect,
    ] {
        assert_eq!(place_of(&msg), Place::Card, "{msg:?}");
    }
}

/// A3b review: the keyboard's report re-matches every "Match keyboard" device, and that
/// automatic write used to replace the one shared result, so a keyboard-card problem went
/// at once. Each place keeps its own now, and an automatic match shows no green chip.
#[test]
fn an_automatic_match_keeps_other_places_results() {
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    let key = "103c:84fd".to_string();
    let row = Place::Row(key.clone());
    let at =
        |w: &Worker, place: &Place| w.snapshot().results.into_iter().find(|r| &r.place == place);
    w.handle(Msg::Match(key.clone(), true), false, &mut no_wait());
    assert!(at(&w, &row).unwrap().contains("waiting"));
    // The keyboard card's pick, with no keyboard under Dynamic Lighting: a problem there.
    w.handle(
        Msg::KeyboardLamp {
            key: "1d50:615e".into(),
            look: Some(solid(0)),
            calibration: None,
            animated: false,
        },
        false,
        &mut no_wait(),
    );
    let problem = at(&w, &Place::Keyboard).expect("the keyboard card's problem");
    assert_eq!(problem.tone, Tone::Problem);
    // The keyboard reports a colour: the matched case follows it.
    w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
    assert_eq!(sent.lock().unwrap().len(), 5, "the case matched");
    assert_eq!(
        at(&w, &Place::Keyboard).as_ref(),
        Some(&problem),
        "the keyboard card's problem still shows"
    );
    assert_eq!(
        at(&w, &row),
        None,
        "no chip nobody clicked for, and the stale note went"
    );
    // The local API's last word is unchanged: the write's own.
    assert!(w
        .snapshot()
        .status
        .unwrap()
        .contains("matching the keyboard"));
    // A click's own confirmation on the row outlives the next automatic match.
    w.handle(Msg::Match(key.clone(), true), false, &mut no_wait());
    let clicked = at(&w, &row).expect("the click's chip");
    assert_eq!(clicked.tone, Tone::Done);
    w.handle(Msg::Keyboard(solid(0)), false, &mut no_wait());
    assert_eq!(sent.lock().unwrap().len(), 15);
    assert_eq!(at(&w, &row), Some(clicked));
    assert_eq!(at(&w, &Place::Keyboard), Some(problem));
}

/// A3b review: two rows' results stand side by side, each replacing only its own; a row's
/// result goes with its device.
#[test]
fn two_rows_results_stand_side_by_side() {
    let (mut w, _) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    let key = "103c:84fd".to_string();
    w.handle(Msg::Off("gone".into()), false, &mut no_wait());
    w.handle(Msg::Off(key.clone()), false, &mut no_wait());
    let results = w.snapshot().results;
    let of = |k: &str| {
        results
            .iter()
            .find(|r| r.place == Place::Row(k.into()))
            .cloned()
    };
    assert!(
        of("gone").unwrap().contains("isn't connected"),
        "{results:?}"
    );
    assert_eq!(of(&key).unwrap().tone, Tone::Done, "{results:?}");
    // Another result for the case replaces the case's alone.
    w.handle(Msg::Off(key.clone()), true, &mut no_wait());
    let results = w.snapshot().results;
    assert_eq!(results.len(), 2, "{results:?}");
    assert!(results
        .iter()
        .any(|r| r.place == Place::Row(key.clone()) && r.contains("paused")));
    // A scan without "gone" (never found) drops its row's result; the case's stays.
    w.scan(&case_hid(), &mut nothing(), false, false);
    let results = w.snapshot().results;
    assert_eq!(results.len(), 1, "{results:?}");
    assert_eq!(results[0].place, Place::Row(key));
    // The case unplugged: its result goes too.
    w.scan(&[], &mut nothing(), false, false);
    assert!(w.snapshot().results.is_empty());
}

#[test]
fn identify_with_no_prior_state_restores_the_saved_colours() {
    // Saved colours, but the board arrived while Light Studio ran: nothing was written,
    // so Foxglove knows no colours for it.
    let mut settings = Settings::default();
    settings.devices.insert(
        "103c:84fd".into(),
        Saved {
            colors: [("1".to_string(), "#112233".to_string())].into(),
            match_keyboard: false,
            effect: None,
        },
    );
    let (mut w, sent) = worker(settings);
    w.scan(&case_hid(), &mut studio(), false, true);
    assert!(sent.lock().unwrap().is_empty());
    w.handle(Msg::Identify("103c:84fd".into()), false, &mut no_wait());
    let sent = sent.lock().unwrap().clone();
    let back = &sent[sent.len() - 5..];
    assert_eq!(back[0], report(1, [0x11, 0x22, 0x33]), "the saved colour");
    assert_eq!(
        back[1],
        report(2, [255, 255, 255]),
        "nothing saved: white, not dark"
    );
}

#[test]
fn colours_go_through_the_calibration_and_a_palette_change_keeps_it() {
    use foxglove_devices::calibration::{self, Calibration, DeviceCalibration};
    let key = "103c:84fd:PCLIGHTS1";
    let mut hid = case_hid();
    hid[0].serial = Some("PCLIGHTS1".into());
    let (mut w, sent) = worker(Settings::default());
    w.scan(&hid, &mut nothing(), false, true);
    let warm = DeviceCalibration {
        device: Calibration {
            gain: [1.0, 0.8, 0.5],
            ..Default::default()
        },
        zones: [(
            "7".to_string(),
            Calibration {
                brightness: 0.5,
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    };
    calibration::global().set_device(key, Some(warm.clone()));
    let cal = |zone: &str, c: [u8; 3]| {
        let out = warm.zone(Some(zone)).apply_rgb(rgb(c));
        [out.r, out.g, out.b]
    };
    let orange = [0xf0, 0x8a, 0x3c];
    let pine = [0x5f, 0xc4, 0x8e];
    w.handle(
        Msg::Set {
            key: key.into(),
            colors: vec![(0, orange), (4, orange)],
        },
        false,
        &mut no_wait(),
    );
    // A new palette: other colours, the same calibration.
    w.handle(
        Msg::Set {
            key: key.into(),
            colors: vec![(0, pine), (4, pine)],
        },
        false,
        &mut no_wait(),
    );
    assert_eq!(
        *sent.lock().unwrap(),
        vec![
            report(1, cal("1", orange)),
            report(7, cal("7", orange)),
            report(1, cal("1", pine)),
            report(7, cal("7", pine)),
        ],
        "zone 7 has its own calibration"
    );
    assert_eq!(calibration::global().device(key), Some(warm));
    // Saved and shown: the palette's colours, not the calibrated ones.
    assert_eq!(w.settings.devices[key].colors["1"], "#5fc48e");
    assert_eq!(w.snapshot().devices[0].zones[0].1, Some(pine));
    // A new calibration: Recalibrate sends the same palette through it, saving nothing;
    // zones never set go white, never dark.
    sent.lock().unwrap().clear();
    w.dirty = false;
    calibration::global().set_device(key, None);
    w.handle(Msg::Recalibrate(key.into()), false, &mut no_wait());
    let white = [255, 255, 255];
    assert_eq!(
        *sent.lock().unwrap(),
        vec![
            report(1, pine),
            report(2, white),
            report(5, white),
            report(6, white),
            report(7, pine)
        ]
    );
    assert!(!w.dirty);
}

#[test]
fn show_writes_without_saving_and_only_the_latest_of_a_burst() {
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    let key = "103c:84fd".to_string();
    let show = |c: u8| Msg::Show {
        key: key.clone(),
        colors: vec![(0, [c, c, c])],
    };
    let batch = latest_shows(vec![show(1), Msg::Scan, show(2), show(3)]);
    assert_eq!(batch, vec![Msg::Scan, show(3)]);
    for m in batch.into_iter().filter(|m| *m != Msg::Scan) {
        w.handle(m, false, &mut no_wait());
    }
    assert_eq!(*sent.lock().unwrap(), vec![report(1, [3, 3, 3])]);
    assert!(
        !w.dirty && !w.settings.devices.contains_key(&key),
        "not saved"
    );
    w.handle(show(9), true, &mut no_wait());
    assert_eq!(sent.lock().unwrap().len(), 1, "paused: refused");
}

#[test]
fn colours_convert() {
    assert_eq!(hsv_rgb(0, 100, 100), [255, 0, 0]);
    assert_eq!(hsv_rgb(120, 100, 100), [0, 255, 0]);
    assert_eq!(hsv_rgb(240, 100, 50), [0, 0, 128]);
    assert_eq!(hsv_rgb(26, 0, 100), [255, 255, 255]);
    assert_eq!(parse_hex(&hex([1, 0xab, 0xff])), Some([1, 0xab, 0xff]));
    assert_eq!(parse_hex("f08a3c"), None);
    assert_eq!(parse_hex("#f08a3"), None);
}

/// What a fake Dynamic Lighting device was asked: `None` index = every lamp.
type LampCalls = Arc<Mutex<Vec<(String, Option<usize>, [u8; 3])>>>;

/// A fake LampArray of any vendor: records each write under its key.
struct FakeLamps {
    key: String,
    count: usize,
    calls: LampCalls,
    access: Arc<Mutex<pcl::LampAccess>>,
}

impl pcl::LampHandle for FakeLamps {
    fn lamp_count(&self) -> usize {
        self.count
    }
    fn access(&self) -> pcl::LampAccess {
        *self.access.lock().unwrap()
    }
    fn set_all(&mut self, c: Rgb) -> foxglove_devices::Result<()> {
        let call = (self.key.clone(), None, [c.r, c.g, c.b]);
        self.calls.lock().unwrap().push(call);
        Ok(())
    }
    fn set_lamps(&mut self, lamps: &[(usize, Rgb)]) -> foxglove_devices::Result<()> {
        let mut calls = self.calls.lock().unwrap();
        for &(i, c) in lamps {
            calls.push((self.key.clone(), Some(i), [c.r, c.g, c.b]));
        }
        Ok(())
    }
}

/// Opens a fake for every Dynamic Lighting device, sized by its lamps.
fn fake_lamps(calls: &LampCalls) -> LampOpener {
    fake_lamps_with(calls, &Arc::default())
}

/// The same, with what Windows lets Foxglove do with them set by the test.
fn fake_lamps_with(calls: &LampCalls, access: &Arc<Mutex<pcl::LampAccess>>) -> LampOpener {
    let (calls, access) = (calls.clone(), access.clone());
    Box::new(move |f: &Found| {
        Some(Box::new(FakeLamps {
            key: f.key.clone(),
            count: f.zones.len(),
            calls: calls.clone(),
            access: access.clone(),
        }) as Box<dyn pcl::LampHandle>)
    })
}

/// A Dynamic Lighting device whose writes fail, as Windows' would for a device gone.
struct BrokenLamps(usize);

impl pcl::LampHandle for BrokenLamps {
    fn lamp_count(&self) -> usize {
        self.0
    }
    fn set_all(&mut self, _: Rgb) -> foxglove_devices::Result<()> {
        Err(DeviceError::Backend("the device is gone".into()))
    }
    fn set_lamps(&mut self, _: &[(usize, Rgb)]) -> foxglove_devices::Result<()> {
        Err(DeviceError::Backend("the device is gone".into()))
    }
}

/// #691's health signal: each Dynamic Lighting device reports found, controllable, what
/// Windows lets Foxglove do and how the last apply went, and the rows change when they do.
#[test]
fn the_health_rows_follow_each_lamp_arrays_state() {
    use crate::foxglove::lamp_health::{from_snapshot, rows, Apply, Level};
    let calls = LampCalls::default();
    let access = Arc::new(Mutex::new(pcl::LampAccess::default()));
    let (w, _) = worker(Settings::default());
    let mut w = w.with_lamp_opener(fake_lamps_with(&calls, &access));
    w.scan(&case_hid(), &mut nothing(), false, true);
    let health = |w: &Worker| {
        let s = w.snapshot();
        from_snapshot(&s, &s.lamp_applies, false)
    };
    let h = health(&w);
    assert_eq!(h.len(), 1, "only the Dynamic Lighting device");
    assert_eq!(
        (h[0].lamps, h[0].controllable, h[0].last_apply.clone()),
        (2, true, None)
    );
    w.handle(Msg::Off(MOUSE.into()), false, &mut no_wait());
    assert_eq!(health(&w)[0].last_apply, Some(Apply::Ok));
    // Windows takes it: the Windows row warns.
    access.lock().unwrap().available = false;
    w.handle(Msg::LampChanged(MOUSE.into()), false, &mut no_wait());
    let r = rows(&health(&w)[0]);
    assert_eq!(r[2].level, Level::Warn, "{r:?}");
    // A device whose writes fail: the last apply fails, with the reason.
    let (w2, _) = worker(Settings::default());
    let mut w2 = w2.with_lamp_opener(Box::new(|f: &Found| {
        Some(Box::new(BrokenLamps(f.zones.len())) as Box<dyn pcl::LampHandle>)
    }));
    w2.scan(&case_hid(), &mut nothing(), false, true);
    w2.handle(Msg::Off(MOUSE.into()), false, &mut no_wait());
    let r = rows(&health(&w2)[0]);
    assert_eq!(r[3].level, Level::Fail);
    assert!(r[3].detail.contains("the device is gone"), "{r:?}");
    // The case board isn't a Dynamic Lighting device: no rows, no apply noted.
    w2.handle(Msg::Off("103c:84fd".into()), false, &mut no_wait());
    assert!(!w2.snapshot().lamp_applies.contains_key("103c:84fd"));
    // No handle: found, not controllable.
    let (mut bare, _) = worker(Settings::default());
    bare.scan(&case_hid(), &mut nothing(), false, true);
    let r = rows(&health(&bare)[0]);
    assert_eq!((r[1].level, r.len()), (Level::Warn, 3));
}

/// #754: a keyboard that is also a LampArray isn't a device here (its link drives it), but
/// the snapshot names it, so the health view's Dynamic Lighting rows aren't silent on it.
#[test]
fn a_keyboards_lamp_array_is_named_but_not_driven() {
    let calls = LampCalls::default();
    let (w, _) = worker(Settings::default());
    let mut w = w.with_lamp_opener(fake_lamps(&calls));
    w.scan(&hid_with_corne(), &mut nothing(), false, true);
    let s = w.snapshot();
    assert!(
        s.devices.iter().all(|d| d.key != "1d50:615e"),
        "not driven here"
    );
    let k: Vec<_> = s
        .keyboard_lamp_arrays
        .iter()
        .map(|k| (k.key.as_str(), k.name.as_str(), k.bluetooth))
        .collect();
    assert_eq!(k, vec![("1d50:615e", "Eyelash Corne", false)]);
    let rows = crate::foxglove::lamp_health::keyboard_rows(&s.keyboard_lamp_arrays, false);
    assert_eq!(rows[0].item, "Eyelash Corne (keyboard) · Found");
}

/// The case's devices and a keyboard that is also a LampArray (#754).
fn hid_with_corne() -> Vec<HidEntry> {
    let mut hid = case_hid();
    for (page, usage, path) in [
        (1, 6, "corne-keys"),
        (0xff60, 0x61, "corne-raw"),
        (0x59, 1, "corne-lamps"),
    ] {
        hid.push(HidEntry {
            vid: 0x1d50,
            pid: 0x615e,
            usage_page: page,
            usage,
            path: path.into(),
            product: Some("Eyelash Corne".into()),
            ..Default::default()
        });
    }
    hid
}

/// #749 b: while Windows Dynamic Lighting holds the keyboard's lights, the Keyboard card's
/// picks go through the keyboard's own LampArray: opened once by the same opener as any
/// Dynamic Lighting device, a colour on every lamp, dark for off, a rainbow left alone.
/// Windows giving it back puts the pick back; the lights' release lets it go; nothing is
/// saved as a device's colours, and nothing is written while paused.
#[test]
fn a_held_keyboards_picks_go_through_its_own_lamparray() {
    let calls = LampCalls::default();
    let access = Arc::new(Mutex::new(pcl::LampAccess::default()));
    let opened = Arc::new(Mutex::new(Vec::<String>::new()));
    let opener: LampOpener = {
        let (calls, access, opened) = (calls.clone(), access.clone(), opened.clone());
        Box::new(move |f: &Found| {
            opened.lock().unwrap().push(f.key.clone());
            Some(Box::new(FakeLamps {
                key: f.key.clone(),
                count: f.zones.len(),
                calls: calls.clone(),
                access: access.clone(),
            }) as Box<dyn pcl::LampHandle>)
        })
    };
    let (w, _) = worker(Settings::default());
    let mut w = w.with_lamp_opener(opener);
    w.scan(&hid_with_corne(), &mut nothing(), false, true);
    opened.lock().unwrap().clear();
    const KB: &str = "1d50:615e";
    let look = |w: &mut Worker, look: Option<KeyboardLights>| {
        w.handle(
            Msg::KeyboardLamp {
                key: KB.into(),
                look,
                calibration: None,
                animated: false,
            },
            false,
            &mut no_wait(),
        );
    };
    let drained = || calls.lock().unwrap().drain(..).collect::<Vec<_>>();
    look(&mut w, Some(solid(0)));
    assert_eq!(drained(), vec![(KB.to_string(), None, [255, 0, 0])]);
    assert_eq!(*opened.lock().unwrap(), [KB], "opened like any LampArray");
    assert_eq!(
        w.status.as_deref(),
        Some("Eyelash Corne: shown through Windows Dynamic Lighting")
    );
    // Breathe shows its colour steady; Spectrum has none to show: the lamps keep theirs.
    look(
        &mut w,
        Some(KeyboardLights {
            effect: 1,
            ..solid(240)
        }),
    );
    assert_eq!(drained(), vec![(KB.to_string(), None, [0, 0, 255])]);
    look(
        &mut w,
        Some(KeyboardLights {
            effect: 2,
            ..solid(0)
        }),
    );
    assert!(drained().is_empty());
    assert!(
        w.status
            .as_deref()
            .unwrap()
            .contains("Spectrum is a rainbow"),
        "{:?}",
        w.status
    );
    look(&mut w, None);
    assert_eq!(drained(), vec![(KB.to_string(), None, [0, 0, 0])]);
    assert_eq!(opened.lock().unwrap().len(), 1, "opened once");
    // Not in front: set, and Windows shows it when Foxglove may again (its event).
    access.lock().unwrap().available = false;
    look(&mut w, Some(solid(120)));
    assert!(w
        .status
        .as_deref()
        .unwrap()
        .contains("while Foxglove's window is in front"));
    drained();
    w.handle(Msg::LampChanged(KB.into()), false, &mut no_wait());
    assert!(drained().is_empty(), "Windows keeps it: nothing");
    access.lock().unwrap().available = true;
    w.handle(Msg::LampChanged(KB.into()), false, &mut no_wait());
    assert_eq!(drained(), vec![(KB.to_string(), None, [0, 255, 0])]);
    // Never a device row or saved colours: the keyboard keeps its own look.
    let s = w.snapshot();
    assert!(s.devices.iter().all(|d| d.key != KB));
    assert!(!w.settings.devices.contains_key(KB));
    assert_eq!(
        s.lamp_applies.get(KB),
        Some(&super::super::lamp_health::Apply::Ok)
    );
    // Paused (#404): refused.
    look(&mut w, Some(solid(0)));
    drained();
    w.handle(
        Msg::KeyboardLamp {
            key: KB.into(),
            look: None,
            calibration: None,
            animated: false,
        },
        true,
        &mut no_wait(),
    );
    assert!(drained().is_empty());
    // Windows let go: the LampArray goes; Windows giving it back later writes nothing,
    // and the next hold's pick opens it again.
    w.handle(Msg::KeyboardLampRelease, false, &mut no_wait());
    w.handle(Msg::LampChanged(KB.into()), false, &mut no_wait());
    assert!(drained().is_empty());
    look(&mut w, Some(solid(0)));
    assert_eq!(opened.lock().unwrap().len(), 2);
    // The keyboard unplugged: let go; a pick then says it isn't listed.
    drained();
    w.scan(&case_hid(), &mut nothing(), false, true);
    look(&mut w, Some(solid(0)));
    assert!(drained().is_empty());
    assert_eq!(
        w.status.as_deref(),
        Some("The keyboard isn't listed under Dynamic Lighting now")
    );
}

/// #749 b follow-up: the Keyboard card's pick through the keyboard's LampArray goes through
/// the keyboard's colour calibration (its key), as its host-link colour does, also when
/// Windows gives the lamps back; off stays dark.
#[test]
fn a_held_keyboards_pick_goes_through_its_calibration() {
    use foxglove_devices::calibration::{self, Calibration, DeviceCalibration};
    let cal_key = "1d50:615e:CAL749D";
    let warm = DeviceCalibration {
        device: Calibration {
            gain: [1.0, 0.5, 0.25],
            ..Default::default()
        },
        ..Default::default()
    };
    calibration::global().set_device(cal_key, Some(warm.clone()));
    let calls = LampCalls::default();
    let access = Arc::new(Mutex::new(pcl::LampAccess::default()));
    let opener: LampOpener = {
        let (calls, access) = (calls.clone(), access.clone());
        Box::new(move |f: &Found| {
            Some(Box::new(FakeLamps {
                key: f.key.clone(),
                count: f.zones.len(),
                calls: calls.clone(),
                access: access.clone(),
            }) as Box<dyn pcl::LampHandle>)
        })
    };
    let (w, _) = worker(Settings::default());
    let mut w = w.with_lamp_opener(opener);
    w.scan(&hid_with_corne(), &mut nothing(), false, true);
    const KB: &str = "1d50:615e";
    let look = |w: &mut Worker, look: Option<KeyboardLights>| {
        w.handle(
            Msg::KeyboardLamp {
                key: KB.into(),
                look,
                calibration: Some(cal_key.into()),
                animated: false,
            },
            false,
            &mut no_wait(),
        );
    };
    let drained = || calls.lock().unwrap().drain(..).collect::<Vec<_>>();
    let yellow = warm.zone(None).apply_rgb(rgb([255, 255, 0]));
    let yellow = [yellow.r, yellow.g, yellow.b];
    assert_ne!(yellow, [255, 255, 0], "the calibration changes it");
    look(&mut w, Some(solid(60)));
    assert_eq!(drained(), vec![(KB.to_string(), None, yellow)]);
    // Windows gives the lamps back: the same pick, calibrated as now.
    w.handle(Msg::LampChanged(KB.into()), false, &mut no_wait());
    assert_eq!(drained(), vec![(KB.to_string(), None, yellow)]);
    look(&mut w, None);
    assert_eq!(drained(), vec![(KB.to_string(), None, [0, 0, 0])]);
    calibration::global().set_device(cal_key, None);
}

/// #768: an effect the scene engine animates (`scene_card`) lets the steady handle go and
/// writes nothing here, so the two never draw over each other; the status names it. A
/// running scene comes first: a steady pick is kept and shows at its end, and an animated
/// one says it waits.
#[test]
fn an_animated_pick_lets_go_and_a_scene_comes_first() {
    let calls = LampCalls::default();
    let opened = Arc::new(Mutex::new(0));
    let opener: LampOpener = {
        let (calls, opened) = (calls.clone(), opened.clone());
        Box::new(move |f: &Found| {
            if f.key == "1d50:615e" {
                *opened.lock().unwrap() += 1;
            }
            Some(Box::new(FakeLamps {
                key: f.key.clone(),
                count: f.zones.len(),
                calls: calls.clone(),
                access: Arc::default(),
            }) as Box<dyn pcl::LampHandle>)
        })
    };
    let (w, _) = worker(Settings::default());
    let mut w = w.with_lamp_opener(opener);
    w.scan(&hid_with_corne(), &mut nothing(), false, true);
    const KB: &str = "1d50:615e";
    let look = |w: &mut Worker, look: Option<KeyboardLights>, animated: bool| {
        w.handle(
            Msg::KeyboardLamp {
                key: KB.into(),
                look,
                calibration: None,
                animated,
            },
            false,
            &mut no_wait(),
        );
    };
    // The keyboard's writes only (a scene's end puts the other devices back too).
    let drained = || {
        calls
            .lock()
            .unwrap()
            .drain(..)
            .filter(|c| c.0 == KB)
            .collect::<Vec<_>>()
    };
    look(&mut w, Some(solid(0)), false);
    assert_eq!(drained(), vec![(KB.to_string(), None, [255, 0, 0])]);
    let spectrum = KeyboardLights {
        effect: 2,
        ..solid(0)
    };
    look(&mut w, Some(spectrum), true);
    assert!(drained().is_empty(), "the scene engine draws it");
    assert_eq!(
        w.status.as_deref(),
        Some("Eyelash Corne: Spectrum runs through Windows Dynamic Lighting")
    );
    // Let go: Windows giving the lamps back puts no steady colour over the effect.
    w.handle(Msg::LampChanged(KB.into()), false, &mut no_wait());
    assert!(drained().is_empty());
    // A scene runs: a steady pick is kept for its end; an animated one waits too.
    w.handle(Msg::SceneStart, false, &mut no_wait());
    look(&mut w, Some(solid(240)), false);
    assert!(drained().is_empty(), "the scene draws the keyboard");
    let waits = "Eyelash Corne: a scene is running; this look shows when it ends";
    assert_eq!(w.status.as_deref(), Some(waits));
    w.handle(Msg::SceneEnd, false, &mut no_wait());
    assert_eq!(drained(), vec![(KB.to_string(), None, [0, 0, 255])]);
    w.handle(Msg::SceneStart, false, &mut no_wait());
    look(&mut w, Some(spectrum), true);
    assert_eq!(w.status.as_deref(), Some(waits));
    w.handle(Msg::SceneEnd, false, &mut no_wait());
    assert!(
        drained().is_empty(),
        "the effect comes back from scene_card"
    );
    assert_eq!(*opened.lock().unwrap(), 2, "opened again after the let-go");
}

/// #691: "Match keyboard" on a Dynamic Lighting device follows the keyboard's report (so
/// the accent or wallpaper it follows), a scene holds it without the worker writing, and
/// the scene's end puts the matched colour back.
#[test]
fn a_lamp_array_matches_the_keyboard_and_comes_back_after_a_scene() {
    let calls = LampCalls::default();
    let (w, _) = worker(Settings::default());
    let mut w = w.with_lamp_opener(fake_lamps(&calls));
    w.scan(&case_hid(), &mut nothing(), false, true);
    w.handle(Msg::Keyboard(solid(0)), false, &mut no_wait());
    w.handle(Msg::Match(MOUSE.into(), true), false, &mut no_wait());
    let red = (MOUSE.to_string(), None, [255, 0, 0]);
    assert_eq!(
        calls.lock().unwrap().drain(..).collect::<Vec<_>>(),
        vec![red.clone()]
    );
    assert!(w.snapshot_row(MOUSE).unwrap().match_keyboard);
    // A scene takes the lights (its own writer draws on the device): the worker keeps out.
    w.handle(Msg::SceneStart, false, &mut no_wait());
    w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
    w.handle(Msg::LampChanged(MOUSE.into()), false, &mut no_wait());
    assert!(calls.lock().unwrap().is_empty(), "the scene holds it");
    // Its end: the colour the keyboard shows now.
    w.handle(Msg::SceneEnd, false, &mut no_wait());
    let back = calls.lock().unwrap().drain(..).collect::<Vec<_>>();
    assert_eq!(back, vec![(MOUSE.to_string(), None, [0, 0, 255])]);
}

/// #179: as Windows' background controller, a device Windows hands to Foxglove that it set
/// nothing on yet gets the resting look (white without saved colours), not whatever another
/// controller left; in front only, it is left alone as before.
#[test]
fn the_background_controller_gives_a_new_device_its_resting_look() {
    for background in [false, true] {
        let calls = LampCalls::default();
        let access = Arc::new(Mutex::new(pcl::LampAccess::default()));
        let (w, _) = worker(Settings::default());
        let mut w = w
            .with_background(background)
            .with_lamp_opener(fake_lamps_with(&calls, &access));
        w.scan(&case_hid(), &mut nothing(), false, true);
        calls.lock().unwrap().clear();
        w.handle(Msg::LampChanged(MOUSE.into()), false, &mut no_wait());
        let wrote = calls.lock().unwrap().clone();
        if background {
            assert!(!wrote.is_empty(), "the resting look");
            assert!(wrote
                .iter()
                .all(|(k, _, c)| k == MOUSE && *c == [255, 255, 255]));
        } else {
            assert!(wrote.is_empty(), "front only: nothing it didn't set");
        }
    }
}

/// #691: Windows takes the device (Foxglove's window went to the back, another app came
/// first) and gives it back: on its event the colours go on again, and the page knows
/// which it is. Nothing polls; nothing is written while Windows keeps it.
#[test]
fn a_lamp_array_gets_its_colours_back_when_windows_gives_it_back() {
    let calls = LampCalls::default();
    let access = Arc::new(Mutex::new(pcl::LampAccess::default()));
    let (w, _) = worker(Settings::default());
    let mut w = w.with_lamp_opener(fake_lamps_with(&calls, &access));
    w.scan(&case_hid(), &mut nothing(), false, true);
    let pine = [0x5f, 0xc4, 0x8e];
    w.handle(
        Msg::Set {
            key: MOUSE.into(),
            colors: vec![(0, pine)],
        },
        false,
        &mut no_wait(),
    );
    calls.lock().unwrap().clear();
    assert_eq!(
        w.snapshot_row(MOUSE).unwrap().lamp_access,
        Some(pcl::LampAccess::default())
    );
    access.lock().unwrap().available = false;
    w.handle(Msg::LampChanged(MOUSE.into()), false, &mut no_wait());
    assert!(
        calls.lock().unwrap().is_empty(),
        "Windows keeps it: nothing"
    );
    assert_eq!(
        w.snapshot_row(MOUSE)
            .unwrap()
            .lamp_access
            .map(|a| a.available),
        Some(false)
    );
    access.lock().unwrap().available = true;
    // Paused (#404): the event is dropped; the next one puts the colours back.
    w.handle(Msg::LampChanged(MOUSE.into()), true, &mut no_wait());
    assert!(calls.lock().unwrap().is_empty());
    w.handle(Msg::LampChanged(MOUSE.into()), false, &mut no_wait());
    assert_eq!(
        *calls.lock().unwrap(),
        vec![(MOUSE.to_string(), Some(0), pine)],
        "only the lamp Foxglove set"
    );
    // Turned off in Windows' settings: left alone.
    calls.lock().unwrap().clear();
    access.lock().unwrap().enabled = false;
    w.handle(Msg::LampChanged(MOUSE.into()), false, &mut no_wait());
    assert!(calls.lock().unwrap().is_empty());
    // A case board has no such state.
    assert_eq!(w.snapshot_row("103c:84fd").unwrap().lamp_access, None);
}

const MOUSE: &str = "046d:c332";

/// #691: the mouse on Dynamic Lighting takes a colour on all its lamps or on one, goes
/// dark, blinks and comes back, and its colours are saved like any device's.
#[test]
fn a_lamp_array_takes_colours_per_lamp_off_and_identify() {
    let calls = LampCalls::default();
    let (w, _) = worker(Settings::default());
    let mut w = w.with_lamp_opener(fake_lamps(&calls));
    w.scan(&case_hid(), &mut nothing(), false, true);
    assert!(
        calls.lock().unwrap().is_empty(),
        "nothing saved: nothing written"
    );
    let orange = [0xf0, 0x8a, 0x3c];
    w.handle(
        Msg::Set {
            key: MOUSE.into(),
            colors: vec![(0, orange), (1, orange)],
        },
        false,
        &mut no_wait(),
    );
    w.handle(
        Msg::Set {
            key: MOUSE.into(),
            colors: vec![(1, [0, 0, 255])],
        },
        false,
        &mut no_wait(),
    );
    assert_eq!(
        calls.lock().unwrap().drain(..).collect::<Vec<_>>(),
        vec![
            (MOUSE.to_string(), None, orange),
            (MOUSE.to_string(), Some(1), [0, 0, 255]),
        ],
        "one colour on every lamp is one call; one lamp is that lamp"
    );
    let row = w.snapshot_row(MOUSE).unwrap();
    assert_eq!(row.zones[0], ("Lamp 1 · Logo".to_string(), Some(orange)));
    assert_eq!(row.zones[1].1, Some([0, 0, 255]));
    assert_eq!(
        w.settings.devices[MOUSE].colors,
        BTreeMap::from([
            ("0".to_string(), "#f08a3c".to_string()),
            ("1".to_string(), "#0000ff".to_string())
        ])
    );
    assert_eq!(
        w.status.as_deref(),
        Some("G502 Proteus Spectrum: colours set")
    );
    w.handle(Msg::Off(MOUSE.into()), false, &mut no_wait());
    assert_eq!(
        calls.lock().unwrap().drain(..).collect::<Vec<_>>(),
        vec![(MOUSE.to_string(), None, [0, 0, 0])]
    );
    // Identify blinks the whole device, then puts back what it had (dark, after Off).
    w.handle(Msg::Identify(MOUSE.into()), false, &mut no_wait());
    let blink = calls.lock().unwrap().drain(..).collect::<Vec<_>>();
    assert_eq!(blink.len(), pcl::IDENTIFY_STEPS + 1);
    assert_eq!(blink[0], (MOUSE.to_string(), None, [255, 255, 255]));
    assert_eq!(*blink.last().unwrap(), (MOUSE.to_string(), None, [0, 0, 0]));
    // Paused (#404): refused, nothing written.
    w.handle(
        Msg::Set {
            key: MOUSE.into(),
            colors: vec![(0, orange)],
        },
        true,
        &mut no_wait(),
    );
    assert!(calls.lock().unwrap().is_empty());
}

/// #691: a Dynamic Lighting device's saved colours go back on when it arrives, as a case
/// board's do, and one with no handle (Windows lists none) is listed only.
#[test]
fn a_lamp_arrays_saved_colours_come_back_on_arrival() {
    let calls = LampCalls::default();
    let mut settings = Settings::default();
    settings.devices.insert(
        MOUSE.into(),
        Saved {
            colors: BTreeMap::from([
                ("0".into(), "#ff0000".into()),
                ("1".into(), "#00ff00".into()),
            ]),
            match_keyboard: false,
            effect: None,
        },
    );
    let (w, _) = worker(settings.clone());
    let mut w = w.with_lamp_opener(fake_lamps(&calls));
    w.scan(&case_hid(), &mut nothing(), false, true);
    assert_eq!(
        *calls.lock().unwrap(),
        vec![
            (MOUSE.to_string(), Some(0), [255, 0, 0]),
            (MOUSE.to_string(), Some(1), [0, 255, 0]),
        ]
    );
    // The same scan again: not an arrival, nothing written.
    w.scan(&case_hid(), &mut nothing(), false, true);
    assert_eq!(calls.lock().unwrap().len(), 2);
    // No handle: listed, not driven.
    let (mut bare, _) = worker(settings);
    bare.scan(&case_hid(), &mut nothing(), false, true);
    bare.handle(Msg::Off(MOUSE.into()), false, &mut no_wait());
    assert_eq!(
        bare.status.as_deref(),
        Some("That device isn't connected now")
    );
    assert_eq!(bare.snapshot_row(MOUSE).unwrap().zones.len(), 2);
}

/// Systems, not products (#563): the second desk's 12-lamp lightbar, another vendor and
/// kind, through the same code.
#[test]
fn any_lamp_array_takes_a_colour_per_lamp() {
    use crate::foxglove::fixtures::second_desk as desk;
    let calls = LampCalls::default();
    let writers: Writers =
        Box::new(|_path: &str| Ok(Box::new(Recorder(Arc::default())) as Box<dyn HidWriter>));
    let lamps: LampArrays = Box::new(|| vec![desk::lightbar_desc()]);
    let mut w = Worker::new(desk::catalog(), None, Settings::default(), writers, lamps)
        .with_lamp_opener(fake_lamps(&calls));
    w.scan(&desk::hid(), &mut nothing(), false, true);
    let key = w.snapshot().devices[1].key.clone();
    let colors: Vec<_> = (0..12).map(|i| (i, [i as u8 * 20, 0, 0])).collect();
    w.handle(
        Msg::Set {
            key: key.clone(),
            colors,
        },
        false,
        &mut no_wait(),
    );
    let calls = calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 12);
    assert_eq!(calls[11], (key, Some(11), [220, 0, 0]));
}

#[test]
fn devices_carry_caps_and_lamp_arrays_are_read_once() {
    let (mut w, _) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    let s = w.snapshot();
    assert_eq!(
        s.devices[0].caps.chips(false),
        vec!["Per-zone RGB · 5 zones", "5 onboard effects", "Brightness"]
    );
    assert_eq!(
        s.devices[1].caps.chips(false),
        vec![
            "Per-zone RGB · 2 zones",
            "1 onboard effect",
            "Screen · images & animations"
        ]
    );
    assert_eq!(
        s.devices[2].caps.chips(false)[0],
        "Per-LED RGB · 2 lamps · up to 30 fps"
    );
    // #691: its lamps, by purpose and position, from what the device reports.
    let mouse = &s.devices[2];
    assert_eq!(
        mouse.zones,
        vec![
            ("Lamp 1 · Logo".to_string(), None),
            ("Lamp 2 · Accent".to_string(), None)
        ]
    );
    assert_eq!(mouse.zone_ids, vec!["0", "1"]);
    assert_eq!(mouse.zone_positions, vec![Some([34, 90]), Some([34, 30])]);
    assert_eq!(mouse.size, Some([68, 132]));
    assert!(s.unknown.is_empty(), "all three are placed");
}

/// The second desk (`fixtures`): another vendor's case board with no driver yet, and a
/// lightbar on Dynamic Lighting, from the same scan code.
#[test]
fn the_second_desks_devices_are_found_and_described() {
    use crate::foxglove::fixtures::second_desk as desk;
    let sent: Sent = Arc::default();
    let s = sent.clone();
    let writers: Writers =
        Box::new(move |_path: &str| Ok(Box::new(Recorder(s.clone())) as Box<dyn HidWriter>));
    let lamps: LampArrays = Box::new(|| vec![desk::lightbar_desc()]);
    let mut w = Worker::new(desk::catalog(), None, Settings::default(), writers, lamps);
    w.scan(&desk::hid(), &mut nothing(), false, true);
    let snap = w.snapshot();
    let rows: Vec<_> = snap
        .devices
        .iter()
        .map(|r| (r.name.as_str(), r.control, r.zones.len()))
        .collect();
    assert_eq!(
        rows,
        vec![
            ("Nimbus Strata case lights", Control::NotYet, 4),
            ("Lumen desk lightbar", Control::LampArray, 12),
        ]
    );
    // Its lamps are its zones, at the positions it reports (#691).
    assert_eq!(snap.devices[1].zones[0].0, "Lamp 1 · Accent");
    assert_eq!(snap.devices[1].zone_ids[11], "11");
    assert_eq!(snap.devices[1].zone_positions[0], Some([16, 12]));
    assert_eq!(snap.devices[1].size, Some([400, 24]));
    assert_eq!(
        snap.devices[0].caps.chips(false),
        vec!["Per-zone RGB · 4 zones"]
    );
    assert_eq!(
        snap.devices[1].caps.chips(false)[0],
        "Per-LED RGB · 12 lamps · up to 50 fps"
    );
    assert_eq!(snap.devices[0].size, Some([230, 500]));
    assert!(snap.unknown.is_empty(), "both are placed");
    assert!(sent.lock().unwrap().is_empty(), "nothing written");
}

/// #558: the second desk's case names its own vendor tool; while it runs, the page warns
/// about that app on that device and the case's saved colours wait. The 45L's tool doesn't
/// matter here. The case is driven here (an OMEN-protocol board): a device Foxglove can't
/// drive yet has no colours to override, so its tool isn't warned about (#614).
#[test]
fn a_conflict_comes_from_the_devices_catalog_entry() {
    use crate::foxglove::fixtures::second_desk as desk;
    let writers = || -> Writers {
        Box::new(|_path: &str| Ok(Box::new(Recorder(Arc::default())) as Box<dyn HidWriter>))
    };
    // Not controllable yet (its catalog entry as the fixture has it): no warning, and its
    // tool isn't looked for.
    let mut w = Worker::new(
        desk::catalog(),
        None,
        Settings::default(),
        writers(),
        Box::new(Vec::new),
    );
    let mut looked = false;
    w.scan(
        &desk::hid(),
        &mut |_: &[&str]| {
            looked = true;
            true
        },
        false,
        true,
    );
    assert_eq!(w.snapshot().devices[0].control, Control::NotYet);
    assert!(w.snapshot().conflicts.is_empty() && !looked);
    let mut catalog = desk::catalog();
    catalog.put(CatalogDevice {
        protocol: pcl::Protocol::OmenTracer,
        ..desk::case_entry()
    });
    let lamps: LampArrays = Box::new(Vec::new);
    let mut w = Worker::new(catalog, None, Settings::default(), writers(), lamps);
    let mut asked: Vec<Vec<String>> = Vec::new();
    let mut glow = |names: &[&str]| {
        asked.push(names.iter().map(|n| n.to_string()).collect());
        names.contains(&desk::CONFLICT_EXE)
    };
    w.scan(&desk::hid(), &mut glow, false, true);
    assert_eq!(
        asked,
        [vec![desk::CONFLICT_EXE.to_string()]],
        "only its own exe"
    );
    let s = w.snapshot();
    assert_eq!(s.conflicts.len(), 1);
    assert_eq!(s.conflicts[0].app, desk::CONFLICT_APP);
    assert_eq!(s.conflicts[0].device, "Nimbus Strata case lights");
    assert!(s.conflicts[0].hint.is_some());
    assert_eq!(
        s.devices[0].kind,
        foxglove_devices::pc_lighting::DeviceKind::Case
    );
    // The 45L's tool running changes nothing on this desk.
    w.scan(&desk::hid(), &mut studio(), false, true);
    assert!(w.snapshot().conflicts.is_empty());
}

/// #558: a conflict holds back only its own device's colours on arrival. A second driven
/// board (another model on the same protocol, no conflict) gets its colours back while the
/// 45L's tool runs; the 45L waits.
#[test]
fn a_conflict_holds_back_only_its_own_devices_colours() {
    let dir = crate::scratch::temp_dir().join(format!("foxglove-conflict-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let local = dir.join("lighting-catalog.local.toml");
    std::fs::write(
        &local,
        "[[device]]
name = \"Shelf\"
vid = 0x1234
pid = 0x5678
protocol = \"omen-tracer\"
kind = \"strip\"
zones = [{ id = 3, name = \"Logo\" }]
",
    )
    .unwrap();
    let mut settings = Settings::default();
    for key in ["103c:84fd", "1234:5678"] {
        settings.devices.insert(
            key.into(),
            Saved {
                colors: [("3".to_string(), "#0000ff".to_string())].into(),
                match_keyboard: false,
                effect: None,
            },
        );
    }
    settings
        .devices
        .get_mut("103c:84fd")
        .unwrap()
        .colors
        .insert("2".into(), "#112233".into());
    let (mut w, sent) = worker_at(settings, Some(local));
    let mut hid = case_hid();
    hid.push(HidEntry {
        vid: 0x1234,
        pid: 0x5678,
        usage_page: 1,
        path: "shelf".into(),
        ..Default::default()
    });
    w.scan(&hid, &mut studio(), false, true);
    assert_eq!(
        *sent.lock().unwrap(),
        vec![report(3, [0, 0, 0xff])],
        "only the shelf's colour"
    );
    let s = w.snapshot();
    assert_eq!(s.conflicts.len(), 1, "the shelf names no conflict");
    assert_eq!(s.conflicts[0].key, "103c:84fd");
    let _ = std::fs::remove_dir_all(dir);
}

/// Your own entry for a bundled board keeps the bundled one's kind, conflicts and
/// calibration hint, so the vendor tool's warning (and the calibrator's starting white)
/// doesn't vanish when you rename its zones.
#[test]
fn your_own_entry_for_a_bundled_board_keeps_its_kind_and_conflicts() {
    let dir = crate::scratch::temp_dir().join(format!("foxglove-own-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let local = dir.join("lighting-catalog.local.toml");
    let (mut w, _) = worker_at(Settings::default(), Some(local.clone()));
    let mine = CatalogDevice::new(
        "My case".into(),
        0x103c,
        0x84fd,
        Protocol::OmenTracer,
        vec![ZoneSpec {
            id: 1,
            name: "Top".into(),
            position: None,
            role: Default::default(),
            away: Default::default(),
        }],
    );
    // No bundled model names a hint yet (#473): give this one a hint to keep.
    w.bundled
        .devices
        .iter_mut()
        .find(|d| (d.vid, d.pid) == (0x103c, 0x84fd))
        .unwrap()
        .calibration_hint = Some("typical-smd5050".into());
    w.handle(Msg::SaveLocal(Box::new(mine)), false, &mut no_wait());
    let saved = Catalog::parse(&std::fs::read_to_string(&local).unwrap()).unwrap();
    let d = &saved.devices[0];
    assert_eq!(d.kind, pcl::DeviceKind::Case);
    assert_eq!(d.calibration_hint.as_deref(), Some("typical-smd5050"));
    assert_eq!(
        d.conflicts,
        Catalog::bundled().find(0x103c, 0x84fd).unwrap().conflicts
    );
    w.scan(&case_hid(), &mut studio(), false, true);
    assert_eq!(w.snapshot().conflicts.len(), 1, "still warned about");
    let _ = std::fs::remove_dir_all(dir);
}

/// #1610: your own entry over a bundled one keeps its `lighting_app`, and the row has it.
#[test]
fn your_own_entry_keeps_the_bundled_lighting_app() {
    let dir = crate::foxglove::store::test_config_dir().join("pc-lights-lighting-app");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let local = dir.join("lighting-catalog.local.toml");
    let (mut w, sent) = worker_at(Settings::default(), Some(local.clone()));
    // No bundled model names an app yet: give this one a made-up one to keep.
    w.bundled
        .devices
        .iter_mut()
        .find(|d| (d.vid, d.pid) == (0x103c, 0x84fd))
        .unwrap()
        .lighting_app = Some("Glow".into());
    let mine = CatalogDevice::new(
        "My case".into(),
        0x103c,
        0x84fd,
        Protocol::OmenTracer,
        vec![ZoneSpec {
            id: 1,
            name: "Top".into(),
            position: None,
            role: Default::default(),
            away: Default::default(),
        }],
    );
    assert_eq!(mine.lighting_app, None);
    w.handle(Msg::SaveLocal(Box::new(mine)), false, &mut no_wait());
    let saved = Catalog::parse(&std::fs::read_to_string(&local).unwrap()).unwrap();
    assert_eq!(saved.devices[0].lighting_app.as_deref(), Some("Glow"));
    w.scan(&case_hid(), &mut nothing(), false, true);
    let s = w.snapshot();
    let row = s.devices.iter().find(|r| r.name == "My case").unwrap();
    assert_eq!(row.lighting_app.as_deref(), Some("Glow"));
    assert!(sent.lock().unwrap().is_empty(), "saving writes nothing");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_hand_added_board_is_saved_found_and_tested_only_on_request() {
    let dir = crate::foxglove::store::test_config_dir().join("pc-lights-local");
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("lighting-catalog.local.toml");
    let _ = std::fs::remove_file(&file);
    let (mut w, sent) = worker_at(Settings::default(), Some(file.clone()));
    let strip = HidEntry {
        vid: 0x1209,
        pid: 0x0001,
        usage_page: 0xff00,
        path: "strip".into(),
        product: Some("Desk strip".into()),
        ..Default::default()
    };
    let mut hid = case_hid();
    hid.push(strip);
    w.scan(&hid, &mut nothing(), false, true);
    let s = w.snapshot();
    assert_eq!(s.unknown.len(), 1);
    assert_eq!(s.unknown[0].name, "Desk strip");
    assert!(sent.lock().unwrap().is_empty(), "listing writes nothing");

    // A zone test: one zone blinks, then goes white (nothing known for it), never dark.
    w.handle(
        Msg::TestZone {
            vid: 0x1209,
            pid: 0x0001,
            path: "strip".into(),
            protocol: Protocol::OmenTracer,
            zone: 2,
        },
        false,
        &mut no_wait(),
    );
    {
        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), pcl::IDENTIFY_STEPS + 1);
        assert_eq!(*sent.last().unwrap(), report(2, [255, 255, 255]));
    }
    assert!(w.snapshot().status.unwrap().contains("left white"));
    // Paused: refused.
    w.handle(
        Msg::TestZone {
            vid: 0x1209,
            pid: 0x0001,
            path: "strip".into(),
            protocol: Protocol::OmenTracer,
            zone: 1,
        },
        true,
        &mut no_wait(),
    );
    assert_eq!(sent.lock().unwrap().len(), pcl::IDENTIFY_STEPS + 1);

    let entry = CatalogDevice::new(
        "Desk strip".into(),
        0x1209,
        0x0001,
        Protocol::OmenTracer,
        vec![ZoneSpec {
            id: 2,
            name: "Shelf".into(),
            position: None,
            role: Default::default(),
            away: Default::default(),
        }],
    );
    w.handle(Msg::SaveLocal(Box::new(entry)), false, &mut no_wait());
    assert!(w.rescan);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("name = \"Shelf\""), "{text}");
    let before = sent.lock().unwrap().len();
    w.rescan = false;
    w.scan(&hid, &mut nothing(), false, false);
    let s = w.snapshot();
    let row = s.devices.iter().find(|r| r.name == "Desk strip").unwrap();
    assert!(row.entry.as_ref().unwrap().contains("vid = 0x1209"));
    assert_eq!(row.caps.chips(false), vec!["Per-zone RGB · 1 zone"]);
    assert!(s.unknown.is_empty());
    assert_eq!(sent.lock().unwrap().len(), before, "saving writes nothing");

    // A fresh worker reads the local file back.
    let (mut again, _) = worker_at(Settings::default(), Some(file.clone()));
    again.scan(&hid, &mut nothing(), false, true);
    assert!(again
        .snapshot()
        .devices
        .iter()
        .any(|r| r.name == "Desk strip"));
    again.handle(Msg::RemoveLocal(0x1209, 0x0001), false, &mut no_wait());
    assert!(!std::fs::read_to_string(&file)
        .unwrap()
        .contains("Desk strip"));
}

#[test]
fn a_zone_test_on_a_known_board_puts_its_colour_back() {
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    w.handle(
        Msg::Set {
            key: "103c:84fd".into(),
            colors: vec![(1, [9, 8, 7])],
        },
        false,
        &mut no_wait(),
    );
    sent.lock().unwrap().clear();
    w.handle(
        Msg::TestZone {
            vid: 0x103c,
            pid: 0x84fd,
            path: "tracer".into(),
            protocol: Protocol::OmenTracer,
            zone: 2,
        },
        false,
        &mut no_wait(),
    );
    assert_eq!(*sent.lock().unwrap().last().unwrap(), report(2, [9, 8, 7]));
}
/// Every zone of the 45L (zones 1, 2, 5, 6, 7) one colour, as a scene frame.
fn frame(key: &str, c: [u8; 3]) -> Msg {
    Msg::SceneFrame {
        key: key.into(),
        colors: (0..5).map(|i| (i, c)).collect(),
    }
}

/// #485: a scene takes the case, writes only changed zones, and its end puts back the
/// colours from before it; nothing is saved as the user's.
#[test]
fn a_scene_takes_the_case_and_gives_its_colours_back() {
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    let key = "103c:84fd".to_string();
    w.handle(
        Msg::Set {
            key: key.clone(),
            colors: (0..5).map(|i| (i, [10, 20, 30])).collect(),
        },
        false,
        &mut no_wait(),
    );
    w.dirty = false;
    sent.lock().unwrap().clear();
    // No scene: a stray frame writes nothing.
    w.handle(frame(&key, [1, 1, 1]), false, &mut no_wait());
    assert!(sent.lock().unwrap().is_empty());
    w.handle(Msg::SceneStart, false, &mut no_wait());
    w.handle(frame(&key, [200, 100, 0]), false, &mut no_wait());
    assert_eq!(sent.lock().unwrap().len(), 5);
    // One zone changes: one report.
    let mut colors: Vec<(usize, [u8; 3])> = (0..5).map(|i| (i, [200, 100, 0])).collect();
    colors[4].1 = [255, 255, 0];
    w.handle(
        Msg::SceneFrame {
            key: key.clone(),
            colors,
        },
        false,
        &mut no_wait(),
    );
    assert_eq!(sent.lock().unwrap().len(), 6);
    assert_eq!(sent.lock().unwrap()[5], report(7, [255, 255, 0]));
    // Paused: frames stop quietly (no status line).
    let status = w.snapshot().status;
    w.handle(frame(&key, [9, 9, 9]), true, &mut no_wait());
    assert_eq!(sent.lock().unwrap().len(), 6);
    assert_eq!(w.snapshot().status, status);
    sent.lock().unwrap().clear();
    w.handle(Msg::SceneEnd, false, &mut no_wait());
    let back = sent.lock().unwrap().clone();
    assert_eq!(back.len(), 5);
    assert_eq!(back[0], report(1, [10, 20, 30]));
    assert_eq!(back[4], report(7, [10, 20, 30]));
    assert!(!w.dirty, "the scene's colours were never the user's");
    // Over: frames write nothing again, and a second end does nothing.
    sent.lock().unwrap().clear();
    w.handle(frame(&key, [1, 1, 1]), false, &mut no_wait());
    w.handle(Msg::SceneEnd, false, &mut no_wait());
    assert!(sent.lock().unwrap().is_empty());
}

/// While a scene runs, the user's pick is what comes back after it, the followed keyboard
/// colour waits for its end, and a board with nothing known goes back to white, not dark.
#[test]
fn picks_and_follows_during_a_scene_come_back_after_it() {
    let (mut w, sent) = worker(Settings::default());
    w.scan(&case_hid(), &mut nothing(), false, true);
    let key = "103c:84fd".to_string();
    w.handle(Msg::SceneStart, false, &mut no_wait());
    w.handle(frame(&key, [50, 50, 50]), false, &mut no_wait());
    w.handle(
        Msg::Set {
            key: key.clone(),
            colors: vec![(0, [1, 2, 3])],
        },
        false,
        &mut no_wait(),
    );
    assert_eq!(w.settings.devices[&key].colors["1"], "#010203", "saved");
    sent.lock().unwrap().clear();
    w.handle(Msg::SceneEnd, false, &mut no_wait());
    let back = sent.lock().unwrap().clone();
    assert_eq!(back[0], report(1, [1, 2, 3]), "the pick");
    assert_eq!(back[1], report(2, [255, 255, 255]), "unknown before: white");

    // Matching the keyboard: a colour change during the scene isn't written until it ends.
    w.handle(Msg::Match(key.clone(), true), false, &mut no_wait());
    w.handle(Msg::Keyboard(solid(240)), false, &mut no_wait());
    w.handle(Msg::SceneStart, false, &mut no_wait());
    sent.lock().unwrap().clear();
    w.handle(Msg::Keyboard(solid(0)), false, &mut no_wait());
    assert!(
        sent.lock().unwrap().is_empty(),
        "the scene holds the lights"
    );
    // Paused at the end: the colours still go back, like leases.
    w.handle(Msg::SceneEnd, true, &mut no_wait());
    let back = sent.lock().unwrap().clone();
    assert_eq!(back.len(), 5);
    assert!(back
        .iter()
        .zip([1, 2, 5, 6, 7])
        .all(|(r, z)| *r == report(z, [255, 0, 0])));
}

/// A board that arrives during a scene gets its saved colours back at the end, and the
/// user's Off during a scene is what comes back.
#[test]
fn a_board_arriving_mid_scene_and_off_during_one() {
    let mut settings = Settings::default();
    settings.devices.insert(
        "103c:84fd".into(),
        Saved {
            colors: (1..=7)
                .map(|z| (z.to_string(), "#0a0b0c".to_string()))
                .collect(),
            match_keyboard: false,
            effect: None,
        },
    );
    let (mut w, sent) = worker(settings);
    let key = "103c:84fd".to_string();
    w.handle(Msg::SceneStart, false, &mut no_wait());
    w.scan(&case_hid(), &mut nothing(), false, true);
    w.handle(frame(&key, [90, 90, 90]), false, &mut no_wait());
    sent.lock().unwrap().clear();
    w.handle(Msg::SceneEnd, false, &mut no_wait());
    assert_eq!(
        sent.lock().unwrap()[0],
        report(1, [10, 11, 12]),
        "its saved colour"
    );

    w.handle(Msg::SceneStart, false, &mut no_wait());
    w.handle(frame(&key, [90, 90, 90]), false, &mut no_wait());
    w.handle(Msg::Off(key.clone()), false, &mut no_wait());
    assert_eq!(w.settings.devices[&key].colors["7"], "#000000");
    sent.lock().unwrap().clear();
    w.handle(Msg::SceneEnd, false, &mut no_wait());
    assert!(sent
        .lock()
        .unwrap()
        .iter()
        .zip([1, 2, 5, 6, 7])
        .all(|(r, z)| *r == report(z, [0, 0, 0])));
}

#[test]
fn a_burst_of_scene_frames_writes_only_the_newest() {
    let a = |c: u8| frame("a", [c, c, c]);
    let batch = latest_shows(vec![
        a(1),
        frame("b", [5, 5, 5]),
        Msg::SceneStart,
        a(2),
        a(3),
    ]);
    assert_eq!(batch, vec![frame("b", [5, 5, 5]), Msg::SceneStart, a(3)]);
    assert!(
        end_scene(std::time::Duration::from_millis(10)),
        "no worker: nothing to wait for"
    );
}

/// A fake OpenRGB server (#471) serving one four-LED memory module, and a worker pointed at
/// it whose OpenRGB news lands in a channel.
mod openrgb_fake {
    use super::*;
    use foxglove_devices::pc_lighting::openrgb::client::fake::{Answers, Fake};
    use foxglove_devices::pc_lighting::openrgb::wire::fixture::{controller, ZoneFx};

    pub const KEY: &str = "openrgb:Memory module:SN-1";

    pub fn server() -> Fake {
        Fake::start(
            Answers::Version(4),
            vec![Box::new(|v| {
                controller(
                    v,
                    "Memory module",
                    "SN-1",
                    &[ZoneFx {
                        name: "Stick",
                        leds: 4,
                        matrix: None,
                        segments: vec![],
                    }],
                    |i| format!("LED {}", i + 1),
                    [0; 3],
                )
            })],
        )
    }

    pub fn on(port: u16, reconnect: bool) -> openrgb::Settings {
        openrgb::Settings {
            enabled: true,
            port,
            reconnect,
            ..Default::default()
        }
    }

    pub type News = mpsc::Receiver<(u64, openrgb::Event)>;

    pub fn worker(settings: Settings, openrgb: openrgb::Settings) -> (Worker, News) {
        let (w, _) = super::worker(settings);
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let events: OpenRgbEvents = Arc::new(move |conn, e| {
            let _ = tx.lock().unwrap().send((conn, e));
        });
        (w.with_openrgb(openrgb, events), rx)
    }

    /// The next news, handed to the worker, and the list placed again.
    pub fn next(w: &mut Worker, news: &News) -> openrgb::Event {
        let (conn, e) = news.recv_timeout(openrgb::TIMEOUT).expect("OpenRGB's news");
        w.handle(Msg::OpenRgbEvent(conn, e), false, &mut no_wait());
        if std::mem::take(&mut w.relist) {
            w.relist(&mut nothing(), false);
        }
        e
    }

    pub fn connect(w: &mut Worker) {
        w.handle(Msg::OpenRgbConnect, false, &mut no_wait());
        assert!(std::mem::take(&mut w.relist));
        w.relist(&mut nothing(), false);
    }
}

/// #471: off by default, nothing connects and no OpenRGB row shows; on, OpenRGB's
/// controllers are rows beside the HID devices ("Through OpenRGB"), saved colours go back
/// on when they arrive, scenes drive them, and OpenRGB's push lists them again.
#[test]
fn openrgb_controllers_are_light_sources_once_turned_on() {
    use foxglove_devices::pc_lighting::openrgb::wire::id;
    use openrgb_fake::*;
    // Off (the default): a connect request opens nothing.
    let (mut off, _news) = openrgb_fake::worker(Settings::default(), Default::default());
    off.scan(&case_hid(), &mut nothing(), false, true);
    off.handle(Msg::OpenRgbConnect, false, &mut no_wait());
    assert!(!off.relist && off.openrgb_retry.is_none());
    let s = off.snapshot();
    assert!(!s.openrgb.settings.enabled && !s.openrgb.connected);
    assert_eq!(s.openrgb.status, None);
    assert!(s.devices.iter().all(|r| r.control != Control::OpenRgb));

    let fake = server();
    let mut saved = Settings::default();
    saved.devices.insert(
        KEY.into(),
        Saved {
            colors: [("1".to_string(), "#ff0000".to_string())].into(),
            match_keyboard: false,
            effect: None,
        },
    );
    let (mut w, news) = openrgb_fake::worker(saved, on(fake.addr.port(), false));
    w.scan(&case_hid(), &mut nothing(), false, true);
    let hid_rows = w.snapshot().devices.len();
    connect(&mut w);
    let s = w.snapshot();
    assert!(s.openrgb.connected, "{:?}", s.openrgb);
    assert_eq!(
        s.openrgb.status.as_deref(),
        Some(
            format!(
                "Connected to OpenRGB at 127.0.0.1:{}: 1 device",
                fake.addr.port()
            )
            .as_str()
        )
    );
    assert_eq!(s.devices.len(), hid_rows + 1, "beside the HID devices");
    let row = s.devices.iter().find(|r| r.key == KEY).unwrap();
    assert_eq!(row.control, Control::OpenRgb);
    assert_eq!(row.name, "Memory module");
    assert_eq!(row.zone_ids, vec!["0", "1", "2", "3"]);
    assert_eq!(row.zones[1], ("LED 2".to_string(), Some([255, 0, 0])));

    // A scene drives it like any board.
    w.handle(Msg::SceneStart, false, &mut no_wait());
    w.handle(
        Msg::SceneFrame {
            key: KEY.into(),
            colors: (0..4).map(|i| (i, [0, 0, 255])).collect(),
        },
        false,
        &mut no_wait(),
    );
    // OpenRGB's push lists it again (a round trip: the fake has read every write).
    fake.push.send(Some(())).unwrap();
    assert_eq!(next(&mut w, &news), openrgb::Event::DeviceListUpdated);
    // Read in order: the saved colour on LED 2 alone, then the frame on every LED.
    assert!(
        !fake.sent(id::SETCUSTOMMODE).is_empty(),
        "custom mode first"
    );
    let zone = fake.sent(id::UPDATEZONELEDS);
    assert!(
        zone.first()
            .is_some_and(|p| p.payload[14..18] == [255, 0, 0, 0]),
        "the saved colour: {zone:?}"
    );
    let all = fake.sent(id::UPDATELEDS);
    assert!(
        all.first()
            .is_some_and(|p| p.payload[6..10] == [0, 0, 255, 0]),
        "the frame lit every LED: {all:?}"
    );
    assert!(
        w.snapshot().devices.iter().any(|r| r.key == KEY),
        "listed again"
    );

    // OpenRGB quits: its rows go, and (not asked to) nothing tries again.
    drop(fake);
    assert_eq!(next(&mut w, &news), openrgb::Event::Disconnected);
    let s = w.snapshot();
    assert!(s.devices.iter().all(|r| r.control != Control::OpenRgb));
    assert_eq!(s.devices.len(), hid_rows);
    assert_eq!(
        s.openrgb.status.as_deref(),
        Some("OpenRGB closed the connection")
    );
    assert!(!s.openrgb.connected && w.openrgb_retry.is_none());

    // Turned off: saved, no status line.
    w.handle(
        Msg::OpenRgbSettings(openrgb::Settings::default()),
        false,
        &mut no_wait(),
    );
    assert!(w.openrgb_dirty);
    assert_eq!(w.snapshot().openrgb.status, None);
}

/// #471: with nothing listening, the status says so; "try again" (its own opt-in) waits
/// on the crate's bounded backoff, a connection's late news is dropped, and a new address
/// connects anew.
#[test]
fn openrgb_retries_only_when_asked_and_on_a_bounded_backoff() {
    use openrgb_fake::*;
    // A port nothing listens on, held for the whole test (#1006): bound, never listening, so
    // every connect is refused. A listener dropped at once let the port be reused, by another
    // test's server or by the client's own source port (a self-connect echoing the request
    // back: "OpenRGB: short answer").
    let closed = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
    closed
        .bind(&std::net::SocketAddr::from(([127, 0, 0, 1], 0)).into())
        .unwrap();
    let port = closed.local_addr().unwrap().as_socket().unwrap().port();
    let (mut w, _news) = openrgb_fake::worker(Settings::default(), on(port, false));
    connect(&mut w);
    let status = w.snapshot().openrgb.status.unwrap();
    assert!(
        status.starts_with(&format!("Can't reach OpenRGB at 127.0.0.1:{port}")),
        "{status}"
    );
    assert_eq!(w.openrgb_retry, None, "not asked to try again");

    w.handle(Msg::OpenRgbSettings(on(port, true)), false, &mut no_wait());
    assert!(w.openrgb_dirty);
    let mut waits = Vec::new();
    while let Some(wait) = w.openrgb_retry.take() {
        waits.push(wait.as_secs());
        w.handle(Msg::OpenRgbConnect, false, &mut no_wait());
    }
    assert_eq!(waits, vec![1, 2, 4, 8, 16, 30, 30, 30], "then it stops");
    assert!(
        w.snapshot()
            .openrgb
            .status
            .unwrap()
            .ends_with("stopped trying"),
        "says so"
    );

    // A server at another address: connected, and the old connection's news is dropped.
    let fake = server();
    w.handle(
        Msg::OpenRgbSettings(on(fake.addr.port(), true)),
        false,
        &mut no_wait(),
    );
    w.relist(&mut nothing(), false);
    assert!(w.snapshot().openrgb.connected);
    w.handle(
        Msg::OpenRgbEvent(0, openrgb::Event::Disconnected),
        false,
        &mut no_wait(),
    );
    assert!(w.snapshot().openrgb.connected, "an older connection's news");
    assert!(w.snapshot().devices.iter().any(|r| r.key == KEY));
}
