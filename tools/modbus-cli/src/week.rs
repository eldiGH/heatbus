//! A zone's levels and its week as text (§8.7), for `modbus-cli schedule`:
//! a line for each level beside Normal, then one per group of days, each a
//! range of half hours and the level that applies in it.
//!
//! ```text
//! # comments and blank lines are skipped
//! level 1 21.0
//! level 2 18.0
//! mon-fri 06:30-08:00 1  22:00-06:30 2
//! sat,sun 08:00-23:00 1
//! ```
//!
//! A level is a number, 1 to 7, with its temperature; Normal, 0, is the
//! zone's normal temperature (`normal_setpoint`), and has no line. A range
//! starts on its day and ends before its end, on the next day where the end
//! is not later (22:00-06:30), and 24:00 is midnight. Every half hour no
//! range covers is Normal's. A later range wins where two cover the same
//! half hour, and a range of level 0 erases. A level has one temperature:
//! a second line for it with another is refused.
//!
//! A range may name a temperature in place of a level, written with its
//! decimal ("21.0"), as a week was written before levels: it takes the
//! level of that temperature, or the first not in use, which then has it.

use core::fmt::Write as _;

use anyhow::{Context, Result, bail, ensure};
use heatbus_control::DeciCelsius;
use heatbus_control::levels::{HALF_HOURS_PER_DAY, LEVELS, Level, Others, Week};

/// The days' names, Monday first.
const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// The levels beside Normal and the week that `text` describes.
pub fn parse(text: &str) -> Result<(Others, Week)> {
    let (others, week) = lines(text)?;
    for level in Level::all().skip(1) {
        let unused = others[usize::from(level.number()) - 1].is_some() || !week.uses(level);
        ensure!(unused, "level {} has no temperature: add a line \"level {0} TEMPERATURE\"", level.number());
    }
    Ok((others, week))
}

/// The week that `text` describes with no temperature in it: which level
/// applies when, as rooms share one (§8.7).
pub fn parse_shape(text: &str) -> Result<Week> {
    let (others, week) = lines(text)?;
    ensure!(
        others == [None; LEVELS - 1],
        "a week that rooms share names levels alone: the temperatures are each room's"
    );
    Ok(week)
}

/// What the lines of `text` say, whether every level they name has a
/// temperature or not.
fn lines(text: &str) -> Result<(Others, Week)> {
    let mut others: Others = [None; LEVELS - 1];
    let mut week = Week::NORMAL;
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let mut parse_line = || -> Result<()> {
            let mut words = line.split_whitespace();
            let first = words.next().unwrap_or_default();
            let rest: Vec<&str> = words.collect();
            if first == "level" {
                let [number, value] = rest[..] else { bail!("a level is: level N TEMPERATURE") };
                let slot = number.parse::<usize>().ok().and_then(|n| others.get_mut(n.checked_sub(1)?));
                let slot = slot.with_context(|| format!("{number}: a level with a line is 1 to {}", LEVELS - 1))?;
                let value = Some(temperature(value)?);
                ensure!(slot.is_none() || *slot == value, "level {number} already has another temperature");
                *slot = value;
                return Ok(());
            }
            let days = days(first)?;
            ensure!(!rest.is_empty() && rest.len().is_multiple_of(2), "expected pairs of a range and a level");
            for pair in rest.chunks_exact(2) {
                let (from, to) =
                    pair[0].split_once('-').with_context(|| format!("{}: a range is HH:MM-HH:MM", pair[0]))?;
                let (from, to) = (half_hour(from)?, half_hour(to)?);
                let len = if to > from { to - from } else { to + HALF_HOURS_PER_DAY - from };
                let level = level(pair[1], &mut others)?;
                for &day in &days {
                    for half_hour in (day * HALF_HOURS_PER_DAY + from..).take(len) {
                        week.set(half_hour, level);
                    }
                }
            }
            Ok(())
        };
        parse_line().with_context(|| format!("line {}: {line}", n + 1))?;
    }
    Ok((others, week))
}

