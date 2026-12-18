//! RTU framing: `[unit][PDU][CRC lo][CRC hi]`.
//!
//! [`Receiver`] assembles frames from bytes as they arrive. The end of a frame
//! is found from its length, which the function code determines; see the
//! crate docs for why silence is not used. The transport calls
//! [`Receiver::idle`] when the line has been quiet for longer than any burst
//! delay it can produce. That discards a partial frame, ends discarding after
//! an error, and closes a frame whose function code has no known length.

use core::fmt;

use crate::crc;
use crate::pdu::function;

/// Largest ADU: unit id + 253-byte PDU + CRC.
pub const MAX_ADU: usize = 256;

/// Which side's frames a receiver assembles: a slave receives requests, a
/// master responses. Their layouts differ for the same function code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Direction {
    /// Master to slave.
    Request,
    /// Slave to master.
    Response,
}

/// What the first bytes of a frame say about its length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect {
    /// Not enough bytes yet to tell.
    More,
    /// The whole ADU is this long.
    Len(usize),
    /// A function code without a known layout: the frame ends at silence.
    Unknown,
}

/// Total ADU length implied by the received prefix `adu`.
pub fn expected_len(dir: Direction, adu: &[u8]) -> Expect {
    let Some(&fc) = adu.get(1) else { return Expect::More };
    match dir {
        Direction::Request => match fc {
            function::READ_COILS
            | function::READ_DISCRETE_INPUTS
            | function::READ_HOLDING
            | function::READ_INPUT
            | function::WRITE_SINGLE_COIL
            | function::WRITE_SINGLE => Expect::Len(8),
            function::WRITE_MULTIPLE_COILS | function::WRITE_MULTIPLE => match adu.get(6) {
                Some(&bytes) => Expect::Len(9 + usize::from(bytes)),
                None => Expect::More,
            },
            _ => Expect::Unknown,
        },
        Direction::Response => match fc {
            f if f & function::EXCEPTION_BIT != 0 => Expect::Len(5),
            function::READ_COILS | function::READ_DISCRETE_INPUTS | function::READ_HOLDING | function::READ_INPUT => {
                match adu.get(2) {
                    Some(&bytes) => Expect::Len(5 + usize::from(bytes)),
                    None => Expect::More,
                }
            }
            function::WRITE_SINGLE_COIL
            | function::WRITE_SINGLE
            | function::WRITE_MULTIPLE_COILS
            | function::WRITE_MULTIPLE => Expect::Len(8),
            _ => Expect::Unknown,
        },
    }
}

/// A received frame with a valid CRC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Adu<'a> {
    /// The unit id it is addressed to (a request) or comes from (a reply).
    pub unit: u8,
    /// Function code and data, CRC stripped.
    pub pdu: &'a [u8],
}

/// Why a frame was dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum FrameError {
    /// Complete by length, but the CRC does not match.
    Crc,
    /// More than [`MAX_ADU`] bytes without a valid frame.
    Overflow,
    /// The line went idle in the middle of a frame.
    Truncated,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FrameError::Crc => "bad CRC",
            FrameError::Overflow => "frame too long",
            FrameError::Truncated => "frame cut short",
        })
    }
}

impl core::error::Error for FrameError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Collecting,
    /// After an error: drop bytes until the line goes idle.
    Discarding,
    /// A frame was just returned; the next byte starts a new one.
    Done,
}

/// Streaming frame assembler.
pub struct Receiver {
    dir: Direction,
    buf: [u8; MAX_ADU],
    len: usize,
    state: State,
}

impl Receiver {
    /// Empty, assembling `dir`'s frames.
    pub const fn new(dir: Direction) -> Receiver {
        Receiver { dir, buf: [0; MAX_ADU], len: 0, state: State::Collecting }
    }

