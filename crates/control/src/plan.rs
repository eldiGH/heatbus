//! What a room unit knows of its zone's week (§8.7; a proposal,
//! 31.12.2026): the zone's levels and its week, a copy its coordinator
//! writes to it, so that the glass can say when the week next changes and
//! what follows a hold, days ahead too.
//!
//! On the wire it is 92 registers: Normal's temperature, those of the
//! seven other levels ([`others_words`]), and the week's 84. They are
//! written in one request, and [`Plan::check`] tells which are held.
//!
//! The unit's own baseline is the temperature of the level in force, and
//! newer than the copy where the ring has just turned, so [`Plan::next`] and
//! [`Plan::value_after`] take it for that level, in each of its half
//! hours, as the coordinator will (§8.7). Between a level's first second and
//! the baseline that comes with it, a second or two, they are wrong.

use heatbus_protocol::crc::crc16;

use crate::DeciCelsius;
use crate::levels::{
    self, Change, HALF_HOUR_MIN, HALF_HOURS, HALF_HOURS_PER_DAY, LEVELS, Level, Levels, WEEK_WORDS, Week,
    others_from_words, others_words,
};
use crate::setpoint::{ABS_MAX, ABS_MIN, Policy};
use crate::time::LocalTime;

/// How many registers a plan takes.
pub const PLAN_WORDS: usize = LEVELS + WEEK_WORDS;

/// Some of a zone's levels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct LevelSet(u8);

impl LevelSet {
    /// No level.
    pub const NONE: LevelSet = LevelSet(0);

    /// `level` added.
    #[must_use]
    pub const fn with(self, level: Level) -> LevelSet {
        LevelSet(self.0 | 1 << level.number())
    }

    /// Whether `level` is one of them.
    pub const fn has(self, level: Level) -> bool {
        self.0 & 1 << level.number() != 0
    }
}

const _: () = assert!(LEVELS <= 8, "a level is a bit of a LevelSet");

/// The half hours a level applies in, by day, Monday first: a bit each,
/// 00:00 the lowest.
pub type Hours = [u64; HALF_HOURS / HALF_HOURS_PER_DAY];

/// A zone's levels and its week.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Plan {
    levels: Levels,
    week: Week,
}

impl Plan {
    /// Normal all week: the week of a unit that no zone regulates on, and
    /// of every unit while its coordinator does not know the time. Normal's
    /// temperature is of no matter, as the baseline stands for it.
    pub const FLAT: Plan = Plan { levels: Levels::DEFAULT, week: Week::NORMAL };

    /// `levels` and `week`.
    pub const fn new(levels: Levels, week: Week) -> Plan {
        Plan { levels, week }
    }

    /// The plan's registers.
    pub fn words(&self) -> [u16; PLAN_WORDS] {
        let mut words = [0; PLAN_WORDS];
        let (normal, rest) = words.split_at_mut(1);
        let (others, week) = rest.split_at_mut(LEVELS - 1);
        normal.copy_from_slice(&[self.levels.normal().0.cast_unsigned()]);
        others.copy_from_slice(&others_words(self.levels.others()));
        week.copy_from_slice(self.week.words());
        words
    }

    /// The plan of these registers, if they are as many as a plan takes, each
    /// level is a temperature or not in use, and each half hour names a level.
    pub fn from_words(words: &[u16]) -> Option<Plan> {
        let (&[normal], rest) = words.split_first_chunk()?;
        let (others, week) = rest.split_first_chunk()?;
        let normal = DeciCelsius(normal.cast_signed());
        (ABS_MIN..=ABS_MAX).contains(&normal).then_some(())?;
        let levels = Levels::of(normal, &others_from_words(others)?);
        Some(Plan { levels, week: Week::from_words(week.try_into().ok()?)? })
    }

    /// Which plan this is, as `week_check` tells it: the CRC-16 of its
    /// registers, never 0, which is no plan.
    pub fn check(&self) -> u16 {
        let mut bytes = [0; 2 * PLAN_WORDS];
        for (pair, word) in bytes.chunks_exact_mut(2).zip(self.words()) {
            pair.copy_from_slice(&word.to_be_bytes());
        }
        crc16(&bytes).max(1)
    }

    /// The week's next change after `now`, the level in force being at
    /// `baseline`, within the limits of `policy`: in how many seconds of
    /// the local clock, and to what; `None` where it never changes.
    pub fn next(&self, now: LocalTime, baseline: DeciCelsius, policy: &Policy) -> Option<(u32, DeciCelsius)> {
        let levels = self.at_baseline(now, baseline);
        levels::changes(&levels, &self.week, policy, now).next().map(|Change { in_s, value, .. }| (in_s, value))
    }

