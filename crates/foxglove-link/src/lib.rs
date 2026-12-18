//! Foxglove link: the PC's link to the keyboard (formerly called Digitalis).
//!
//! The protocol is the firmware's host link (boards/shields/nice_view_custom/widgets/host_link.h):
//! 32-byte Raw HID reports, byte 0 picks the protocol (0xD5 host panel, 0xD6 art relay), byte 1 the
//! command, and replies come back with byte 1 = command | 0x80.
//!
//! - [`protocol`]: report builders and reply parsers, no I/O
//! - [`diag`]: layered error codes and which of the active ones a problem starts in
//! - [`health`]: the keyboard's self-report (D7 13): parse, thresholds, rows (#705)
//! - [`hello_v2`]: capability words past HELLO's full one (D5 08 CAPS, HELLO version 2)
//! - [`lamps`]: a keyboard's LEDs by part, in SET_FRAME's order
//! - [`lights_owner`]: who has the keyboard's lights, from the D7 8C / 8F owner byte (#491)
//! - [`Transport`]: what the senders need from a connection; [`hid`] has the hidapi one
//! - [`link`]: one shared owner of the connection, for apps where several parts talk to the board
//! - [`panel`]: the 1-bit panel image and sending it
//! - [`art`]: pushing art sets to the right half and picking built-in ones
//! - [`settings`]: keyboard settings saved on the keyboard (RGB sync)
//! - `devices` (feature `devices`): the keyboard as a device-layer device, and a backend that finds it

pub mod art;
#[cfg(feature = "devices")]
pub mod devices;
/// The layered error codes, in a crate of their own so the hub needs no keyboard crate (#1836).
pub use hideout_diag as diag;
pub mod health;
pub mod hello_v2;
#[cfg(feature = "hid")]
pub mod hid;
/// What this run may reach of the real keyboard (#1528): asked at every open and write.
pub use foxglove_devices::reach;
pub mod lamps;
pub mod lights_owner;
pub mod link;
pub mod panel;
pub mod protocol;
pub mod settings;

use std::time::Duration;

use anyhow::Result;

/// A connection to the keyboard's Raw HID interface.
pub trait Transport {
    /// Sends one report (at most [`protocol::REPORT`] bytes; the rest is zero).
    fn send(&self, report: &[u8]) -> Result<()>;

    /// Sends `report` and waits for the reply to (`proto`, `cmd`), skipping other reports.
    fn request(
        &self,
        report: &[u8],
        proto: u8,
        cmd: u8,
        timeout: Duration,
    ) -> Result<[u8; protocol::REPORT]>;
}
