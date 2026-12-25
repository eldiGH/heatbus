//! A coordinator's clock (§8.1): the time it keeps, UTC, from its RTC or
//! from whoever set it, and the local time its units show.
//!
//! The RTC ([`ds3231`]) is the truth while it holds a valid time. Between
//! its reads the clock counts on from the platform's milliseconds: each
//! read taken as the RTC's second ticks over pins the clock to it, so it
//! is right to the millisecond or so, however far the platform's crystal
//! drifts. A time set (the parent writing `utc_time`, or the root's SNTP,
//! [`sntp`]) holds at once, and goes to the RTC at the next whole second.
//!
//! # Platform contract
//!
//! - Read the RTC at start and every [`RESYNC_MS`], each read taken just
//!   after its seconds register changed (read it every few milliseconds
//!   until it does, for at most [`TICK_WAIT_MS`]), and pass the read to
//!   [`Clock::rtc_read`] with the platform's milliseconds when it began;
//!   `None` where the RTC does not answer.
//! - Once [`Clock::rtc_write`] gives bytes, write them to the RTC at the
//!   moment it gives, then [`ds3231::START`], and report with
//!   [`Clock::rtc_written`].
//! - Local time is [`Clock::wall`], for the units' `local_time`.

pub mod ds3231;
pub mod moment;
pub mod sntp;

use heatbus_control::time::{LocalTime, TimeZone};
use heatbus_registers::enums::ClockStatus;
use heatbus_registers::na;

use crate::poll::writes::Wall;

/// How often the platform reads the RTC again.
pub const RESYNC_MS: u64 = 10 * 60 * 1_000;

/// How long the platform waits for the RTC's second to tick over: a second,
/// and some. A chip whose second does not tick has stopped.
pub const TICK_WAIT_MS: u64 = 1_100;

/// Seconds between 1970-01-01 and 2000-01-01, UTC.
pub const UNIX_2000_S: i64 = 946_684_800;

/// Milliseconds a day.
const DAY_MS: u64 = 86_400_000;

/// What the RTC is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
enum Rtc {
    /// Not read yet.
    Unknown,
    /// It did not answer.
    Absent,
    /// It answered with no valid time.
    Lost,
    /// It holds a valid time.
    Valid,
}

/// The coordinator's clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    /// The UTC time in ms since 2000, and the platform's ms then.
    base: Option<(u64, u64)>,
    rtc: Rtc,
    /// The RTC needs the clock's time written.
    write: bool,
}

/// What an RTC read told about the clock, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Synced {
    /// The RTC did not answer.
    Absent,
    /// It holds no valid time: it lost it, or was never set.
    Lost,
    /// It holds a valid time, this many ms ahead of the clock's count
    /// (negative: behind); `None` on the first read.
    Valid(Option<i64>),
}

impl Clock {
    /// At boot: no time, the RTC not read yet.
    pub const NEW: Clock = Clock { base: None, rtc: Rtc::Unknown, write: false };

    /// How the clock knows the time.
    pub const fn status(&self) -> ClockStatus {
        match (self.base, self.rtc) {
            (None, _) => ClockStatus::Unset,
            (Some(_), Rtc::Valid) => ClockStatus::Rtc,
            (Some(_), Rtc::Unknown | Rtc::Absent | Rtc::Lost) => ClockStatus::Memory,
        }
    }

    /// UTC at `now_ms`, in ms since 2000-01-01 00:00.
    pub const fn utc_ms(&self, now_ms: u64) -> Option<u64> {
        match self.base {
            Some((utc, at)) => Some(utc.saturating_add(now_ms.saturating_sub(at))),
            None => None,
        }
    }

    /// UTC at `now_ms` as Unix seconds (since 1970-01-01 00:00), as TLS
    /// checks a certificate's validity by it.
    pub fn unix_s(&self, now_ms: u64) -> Option<u64> {
        (self.utc_ms(now_ms)? / 1000).checked_add(UNIX_2000_S.cast_unsigned())
    }

