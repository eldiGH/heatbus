//! What every heatbus firmware needs from the RP2350 beyond embassy-rp:
//! an executor under which core 0 sleeps when its tasks wait
//! ([`executor`]), the die's temperature from the chip's own sensor
//! ([`die`]), settings kept in the chip's flash ([`store`]), the reboot a
//! parent asks for ([`reset`]), the status LED's blink code ([`led`]),
//! RAM kept across a reset, and the crashes counted there ([`kept`]),
//! a lock for what both cores share ([`sync`]), how much of core 0's
//! stack was ever used ([`stack`]), firmware updates ([`update`]), and a
//! room unit's line to its coordinator ([`rs485`]), its side of the bus,
//! settings, updates and safe mode included ([`room_unit`]), and its
//! sensors ([`sensors`]) on an I²C bus cleared of a stuck slave first
//! ([`i2c`]).

#![no_std]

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
