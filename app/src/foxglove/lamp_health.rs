//! Health of the Dynamic Lighting (LampArray) devices (#691), as plain data for the shared
//! health view (`health.read`, `foxglove-lab health`): one [`LampHealth`] per device the Lights
//! worker found, and [`rows`] turning it into view-model rows. Nothing here draws or asks
//! anything: it reads the worker's snapshot, which the worker updates on its own events (a
//! scan, a write, Windows' `AvailabilityChanged`). No polling.
//!
//! The rows are the Keyboard health view's shared type (`foxglove_link::health::HealthRow`, #705),
//! registered with `health::register` as "dynamic_lighting".

use foxglove_devices::pc_lighting::{Control, KeyboardLampArray, LampAccess};

use super::pc_lights::Snapshot;

/// The subsystem these rows belong to in the health view.
pub const SUBSYSTEM: &str = "lights.dynamic_lighting";

/// How the last write to a device went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Apply {
    Ok,
    /// With the reason Windows (or the driver) gave.
    Failed(String),
}

/// One Dynamic Lighting device's health.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LampHealth {
    /// The Lights page key (`vvvv:pppp`).
    pub key: String,
    pub name: String,
    /// Lamps read from the device; 0 until its attributes are read.
    pub lamps: usize,
    /// Foxglove holds a handle on it and drives it.
    pub controllable: bool,
    /// What Windows lets Foxglove do with it now (`IsEnabled`, `IsAvailable`); `None` while
    /// it isn't controllable.
    pub access: Option<LampAccess>,
    /// Foxglove runs with package identity, so Windows' "Background light control" can pick
    /// it (#179); without it Foxglove drives the device only while its window is in front.
    pub identity: bool,
    /// The last colours Foxglove applied to it; `None` before the first.
    pub last_apply: Option<Apply>,
}

// The shared row type of the Keyboard health view (#705).
use super::health::Code;
pub use super::health::{HealthRow, Level};

/// The health view's rows now, every Dynamic Lighting device's (registered with
/// `health::register`).
pub fn rows_now() -> Vec<HealthRow> {
    let mut out: Vec<HealthRow> = super::pc_lights::lamp_health()
        .iter()
        .flat_map(rows)
        .collect();
    let keyboards = super::pc_lights::snapshot().keyboard_lamp_arrays;
    let identity = super::scene_lamps::identity();
    out.extend(keyboard_rows(&keyboards, identity));
    out.extend(identity_row(
        super::identity::ENABLED,
        identity,
        super::identity::package_here(),
    ));
    if identity && !keyboards.is_empty() {
        let holds = super::lamp_hold::now();
        let owner = super::lights_owner::lock(&super::lights_owner::shared()).owner();
        out.extend(hold_rows(holds, owner));
        out.push(loss_row(&super::lamp_hold::loss_counts()));
        if let Some(listed) = super::lamp_hold::listed_now() {
            let mut unheld = unheld_rows(
                holds,
                listed,
                super::lamp_hold::paused(),
                super::lamp_hold::last_open().as_deref(),
                super::lamp_hold::refused(),
            );
            // An open Windows hasn't answered is why they aren't held.
            if foxglove_link::diag::is_active(Code::FoxLamp001) {
                for r in &mut unheld {
                    r.code = Some(Code::FoxLamp001);
                }
            }
            out.extend(unheld);
        }
    }
    out
}

