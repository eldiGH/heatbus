//! Whether the room's thermometer, the SHT4x, is to be believed (§10.4; a
//! proposal, 28.12.2026). One that answers with a plausible, wrong
//! temperature would keep its room hot or cold for as long as nobody looks,
//! with no error. Two things give it away:
//!
//! - **[`Doubt::Apart`]:** it reads [`APART_CENTI`] or more from the unit's
//!   other thermometers for [`APART_MS`], with no reading near them in
//!   between. A time with nothing to compare, as either sensor fails, does
//!   not start the hour again, so that one that fails now and then is
//!   found too. The BMP390 measures its own temperature to correct its
//!   pressure, and every unit has one (§7.5). The SCD4x, where fitted,
//!   can only speak for the SHT4x: a reading between the two, or near
//!   either, is believed. On its own it accuses nobody, as it takes 4 °C
//!   off for a heat of its own that it has less of in the mode it runs
//!   in, and how far that puts it off is not measured.
//! - **[`Doubt::Stuck`]:** its reading has not moved by one step of 0.01 °C
//!   for [`STUCK_MS`]. A working one moves within seconds, by its noise.
//!
//! With the BMP390 alone beside it nobody can say which of the two is wrong.
//! The room's temperature is then unknown either way, which is what a doubt
//! says.
//!
//! Raw readings are compared, before the calibration (§11.4): the unit's
//! heat in its case warms all of them, and the offset takes it off the SHT4x
//! alone.

use core::fmt;

/// How far the SHT4x may read from the others, 0.01 °C.
pub const APART_CENTI: i32 = 300;
/// Once doubted, it is believed again only this near to them, 0.01 °C: a
/// doubt does not come and go around one temperature.
pub const TOGETHER_CENTI: i32 = 200;
/// For how long it reads that far off before it is doubted: a hand on the
/// unit, the sun or an open window beside it are over sooner.
pub const APART_MS: u64 = 60 * 60 * 1_000;
/// For how long its reading may stay the same.
pub const STUCK_MS: u64 = 24 * 60 * 60 * 1_000;

/// What each of the unit's thermometers reads, 0.01 °C and raw; `None` while
/// it is missing or failing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Thermometers {
    /// The room's: the SHT4x.
    pub sht4x: Option<i16>,
    /// The pressure sensor's own.
    pub bmp390: Option<i16>,
    /// The CO₂ sensor's own.
    pub scd4x: Option<i16>,
}

impl Thermometers {
    /// How far the SHT4x reads outside the range the others span, 0.01 °C:
    /// 0 inside it. `None` without the BMP390, or without itself.
    fn apart(&self) -> Option<i32> {
        let (room, bmp) = (i32::from(self.sht4x?), i32::from(self.bmp390?));
        let scd = self.scd4x.map_or(bmp, i32::from);
        Some((bmp.min(scd) - room).max(room - bmp.max(scd)).max(0))
    }
}

/// Why the SHT4x is not believed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Doubt {
    /// It reads far from the unit's other thermometers.
    Apart,
    /// Its reading does not move.
    Stuck,
}

impl fmt::Display for Doubt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Doubt::Apart => "it reads far from the unit's other thermometers",
            Doubt::Stuck => "its reading has not moved for a day",
        })
    }
}

/// The SHT4x as its readings have been so far.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Watch {
    /// Since when it has read too far from the others.
    apart_since: Option<u64>,
    /// The reading it last moved to, and when.
    moved: Option<(i16, u64)>,
    doubt: Option<Doubt>,
}

impl Watch {
    /// Believed.
    pub(crate) const fn new() -> Watch {
        Watch { apart_since: None, moved: None, doubt: None }
    }

    /// Why it is not believed, if it is not.
    pub(crate) const fn doubt(&self) -> Option<Doubt> {
        self.doubt
    }

    /// The SHT4x has measured, and the thermometers read `now`. Whether what
    /// is thought of it changed.
    pub(crate) fn measured(&mut self, now_ms: u64, now: &Thermometers) -> bool {
        let Some(room) = now.sht4x else { return false };
        let over = |since: u64, limit: u64| now_ms.saturating_sub(since) >= limit;

        let since = match self.moved {
            Some((was, since)) if was == room => since,
            _ => now_ms,
        };
        self.moved = Some((room, since));

        let was_apart = self.doubt == Some(Doubt::Apart);
        let apart = match now.apart() {
            // Nothing to compare it with: as it was.
            None => was_apart,
            Some(apart) if apart >= if was_apart { TOGETHER_CENTI } else { APART_CENTI } => {
                was_apart || over(*self.apart_since.get_or_insert(now_ms), APART_MS)
            }
            Some(_) => {
                self.apart_since = None;
                false
            }
        };
        let doubt = if apart {
            Some(Doubt::Apart)
        } else if over(since, STUCK_MS) {
            Some(Doubt::Stuck)
        } else {
            None
        };
        core::mem::replace(&mut self.doubt, doubt) != doubt
    }

