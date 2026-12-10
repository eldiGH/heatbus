//! Slave side: answer a request from a [`RegisterBank`].

use crate::pdu::{self, Exception, MAX_WRITE, Request, function};
use crate::rtu::{self, Adu, MAX_ADU};

/// A device's registers as the bus sees them.
pub trait RegisterBank {
    /// Fill `out` with the registers from `start`. Fails unless the whole
    /// range is readable.
    fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception>;

    /// Write `values` from `start`: all of them or, on error, none.
    fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception>;
}

/// What [`serve`] did with a frame, for logging and counters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Served {
    /// Length of the reply in the output buffer; `None` = send nothing.
    pub reply: Option<usize>,
    /// The request's function code (0 for an empty frame).
    pub function: u8,
    /// First register and count the request asked for (0, 0 if undecodable).
    pub start: u16,
    /// See `start`.
    pub count: u16,
    /// The exception the request was refused with, answered or not.
    pub exception: Option<Exception>,
    /// The frame was for another unit id.
    pub ignored: bool,
}

/// Unit id 0: execute writes, never reply.
pub const BROADCAST: u8 = 0;

/// Handle one received frame addressed to `unit`. The reply, if any, is
/// written to `out`.
pub fn serve(unit: u8, adu: Adu<'_>, bank: &mut impl RegisterBank, out: &mut [u8; MAX_ADU]) -> Served {
    let function = adu.pdu.first().copied().unwrap_or(0);
    let mut served = Served { reply: None, function, start: 0, count: 0, exception: None, ignored: false };
    let broadcast = adu.unit == BROADCAST;
    if adu.unit != unit && !broadcast {
        served.ignored = true;
        return served;
    }

    let result = Request::decode(adu.pdu).and_then(|req| {
        (served.start, served.count) = req.span();
        if broadcast && !req.is_write() {
            // A broadcast read cannot be answered; ignore it.
            served.ignored = true;
            return Ok(0);
        }
        execute(req, bank, &mut out[1..])
    });

    match result {
        Ok(_) if broadcast || served.ignored => {}
        Ok(pdu_len) => served.reply = Some(rtu::seal(out, unit, pdu_len)),
        Err(e) => {
            served.exception = Some(e);
            if !broadcast {
                out[1] = function | function::EXCEPTION_BIT;
                out[2] = e.code();
                served.reply = Some(rtu::seal(out, unit, 2));
            }
        }
    }
    served
}

