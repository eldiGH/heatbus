//! What every heatbus firmware needs from the RP2350 beyond embassy-rp:
//! an executor under which core 0 sleeps when its tasks wait
//! ([`executor`]), and the die's temperature from the chip's own sensor
//! ([`die`]).

#![no_std]

pub mod die;
pub mod executor;