    /// The SHT4x failed: whatever it reads next is a new reading, though it
    /// be the same. How long it has read apart goes on, so that one that
    /// fails now and then is found too.
    pub(crate) const fn failed(&mut self) {
        self.moved = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: u64 = 60_000;

    const fn read(sht4x: i16, bmp390: Option<i16>, scd4x: Option<i16>) -> Thermometers {
        Thermometers { sht4x: Some(sht4x), bmp390, scd4x }
    }

    /// `at` once a minute over `minutes`, its SHT4x moving by its noise.
    fn over(watch: &mut Watch, minutes: core::ops::Range<u64>, at: Thermometers) {
        for m in minutes {
            let noise = i16::from(m % 2 == 0);
            watch.measured(m * MINUTE, &Thermometers { sht4x: at.sht4x.map(|t| t + noise), ..at });
        }
    }

    #[test]
    fn it_lies_apart_only_outside_what_the_others_span() {
        assert_eq!(read(2_000, Some(2_050), None).apart(), Some(50));
        assert_eq!(read(2_400, Some(2_050), Some(1_800)).apart(), Some(350));
        assert_eq!(read(1_500, Some(2_050), Some(1_800)).apart(), Some(300));
        assert_eq!(read(2_000, Some(2_400), Some(1_600)).apart(), Some(0), "the others disagree around it");
        assert_eq!(read(2_400, None, Some(1_800)).apart(), None, "the SCD4x alone accuses nobody");
        assert_eq!(Thermometers { bmp390: Some(2_000), ..Default::default() }.apart(), None);
        assert_eq!(read(i16::MIN, Some(i16::MAX), None).apart(), Some(65_535));
    }

    #[test]
    fn an_hour_too_far_off_is_doubted_and_one_near_again_believed() {
        let mut w = Watch::new();
        over(&mut w, 0..60, read(2_400, Some(2_050), Some(2_010)));
        assert_eq!(w.doubt(), None, "not yet an hour");
        over(&mut w, 60..61, read(2_400, Some(2_050), Some(2_010)));
        assert_eq!(w.doubt(), Some(Doubt::Apart));
        over(&mut w, 61..70, read(2_300, Some(2_050), Some(2_010)));
        assert_eq!(w.doubt(), Some(Doubt::Apart), "2.5 °C: nearer, not near");
        over(&mut w, 70..71, read(2_240, Some(2_050), Some(2_010)));
        assert_eq!(w.doubt(), None);
        over(&mut w, 71..130, read(2_340, Some(2_050), Some(2_010)));
        assert_eq!(w.doubt(), None, "2.9 °C never starts a doubt");
    }

    #[test]
    fn a_short_while_off_starts_the_hour_again() {
        let mut w = Watch::new();
        over(&mut w, 0..59, read(2_400, Some(2_050), None));
        over(&mut w, 59..60, read(2_200, Some(2_050), None));
        over(&mut w, 60..119, read(2_400, Some(2_050), None));
        assert_eq!(w.doubt(), None);
        over(&mut w, 119..121, read(2_400, Some(2_050), None));
        assert_eq!(w.doubt(), Some(Doubt::Apart));
    }

    #[test]
    fn with_nothing_to_compare_a_doubt_neither_begins_nor_ends() {
        let mut w = Watch::new();
        over(&mut w, 0..30, read(2_400, Some(2_050), None));
        over(&mut w, 30..90, read(2_400, None, Some(2_000)));
        assert_eq!(w.doubt(), None, "the hour is over, and nothing says it is still off");
        over(&mut w, 90..91, read(2_400, Some(2_050), None));
        assert_eq!(w.doubt(), Some(Doubt::Apart));
        over(&mut w, 91..300, read(2_050, None, None));
        assert_eq!(w.doubt(), Some(Doubt::Apart));
    }

    #[test]
    fn a_reading_that_does_not_move_for_a_day_is_doubted_until_it_does() {
        let mut w = Watch::new();
        let still = read(2_100, Some(2_050), None);
        assert!(!w.measured(0, &still));
        assert!(!w.measured(STUCK_MS - 1, &still));
        assert!(w.measured(STUCK_MS, &still), "said once");
        assert!(!w.measured(STUCK_MS + 1_000, &still));
        assert_eq!(w.doubt(), Some(Doubt::Stuck));
        assert!(w.measured(STUCK_MS + 2_000, &read(2_101, Some(2_050), None)), "one step is enough");
        assert_eq!(w.doubt(), None);
    }

    #[test]
    fn a_sensor_back_from_a_failure_is_not_stuck_for_reading_the_same() {
        let mut w = Watch::new();
        let same = read(2_100, Some(2_050), None);
        w.measured(0, &same);
        w.failed();
        w.measured(2 * STUCK_MS, &same);
        assert_eq!(w.doubt(), None);
    }
}
