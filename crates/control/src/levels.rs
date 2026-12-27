//! A room's levels and its week of them (§8.7; a proposal, 26.12.2026).
//!
//! A room has one to eight [`Levels`], temperatures, of which the first,
//! Normal, always exists, and a [`Week`] that says which level applies in
//! each of its 336 half hours, Monday 00:00–00:30 first, with no gaps. A new
//! room's week is all Normal: a plain thermostat. At most one change with an
//! end stands above the levels until its end and changes none of them.
//!
//! The week is kept as it travels: 4 bits a half hour, four half hours a
//! register, the earliest in the most significant bits, so 84 registers a
//! week and 12 a day. Of the sixteen numbers 4 bits hold, 0–7 are levels and
//! the rest are refused ([`Week::from_words`]).
//!
//! Evaluation is stateless, as the grid's is ([`crate::schedule`]): the
//! half hour of the local weekday and time. A half hour of a level that is
//! not in use applies Normal, and is named as Normal, so a week and levels that disagree still heat
//! the room; whoever removes a level also clears it from the week
//! ([`Week::clear`]). Without valid time the week cannot run and the room is
//! at Normal.
//!
//! Times ahead ([`changes`]) are counted on the local clock, so on the two
//! nights a year the clocks change they are an hour off until the change
//! has passed; the caller evaluates again as time goes on.
//!
//! Nothing uses this module yet: it stands beside [`crate::schedule`],
//! which it replaces once the coordinator keeps levels ([`from_grid`] turns
//! what a zone has into them).

use crate::DeciCelsius;
use crate::schedule::{self, CELL_MIN, CELLS, Grid};
use crate::setpoint::{ABS_MAX, ABS_MIN, Limit, Policy};
use crate::time::LocalTime;

/// The most levels a room has (owner, 26.12.2026: six or eight).
pub const LEVELS: usize = 8;
/// Half hours a week.
pub const HALF_HOURS: usize = CELLS;
/// Half hours a register holds.
const PER_WORD: usize = 4;
/// Registers a week takes: 84.
pub const WEEK_WORDS: usize = HALF_HOURS / PER_WORD;
/// Registers a day takes: 12.
pub const DAY_WORDS: usize = schedule::CELLS_PER_DAY / PER_WORD;
/// Seconds a half hour lasts.
const HALF_HOUR_S: u32 = CELL_MIN as u32 * 60;
/// The bit of each half hour that no level sets.
const NO_LEVEL_BITS: u16 = 0x8888;

const _: () = assert!(HALF_HOURS.is_multiple_of(PER_WORD) && WEEK_WORDS == 84 && DAY_WORDS == 12);
const _: () = assert!(LEVELS == 8, "a level is three of a half hour's four bits");

/// One of a room's levels, by its number: 0, Normal, to 7.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Level(u8);

impl Level {
    /// The first level, which every room has and a new week is made of.
    pub const NORMAL: Level = Level(0);

    /// The level of `number`, if there is one: 0 to 7.
    pub const fn new(number: u8) -> Option<Level> {
        if (number as usize) < LEVELS { Some(Level(number)) } else { None }
    }

    /// Its number, 0 to 7.
    pub const fn number(self) -> u8 {
        self.0
    }

    /// Every level, Normal first.
    pub fn all() -> impl Iterator<Item = Level> {
        (0u8..).take(LEVELS).map(Level)
    }
}

/// Why a level's temperature was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum LevelError {
    /// The temperature is outside the absolute range (§12.3).
    OutOfRange,
    /// Normal cannot be removed.
    Normal,
}

impl core::fmt::Display for LevelError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            LevelError::OutOfRange => "a level's temperature is outside 5.0 to 30.0 °C",
            LevelError::Normal => "the first level cannot be removed",
        })
    }
}

impl core::error::Error for LevelError {}

/// A room's levels: Normal's temperature, and that of each other level in
/// use. A level keeps its number, and so its colour, when another is
/// removed, so those in use need not be in a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Levels {
    normal: DeciCelsius,
    others: [Option<DeciCelsius>; LEVELS - 1],
}

impl Levels {
    /// Normal alone, at `normal`, which must lie in the absolute range.
    pub fn new(normal: DeciCelsius) -> Result<Levels, LevelError> {
        in_range(normal)?;
        Ok(Levels { normal, others: [None; LEVELS - 1] })
    }