    /// What the week gives `after_s` seconds from `now`, the level in force
    /// being at `baseline`, within the limits of `policy`.
    pub fn value_after(&self, now: LocalTime, after_s: u32, baseline: DeciCelsius, policy: &Policy) -> DeciCelsius {
        let half_hours = now.week_second().saturating_add(after_s) / (60 * u32::from(HALF_HOUR_MIN));
        let level = self.week.level(usize::try_from(half_hours).unwrap_or(0));
        policy.clamp(self.at_baseline(now, baseline).value(level)).0
    }

    /// The levels that take turns in the week, those not in use counted as
    /// Normal, whose half hours theirs are; none where one applies all week.
    pub fn taking_turns(&self) -> LevelSet {
        let all =
            (0..HALF_HOURS).map(|h| self.levels.applying(self.week.level(h))).fold(LevelSet::NONE, LevelSet::with);
        if all.0.is_power_of_two() { LevelSet::NONE } else { all }
    }

    /// The half hours `level` applies in.
    pub fn hours(&self, level: Level) -> Hours {
        let mut hours = [0; HALF_HOURS / HALF_HOURS_PER_DAY];
        for (day, bits) in hours.iter_mut().enumerate() {
            for h in 0..HALF_HOURS_PER_DAY {
                let applies = self.levels.applying(self.week.level(day * HALF_HOURS_PER_DAY + h)) == level;
                *bits |= u64::from(applies) << h;
            }
        }
        hours
    }

    /// The level in force at `now`.
    pub fn in_force(&self, now: LocalTime) -> Level {
        self.levels.applying(self.week.at(now))
    }

    /// What `level` heats to, the one in force at `now` being at `baseline`,
    /// within the limits of `policy`.
    pub fn value(&self, level: Level, now: LocalTime, baseline: DeciCelsius, policy: &Policy) -> DeciCelsius {
        policy.clamp(self.at_baseline(now, baseline).value(level)).0
    }

    /// Gives `level` the temperature `value`, where it is in use: what a
    /// hand at the wall set and the copy does not show yet.
    pub fn set(&mut self, level: Level, value: DeciCelsius) {
        if self.levels.get(level).is_some() {
            // Out of the absolute range it is no level's.
            let _ = self.levels.set(level, value);
        }
    }

