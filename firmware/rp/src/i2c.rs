//! Freeing an I²C bus that a slave holds: the "bus clear" of the I²C
//! specification (NXP UM10204, §3.1.16).
//!
//! A slave that the master left in the middle of a read, because the master
//! reset (the watchdog, a panic, a reboot, an update), keeps SDA low for its
//! next 0 bit, waiting for a clock that no longer comes. It holds the bus
//! for good: embassy-rp's I²C waits on it, or fails at once, at every later
//! start until the power is cut. Up to nine clocks shift the rest of its
//! byte out, until it lets SDA go; a stop then ends what it took part in.
//!
//! Contract: [`clear`] runs before the pins go to the I²C controller, with
//! the pins borrowed for it only. It drives a line only low, as an I²C
//! master does, so a ring contact or a chip on the same pins comes to no
//! harm.

use defmt::{info, warn};
use embassy_rp::Peri;
use embassy_rp::gpio::{Level, OutputOpenDrain, Pin};
use embassy_time::{Duration, block_for};

/// Half a clock at 100 kHz, slow enough for every slave on the buses.
const HALF: Duration = Duration::from_micros(5);
/// A byte's eight bits and its acknowledge: after this many clocks every
/// slave has let SDA go, unless it is broken.
const CLOCKS: u8 = 9;

/// Clocks the bus on `scl` and `sda` free, then sends a stop; `name` is
/// the bus's, for the log. Returns whether SDA is high after it: `false`
/// where something holds it however clocked (a broken chip, a short).
pub fn clear(name: &str, scl: Peri<'_, impl Pin>, sda: Peri<'_, impl Pin>) -> bool {
    let mut scl = OutputOpenDrain::new(scl, Level::High);
    let mut sda = OutputOpenDrain::new(sda, Level::High);
    scl.set_pullup(true);
    sda.set_pullup(true);
    block_for(HALF);
    let mut clocks = 0;
    while sda.is_low() && clocks < CLOCKS {
        scl.set_low();
        block_for(HALF);
        scl.set_high();
        block_for(HALF);
        clocks += 1;
    }
    // A stop: SDA rises while SCL is high.
    scl.set_low();
    sda.set_low();
    block_for(HALF);
    scl.set_high();
    block_for(HALF);
    sda.set_high();
    block_for(HALF);
    let free = sda.is_high();
    match (clocks, free) {
        (0, true) => {}
        (_, true) => info!("{=str}: a slave held SDA; free after {=u8} clocks", name, clocks),
        (_, false) => warn!("{=str}: SDA stays low after {=u8} clocks", name, clocks),
    }
    free
}
