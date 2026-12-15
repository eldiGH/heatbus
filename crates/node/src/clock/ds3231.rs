//! The DS3231 real-time clock (§8.1, B6): the bytes of its I²C exchanges,
//! without the I/O.
//!
//! The chip keeps UTC here, in its 24-hour mode, its day of the week 1 for
//! Monday, and its years 2000–2199 as two BCD digits and the century bit.
//! Its oscillator-stop flag (OSF) says the time was lost: the chip lost
//! power with no backup, or was never started; only setting it clears the
//! flag.
//!
//! # Platform contract
//!
//! - Read: write [`READ`] to [`ADDRESS`], read [`LEN`] bytes, and pass
//!   them to [`Registers::time`]. Its registers are latched as the read
//!   starts, so the time read is whole.
//! - Set: write [`set`]'s bytes, then [`START`], as the second the time
//!   names begins: writing the seconds restarts the chip's count of the
//!   second.

use heatbus_control::time::{civil_from_days, days_from_civil, weekday};

/// The chip's 7-bit I²C address.
pub const ADDRESS: u8 = 0x68;

/// The first register a read takes: the seconds.
pub const READ: [u8; 1] = [0x00];

/// How many registers a read takes: the time (0x00–0x06), the alarms, the
/// control and status registers (0x0E, 0x0F), the ageing offset and the
/// temperature (0x11, 0x12).
pub const LEN: usize = 0x13;

/// The control and status registers, as the coordinator sets them with the
/// time: the oscillator running on the backup supply, no square wave, no
/// alarms; OSF cleared and the 32 kHz output off.
pub const START: [u8; 3] = [0x0E, 0x1C, 0x00];

/// The status register's oscillator-stop flag.
const OSF: u8 = 0x80;

/// Unix days on 2000-01-01, the day the chip's years and our seconds
/// count from.
const DAYS_2000: i32 = days_from_civil(2000, 1, 1);

/// Seconds a day.
const DAY_S: u32 = 86_400;

/// The registers a read returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Registers(pub [u8; LEN]);

impl Registers {
    /// The time the chip holds, UTC in seconds since 2000-01-01 00:00;
    /// `None` where its oscillator stopped, or its registers hold no valid
    /// time (12-hour mode included, which we never set).
    pub fn time(&self) -> Option<u32> {
        let r = &self.0;
        if r[0x0F] & OSF != 0 || r[0x02] & 0x40 != 0 {
            return None;
        }
        let second = bcd(r[0x00], 59)?;
        let minute = bcd(r[0x01], 59)?;
        let hour = bcd(r[0x02], 23)?;
        let day = bcd(r[0x04], 31)?;
        let month = bcd(r[0x05] & 0x7F, 12)?;
        let year = 2000 + i32::from(bcd(r[0x06], 99)?) + if r[0x05] & 0x80 != 0 { 100 } else { 0 };
        if day == 0 || month == 0 {
            return None;
        }
        let days = days_from_civil(year, u32::from(month), u32::from(day)) - DAYS_2000;
        // A day past the month's end (31 April) moves on in days_from_civil:
        // the registers did not hold it.
        if civil_from_days(days + DAYS_2000) != (year, u32::from(month), u32::from(day)) {
            return None;
        }
        let of_day = u32::from(hour) * 3600 + u32::from(minute) * 60 + u32::from(second);
        u32::try_from(days).ok()?.checked_mul(DAY_S)?.checked_add(of_day)
    }

    /// The seconds register, to see the chip's second tick.
    pub const fn second(&self) -> u8 {
        self.0[0x00]
    }

    /// Whether the oscillator-stop flag is set: the time was lost.
    pub const fn stopped(&self) -> bool {
        self.0[0x0F] & OSF != 0
    }

    /// The chip's die temperature, in quarter degrees Celsius.
    pub fn quarter_celsius(&self) -> i16 {
        i16::from(self.0[0x11].cast_signed()) * 4 + i16::from(self.0[0x12] >> 6)
    }
}