    /// The levels, with that in force at `now` at `baseline`.
    fn at_baseline(&self, now: LocalTime, baseline: DeciCelsius) -> Levels {
        let mut levels = self.levels;
        // A baseline is in the absolute range, as a level must be.
        let _ = levels.set(self.in_force(now), baseline);
        levels
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::levels::{HALF_HOURS_PER_DAY, Level};

    const fn d(v: i16) -> DeciCelsius {
        DeciCelsius(v)
    }

    /// Normal 20.0 °C; weekdays 06:30–08:00 at 21.0 °C and 22:00–24:00 at
    /// 18.0 °C.
    fn workdays() -> Plan {
        let mut week = Week::NORMAL;
        for day in 0..5 {
            let at = |half_hour: usize| day * HALF_HOURS_PER_DAY + half_hour;
            (at(13)..at(16)).for_each(|h| week.set(h, Level::new(1).unwrap()));
            (at(44)..at(48)).for_each(|h| week.set(h, Level::new(2).unwrap()));
        }
        Plan::new(Levels::of(d(200), &[Some(d(210)), Some(d(180)), None, None, None, None, None]), week)
    }

    const FRIDAY_NOON: LocalTime = LocalTime::new(4, 12, 0);

    #[test]
    fn it_tells_which_levels_take_turns_and_when_each_applies() {
        let level = |n| Level::new(n).unwrap();
        let shown = |plan: &Plan| Level::all().filter(|&l| plan.taking_turns().has(l)).map(Level::number).collect();
        let shown: &dyn Fn(&Plan) -> Vec<u8> = &shown;
        let plan = workdays();
        assert_eq!(shown(&plan), [0, 1, 2]);
        assert_eq!(plan.hours(level(1)), [0b111 << 13, 0b111 << 13, 0b111 << 13, 0b111 << 13, 0b111 << 13, 0, 0]);
        assert_eq!(plan.hours(level(2))[4], 0b1111 << 44);
        let day = (1 << 48) - 1;
        assert_eq!(plan.hours(Level::NORMAL)[4..], [day & !(0b111 << 13 | 0b1111 << 44), day, day]);

        // A level the zone does not have is Normal's.
        let without = Plan::new(Levels::of(d(200), &[Some(d(210)), None, None, None, None, None, None]), plan.week);
        assert_eq!(shown(&without), [0, 1]);
        assert_eq!(without.hours(Level::NORMAL)[4], day & !(0b111 << 13));

        // One level all week, Normal or another, takes no turns.
        assert_eq!(shown(&Plan::FLAT), []);
        let mut one = Week::NORMAL;
        (0..HALF_HOURS).for_each(|h| one.set(h, level(1)));
        assert_eq!(shown(&Plan::new(plan.levels, one)), []);
    }

    #[test]
    fn a_levels_value_is_the_baseline_while_it_is_in_force() {
        let level = |n| Level::new(n).unwrap();
        let mut plan = workdays();
        let value = |plan: &Plan, l| plan.value(l, FRIDAY_NOON, d(225), &Policy::DEFAULT);
        assert_eq!([0, 1, 2].map(|n| value(&plan, level(n))), [d(225), d(210), d(180)]);
        plan.set(level(2), d(190));
        plan.set(level(5), d(190));
        assert_eq!([2, 5].map(|n| value(&plan, level(n))), [d(190), d(225)], "one not in use stays so");
        let narrow = Policy::new(d(195), d(300), 0).unwrap();
        assert_eq!(plan.value(level(2), FRIDAY_NOON, d(225), &narrow), d(195), "within the limits");
    }

    #[test]
    fn its_registers_round_trip_and_its_check_tells_it_from_others() {
        let plan = workdays();
        let words = plan.words();
        assert_eq!((words[..4].to_vec(), words[8 + 3]), (vec![200, 210, 180, 0], 0x0111));
        assert_eq!(Plan::from_words(&words), Some(plan));
        assert_eq!(Plan::from_words(&Plan::FLAT.words()), Some(Plan::FLAT));
        assert_eq!(plan.check(), plan.check());
        assert_ne!(plan.check(), Plan::FLAT.check());
        assert_ne!(Plan::FLAT.check(), 0);
    }

    #[test]
    fn registers_that_are_no_plan_are_refused() {
        let good = workdays().words();
        assert_eq!(Plan::from_words(&good[1..]), None, "too few");
        for (at, bad) in [(0, 0), (0, 301), (1, 49), (40, 0x8000)] {
            let mut words = good;
            words[at] = bad;
            assert_eq!(Plan::from_words(&words), None, "{at}: {bad:#x}");
        }
    }

    #[test]
    fn what_comes_is_known_a_week_ahead() {
        let (plan, open) = (workdays(), Policy::DEFAULT);
        let after = |hours: u32| plan.value_after(FRIDAY_NOON, hours * 3600, d(200), &open);
        assert_eq!(plan.next(FRIDAY_NOON, d(200), &open), Some((10 * 3600, d(180))));
        assert_eq!([after(9), after(10), after(12), after(52)], [d(200), d(180), d(200), d(200)], "to Sunday 16:00");
        assert_eq!(after(2 * 24 + 19), d(210), "Monday 07:00");
        assert_eq!(after(24 * 24), d(200), "Monday noon, over three weeks on");
        assert_eq!(Plan::FLAT.next(FRIDAY_NOON, d(225), &open), None);
        assert_eq!(Plan::FLAT.value_after(FRIDAY_NOON, 1_000_000, d(225), &open), d(225), "the baseline for good");
    }

    #[test]
    fn the_baseline_is_the_level_in_forces_in_all_its_half_hours_and_limits_clamp() {
        let plan = workdays();
        let open = Policy::DEFAULT;
        assert_eq!(plan.value_after(FRIDAY_NOON, 48 * 3600, d(225), &open), d(225), "Normal, just turned to 22.5 °C");
        assert_eq!(plan.next(FRIDAY_NOON, d(180), &open).unwrap().0, 66 * 3600 + 1800, "22:00 changes nothing then");
        let narrow = Policy::new(d(190), d(205), 0).unwrap();
        assert_eq!(plan.next(FRIDAY_NOON, d(200), &narrow), Some((10 * 3600, d(190))));
        assert_eq!(plan.value_after(FRIDAY_NOON, 67 * 3600, d(200), &narrow), d(205));
    }
}