    /// Normal's temperature.
    pub const fn normal(&self) -> DeciCelsius {
        self.normal
    }

    /// The temperature of `level`, if it is in use.
    pub fn get(&self, level: Level) -> Option<DeciCelsius> {
        match level.0.checked_sub(1) {
            None => Some(self.normal),
            Some(other) => self.others.get(usize::from(other)).copied().flatten(),
        }
    }

    /// The level that applies in a half hour of `level`: itself, or Normal
    /// where it is not in use. What applies is named by it, so that a
    /// change to the level in force never brings back one that was removed.
    pub fn applying(&self, level: Level) -> Level {
        if self.get(level).is_some() { level } else { Level::NORMAL }
    }

    /// What a half hour of `level` heats to, before the room's limits:
    /// Normal's temperature where the level is not in use.
    pub fn value(&self, level: Level) -> DeciCelsius {
        self.get(level).unwrap_or(self.normal)
    }

    /// Sets the temperature of `level`, which puts it in use.
    pub fn set(&mut self, level: Level, value: DeciCelsius) -> Result<(), LevelError> {
        in_range(value)?;
        match level.0.checked_sub(1).and_then(|other| self.others.get_mut(usize::from(other))) {
            None => self.normal = value,
            Some(slot) => *slot = Some(value),
        }
        Ok(())
    }

    /// Takes `level` out of use. Its half hours then apply Normal; the
    /// caller clears them from the week ([`Week::clear`]), or they come
    /// back with the level.
    pub fn remove(&mut self, level: Level) -> Result<(), LevelError> {
        let slot = level.0.checked_sub(1).and_then(|other| self.others.get_mut(usize::from(other)));
        *slot.ok_or(LevelError::Normal)? = None;
        Ok(())
    }

    /// The levels in use, Normal first, each with its temperature.
    pub fn in_use(&self) -> impl Iterator<Item = (Level, DeciCelsius)> + '_ {
        Level::all().filter_map(|level| Some((level, self.get(level)?)))
    }
}

/// `value`, if a level may have it.
fn in_range(value: DeciCelsius) -> Result<(), LevelError> {
    if value < ABS_MIN || value > ABS_MAX { Err(LevelError::OutOfRange) } else { Ok(()) }
}

/// A room's week: the level of each half hour, as its registers hold it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Week([u16; WEEK_WORDS]);

impl Week {
    /// Normal all week: a new room's.
    pub const NORMAL: Week = Week([0; WEEK_WORDS]);

    /// The week of these registers, if every half hour names a level.
    pub fn from_words(words: &[u16; WEEK_WORDS]) -> Option<Week> {
        words.iter().all(|w| w & NO_LEVEL_BITS == 0).then_some(Week(*words))
    }

    /// Its registers, Monday's first.
    pub const fn words(&self) -> &[u16; WEEK_WORDS] {
        &self.0
    }

    /// The level of `half_hour`, counted from Monday 00:00; one past the
    /// week's end is the next week's.
    pub const fn level(&self, half_hour: usize) -> Level {
        let (word, shift) = place(half_hour);
        // Three bits: no truncation.
        Level(((self.0[word] >> shift) & 0x7) as u8)
    }

    /// Paints `half_hour` with `level`, taking it from the level it had.
    pub const fn set(&mut self, half_hour: usize, level: Level) {
        let (word, shift) = place(half_hour);
        self.0[word] = self.0[word] & !(0xF << shift) | (level.0 as u16) << shift;
    }

    /// The level at `now`.
    pub fn at(&self, now: LocalTime) -> Level {
        self.level(schedule::cell_of(now))
    }

    /// Whether any half hour is of `level`.
    pub fn uses(&self, level: Level) -> bool {
        (0..HALF_HOURS).any(|half_hour| self.level(half_hour) == level)
    }

    /// Makes every half hour of `level` Normal: what removing a level does
    /// to the week (§8.7).
    pub fn clear(&mut self, level: Level) {
        for half_hour in 0..HALF_HOURS {
            if self.level(half_hour) == level {
                self.set(half_hour, Level::NORMAL);
            }
        }
    }
}

