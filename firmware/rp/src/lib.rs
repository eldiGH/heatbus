//! What every heatbus firmware needs from the RP2350 beyond embassy-rp:
//! an executor under which core 0 sleeps when its tasks wait
//! ([`executor`]), the die's temperature from the chip's own sensor
//! ([`die`]), settings kept in the chip's flash ([`store`]), the reboot a
//! parent asks for ([`reset`]), the status LED's blink code ([`led`]),
//! RAM kept across a reset, and the crashes counted there ([`kept`]),
//! what the last one was ([`crash`]),
//! a lock for what both cores share ([`sync`]), how much of core 0's
//! stack was ever used ([`stack`]), firmware updates ([`update`]), and a
//! room unit's line to its coordinator ([`rs485`]), its side of the bus,
//! settings, updates and safe mode included ([`room_unit`]), and its
//! sensors ([`sensors`]) on an I²C bus cleared of a stuck slave first
//! ([`i2c`]).

#![no_std]

pub mod crash;
pub mod die;
pub mod executor;
pub mod i2c;
pub mod kept;
pub mod led;
pub mod reset;
pub mod room_unit;
pub mod rs485;
pub mod sensors;
pub mod stack;
pub mod store;
pub mod sync;
pub mod update;

/// This firmware's `fw_version` (0x0002, §12.7), a `const` expression in
/// the crate that names it: `HEATBUS_FW_VERSION` at build time, which
/// `heatbus-release build` sets for every image of a release, else the
/// crate's version (`heatbus_node::build_fw_version`). Cargo rebuilds the
/// crate when the variable changes.
#[macro_export]
macro_rules! fw_version {
    () => {
        heatbus_node::build_fw_version(
            option_env!("HEATBUS_FW_VERSION"),
            env!("CARGO_PKG_VERSION_MAJOR"),
            env!("CARGO_PKG_VERSION_MINOR"),
        )
    };
}
