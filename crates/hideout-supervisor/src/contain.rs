// SPDX-License-Identifier: MIT
//! Which modules start in an AppContainer, and with which capabilities (contract §7.7: "an
//! AppContainer when the permissions allow it"). Pure: the module's GRANTED permissions in, a
//! plan out; [`crate::sandbox`] carries it out on Windows.
//!
//! What the hub brokers (facts, lights, the network calls of `net.connect` / `net.listen`, GPU,
//! secrets, app watches, audio) needs nothing from Windows inside the container. A permission
//! whose work the module does itself through a device maps to a capability ([`CAPABILITIES`]).
//! With containment on, a module runs outside only when the user already granted it what a
//! container takes away, and the permission dialog said so: `net` ("use any network, without
//! the sandbox") or `files` ("read and write your files").
//!
//! Contained since #1092, with the reasons in §7.7:
//! - **stdio modules**: their stdin and stdout are anonymous pipes the hub makes and hands over
//!   in an explicit handle list ([`crate::sandbox::Container::spawn_stdio`]). Nothing else to
//!   admit: they never open the router pipe.
//! - **`secrets`**: the hub keeps them in Credential Manager and answers `secrets.get` while
//!   `secrets` is allowed, so a contained module needs nothing from Windows for them. What a
//!   module that runs as an ordinary program does with the store itself is not the hub's to
//!   decide: its switch is then marked ([`Held::open`]).
//! - **channels**: a contained provider makes its pipe in its own namespace, and a contained
//!   consumer is let into the provider's pipe by its SID (§8.4).

use std::collections::BTreeSet;

use hideout_contract::capability::Capability;
use hideout_contract::permission::Permission;

use crate::instances::RunMode;

/// Permissions the module carries out itself through Windows, and the AppContainer capability
/// each needs (a name for `DeriveCapabilitySidsFromName`). Data: a new device class is a row.
pub const CAPABILITIES: &[(&str, &str)] = &[("device.hid", "humaninterfacedevice")];

/// What happens to a module when containment is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// In its AppContainer, with these capability names.
    Contained(Vec<&'static str>),
    /// Outside, as the user granted (`net` or `files`): the reason, for the log.
    Outside(String),
    /// Doesn't start: the plan can't be made (a grant that doesn't parse). The reason, for the
    /// log (never drawn).
    Refused(String),
}

impl Plan {
    /// Whether an app started on `self` is contained as `other` asks: outside is outside
    /// whichever grant put it there, and a container is the same one only with the same
    /// capability names. A running app whose plan no longer matches is restarted (#1451).
    pub fn same_containment(&self, other: &Plan) -> bool {
        match (self, other) {
            (Plan::Contained(a), Plan::Contained(b)) => a == b,
            (Plan::Outside(_), Plan::Outside(_)) | (Plan::Refused(_), Plan::Refused(_)) => true,
            _ => false,
        }
    }
}

/// The plan for a module with `granted` permissions (ungranted ones count for nothing: a
/// declared `net` the user never approved doesn't take the module out). Its transport doesn't
/// matter (#1092).
pub fn plan(granted: &[Capability]) -> Plan {
    let mut caps = BTreeSet::new();
    let mut outside = None;
    for p in granted {
        match p {
            Capability::Kept(Permission::Net) => {
                outside.get_or_insert("granted any network (net)");
            }
            Capability::Kept(Permission::Files) => {
                outside.get_or_insert("granted your files (files)");
            }
            Capability::DeviceHid(_) => caps.extend(
                CAPABILITIES
                    .iter()
                    .filter(|(perm, _)| *perm == "device.hid")
                    .map(|(_, cap)| *cap),
            ),
            _ => {}
        }
    }
    match outside {
        Some(why) => Plan::Outside(why.into()),
        None => Plan::Contained(caps.into_iter().collect()),
    }
}