/// Run a decoded request; on success the response PDU is in `pdu` and its
/// length is returned.
fn execute(req: Request<'_>, bank: &mut impl RegisterBank, pdu: &mut [u8]) -> Result<usize, Exception> {
    match req {
        Request::ReadHolding { start, count } => {
            let mut words = [0u16; pdu::MAX_READ as usize];
            let words = &mut words[..usize::from(count)];
            bank.read(start, words)?;
            pdu[0] = function::READ_HOLDING;
            #[expect(clippy::cast_possible_truncation, reason = "at most MAX_READ registers: 250 bytes")]
            let bytes = (2 * count) as u8;
            pdu[1] = bytes;
            for (i, w) in words.iter().enumerate() {
                pdu[2 + 2 * i..4 + 2 * i].copy_from_slice(&w.to_be_bytes());
            }
            Ok(2 + 2 * usize::from(count))
        }
        Request::WriteSingle { addr, value } => {
            bank.write(addr, &[value])?;
            pdu[0] = function::WRITE_SINGLE;
            pdu[1..3].copy_from_slice(&addr.to_be_bytes());
            pdu[3..5].copy_from_slice(&value.to_be_bytes());
            Ok(5)
        }
        Request::WriteMultiple { start, values } => {
            let mut buf = [0u16; MAX_WRITE as usize];
            let words = values.copy_to(&mut buf).ok_or(Exception::IllegalDataValue)?;
            bank.write(start, words)?;
            pdu[0] = function::WRITE_MULTIPLE;
            pdu[1..3].copy_from_slice(&start.to_be_bytes());
            pdu[3..5].copy_from_slice(&req.span().1.to_be_bytes());
            Ok(5)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::master;
    use crate::rtu::{Direction, Receiver};

    /// Ten registers at 0x0010, of which 0x0012 is read-only.
    struct Bank([u16; 10]);

    impl RegisterBank for Bank {
        fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
            let i = start.checked_sub(0x10).ok_or(Exception::IllegalDataAddress)? as usize;
            let src = self.0.get(i..i + out.len()).ok_or(Exception::IllegalDataAddress)?;
            out.copy_from_slice(src);
            Ok(())
        }

        fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
            let i = start.checked_sub(0x10).ok_or(Exception::IllegalDataAddress)? as usize;
            if i + values.len() > self.0.len() || (i..i + values.len()).contains(&2) {
                return Err(Exception::IllegalDataAddress);
            }
            self.0[i..i + values.len()].copy_from_slice(values);
            Ok(())
        }
    }

    /// Run a request frame through `serve` and return the raw reply.
    fn round_trip(bank: &mut Bank, request: &[u8]) -> (Served, Vec<u8>) {
        let mut rx = Receiver::new(Direction::Request);
        let mut out = [0u8; MAX_ADU];
        for &b in request {
            if let Some(r) = rx.push(b) {
                let served = serve(1, r.unwrap(), bank, &mut out);
                return (served, served.reply.map(|n| out[..n].to_vec()).unwrap_or_default());
            }
        }
        panic!("no complete frame in {request:02x?}");
    }

    #[test]
    fn read_returns_big_endian_words() {
        let mut bank = Bank([0; 10]);
        bank.0[0] = 0x1234;
        bank.0[1] = 0xFFFE;
        let mut req = [0u8; MAX_ADU];
        let n = master::read_holding(1, 0x10, 2, &mut req);
        let (served, reply) = round_trip(&mut bank, &req[..n]);
        assert_eq!(served.exception, None);
        let adu = Adu { unit: reply[0], pdu: &reply[1..reply.len() - 2] };
        let words = master::read_response(adu, 1, 2).unwrap();
        assert_eq!(words.iter().collect::<Vec<_>>(), [0x1234, 0xFFFE]);
    }

    #[test]
    fn write_single_echoes_the_request() {
        let mut bank = Bank([0; 10]);
        let mut req = [0u8; MAX_ADU];
        let n = master::write_single(1, 0x11, 215, &mut req);
        let (_, reply) = round_trip(&mut bank, &req[..n]);
        assert_eq!(reply, req[..n]);
        assert_eq!(bank.0[1], 215);
    }

    #[test]
    fn exceptions_carry_the_function_code_with_the_high_bit() {
        let mut bank = Bank([0; 10]);
        let mut req = [0u8; MAX_ADU];
        let n = master::write_multiple(1, 0x11, &[1, 2], &mut req).unwrap();
        let (served, reply) = round_trip(&mut bank, &req[..n]);
        assert_eq!(served.exception, Some(Exception::IllegalDataAddress));
        assert_eq!(&reply[..3], &[0x01, 0x90, 0x02]);
        assert_eq!(bank.0, [0; 10], "nothing written");
    }

    #[test]
    fn unsupported_function_gets_illegal_function() {
        let mut bank = Bank([0; 10]);
        let mut req = [0x01, 0x04, 0x00, 0x10, 0x00, 0x01, 0, 0];
        let crc = crate::crc::crc16(&req[..6]).to_le_bytes();
        req[6..].copy_from_slice(&crc);
        let (served, reply) = round_trip(&mut bank, &req);
        assert_eq!(served.exception, Some(Exception::IllegalFunction));
        assert_eq!(&reply[..3], &[0x01, 0x84, 0x01]);
    }

    #[test]
    fn other_units_are_ignored_and_broadcast_writes_are_silent() {
        let mut bank = Bank([0; 10]);
        let mut req = [0u8; MAX_ADU];
        let n = master::write_single(7, 0x10, 5, &mut req);
        let (served, reply) = round_trip(&mut bank, &req[..n]);
        assert!(served.ignored && reply.is_empty() && bank.0[0] == 0);

        let n = master::write_single(BROADCAST, 0x10, 5, &mut req);
        let (served, reply) = round_trip(&mut bank, &req[..n]);
        assert!(!served.ignored && reply.is_empty());
        assert_eq!(bank.0[0], 5);

        let n = master::read_holding(BROADCAST, 0x10, 1, &mut req);
        let (served, reply) = round_trip(&mut bank, &req[..n]);
        assert!(served.ignored && reply.is_empty());
    }
}
