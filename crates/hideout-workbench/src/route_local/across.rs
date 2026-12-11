//! One model of ours at a time (plan G2a): the swap from a model that serves one role to a model
//! that serves another. Both don't fit on one graphics card, so a start for the other role
//! unloads ours and loads the asked one, under one hold of the GPU lock, copying
//! [`super::LocalRoute::swap_up`]'s checks line for line (that swaps a smaller load of the same
//! model; this swaps another model of ours).
//!
//! What must hold:
//! - Only models this app loaded are ever unloaded (`ours`, the `hideout-workbench-{pid}-{n}`
//!   names): another program's load of the other model is never touched, and the start then
//!   goes by the fit check alone.
//! - Never while a conversation holds the other model: a reply, a tool, an open card, a start
//!   (`Swap::busy`). Then nothing is locked, closed, unloaded or loaded, and the start fails
//!   with [`Failure::OtherModelBusy`] (waiting for it is a later slice).
//! - Gaming mode and the reservation are read live before the lock, after it, after the idle
//!   engines were closed, and between the unload and the load; any of them (or Stop, before the
//!   unload) ends it with their words. After the unload Stop is not looked at: the load follows,
//!   so a Stop never leaves the card empty.
//! - The idle engines of other conversations are closed (`Swap::close_idle`) with the lock held
//!   and nothing holding the model, just before the unload; when that can't be done, nothing is
//!   swapped.
//! - The lock is held from the first unload to the end of the load, so the queue and Thicket
//!   can't slip in between.

use hideout_acp::model::Failure;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{Held, Listed, LocalRoute, LocalSpec, Machine, NotPrepared, Ran, Step, Swap};

/// Why a swap stopped before the load.
pub(super) enum Blocked {
    /// A refusal with its words: another model holds, gaming, the reservation, Stop.
    Refuse(NotPrepared),
    /// The loaded model stays as it is (no lock, the idle engines wouldn't close, an unload that
    /// failed, no tool): the start fails with these words, a reload restarts.
    Keep(Failure),
}

impl Blocked {
    /// The start's answer.
    pub(super) fn prepared(self) -> NotPrepared {
        match self {
            Blocked::Refuse(why) => why,
            Blocked::Keep(f) => NotPrepared::Refused(f),
        }
    }
}

impl LocalRoute {
    /// Clears the card for `wanted` (the server's id of the model to load): the swap's steps up to
    /// the load, returning the GPU lock still held so the caller's load happens under it.
    ///
    /// The steps, in order: refuse when a conversation holds `resident`
    /// ([`Failure::OtherModelBusy`], nothing taken); gaming, the reservation and Stop; the lock
    /// (the existing wait and words); the same checks and the hold again; the idle engines
    /// closed; gaming and the reservation again; every instance of `resident` that is ours
    /// unloaded; gaming and the reservation once more (not Stop).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn clear_for(
        &mut self,
        m: &dyn Machine,
        reserved_fact: bool,
        stop: &AtomicBool,
        on_step: &mut dyn FnMut(Step),
        sw: Option<&Swap>,
        resident: &Listed,
        wanted: &str,
    ) -> Result<Held, Blocked> {
        let server = self.spec.name.clone();
        // No way to tell what holds the other model or to close its idle engines: nothing is
        // swapped (as a reload with no swap restarts).
        let Some(sw) = sw else {
            return Err(Blocked::Keep(Failure::LoadFailed {
                model: wanted.to_string(),
                server,
            }));
        };
        let (busy, close): (&dyn Fn() -> bool, &dyn Fn() -> bool) = (sw.busy, sw.close_idle);
        let words_busy = |this: &LocalRoute| {
            Blocked::Refuse(NotPrepared::Refused(Failure::OtherModelBusy {
                busy: this.spec.model_words(&resident.id),
                wanted: this.spec.model_words(wanted),
            }))
        };
        if busy() {
            return Err(words_busy(self));
        }
        if !m.tool_present() {
            return Err(Blocked::Keep(Failure::ToolMissing { server }));
        }
        // `stopped`: Stop is looked at too. After the unload it is not.
        let held_off = |m: &dyn Machine, stopped: bool| -> Option<Blocked> {
            let why = if m.gaming() {
                NotPrepared::Refused(Failure::Gaming)
            } else if reserved_fact || m.reserved_file() {
                NotPrepared::Refused(Failure::GpuReserved {
                    during_reply: false,
                })
            } else if stopped && stop.load(Ordering::SeqCst) {
                NotPrepared::Stopped
            } else {
                return None;
            };
            Some(Blocked::Refuse(why))
        };
        if let Some(why) = held_off(m, true) {
            return Err(why);
        }
        let Some(held) = m.lock(
            "Workbench: load a model",
            LocalSpec::secs(self.spec.lock_wait_s),
            &mut || on_step(Step::WaitingGpu),
        ) else {
            return Err(Blocked::Keep(Failure::GpuBusy));
        };
        // What was true before the lock was had may not be now.
        if let Some(why) = held_off(m, true) {
            drop(held);
            return Err(why);
        }
        if busy() {
            drop(held);
            return Err(words_busy(self));
        }
        // The other conversations' idle engines are closed only now that the swap is going ahead;
        // the close waits on the app's loop, never on the lock, and ends in no swap when it can't
        // be done.
        if !close() {
            drop(held);
            return Err(Blocked::Keep(Failure::LoadFailed {
                model: wanted.to_string(),
                server,
            }));
        }
        if let Some(why) = held_off(m, true) {
            drop(held);
            return Err(why);
        }
        // Only the instances this app loaded.
        let ours: Vec<String> = resident
            .instances
            .iter()
            .filter(|i| self.ours.contains(*i))
            .cloned()
            .collect();
        for identifier in ours {
            let args = self.fill(
                &self.spec.commands.unload,
                &resident.id,
                &identifier,
                self.spec.entry_for(&resident.id),
                0,
            );
            if m.run_tool(&args, LocalSpec::secs(self.spec.unload_s)) != Ran::Exited(0) {
                // Still loaded as it was: nothing more changes.
                drop(held);
                return Err(Blocked::Keep(Failure::LoadFailed {
                    model: wanted.to_string(),
                    server,
                }));
            }
            self.forget(&identifier);
        }
        // Between the unload and the load (Stop is not looked at: the load follows).
        if let Some(why) = held_off(m, false) {
            drop(held);
            return Err(why);
        }
        Ok(held)
    }
}
