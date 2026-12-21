//! JSON written into a fixed buffer, for the root's MQTT payloads (§13):
//! objects, arrays, strings escaped, numbers in fixed point as the
//! registers hold them, times in ISO 8601 UTC (owner, 16.12.2026), `null`
//! for what is not known. No heap; a payload that does not fit is
//! reported, never cut short.

use core::fmt::{self, Write};

use heatbus_control::time::{DAYS_1970_TO_2000, civil_from_days};
use heatbus_registers::{Reg, Type};

/// A JSON text being written into a buffer. Every call after one that did
/// not fit does nothing, and [`Json::finish`] reports it.
pub struct Json<'a> {
    buf: &'a mut [u8],
    len: usize,
    full: bool,
    /// Whether the next value or key needs a comma before it.
    comma: bool,
}

impl<'a> Json<'a> {
    /// Empty, writing into `buf`.
    pub const fn new(buf: &'a mut [u8]) -> Json<'a> {
        Json { buf, len: 0, full: false, comma: false }
    }

    /// The text written, or `None` where it did not fit.
    pub fn finish(self) -> Option<&'a [u8]> {
        if self.full { None } else { Some(&self.buf[..self.len]) }
    }

    fn raw(&mut self, bytes: &[u8]) -> &mut Self {
        match self.buf.get_mut(self.len..self.len + bytes.len()) {
            Some(dst) if !self.full => {
                dst.copy_from_slice(bytes);
                self.len += bytes.len();
            }
            _ => self.full = true,
        }
        self
    }

    /// A comma, where a value came before.
    fn separate(&mut self) {
        if self.comma {
            self.raw(b",");
        }
        self.comma = true;
    }

    /// `{`.
    pub fn open(&mut self) -> &mut Self {
        self.separate();
        self.comma = false;
        self.raw(b"{")
    }

    /// `}`.
    pub fn close(&mut self) -> &mut Self {
        self.comma = true;
        self.raw(b"}")
    }

    /// `[`.
    pub fn open_array(&mut self) -> &mut Self {
        self.separate();
        self.comma = false;
        self.raw(b"[")
    }

    /// `]`.
    pub fn close_array(&mut self) -> &mut Self {
        self.comma = true;
        self.raw(b"]")
    }

    /// An object's key; its value follows.
    pub fn key(&mut self, key: &str) -> &mut Self {
        self.string(key);
        self.comma = false;
        self.raw(b":")
    }

    /// A string, escaped.
    pub fn string(&mut self, s: &str) -> &mut Self {
        self.separate();
        self.raw(b"\"");
        let mut start = 0;
        for (i, b) in s.bytes().enumerate() {
            let escape: Option<&[u8]> = match b {
                b'"' => Some(b"\\\""),
                b'\\' => Some(b"\\\\"),
                b'\n' => Some(b"\\n"),
                0..0x20 => Some(b""),
                _ => None,
            };
            if let Some(escape) = escape {
                self.raw(&s.as_bytes()[start..i]);
                if escape.is_empty() {
                    let _ = write!(Fmt(self), "\\u{b:04x}");
                } else {
                    self.raw(escape);
                }
                start = i + 1;
            }
        }
        self.raw(&s.as_bytes()[start..]);
        self.raw(b"\"")
    }

    /// `null`.
    pub fn null(&mut self) -> &mut Self {
        self.separate();
        self.raw(b"null")
    }

    /// `true` or `false`.
    pub fn bool(&mut self, v: bool) -> &mut Self {
        self.separate();
        self.raw(if v { b"true" } else { b"false" })
    }

    /// `true`, `false` or `null`.
    pub fn bool_or_null(&mut self, v: Option<bool>) -> &mut Self {
        match v {
            Some(v) => self.bool(v),
            None => self.null(),
        }
    }

    /// An integer.
    pub fn int(&mut self, v: i64) -> &mut Self {
        self.separate();
        let _ = write!(Fmt(self), "{v}");
        self
    }

    /// `v` with `decimals` places of fixed point: `fixed(215, 1)` is
    /// `21.5`, `fixed(2000, 2)` is `20`. Trailing zeros are left out.
    pub fn fixed(&mut self, v: i64, decimals: u8) -> &mut Self {
        let scale = 10i64.pow(u32::from(decimals));
        let (whole, mut frac) = (v / scale, (v % scale).unsigned_abs());
        self.separate();
        let sign = if v < 0 && whole == 0 { "-" } else { "" };
        let _ = write!(Fmt(self), "{sign}{whole}");
        if frac != 0 {
            let mut places = usize::from(decimals);
            while frac % 10 == 0 {
                frac /= 10;
                places -= 1;
            }
            let _ = write!(Fmt(self), ".{frac:0places$}");
        }
        self
    }

    /// `v` with `decimals` places, or `null`.
    pub fn fixed_or_null(&mut self, v: Option<i64>, decimals: u8) -> &mut Self {
        match v {
            Some(v) => self.fixed(v, decimals),
            None => self.null(),
        }
    }

