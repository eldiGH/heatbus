//! `heatbus`: the heatbus network in human terms, from a PC with a USB ↔
//! RS-485 adapter on a coordinator's free port, usually the root's (owner,
//! 15.12.2026: a friendly wrapper around Modbus; `heatbus-modbus-cli` stays
//! the low-level tool).
//!
//! - [`setting`]: the zone's and the house's settings by friendly names,
//!   their values as people write them;
//! - [`net`]: the coordinator at the port and what it holds: zones by
//!   number or name, the house, ports, the devices below, commands;
//! - [`backup`]: the configuration as a TOML file, and back;
//! - [`cert`]: the owner's root certificate for the broker, from files;
//! - [`show`]: what the commands print.

pub mod backup;
pub mod cert;
pub mod net;
pub mod setting;
pub mod show;
