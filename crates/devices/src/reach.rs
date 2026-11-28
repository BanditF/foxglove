//! What this run may do with the user's real devices (#1528).
//!
//! **A lab or test run changes nothing on a real device unless its case names that device on
//! purpose.** A copy of Foxglove started for a test (its settings folder isn't the real one)
//! runs beside the user's own Foxglove, on the user's PC, with the user's keyboard and lights
//! plugged in. So the program that links this crate says once, at start, what its run may reach
//! per class of device ([`set`], decided by [`decide`]), and every place that opens or writes a
//! real device asks here last ([`guard`]), at the call itself.
//!
//! Until [`set`] is called a class is [`Reach::Off`]: a program that never says so, and every
//! test build, opens and writes nothing. One class never opens another: each has its own
//! switch.
//!
//! - [`Class::Keyboard`]: the keyboard over its host link, VIA/Vial, ZMK Studio and the
//!   firmware update. Off: no keyboard is listed or opened, so nothing is sent to it and
//!   nothing holds its lights; features see what they see with no keyboard plugged in.
//! - [`Class::Lights`]: the PC's and the case's lights and lit peripherals (HID lighting,
//!   Windows Dynamic Lighting, OpenRGB, HID++). Off: none is listed, opened or written.

use std::sync::OnceLock;

/// What a refused keyboard call answers.
pub const KEYBOARD_REFUSED: &str = "keyboard: off for this run (a lab or test run)";
/// What a refused lights call answers.
pub const LIGHTS_REFUSED: &str = "lights: off for this run (a lab or test run)";

/// A class of real device, each with its own switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// The keyboard, by any of its protocols, and its firmware.
    Keyboard,
    /// The PC's and the case's lights and lit peripherals.
    Lights,
}

impl Class {
    /// What a refused call on this class answers.
    pub fn refused(self) -> &'static str {
        match self {
            Class::Keyboard => KEYBOARD_REFUSED,
            Class::Lights => LIGHTS_REFUSED,
        }
    }
}

/// What this run may do with one class of real device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// A normal run, or a lab run whose case named this class: the real devices.
    Real,
    /// A lab or test run: nothing.
    Off,
}

/// The rule. `lab`: the run is a lab or test run. `asked`: the explicit switch for this class.
/// A normal run is `Real` whatever the switch says.
pub fn decide(lab: bool, asked: bool) -> Reach {
    match (lab, asked) {
        (false, _) | (true, true) => Reach::Real,
        (true, false) => Reach::Off,
    }
}

static KEYBOARD: OnceLock<Reach> = OnceLock::new();
static LIGHTS: OnceLock<Reach> = OnceLock::new();

fn cell(class: Class) -> &'static OnceLock<Reach> {
    match class {
        Class::Keyboard => &KEYBOARD,
        Class::Lights => &LIGHTS,
    }
}

/// Says what this run may reach of `class`: once, at start, before anything looks for a device.
/// The first call decides; what holds is returned.
pub fn set(class: Class, reach: Reach) -> Reach {
    *cell(class).get_or_init(|| reach)
}

/// For a tool somebody runs by hand on the real devices (the lab's own command-line tools):
/// says, at the top of `main`, that this process reaches `classes`. Never called by the app,
/// which decides with [`decide`].
pub fn hand_tool(classes: &[Class]) {
    for &class in classes {
        set(class, Reach::Real);
    }
}

/// This run's reach of `class`; `Off` until [`set`] said otherwise.
pub fn reach(class: Class) -> Reach {
    #[cfg(any(test, feature = "mock"))]
    if STAND_IN.with(|s| s.get()) == Some(class) {
        return Reach::Real;
    }
    cell(class).get().copied().unwrap_or(Reach::Off)
}

#[cfg(any(test, feature = "mock"))]
thread_local! {
    static STAND_IN: std::cell::Cell<Option<Class>> = const { std::cell::Cell::new(None) };
}

/// For a test whose device is an in-process stand-in (the fake OpenRGB server on 127.0.0.1):
/// the calling test thread, and only it, passes the guards of `class` from here on, and of no
/// other class. Test builds only.
#[cfg(any(test, feature = "mock"))]
#[doc(hidden)]
pub fn stand_in(class: Class) {
    STAND_IN.with(|s| s.set(Some(class)));
}

/// Whether this run may open and write `class`.
pub fn allowed(class: Class) -> bool {
    reach(class) == Reach::Real
}

/// `Ok` when this run may open and write `class`; its refusal otherwise.
pub fn guard(class: Class) -> Result<(), &'static str> {
    guard_as(reach(class), class)
}

/// [`guard`], as a device-layer error.
pub fn guard_device(class: Class) -> crate::Result<()> {
    guard(class).map_err(|why| crate::DeviceError::Backend(why.into()))
}

/// [`guard`] under `reach`.
pub fn guard_as(reach: Reach, class: Class) -> Result<(), &'static str> {
    match reach {
        Reach::Real => Ok(()),
        Reach::Off => Err(class.refused()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_normal_run_or_a_named_class_reaches_real_devices() {
        assert_eq!(decide(false, false), Reach::Real);
        assert_eq!(decide(false, true), Reach::Real);
        assert_eq!(decide(true, false), Reach::Off);
        assert_eq!(decide(true, true), Reach::Real);
        assert!(guard_as(Reach::Real, Class::Keyboard).is_ok());
        assert_eq!(guard_as(Reach::Off, Class::Keyboard), Err(KEYBOARD_REFUSED));
        assert_eq!(guard_as(Reach::Off, Class::Lights), Err(LIGHTS_REFUSED));
    }

    /// Nothing in this crate's tests says what the run may reach, so every class is off: a
    /// program that never calls [`set`] opens and writes nothing.
    #[test]
    fn a_run_that_never_said_reaches_nothing() {
        for class in [Class::Keyboard, Class::Lights] {
            assert_eq!(reach(class), Reach::Off);
            assert!(!allowed(class));
            assert_eq!(guard(class), Err(class.refused()));
        }
    }

    /// A stand-in opens the guard of its own class, for its own test thread only.
    #[test]
    fn a_stand_in_opens_only_its_own_thread() {
        std::thread::spawn(|| {
            stand_in(Class::Lights);
            assert!(allowed(Class::Lights));
            assert!(!allowed(Class::Keyboard));
        })
        .join()
        .unwrap();
        assert!(!allowed(Class::Lights));
    }

    /// The refusals name no device and no path.
    #[test]
    fn the_refusals_are_fixed_words() {
        assert!(KEYBOARD_REFUSED.starts_with("keyboard: off for this run"));
        assert!(LIGHTS_REFUSED.starts_with("lights: off for this run"));
    }
}