/// The level a range names: its number, or a temperature, which is the
/// level in `others` that has it, or the first not in use, given it.
fn level(text: &str, others: &mut Others) -> Result<Level> {
    let number = if text.contains('.') {
        let value = Some(temperature(text)?);
        let slot = others.iter().position(|&other| other == value).or_else(|| others.iter().position(Option::is_none));
        let slot = slot.with_context(|| format!("{text}: more temperatures than the {} levels", LEVELS - 1))?;
        others[slot] = value;
        slot + 1
    } else {
        text.parse().with_context(|| format!("{text:?}: a level is 0 to {}, or a temperature as 21.0", LEVELS - 1))?
    };
    u8::try_from(number).ok().and_then(Level::new).with_context(|| format!("{text}: a level is 0 to {}", LEVELS - 1))
}

/// `others` and `week` as [`parse`] reads them: a line per level in use,
/// then a line per day with ranges, each run of one level within the day
/// one range.
pub fn format(others: &Others, week: &Week) -> String {
    let mut out = String::new();
    for (number, value) in (1..).zip(others) {
        if let Some(value) = value {
            writeln!(out, "level {number} {}", celsius(*value)).expect("writing to a String does not fail");
        }
    }
    // A half hour of a level not in use is Normal's, as it applies.
    let mut applies = *week;
    for (level, _) in Level::all().skip(1).zip(others).filter(|(_, value)| value.is_none()) {
        applies.clear(level);
    }
    out + &format_shape(&applies)
}

/// `week` as [`parse_shape`] reads it: a line per day with ranges, whatever
/// has a temperature.
pub fn format_shape(week: &Week) -> String {
    let mut out = String::new();
    for (day, name) in DAYS.iter().enumerate() {
        let level = |half_hour: usize| week.level(day * HALF_HOURS_PER_DAY + half_hour);
        let mut ranges = Vec::new();
        let mut start = 0;
        while start < HALF_HOURS_PER_DAY {
            let end = (start..HALF_HOURS_PER_DAY).find(|&h| level(h) != level(start)).unwrap_or(HALF_HOURS_PER_DAY);
            if level(start) != Level::NORMAL {
                ranges.push(format!("{}-{} {}", clock(start), clock(end), level(start).number()));
            }
            start = end;
        }
        if !ranges.is_empty() {
            writeln!(out, "{name} {}", ranges.join("  ")).expect("writing to a String does not fail");
        }
    }
    out
}

