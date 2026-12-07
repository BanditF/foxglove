// SPDX-License-Identifier: MIT
//! The two choices the user makes about an app in Hideout's own window, saved in hideout.toml
//! (§7.3, v1.37): **Add to ribbon** (`[ribbon] added`) and **Start with Hideout**
//! (`[modules.<id>] start_with_hideout`). Only the handler of the user's click writes either; no
//! router method, app request, pipe or lab verb, command line, adoption, update or installer step
//! may. Neither allows anything, and nothing here starts a program.
//!
//! One thing besides a click may take a name off the start list, never put one on: registering
//! an app ([`Registry::register_adopted`]) drops every name of an app added afresh, and each
//! name whose entry is gone, no longer `hosted`, or runs another program or other arguments.

use crate::inventory::ADOPTED;
use crate::permission::io_invalid;
use crate::{Failure, Registry};

const GONE: &str = "That app is not here any more. Add it again, then try once more.";
const NOTHING_TO_START: &str =
    "This app has nothing Hideout can start for you. Open its page and check it for changes.";
const ODD_RIBBON: &str = "Hideout couldn't save this: the ribbon lines of hideout.toml are not in \
                          a form it can change. Fix or delete them, then try again.";
const ODD_APP: &str = "Hideout couldn't save this: the lines of hideout.toml about this app are \
                       not in a form it can change. Fix or delete them, then try again.";

impl Registry {
    /// The apps the user put on the ribbon.
    pub fn ribbon_added(&self) -> Vec<String> {
        self.hub.ribbon_added()
    }

    /// The `[[launch]]` entries of `id` the user set to start with Hideout. A saved name is a
    /// wish only: whoever starts one checks it like any other start.
    pub fn starts_with_hideout(&self, id: &str) -> Vec<String> {
        self.hub.start_with_hideout(id)
    }

    /// Takes `entries` of `id` off the start list. Only a registration calls it, before it saves
    /// the record: a failure leaves the app as it was.
    pub(crate) fn drop_stale_start_wishes(
        &mut self,
        id: &str,
        entries: &[String],
    ) -> Result<(), Failure> {
        if entries.is_empty() {
            return Ok(());
        }
        self.change_hub_file(|disk| {
            if !disk.drop_start_wishes(id, entries) {
                return Err(io_invalid(ODD_APP));
            }
            Ok((true, ()))
        })?;
        self.hub.drop_start_wishes(id, entries);
        log::info!("registry: {id}: start with Hideout cleared for {entries:?}");
        Ok(())
    }

    /// Saves **Add to ribbon** for the user's own click. Putting on needs an installed app;
    /// taking off always works. After an error the choice is as it was.
    pub fn set_ribbon_added(&mut self, id: &str, on: bool) -> Result<(), Failure> {
        self.before_save();
        if on {
            self.reload_inventory()?;
            if !self.inventory.modules.contains_key(id) {
                return Err(io_invalid(GONE));
            }
        }
        self.change_hub_file(|disk| {
            if !disk.set_ribbon_added(id, on) {
                return Err(io_invalid(ODD_RIBBON));
            }
            Ok((true, ()))
        })?;
        self.hub.set_ribbon_added(id, on);
        Ok(())
    }

    /// Saves **Start with Hideout** for the user's own click. Setting it needs an added app
    /// whose entry `entry` is one Hideout can keep running (`hosted`); clearing always works.
    /// After an error the choice is as it was.
    pub fn set_start_with_hideout(
        &mut self,
        id: &str,
        entry: &str,
        on: bool,
    ) -> Result<(), Failure> {
        self.before_save();
        if on {
            self.reload_inventory()?;
            let Some(m) = self.inventory.modules.get(id) else {
                return Err(io_invalid(GONE));
            };
            let kept = m.source == ADOPTED
                && self
                    .manifest(id)
                    .is_some_and(|m| m.launches.iter().any(|l| l.id == entry && l.hosted));
            if !kept {
                return Err(io_invalid(NOTHING_TO_START));
            }
        }
        self.change_hub_file(|disk| {
            if !disk.set_start_with_hideout(id, entry, on) {
                return Err(io_invalid(ODD_APP));
            }
            Ok((true, ()))
        })?;
        self.hub.set_start_with_hideout(id, entry, on);
        Ok(())
    }
}
