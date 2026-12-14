//! Protocol data units: what follows the unit id in an ADU, before the CRC.

use core::fmt;

/// Function codes heatbus uses, and the standard ones whose frame length a
/// receiver must know to find the end of a frame it will refuse.
pub mod function {
    /// Read coils (not used by heatbus).
    pub const READ_COILS: u8 = 0x01;
    /// Read discrete inputs (not used by heatbus).
    pub const READ_DISCRETE_INPUTS: u8 = 0x02;
    /// Read holding registers.
    pub const READ_HOLDING: u8 = 0x03;
    /// Read input registers (not used by heatbus).
    pub const READ_INPUT: u8 = 0x04;
    /// Write a single coil (not used by heatbus).
    pub const WRITE_SINGLE_COIL: u8 = 0x05;
    /// Write a single holding register.
    pub const WRITE_SINGLE: u8 = 0x06;
    /// Write multiple coils (not used by heatbus).
    pub const WRITE_MULTIPLE_COILS: u8 = 0x0F;
    /// Write multiple holding registers.
    pub const WRITE_MULTIPLE: u8 = 0x10;
    /// Set in the function code of an exception response.
    pub const EXCEPTION_BIT: u8 = 0x80;
}

/// Most registers one read may return: 2N ≤ 251 bytes of a 253-byte PDU (§5.2).
pub const MAX_READ: u16 = 125;
/// Most registers one write-multiple may carry.
pub const MAX_WRITE: u16 = 123;
/// Largest PDU.
pub const MAX_PDU: usize = 253;

/// Modbus exception codes. A heatbus slave answers with the first three;
/// the rest are named so that a master can report them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[repr(u8)]
pub enum Exception {
    /// 01: a function code the slave does not support.
    IllegalFunction = 0x01,
    /// 02: a register outside the device's block, or not writable.
    IllegalDataAddress = 0x02,
    /// 03: a malformed request, or a value the register does not take.
    IllegalDataValue = 0x03,
    /// 04: the slave failed while carrying the request out.
    ServerDeviceFailure = 0x04,
    /// 05: accepted, but it will take long.
    Acknowledge = 0x05,
    /// 06: busy with an earlier request.
    ServerDeviceBusy = 0x06,
    /// 08: the slave's memory failed a parity check.
    MemoryParityError = 0x08,
    /// 0A: a gateway has no path to the target.
    GatewayPathUnavailable = 0x0A,
    /// 0B: a gateway's target did not answer.
    GatewayTargetFailed = 0x0B,
}

impl Exception {
    /// The code as the exception response carries it.
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// The exception a response's code names; `None` for a code Modbus
    /// does not define.
    pub const fn from_code(code: u8) -> Option<Exception> {
        Some(match code {
            0x01 => Exception::IllegalFunction,
            0x02 => Exception::IllegalDataAddress,
            0x03 => Exception::IllegalDataValue,
            0x04 => Exception::ServerDeviceFailure,
            0x05 => Exception::Acknowledge,
            0x06 => Exception::ServerDeviceBusy,
            0x08 => Exception::MemoryParityError,
            0x0A => Exception::GatewayPathUnavailable,
            0x0B => Exception::GatewayTargetFailed,
            _ => return None,
        })
    }
}

impl fmt::Display for Exception {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self {
            Exception::IllegalFunction => "illegal function",
            Exception::IllegalDataAddress => "illegal data address",
            Exception::IllegalDataValue => "illegal data value",
            Exception::ServerDeviceFailure => "server device failure",
            Exception::Acknowledge => "acknowledge",
            Exception::ServerDeviceBusy => "server device busy",
            Exception::MemoryParityError => "memory parity error",
            Exception::GatewayPathUnavailable => "gateway path unavailable",
            Exception::GatewayTargetFailed => "gateway target failed to respond",
        };
        write!(f, "exception {:02X} ({what})", self.code())
    }
}

impl core::error::Error for Exception {}

/// Big-endian 16-bit words in a borrowed byte slice of even length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Words<'a>(&'a [u8]);

impl<'a> Words<'a> {
    /// `None` if `bytes` has odd length.
    pub fn new(bytes: &'a [u8]) -> Option<Words<'a>> {
        bytes.len().is_multiple_of(2).then_some(Words(bytes))
    }

    /// The number of words.
    pub const fn len(&self) -> usize {
        self.0.len() / 2
    }

    /// Whether there are no words.
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Word `i`, if there is one.
    pub fn get(&self, i: usize) -> Option<u16> {
        self.iter().nth(i)
    }

    /// The words in order.
    pub fn iter(&self) -> impl Iterator<Item = u16> + 'a {
        self.0.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }

    /// Copy into `out`, returning the filled part. `None` if `out` is too short.
    pub fn copy_to<'b>(&self, out: &'b mut [u16]) -> Option<&'b mut [u16]> {
        let out = out.get_mut(..self.len())?;
        for (o, w) in out.iter_mut().zip(self.iter()) {
            *o = w;
        }
        Some(out)
    }
}