/// "06:30" for a day's half hour 13, "24:00" for its end.
fn clock(half_hour: usize) -> String {
    format!("{:02}:{:02}", half_hour / 2, half_hour % 2 * 30)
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

/// The half hour of "06:30" within its day; "24:00" is the day's end.
fn half_hour(time: &str) -> Result<usize> {
    let (h, m) = time.split_once(':').with_context(|| format!("{time:?}: a time is HH:MM"))?;
    let (h, m): (usize, usize) = (h.parse()?, m.parse()?);
    ensure!((h < 24 || (h, m) == (24, 0)) && (m == 0 || m == 30), "{time}: on the hour or the half hour");
    Ok(h * 2 + m / 30)
}

/// The temperature of "21.5".
fn temperature(text: &str) -> Result<DeciCelsius> {
    let value: f64 = text.parse().with_context(|| format!("{text:?} is not a temperature"))?;
    #[expect(clippy::cast_possible_truncation, reason = "checked against the range below")]
    let deci = (value * 10.0).round() as i32;
    let value = i16::try_from(deci).ok().map(DeciCelsius);
    let Some(value) = value.filter(|v| heatbus_control::levels::Levels::new(*v).is_ok()) else {
        bail!("{text}: outside 5.0–30.0 °C");
    };
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review, 27.12.2026: a level's line after a range that named a
    /// temperature and took that level made the range mean the line's.
    #[test]
    fn a_level_has_one_temperature() {
        assert!(parse("mon 06:00-07:00 21.0\nlevel 1 18.0").is_err());
        assert!(parse("level 2 21.0\nlevel 2 18.0").is_err());
        let again = parse("level 1 21.0\nmon 06:00-07:00 21.0\nlevel 1 21.0").unwrap();
        assert_eq!(again, parse("level 1 21.0\nmon 06:00-07:00 1").unwrap());
    }

    /// Review, 27.12.2026: a week that names a level not in use, which a
    /// coordinator keeps, printed ranges that `parse` refused, so a backup
    /// of it could not be restored.
    #[test]
    fn a_half_hour_of_a_level_not_in_use_prints_as_normal() {
        let (others, mut week) = parse("level 1 21.0\nmon 06:00-07:00 1").unwrap();
        week.set(20, Level::new(5).unwrap());
        let printed = format(&others, &week);
        assert_eq!(printed, "level 1 21.0\nmon 06:00-07:00 1\n");
        assert!(parse(&printed).is_ok());
    }

    #[test]
    fn a_week_that_rooms_share_has_levels_and_no_temperatures() {
        let week = parse_shape("mon-tue 22:00-06:00 1\nwed 12:00-13:00 7\n").unwrap();
        let printed = format_shape(&week);
        assert_eq!(printed, "mon 22:00-24:00 1\ntue 00:00-06:00 1  22:00-24:00 1\nwed 00:00-06:00 1  12:00-13:00 7\n");
        assert_eq!(parse_shape(&printed).unwrap(), week);
        assert_eq!(parse_shape("").unwrap(), Week::NORMAL);
        assert!(parse_shape("level 1 18.0\nmon 22:00-24:00 1").is_err());
        assert!(parse_shape("mon 22:00-24:00 18.0").is_err());
    }

    #[test]
    fn a_week_reads_and_prints_back_alike() {
        let text = "# home\nlevel 1 21.0\nlevel 2 18\nlevel 5 21.5\nmon-fri 06:30-08:00 1  22:00-06:30 2\nsat,sun 08:00-24:00 5\n";
        let (others, week) = parse(text).unwrap();
        assert_eq!(
            others,
            [Some(DeciCelsius(210)), Some(DeciCelsius(180)), None, None, Some(DeciCelsius(215)), None, None]
        );
        let level = |day: usize, h: usize, m: usize| week.level(day * HALF_HOURS_PER_DAY + h * 2 + m / 30).number();
        assert_eq!(level(1, 6, 30), 1, "Tuesday 06:30");
        assert_eq!(level(1, 8, 0), 0, "Normal from 08:00");
        assert_eq!(level(5, 6, 0), 2, "Friday's night runs into Saturday");
        assert_eq!(level(5, 6, 30), 0);
        let printed = format(&others, &week);
        assert!(
            printed.starts_with("level 1 21.0\nlevel 2 18.0\nlevel 5 21.5\nmon 06:30-08:00 1  22:00-24:00 2\n"),
            "{printed}"
        );
        assert!(printed.contains("\ntue 00:00-06:30 2  06:30-08:00 1  22:00-24:00 2\n"), "{printed}");
        assert!(printed.ends_with("sun 08:00-24:00 5\n"), "{printed}");
        assert_eq!(parse(&printed).unwrap(), (others, week));
        assert_eq!(format(&[None; 7], &Week::NORMAL), "");
        assert_eq!(
            parse("level 3 19.0\n").unwrap(),
            ([None, None, Some(DeciCelsius(190)), None, None, None, None], Week::NORMAL)
        );
    }

    #[test]
    fn a_week_of_temperatures_as_before_levels_takes_a_level_for_each() {
        let old = "mon-fri 06:30-08:00 21.0  22:00-06:30 18.0\nsat,sun 08:00-24:00 21.0\n";
        let new = "level 1 21.0\nlevel 2 18.0\nmon-fri 06:30-08:00 1  22:00-06:30 2\nsat,sun 08:00-24:00 1\n";
        assert_eq!(parse(old).unwrap(), parse(new).unwrap());
        let (others, week) = parse("level 4 19.5\nall 00:00-00:00 19.5").unwrap();
        assert_eq!((others[3], others[0]), (Some(DeciCelsius(195)), None), "the level that has it");
        assert!((0..336).all(|h| week.level(h).number() == 4), "a whole day each");
        let eight = (0..8).map(|n| format!("mon 0{n}:00-0{n}:30 1{n}.0")).collect::<Vec<_>>().join("\n");
        assert!(parse(&eight).is_err(), "more temperatures than levels");
    }

    #[test]
    fn mistakes_are_named() {
        for bad in [
            "mon 06:15-07:00 1",
            "fri-mon 06:00-07:00 1",
            "mon 06:00-07:00 31.0",
            "mon 06:00 1",
            "xyz 06:00-07:00 1",
            "mon 25:00-26:00 1",
            "mon 06:00-07:00 8",
            "mon 06:00-07:00 3",
            "level 0 20.0",
            "level 8 20.0",
            "level 1 4.9",
            "level 1",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert_eq!(parse("level 1 21.0\nmon 06:00-07:00 1 06:30-07:00 0").unwrap().1.level(13), Level::NORMAL);
    }
}
