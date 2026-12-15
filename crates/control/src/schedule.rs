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

use crate::DeciCelsius;
use crate::time::LocalTime;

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
    let cell = value.0 - ZERO;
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

    /// The next change after `now`, an empty cell standing for `manual`: in
    /// how many minutes, and to what. A cell that repeats the value in
    /// effect is no change. `None` where the value never changes.
    pub fn next_change(&self, now: LocalTime, manual: DeciCelsius) -> Option<(u32, DeciCelsius)> {
        let at = cell_of(now);
        let value = |cell: usize| decode(self.0[cell % CELLS]).unwrap_or(manual);
        let current = value(at);
        let into = u32::from(now.minute % CELL_MIN);
        (1..CELLS).find_map(|ahead| {
            let next = Some(value(at + ahead)).filter(|&v| v != current)?;
            let minutes = u32::try_from(ahead).ok()? * u32::from(CELL_MIN) - into;
            Some((minutes, next))
        })
    }
}

/// The cell of a local time.
fn cell_of(now: LocalTime) -> usize {
    usize::try_from(now.week_minute() / u32::from(CELL_MIN)).map_or(0, |c| c % CELLS)
}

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

    #[test]
    fn the_next_change_counts_empty_cells_as_the_manual_setpoint() {
        let g = workdays();
        let manual = d(200);
        assert_eq!(g.next_change(LocalTime::new(1, 5, 10), manual), Some((80, d(210))), "06:30, in 1 h 20 min");
        assert_eq!(g.next_change(LocalTime::new(1, 7, 0), manual), Some((60, d(200))), "08:00, back to normal");
        assert_eq!(g.next_change(LocalTime::new(4, 23, 0), manual), Some((60, d(200))), "Friday midnight");
        assert_eq!(g.next_change(LocalTime::new(5, 12, 0), manual), Some((42 * 60 + 30, d(210))), "to Monday 06:30");
        assert_eq!(
            g.next_change(LocalTime::new(1, 12, 0), d(180)),
            Some((18 * 60 + 30, d(210))),
            "22:00 repeats 18.0: Wednesday 06:30"
        );
        assert_eq!(Grid::EMPTY.next_change(LocalTime::new(2, 0, 0), manual), None);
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
