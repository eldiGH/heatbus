//! Freeing an I²C bus that a slave holds: the "bus clear" of the I²C
//! specification (NXP UM10204, §3.1.16).
//!
//! A slave that the master left in the middle of a read, because the master
//! reset (the watchdog, a panic, a reboot, an update), keeps SDA low for its
//! next 0 bit, waiting for a clock that no longer comes. It holds the bus
//! for good: embassy-rp's I²C waits on it, or fails at once, at every later
//! start until the power is cut. Clocks shift the rest of its byte out, and
//! a start and a stop sent where SDA is seen high reset it.
//!
//! Contract: [`clear`] runs before the pins go to the I²C controller, with
//! the pins borrowed for it only. It drives a line only low, as an I²C
//! master does, so a ring contact or a chip on the same pins comes to no
//! harm. The sequence is `heatbus_sensors::bus_clear`'s, tested on the
//! host against every bit a slave may be caught on.

use defmt::{info, warn};
use embassy_rp::Peri;
use embassy_rp::gpio::{Level, OutputOpenDrain, Pin};
use embassy_time::{Duration, block_for};
use heatbus_sensors::bus_clear::{BusClear, Step};

/// Half a clock at 100 kHz, slow enough for every slave on the buses.
const HALF: Duration = Duration::from_micros(5);

/// Frees the bus on `scl` and `sda`; `name` is the bus's, for the log.
/// Returns whether SDA is high after it: `false` where something holds it
/// however clocked (a broken chip, a short).
pub fn clear(name: &str, scl: Peri<'_, impl Pin>, sda: Peri<'_, impl Pin>) -> bool {
    let mut scl = OutputOpenDrain::new(scl, Level::High);
    let mut sda = OutputOpenDrain::new(sda, Level::High);
    scl.set_pullup(true);
    sda.set_pullup(true);
    block_for(HALF);
    let mut clear = BusClear::new();
    loop {
        match clear.step(sda.is_high()) {
            Step::Drive { scl: scl_high, sda: sda_high } => {
                scl.set_level(Level::from(scl_high));
                sda.set_level(Level::from(sda_high));
                block_for(HALF);
            }
            Step::Done { free, clocks } => {
                match (clocks, free) {
                    (0, true) => {}
                    (_, true) => info!("{=str}: a slave held SDA; free after {=u8} clocks", name, clocks),
                    (_, false) => warn!("{=str}: SDA stays low after {=u8} clocks", name, clocks),
                }
                return free;
            }
        }
    }
}
