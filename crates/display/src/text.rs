//! A short line of text on the stack, and how the screens write numbers,
//! times and lengths into it (Polish conventions, [`crate::words`]).

use core::fmt::Write;

use crate::words;

/// The longest line, in bytes.
const CAPACITY: usize = 24;

/// A short line of text on the stack: up to [`CAPACITY`] bytes; a longer one
/// is cut, which no line the screens write is.
#[derive(Clone, Copy)]
pub(crate) struct Text {
    buf: [u8; CAPACITY],
    len: usize,
}

impl Text {
    pub(crate) const fn new() -> Text {
        Text { buf: [0; CAPACITY], len: 0 }
    }

    pub(crate) fn clear(&mut self) {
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

    /// `tenths` of a degree, as "21,5°".
    pub(crate) fn degrees(&mut self, tenths: i32) {
        let sign = if tenths < 0 { "-" } else { "" };
        let a = tenths.unsigned_abs();
        let _ = write!(self, "{sign}{}{}{}°", a / 10, words::DECIMAL, a % 10);
    }

    /// A whole number, or "--" without one.
    pub(crate) fn number(&mut self, n: Option<i32>) {
        let _ = match n {
            Some(n) => write!(self, "{n}"),
            None => self.write_str("--"),
        };
    }

    /// A time of day in minutes since midnight, as "05:30".
    pub(crate) fn clock(&mut self, minutes: u16) {
        let _ = write!(self, "{:02}:{:02}", minutes / 60 % 24, minutes % 60);
    }

    /// A length of time in minutes as "30 min", "2h", "2h30".
    pub(crate) fn duration(&mut self, minutes: u16) {
        let (h, m) = (minutes / 60, minutes % 60);
        let _ = match (h, m) {
            (0, m) => write!(self, "{m} {}", words::MINUTES),
            (h, 0) => write!(self, "{h}h"),
            (h, m) => write!(self, "{h}h{m:02}"),
        };
    }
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

    fn text(f: impl FnOnce(&mut Text)) -> String {
        let mut t = Text::new();
        f(&mut t);
        t.as_str().to_string()
    }

    #[test]
    fn numbers_read_as_the_design_writes_them() {
        assert_eq!(text(|t| t.degrees(215)), "21,5°");
        assert_eq!(text(|t| t.degrees(-5)), "-0,5°");
        assert_eq!(text(|t| t.duration(170)), "2h50");
        assert_eq!(text(|t| t.duration(120)), "2h");
        assert_eq!(text(|t| t.duration(30)), "30 min");
        assert_eq!(text(|t| t.duration(721)), "12h01");
        assert_eq!(text(|t| t.clock(5 * 60 + 7)), "05:07");
        assert_eq!(text(|t| t.clock(23 * 60 + 59)), "23:59");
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