/// [`plan`] for the grants as `inventory.json` stores them (canonical strings). One that
/// doesn't parse is refused: the plan never guesses.
pub fn plan_for(granted: &[String]) -> Plan {
    match granted
        .iter()
        .map(|g| Capability::parse(g))
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(caps) => plan(&caps),
        Err(e) => Plan::Refused(format!("a grant doesn't parse: {e}")),
    }
}

/// Whether `raw` names a device whose work the app does itself ([`CAPABILITIES`]).
fn device(raw: &str) -> bool {
    CAPABILITIES.iter().any(|(perm, _)| {
        raw.strip_prefix(perm)
            .is_some_and(|rest| rest.starts_with(':'))
    })
}

/// Whether `raw` is something an ordinary program can do without the hub: any network or one
/// address or port, the user's files, a device ([`CAPABILITIES`]) or raw device data, audio,
/// seeing which programs run, keys, its saved secrets, and a secret kept elsewhere on the PC.
/// The hub checks these only for work it is asked to do, or has no check for them at all.
pub fn direct(raw: &str) -> bool {
    const FAMILIES: &[&str] = &[
        "net.connect:",
        "net.listen:",
        "audio.",
        "apps.watch:",
        "secrets.ref:",
        // (v1.39) An app running as an ordinary program can start the program itself.
        "local.service:",
    ];
    matches!(
        Capability::parse(raw),
        Ok(Capability::Kept(Permission::Net | Permission::Files))
    ) || matches!(raw, "secrets" | "key.events" | "hid.raw")
        || FAMILIES.iter().any(|f| raw.starts_with(f))
        || device(raw)
}

/// Why a switch doesn't limit what it names (#1529), in the order lists and replies say them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Open {
    /// The app can do it on its own.
    Own,
    /// A contained app with any device allowed: Windows has one capability for all devices.
    Devices,
    /// The app runs, or may, and how it runs couldn't be checked (#1534).
    Unchecked,
    /// An earlier copy of the app may run, neither checked nor ended (#1534).
    Earlier,
}

impl Open {
    /// Whether this says "couldn't check" and not "not limited".
    pub fn unchecked(self) -> bool {
        matches!(self, Open::Unchecked | Open::Earlier)
    }
}

/// How far an app's switches reach, as the hub's pages and dialogs may say it (#1529): from the
/// containment setting and what the app is allowed now. Nothing here changes what is enforced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Held {
    /// Not known (nothing was read, or the app would not start): nothing is claimed either way,
    /// apart from what [`Held::open`] marks unless the app is known to be contained.
    #[default]
    Unsaid,
    /// The setting is off: the app runs as an ordinary program.
    Off,
    /// The app runs as an ordinary program although the setting is on: what it is allowed runs
    /// it that way, or it is running from before that could apply.
    Outside,
    /// The setting is on and the app's next start is contained, with no device allowed.
    Contained,
    /// Contained, with a device allowed: no single device is then kept from the app.
    ContainedDevices,
    /// The app runs, or may, and how couldn't be checked: nothing it can do on its own is
    /// said to be limited.
    Unchecked,
    /// The same for an earlier copy that may still run.
    UncheckedEarlier,
}

impl Held {
    /// `contains`: the containment setting. `granted`: what the app is allowed now.
    pub fn of(contains: bool, granted: &[String]) -> Held {
        if !contains {
            return Held::Off;
        }
        match plan_for(granted) {
            Plan::Contained(caps) if caps.is_empty() => Held::Contained,
            Plan::Contained(_) => Held::ContainedDevices,
            Plan::Outside(_) => Held::Outside,
            Plan::Refused(_) => Held::Unsaid,
        }
    }

    /// `self` for an app that runs as `now` says: how it runs counts over how it would start
    /// next, and not knowing how it runs never reads as limited (#1534). With the setting off,
    /// or what is allowed running it as an ordinary program, "not limited" stands either way.
    pub fn as_run(self, now: RunMode) -> Held {
        match (self, now) {
            (Held::Off, _) => Held::Off,
            (_, RunMode::Ordinary) | (Held::Outside, _) => Held::Outside,
            (_, RunMode::Unknown) => Held::Unchecked,
            (_, RunMode::Earlier) => Held::UncheckedEarlier,
            (held, RunMode::Contained | RunMode::NotRunning) => held,
        }
    }