    /// Feed one byte. Returns a frame, or the reason one was dropped, when a
    /// frame ends at this byte.
    pub fn push(&mut self, byte: u8) -> Option<Result<Adu<'_>, FrameError>> {
        match self.state {
            State::Discarding => return None,
            State::Done => self.clear(),
            State::Collecting => {}
        }
        if self.len == MAX_ADU {
            self.state = State::Discarding;
            return Some(Err(FrameError::Overflow));
        }
        self.buf[self.len] = byte;
        self.len += 1;
        match expected_len(self.dir, &self.buf[..self.len]) {
            Expect::Len(n) if n > MAX_ADU => {
                self.state = State::Discarding;
                Some(Err(FrameError::Overflow))
            }
            Expect::Len(n) if n == self.len => Some(self.finish()),
            _ => None,
        }
    }

    /// The line has been silent. Closes an unknown-length frame, reports a
    /// truncated one, and ends discarding.
    pub fn idle(&mut self) -> Option<Result<Adu<'_>, FrameError>> {
        match self.state {
            State::Discarding | State::Done => {
                self.clear();
                None
            }
            State::Collecting if self.len == 0 => None,
            State::Collecting if expected_len(self.dir, &self.buf[..self.len]) == Expect::Unknown => {
                Some(self.finish())
            }
            State::Collecting => {
                self.clear();
                Some(Err(FrameError::Truncated))
            }
        }
    }

    /// The frame that [`push`](Self::push) or [`idle`](Self::idle) last
    /// returned, until the next byte or [`clear`](Self::clear). Lets a caller
    /// that had to drop the borrow of the result (to leave a loop, say) take
    /// the frame without copying it.
    pub fn frame(&self) -> Option<Adu<'_>> {
        (self.state == State::Done).then(|| self.adu())
    }

    /// Whether a frame is partly received (the transport should keep its
    /// idle timer running).
    pub fn in_frame(&self) -> bool {
        self.state != State::Done && self.len > 0
    }

    /// Drops whatever was received: the next byte starts a frame.
    pub const fn clear(&mut self) {
        self.len = 0;
        self.state = State::Collecting;
    }

    /// The frame received whole: checked, and returned if its CRC holds.
    fn finish(&mut self) -> Result<Adu<'_>, FrameError> {
        if self.len >= 4 && crc::check(&self.buf[..self.len]) {
            self.state = State::Done;
            Ok(self.adu())
        } else {
            // Whatever follows a corrupt frame cannot be trusted to start a
            // new one: wait for silence.
            self.state = State::Discarding;
            Err(FrameError::Crc)
        }
    }

    /// The frame in the buffer: unit id, then the PDU without the CRC.
    fn adu(&self) -> Adu<'_> {
        Adu { unit: self.buf[0], pdu: &self.buf[1..self.len - 2] }
    }
}

/// Complete an ADU whose PDU is already at `out[1..1 + pdu_len]`: write the
/// unit id and append the CRC. Returns the ADU length.
pub fn seal(out: &mut [u8], unit: u8, pdu_len: usize) -> usize {
    out[0] = unit;
    let n = 1 + pdu_len;
    let crc = crc::crc16(&out[..n]).to_le_bytes();
    out[n..n + 2].copy_from_slice(&crc);
    n + 2
}

/// Line timing per the Modbus serial line specification.
pub mod timing {
    /// Bits per character at 8N1: start, 8 data, stop.
    pub const BITS_8N1: u32 = 10;

    /// Duration of one character, in µs (rounded up).
    pub const fn char_us(baud: u32, bits: u32) -> u32 {
        (bits * 1_000_000).div_ceil(baud)
    }

    /// The inter-frame silence above 115200 baud, in µs, where heatbus
    /// leaves the Modbus rule (§5.5; proposal, 18.12.2026). Modbus fixes
    /// 1750 µs from 19200 baud up, so that a receiver can end a frame by a
    /// timer; heatbus ends frames by their length, and the silence only has
    /// to cover both ends turning their line around. At 1 Mbaud a firmware
    /// chunk takes 2.5 ms on the line, and two silences of 1750 µs each
    /// were more than half of a transfer.
    pub const FAST_T35_US: u32 = 500;

    /// t3.5, the inter-frame silence: fixed at 1750 µs above 19200 baud,
    /// and at [`FAST_T35_US`] above 115200.
    pub const fn t35_us(baud: u32, bits: u32) -> u32 {
        if baud > 115_200 {
            FAST_T35_US
        } else if baud > 19_200 {
            1_750
        } else {
            (7 * bits * 1_000_000).div_ceil(2 * baud)
        }
    }

    /// t1.5, the longest gap allowed inside a frame; fixed at 750 µs above 19200 baud.
    pub const fn t15_us(baud: u32, bits: u32) -> u32 {
        if baud > 19_200 { 750 } else { (3 * bits * 1_000_000).div_ceil(2 * baud) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(bytes: &[u8]) -> Vec<u8> {
        let mut v = bytes.to_vec();
        v.extend_from_slice(&crc::crc16(bytes).to_le_bytes());
        v
    }

    fn feed(rx: &mut Receiver, bytes: &[u8]) -> Vec<Result<(u8, Vec<u8>), FrameError>> {
        let mut out = Vec::new();
        for &b in bytes {
            if let Some(r) = rx.push(b) {
                out.push(r.map(|a| (a.unit, a.pdu.to_vec())));
            }
        }
        out
    }

    #[test]
    fn read_request_ends_at_eight_bytes() {
        let mut rx = Receiver::new(Direction::Request);
        let got = feed(&mut rx, &[0x01, 0x03, 0x00, 0x00, 0x00, 0x0A, 0xC5, 0xCD]);
        assert_eq!(got, [Ok((1, vec![0x03, 0x00, 0x00, 0x00, 0x0A]))]);
    }

    #[test]
    fn back_to_back_frames_split_by_length() {
        let a = frame(&[0x01, 0x06, 0x00, 0x09, 0x00, 0xD7]);
        let b = frame(&[0x01, 0x10, 0x00, 0x07, 0x00, 0x02, 0x04, 0x00, 0x32, 0x01, 0x2C]);
        let mut rx = Receiver::new(Direction::Request);
        let got = feed(&mut rx, &[a.clone(), b.clone()].concat());
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].as_ref().unwrap().1, a[1..a.len() - 2]);
        assert_eq!(got[1].as_ref().unwrap().1, b[1..b.len() - 2]);
    }

