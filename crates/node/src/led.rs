//! The board's status LED: one light that says, at a glance, whether a
//! board is well, and if not, what is wrong with it. The same code on every
//! board, so a cabinet of coordinators reads alike.
//!
//! A pattern repeats every [`PERIOD_MS`]: one short flash while all is well,
//! which also shows the firmware runs (a hung board's light stays on or
//! off); otherwise blinks, as many as the worst [`Fault`] says. A proposal
//! (owner, 15.12.2026: "come up with something useful"); the design
//! leaves the LED open.
//!
//! # Platform contract
//!
//! Keep the [`Faults`] current, set the LED to [`at`]'s level, and look
//! again at the time it gives.

/// One pattern's length.
pub const PERIOD_MS: u64 = 2_000;
/// The flash while all is well.
pub const ALIVE_MS: u64 = 60;
/// One blink of a fault's code: this long on, then as long off.
pub const BLINK_MS: u64 = 200;

/// What can be wrong with a board, from the least to the most serious: the
/// LED shows the most serious one present.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Fault {
    /// 2 blinks. A coordinator: a port's room unit does not answer, or
    /// has not been found. A room unit: no coordinator for
    /// [`crate::room_unit::LINK_LOST_S`].
    Link,
    /// 3 blinks. A coordinator: a port's device answers, but with another
    /// major protocol version, or is not a room unit.
    Incompatible,
    /// 4 blinks. The settings could not be saved to flash.
    Storage,
    /// 5 blinks, which fill the period, so the light blinks without a
    /// pause. The device kept crashing, and runs in safe mode
    /// ([`crate::safe_mode`]).
    SafeMode,
}

impl Fault {
    /// Every fault, from the least serious.
    pub const ALL: [Fault; 4] = [Fault::Link, Fault::Incompatible, Fault::Storage, Fault::SafeMode];

    /// How many times the LED blinks for it.
    pub const fn blinks(self) -> u64 {
        self as u64 + 2
    }

    const fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// The faults present, one bit each: plain data, to keep in an atomic.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Faults(u8);

impl Faults {
    /// All is well.
    pub const NONE: Faults = Faults(0);

    /// These faults, with `fault` present or not.
    #[must_use]
    pub const fn with(self, fault: Fault, present: bool) -> Faults {
        if present { Faults(self.0 | fault.bit()) } else { Faults(self.0 & !fault.bit()) }
    }

    /// The most serious fault present.
    pub fn worst(self) -> Option<Fault> {
        Fault::ALL.into_iter().rev().find(|f| self.0 & f.bit() != 0)
    }

    /// As bits, for an atomic.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// From [`Self::bits`]; unknown bits are dropped.
    pub const fn from_bits(bits: u8) -> Faults {
        Faults(bits & ((1 << Fault::ALL.len()) - 1))
    }
}

/// Whether the LED is on at `now_ms`, and when that next changes.
pub fn at(faults: Faults, now_ms: u64) -> (bool, u64) {
    let start = now_ms - now_ms % PERIOD_MS;
    let phase = now_ms - start;
    // The pattern's edges within a period: on at `on`, off at `off`.
    let pulses = match faults.worst() {
        None => 1,
        Some(fault) => fault.blinks(),
    };
    let width = if faults.worst().is_some() { BLINK_MS } else { ALIVE_MS };
    for k in 0..pulses {
        let on = k * 2 * BLINK_MS;
        let off = on + width;
        if phase < on {
            return (false, start + on);
        }
        if phase < off {
            return (true, start + off);
        }
    }
    (false, start + PERIOD_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pattern of one period, as (on, off) times from its start.
    fn pulses(faults: Faults) -> Vec<(u64, u64)> {
        let (mut t, mut out, mut on_since) = (10 * PERIOD_MS, vec![], None);
        while t < 11 * PERIOD_MS {
            let (on, next) = at(faults, t);
            assert!(next > t, "time moves on");
            match (on, on_since) {
                (true, None) => on_since = Some(t),
                (false, Some(from)) => {
                    out.push((from - 10 * PERIOD_MS, t - 10 * PERIOD_MS));
                    on_since = None;
                }
                _ => {}
            }
            t = next;
        }
        out
    }

    #[test]
    fn well_is_one_short_flash_and_a_fault_blinks_its_count() {
        assert_eq!(pulses(Faults::NONE), [(0, 60)]);
        let link = Faults::NONE.with(Fault::Link, true);
        assert_eq!(pulses(link), [(0, 200), (400, 600)]);
        let storage = Faults::NONE.with(Fault::Storage, true);
        assert_eq!(pulses(storage), [(0, 200), (400, 600), (800, 1000), (1200, 1400)]);
        let safe_mode = Faults::NONE.with(Fault::SafeMode, true);
        assert_eq!(pulses(safe_mode), [(0, 200), (400, 600), (800, 1000), (1200, 1400), (1600, 1800)]);
    }

    #[test]
    fn the_most_serious_fault_shows_and_a_cleared_one_goes() {
        let both = Faults::NONE.with(Fault::Link, true).with(Fault::Incompatible, true);
        assert_eq!(both.worst(), Some(Fault::Incompatible));
        assert_eq!(pulses(both).len(), 3);
        assert_eq!(both.with(Fault::Incompatible, false).worst(), Some(Fault::Link));
        assert_eq!(Faults::from_bits(both.bits()), both);
        assert_eq!(Faults::from_bits(0xF0), Faults::NONE);
    }

    #[test]
    fn between_edges_the_level_holds() {
        let link = Faults::NONE.with(Fault::Link, true);
        assert_eq!(at(link, 4_100), (true, 4_200));
        assert_eq!(at(link, 4_300), (false, 4_400));
        assert_eq!(at(link, 4_700), (false, 6_000));
    }
}
