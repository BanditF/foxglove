//! When the PC's lights are dark (#1610): one tracker of the reasons, which every consumer
//! asks and subscribes to, and [`Veiled`], the device handle that keeps what a board showed
//! while it is dark.
//!
//! The one reason so far is the display being off (sleep joins it with the next slice). A lock
//! alone is none, and quitting changes nothing. It all runs on [`super::away`]'s edges: no poll
//! and no timer. Where Windows never says the display went off, nothing here happens; each
//! signal heard is logged, so a run on real hardware shows which arrived.

use foxglove_devices::pc_lighting::{LampAccess, LightingDevice, OnboardEffect};
use foxglove_devices::{Result, Rgb};

use super::away::{self, Change, Subscription};

/// Whether `change` turns the lights dark (`true`), back (`false`), or neither.
pub fn edge(change: Change) -> Option<bool> {
    match change {
        Change::DisplayOff => Some(true),
        Change::DisplayOn => Some(false),
        Change::Locked | Change::Unlocked => None,
    }
}

/// Whether the lights belong dark now. Read it after [`subscribe`], so an edge between the two
/// isn't lost.
pub fn dark() -> bool {
    away::display_off()
}

/// Calls `notify(dark)` at each edge until the subscription is dropped. It runs on a system
/// thread with the listener list locked: only enqueue work there.
pub fn subscribe(notify: impl Fn(bool) + Send + 'static) -> Subscription {
    away::subscribe_changes(move |change| {
        if let Some(dark) = edge(change) {
            eprintln!(
                "Foxglove: PC lights: heard that the display is {}",
                if dark { "off" } else { "on" }
            );
            notify(dark);
        }
    })
}

/// A driven device that can be held dark. While it is, nothing reaches the board: what is
/// written is kept as what it comes back to, so every path that lights a board (a scene, a
/// lease, a calibration, an arrival) updates that and lights nothing. [`Self::colors`] and
/// [`Self::effect`] answer with what was kept, never with the dark.
pub struct Veiled {
    inner: Box<dyn LightingDevice>,
    dark: bool,
    /// The colours standing for the board while it shows the dark instead, until a write puts
    /// them on again.
    kept: Option<Vec<Option<Rgb>>>,
    /// The board was sent the dark and nothing has taken on it since.
    owed: bool,
    /// The effect asked for while dark.
    kept_effect: Option<String>,
}

impl Veiled {
    pub fn new(inner: Box<dyn LightingDevice>) -> Self {
        Self {
            inner,
            dark: false,
            kept: None,
            owed: false,
            kept_effect: None,
        }
    }

    /// Holds the device: from now on writes are kept, not sent. The board stays as it is until
    /// [`Self::darken`].
    pub fn hold(&mut self) {
        if self.dark {
            return;
        }
        self.kept_effect = self.inner.effect();
        self.kept = Some(self.colors());
        self.dark = true;
    }

    /// Holds the device and sends it its dark colours. What [`Self::colors`] says stays.
    pub fn darken(&mut self, colors: &[(usize, Rgb)]) -> Result<()> {
        self.hold();
        self.owed = true;
        self.inner.set_zones(colors)
    }

    /// Lets writes through again. The kept colours stay until one of them takes.
    pub fn lift(&mut self) {
        self.dark = false;
        self.kept_effect = None;
    }

    /// Whether the board was sent the dark and hasn't had its colours or effect back.
    pub fn owed(&self) -> bool {
        self.owed
    }
}

fn merge(into: &mut [Option<Rgb>], colors: &[(usize, Rgb)]) {
    for &(i, c) in colors {
        if let Some(slot) = into.get_mut(i) {
            *slot = Some(c);
        }
    }
}

impl LightingDevice for Veiled {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn zones(&self) -> Vec<String> {
        self.inner.zones()
    }

    fn colors(&self) -> Vec<Option<Rgb>> {
        match &self.kept {
            Some(kept) => kept.clone(),
            None => self.inner.colors(),
        }
    }

    /// Dark: kept for later. After the dark, the first write puts every kept colour back with
    /// it.
    fn set_zones(&mut self, colors: &[(usize, Rgb)]) -> Result<()> {
        let Some(kept) = self.kept.as_mut() else {
            return self.inner.set_zones(colors);
        };
        if self.dark {
            merge(kept, colors);
            self.kept_effect = None;
            return Ok(());
        }
        let mut all = kept.clone();
        merge(&mut all, colors);
        let all: Vec<_> = all
            .into_iter()
            .enumerate()
            .filter_map(|(i, c)| Some((i, c?)))
            .collect();
        self.inner.set_zones(&all)?;
        self.kept = None;
        self.owed = false;
        Ok(())
    }

    fn lamp_access(&self) -> Option<LampAccess> {
        self.inner.lamp_access()
    }

    fn effects(&self) -> Vec<OnboardEffect> {
        self.inner.effects()
    }

    fn effect(&self) -> Option<String> {
        if self.dark {
            self.kept_effect.clone()
        } else {
            self.inner.effect()
        }
    }

    /// An effect leaves the colours as they were, so the kept ones stay.
    fn set_effect(&mut self, name: &str, colors: &[(usize, Vec<Rgb>)]) -> Result<()> {
        if self.dark {
            self.kept_effect = Some(name.to_string());
            return Ok(());
        }
        self.inner.set_effect(name, colors)?;
        self.owed = false;
        Ok(())
    }
}