/// The package identity row (#179): OK with identity; WARN when this copy should have it and
/// doesn't (the package is next to the exe, so it was installed or registered for this
/// folder), naming the likely cause; none for an ordinary build without the package.
pub fn identity_row(enabled: bool, has: bool, package_here: bool) -> Option<HealthRow> {
    let row =
        |level, detail: &str| HealthRow::new(SUBSYSTEM, "Dynamic Lighting identity", level, detail);
    match (has, enabled, package_here) {
        (true, _, _) => Some(row(
            Level::Ok,
            "Foxglove runs with package identity: Windows lists it under Settings > \
             Personalization > Dynamic Lighting > Background light control",
        )),
        (false, true, true) => Some(row(
            Level::Warn,
            "This copy is built for package identity and its package is next to it, but it runs \
             without: not registered for this folder yet, or its certificate isn't trusted \
             (scripts\\dev-identity.ps1 plan). Dynamic Lighting devices follow Foxglove only \
             while its window is in front",
        )),
        (false, false, true) => Some(row(
            Level::Warn,
            "The identity package is next to this exe, but this build has no identity manifest: \
             rebuild with FOXGLOVE_SPARSE_IDENTITY=1 (and FOXGLOVE_IDENTITY_PUBLISHER for a dev \
             certificate) or [identity] sparse = true in tools\\local.toml, or Windows' background light control skips Foxglove",
        )),
        (false, _, false) => None,
    }
}

/// With identity, Foxglove's hold on the keyboard's own LampArrays, per transport (#179). A held
/// one Windows calls unavailable (`IsAvailable` false: it ranks another background controller
/// first) is a WARN only when the keyboard's owner byte (`owner`) says a LampArray over that
/// transport has its lights, that is another controller draws on it: Foxglove never writes to
/// a held one. Otherwise Foxglove's hold is what keeps the others out (the lab's `dl-hold`:
/// owner 0, no take-over), and the row says so as OK.
pub fn hold_rows(
    holds: super::lamp_hold::Holds,
    owner: Option<foxglove_link::lights_owner::Owner>,
) -> Vec<HealthRow> {
    use foxglove_link::lights_owner::Owner;
    [
        ("USB", holds.usb, Owner::LampArrayUsb),
        ("Bluetooth", holds.ble, Owner::LampArrayBle),
    ]
    .into_iter()
    .filter_map(|(via, held, theirs)| {
        let item = format!("Keyboard LampArray over {via}");
        Some(match held? {
            true => HealthRow::new(
                SUBSYSTEM,
                item,
                Level::Ok,
                "Foxglove holds it as the background light controller",
            ),
            false if owner == Some(theirs) => HealthRow::new(
                SUBSYSTEM,
                item,
                Level::Warn,
                format!(
                    "Another controller has it: in Settings > Personalization > Dynamic \
                     Lighting, drag Foxglove to the top of Background light control, and \
                     check the keyboard's {via} device page. Foxglove never changes that setting"
                ),
            )
            .with_code(Code::OutLamp003),
            false => HealthRow::new(
                SUBSYSTEM,
                item,
                Level::Ok,
                format!(
                    "Foxglove holds it, so no other controller draws on it ({}); Windows \
                     ranks another background light controller first for it",
                    match owner {
                        None => "the keyboard hasn't said who has its lights yet",
                        Some(_) => "the keyboard's lights aren't a LampArray's on it",
                    }
                ),
            ),
        })
    })
    .collect()
}

/// With identity, the held LampArrays' silent losses (#925): lost without an
/// `AvailabilityChanged`, found on a later event, and recovered once each. OK while none is lost
/// now; WARN while one stays unavailable after its recovery (Windows ranks another controller
/// first, which Foxglove leaves alone).
pub fn loss_row(c: &super::lamp_loss::Counts) -> HealthRow {
    let item = "Keyboard LampArray silent losses";
    let front = c
        .front
        .as_deref()
        .map(|f| format!("; app in front at the last: {f}"))
        .unwrap_or_default();
    let counts = format!(
        "{} lost without an AvailabilityChanged since start, {} recovered, {} left to another          controller{front}",
        c.losses, c.recoveries, c.left
    );
    match (c.losses, c.lost_now) {
        (0, _) => HealthRow::new(SUBSYSTEM, item, Level::Ok, "None since start"),
        (_, 0) => HealthRow::new(SUBSYSTEM, item, Level::Ok, counts),
        (_, n) => HealthRow::new(
            SUBSYSTEM,
            item,
            Level::Warn,
            format!(
                "{n} lost now: Windows ranks another controller first after Foxglove re-took                  the hold, so Foxglove leaves it until Windows gives it back ({counts})"
            ),
        )
        .with_code(Code::OutLamp003),
    }
}

