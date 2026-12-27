//! The weekly grid of the releases before levels (§8.2), kept to read
//! what such a release stored: a zone's week as 336 half-hour cells,
//! Monday 00:00–00:30 first, one byte each, 0–250 being 5.0–30.0 °C in
//! 0.1 °C steps and [`EMPTY`] the zone's manual setpoint.
//!
//! [`from_grid`] turns one into the zone's levels and its week
//! ([`crate::levels`]), which a coordinator does once, when it reads a zone
//! stored with a grid. Nothing writes a grid any more, and this module goes
//! with the last release that could have stored one.

use crate::DeciCelsius;
use crate::levels::{HALF_HOURS, LEVELS, Level, Levels, Week};
use crate::setpoint::{ABS_MAX, ABS_MIN};

/// Cells a week: one a half hour.
pub const CELLS: usize = HALF_HOURS;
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
    let mut others = [None; LEVELS - 1];
    let temperature = |cell: u8| decode(cell).filter(|&v| v != normal);

    // How many half hours each temperature has, by its cell's byte.
    let mut counts = [0u16; 1 + MAX_CELL as usize];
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
        let Some(value) = temperature(cell).filter(|v| !others.contains(&Some(*v))) else { continue };
        let count = kept_count(&counts, value);
        let Some(free) = others.iter().position(Option::is_none) else { break };
        let more = counts.iter().filter(|&&c| c > count).count();
        let earlier = others.iter().flatten().filter(|v| kept_count(&counts, **v) == count).count();
        if more + earlier < others.len() {
            others[free] = Some(value);
        }
    }

    let levels = Levels::of(normal, &others);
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
    encode(value).and_then(|cell| counts.get(usize::from(cell)).copied()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::levels::HALF_HOURS_PER_DAY;

    const fn d(v: i16) -> DeciCelsius {
        DeciCelsius(v)
    }

    const fn l(n: u8) -> Level {
        Level::new(n).unwrap()
    }

    /// The half hour of `hour:minute` on `day` (0 = Monday).
    const fn at(day: usize, hour: usize, minute: usize) -> usize {
        day * HALF_HOURS_PER_DAY + hour * 2 + minute / 30
    }

    /// Normal 20.0 °C, level 1 21.0 °C, level 2 18.0 °C.
    fn levels() -> Levels {
        Levels::of(d(200), &[Some(d(210)), Some(d(180)), None, None, None, None, None])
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
    fn cells_cover_the_absolute_range() {
        assert_eq!((decode(0), decode(MAX_CELL), decode(251), decode(EMPTY)), (Some(d(50)), Some(d(300)), None, None));
        assert_eq!((encode(d(49)), encode(d(50)), encode(d(215)), encode(d(301))), (None, Some(0), Some(165), None));
        assert_eq!((encode(d(i16::MIN)), encode(d(i16::MAX))), (None, None), "no value, as it comes over the bus");
        assert!(valid(0) && valid(MAX_CELL) && valid(EMPTY) && !valid(251) && !valid(254));
        assert!(Grid::EMPTY.is_empty() && !grid().is_empty());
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
            *cell = if i % 3 == 0 { EMPTY } else { encode(value).unwrap() };
        }
        let (made, week) = from_grid(&g, d(200));
        assert_eq!(made.in_use().count(), LEVELS);
        for (half_hour, &cell) in g.0.iter().enumerate() {
            assert_eq!(made.value(week.level(half_hour)), decode(cell).unwrap_or(d(200)), "{half_hour}");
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
