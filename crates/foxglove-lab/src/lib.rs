//! Foxglove HIL specifications, execution, and portable report generation.
pub mod app_api;
pub mod appdata;
pub mod behaviors;
pub mod changes;
#[cfg(windows)]
mod desk;
pub mod health;
pub mod host;
pub mod host_lights;
pub mod injections;
pub mod knob;
pub mod lights;
pub mod pc_hold;
pub mod platform;
pub mod rates;
pub mod report;
pub mod resilience;
pub mod rgb_latency;
pub mod runner;
pub mod screen;
pub mod slot_safe;
pub mod spec;
pub mod studio;

#[cfg(test)]
#[path = "../../../tests/support/scratch.rs"]
mod scratch;
