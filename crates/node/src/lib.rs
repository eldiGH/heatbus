//! heatbus device models, shared by the firmware and the simulators so that
//! a simulated room unit behaves exactly like a real one. `no_std`, no I/O:
//! the platform feeds in time, sensor readings and bus frames, and acts on
//! what the model asks for (persist, run a command).
//!
//! - [`room_unit::RoomUnit`]: the room unit's register block (§5.6) and its
//!   semantics: setpoint policy and holds, versions, `change_counter`,
//!   calibration, error state.
//! - [`room_unit::interaction::Interaction`]: what the knob and the screen
//!   do (§9.5), and [`room_unit::gesture::Gestures`], touch on the round
//!   glass as the knob's inputs.
//! - [`poll::RoomUnitPoller`]: the coordinator's side of a room-unit port:
//!   hot/cold polling (§5.4), the mirror, staleness (§4.6), link counters,
//!   what the coordinator keeps on the unit ([`poll::writes`]: its zone's
//!   policy, the glass's appearance, the condensation floor, the clock),
//!   and the setpoint commands it passes on ([`poll::commands`]).
//! - [`coordinator::Coordinator`]: the coordinator's register block as its
//!   parent sees it (§4.4, §5.7): the header, the selector and the window
//!   onto a device's mirror, and the configuration's registers.
//! - [`clock`]: a coordinator's clock, from its DS3231 or from whoever set
//!   it, and the local time its units show (§8.1).
//! - [`config`]: the coordinator's configuration, for the house and each
//!   zone, and [`stored`]: what the tags of a stored record mean on both
//!   boards (§12.8), with the room unit's in [`room_unit::nvm`].
//! - [`request`]: what a write request names, as every register bank
//!   checks it.
//! - [`errors`]: the error registers (§13.7), the same on every device.
//! - [`led`]: the status LED's blink code, the same on every board.
//! - [`safe_mode`]: what a device that keeps crashing starts in, so that it
//!   can still be updated.
//! - [`regulate`]: the coordinator's regulation of its zones (§10.3,
//!   §10.4) and the zone state its parent reads; [`outputs`]: what its
//!   actuator channels do with it (§6.2), with the minimum open pipe length
//!   (§10.6); [`valves`]: a zone's state carried to the board with its
//!   actuators, wherever it is regulated.
//! - [`baseline`]: each zone's base from its schedule or manual setpoint
//!   (§8.3), kept on its room unit, and the parent's setpoint commands.
//! - [`uplink`]: which of a coordinator's ports answers its parent, and a
//!   listening port promoting itself (§4.8).
//! - [`update`]: firmware updates over the bus (§12.7), the device's side
//!   and the parent's, the rollout down a coordinator's ports, and [`baud`]: the line's speed while one is sent
//!   (§5.5).
#![cfg_attr(not(test), no_std)]

pub mod baseline;
pub mod baud;
pub mod clock;
pub mod config;
pub mod coordinator;
pub mod errors;
pub mod http;
pub mod led;
pub mod mqtt;
pub mod name;
pub mod network;
pub mod outputs;
pub mod poll;
pub mod regulate;
pub mod request;
pub mod room_unit;
pub mod safe_mode;
pub mod stored;
pub mod text;
pub mod update;
pub mod uplink;
pub mod valves;

/// `fw_version` (0x0002) from a crate version: `major << 8 | minor`. Use as
/// `fw_version(env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR"))`.
pub const fn fw_version(major: &str, minor: &str) -> u16 {
    const fn parse(s: &str) -> u16 {
        let b = s.as_bytes();
        assert!(!b.is_empty(), "empty version number");
        let mut i = 0;
        let mut v: u16 = 0;
        while i < b.len() {
            assert!(b[i].is_ascii_digit(), "version number is not decimal");
            v = v * 10 + (b[i] - b'0') as u16;
            i += 1;
        }
        assert!(v <= 0xFF, "version number does not fit in a byte");
        v
    }
    (parse(major) << 8) | parse(minor)
}

#[cfg(test)]
mod tests {
    #[test]
    fn fw_version_packs_major_and_minor() {
        assert_eq!(super::fw_version("1", "12"), 0x010C);
        assert_eq!(super::fw_version("0", "1"), 0x0001);
    }
}
