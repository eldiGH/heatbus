//! A short line of text on the stack, and how the screens write numbers,
//! times, dates and lengths into it, in the words and conventions of a
//! language ([`crate::words`]).

use core::fmt::Write;

use heatbus_control::time;
use heatbus_node::update::Coming;
use heatbus_registers::enums::{DateFormat, TimeFormat};

use crate::screen::End;
use crate::words::Words;

const MINUTES_A_DAY: u32 = 24 * 60;

/// The longest line, in bytes.
pub(crate) const CAPACITY: usize = 24;

/// A short line of text on the stack: up to [`CAPACITY`] bytes. A write
/// that would not fit is dropped whole, which no line the screens write is
/// (`every_word_fits_a_line`).
#[derive(Clone, Copy)]
pub(crate) struct Text {
    buf: [u8; CAPACITY],
    len: usize,
}

impl Text {
    pub(crate) const fn new() -> Text {
        Text { buf: [0; CAPACITY], len: 0 }
    }

    pub(crate) const fn clear(&mut self) {
        self.len = 0;
    }

    pub(crate) fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    pub(crate) fn push(&mut self, s: &str) {
        let _ = self.write_str(s);
    }

    /// `s` as a text.
    pub(crate) fn of(s: &str) -> Text {
        let mut t = Text::new();
        t.push(s);
        t
    }

    /// `tenths` of a degree, as "21,5°" with `decimal`.
    pub(crate) fn degrees(&mut self, tenths: i32, decimal: char) {
        let sign = if tenths < 0 { "-" } else { "" };
        let a = tenths.unsigned_abs();
        let _ = write!(self, "{sign}{}{decimal}{}°", a / 10, a % 10);
    }

    /// A whole number, or "--" without one.
    pub(crate) fn number(&mut self, n: Option<i32>) {
        let _ = match n {
            Some(n) => write!(self, "{n}"),
            None => self.write_str("--"),
        };
    }

    /// A time of day in minutes since midnight: "05:30" in 24 hours, "5:30 AM"
    /// in 12; `format` resolved by `words` where it is by language.
    pub(crate) fn time(&mut self, minutes: u16, format: TimeFormat, words: &Words) {
        let (h, m) = (minutes / 60 % 24, minutes % 60);
        let _ = match resolve_time(format, words) {
            TimeFormat::H12 => {
                let half = if h < 12 { words.am } else { words.pm };
                write!(self, "{}:{m:02} {half}", (h + 11) % 12 + 1)
            }
            _ => write!(self, "{h:02}:{m:02}"),
        };
    }

    /// A date in days since 2000-01-01, as `format` (resolved by `words`
    /// where it is by language) writes it: "CZ 10 GRU", "10.12.2026", …
    pub(crate) fn date(&mut self, days: u16, format: DateFormat, words: &Words) {
        let days = i32::from(days) + time::DAYS_1970_TO_2000;
        let (year, month, day) = time::civil_from_days(days);
        let weekday = words.weekdays[usize::from(time::weekday(days))];
        let month_name = words.months[(month as usize + 11) % 12];
        let _ = match resolve_date(format, words) {
            DateFormat::WeekdayDayMonth => write!(self, "{weekday} {day}.{month:02}"),
            DateFormat::DayMonth => write!(self, "{day}.{month:02}"),
            DateFormat::DayMonthYear => write!(self, "{day}.{month:02}.{year}"),
            DateFormat::Iso => write!(self, "{year}-{month:02}-{day:02}"),
            DateFormat::WeekdayMonthNameDay => write!(self, "{weekday} {month_name} {day}"),
            DateFormat::WeekdayDayMonthName | DateFormat::ByLanguage => write!(self, "{weekday} {day} {month_name}"),
        };
    }

    /// How far a new firmware is: "AKTUALIZACJA 45%", "AKTUALIZACJA GOTOWA".
    pub(crate) fn coming(&mut self, coming: Coming, words: &Words) {
        match coming {
            Coming::Receiving(percent) => _ = write!(self, "{} {percent}%", words.update),
            Coming::Ready => self.push(words.update_ready),
        }
    }