    /// Register `reg`'s value from its words (the high one first for 32
    /// bits), scaled by its decimals; `null` where it is "not available"
    /// or not read.
    pub fn register(&mut self, reg: &Reg, words: [Option<u16>; 2]) -> &mut Self {
        self.fixed_or_null(value(reg, words), reg.decimals)
    }

    /// A time, `ms` since 2000-01-01 00:00 UTC, in ISO 8601 UTC to the
    /// second: `"2026-12-16T14:05:06Z"`.
    pub fn time(&mut self, ms: u64) -> &mut Self {
        let s = ms / 1000;
        let days = i32::try_from(s / 86_400).unwrap_or(i32::MAX - DAYS_1970_TO_2000) + DAYS_1970_TO_2000;
        let (y, mo, d) = civil_from_days(days);
        let t = s % 86_400;
        self.separate();
        let _ = write!(Fmt(self), "\"{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}Z\"", t / 3600, t / 60 % 60, t % 60);
        self
    }

    /// A time as [`Json::time`], or `null`.
    pub fn time_or_null(&mut self, ms: Option<u64>) -> &mut Self {
        match ms {
            Some(ms) => self.time(ms),
            None => self.null(),
        }
    }
}

/// Register `reg`'s raw value from its words, where it has one: `None` for
/// its "not available", or a word not read.
pub fn value(reg: &Reg, words: [Option<u16>; 2]) -> Option<i64> {
    let raw = match reg.ty {
        Type::U16 | Type::I16 => u32::from(words[0]?),
        Type::U32 | Type::I32 => u32::from(words[0]?) << 16 | u32::from(words[1]?),
    };
    if reg.na == Some(raw) {
        return None;
    }
    #[expect(clippy::cast_possible_truncation, reason = "a 16-bit register's raw value is below 2^16")]
    Some(match reg.ty {
        Type::U16 | Type::U32 => i64::from(raw),
        Type::I16 => i64::from((raw as u16).cast_signed()),
        Type::I32 => i64::from(raw.cast_signed()),
    })
}

/// [`Json`] as a [`fmt::Write`], without the comma bookkeeping.
struct Fmt<'j, 'a>(&'j mut Json<'a>);

impl Write for Fmt<'_, '_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.raw(s.as_bytes());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_registers::room_unit as ru;

    fn text(f: impl FnOnce(&mut Json<'_>)) -> String {
        let mut buf = [0u8; 256];
        let mut j = Json::new(&mut buf);
        f(&mut j);
        String::from_utf8(j.finish().unwrap().to_vec()).unwrap()
    }

    #[test]
    fn objects_arrays_and_values_are_separated_as_json_wants() {
        let t = text(|j| {
            j.open().key("a").int(-3).key("b").open_array().bool(true).null().string("x\"y\\\n\u{1}").close_array();
            j.key("c").open().close().key("t").fixed(215, 1).close();
        });
        assert_eq!(t, r#"{"a":-3,"b":[true,null,"x\"y\\\n\u0001"],"c":{},"t":21.5}"#);
    }

    #[test]
    fn fixed_point_drops_trailing_zeros_and_keeps_the_sign() {
        let cases = [(215, 1, "21.5"), (2000, 2, "20"), (2050, 2, "20.5"), (-5, 1, "-0.5"), (-125, 2, "-1.25")];
        for (v, d, expected) in cases {
            assert_eq!(text(|j| _ = j.fixed(v, d)), expected);
        }
    }

    #[test]
    fn registers_read_as_their_units_and_unavailable_as_null() {
        assert_eq!(text(|j| _ = j.register(&ru::TEMP_AIR, [Some(2134), None])), "21.34");
        assert_eq!(text(|j| _ = j.register(&ru::TEMP_AIR, [Some(0x8000), None])), "null");
        assert_eq!(text(|j| _ = j.register(&ru::TEMP_AIR, [Some((-150i16).cast_unsigned()), None])), "-1.5");
        assert_eq!(text(|j| _ = j.register(&ru::PRESSURE, [Some(1), Some(0x86A0)])), "100000");
        assert_eq!(text(|j| _ = j.register(&ru::CO2, [None, None])), "null");
    }

    #[test]
    fn times_are_iso_8601_utc() {
        // 2026-12-16 14:05:06 UTC, in ms since 2000.
        let days = u64::try_from(heatbus_control::time::days_from_civil(2026, 12, 16) - DAYS_1970_TO_2000).unwrap();
        let ms = (days * 86_400 + 14 * 3600 + 5 * 60 + 6) * 1000 + 999;
        assert_eq!(text(|j| _ = j.time(ms)), r#""2026-12-16T14:05:06Z""#);
        assert_eq!(text(|j| _ = j.time_or_null(None)), "null");
    }

    #[test]
    fn a_text_that_does_not_fit_is_reported() {
        let mut buf = [0u8; 4];
        let mut j = Json::new(&mut buf);
        j.string("too long");
        assert_eq!(j.finish(), None);
    }
}