    #[test]
    fn bad_crc_discards_until_idle() {
        let mut bad = frame(&[0x01, 0x03, 0x00, 0x00, 0x00, 0x01]);
        bad[7] ^= 0xFF;
        let good = frame(&[0x01, 0x03, 0x00, 0x00, 0x00, 0x01]);
        let mut rx = Receiver::new(Direction::Request);
        assert_eq!(feed(&mut rx, &bad), [Err(FrameError::Crc)]);
        // Bytes before the silence are dropped, even a valid frame.
        assert!(feed(&mut rx, &good).is_empty());
        assert_eq!(rx.idle().map(|r| r.is_ok()), None);
        assert_eq!(feed(&mut rx, &good).len(), 1);
    }

    #[test]
    fn the_last_frame_stays_until_the_next_byte() {
        let f = frame(&[0x01, 0x03, 0x00, 0x00, 0x00, 0x01]);
        let mut rx = Receiver::new(Direction::Request);
        assert_eq!(feed(&mut rx, &f).len(), 1);
        assert_eq!(rx.frame(), Some(Adu { unit: 1, pdu: &f[1..6] }));
        rx.push(0x01);
        assert_eq!(rx.frame(), None);
        rx.clear();
        assert_eq!(rx.frame(), None);
    }

    #[test]
    fn idle_mid_frame_is_truncation() {
        let mut rx = Receiver::new(Direction::Request);
        assert!(feed(&mut rx, &[0x01, 0x03, 0x00]).is_empty());
        assert!(rx.in_frame());
        assert!(matches!(rx.idle(), Some(Err(FrameError::Truncated))));
        assert!(!rx.in_frame());
    }

    #[test]
    fn unknown_function_closes_at_idle() {
        let f = frame(&[0x01, 0x2B, 0x0E, 0x01, 0x00]);
        let mut rx = Receiver::new(Direction::Request);
        assert!(feed(&mut rx, &f).is_empty());
        let adu = rx.idle().unwrap().unwrap();
        assert_eq!(adu.pdu, &f[1..f.len() - 2]);
    }

    #[test]
    fn responses_use_byte_count_and_exception_lengths() {
        let read = frame(&[0x01, 0x03, 0x04, 0x00, 0x01, 0x00, 0x02]);
        let exc = frame(&[0x01, 0x83, 0x02]);
        let mut rx = Receiver::new(Direction::Response);
        assert_eq!(feed(&mut rx, &[read, exc].concat()).iter().filter(|r| r.is_ok()).count(), 2);
    }

    #[test]
    fn garbage_overflows_then_recovers() {
        let mut rx = Receiver::new(Direction::Request);
        // An unknown function code never completes by length.
        let junk = [0x01, 0x55].iter().chain([0xAA; 300].iter()).copied().collect::<Vec<_>>();
        let got = feed(&mut rx, &junk);
        assert_eq!(got, [Err(FrameError::Overflow)]);
        rx.idle();
        assert_eq!(feed(&mut rx, &frame(&[0x01, 0x03, 0x00, 0x00, 0x00, 0x01])).len(), 1);
    }

    #[test]
    fn seal_appends_crc_low_byte_first() {
        let mut out = [0u8; 16];
        out[1..6].copy_from_slice(&[0x03, 0x00, 0x00, 0x00, 0x0A]);
        let n = seal(&mut out, 1, 5);
        assert_eq!(&out[..n], &[0x01, 0x03, 0x00, 0x00, 0x00, 0x0A, 0xC5, 0xCD]);
    }

    #[test]
    fn timing_at_9600_8n1() {
        use timing::*;
        assert_eq!(char_us(9600, BITS_8N1), 1042);
        assert_eq!(t35_us(9600, BITS_8N1), 3646);
        assert_eq!(t15_us(9600, BITS_8N1), 1563);
        assert_eq!(t35_us(115_200, BITS_8N1), 1750);
        assert_eq!(t35_us(1_000_000, BITS_8N1), FAST_T35_US, "heatbus's own, above 115200");
    }
}