/// With identity, a FAIL per transport Windows lists the keyboard's LampArray on (`listed`,
/// `(usb, ble)`) while Foxglove holds none there: Windows' own controller may take that one and
/// turn the keyboard's host link off (#179), and `foxglove-lab health` says so by its exit code.
/// `refused` is the typed failure (`lamp_hold::refused`: Windows answered the open with "Element
/// not found"). `last` is what the last open found (`lamp_hold::last_open`), so the row says why. None
/// while `paused` (pause lets the holds go on purpose). [`hold_rows`] covers the ones held.
pub fn unheld_rows(
    holds: super::lamp_hold::Holds,
    listed: (bool, bool),
    paused: bool,
    last: Option<&str>,
    refused: bool,
) -> Vec<HealthRow> {
    if paused {
        return Vec::new();
    }
    let last = last.unwrap_or("no open has run since Foxglove started");
    [
        ("USB", listed.0, holds.usb),
        ("Bluetooth", listed.1, holds.ble),
    ]
    .into_iter()
    .filter(|(_, listed, held)| *listed && held.is_none())
    .map(|(via, _, _)| {
        let row = HealthRow::new(
            SUBSYSTEM,
            format!("Keyboard LampArray over {via}"),
            Level::Fail,
            if refused {
                // Windows' own refusal, after Foxglove's bounded retries: not Foxglove's to fix.
                format!(
                    "Windows lists the keyboard's {via} LampArray but won't let Foxglove open it. \
                     Foxglove tried again with a fresh device list and will retry on the next \
                     plug or device change. This usually sits with Windows: check Settings > \
                     Personalization > Dynamic Lighting. Last open: {last}"
                )
            } else {
                format!(
                    "Listed by Windows, not held: Foxglove didn't open the keyboard's {via} \
                     LampArray, so Windows' own background controller may take it. Last open: \
                     {last}"
                )
            },
        );
        match refused {
            true => row.with_code(Code::OutLamp002),
            false => row,
        }
    })
    .collect()
}

/// One row per keyboard that is also a LampArray (#754): Windows lists it under Dynamic
/// Lighting (over USB, Bluetooth or both), and Foxglove drives its lights over the keyboard's
/// own link (the Keyboard card), so it has no Dynamic Lighting device rows of its own. While
/// Windows Dynamic Lighting holds the keyboard's lights, Foxglove draws through it (#749 b):
/// only while its window is in front, unless `identity` (package identity, #179) says
/// Windows' background order decides. The wording follows `lights_owner`'s notice.
pub fn keyboard_rows(keyboards: &[KeyboardLampArray], identity: bool) -> Vec<HealthRow> {
    let mut names: Vec<&str> = Vec::new();
    for k in keyboards {
        if !names.contains(&k.name.as_str()) {
            names.push(&k.name);
        }
    }
    names
        .into_iter()
        .map(|name| {
            let of = || keyboards.iter().filter(|k| k.name == name);
            let via = match (of().any(|k| !k.bluetooth), of().any(|k| k.bluetooth)) {
                (true, true) => "over USB and Bluetooth",
                (false, true) => "over Bluetooth",
                _ => "over USB",
            };
            HealthRow::new(
                SUBSYSTEM,
                format!("{name} (keyboard) · Found"),
                Level::Ok,
                format!(
                    "Windows lists it {via}; Foxglove drives its lights over the keyboard's \
                     own link (the Keyboard card). While Windows Dynamic Lighting holds the \
                     keyboard's lights, {}",
                    if identity {
                        super::lights_owner::THROUGH_IDENTITY
                    } else {
                        super::lights_owner::THROUGH
                    }
                ),
            )
        })
        .collect()
}

/// Every Dynamic Lighting device in a Lights snapshot, with the last apply per key from
/// `applies`.
pub fn from_snapshot(
    s: &Snapshot,
    applies: &std::collections::BTreeMap<String, Apply>,
    identity: bool,
) -> Vec<LampHealth> {
    s.devices
        .iter()
        .filter(|r| r.control == Control::LampArray)
        .map(|r| LampHealth {
            key: r.key.clone(),
            name: r.name.clone(),
            lamps: r.zones.len(),
            controllable: r.lamp_access.is_some(),
            access: r.lamp_access,
            identity,
            last_apply: applies.get(&r.key).cloned(),
        })
        .collect()
}