    /// The end of something, after "until": "DO 22:00" within a day of
    /// `now_min` (minutes since 2000-01-01 00:00, local), "DO ND 16:00"
    /// within a week, "DO 3 STY" beyond; or where there is no clock, "NA 2h".
    pub(crate) fn end(&mut self, end: End, now_min: u32, format: TimeFormat, words: &Words) {
        let at = match end {
            End::At(at) => at,
            End::In(minutes) => {
                self.push(words.for_);
                self.push(" ");
                return self.duration(minutes, words);
            }
        };
        let of_day = |minutes: u32| u16::try_from(minutes % MINUTES_A_DAY).unwrap_or(0);
        let days = i32::try_from(at / MINUTES_A_DAY).unwrap_or(i32::MAX - time::DAYS_1970_TO_2000);
        let days = days + time::DAYS_1970_TO_2000;
        self.push(words.until);
        self.push(" ");
        match at.saturating_sub(now_min) / MINUTES_A_DAY {
            0 => self.time(of_day(at), format, words),
            1..7 => {
                self.push(words.weekdays[usize::from(time::weekday(days))]);
                self.push(" ");
                self.time(of_day(at), format, words);
            }
            _ => {
                let (_, month, day) = time::civil_from_days(days);
                let _ = write!(self, "{day} {}", words.months[(month as usize + 11) % 12]);
            }
        }
    }

    /// A length of time in minutes as "30 min", "2h", "2h30"; from two
    /// days on in days and whole hours, rounded up, as "3 DNI", "2 DNI 5h":
    /// a hold set from the admin page may last days (§8.7), and "53h20" is
    /// not read at a glance.
    pub(crate) fn duration(&mut self, minutes: u32, words: &Words) {
        let (h, m) = (minutes / 60, minutes % 60);
        let hours_up = minutes.div_ceil(60);
        let _ = match (h, m) {
            (0, m) => write!(self, "{m} {}", words.minutes),
            (h, _) if h >= 48 && hours_up.is_multiple_of(24) => write!(self, "{} {}", hours_up / 24, words.days),
            (h, _) if h >= 48 => write!(self, "{} {} {}h", hours_up / 24, words.days, hours_up % 24),
            (h, 0) => write!(self, "{h}h"),
            (h, m) => write!(self, "{h}h{m:02}"),
        };
    }
}

/// `format`, or the language's where it is by language.
fn resolve_time(format: TimeFormat, words: &Words) -> TimeFormat {
    if format == TimeFormat::ByLanguage { words.time_format } else { format }
}

/// `format`, or the language's where it is by language.
fn resolve_date(format: DateFormat, words: &Words) -> DateFormat {
    if format == DateFormat::ByLanguage { words.date_format } else { format }
}

