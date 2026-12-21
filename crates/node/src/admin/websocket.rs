//! The admin page's live feed is a WebSocket (RFC 6455; owner, 20.12.2026):
//! the handshake's accept key ([`accept`]), the client's frames read in
//! place ([`Frame::parse`]), and the server's frame header
//! ([`header`]).
//!
//! What the feed takes is small: text messages whole in one frame that
//! fits the caller's buffer, and the control frames. A fragmented message,
//! a binary one or one too long closes the connection with the code RFC
//! 6455 gives for it ([`Close`]), as do the protocol's errors: a frame not
//! masked, reserved bits set, a control frame over 125 bytes or
//! fragmented.
//!
//! The platform reads bytes into a buffer, calls [`Frame::parse`] on what
//! it holds, acts on the frame and drops its bytes (`Frame::len`), and
//! writes each message as [`header`] and then its payload.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sha1::{Digest, Sha1};

/// The GUID RFC 6455 joins to the client's key.
const GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// The accept key's characters: base64 of SHA-1's 20 bytes.
pub const ACCEPT_CHARS: usize = 28;
/// The most a control frame's payload holds.
const MAX_CONTROL: usize = 125;
/// The longest server frame [`header`] writes the header of.
pub const MAX_SENT: usize = u16::MAX as usize;

/// `Sec-WebSocket-Accept` for the client's `Sec-WebSocket-Key`, if that
/// is one: base64 of 16 bytes.
pub fn accept(key: &str) -> Option<[u8; ACCEPT_CHARS]> {
    let mut nonce = [0; 18];
    (STANDARD.decode_slice(key, &mut nonce).ok()? == 16).then_some(())?;
    let mut sha = Sha1::new();
    sha.update(key.as_bytes());
    sha.update(GUID);
    let mut out = [0; ACCEPT_CHARS];
    STANDARD.encode_slice(sha.finalize(), &mut out).ok()?;
    Some(out)
}

/// What a frame is (RFC 6455 §5.2), the kinds the feed knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Opcode {
    /// A text message.
    Text = 0x1,
    /// The connection is closing.
    Close = 0x8,
    /// Asks for a [`Opcode::Pong`].
    Ping = 0x9,
    /// Answers a [`Opcode::Ping`], or keeps a connection alive.
    Pong = 0xA,
}

/// Why the server closes a connection: the close frame's status code (RFC
/// 6455 §7.4.1), and one of the page's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Close {
    /// The client closed it, or the server is done.
    Normal = 1000,
    /// The server is going away: a restart it was asked for, a new image's
    /// too. The page says so, rather than that the root is lost.
    GoingAway = 1001,
    /// The client broke the protocol.
    Protocol = 1002,
    /// A binary message, or a fragmented one.
    Unsupported = 1003,
    /// A message that is not UTF-8.
    InvalidText = 1007,
    /// A message longer than the server takes.
    TooBig = 1009,
    /// The session ended while the feed was open: a logout everywhere, a
    /// new password, a year since the login. The page asks for the
    /// password.
    SessionEnded = 4001,
}

impl Close {
    /// The close frame's payload: the code.
    pub const fn payload(self) -> [u8; 2] {
        (self as u16).to_be_bytes()
    }
}

/// A client's frame, its payload unmasked in the caller's buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Frame {
    /// What it is.
    pub opcode: Opcode,
    /// Where its payload lies in the buffer.
    pub payload: (usize, usize),
    /// Its bytes, header included: what to drop from the buffer's front.
    pub len: usize,
}

