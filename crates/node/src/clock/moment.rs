//! A moment within the next hours in one register: seconds since
//! 2000-01-01 00:00 UTC modulo [`SPAN_S`], so that it is never the "not
//! available" value. When something ends or changes is told so, not how long
//! that still takes (owner, 24.12.2026): the register stays the same as time
//! passes. A reader finds the moment by its own clock.

use heatbus_registers::na;

/// What a moment is told modulo, s: half of a register's values, 9 h.
pub const SPAN_S: u64 = 0x8000;
/// How far past, or past the furthest it can be, a moment is still believed:
/// two coordinators' clocks, and a state on its way up.
pub const SLACK_S: u64 = 300;

const _: () = assert!(na::I16.cast_unsigned() as u64 == SPAN_S, "no moment reads as none");

/// The moment `raw` tells, in ms since 2000-01-01 00:00 UTC, for a reader
/// whose clock says `utc_ms`; `None` where it tells none, or one more than
/// [`SLACK_S`] past or further ahead than `most_s` and that.
pub fn ms(raw: u16, utc_ms: u64, most_s: u32) -> Option<u64> {
    if u64::from(raw) >= SPAN_S {
        return None;
    }
    // From the slack before now on, the first moment that reads so.
    let from = (utc_ms / 1000).checked_sub(SLACK_S)?;
    let ahead = (u64::from(raw) + SPAN_S - from % SPAN_S) % SPAN_S;
    (ahead <= u64::from(most_s) + 2 * SLACK_S).then(|| (from + ahead) * 1000)
}

/// The moment `utc_s`, s since 2000-01-01 00:00 UTC, as a register tells it.
pub fn word(utc_s: u64) -> u16 {
    u16::try_from(utc_s % SPAN_S).unwrap_or(na::I16.cast_unsigned())
}

/// How far two moments a register told are from each other, s.
pub fn apart_s(a: u16, b: u16) -> u16 {
    let ahead = a.wrapping_sub(b) & 0x7FFF;
    ahead.min(0x8000 - ahead)
}
