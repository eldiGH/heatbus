//! A zone's base (§8.7).
//!
//! The base is what a zone heats to when nothing is held: what its week of
//! levels gives ([`crate::levels`]), which is Normal while the time is not
//! valid (§10.4 level 4). A zone has no modes: one that keeps one
//! temperature has a week of one level.

use crate::DeciCelsius;
use crate::levels::{Level, Levels, Week};
use crate::time::LocalTime;

/// Where a base comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Source {
    /// Normal, the first level: in a half hour the week gives it, and at
    /// any time where the week changes nothing.
    Normal,
    /// The week, in a half hour of another level than Normal.
    Schedule,
    /// No valid time, in a zone whose week changes its level: Normal.
    NoClock,
}

/// The base at `now` (`None` while the time is not valid) of a zone with
/// `levels` and `week`: the level in force, its temperature before the
/// zone's limits, and where it comes from. A week that changes nothing
/// needs no clock.
pub fn base(levels: &Levels, week: &Week, now: Option<LocalTime>) -> (Level, DeciCelsius, Source) {
    match now.map(|now| levels.applying(week.at(now))) {
        None if levels.flat(week) => (Level::NORMAL, levels.normal(), Source::Normal),
        None => (Level::NORMAL, levels.normal(), Source::NoClock),
        Some(Level::NORMAL) => (Level::NORMAL, levels.normal(), Source::Normal),
        Some(level) => (level, levels.value(level), Source::Schedule),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::levels;

    const fn d(v: i16) -> DeciCelsius {
        DeciCelsius(v)
    }

    const fn l(n: u8) -> Level {
        Level::new(n).unwrap()
    }

    /// The half hour of `hour:minute` on `day` (0 = Monday).
    const fn at(day: usize, hour: usize, minute: usize) -> usize {
        day * levels::HALF_HOURS_PER_DAY + hour * 2 + minute / 30
    }

    /// Level 1 at 21.0 °C, level 2 at 18.0 °C, Normal at `normal`.
    fn levels(normal: DeciCelsius) -> Levels {
        Levels::of(normal, &[Some(d(210)), Some(d(180)), None, None, None, None, None])
    }

    /// Weekdays 06:30–08:00 level 1 and 22:00–24:00 level 2; the rest
    /// Normal.
    fn workdays() -> Week {
        let mut week = Week::NORMAL;
        for day in 0..5 {
            (at(day, 6, 30)..at(day, 8, 0)).for_each(|h| week.set(h, l(1)));
            (at(day, 22, 0)..at(day + 1, 0, 0)).for_each(|h| week.set(h, l(2)));
        }
        week
    }

    #[test]
    fn the_base_follows_the_week_and_the_time() {
        let (levels, week, now) = (levels(d(200)), workdays(), Some(LocalTime::new(1, 7, 0)));
        assert_eq!(base(&levels, &week, now), (l(1), d(210), Source::Schedule));
        let noon = Some(LocalTime::new(1, 12, 0));
        assert_eq!(base(&levels, &week, noon), (Level::NORMAL, d(200), Source::Normal), "a half hour of Normal");
        assert_eq!(base(&levels, &week, None), (Level::NORMAL, d(200), Source::NoClock));
        assert_eq!(
            base(&levels, &Week::NORMAL, now),
            (Level::NORMAL, d(200), Source::Normal),
            "a week of Normal: one level all week"
        );
        let normal_alone = Levels::of(d(200), &[None; 7]);
        assert_eq!(
            base(&normal_alone, &week, now),
            (Level::NORMAL, d(200), Source::Normal),
            "a half hour of a level not in use"
        );
    }

    #[test]
    fn a_week_that_changes_nothing_needs_no_clock() {
        let normal_alone = Levels::of(d(200), &[None; 7]);
        assert_eq!(base(&levels(d(200)), &Week::NORMAL, None), (Level::NORMAL, d(200), Source::Normal));
        assert_eq!(
            base(&normal_alone, &workdays(), None),
            (Level::NORMAL, d(200), Source::Normal),
            "its levels are not in use"
        );
    }
}
