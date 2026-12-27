//! The weekly grid (§8.2) and a zone's base (§8.3).
//!
//! A zone's week is 336 half-hour cells, Monday 00:00–00:30 first, one byte
//! each: 0–250 is 5.0–30.0 °C in 0.1 °C steps, and [`EMPTY`] is the zone's
//! manual setpoint, its normal temperature (owner, 15.12.2026: what a grid
//! shows is what applies, and a schedule is "normal, except…"). A full grid
//! is the classic schedule; an empty one is the manual setpoint all week.
//!
//! Evaluation is stateless: the cell of the local weekday and time. Safe
//! every tick and after a reset, and summer time needs nothing special
//! (§8.1): on the spring day the 02:00–03:00 cells never apply, in autumn
//! they apply twice.
//!
//! The base (§8.3) is what a zone heats to when nothing is held: in Manual
//! its manual setpoint; in Auto the current cell's value, or the manual
//! setpoint where the cell is empty or the time is not valid (§10.4 level
//! 4).
//!
//! The schedule ahead (§8.6) is the next changes of an Auto zone's base,
//! which the coordinator writes to the zone's room unit
//! (`ahead_1_time`…`ahead_7_value`), so that the glass can say what
//! follows a hold and when the next change comes, and a change for good at
//! the wall can last until it ([`Ahead`]).

use crate::DeciCelsius;
use crate::time::{LocalTime, MINUTES_PER_WEEK};

/// Cells a day: half hours (§8.2; owner, 15.12.2026).
pub const CELLS_PER_DAY: usize = 48;
/// Cells a week.
pub const CELLS: usize = 7 * CELLS_PER_DAY;
/// Minutes a cell lasts.
pub const CELL_MIN: u16 = 30;
/// A cell of no value: the zone's manual setpoint.
pub const EMPTY: u8 = 0xFF;
/// The highest cell that holds a value: 30.0 °C.
pub const MAX_CELL: u8 = 250;
/// The value of cell 0: 5.0 °C, the bottom of the absolute range (§12.3).
const ZERO: i16 = 50;

/// One cell's value, if it holds one: `None` for [`EMPTY`], and for the
/// reserved 251–254, which evaluation skips as empty.
pub const fn decode(cell: u8) -> Option<DeciCelsius> {
    // u8 → i16 widens; `From` is not const.
    if cell <= MAX_CELL { Some(DeciCelsius(ZERO + cell as i16)) } else { None }
}

/// The cell holding `value`, if it lies in the absolute range.
pub const fn encode(value: DeciCelsius) -> Option<u8> {
    let cell = value.0.saturating_sub(ZERO);
    if cell < 0 || cell > MAX_CELL as i16 {
        return None;
    }
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "0 to 250")]
    Some(cell as u8)
}

/// Whether a written cell is one the grid takes: a value or [`EMPTY`].
pub const fn valid(cell: u8) -> bool {
    cell <= MAX_CELL || cell == EMPTY
}

/// A zone's week.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Grid(pub [u8; CELLS]);

impl Grid {
    /// Nothing scheduled.
    pub const EMPTY: Grid = Grid([EMPTY; CELLS]);

    /// Whether no cell holds a value.
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|&c| decode(c).is_none())
    }

    /// The value at `now`: the cell's, or `None` where it is empty.
    pub fn value(&self, now: LocalTime) -> Option<DeciCelsius> {
        decode(self.0[cell_of(now)])
    }
}

/// The cell of a local time.
pub(crate) fn cell_of(now: LocalTime) -> usize {
    usize::try_from(now.week_minute() / u32::from(CELL_MIN)).map_or(0, |c| c % CELLS)
}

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
    /// No change known: a Manual zone, an Auto zone with none in the next
    /// 24 h, no valid time, or a unit that has not been told.
    pub const NONE: Ahead = Ahead([None; AHEAD]);

    /// The next changes after `now` of the base of an Auto zone with `grid`
    /// and `manual`, each value as `clamp` makes it (the zone's limits): a
    /// cell that leaves the clamped value as it is is no change.
    pub fn of(grid: &Grid, manual: DeciCelsius, clamp: impl Fn(DeciCelsius) -> DeciCelsius, now: LocalTime) -> Ahead {
        let at = cell_of(now);
        let value = |cell: usize| clamp(decode(grid.0[cell % CELLS]).unwrap_or(manual));
        let mut current = value(at);
        let mut list = Ahead::NONE;
        let mut slots = list.0.iter_mut();
        // Cells 1 to 48 ahead start within 24 h of any moment in this one.
        for cell in at + 1..=at + CELLS_PER_DAY {
            let v = value(cell);
            if v == current {
                continue;
            }
            current = v;
            let Some(slot) = slots.next() else { break };
            let minute = u16::try_from(cell % CELLS).map_or(0, |c| c * CELL_MIN);
            *slot = Some(Change { minute, value: v });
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
            *slot =
                (u32::from(minute) < MINUTES_PER_WEEK && encode(value).is_some()).then_some(Change { minute, value });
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

/// A zone's mode (§8.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ZoneMode {
    /// The grid sets the base.
    Auto,
    /// The manual setpoint is the base; the grid is kept, not followed.
    Manual,
}

/// Where a base comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Source {
    /// The manual setpoint: Manual, or Auto in an empty cell.
    Manual,
    /// The grid.
    Schedule,
    /// Auto without valid time: the manual setpoint.
    NoClock,
}