impl Frame {
    /// The frame at the start of `buf`, of which the first `filled` bytes
    /// have come, unmasked in place; `Ok(None)` while not all of it has
    /// come, which never holds once `buf` is full; `Err` where it ends the
    /// connection, also where the frame cannot fit in `buf`.
    pub fn parse(buf: &mut [u8], filled: usize) -> Result<Option<Frame>, Close> {
        let filled = filled.min(buf.len());
        let capacity = buf.len();
        let Some(&[b0, b1]) = buf[..filled].get(..2) else { return Ok(None) };
        let (fin, reserved, opcode) = (b0 & 0x80 != 0, b0 & 0x70, b0 & 0x0F);
        let (masked, short) = (b1 & 0x80 != 0, usize::from(b1 & 0x7F));
        if reserved != 0 || !masked {
            return Err(Close::Protocol);
        }
        let opcode = match opcode {
            0x1 => Opcode::Text,
            0x8 => Opcode::Close,
            0x9 => Opcode::Ping,
            0xA => Opcode::Pong,
            0x0 | 0x2 => return Err(Close::Unsupported),
            _ => return Err(Close::Protocol),
        };
        let control = opcode as u8 & 0x8 != 0;
        if control && (!fin || short > MAX_CONTROL) {
            return Err(Close::Protocol);
        }
        if !fin {
            return Err(Close::Unsupported);
        }
        // A length in the longer form must not fit the shorter (§5.2).
        let (len, at) = match short {
            126 => match buf[..filled].get(2..4) {
                Some(&[hi, lo]) => match usize::from(u16::from_be_bytes([hi, lo])) {
                    n if n < 126 => return Err(Close::Protocol),
                    n => (n, 4),
                },
                _ => return Ok(None),
            },
            127 => match buf[..filled].get(2..10) {
                Some(bytes) => match u64::from_be_bytes(bytes.try_into().map_err(|_| Close::Protocol)?) {
                    n if n <= 0xFFFF || n >> 63 != 0 => return Err(Close::Protocol),
                    n => (usize::try_from(n).map_err(|_| Close::TooBig)?, 10),
                },
                None => return Ok(None),
            },
            n => (n, 2),
        };
        let start: usize = at + 4;
        let end = start.checked_add(len).ok_or(Close::TooBig)?;
        if end > capacity {
            return Err(Close::TooBig);
        }
        if end > filled {
            return Ok(None);
        }
        let mask = [buf[at], buf[at + 1], buf[at + 2], buf[at + 3]];
        for (i, b) in buf[start..end].iter_mut().enumerate() {
            *b ^= mask[i % 4];
        }
        Ok(Some(Frame { opcode, payload: (start, end), len: end }))
    }
}