/// The bytes that set the chip to `utc`, seconds since 2000-01-01 00:00
/// UTC: the first register's address, then seconds to years.
pub fn set(utc: u32) -> [u8; 8] {
    // u32::MAX seconds are 49,710 days: 2136.
    let days = i32::try_from(utc / DAY_S).expect("below 49,711 days") + DAYS_2000;
    let (year, month, day) = civil_from_days(days);
    let of_day = utc % DAY_S;
    let century = if year >= 2100 { 0x80 } else { 0 };
    let to_bcd = |v: u32| {
        let v = u8::try_from(v % 100).expect("below 100");
        ((v / 10) << 4) | (v % 10)
    };
    [
        0x00,
        to_bcd(of_day % 60),
        to_bcd(of_day / 60 % 60),
        to_bcd(of_day / 3600),
        weekday(days) + 1,
        to_bcd(day),
        to_bcd(month) | century,
        to_bcd(year.cast_unsigned()),
    ]
}

/// A BCD byte's value, if both digits are digits and it is at most `max`.
const fn bcd(b: u8, max: u8) -> Option<u8> {
    let (tens, ones) = (b >> 4, b & 0x0F);
    if tens > 9 || ones > 9 || tens * 10 + ones > max {
        return None;
    }
    Some(tens * 10 + ones)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The registers after `set(utc)`, `START`, and the temperature 21.75 °C.
    fn after(utc: u32) -> Registers {
        let mut r = [0u8; LEN];
        r[..7].copy_from_slice(&set(utc)[1..]);
        r[0x0E..0x10].copy_from_slice(&START[1..]);
        (r[0x11], r[0x12]) = (21, 0xC0);
        Registers(r)
    }

    /// Seconds since 2000 of a UTC date and time.
    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> u32 {
        (days_from_civil(y, mo, d) - DAYS_2000).cast_unsigned() * DAY_S + h * 3600 + mi * 60 + s
    }

    #[test]
    fn a_time_set_reads_back_with_its_weekday_and_century() {
        let t = utc(2026, 12, 15, 9, 41, 7);
        let bytes = set(t);
        assert_eq!(bytes, [0x00, 0x07, 0x41, 0x09, 2, 0x15, 0x12, 0x26], "BCD, Tuesday = 2");
        for t in [0, t, utc(2099, 12, 31, 23, 59, 59), utc(2100, 2, 28, 12, 0, 0), u32::MAX] {
            assert_eq!(after(t).time(), Some(t), "to 2136, where the seconds since 2000 run out");
        }
        assert_eq!(set(utc(2100, 3, 1, 0, 0, 0))[6], 0x83, "March of 2100: the century bit");
        let mut r = after(0);
        (r.0[0x05], r.0[0x06]) = (0x81, 0x99);
        assert_eq!(r.time(), None, "2199: past what the seconds hold");
    }

    #[test]
    fn a_stopped_oscillator_or_garbage_is_no_time() {
        let t = utc(2026, 12, 15, 9, 41, 7);
        let mut r = after(t);
        r.0[0x0F] = OSF;
        assert!(r.stopped());
        assert_eq!(r.time(), None, "OSF: the time was lost");
        for (reg, byte) in [(0x00, 0x60), (0x01, 0x5A), (0x02, 0x24), (0x02, 0x49), (0x04, 0x00), (0x05, 0x13)] {
            let mut r = after(t);
            r.0[reg] = byte;
            assert_eq!(r.time(), None, "register {reg:#04x} = {byte:#04x}");
        }
        let mut r = after(utc(2027, 4, 30, 0, 0, 0));
        r.0[0x04] = 0x31;
        assert_eq!(r.time(), None, "31 April");
    }

    #[test]
    fn the_die_temperature_is_in_quarter_degrees() {
        assert_eq!(after(0).quarter_celsius(), 87, "21.75 °C");
        let mut r = after(0);
        (r.0[0x11], r.0[0x12]) = (0xFE, 0x40);
        assert_eq!(r.quarter_celsius(), -7, "-2 °C plus a quarter: -1.75 °C");
    }
}
