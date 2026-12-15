//! Civil time without a calendar library (§8.1): UTC seconds → local weekday
//! and minute, with the EU daylight-saving rule computed in firmware so no
//! uplink is needed for the offset. Schedule slots are stored in local time.

/// Minutes in a day.
pub const MINUTES_PER_DAY: u16 = 1440;
/// Minutes in a week.
pub const MINUTES_PER_WEEK: u32 = 7 * MINUTES_PER_DAY as u32;
const SECONDS_PER_DAY: i64 = 86_400;
/// The same, for the room unit's unsigned clock.
const SECONDS_PER_DAY_U32: u32 = 86_400;
/// Day number of 2000-01-01, where the room unit's clock counts from.
pub const DAYS_1970_TO_2000: i32 = days_from_civil(2000, 1, 1);
/// Day numbers are kept within this many days of 1970 (5 million years), so
/// that no clock, however wrong, overflows the calendar maths.
const DAY_LIMIT: i64 = 2_000_000_000;

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`). `month` 1–12, `day` 1–31.
pub const fn days_from_civil(year: i32, month: u32, day: u32) -> i32 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400).cast_unsigned();
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe.cast_signed() - 719_468
}

/// Inverse of [`days_from_civil`]: `(year, month, day)`.
pub const fn civil_from_days(days: i32) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097).cast_unsigned();
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe.cast_signed() + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

/// 0 = Monday … 6 = Sunday. 1970-01-01 was a Thursday.
#[expect(clippy::cast_possible_truncation, reason = "rem_euclid(7) is 0 to 6")]
pub const fn weekday(days: i32) -> u8 {
    (days + 3).rem_euclid(7) as u8
}

/// The day number of Unix second `s`, within [`DAY_LIMIT`].
#[expect(clippy::cast_possible_truncation, reason = "clamped to DAY_LIMIT, inside i32")]
fn day_of(s: i64) -> i32 {
    s.div_euclid(SECONDS_PER_DAY).clamp(-DAY_LIMIT, DAY_LIMIT) as i32
}

/// Day number of the last Sunday of `month` in `year`.
pub const fn last_sunday(year: i32, month: u32) -> i32 {
    let first_of_next = if month == 12 { days_from_civil(year + 1, 1, 1) } else { days_from_civil(year, month + 1, 1) };
    let last = first_of_next - 1;
    last - ((weekday(last) as i32 + 1) % 7)
}

/// Daylight-saving rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Dst {
    /// No daylight saving: the standard offset all year.
    None,
    /// EU: +1 h from the last Sunday of March 01:00 UTC to the last Sunday
    /// of October 01:00 UTC.
    Eu,
}

/// A time zone: its standard offset and its daylight-saving rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TimeZone {
    /// Offset from UTC outside daylight saving, minutes.
    pub std_offset_min: i16,
    /// When daylight saving adds an hour.
    pub dst: Dst,
}

impl TimeZone {
    /// UTC, without daylight saving.
    pub const UTC: TimeZone = TimeZone { std_offset_min: 0, dst: Dst::None };
    /// Central European Time with EU daylight saving (CET/CEST).
    pub const CET: TimeZone = TimeZone { std_offset_min: 60, dst: Dst::Eu };

    /// Whether daylight saving is in force at `utc_s` (Unix seconds).
    pub fn dst_active(&self, utc_s: i64) -> bool {
        match self.dst {
            Dst::None => false,
            Dst::Eu => {
                let (year, _, _) = civil_from_days(day_of(utc_s));
                let start = i64::from(last_sunday(year, 3)) * SECONDS_PER_DAY + 3600;
                let end = i64::from(last_sunday(year, 10)) * SECONDS_PER_DAY + 3600;
                (start..end).contains(&utc_s)
            }
        }
    }

    /// Offset from UTC at `utc_s`, minutes.
    pub fn offset_min(&self, utc_s: i64) -> i32 {
        i32::from(self.std_offset_min) + if self.dst_active(utc_s) { 60 } else { 0 }
    }

    /// Local weekday and time of day at `utc_s` (Unix seconds).
    pub fn local(&self, utc_s: i64) -> LocalTime {
        let local_s = utc_s.saturating_add(i64::from(self.offset_min(utc_s)) * 60);
        let of_day = local_s.rem_euclid(SECONDS_PER_DAY);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "rem_euclid gives 0 to 86 399: 0 to 1439, and 0 to 59"
        )]
        let (minute, second) = ((of_day / 60) as u16, (of_day % 60) as u8);
        LocalTime { weekday: weekday(day_of(local_s)), minute, second }
    }
}

/// A point in the local week: what a weekly schedule needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct LocalTime {
    /// 0 = Monday … 6 = Sunday.
    pub weekday: u8,
    /// 0–1439.
    pub minute: u16,
    /// 0–59, into the minute.
    pub second: u8,
}

impl LocalTime {
    /// `hour:minute` on `weekday` (0 = Monday).
    pub const fn new(weekday: u8, hour: u8, minute: u8) -> LocalTime {
        LocalTime { weekday, minute: hour as u16 * 60 + minute as u16, second: 0 }
    }

    /// At `local_s` seconds since 2000-01-01 00:00 local time, as the room
    /// unit's clock counts (`local_time`).
    pub const fn of_2000(local_s: u32) -> LocalTime {
        // At most 49 710 days: no wrap.
        let days = (local_s / SECONDS_PER_DAY_U32).cast_signed() + DAYS_1970_TO_2000;
        let of_day = local_s % SECONDS_PER_DAY_U32;
        let (minute, second) = ((of_day / 60) as u16, (of_day % 60) as u8);
        LocalTime { weekday: weekday(days), minute, second }
    }

    /// Minutes since Monday 00:00.
    pub const fn week_minute(self) -> u32 {
        self.weekday as u32 * MINUTES_PER_DAY as u32 + self.minute as u32
    }

    /// Seconds since Monday 00:00.
    pub const fn week_second(self) -> u32 {
        self.week_minute() * 60 + self.second as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unix seconds of a UTC date and time.
    fn utc(y: i32, mo: u32, d: u32, h: i64, mi: i64) -> i64 {
        i64::from(days_from_civil(y, mo, d)) * 86_400 + h * 3600 + mi * 60
    }

    #[test]
    fn no_clock_overflows_the_calendar() {
        for utc_s in [i64::MIN, -1, 0, i64::MAX] {
            let local = TimeZone::CET.local(utc_s);
            assert!(local.weekday < 7 && local.minute < MINUTES_PER_DAY);
        }
    }

    #[test]
    fn civil_round_trip_and_known_days() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        for days in [-800_000, -1, 0, 59, 60, 11_016, 20_000, 2_932_896] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
    }

    #[test]
    fn weekdays() {
        assert_eq!(weekday(0), 3, "1970-01-01 was a Thursday");
        assert_eq!(weekday(days_from_civil(2026, 12, 3)), 3, "2026-12-03 is a Thursday");
        assert_eq!(weekday(days_from_civil(2027, 3, 28)), 6, "2027-03-28 is a Sunday");
        let tuesday = u32::try_from(days_from_civil(2026, 12, 15) - DAYS_1970_TO_2000).unwrap() * 86_400;
        let t = LocalTime::of_2000(tuesday + 13 * 3600 + 39 * 60 + 7);
        assert_eq!((t, t.week_second()), (LocalTime { weekday: 1, minute: 13 * 60 + 39, second: 7 }, 86_400 + 49_147));
    }

    #[test]
    fn eu_switch_dates() {
        assert_eq!(civil_from_days(last_sunday(2026, 3)), (2026, 3, 29));
        assert_eq!(civil_from_days(last_sunday(2026, 10)), (2026, 10, 25));
        assert_eq!(civil_from_days(last_sunday(2027, 3)), (2027, 3, 28));
        assert_eq!(civil_from_days(last_sunday(2027, 10)), (2027, 10, 31));
    }

    #[test]
    fn spring_forward_skips_two_to_three() {
        let tz = TimeZone::CET;
        // 2027-03-28 00:59 UTC is 01:59 CET; one minute later it is 03:00 CEST.
        assert_eq!(tz.local(utc(2027, 3, 28, 0, 59)), LocalTime::new(6, 1, 59));
        assert_eq!(tz.local(utc(2027, 3, 28, 1, 0)), LocalTime::new(6, 3, 0));
    }

    #[test]
    fn fall_back_repeats_two_to_three() {
        let tz = TimeZone::CET;
        // 2026-10-25 00:59 UTC is 02:59 CEST; at 01:00 UTC it is 02:00 CET again.
        assert_eq!(tz.local(utc(2026, 10, 25, 0, 59)), LocalTime::new(6, 2, 59));
        assert_eq!(tz.local(utc(2026, 10, 25, 1, 0)), LocalTime::new(6, 2, 0));
        assert_eq!(tz.local(utc(2026, 12, 3, 23, 30)), LocalTime::new(4, 0, 30), "winter: +1 h, crosses midnight");
    }
}