impl Write for Text {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        let slot = self.buf.get_mut(self.len..end).ok_or(core::fmt::Error)?;
        slot.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

impl PartialEq for Text {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Text {}

impl core::fmt::Debug for Text {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(self.as_str(), f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::{ENGLISH, POLISH};

    fn text(f: impl FnOnce(&mut Text)) -> String {
        let mut t = Text::new();
        f(&mut t);
        t.as_str().to_string()
    }

    #[test]
    fn numbers_read_as_the_design_writes_them() {
        assert_eq!(text(|t| t.degrees(215, ',')), "21,5°");
        assert_eq!(text(|t| t.degrees(-5, '.')), "-0.5°");
        assert_eq!(text(|t| t.duration(170, &POLISH)), "2h50");
        assert_eq!(text(|t| t.duration(120, &POLISH)), "2h");
        assert_eq!(text(|t| t.duration(30, &POLISH)), "30 min");
        assert_eq!(text(|t| t.duration(721, &ENGLISH)), "12h01");
        assert_eq!(text(|t| t.duration(47 * 60 + 59, &ENGLISH)), "47h59", "under two days, to the minute");
        assert_eq!(text(|t| t.duration(3 * 24 * 60, &POLISH)), "3 DNI");
        assert_eq!(text(|t| t.duration(2 * 24 * 60 + 5 * 60, &ENGLISH)), "2 DAYS 5h");
        assert_eq!(text(|t| t.duration(2 * 24 * 60 + 4 * 60 + 1, &ENGLISH)), "2 DAYS 5h", "rounded up to the hour");
        assert_eq!(text(|t| t.duration(3 * 24 * 60 - 1, &POLISH)), "3 DNI", "and to the day");
        assert_eq!(text(|t| t.duration(u32::MAX.div_ceil(60), &POLISH)), "49710 DNI 7h", "the longest a hold counts");
    }

    #[test]
    fn an_end_reads_by_how_far_it_is() {
        // Thursday 10 December 2026, 21:47.
        let day = u32::try_from(time::days_from_civil(2026, 12, 10) - time::DAYS_1970_TO_2000).unwrap();
        let now = day * 1_440 + 21 * 60 + 47;
        let pl = |end| text(|t| t.end(end, now, TimeFormat::H24, &POLISH));
        let at = |days: u32, hour: u32| End::At((day + days) * 1_440 + hour * 60);
        assert_eq!([pl(at(0, 22)), pl(at(1, 21))], ["DO 22:00", "DO 21:00"]);
        assert_eq!([pl(at(1, 22)), pl(at(3, 16)), pl(at(7, 21))], ["DO PT 22:00", "DO ND 16:00", "DO CZ 21:00"]);
        assert_eq!([pl(at(7, 22)), pl(at(24, 0))], ["DO 17 GRU", "DO 3 STY"], "a weekday names one day");
        assert_eq!(pl(End::In(170)), "NA 2h50");
        let en = |end| text(|t| t.end(end, now, TimeFormat::H12, &ENGLISH));
        assert_eq!([en(at(3, 12)), en(at(24, 0))], ["UNTIL SUN 12:00 PM", "UNTIL 3 JAN"]);
        assert_eq!(pl(End::At(now - 1)), "DO 21:46", "just past");
        assert!(!pl(End::At(u32::MAX)).is_empty());
    }

    #[test]
    fn times_in_24_and_12_hours() {
        let at = |minutes, format| text(|t| t.time(minutes, format, &ENGLISH));
        assert_eq!(at(5 * 60 + 7, TimeFormat::ByLanguage), "05:07");
        assert_eq!(at(23 * 60 + 59, TimeFormat::H24), "23:59");
        assert_eq!(at(0, TimeFormat::H12), "12:00 AM");
        assert_eq!(at(9 * 60 + 47, TimeFormat::H12), "9:47 AM");
        assert_eq!(at(12 * 60 + 5, TimeFormat::H12), "12:05 PM");
        assert_eq!(at(21 * 60 + 47, TimeFormat::H12), "9:47 PM");
    }

    #[test]
    fn dates_in_every_format() {
        // Thursday 10 December 2026.
        let day = u16::try_from(time::days_from_civil(2026, 12, 10) - time::DAYS_1970_TO_2000).unwrap();
        let pl = |format| text(|t| t.date(day, format, &POLISH));
        assert_eq!(pl(DateFormat::ByLanguage), "CZ 10 GRU");
        assert_eq!(pl(DateFormat::WeekdayDayMonth), "CZ 10.12");
        assert_eq!(pl(DateFormat::DayMonth), "10.12");
        assert_eq!(pl(DateFormat::DayMonthYear), "10.12.2026");
        assert_eq!(pl(DateFormat::Iso), "2026-12-10");
        assert_eq!(pl(DateFormat::WeekdayMonthNameDay), "CZ GRU 10");
        assert_eq!(text(|t| t.date(day, DateFormat::ByLanguage, &ENGLISH)), "THU 10 DEC");
        assert_eq!(text(|t| t.date(0, DateFormat::Iso, &ENGLISH)), "2000-01-01");
        assert_eq!(text(|t| t.date(0, DateFormat::ByLanguage, &ENGLISH)), "SAT 1 JAN");
        let march = u16::try_from(time::days_from_civil(2027, 3, 1) - time::DAYS_1970_TO_2000).unwrap();
        assert_eq!(text(|t| t.date(march, DateFormat::WeekdayDayMonth, &POLISH)), "PN 1.03");
        let wednesday = day - 1;
        assert_eq!(text(|t| t.date(wednesday, DateFormat::WeekdayDayMonth, &POLISH)), "ŚR 9.12");
    }

    #[test]
    fn equal_texts_are_equal_whatever_was_there_before() {
        let mut a = Text::of("2h30");
        a.clear();
        a.push("1h");
        assert_eq!(a, Text::of("1h"));
        assert_ne!(a, Text::of("1h0"));
    }
}