/// The header of a server's frame of `opcode` with a payload of `len`
/// bytes (at most [`MAX_SENT`]), unmasked as a server's are: its bytes in
/// `out`, and how many.
pub fn header(opcode: Opcode, len: usize, out: &mut [u8; 4]) -> usize {
    out[0] = 0x80 | opcode as u8;
    match u16::try_from(len) {
        Ok(n) if n < 126 => {
            out[1] = n.to_be_bytes()[1];
            2
        }
        Ok(n) => {
            out[1] = 126;
            out[2..4].copy_from_slice(&n.to_be_bytes());
            4
        }
        Err(_) => {
            debug_assert!(false, "a frame of at most MAX_SENT bytes");
            out[1] = 126;
            out[2..4].copy_from_slice(&u16::MAX.to_be_bytes());
            4
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A client's frame of `opcode`, masked.
    fn client(first: u8, payload: &[u8]) -> Vec<u8> {
        let mask = [0x37, 0xFA, 0x21, 0x3D];
        let mut out = vec![first];
        match payload.len() {
            n if n < 126 => out.push(0x80 | u8::try_from(n).unwrap()),
            n if n <= 0xFFFF => {
                out.push(0xFE);
                out.extend(u16::try_from(n).unwrap().to_be_bytes());
            }
            n => {
                out.push(0xFF);
                out.extend((n as u64).to_be_bytes());
            }
        }
        out.extend(mask);
        out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        out
    }

    #[test]
    fn the_accept_key_is_rfc_6455s() {
        let accept = accept("dGhlIHNhbXBsZSBub25jZQ==").unwrap();
        assert_eq!(&accept, b"s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
        assert_eq!(super::accept("dGhlIHNhbXBsZQ=="), None, "not 16 bytes");
        assert_eq!(super::accept("not base64!"), None);
    }

    #[test]
    fn a_masked_text_frame_is_read_in_place() {
        let mut buf = client(0x81, b"Hello");
        let n = buf.len();
        let frame = Frame::parse(&mut buf, n).unwrap().unwrap();
        assert_eq!(frame.opcode, Opcode::Text);
        assert_eq!(frame.len, buf.len());
        assert_eq!(&buf[frame.payload.0..frame.payload.1], b"Hello");
    }

    #[test]
    fn a_frame_not_yet_whole_waits() {
        let whole = client(0x81, &[b'x'; 300]);
        let mut buf = vec![0; 1024];
        buf[..whole.len()].copy_from_slice(&whole);
        for n in 0..whole.len() {
            assert_eq!(Frame::parse(&mut buf.clone(), n), Ok(None), "{n} bytes");
        }
        assert_eq!(Frame::parse(&mut buf, whole.len()).unwrap().unwrap().payload, (8, 308), "a 16-bit length");
    }

    #[test]
    fn what_the_feed_does_not_take_closes_it() {
        let parse = |bytes: Vec<u8>| {
            let (mut bytes, n) = (bytes.clone(), bytes.len());
            Frame::parse(&mut bytes, n)
        };
        assert_eq!(parse(client(0x82, b"bin")), Err(Close::Unsupported), "binary");
        assert_eq!(parse(client(0x01, b"part")), Err(Close::Unsupported), "fragmented");
        assert_eq!(parse(client(0x80, b"rest")), Err(Close::Unsupported), "a continuation");
        assert_eq!(parse(client(0xC1, b"x")), Err(Close::Protocol), "a reserved bit");
        assert_eq!(parse(client(0x83, b"x")), Err(Close::Protocol), "a reserved opcode");
        assert_eq!(parse(client(0x09, b"x")), Err(Close::Protocol), "a fragmented ping");
        assert_eq!(parse(client(0x89, &[0; 126])), Err(Close::Protocol), "a long ping");
        assert_eq!(parse(vec![0x81, 0x01, b'x']), Err(Close::Protocol), "not masked");
        let mut long = vec![0; 1024];
        long[..20].copy_from_slice(&client(0x81, &vec![0; 70_000])[..20]);
        assert_eq!(Frame::parse(&mut long, 20), Err(Close::TooBig), "longer than the buffer");
        let mut huge = vec![0x81, 0xFF, 0x7F, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(Frame::parse(&mut huge, 14), Err(Close::TooBig), "2^63 − 2^56 bytes");
        let mut top = vec![0x81, 0xFF, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(Frame::parse(&mut top, 14), Err(Close::Protocol), "the 64-bit length's top bit");
    }

    #[test]
    fn a_length_longer_than_it_needs_is_refused() {
        let mut short_in_16 = vec![0x81, 0xFE, 0, 5, 0, 0, 0, 0, 1, 2, 3, 4, 5];
        assert_eq!(Frame::parse(&mut short_in_16, 13), Err(Close::Protocol));
        let mut short_in_64 = vec![0x81, 0xFF, 0, 0, 0, 0, 0, 0, 0, 200, 0, 0, 0, 0];
        assert_eq!(Frame::parse(&mut short_in_64, 14), Err(Close::Protocol));
    }

    #[test]
    fn control_frames_are_read() {
        let mut buf = client(0x89, b"hi");
        assert_eq!(Frame::parse(&mut buf, 8).unwrap().unwrap().opcode, Opcode::Ping);
        let mut buf = client(0x88, &Close::Normal.payload());
        let frame = Frame::parse(&mut buf, 8).unwrap().unwrap();
        assert_eq!((frame.opcode, &buf[frame.payload.0..frame.payload.1]), (Opcode::Close, &[0x03, 0xE8][..]));
    }

    #[test]
    fn two_frames_in_one_read_come_one_at_a_time() {
        let mut buf = client(0x81, b"one");
        buf.extend(client(0x8A, b""));
        let n = buf.len();
        let first = Frame::parse(&mut buf, n).unwrap().unwrap();
        buf.drain(..first.len);
        assert_eq!(Frame::parse(&mut buf, n - first.len).unwrap().unwrap().opcode, Opcode::Pong);
    }

    #[test]
    fn a_servers_header_says_its_length() {
        let head = |opcode, len| {
            let mut out = [0; 4];
            let n = header(opcode, len, &mut out);
            out[..n].to_vec()
        };
        assert_eq!(head(Opcode::Text, 5), [0x81, 5]);
        assert_eq!(head(Opcode::Text, 125), [0x81, 125]);
        assert_eq!(head(Opcode::Text, 126), [0x81, 126, 0, 126]);
        assert_eq!(head(Opcode::Close, 2), [0x88, 2]);
        assert_eq!(head(Opcode::Text, MAX_SENT), [0x81, 126, 0xFF, 0xFF]);
    }
}
