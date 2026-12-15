//! A zone's week as text (§8.2), for `modbus-cli schedule`: one line per
//! group of days, each a range of half hours and a temperature.
//!
//! ```text
//! # comments and blank lines are skipped
//! mon-fri 06:30-08:00 21.0  22:00-06:30 18.0
//! sat,sun 08:00-23:00 21.5
//! ```
//!
//! A range starts on its day and ends before its end, on the next day where
//! the end is not later (22:00-06:30), and 24:00 is midnight. Every cell no
//! range covers stays empty: the zone's manual setpoint, its normal
//! temperature. A later range wins where two cover the same cell.

use core::fmt::Write as _;

use anyhow::{Context, Result, bail, ensure};
use heatbus_control::DeciCelsius;
use heatbus_control::schedule::{self, CELLS_PER_DAY, Grid};

/// The days' names, Monday first.
const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// The grid that `text` describes.
pub fn parse(text: &str) -> Result<Grid> {
    let mut grid = Grid::EMPTY;
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let mut parse_line = || -> Result<()> {
            let mut words = line.split_whitespace();
            let days = days(words.next().unwrap_or_default())?;
            let rest: Vec<&str> = words.collect();
            ensure!(!rest.is_empty() && rest.len().is_multiple_of(2), "expected pairs of a range and a temperature");
            for pair in rest.chunks_exact(2) {
                let (from, to) =
                    pair[0].split_once('-').with_context(|| format!("{}: a range is HH:MM-HH:MM", pair[0]))?;
                let (from, to) = (half_hour(from)?, half_hour(to)?);
                let len = if to > from { to - from } else { to + CELLS_PER_DAY - from };
                let value = temperature(pair[1])?;
                for &day in &days {
                    for cell in (day * CELLS_PER_DAY + from..).take(len) {
                        grid.0[cell % schedule::CELLS] = value;
                    }
                }
            }
            Ok(())
        };
        parse_line().with_context(|| format!("line {}: {line}", n + 1))?;
    }
    Ok(grid)
}

/// `grid` as [`parse`] reads it: a line per day with ranges, each run of
/// equal cells within the day one range.
pub fn format(grid: &Grid) -> String {
    let mut out = String::new();
    for (day, name) in DAYS.iter().enumerate() {
        let cells = &grid.0[day * CELLS_PER_DAY..][..CELLS_PER_DAY];
        let mut changes = Vec::new();
        let mut start = 0;
        while start < CELLS_PER_DAY {
            let end = (start..CELLS_PER_DAY).find(|&c| cells[c] != cells[start]).unwrap_or(CELLS_PER_DAY);
            if let Some(v) = schedule::decode(cells[start]) {
                changes.push(format!("{}-{} {}", clock(start), clock(end), celsius(v)));
            }
            start = end;
        }
        if !changes.is_empty() {
            writeln!(out, "{name} {}", changes.join("  ")).expect("writing to a String does not fail");
        }
    }
    out
}

/// "06:30" for a day's cell 13, "24:00" for its end.
fn clock(cell: usize) -> String {
    format!("{:02}:{:02}", cell / 2, cell % 2 * 30)
}

/// "21.5" for 21.5 °C.
fn celsius(v: DeciCelsius) -> String {
    format!("{}.{}", v.0 / 10, v.0 % 10)
}

/// The days of "mon-fri", "sat,sun", "wed" or "all", Monday as 0.
fn days(spec: &str) -> Result<Vec<usize>> {
    if spec == "all" {
        return Ok((0..7).collect());
    }
    let day = |name: &str| DAYS.iter().position(|&d| d == name).with_context(|| format!("no day {name:?}"));
    let mut out = Vec::new();
    for part in spec.split(',') {
        match part.split_once('-') {
            Some((from, to)) => {
                let (from, to) = (day(from)?, day(to)?);
                ensure!(from <= to, "{part}: a range goes from Monday towards Sunday");
                out.extend(from..=to);
            }
            None => out.push(day(part)?),
        }
    }
    Ok(out)
}

/// The cell of "06:30" within its day; "24:00" is the day's end.
fn half_hour(time: &str) -> Result<usize> {
    let (h, m) = time.split_once(':').with_context(|| format!("{time:?}: a time is HH:MM"))?;
    let (h, m): (usize, usize) = (h.parse()?, m.parse()?);
    ensure!((h < 24 || (h, m) == (24, 0)) && (m == 0 || m == 30), "{time}: on the hour or the half hour");
    Ok(h * 2 + m / 30)
}

/// The cell of "21.5".
fn temperature(text: &str) -> Result<u8> {
    let value: f64 = text.parse().with_context(|| format!("{text:?} is not a temperature"))?;
    #[expect(clippy::cast_possible_truncation, reason = "checked against the range below")]
    let deci = (value * 10.0).round() as i32;
    let Some(cell) = i16::try_from(deci).ok().and_then(|d| schedule::encode(DeciCelsius(d))) else {
        bail!("{text}: outside 5.0–30.0 °C");
    };
    Ok(cell)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_week_reads_and_prints_back_alike() {
        let text = "# home\nmon-fri 06:30-08:00 21.0  22:00-06:30 18.0\nsat,sun 08:00-24:00 21.5\n";
        let grid = parse(text).unwrap();
        let cell = |day: usize, h: usize, m: usize| grid.0[day * CELLS_PER_DAY + h * 2 + m / 30];
        assert_eq!(cell(1, 6, 30), schedule::encode(DeciCelsius(210)).unwrap(), "Tuesday 06:30");
        assert_eq!(cell(1, 8, 0), schedule::EMPTY, "the manual setpoint from 08:00");
        assert_eq!(cell(5, 6, 0), schedule::encode(DeciCelsius(180)).unwrap(), "Friday's night runs into Saturday");
        assert_eq!(cell(5, 6, 30), schedule::EMPTY);
        let printed = format(&grid);
        assert!(printed.starts_with("mon 06:30-08:00 21.0  22:00-24:00 18.0\n"), "{printed}");
        assert!(printed.contains("\ntue 00:00-06:30 18.0  06:30-08:00 21.0  22:00-24:00 18.0\n"), "{printed}");
        assert!(printed.ends_with("sun 08:00-24:00 21.5\n"), "{printed}");
        assert_eq!(parse(&printed).unwrap(), grid);
    }

    #[test]
    fn mistakes_are_named() {
        for bad in [
            "mon 06:15-07:00 21.0",
            "fri-mon 06:00-07:00 20",
            "mon 06:00-07:00 31.0",
            "mon 06:00 20",
            "xyz 06:00-07:00 20",
            "mon 25:00-26:00 20",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse("all 00:00-00:00 19.5").unwrap(),
            Grid([schedule::encode(DeciCelsius(195)).unwrap(); schedule::CELLS]),
            "a whole day each"
        );
    }
}