    /// `utc_time` at `now_ms`: seconds since 2000-01-01 00:00 UTC, or
    /// "not available" while the clock is unset.
    pub fn utc_time(&self, now_ms: u64) -> u32 {
        self.utc_ms(now_ms).and_then(|ms| u32::try_from(ms / 1000).ok()).filter(|&s| s != na::U32).unwrap_or(na::U32)
    }

    /// The local wall clock at `now_ms`, in `zone`.
    pub fn wall(&self, now_ms: u64, zone: &TimeZone) -> Option<Wall> {
        let utc = self.utc_ms(now_ms)?;
        let unix_s = i64::try_from(utc / 1000).ok()? + UNIX_2000_S;
        let local = i64::try_from(utc).ok()? + i64::from(zone.offset_min(unix_s)) * 60_000;
        let local = u64::try_from(local).ok()?;
        Wall::new(u16::try_from(local / DAY_MS).ok()?, u32::try_from(local % DAY_MS).ok()?)
    }

    /// The local weekday and time at `now_ms` in `zone`, as a schedule
    /// takes it (§8.2); `None` while the time is not valid.
    pub fn local(&self, now_ms: u64, zone: &TimeZone) -> Option<LocalTime> {
        let unix_s = i64::try_from(self.utc_ms(now_ms)? / 1000).ok()? + UNIX_2000_S;
        Some(zone.local(unix_s))
    }

    /// Set the time: `utc_s` seconds since 2000-01-01 00:00 UTC, as of
    /// `now_ms`. The RTC follows at the next whole second.
    pub const fn set(&mut self, now_ms: u64, utc_s: u32) {
        // u32 → u64 widens; `From` is not const.
        self.set_ms(now_ms, utc_s as u64 * 1000);
    }

    /// Set the time to the millisecond, as SNTP gives it: `utc_ms` ms since
    /// 2000-01-01 00:00 UTC, as of `now_ms`. The RTC follows at the next
    /// whole second.
    pub const fn set_ms(&mut self, now_ms: u64, utc_ms: u64) {
        self.base = Some((utc_ms, now_ms));
        self.write = true;
    }

    /// An RTC read that began at `now_ms`, just after its second ticked
    /// over; `None` where it did not answer.
    pub fn rtc_read(&mut self, now_ms: u64, read: Option<&ds3231::Registers>) -> Synced {
        let Some(registers) = read else {
            self.rtc = Rtc::Absent;
            return Synced::Absent;
        };
        let Some(utc_s) = registers.time() else {
            self.rtc = Rtc::Lost;
            // Ours, if it is set, goes to the RTC.
            self.write |= self.base.is_some();
            return Synced::Lost;
        };
        let rtc_ms = u64::from(utc_s) * 1000;
        let ahead = self.utc_ms(now_ms).and_then(|ours| {
            let diff = i128::from(rtc_ms) - i128::from(ours);
            i64::try_from(diff).ok()
        });
        if !self.write {
            self.base = Some((rtc_ms, now_ms));
        }
        self.rtc = Rtc::Valid;
        Synced::Valid(ahead)
    }

    /// The bytes that set the RTC to the clock's time, and when to write
    /// them: the platform's ms at the next whole second. `None` while
    /// nothing is to be written, or no RTC answers.
    pub fn rtc_write(&self, now_ms: u64) -> Option<([u8; 8], u64)> {
        if !self.write || self.rtc == Rtc::Absent {
            return None;
        }
        let (utc, at) = self.base?;
        let ms = self.utc_ms(now_ms)?;
        let next_s = ms / 1000 + 1;
        let bytes = ds3231::set(u32::try_from(next_s).ok()?);
        Some((bytes, at + (next_s * 1000 - utc)))
    }

