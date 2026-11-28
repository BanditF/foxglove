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
//! - **`secrets`**: the hub keeps them in Credential Manager and answers `secrets.get`; the
//!   module never touches the store (a module that tried would be refused inside, which is
//!   right).
//! - **channels**: a contained provider makes its pipe in its own namespace, and a contained
//!   consumer is let into the provider's pipe by its SID (§8.4).

use std::collections::BTreeSet;

use hideout_contract::capability::Capability;
use hideout_contract::permission::Permission;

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

/// Whether `raw` is work an ordinary program does without asking the hub: any network, the
/// user's files, or a device ([`CAPABILITIES`]).
pub fn direct(raw: &str) -> bool {
    matches!(
        Capability::parse(raw),
        Ok(Capability::Kept(Permission::Net | Permission::Files))
    ) || CAPABILITIES.iter().any(|(perm, _)| {
        raw.strip_prefix(perm)
            .is_some_and(|rest| rest.starts_with(':'))
    })
}

/// How far an app's switches reach, as the hub's pages and dialogs may say it (#1529): from the
/// containment setting and what the app is allowed now. Nothing here changes what is enforced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Held {
    /// Not known (nothing was read, or the app would not start): nothing is claimed either way.
    #[default]
    Unsaid,
    /// The setting is off: the app runs as an ordinary program.
    Off,
    /// The setting is on, and what the app is allowed runs it as an ordinary program.
    Outside,
    /// The setting is on and the app's next start is contained.
    Contained,
}

impl Held {
    /// `contains`: the containment setting. `granted`: what the app is allowed now.
    pub fn of(contains: bool, granted: &[String]) -> Held {
        if !contains {
            return Held::Off;
        }
        match plan_for(granted) {
            Plan::Contained(_) => Held::Contained,
            Plan::Outside(_) => Held::Outside,
            Plan::Refused(_) => Held::Unsaid,
        }
    }

    /// Whether the app is known to run as an ordinary program.
    pub fn ordinary(self) -> bool {
        matches!(self, Held::Off | Held::Outside)
    }

    /// Whether the app can do `raw` on its own, whatever its switch says.
    pub fn not_limited(self, raw: &str) -> bool {
        self.ordinary() && direct(raw)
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

    /// #1529: the work an app does itself is any network, files and devices; what the hub does
    /// for it is not.
    #[test]
    fn direct_work_is_the_network_files_and_devices() {
        for raw in [
            "net",
            "files",
            "device.hid:keyboard",
            "device.hid:pc_lighting",
            "device.hid:consumer",
        ] {
            assert!(direct(raw), "{raw}");
        }
        for raw in [
            "net.connect:example.com:443",
            "net.listen:4455",
            "facts.read:clock.*",
            "lighting.write",
            "audio.inputs.mute",
            "apps.watch:obs64.exe",
            "secrets",
            "key.events",
            "hid.raw",
            "provide:a.set",
            "device.hid",
            "device.hidden:x",
            "not a permission",
        ] {
            assert!(!direct(raw), "{raw}");
        }
    }

    /// #1529: off, nothing is held; on, only an app whose plan is a container is.
    #[test]
    fn held_follows_the_setting_and_what_is_allowed() {
        let of = |on: bool, g: &[&str]| {
            Held::of(on, &g.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        };
        assert_eq!(of(false, &[]), Held::Off);
        assert_eq!(of(false, &["net"]), Held::Off);
        assert_eq!(of(false, &["not a permission"]), Held::Off);
        assert_eq!(of(true, &[]), Held::Contained);
        assert_eq!(of(true, &["device.hid:keyboard"]), Held::Contained);
        assert_eq!(of(true, &["net"]), Held::Outside);
        assert_eq!(of(true, &["files", "lighting.write"]), Held::Outside);
        assert_eq!(of(true, &["not a permission"]), Held::Unsaid);
        for held in [Held::Off, Held::Outside] {
            assert!(held.not_limited("net") && held.not_limited("files"));
            assert!(held.not_limited("device.hid:keyboard"));
            assert!(!held.not_limited("lighting.write"));
        }
        for held in [Held::Contained, Held::Unsaid, Held::default()] {
            assert!(!held.not_limited("net"), "{held:?}");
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