/// The register of `half_hour` and how far left its four bits stand in it.
const fn place(half_hour: usize) -> (usize, usize) {
    let half_hour = half_hour % HALF_HOURS;
    (half_hour / PER_WORD, 4 * (PER_WORD - 1 - half_hour % PER_WORD))
}

/// What sets a room's temperature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Source {
    /// The week: this level, in its half hour; Normal where the week
    /// names a level that is not in use ([`Levels::applying`]).
    Level(Level),
    /// The change with an end, above every level.
    Change,
    /// No valid time, so the week cannot run: Normal.
    NoClock,
}

/// What a room heats to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct InForce {
    /// The temperature, within the room's limits.
    pub value: DeciCelsius,
    /// What sets it.
    pub source: Source,
    /// The limit that changed it, if one did: the room cannot reach what
    /// its level or its change asks, which is shown so.
    pub limit: Option<Limit>,
}

/// What a room of `levels` and `week` heats to at `now` (`None` while the
/// time is not valid), within the limits of `policy`: the temperature of
/// `change`, the change with an end, while the caller finds it running;
/// else that of the week's level; else Normal.
pub fn in_force(
    levels: &Levels,
    week: &Week,
    change: Option<DeciCelsius>,
    policy: &Policy,
    now: Option<LocalTime>,
) -> InForce {
    let (raw, source) = match (change, now) {
        (Some(value), _) => (value, Source::Change),
        (None, Some(now)) => {
            let level = levels.applying(week.at(now));
            (levels.value(level), Source::Level(level))
        }
        (None, None) => (levels.normal, Source::NoClock),
    };
    let (value, limit) = policy.clamp(raw);
    InForce { value, source, limit }
}

/// One change of what the week asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Change {
    /// In how many seconds of the local clock: 1 to a week's.
    pub in_s: u32,
    /// The level that applies from then ([`Levels::applying`]).
    pub level: Level,
    /// Its temperature, within the room's limits.
    pub value: DeciCelsius,
}

/// The week's changes after `now`, in time order, up to this half hour a
/// week on: each half hour that begins with another temperature than the
/// one before it, as the limits of `policy` make them. A change of level
/// that leaves the temperature as it is is none, so a flat week, and one
/// whose levels the limits make equal, has no changes. The first is the
/// next change, and the temperature that applies at a later moment is that
/// of the last change before it; the level then is [`Week::at`]'s, as a
/// change of level between two of one temperature is not listed.
pub fn changes<'a>(
    levels: &'a Levels,
    week: &'a Week,
    policy: &'a Policy,
    now: LocalTime,
) -> impl Iterator<Item = Change> + 'a {
    let at = schedule::cell_of(now);
    let into_s = now.week_second() % HALF_HOUR_S;
    let value = move |half_hour: usize| policy.clamp(levels.value(week.level(half_hour))).0;
    let mut current = value(at);
    (1..=HALF_HOURS).zip(1u32..).filter_map(move |(step, steps)| {
        let v = value(at + step);
        if v == current {
            return None;
        }
        current = v;
        Some(Change { in_s: steps * HALF_HOUR_S - into_s, level: levels.applying(week.level(at + step)), value: v })
    })
}

/// The levels and the week of a zone whose grid is `grid` and whose manual
/// setpoint is `normal` (§8.2, §8.3): Normal is the manual setpoint, which
/// an empty cell was, and each other temperature in the grid becomes a
/// level, numbered as they first come in the week.
///
/// A grid of more temperatures than there are levels (a proposal,
/// 27.12.2026) keeps the seven that have the most half hours, the earlier
/// in the week of two that have as many, and each other half hour takes the
/// level nearest to its temperature, the lower-numbered of two as near.
///
/// A `normal` outside the absolute range is brought into it.
pub fn from_grid(grid: &Grid, normal: DeciCelsius) -> (Levels, Week) {
    let normal = DeciCelsius(normal.0.clamp(ABS_MIN.0, ABS_MAX.0));
    let mut levels = Levels { normal, others: [None; LEVELS - 1] };
    let temperature = |cell: u8| schedule::decode(cell).filter(|&v| v != normal);

    // How many half hours each temperature has, by its cell's byte.
    let mut counts = [0u16; 1 + schedule::MAX_CELL as usize];
    for &cell in &grid.0 {
        if temperature(cell).is_some() {
            counts[usize::from(cell)] += 1;
        }
    }
    // The temperatures in the order they first come, so that the first of
    // two with as many half hours is kept first. One is kept while fewer
    // than seven stand before it: those with more half hours, and those
    // kept already with as many.
    for &cell in &grid.0 {
        let Some(value) = temperature(cell).filter(|v| !levels.others.contains(&Some(*v))) else { continue };
        let count = kept_count(&counts, value);
        let Some(free) = levels.others.iter().position(Option::is_none) else { break };
        let more = counts.iter().filter(|&&c| c > count).count();
        let earlier = levels.others.iter().flatten().filter(|v| kept_count(&counts, **v) == count).count();
        if more + earlier < levels.others.len() {
            levels.others[free] = Some(value);
        }
    }

    let mut week = Week::NORMAL;
    for (half_hour, &cell) in grid.0.iter().enumerate() {
        let Some(value) = temperature(cell) else { continue };
        let nearest = levels.in_use().min_by_key(|&(_, v)| (v.0 - value.0).abs());
        week.set(half_hour, nearest.map_or(Level::NORMAL, |(level, _)| level));
    }
    (levels, week)
}