/// The base of a zone in `mode` at `now` (`None` while the time is not
/// valid), and where it comes from.
pub fn base(mode: ZoneMode, grid: &Grid, manual: DeciCelsius, now: Option<LocalTime>) -> (DeciCelsius, Source) {
    match (mode, now) {
        (ZoneMode::Manual, _) => (manual, Source::Manual),
        (ZoneMode::Auto, None) => (manual, Source::NoClock),
        (ZoneMode::Auto, Some(now)) => grid.value(now).map_or((manual, Source::Manual), |v| (v, Source::Schedule)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn d(v: i16) -> DeciCelsius {
        DeciCelsius(v)
    }

    /// The cell of `hour:minute` on `day` (0 = Monday).
    const fn at(day: usize, hour: usize, minute: usize) -> usize {
        day * CELLS_PER_DAY + hour * 2 + minute / 30
    }

    /// Weekdays 06:30–08:00 21.0 °C and 22:00–24:00 18.0 °C; the rest
    /// empty.
    fn workdays() -> Grid {
        let mut g = Grid::EMPTY;
        for day in 0..5 {
            g.0[at(day, 6, 30)..at(day, 8, 0)].fill(encode(d(210)).unwrap());
            g.0[at(day, 22, 0)..at(day + 1, 0, 0)].fill(encode(d(180)).unwrap());
        }
        g
    }

    #[test]
    fn cells_cover_the_absolute_range() {
        assert_eq!((decode(0), decode(MAX_CELL), decode(251), decode(EMPTY)), (Some(d(50)), Some(d(300)), None, None));
        assert_eq!((encode(d(49)), encode(d(50)), encode(d(215)), encode(d(301))), (None, Some(0), Some(165), None));
        assert_eq!((encode(d(i16::MIN)), encode(d(i16::MAX))), (None, None), "no value, as it comes over the bus");
        assert!(valid(0) && valid(MAX_CELL) && valid(EMPTY) && !valid(251) && !valid(254));
    }

    #[test]
    fn a_cell_applies_for_its_half_hour_and_an_empty_one_is_none() {
        let g = workdays();
        assert_eq!(g.value(LocalTime::new(1, 6, 29)), None, "Tuesday before 06:30: the manual setpoint");
        assert_eq!(g.value(LocalTime::new(1, 6, 30)), Some(d(210)));
        assert_eq!(g.value(LocalTime::new(1, 7, 59)), Some(d(210)));
        assert_eq!(g.value(LocalTime::new(1, 8, 0)), None);
        assert_eq!(g.value(LocalTime::new(4, 23, 59)), Some(d(180)));
        assert!(Grid::EMPTY.is_empty() && !g.is_empty());
    }

    /// The workdays' list at `now`, unclamped, with a normal of `manual`.
    fn ahead(now: LocalTime, manual: DeciCelsius) -> Ahead {
        Ahead::of(&workdays(), manual, |v| v, now)
    }

    #[test]
    fn the_list_ahead_holds_a_days_changes_counting_empty_cells_as_the_manual_setpoint() {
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
        assert_eq!(Ahead::of(&Grid::EMPTY, d(200), |v| v, now), Ahead::NONE);
    }

    #[test]
    fn a_change_that_leaves_the_clamped_value_as_it_is_is_none() {
        let now = LocalTime::new(1, 5, 10);
        let list = Ahead::of(&workdays(), d(200), |v| v.min(d(200)), now);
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
        let mut busy = Grid::EMPTY;
        for (i, cell) in busy.0.iter_mut().enumerate() {
            *cell = encode(if i % 2 == 0 { d(190) } else { d(210) }).unwrap();
        }
        let now = LocalTime::new(0, 0, 0);
        let full = Ahead::of(&busy, d(200), |v| v, now);
        assert_eq!(full.upcoming(now).count(), AHEAD);
        assert_eq!(full.value_after(now, 3 * 3600 + 1800, d(190)), Some(d(210)), "the seventh change, 03:30");
        assert_eq!(full.value_after(now, 3 * 3600 + 1801, d(190)), None, "after it, the list cannot say");
    }

    #[test]
    fn the_base_follows_the_mode_the_grid_and_the_time() {
        let (g, manual, now) = (workdays(), d(200), Some(LocalTime::new(1, 7, 0)));
        assert_eq!(base(ZoneMode::Auto, &g, manual, now), (d(210), Source::Schedule));
        let noon = Some(LocalTime::new(1, 12, 0));
        assert_eq!(base(ZoneMode::Auto, &g, manual, noon), (d(200), Source::Manual), "an empty cell");
        assert_eq!(base(ZoneMode::Auto, &g, manual, None), (d(200), Source::NoClock));
        assert_eq!(base(ZoneMode::Manual, &g, manual, now), (d(200), Source::Manual));
        assert_eq!(
            base(ZoneMode::Auto, &Grid::EMPTY, manual, now),
            (d(200), Source::Manual),
            "an empty grid: the manual setpoint all week"
        );
    }
}
