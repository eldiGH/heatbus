//! A zone's base (§8.7) and the schedule ahead (§8.6).
//!
//! The base is what a zone heats to when nothing is held: what its week of
//! levels gives ([`crate::levels`]), which is Normal while the time is not
//! valid (§10.4 level 4). A zone has no modes: one that keeps one
//! temperature has a week of one level.
//!
//! The schedule ahead is the next changes of a zone's base, which
//! the coordinator writes to the zone's room unit
//! (`ahead_1_time`…`ahead_7_value`), so that the glass can say what
//! follows a hold and when the next change comes, and a change for good at
//! the wall can last until it ([`Ahead`]).

use crate::DeciCelsius;
use crate::levels::{self, Level, Levels, Week};
use crate::setpoint::{ABS_MAX, ABS_MIN, Policy};
use crate::time::{LocalTime, MINUTES_PER_WEEK};

/// Changes the schedule ahead holds.
pub const AHEAD: usize = 7;
/// How far ahead it looks, in seconds: 24 h (§8.6). A change further ahead
/// of the unit's clock has passed.
pub const HORIZON_S: u32 = 86_400;
/// Seconds a week.
const WEEK_S: u32 = 7 * 86_400;

/// One change of a zone's base.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Change {
    /// When: the local minute of the week, Monday 00:00 = 0.
    pub minute: u16,
    /// The base from then.
    pub value: DeciCelsius,
}

/// The schedule ahead (§8.6; a proposal, 15.12.2026): the next changes of
/// a zone's base within [`HORIZON_S`], at most [`AHEAD`], in time order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Ahead([Option<Change>; AHEAD]);

impl Ahead {
    /// No change known: a zone with none in the next 24 h, no valid time,
    /// or a unit that has not been told.
    pub const NONE: Ahead = Ahead([None; AHEAD]);

    /// The next changes after `now` of the base of a zone with
    /// `levels` and `week`, each value within the limits of `policy`: a
    /// half hour that leaves the value as it is is no change.
    pub fn of(levels: &Levels, week: &Week, policy: &Policy, now: LocalTime) -> Ahead {
        let mut list = Ahead::NONE;
        // A change within 24 h begins one of the next 48 half hours.
        let day = levels::changes(levels, week, policy, now).take_while(|change| change.in_s <= HORIZON_S);
        for (slot, change) in list.0.iter_mut().zip(day) {
            let minute = (now.week_second() + change.in_s) / 60 % MINUTES_PER_WEEK;
            *slot = Some(Change { minute: u16::try_from(minute).unwrap_or(0), value: change.value });
        }
        list
    }

    /// The registers' words, a change's minute then its value; an empty
    /// entry is both registers' "not available".
    pub fn words(&self) -> [u16; 2 * AHEAD] {
        let mut words = [0; 2 * AHEAD];
        for (pair, change) in words.chunks_exact_mut(2).zip(self.0) {
            let (minute, value) = change.map_or((NO_MINUTE, NO_VALUE), |c| (c.minute, c.value.0.cast_unsigned()));
            pair.copy_from_slice(&[minute, value]);
        }
        words
    }

    /// From the registers' words: an entry with both set, in range.
    pub fn from_words(words: &[u16; 2 * AHEAD]) -> Ahead {
        let mut list = Ahead::NONE;
        for (slot, pair) in list.0.iter_mut().zip(words.chunks_exact(2)) {
            let (minute, value) = (pair[0], DeciCelsius(pair[1].cast_signed()));
            *slot = (u32::from(minute) < MINUTES_PER_WEEK && value >= ABS_MIN && value <= ABS_MAX)
                .then_some(Change { minute, value });
        }
        list
    }

    /// The changes still ahead of `now`, each in how many seconds and to
    /// what, in time order. A change more than [`HORIZON_S`] ahead has
    /// passed: the list is a day's, and the coordinator rewrites it as
    /// changes pass.
    pub fn upcoming(&self, now: LocalTime) -> impl Iterator<Item = (u32, DeciCelsius)> + '_ {
        let now_s = now.week_second();
        self.0.iter().flatten().filter_map(move |c| {
            let in_s = (u32::from(c.minute) * 60 + WEEK_S - now_s) % WEEK_S;
            (in_s > 0 && in_s <= HORIZON_S).then_some((in_s, c.value))
        })
    }

    /// The next change: in how many seconds, and to what.
    pub fn next(&self, now: LocalTime) -> Option<(u32, DeciCelsius)> {
        self.upcoming(now).next()
    }

    /// The base `after_s` seconds from `now`, the base now being `base`;
    /// `None` where the list cannot say: past its horizon, or past the last
    /// entry of a full list, after which more changes may come.
    pub fn value_after(&self, now: LocalTime, after_s: u32, base: DeciCelsius) -> Option<DeciCelsius> {
        let (mut value, mut last_s) = (base, 0);
        for (in_s, v) in self.upcoming(now) {
            if in_s > after_s {
                return Some(value);
            }
            (value, last_s) = (v, in_s);
        }
        let full = self.0.iter().all(Option::is_some);
        (after_s <= HORIZON_S && (!full || after_s == last_s)).then_some(value)
    }
}