/// A request as a slave receives it: register addresses, and counts of
/// registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request<'a> {
    /// Function 0x03: `count` registers from `start`.
    ReadHolding {
        /// The first register.
        start: u16,
        /// How many, 1 to [`MAX_READ`].
        count: u16,
    },
    /// Function 0x06: `value` into the register at `addr`.
    WriteSingle {
        /// The register.
        addr: u16,
        /// What it is to hold.
        value: u16,
    },
    /// Function 0x10: `values` into the registers from `start`.
    WriteMultiple {
        /// The first register.
        start: u16,
        /// 1 to [`MAX_WRITE`] values, in order.
        values: Words<'a>,
    },
}

impl<'a> Request<'a> {
    /// Decode a request PDU, with the exception a slave must answer if it is
    /// not acceptable.
    pub fn decode(pdu: &'a [u8]) -> Result<Request<'a>, Exception> {
        let be = |i: usize| u16::from_be_bytes([pdu[i], pdu[i + 1]]);
        match pdu.first().copied() {
            Some(function::READ_HOLDING) => {
                if pdu.len() != 5 {
                    return Err(Exception::IllegalDataValue);
                }
                let (start, count) = (be(1), be(3));
                if count == 0 || count > MAX_READ {
                    return Err(Exception::IllegalDataValue);
                }
                check_span(start, count)?;
                Ok(Request::ReadHolding { start, count })
            }
            Some(function::WRITE_SINGLE) => {
                if pdu.len() != 5 {
                    return Err(Exception::IllegalDataValue);
                }
                Ok(Request::WriteSingle { addr: be(1), value: be(3) })
            }
            Some(function::WRITE_MULTIPLE) => {
                if pdu.len() < 6 {
                    return Err(Exception::IllegalDataValue);
                }
                let (start, count, bytes) = (be(1), be(3), usize::from(pdu[5]));
                if count == 0 || count > MAX_WRITE || bytes != 2 * usize::from(count) || pdu.len() != 6 + bytes {
                    return Err(Exception::IllegalDataValue);
                }
                check_span(start, count)?;
                Ok(Request::WriteMultiple { start, values: Words(&pdu[6..]) })
            }
            _ => Err(Exception::IllegalFunction),
        }
    }

    /// The request's function code.
    pub const fn function(&self) -> u8 {
        match self {
            Request::ReadHolding { .. } => function::READ_HOLDING,
            Request::WriteSingle { .. } => function::WRITE_SINGLE,
            Request::WriteMultiple { .. } => function::WRITE_MULTIPLE,
        }
    }

    /// First register and number of registers the request touches.
    pub const fn span(&self) -> (u16, u16) {
        match *self {
            Request::ReadHolding { start, count } => (start, count),
            Request::WriteSingle { addr, .. } => (addr, 1),
            #[expect(clippy::cast_possible_truncation, reason = "a request's values fit one frame, at most MAX_WRITE")]
            Request::WriteMultiple { start, values } => (start, values.len() as u16),
        }
    }

    /// Whether the request writes (a broadcast may only write).
    pub const fn is_write(&self) -> bool {
        !matches!(self, Request::ReadHolding { .. })
    }
}

/// The range must not run past register 0xFFFF.
fn check_span(start: u16, count: u16) -> Result<(), Exception> {
    if u32::from(start) + u32::from(count) > 0x1_0000 { Err(Exception::IllegalDataAddress) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_reads_and_rejects_bad_counts() {
        assert_eq!(
            Request::decode(&[0x03, 0x00, 0x10, 0x00, 0x7D]),
            Ok(Request::ReadHolding { start: 0x10, count: 125 })
        );
        assert_eq!(Request::decode(&[0x03, 0x00, 0x10, 0x00, 0x7E]), Err(Exception::IllegalDataValue));
        assert_eq!(Request::decode(&[0x03, 0x00, 0x10, 0x00, 0x00]), Err(Exception::IllegalDataValue));
        assert_eq!(Request::decode(&[0x03, 0xFF, 0xFF, 0x00, 0x02]), Err(Exception::IllegalDataAddress));
        assert_eq!(
            Request::decode(&[0x03, 0xFF, 0xFF, 0x00, 0x01]),
            Ok(Request::ReadHolding { start: 0xFFFF, count: 1 })
        );
    }

    #[test]
    fn decodes_write_multiple_and_checks_byte_count() {
        let pdu = [0x10, 0x00, 0x07, 0x00, 0x02, 0x04, 0x00, 0x32, 0x01, 0x2C];
        let Ok(Request::WriteMultiple { start, values }) = Request::decode(&pdu) else { panic!() };
        assert_eq!(start, 7);
        assert_eq!(values.iter().collect::<Vec<_>>(), [50, 300]);

        let mut bad = pdu;
        bad[5] = 3;
        assert_eq!(Request::decode(&bad), Err(Exception::IllegalDataValue));
        assert_eq!(Request::decode(&pdu[..9]), Err(Exception::IllegalDataValue));
    }

    #[test]
    fn exceptions_display_code_and_meaning() {
        assert_eq!(Exception::IllegalDataAddress.to_string(), "exception 02 (illegal data address)");
        assert_eq!(Exception::GatewayPathUnavailable.to_string(), "exception 0A (gateway path unavailable)");
    }

    #[test]
    fn unknown_functions_are_illegal() {
        assert_eq!(Request::decode(&[0x04, 0, 0, 0, 1]), Err(Exception::IllegalFunction));
        assert_eq!(Request::decode(&[]), Err(Exception::IllegalFunction));
    }
}
