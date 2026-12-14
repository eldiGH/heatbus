//! What every heatbus firmware needs from the RP2350 beyond embassy-rp:
//! an executor under which core 0 sleeps when its tasks wait
//! ([`executor`]), the die's temperature from the chip's own sensor
//! ([`die`]), settings kept in the chip's flash ([`store`]), and the
//! reboot a parent asks for ([`reset`]).

#![no_std]

pub mod die;
pub mod executor;
pub mod reset;
pub mod store;