/// An empty entry's minute, `ahead_N_time`'s "not available".
const NO_MINUTE: u16 = 0xFFFF;
/// An empty entry's value, `ahead_N_value`'s "not available".
const NO_VALUE: u16 = 0x8000;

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

    /// The workdays' list at `now`, unclamped, with Normal at `normal`.
    fn ahead(now: LocalTime, normal: DeciCelsius) -> Ahead {
        Ahead::of(&levels(normal), &workdays(), &Policy::DEFAULT, now)
    }

    #[test]
    fn the_list_ahead_holds_a_days_changes_from_normal_and_back() {
        let now = LocalTime::new(1, 5, 10);
        let list = ahead(now, d(200));
        assert_eq!(
            list.upcoming(now).collect::<Vec<_>>(),
            [(4_800, d(210)), (10_200, d(200)), (60_600, d(180)), (67_800, d(200))],
            "Tuesday 05:10: 06:30, 08:00 back to normal, 22:00, Wednesday 00:00; Wednesday 06:30 is past 24 h"
        );
        assert_eq!(list.next(now), Some((4_800, d(210))));
        let normal_18 = ahead(LocalTime::new(1, 12, 0), d(180));
        assert_eq!(normal_18.next(LocalTime::new(1, 12, 0)), Some((18 * 3600 + 1800, d(210))), "22:00 repeats 18.0");
        assert_eq!(ahead(LocalTime::new(5, 12, 0), d(200)), Ahead::NONE, "Saturday noon: nothing within a day");
        assert_eq!(Ahead::of(&levels(d(200)), &Week::NORMAL, &Policy::DEFAULT, now), Ahead::NONE);
    }

    #[test]
    fn a_change_that_leaves_the_clamped_value_as_it_is_is_none() {
        let now = LocalTime::new(1, 5, 10);
        let capped = Policy::new(d(50), d(200), 0).unwrap();
        let list = Ahead::of(&levels(d(200)), &workdays(), &capped, now);
        assert_eq!(list.upcoming(now).collect::<Vec<_>>(), [(60_600, d(180)), (67_800, d(200))]);
    }

    #[test]
    fn a_change_passed_drops_out_and_its_words_round_trip() {
        let written = LocalTime::new(1, 5, 10);
        let list = ahead(written, d(200));
        let later = LocalTime::new(1, 7, 0);
        assert_eq!(list.next(later), Some((3_600, d(200))), "06:30 has passed: 08:00 in an hour");
        assert_eq!(Ahead::from_words(&list.words()), list);
        assert_eq!(Ahead::from_words(&[0; 2 * AHEAD]), Ahead::NONE, "an older unit's gaps read 0: no entry");
        assert_eq!(Ahead::from_words(&Ahead::NONE.words()), Ahead::NONE);
        assert_eq!(&Ahead::NONE.words()[..2], [0xFFFF, 0x8000]);
    }

    #[test]
    fn what_follows_a_hold_is_known_to_the_lists_last_entry_when_it_is_full() {
        let now = LocalTime::new(1, 5, 10);
        let list = ahead(now, d(200));
        let after = |s| list.value_after(now, s, d(200));
        assert_eq!((after(4_799), after(4_800), after(7_200)), (Some(d(200)), Some(d(210)), Some(d(210))));
        assert_eq!(after(12 * 3600), Some(d(200)), "past 08:00, before 22:00");
        assert_eq!(after(HORIZON_S + 1), None, "past the day the list covers");

        // Every half hour alternating: seven changes fill the list in 3.5 h.
        let mut busy = Week::NORMAL;
        (0..levels::HALF_HOURS).step_by(2).for_each(|h| busy.set(h, l(1)));
        let now = LocalTime::new(0, 0, 0);
        let full = Ahead::of(&levels(d(190)), &busy, &Policy::DEFAULT, now);
        assert_eq!(full.upcoming(now).count(), AHEAD);
        assert_eq!(full.value_after(now, 3 * 3600 + 1800, d(210)), Some(d(190)), "the seventh change, 03:30");
        assert_eq!(full.value_after(now, 3 * 3600 + 1801, d(210)), None, "after it, the list cannot say");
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
