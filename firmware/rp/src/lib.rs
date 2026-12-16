//! What every heatbus firmware needs from the RP2350 beyond embassy-rp:
//! an executor under which core 0 sleeps when its tasks wait
//! ([`executor`]), the die's temperature from the chip's own sensor
//! ([`die`]), settings kept in the chip's flash ([`store`]), the reboot a
//! parent asks for ([`reset`]), the status LED's blink code ([`led`]), and
//! a lock for what both cores share ([`sync`]), and how much of core 0's
//! stack was ever used ([`stack`]).

#![no_std]

pub mod die;
pub mod executor;
pub mod led;
pub mod reset;
pub mod stack;
pub mod store;
pub mod sync;
pub mod update;