/// The health view's rows for one device: found, controllable, Windows' setting, last apply.
pub fn rows(h: &LampHealth) -> Vec<HealthRow> {
    let row = |what: &str, level, detail: String| {
        HealthRow::new(SUBSYSTEM, format!("{} · {what}", h.name), level, detail)
    };
    let mut out = vec![if h.lamps > 0 {
        row(
            "Found",
            Level::Ok,
            format!("Windows lists it, {} lamps", h.lamps),
        )
    } else {
        row(
            "Found",
            Level::Warn,
            "Windows lists it; its lamps aren't read yet".into(),
        )
    }];
    out.push(if h.controllable {
        row("Control", Level::Ok, "Foxglove drives it".into())
    } else {
        row(
            "Control",
            Level::Warn,
            "Foxglove has no handle on it (no Dynamic Lighting device for it right now)".into(),
        )
    });
    if let Some(a) = h.access {
        let background = if h.identity {
            "background light control possible"
        } else {
            "front only: no package identity, so no background light control"
        };
        out.push(match (a.enabled, a.available) {
            (false, _) => row(
                "Windows",
                Level::Warn,
                "Turned off in Settings > Personalization > Dynamic Lighting".into(),
            ),
            (true, false) if h.identity => row(
                "Windows",
                Level::Warn,
                "Another app has it now (Dynamic Lighting's app order)".into(),
            ),
            (true, false) => row(
                "Windows",
                Level::Warn,
                format!("Windows has it while Foxglove's window isn't in front ({background})"),
            ),
            (true, true) => row(
                "Windows",
                Level::Ok,
                format!("Foxglove may drive it now ({background})"),
            ),
        });
    }
    out.push(match &h.last_apply {
        None => row("Last apply", Level::Ok, "Nothing applied yet".into()),
        Some(Apply::Ok) => row("Last apply", Level::Ok, "Colours applied".into()),
        Some(Apply::Failed(why)) => row("Last apply", Level::Fail, format!("Failed: {why}")),
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use foxglove_link::lights_owner::Owner;

    fn mouse() -> LampHealth {
        LampHealth {
            key: "046d:c332".into(),
            name: "G502 Proteus Spectrum".into(),
            lamps: 2,
            controllable: true,
            access: Some(LampAccess::default()),
            identity: false,
            last_apply: Some(Apply::Ok),
        }
    }

    fn levels(h: &LampHealth) -> Vec<(String, Level)> {
        rows(h).into_iter().map(|r| (r.item, r.level)).collect()
    }

    /// #754: a keyboard that is also a LampArray is named in the Dynamic Lighting rows, once
    /// for USB and Bluetooth, as the keyboard's.
    #[test]
    fn a_keyboards_own_lamp_array_has_one_row_labelled_as_the_keyboard() {
        let corne = |key: &str, bluetooth| KeyboardLampArray {
            key: key.into(),
            name: "Eyelash Corne".into(),
            vid: 0x1d50,
            pid: 0x615e,
            bluetooth,
        };
        let r = keyboard_rows(
            &[corne("1d50:615e:1E89", false), corne("1d50:615e", true)],
            false,
        );
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!(r[0].item, "Eyelash Corne (keyboard) · Found");
        assert_eq!(
            (r[0].level, r[0].subsystem.as_str()),
            (Level::Ok, SUBSYSTEM)
        );
        assert!(
            r[0].detail
                .starts_with("Windows lists it over USB and Bluetooth; "),
            "{r:?}"
        );
        assert!(r[0].detail.contains("the Keyboard card"), "{r:?}");
        // #749 b: the notice's wording, not the old "not through Dynamic Lighting".
        assert!(
            r[0].detail.ends_with(
                "While Windows Dynamic Lighting holds the keyboard's lights, Foxglove draws \
                 through it while its window is in front"
            ),
            "{r:?}"
        );
        assert!(!r[0].detail.contains("not through"), "{r:?}");
        assert!(!r[0].detail.contains("  "), "no stray spaces: {r:?}");
        let usb = keyboard_rows(&[corne("1d50:615e:1E89", false)], true);
        assert!(
            usb[0].detail.starts_with("Windows lists it over USB;"),
            "{usb:?}"
        );
        assert!(
            usb[0].detail.ends_with("Foxglove draws through it"),
            "package identity: no front-window clause: {usb:?}"
        );
        assert!(keyboard_rows(&[], false).is_empty());
    }

    #[test]
    fn a_driven_device_is_all_ok_and_says_front_only_without_identity() {
        let h = mouse();
        assert!(levels(&h).iter().all(|(_, l)| *l == Level::Ok));
        let r = rows(&h);
        assert_eq!(r.len(), 4);
        assert!(r.iter().all(|r| r.subsystem == SUBSYSTEM));
        assert!(r[2].detail.contains("front only"), "{:?}", r[2]);
        assert_eq!(r[0].item, "G502 Proteus Spectrum · Found");
    }

    #[test]
    fn each_problem_has_its_row_and_level() {
        let mut h = mouse();
        h.last_apply = Some(Apply::Failed("device gone".into()));
        let r = rows(&h);
        assert_eq!(
            (r[3].level, r[3].detail.as_str()),
            (Level::Fail, "Failed: device gone")
        );
        h.access = Some(LampAccess {
            enabled: false,
            available: true,
        });
        assert!(rows(&h)[2].detail.contains("Turned off"));
        h.access = Some(LampAccess {
            enabled: true,
            available: false,
        });
        h.identity = true;
        assert!(rows(&h)[2].detail.contains("Another app"));
        assert_eq!(rows(&h)[2].level, Level::Warn);
        // Not controllable: no Windows row, a warning instead.
        h.controllable = false;
        h.access = None;
        h.lamps = 0;
        let l = levels(&h);
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].1, Level::Warn);
        assert_eq!(l[1].1, Level::Warn);
    }

    /// #179: the identity row says OK with identity, warns when this copy should have it (the
    /// package is next to it) and names why, and stays away from ordinary builds.
    #[test]
    fn the_identity_row_catches_a_lost_identity() {
        let ok = identity_row(true, true, true).unwrap();
        assert_eq!(ok.level, Level::Ok);
        assert!(ok.detail.contains("Background light control"));
        let missing = identity_row(true, false, true).unwrap();
        assert_eq!(missing.level, Level::Warn);
        assert!(
            missing.detail.contains("not registered"),
            "{}",
            missing.detail
        );
        let rebuilt = identity_row(false, false, true).unwrap();
        assert_eq!(rebuilt.level, Level::Warn);
        assert!(
            rebuilt.detail.contains("FOXGLOVE_SPARSE_IDENTITY=1"),
            "{}",
            rebuilt.detail
        );
        assert_eq!(identity_row(false, false, false), None, "an ordinary build");
        assert_eq!(
            identity_row(true, false, false),
            None,
            "a lab or worktree copy"
        );
    }

    #[test]
    fn the_hold_rows_warn_per_transport_another_controller_has() {
        use crate::foxglove::lamp_hold::Holds;
        let r = hold_rows(
            Holds {
                usb: Some(true),
                ble: Some(false),
            },
            Some(Owner::LampArrayBle),
        );
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].level, Level::Ok);
        assert_eq!(r[1].level, Level::Warn);
        assert!(
            r[1].detail.contains("Bluetooth device page"),
            "{}",
            r[1].detail
        );
        assert!(
            hold_rows(Holds::default(), Some(Owner::LampArrayUsb)).is_empty(),
            "nothing held: no rows"
        );
    }

    /// The 11/09 batch (chain-dade): Foxglove held both, `IsAvailable` said false on both, and
    /// the keyboard kept its own effect (owner 0, no take-over in dl-hold), yet both rows warned
    /// "Another controller has it". Foxglove's own hold is OK unless the owner byte names a
    /// LampArray over that transport.
    #[test]
    fn foxglove_s_own_hold_is_ok_unless_a_lamp_array_has_the_lights() {
        use crate::foxglove::lamp_hold::Holds;
        let both = Holds {
            usb: Some(false),
            ble: Some(false),
        };
        for owner in [
            None,
            Some(Owner::Keyboard),
            Some(Owner::HostLink),
            Some(Owner::Other(7)),
        ] {
            let r = hold_rows(both, owner);
            assert_eq!(r.len(), 2, "{owner:?}");
            assert!(r.iter().all(|r| r.level == Level::Ok), "{owner:?}: {r:?}");
            assert!(
                r.iter().all(|r| !r.detail.contains("Another controller")
                    && r.detail.starts_with("Foxglove holds it")
                    && !r.detail.contains("  ")),
                "{r:?}"
            );
        }
        // A LampArray over USB has the lights: USB warns, the Bluetooth hold stays OK.
        let r = hold_rows(both, Some(Owner::LampArrayUsb));
        assert_eq!((r[0].level, r[1].level), (Level::Warn, Level::Ok), "{r:?}");
        assert!(
            r[0].detail.starts_with("Another controller has it"),
            "{r:?}"
        );
    }

    /// The 11/07 runs held nothing and nothing said why: a listed transport not held is a FAIL
    /// (the lab's health exit code) naming the last open's outcome; a held one, one not listed,
    /// or any while paused adds no row.
    #[test]
    fn the_loss_row_counts_losses_and_warns_while_one_is_lost() {
        use crate::foxglove::lamp_loss::Counts;
        let none = loss_row(&Counts::default());
        assert_eq!(none.level, Level::Ok);
        let recovered = loss_row(&Counts {
            losses: 2,
            recoveries: 2,
            front: Some("cod.exe".into()),
            ..Counts::default()
        });
        assert_eq!(recovered.level, Level::Ok);
        assert!(recovered.detail.contains("2 lost") && recovered.detail.contains("cod.exe"));
        let lost = loss_row(&Counts {
            losses: 1,
            left: 1,
            lost_now: 1,
            ..Counts::default()
        });
        assert_eq!(lost.level, Level::Warn);
    }

    #[test]
    fn a_listed_lamp_array_not_held_fails_with_the_last_open() {
        use crate::foxglove::lamp_hold::Holds;
        let usb_only = Holds {
            usb: Some(true),
            ble: None,
        };
        let last =
            "keyboard LampArrays after a reopen: none opened: no host-link keyboard found yet";
        let r = unheld_rows(usb_only, (true, true), false, Some(last), false);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].level, Level::Fail);
        assert_eq!(r[0].item, "Keyboard LampArray over Bluetooth");
        assert!(r[0].detail.contains("not held"), "{}", r[0].detail);
        assert!(r[0].detail.contains(last), "{}", r[0].detail);
        assert!(
            !r[0].detail.contains("  "),
            "no stray spaces: {}",
            r[0].detail
        );
        assert!(unheld_rows(usb_only, (true, false), false, None, false).is_empty());
        // The typed failure, not the log line, picks the wording.
        let r = unheld_rows(usb_only, (true, true), false, Some(last), true);
        assert!(
            r[0].detail.contains("won't let Foxglove open it"),
            "{}",
            r[0].detail
        );
        assert!(r[0].detail.contains("tried again"), "{}", r[0].detail);
        assert!(
            !r[0].detail.contains("0x8007"),
            "no HRESULT: {}",
            r[0].detail
        );
        let both = Holds {
            usb: Some(true),
            ble: Some(false),
        };
        assert!(
            unheld_rows(both, (true, true), false, None, false).is_empty(),
            "held by another controller is hold_rows' WARN"
        );
        let none = unheld_rows(Holds::default(), (true, true), false, None, false);
        assert_eq!(none.len(), 2);
        assert!(
            none[0].detail.contains("no open has run"),
            "{}",
            none[0].detail
        );
        assert!(
            unheld_rows(Holds::default(), (true, true), true, None, false).is_empty(),
            "paused lets go on purpose"
        );
    }
}
