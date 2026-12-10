//! Master side: encode requests, check responses.
//!
//! Each `*_response` function checks a received frame against the request
//! that was sent: unit id, function code, echoed address and count. An
//! exception response becomes [`MasterError::Exception`].

use core::fmt;

use crate::pdu::{Exception, MAX_READ, MAX_WRITE, Words, function};
use crate::rtu::{self, Adu, MAX_ADU};

/// Why a response does not answer the request that was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum MasterError {
    /// The slave answered with an exception (raw code kept: it may be one
    /// this crate does not name).
    Exception(u8),
    /// The reply came from another unit id.
    WrongUnit(u8),
    /// The reply's function code does not match the request.
    WrongFunction(u8),
    /// Length, byte count, or echoed address/value does not match.
    Mismatch,
}

impl fmt::Display for MasterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            MasterError::Exception(code) => match Exception::from_code(code) {
                Some(e) => write!(f, "{e}"),
                None => write!(f, "exception {code:02}"),
            },
            MasterError::WrongUnit(unit) => write!(f, "reply from unit {unit}"),
            MasterError::WrongFunction(fc) => write!(f, "reply with function code {fc:#04x}"),
            MasterError::Mismatch => f.write_str("reply does not match the request"),
        }
    }
}

impl core::error::Error for MasterError {}

impl MasterError {
    /// The exception the slave answered with, if it is one Modbus defines.
    pub const fn exception(&self) -> Option<Exception> {
        match *self {
            MasterError::Exception(code) => Exception::from_code(code),
            _ => None,
        }
    }
}

/// Request to read `count` holding registers from `start`. Returns the ADU length.
pub fn read_holding(unit: u8, start: u16, count: u16, out: &mut [u8; MAX_ADU]) -> usize {
    debug_assert!((1..=MAX_READ).contains(&count));
    out[1] = function::READ_HOLDING;
    out[2..4].copy_from_slice(&start.to_be_bytes());
    out[4..6].copy_from_slice(&count.to_be_bytes());
    rtu::seal(out, unit, 5)
}

/// Request to write one register. Returns the ADU length.
pub fn write_single(unit: u8, addr: u16, value: u16, out: &mut [u8; MAX_ADU]) -> usize {
    out[1] = function::WRITE_SINGLE;
    out[2..4].copy_from_slice(&addr.to_be_bytes());
    out[4..6].copy_from_slice(&value.to_be_bytes());
    rtu::seal(out, unit, 5)
}

/// Request to write `values` from `start`. `None` if there are 0 or more
/// than 123 values.
pub fn write_multiple(unit: u8, start: u16, values: &[u16], out: &mut [u8; MAX_ADU]) -> Option<usize> {
    if values.is_empty() || values.len() > usize::from(MAX_WRITE) {
        return None;
    }
    out[1] = function::WRITE_MULTIPLE;
    out[2..4].copy_from_slice(&start.to_be_bytes());
    // At most MAX_WRITE values, so neither count is truncated.
    out[4..6].copy_from_slice(&(values.len() as u16).to_be_bytes());
    out[6] = (2 * values.len()) as u8;
    for (i, v) in values.iter().enumerate() {
        out[7 + 2 * i..9 + 2 * i].copy_from_slice(&v.to_be_bytes());
    }
    Some(rtu::seal(out, unit, 6 + 2 * values.len()))
}

fn check_header(adu: &Adu<'_>, unit: u8, fc: u8) -> Result<(), MasterError> {
    if adu.unit != unit {
        return Err(MasterError::WrongUnit(adu.unit));
    }
    match adu.pdu {
        [f, code] if *f == fc | function::EXCEPTION_BIT => Err(MasterError::Exception(*code)),
        [f, ..] if *f == fc => Ok(()),
        [f, ..] => Err(MasterError::WrongFunction(*f)),
        [] => Err(MasterError::Mismatch),
    }
}

/// The registers of a response to [`read_holding`] of `count` registers.
pub fn read_response<'a>(adu: Adu<'a>, unit: u8, count: u16) -> Result<Words<'a>, MasterError> {
    check_header(&adu, unit, function::READ_HOLDING)?;
    let bytes = 2 * usize::from(count);
    match adu.pdu {
        [_, n, data @ ..] if usize::from(*n) == bytes && data.len() == bytes => {
            Words::new(data).ok_or(MasterError::Mismatch)
        }
        _ => Err(MasterError::Mismatch),
    }
}

/// Check the echo of a [`write_single`].
pub fn write_single_response(adu: Adu<'_>, unit: u8, addr: u16, value: u16) -> Result<(), MasterError> {
    check_echo(&adu, unit, function::WRITE_SINGLE, [addr, value])
}

/// Check the reply to a [`write_multiple`].
pub fn write_multiple_response(adu: Adu<'_>, unit: u8, start: u16, count: u16) -> Result<(), MasterError> {
    check_echo(&adu, unit, function::WRITE_MULTIPLE, [start, count])
}

/// Check a write's reply: its function code, then the two words it echoes.
fn check_echo(adu: &Adu<'_>, unit: u8, fc: u8, words: [u16; 2]) -> Result<(), MasterError> {
    check_header(adu, unit, fc)?;
    let [a, b] = words.map(u16::to_be_bytes);
    if adu.pdu == [fc, a[0], a[1], b[0], b[1]] { Ok(()) } else { Err(MasterError::Mismatch) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_the_classic_read() {
        let mut out = [0u8; MAX_ADU];
        let n = read_holding(1, 0, 10, &mut out);
        assert_eq!(&out[..n], &[0x01, 0x03, 0x00, 0x00, 0x00, 0x0A, 0xC5, 0xCD]);
    }

    #[test]
    fn write_multiple_rejects_empty_and_oversized() {
        let mut out = [0u8; MAX_ADU];
        assert_eq!(write_multiple(1, 0, &[], &mut out), None);
        assert_eq!(write_multiple(1, 0, &[0; 124], &mut out), None);
        assert_eq!(write_multiple(1, 0, &[0; 123], &mut out), Some(1 + 6 + 246 + 2));
    }

    #[test]
    fn exception_and_mismatch() {
        let exc = Adu { unit: 1, pdu: &[0x83, 0x02] };
        let err = read_response(exc, 1, 1).unwrap_err();
        assert_eq!(err.exception(), Some(Exception::IllegalDataAddress));
        assert_eq!(read_response(Adu { unit: 2, pdu: &[0x03, 2, 0, 0] }, 1, 1), Err(MasterError::WrongUnit(2)));
        assert_eq!(read_response(Adu { unit: 1, pdu: &[0x03, 4, 0, 0, 0, 0] }, 1, 1), Err(MasterError::Mismatch));
        assert_eq!(read_response(Adu { unit: 1, pdu: &[0x06, 0, 0, 0, 0] }, 1, 1), Err(MasterError::WrongFunction(6)));
    }
}