    /// `self` for a list of what an app asks for (`items`): a contained app that asks for any
    /// device is told what allowing one means.
    pub fn asking<'a>(self, mut items: impl Iterator<Item = &'a str>) -> Held {
        match self {
            Held::Contained if items.any(device) => Held::ContainedDevices,
            held => held,
        }
    }

    /// Whether the app is known to run as an ordinary program.
    pub fn ordinary(self) -> bool {
        matches!(self, Held::Off | Held::Outside)
    }

    /// Whether the app is known to run contained.
    pub fn contained(self) -> bool {
        matches!(self, Held::Contained | Held::ContainedDevices)
    }

    /// Why the switch of `raw` isn't said to limit it, or `None` when nothing says so.
    /// `ui.window` is open in every state: the hub has no check that turning it off would
    /// change. `secrets` counts as limited only for an app known to run contained (#1534): not
    /// knowing how an app runs claims nothing about its saved secrets. For an app that couldn't
    /// be checked, what it can do on its own reads as "couldn't check".
    pub fn open(self, raw: &str) -> Option<Open> {
        match raw {
            "ui.window" => Some(Open::Own),
            _ if self == Held::Unchecked && direct(raw) => Some(Open::Unchecked),
            _ if self == Held::UncheckedEarlier && direct(raw) => Some(Open::Earlier),
            "secrets" if !self.contained() => Some(Open::Own),
            _ if self.ordinary() && direct(raw) => Some(Open::Own),
            _ if self == Held::ContainedDevices && (device(raw) || raw == "hid.raw") => {
                Some(Open::Devices)
            }
            _ => None,
        }
    }

    /// Whether the network item `raw` (`net.connect:` of one exact host and one fixed non-zero port, or
    /// `net.listen:`) is information, not a switch (#2062): the app runs as an ordinary
    /// program, which uses the network on its own whatever is chosen, and nothing was ever
    /// answered for it. `answered`: the app has a saved
    /// decline, allow or earlier choice for this item. An answered item keeps its switch, so a
    /// saved decline (which the hub's own network calls still obey) can always be undone. Bare
    /// `net` and rows that couldn't be checked keep theirs.
    pub fn network_info(self, raw: &str, answered: bool) -> bool {
        !answered
            && matches!(self.open(raw), Some(Open::Own))
            && match Capability::parse(raw) {
                // One exact host and one fixed port: a wildcard host or any port is a wide ask
                // that keeps its box.
                Ok(Capability::Kept(Permission::NetConnect {
                    host,
                    port: Some(port),
                })) => port != 0 && !host.contains('*'),
                Ok(Capability::Kept(Permission::NetListenUdp(_) | Permission::NetListenTcp(_))) => {
                    true
                }
                _ => false,
            }
    }

    /// Whether `raw` carries any mark: its switch isn't said to limit it, whether because it
    /// doesn't or because that couldn't be checked ([`Open::unchecked`]).
    pub fn not_limited(self, raw: &str) -> bool {
        self.open(raw).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(list: &[&str]) -> Vec<Capability> {
        list.iter().map(|c| Capability::parse(c).unwrap()).collect()
    }

    /// #1451: a turn-off that takes an app from outside into a container, or changes what its
    /// container may do, changes its containment; one that leaves it where it is does not.
    #[test]
    fn the_same_containment_is_the_same_place_with_the_same_capabilities() {
        let of = |g: &[&str]| plan_for(&g.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let (net, files, none) = (of(&["net"]), of(&["files"]), of(&[]));
        assert!(matches!(net, Plan::Outside(_)));
        assert!(matches!(none, Plan::Contained(_)));
        assert!(!net.same_containment(&none));
        assert!(!files.same_containment(&none));
        // Outside for one reason or another is still outside.
        assert!(net.same_containment(&files));
        assert!(of(&["net", "files"]).same_containment(&net));
        assert!(none.same_containment(&of(&[])));
        // A grant that doesn't parse is its own case: never the same as a plan that starts.
        let bad = of(&["not a permission"]);
        assert!(matches!(bad, Plan::Refused(_)));
        assert!(!bad.same_containment(&none));
        assert!(!bad.same_containment(&net));
    }

    #[test]
    fn brokered_permissions_are_contained_without_capabilities() {
        let p = caps(&[
            "facts.read:clock.*",
            "lighting.write",
            "net.connect:example.com:443",
            "key.events",
        ]);
        assert_eq!(plan(&p), Plan::Contained(vec![]));
        assert_eq!(plan(&[]), Plan::Contained(vec![]));
    }

    #[test]
    fn a_hid_device_gets_its_capability() {
        let p = caps(&["device.hid:keyboard", "device.hid:consumer"]);
        assert_eq!(plan(&p), Plan::Contained(vec!["humaninterfacedevice"]));
    }

    #[test]
    fn granted_net_or_files_run_outside() {
        for c in ["net", "files"] {
            assert!(
                matches!(plan(&caps(&["lighting.write", c])), Plan::Outside(_)),
                "{c}"
            );
        }
    }

    /// #1092: what #1089 refused is contained now: secrets are the hub's, channels' pipes admit
    /// a container.
    #[test]
    fn secrets_and_channels_are_contained() {
        for c in [
            "secrets",
            "channel.open:foxglove.example-link/art",
            "channel.offer:previews",
        ] {
            assert_eq!(plan(&caps(&[c])), Plan::Contained(vec![]), "{c}");
        }
        // A granted `net` still takes the module out, whatever else it has.
        assert!(matches!(
            plan(&caps(&["net", "secrets", "channel.offer:x"])),
            Plan::Outside(_)
        ));
    }

    /// #1529: what an ordinary program can do without the hub is marked; what only the hub can
    /// do for it is not.
    #[test]
    fn direct_work_is_what_needs_no_hub() {
        for raw in [
            "net",
            "files",
            "net.connect:example.com:443",
            "net.listen:tcp:127.0.0.1:4455",
            "audio.inputs.read",
            "audio.inputs.mute",
            "apps.watch:obs64.exe",
            "secrets",
            "secrets.ref:vault/item",
            "key.events",
            "hid.raw",
            "device.hid:keyboard",
            "device.hid:pc_lighting",
            "device.hid:consumer",
        ] {
            assert!(direct(raw), "{raw}");
        }
        for raw in [
            "facts.read:clock.*",
            "lighting.write",
            "provide:a.set",
            "ui.window",
            "device.hid",
            "device.hidden:x",
            "not a permission",
        ] {
            assert!(!direct(raw), "{raw}");
        }
    }

    /// #2062: a network item is information only for an app known to run as an ordinary
    /// program, and only while nothing was answered for it.
    #[test]
    fn a_network_item_never_answered_is_information_for_an_ordinary_program() {
        let nets = [
            "net.connect:api.example.com:443",
            "net.connect:127.0.0.1:4455",
            "net.listen:tcp:127.0.0.1:4455",
        ];
        for h in [Held::Off, Held::Outside] {
            for raw in nets {
                assert!(h.network_info(raw, false), "{h:?} {raw}");
                // A saved decline, allow or earlier choice keeps the switch.
                assert!(!h.network_info(raw, true), "{h:?} {raw} answered");
            }
        }
        for h in [
            Held::Contained,
            Held::ContainedDevices,
            Held::Unchecked,
            Held::UncheckedEarlier,
            Held::Unsaid,
        ] {
            for raw in nets {
                assert!(!h.network_info(raw, false), "{h:?} {raw}");
            }
        }
        // A wildcard host or any port is a wide ask: it keeps its box.
        for raw in [
            "net.connect:*.com:*",
            "net.connect:*.example.com:*",
            "net.connect:*.example.com:443",
            "net.connect:example.com:*",
            "net.connect:example.com:0",
            "net.connect:example.com",
        ] {
            for h in [Held::Off, Held::Outside] {
                assert!(!h.network_info(raw, false), "{h:?} {raw}");
            }
        }
        // Bare `net` and everything else keep their switch.
        for raw in [
            "net",
            "files",
            "ui.window",
            "secrets.ref:vault/item",
            "ai.ask:x",
            "net.open",
            "not a permission",
        ] {
            for h in [Held::Off, Held::Outside] {
                assert!(!h.network_info(raw, false), "{raw}");
            }
        }
    }

    fn held(on: bool, g: &[&str]) -> Held {
        Held::of(on, &g.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    /// #1529: off, nothing is held; on, only an app whose plan is a container is.
    #[test]
    fn held_follows_the_setting_and_what_is_allowed() {
        assert_eq!(held(false, &[]), Held::Off);
        assert_eq!(held(false, &["net"]), Held::Off);
        assert_eq!(held(false, &["not a permission"]), Held::Off);
        assert_eq!(held(true, &[]), Held::Contained);
        assert_eq!(held(true, &["device.hid:keyboard"]), Held::ContainedDevices);
        assert_eq!(held(true, &["net"]), Held::Outside);
        assert_eq!(held(true, &["files", "lighting.write"]), Held::Outside);
        assert_eq!(held(true, &["device.hid:keyboard", "files"]), Held::Outside);
        assert_eq!(held(true, &["not a permission"]), Held::Unsaid);
    }

    const MODES: [RunMode; 5] = [
        RunMode::Ordinary,
        RunMode::Contained,
        RunMode::Unknown,
        RunMode::Earlier,
        RunMode::NotRunning,
    ];

    /// #1529, #1534: how an app runs now counts over how it would start next, and not knowing
    /// never reads as limited.
    #[test]
    fn an_app_is_shown_as_it_runs() {
        for h in [Held::Unsaid, Held::Contained, Held::ContainedDevices] {
            assert_eq!(h.as_run(RunMode::Ordinary), Held::Outside, "{h:?}");
            assert_eq!(h.as_run(RunMode::Unknown), Held::Unchecked, "{h:?}");
            assert_eq!(h.as_run(RunMode::Earlier), Held::UncheckedEarlier, "{h:?}");
            assert_eq!(h.as_run(RunMode::Contained), h, "{h:?}");
            assert_eq!(h.as_run(RunMode::NotRunning), h, "{h:?}");
        }
        for mode in MODES {
            assert_eq!(Held::Off.as_run(mode), Held::Off, "{mode:?}");
            assert_eq!(Held::Outside.as_run(mode), Held::Outside, "{mode:?}");
        }
    }

    /// #1534: an app that couldn't be checked has what it can do on its own marked "couldn't
    /// check"; nothing there reads as limited, and what only the hub does for it has no mark.
    #[test]
    fn an_unchecked_app_is_never_shown_as_limited() {
        for (h, why) in [
            (Held::Unchecked, Open::Unchecked),
            (Held::UncheckedEarlier, Open::Earlier),
        ] {
            for raw in [
                "net",
                "files",
                "net.connect:example.com:443",
                "audio.inputs.mute",
                "apps.watch:obs64.exe",
                "secrets",
                "secrets.ref:vault/item",
                "key.events",
                "hid.raw",
                "device.hid:keyboard",
            ] {
                assert_eq!(h.open(raw), Some(why), "{h:?} {raw}");
                assert!(why.unchecked());
            }
            assert_eq!(h.open("lighting.write"), None, "{h:?}");
            assert_eq!(h.open("ui.window"), Some(Open::Own), "{h:?}");
            assert!(!h.contained() && !h.ordinary(), "{h:?}");
            assert_eq!(h.asking(["device.hid:keyboard"].into_iter()), h);
        }
        assert!(!Open::Own.unchecked() && !Open::Devices.unchecked());
    }

    /// #1529: which rows are marked, and why.
    #[test]
    fn the_marks_follow_how_the_app_runs() {
        for h in [Held::Off, Held::Outside] {
            for raw in [
                "net",
                "files",
                "net.connect:example.com:443",
                "audio.inputs.mute",
                "apps.watch:obs64.exe",
                "secrets.ref:vault/item",
                "key.events",
                "hid.raw",
                "device.hid:keyboard",
                "ui.window",
            ] {
                assert_eq!(h.open(raw), Some(Open::Own), "{h:?} {raw}");
            }
            assert_eq!(h.open("lighting.write"), None);
        }
        for h in [Held::Contained, Held::Unsaid, Held::default()] {
            for raw in [
                "net",
                "files",
                "audio.inputs.mute",
                "hid.raw",
                "device.hid:keyboard",
            ] {
                assert_eq!(h.open(raw), None, "{h:?} {raw}");
            }
        }
        // One capability covers every device: all of them and raw device data are marked.
        let devices = Held::ContainedDevices;
        for raw in ["device.hid:keyboard", "device.hid:consumer", "hid.raw"] {
            assert_eq!(devices.open(raw), Some(Open::Devices), "{raw}");
        }
        for raw in ["net", "files", "audio.inputs.mute", "lighting.write"] {
            assert_eq!(devices.open(raw), None, "{raw}");
        }
        // In every state.
        for h in [
            Held::Unsaid,
            Held::Off,
            Held::Outside,
            Held::Contained,
            Held::ContainedDevices,
        ] {
            assert_eq!(h.open("ui.window"), Some(Open::Own), "{h:?}");
        }
        // #1534: saved secrets are claimed as limited only for an app known to be contained.
        for h in [Held::Unsaid, Held::Off, Held::Outside] {
            assert_eq!(h.open("secrets"), Some(Open::Own), "{h:?}");
        }
        for h in [Held::Contained, Held::ContainedDevices] {
            assert_eq!(h.open("secrets"), None, "{h:?}");
        }
    }

    /// #1529: a contained app that asks for a device is told what allowing one means.
    #[test]
    fn asking_for_a_device_marks_the_devices() {
        let asks = ["lighting.write", "device.hid:keyboard"];
        assert_eq!(
            Held::Contained.asking(asks.into_iter()),
            Held::ContainedDevices
        );
        assert_eq!(
            Held::Contained.asking(["hid.raw"].into_iter()),
            Held::Contained
        );
        for h in [Held::Unsaid, Held::Off, Held::Outside] {
            assert_eq!(h.asking(asks.into_iter()), h);
        }
    }

    #[test]
    fn only_grants_count() {
        // Declared but not granted: not in the list, so contained.
        assert_eq!(
            plan_for(&["lighting.write".into()]),
            Plan::Contained(vec![])
        );
        assert!(matches!(
            plan_for(&["no such permission".into()]),
            Plan::Refused(_)
        ));
    }

    /// Every bridged plugin in this repository (each `crates/*/module.toml` with `transport =
    /// "stdio"`), every permission of its manifest granted (#1092): it is contained, or it
    /// runs outside only for a granted `net` or `files`. None is refused. Read from the files,
    /// so the hub names no plugin.
    #[test]
    fn every_bridged_plugin_in_the_repository_is_contained_or_granted_out() {
        use hideout_contract::capability::Capability as C;
        use hideout_contract::module::{Context, Module, Transport};
        let ctx = Context {
            private_ids: Vec::new(),
            ..Default::default()
        };
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let (mut contained, mut outside) = (0, 0);
        for dir in std::fs::read_dir(crates).unwrap().flatten() {
            let Ok(text) = std::fs::read_to_string(dir.path().join("module.toml")) else {
                continue;
            };
            let m = Module::parse(&text, &ctx).unwrap();
            if m.transport != Transport::Stdio {
                continue;
            }
            let kept = |p: Permission| m.permissions.contains(&C::Kept(p));
            match plan(&m.permissions) {
                Plan::Contained(_) => contained += 1,
                Plan::Outside(_) if kept(Permission::Net) || kept(Permission::Files) => {
                    outside += 1
                }
                p => panic!("{}: {p:?}", m.id),
            }
        }
        assert!(contained >= 4, "{contained} contained, {outside} outside");
    }
}