/// The half hours of the temperature `value` in `counts`.
fn kept_count(counts: &[u16], value: DeciCelsius) -> u16 {
    schedule::encode(value).and_then(|cell| counts.get(usize::from(cell)).copied()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::{CELLS_PER_DAY, encode};

    const fn d(v: i16) -> DeciCelsius {
        DeciCelsius(v)
    }

    const fn l(n: u8) -> Level {
        Level::new(n).unwrap()
    }

    /// The half hour of `hour:minute` on `day` (0 = Monday).
    const fn at(day: usize, hour: usize, minute: usize) -> usize {
        day * CELLS_PER_DAY + hour * 2 + minute / 30
    }

    /// Normal 20.0 °C, level 1 21.0 °C, level 2 18.0 °C.
    fn levels() -> Levels {
        let mut levels = Levels::new(d(200)).unwrap();
        levels.set(l(1), d(210)).unwrap();
        levels.set(l(2), d(180)).unwrap();
        levels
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

    fn open() -> Policy {
        Policy::DEFAULT
    }

    #[test]
    fn there_are_eight_levels_and_normal_is_the_first() {
        assert_eq!(
            (Level::new(0), Level::new(7).map(Level::number), Level::new(8)),
            (Some(Level::NORMAL), Some(7), None)
        );
        assert_eq!(Level::all().map(Level::number).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn a_level_is_in_use_once_set_and_normal_always_is() {
        let mut levels = Levels::new(d(200)).unwrap();
        assert_eq!((levels.get(Level::NORMAL), levels.get(l(3)), levels.value(l(3))), (Some(d(200)), None, d(200)));
        levels.set(l(3), d(170)).unwrap();
        levels.set(Level::NORMAL, d(205)).unwrap();
        assert_eq!(levels.in_use().collect::<Vec<_>>(), [(Level::NORMAL, d(205)), (l(3), d(170))]);
        assert_eq!(levels.remove(l(3)), Ok(()));
        assert_eq!((levels.get(l(3)), levels.value(l(3))), (None, d(205)), "its half hours apply Normal");
        assert_eq!(levels.remove(Level::NORMAL), Err(LevelError::Normal));
        assert_eq!(levels.normal(), d(205));
    }

    #[test]
    fn a_level_outside_the_absolute_range_is_refused() {
        assert_eq!(Levels::new(d(49)), Err(LevelError::OutOfRange));
        let mut levels = levels();
        assert_eq!(levels.set(l(1), d(301)), Err(LevelError::OutOfRange));
        assert_eq!(levels.set(l(1), d(i16::MIN)), Err(LevelError::OutOfRange), "no value, as it comes over the bus");
        assert_eq!(levels.get(l(1)), Some(d(210)), "left as it was");
        assert!(levels.set(l(7), d(50)).is_ok() && levels.set(l(7), d(300)).is_ok());
    }

    #[test]
    fn a_week_is_84_registers_of_four_half_hours_the_earliest_highest() {
        let mut week = Week::NORMAL;
        week.set(0, l(1));
        week.set(3, l(7));
        week.set(4, l(2));
        week.set(HALF_HOURS - 1, l(5));
        assert_eq!((week.words()[0], week.words()[1], week.words()[WEEK_WORDS - 1]), (0x1007, 0x2000, 0x0005));
        assert_eq!((week.level(0), week.level(1), week.level(3), week.level(4)), (l(1), Level::NORMAL, l(7), l(2)));
        assert_eq!(week.level(HALF_HOURS), l(1), "past the week's end is the next week's start");
        week.set(3, Level::NORMAL);
        assert_eq!(week.words()[0], 0x1000, "painting Normal erases");
        assert_eq!(Week::from_words(week.words()), Some(week));
        assert_eq!(at(1, 0, 0) / PER_WORD, DAY_WORDS, "Tuesday begins a register: a day is 12");
    }

    #[test]
    fn registers_that_name_no_level_are_refused() {
        let mut words = [0u16; WEEK_WORDS];
        assert_eq!(Week::from_words(&words), Some(Week::NORMAL), "an older device's gaps read 0: Normal all week");
        words[40] = 0x7777;
        assert!(Week::from_words(&words).is_some());
        for bad in [0x8000, 0x0900, 0x00F0, 0x000A] {
            words[40] = bad;
            assert_eq!(Week::from_words(&words), None, "{bad:#06x}");
        }
    }

    #[test]
    fn a_level_applies_in_its_half_hours() {
        let week = workdays();
        assert_eq!(week.at(LocalTime::new(1, 6, 29)), Level::NORMAL);
        assert_eq!(week.at(LocalTime::new(1, 6, 30)), l(1));
        assert_eq!(week.at(LocalTime::new(1, 7, 59)), l(1));
        assert_eq!(week.at(LocalTime::new(1, 8, 0)), Level::NORMAL);
        assert_eq!(week.at(LocalTime::new(4, 23, 59)), l(2));
        assert_eq!(week.at(LocalTime::new(6, 23, 59)), Level::NORMAL, "Sunday's last half hour");
    }

    #[test]
    fn a_level_removed_leaves_its_half_hours_normal() {
        let mut week = workdays();
        assert!(week.uses(l(1)) && week.uses(l(2)) && !week.uses(l(3)));
        week.clear(l(2));
        assert!(!week.uses(l(2)) && week.uses(l(1)));
        assert_eq!((week.at(LocalTime::new(0, 23, 0)), week.at(LocalTime::new(0, 7, 0))), (Level::NORMAL, l(1)));
    }

    #[test]
    fn the_week_sets_the_temperature_and_a_change_with_an_end_stands_above_it() {
        let (levels, week, policy) = (levels(), workdays(), open());
        let tuesday_7 = Some(LocalTime::new(1, 7, 0));
        assert_eq!(
            in_force(&levels, &week, None, &policy, tuesday_7),
            InForce { value: d(210), source: Source::Level(l(1)), limit: None }
        );
        assert_eq!(
            in_force(&levels, &week, None, &policy, Some(LocalTime::new(1, 12, 0))),
            InForce { value: d(200), source: Source::Level(Level::NORMAL), limit: None }
        );
        assert_eq!(
            in_force(&levels, &week, Some(d(160)), &policy, tuesday_7),
            InForce { value: d(160), source: Source::Change, limit: None }
        );
        assert_eq!(
            in_force(&levels, &week, None, &policy, None),
            InForce { value: d(200), source: Source::NoClock, limit: None },
            "without the time every room is at Normal"
        );
        assert_eq!(
            in_force(&levels, &week, Some(d(160)), &policy, None).source,
            Source::Change,
            "a change its unit counts down needs no clock"
        );
    }

    #[test]
    fn the_rooms_limits_clamp_a_level_and_a_change_and_say_so() {
        let (levels, week) = (levels(), workdays());
        let narrow = Policy::new(d(190), d(205), 0).unwrap();
        let tuesday_7 = Some(LocalTime::new(1, 7, 0));
        assert_eq!(
            in_force(&levels, &week, None, &narrow, tuesday_7),
            InForce { value: d(205), source: Source::Level(l(1)), limit: Some(Limit::Max) }
        );
        assert_eq!(
            in_force(&levels, &week, Some(d(120)), &narrow, tuesday_7),
            InForce { value: d(190), source: Source::Change, limit: Some(Limit::Min) }
        );
    }

    #[test]
    fn a_half_hour_of_a_level_not_in_use_applies_normal() {
        let mut levels = levels();
        levels.remove(l(1)).unwrap();
        let now = LocalTime::new(1, 7, 0);
        assert_eq!(
            in_force(&levels, &workdays(), None, &open(), Some(now)),
            InForce { value: d(200), source: Source::Level(Level::NORMAL), limit: None },
            "and Normal is named, so that whoever changes the level in force changes Normal"
        );
        assert_eq!(
            changes(&levels, &workdays(), &open(), now).next(),
            Some(Change { in_s: 15 * 3600, level: l(2), value: d(180) }),
            "08:00 changes nothing: 22:00 is next"
        );
        levels.remove(l(2)).unwrap();
        levels.set(l(1), d(210)).unwrap();
        assert_eq!(
            changes(&levels, &workdays(), &open(), LocalTime::new(1, 6, 0)).map(|c| c.level).collect::<Vec<_>>()[..3],
            [l(1), Level::NORMAL, l(1)],
            "Tuesday's night of a level not in use is no change, and names no level"
        );
        let mut week = workdays();
        week.set(at(1, 8, 0), l(5));
        assert_eq!(
            changes(&levels, &week, &open(), LocalTime::new(1, 7, 0)).next(),
            Some(Change { in_s: 3600, level: Level::NORMAL, value: d(200) }),
            "a change into a level not in use is one to Normal"
        );
    }

    #[test]
    fn the_changes_ahead_run_a_week_in_time_order() {
        let (levels, week, policy) = (levels(), workdays(), open());
        let now = LocalTime { weekday: 1, minute: 5 * 60 + 10, second: 20 };
        let all: Vec<_> = changes(&levels, &week, &policy, now).collect();
        assert_eq!(
            all[..4],
            [
                Change { in_s: 4_780, level: l(1), value: d(210) },
                Change { in_s: 10_180, level: Level::NORMAL, value: d(200) },
                Change { in_s: 60_580, level: l(2), value: d(180) },
                Change { in_s: 67_780, level: Level::NORMAL, value: d(200) },
            ],
            "Tuesday 05:10:20: 06:30, 08:00, 22:00, Wednesday 00:00"
        );
        assert_eq!(all.len(), 20, "four a working day");
        assert!(all.windows(2).all(|w| w[0].in_s < w[1].in_s));
        assert_eq!(all[19].in_s, 6 * 86_400 + 67_780, "the last is Monday's midnight");

        let saturday = LocalTime::new(5, 12, 0);
        assert_eq!(
            changes(&levels, &week, &policy, saturday).next(),
            Some(Change { in_s: 42 * 3600 + 1800, level: l(1), value: d(210) }),
            "Monday 06:30, more than a day ahead"
        );
    }

    #[test]
    fn a_week_of_one_temperature_has_no_changes() {
        let now = LocalTime::new(1, 5, 10);
        assert_eq!(changes(&levels(), &Week::NORMAL, &open(), now).next(), None);
        let flat = Policy::new(d(190), d(190), 0).unwrap();
        assert_eq!(changes(&levels(), &workdays(), &flat, now).next(), None, "limits of one temperature");
        let mut same = levels();
        same.set(l(1), d(200)).unwrap();
        assert_eq!(
            changes(&same, &workdays(), &open(), now).next().map(|c| c.level),
            Some(l(2)),
            "a level at Normal's temperature is no change"
        );
    }

    #[test]
    fn one_half_hour_a_week_comes_round_again() {
        let mut week = Week::NORMAL;
        week.set(at(2, 10, 0), l(1));
        let inside = LocalTime::new(2, 10, 10);
        assert_eq!(
            changes(&levels(), &week, &open(), inside).collect::<Vec<_>>(),
            [
                Change { in_s: 20 * 60, level: Level::NORMAL, value: d(200) },
                Change { in_s: 7 * 86_400 - 10 * 60, level: l(1), value: d(210) },
            ]
        );
        let sunday_night = LocalTime::new(6, 23, 45);
        week.set(0, l(2));
        assert_eq!(
            changes(&levels(), &week, &open(), sunday_night).next(),
            Some(Change { in_s: 15 * 60, level: l(2), value: d(180) }),
            "across the week's end"
        );
    }

    /// The old workdays grid: 21.0 °C in the morning, 18.0 °C at night.
    fn grid() -> Grid {
        let mut g = Grid::EMPTY;
        for day in 0..5 {
            g.0[at(day, 6, 30)..at(day, 8, 0)].fill(encode(d(210)).unwrap());
            g.0[at(day, 22, 0)..at(day + 1, 0, 0)].fill(encode(d(180)).unwrap());
        }
        g
    }

    #[test]
    fn a_grid_becomes_levels_in_the_order_its_temperatures_first_come() {
        let (made, week) = from_grid(&grid(), d(200));
        assert_eq!((made, week), (levels(), workdays()));
        assert_eq!(from_grid(&Grid::EMPTY, d(215)), (Levels::new(d(215)).unwrap(), Week::NORMAL));
    }

    #[test]
    fn a_cell_at_the_manual_setpoint_or_reserved_is_normal() {
        let mut g = grid();
        g.0[at(5, 9, 0)] = encode(d(200)).unwrap();
        g.0[at(5, 10, 0)] = 252;
        assert_eq!(from_grid(&g, d(200)), (levels(), workdays()));
        let (made, week) = from_grid(&g, d(400));
        assert_eq!(made.normal(), d(300), "a manual setpoint out of range is brought in");
        assert_eq!((made.get(l(1)), made.get(l(3)), week.level(at(5, 9, 0))), (Some(d(210)), Some(d(200)), l(3)));
    }

    #[test]
    fn every_half_hour_heats_to_what_its_cell_did_while_the_levels_suffice() {
        let mut g = Grid::EMPTY;
        // Seven temperatures beside the manual setpoint, scattered.
        for (i, cell) in g.0.iter_mut().enumerate() {
            let value = [d(150), d(160), d(170), d(180), d(190), d(200), d(210), d(220)][i * 5 % 8];
            *cell = if i % 3 == 0 { schedule::EMPTY } else { encode(value).unwrap() };
        }
        let (made, week) = from_grid(&g, d(200));
        assert_eq!(made.in_use().count(), LEVELS);
        for (half_hour, &cell) in g.0.iter().enumerate() {
            assert_eq!(made.value(week.level(half_hour)), schedule::decode(cell).unwrap_or(d(200)), "{half_hour}");
        }
    }

    #[test]
    fn a_grid_of_too_many_temperatures_keeps_the_most_used_and_the_rest_go_to_the_nearest() {
        let mut g = Grid::EMPTY;
        // Nine temperatures, 15.0 to 23.0 °C: the n-th has n + 2 half hours, but 19.0 and 23.0 one each.
        let mut next = 0;
        for (n, value) in (150..=230).step_by(10).enumerate() {
            let many = if value == 190 || value == 230 { 1 } else { n + 2 };
            g.0[next..next + many].fill(encode(d(value)).unwrap());
            next += many + 1;
        }
        let (made, week) = from_grid(&g, d(100));
        assert_eq!(
            made.in_use().map(|(_, v)| v.0).collect::<Vec<_>>(),
            [100, 150, 160, 170, 180, 200, 210, 220],
            "19.0 and 23.0 have the fewest half hours"
        );
        let level_of = |value: i16| week.level(g.0.iter().position(|&c| c == encode(d(value)).unwrap()).unwrap());
        assert_eq!(made.value(level_of(230)), d(220), "the nearest kept");
        assert_eq!(made.value(level_of(190)), d(180), "as near to 18.0 as to 20.0: the lower-numbered level");
        assert_eq!(made.value(level_of(170)), d(170));
        assert_eq!(week.level(2), Level::NORMAL, "an empty cell between them");
    }

    #[test]
    fn of_two_temperatures_with_as_many_half_hours_the_earlier_is_kept() {
        let mut g = Grid::EMPTY;
        // Eight temperatures of one half hour each.
        for (i, value) in (150..=220).step_by(10).enumerate() {
            g.0[i * 7] = encode(d(value)).unwrap();
        }
        let (made, week) = from_grid(&g, d(100));
        assert_eq!(made.in_use().map(|(_, v)| v.0).collect::<Vec<_>>(), [100, 150, 160, 170, 180, 190, 200, 210]);
        assert_eq!(made.value(week.level(7 * 7)), d(210), "22.0, the last to come, goes to 21.0");
    }
}