    /// The RTC was written as [`Clock::rtc_write`] said: whether it took it.
    pub const fn rtc_written(&mut self, ok: bool) {
        if ok {
            self.write = false;
            self.rtc = Rtc::Valid;
        } else {
            self.rtc = Rtc::Absent;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ds3231::{LEN, Registers, START, set};
    use super::*;
    use heatbus_control::time::days_from_civil;

    /// Seconds since 2000 of a UTC date and time.
    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> u32 {
        (days_from_civil(y, mo, d) - days_from_civil(2000, 1, 1)).cast_unsigned() * 86_400 + h * 3600 + mi * 60 + s
    }

    /// An RTC holding `utc_s`.
    fn rtc(utc_s: u32) -> Registers {
        let mut r = [0u8; LEN];
        r[..7].copy_from_slice(&set(utc_s)[1..]);
        r[0x0E..0x10].copy_from_slice(&START[1..]);
        Registers(r)
    }

    #[test]
    fn the_rtc_sets_the_clock_and_pins_it_at_each_read() {
        let mut c = Clock::NEW;
        assert_eq!((c.status(), c.utc_time(0)), (ClockStatus::Unset, na::U32));
        let t = utc(2026, 12, 15, 9, 0, 0);
        assert_eq!(c.rtc_read(1_000, Some(&rtc(t))), Synced::Valid(None));
        assert_eq!((c.status(), c.utc_time(1_999), c.utc_time(2_000)), (ClockStatus::Rtc, t, t + 1));
        // Ten minutes on, the platform's count ran 30 ms fast.
        assert_eq!(c.rtc_read(601_030, Some(&rtc(t + 600))), Synced::Valid(Some(-30)));
        assert_eq!(c.utc_ms(601_030), Some(u64::from(t + 600) * 1000), "pinned to the RTC again");
        assert_eq!(c.rtc_write(601_030), None, "nothing to write");
    }

    #[test]
    fn a_time_set_goes_to_the_rtc_at_the_next_whole_second() {
        let mut c = Clock::NEW;
        let t = utc(2026, 12, 15, 9, 0, 0);
        assert_eq!(c.rtc_read(0, Some(&Registers([0x80; LEN]))), Synced::Lost);
        assert_eq!(c.status(), ClockStatus::Unset, "the RTC lost the time");
        c.set(10_250, t);
        assert_eq!(c.status(), ClockStatus::Memory);
        let (bytes, at) = c.rtc_write(10_600).unwrap();
        assert_eq!((bytes, at), (set(t + 1), 11_250), "the second after, at its start");
        c.rtc_written(true);
        assert_eq!((c.status(), c.rtc_write(11_300)), (ClockStatus::Rtc, None));
        assert_eq!(
            c.rtc_read(611_280, Some(&rtc(t + 601))),
            Synced::Valid(Some(-30)),
            "its tick 30 ms before the count's"
        );
    }

    #[test]
    fn without_an_rtc_a_time_set_lasts_until_the_reboot() {
        let mut c = Clock::NEW;
        assert_eq!(c.rtc_read(0, None), Synced::Absent);
        c.set(5_000, 1_000);
        assert_eq!((c.status(), c.utc_time(6_000), c.rtc_write(6_000)), (ClockStatus::Memory, 1_001, None));
    }

    #[test]
    fn the_wall_clock_is_local_time_summer_and_winter() {
        let mut c = Clock::NEW;
        c.set(0, utc(2026, 12, 15, 23, 30, 0));
        let wall = c.wall(0, &TimeZone::CET).unwrap();
        assert_eq!(wall, Wall::new(u16::try_from(utc(2026, 12, 16, 0, 0, 0) / 86_400).unwrap(), 30 * 60_000).unwrap());
        c.set(0, utc(2027, 7, 1, 10, 0, 0));
        let wall = c.wall(0, &TimeZone::CET).unwrap();
        assert_eq!(wall.seconds(), utc(2027, 7, 1, 12, 0, 0), "CEST: UTC + 2 h");
    }

    #[test]
    fn unix_seconds_count_from_1970() {
        let mut c = Clock::NEW;
        assert_eq!(c.unix_s(0), None);
        c.set(1_000, 0);
        assert_eq!(c.unix_s(3_500), Some(946_684_802));
    }
}
