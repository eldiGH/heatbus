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
//! - [`crash`]: what crashed a device, kept for its next start and shown
//!   in its registers.
//! - [`regulate`]: the coordinator's regulation of its zones (§10.3,
//!   §10.4) and the zone state its parent reads; [`outputs`]: what its
//!   actuator channels do with it (§6.2), with the minimum open pipe length
//!   (§10.6); [`valves`]: a zone's state carried to the board with its
//!   actuators, wherever it is regulated.
//! - [`baseline`]: each zone's base from its week of levels
//!   (§8.3), kept on its room unit, and the parent's setpoint commands.
//! - [`hold`]: a zone's hold, a temperature and the time it ends, kept by
//!   its coordinator in flash and given again to a unit that restarted
//!   (§8.7).
//! - [`away`]: Away, a hold in every room at once, and which rooms the
//!   root has still to tell (§8.7).
//! - [`changed`]: where each of a zone's levels was last changed from, and
//!   when, as its coordinator noted it (§8.7).
//! - [`owed`]: which of a zone's levels changed here and are not yet held
//!   by the coordinators below, kept through a restart (§8.7).
//! - [`board`]: one board's own settings, its ports' modes and minimum open
//!   pipe length, shown to its parent and set from above.
//! - [`names`]: the coordinators' names, each kept by its place in the
//!   tree and passed down to the board there.
//! - [`layout`]: the rooms' groups and order on the admin page, the root's.
//! - [`shared_weeks`]: the weeks' shapes that rooms share and which room
//!   follows which, the root's (§8.7).
//! - [`uplink`]: which of a coordinator's ports answers its parent, and a
//!   listening port promoting itself (§4.8).
//! - [`update`]: firmware updates over the bus (§12.7), the device's side
//!   and the parent's, the rollout down a coordinator's ports, and [`baud`]: the line's speed while one is sent
//!   (§5.5).
//! - [`admin`]: the root's admin page (§4.9): the login, the session, the
//!   live feed's WebSocket; [`http`]: the requests' heads and the headers
//!   every answer carries.
#![cfg_attr(not(test), no_std)]

pub mod admin;
pub mod away;
pub mod baseline;
pub mod baud;
pub mod board;
pub mod changed;
pub mod clock;
pub mod config;
pub mod coordinator;
pub mod crash;
pub mod errors;
pub mod hold;
pub mod http;
pub mod layout;
pub mod led;
pub mod mqtt;
pub mod name;
pub mod names;
pub mod network;
pub mod outputs;
pub mod owed;
pub mod poll;
pub mod regulate;
pub mod request;
pub mod room_unit;
pub mod safe_mode;
pub mod shared_weeks;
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

/// `fw_version` (0x0002) from a release's name, `major.minor` (`0.106`):
/// `None` where it is not two decimal numbers of 0–255 with a dot between,
/// or names 0.0, which the `update` block reads as "none", or 255.255,
/// `0xFFFF`, "not available".
pub const fn parse_fw_version(text: &str) -> Option<u16> {
    let b = text.as_bytes();
    let mut i = 0;
    let mut parts = [0u16; 2];
    let mut part = 0;
    let mut digits = 0;
    while i < b.len() {
        match b[i] {
            b'.' if part == 0 && digits > 0 => {
                part = 1;
                digits = 0;
            }
            d if d.is_ascii_digit() && digits < 3 => {
                parts[part] = parts[part] * 10 + (d - b'0') as u16;
                digits += 1;
            }
            _ => return None,
        }
        i += 1;
    }
    if part != 1 || digits == 0 || parts[0] > 0xFF || parts[1] > 0xFF {
        return None;
    }
    match parts[0] << 8 | parts[1] {
        0 | 0xFFFF => None,
        version => Some(version),
    }
}

/// A firmware's `fw_version` (§12.7): the release's, `release`, where one
/// was given at build time (`HEATBUS_FW_VERSION`, which `heatbus-release
/// build` sets), else the crate's, `major.minor`. In a `const`, a
/// `release` that is not `major.minor` fails the build.
pub const fn build_fw_version(release: Option<&str>, major: &str, minor: &str) -> u16 {
    match release {
        Some(text) => match parse_fw_version(text) {
            Some(version) => version,
            None => panic!("HEATBUS_FW_VERSION is not major.minor, each 0-255, nor 0.0 or 255.255"),
        },
        None => fw_version(major, minor),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fw_version_packs_major_and_minor() {
        assert_eq!(super::fw_version("1", "12"), 0x010C);
        assert_eq!(super::fw_version("0", "1"), 0x0001);
    }

    #[test]
    fn a_release_names_its_version() {
        use super::{build_fw_version, parse_fw_version};
        assert_eq!(parse_fw_version("0.106"), Some(0x006A));
        assert_eq!(parse_fw_version("1.0"), Some(0x0100));
        assert_eq!(parse_fw_version("255.254"), Some(0xFFFE));
        // 0 is "none" in the `update` block, 0xFFFF "not available".
        for bad in ["0.0", "255.255", "", "1", "1.", ".1", "1.2.3", "256.0", "0.256", "0.1000", "a.1", "0.-1", " 0.1"] {
            assert_eq!(parse_fw_version(bad), None, "{bad:?}");
        }
        assert_eq!(build_fw_version(Some("0.106"), "0", "1"), 0x006A);
        assert_eq!(build_fw_version(None, "0", "1"), 0x0001);
    }
}
