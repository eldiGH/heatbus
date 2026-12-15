//! What every heatbus firmware needs from the RP2350 beyond embassy-rp:
//! an executor under which core 0 sleeps when its tasks wait
//! ([`executor`]), the die's temperature from the chip's own sensor
//! ([`die`]), settings kept in the chip's flash ([`store`]), the reboot a
//! parent asks for ([`reset`]), and the status LED's blink code ([`led`]).

#![no_std]

pub mod die;
pub mod executor;
pub mod led;
pub mod reset;
pub mod store;
pub mod update;
