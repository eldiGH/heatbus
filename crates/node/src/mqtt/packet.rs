//! MQTT 3.1.1's packets, as far as the root needs them (§13; OASIS MQTT
//! 3.1.1, §2–§3): it connects with a last will, publishes at QoS 0,
//! retained or not, subscribes at QoS 0, and pings; it reads the broker's
//! CONNACK, SUBACK, PINGRESP and the PUBLISH packets of what it subscribed to.
//!
//! Sans-I/O: the encoders write a packet into a buffer and return its
//! length (`None` where it does not fit), and a [`Reader`] gathers bytes as
//! the connection hands them over and yields whole packets. QoS 0 needs no
//! acknowledgements, so a lost message is simply lost: what is retained is
//! sent again on every change and every heartbeat (§13.4).

use core::fmt;

/// Packet types, in the fixed header's high nibble.
const CONNECT: u8 = 1;
const CONNACK: u8 = 2;
const PUBLISH: u8 = 3;
const SUBSCRIBE: u8 = 8;
const SUBACK: u8 = 9;
const PINGREQ: u8 = 12;
const PINGRESP: u8 = 13;
const DISCONNECT: u8 = 14;

/// CONNECT's flags.
const USER: u8 = 0x80;
const PASSWORD: u8 = 0x40;
const WILL_RETAIN: u8 = 0x20;
const WILL: u8 = 0x04;
const CLEAN_SESSION: u8 = 0x02;

/// The largest remaining length that four bytes encode (§2.2.3).
const MAX_REMAINING: usize = 268_435_455;

/// A last will: what the broker publishes when the connection drops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Will<'a> {
    /// Its topic.
    pub topic: &'a str,
    /// Its payload.
    pub payload: &'a [u8],
    /// Whether the broker retains it.
    pub retain: bool,
}

/// What a CONNECT carries.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Connect<'a> {
    /// The client's identifier.
    pub client_id: &'a str,
    /// The user, empty for none.
    pub user: &'a str,
    /// The password, empty for none; left out without a user, which the
    /// standard forbids ([MQTT-3.1.2-22]).
    pub password: &'a str,
    /// The last will.
    pub will: Option<Will<'a>>,
    /// Seconds within which the client sends something, a PINGREQ at
    /// least, or the broker drops it.
    pub keep_alive_s: u16,
}

impl fmt::Debug for Connect<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connect")
            .field("client_id", &self.client_id)
            .field("user", &self.user)
            .field("will", &self.will)
            .field("keep_alive_s", &self.keep_alive_s)
            .finish_non_exhaustive()
    }
}

/// A packet being written into a buffer.
struct Out<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl Out<'_> {
    fn byte(&mut self, b: u8) -> Option<()> {
        *self.buf.get_mut(self.len)? = b;
        self.len += 1;
        Some(())
    }

    fn bytes(&mut self, bytes: &[u8]) -> Option<()> {
        self.buf.get_mut(self.len..self.len + bytes.len())?.copy_from_slice(bytes);
        self.len += bytes.len();
        Some(())
    }

    /// A length-prefixed string or binary (§1.5.3): at most 65535 bytes.
    fn prefixed(&mut self, bytes: &[u8]) -> Option<()> {
        self.bytes(&u16::try_from(bytes.len()).ok()?.to_be_bytes())?;
        self.bytes(bytes)
    }

    /// The fixed header: `first`, then the remaining length.
    fn header(&mut self, first: u8, remaining: usize) -> Option<()> {
        if remaining > MAX_REMAINING {
            return None;
        }
        self.byte(first)?;
        let mut rest = remaining;
        loop {
            #[expect(clippy::cast_possible_truncation, reason = "the low 7 bits")]
            let mut b = (rest % 128) as u8;
            rest /= 128;
            if rest > 0 {
                b |= 0x80;
            }
            self.byte(b)?;
            if rest == 0 {
                return Some(());
            }
        }
    }
}

/// The bytes a length-prefixed field takes.
const fn prefixed(len: usize) -> usize {
    2 + len
}

/// A CONNECT into `out`: its length, or `None` where it does not fit. A
/// clean session, as the root subscribes afresh on every connection.
pub fn connect(c: &Connect<'_>, out: &mut [u8]) -> Option<usize> {
    let password = if c.user.is_empty() { "" } else { c.password };
    let mut flags = CLEAN_SESSION;
    let mut remaining = prefixed(4) + 1 + 1 + 2 + prefixed(c.client_id.len());
    if let Some(will) = c.will {
        flags |= WILL | if will.retain { WILL_RETAIN } else { 0 };
        remaining += prefixed(will.topic.len()) + prefixed(will.payload.len());
    }
    if !c.user.is_empty() {
        flags |= USER;
        remaining += prefixed(c.user.len());
    }
    if !password.is_empty() {
        flags |= PASSWORD;
        remaining += prefixed(password.len());
    }
    let mut o = Out { buf: out, len: 0 };
    o.header(CONNECT << 4, remaining)?;
    o.prefixed(b"MQTT")?;
    o.byte(4)?; // protocol level: 3.1.1
    o.byte(flags)?;
    o.bytes(&c.keep_alive_s.to_be_bytes())?;
    o.prefixed(c.client_id.as_bytes())?;
    if let Some(will) = c.will {
        o.prefixed(will.topic.as_bytes())?;
        o.prefixed(will.payload)?;
    }
    if !c.user.is_empty() {
        o.prefixed(c.user.as_bytes())?;
    }
    if !password.is_empty() {
        o.prefixed(password.as_bytes())?;
    }
    Some(o.len)
}

/// A PUBLISH at QoS 0 into `out`: its length, or `None` where it does not
/// fit.
pub fn publish(topic: &str, payload: &[u8], retain: bool, out: &mut [u8]) -> Option<usize> {
    let mut o = Out { buf: out, len: 0 };
    o.header(PUBLISH << 4 | u8::from(retain), prefixed(topic.len()) + payload.len())?;
    o.prefixed(topic.as_bytes())?;
    o.bytes(payload)?;
    Some(o.len)
}

/// A SUBSCRIBE of `filters` at QoS 0, as packet `id` (not 0), into `out`:
/// its length, or `None` where it does not fit.
pub fn subscribe(id: u16, filters: &[&str], out: &mut [u8]) -> Option<usize> {
    let remaining = 2 + filters.iter().map(|f| prefixed(f.len()) + 1).sum::<usize>();
    let mut o = Out { buf: out, len: 0 };
    // SUBSCRIBE's reserved flags are 0b0010 (§3.8.1).
    o.header(SUBSCRIBE << 4 | 0x02, remaining)?;
    o.bytes(&id.to_be_bytes())?;
    for filter in filters {
        o.prefixed(filter.as_bytes())?;
        o.byte(0)?;
    }
    Some(o.len)
}

/// A PINGREQ.
pub const PING: [u8; 2] = [PINGREQ << 4, 0];
/// A DISCONNECT.
pub const BYE: [u8; 2] = [DISCONNECT << 4, 0];

/// A packet from the broker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Packet<'a> {
    /// The answer to CONNECT: its return code, 0 for accepted (§3.2.2.3).
    ConnAck(u8),
    /// The answer to SUBSCRIBE `id`: whether every filter was granted.
    SubAck {
        /// The SUBSCRIBE's packet identifier.
        id: u16,
        /// Whether no filter was refused (0x80).
        granted: bool,
    },
    /// A message on a topic subscribed to.
    Publish {
        /// Its topic.
        topic: &'a str,
        /// Its payload.
        payload: &'a [u8],
        /// Whether the broker held it retained.
        retain: bool,
    },
    /// The answer to a PINGREQ.
    PingResp,
    /// A packet the root does not use, of this type.
    Other(u8),
}

/// What the broker sent cannot be MQTT: the connection is to be dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Malformed;

impl fmt::Display for Malformed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a malformed MQTT packet")
    }
}

impl core::error::Error for Malformed {}

/// Gathers the broker's bytes into whole packets, in `N` bytes. A packet
/// larger than that is skipped whole, unread: nothing the root subscribes
/// to is that large.
pub struct Reader<const N: usize> {
    buf: [u8; N],
    len: usize,
    /// Bytes of the last packet yielded, dropped at the next call.
    yielded: usize,
    /// Bytes of a packet too large still to skip as they arrive.
    skip: usize,
}

impl<const N: usize> Default for Reader<N> {
    fn default() -> Self {
        Reader::new()
    }
}

impl<const N: usize> Reader<N> {
    /// Empty.
    pub const fn new() -> Reader<N> {
        Reader { buf: [0; N], len: 0, yielded: 0, skip: 0 }
    }

    /// Drop the packet yielded last.
    fn drop_yielded(&mut self) {
        if self.yielded > 0 {
            self.buf.copy_within(self.yielded..self.len, 0);
            self.len -= self.yielded;
            self.yielded = 0;
        }
    }

    /// Where to read the next bytes into; then [`Reader::filled`].
    pub fn space(&mut self) -> &mut [u8] {
        self.drop_yielded();
        &mut self.buf[self.len..]
    }

    /// `n` bytes were read into [`Reader::space`].
    pub fn filled(&mut self, n: usize) {
        let skipped = n.min(self.skip);
        self.skip -= skipped;
        self.buf.copy_within(self.len + skipped..self.len + n, self.len);
        self.len += n - skipped;
    }

    /// The next whole packet, if one has arrived; `Err` where the bytes
    /// cannot be MQTT.
    pub fn packet(&mut self) -> Result<Option<Packet<'_>>, Malformed> {
        self.drop_yielded();
        let Some((header, remaining)) = remaining_length(&self.buf[..self.len])? else { return Ok(None) };
        let total = header + remaining;
        if total > N {
            // Too large to hold: skip it as it arrives.
            let held = self.len.min(total);
            self.skip = total - held;
            self.buf.copy_within(held..self.len, 0);
            self.len -= held;
            return self.packet();
        }
        if self.len < total {
            return Ok(None);
        }
        self.yielded = total;
        parse(self.buf[0], &self.buf[header..total]).map(Some)
    }
}

/// The fixed header's length and the remaining length, once the header
/// has arrived.
fn remaining_length(bytes: &[u8]) -> Result<Option<(usize, usize)>, Malformed> {
    let mut remaining = 0usize;
    for i in 0..4 {
        let Some(&b) = bytes.get(1 + i) else { return Ok(None) };
        remaining |= usize::from(b & 0x7F) << (7 * i);
        if b & 0x80 == 0 {
            return Ok(Some((2 + i, remaining)));
        }
    }
    Err(Malformed)
}

/// The packet of fixed header byte `first` and the rest, `body`.
fn parse(first: u8, body: &[u8]) -> Result<Packet<'_>, Malformed> {
    let word = |at: usize| body.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]])).ok_or(Malformed);
    Ok(match first >> 4 {
        CONNACK => Packet::ConnAck(*body.get(1).ok_or(Malformed)?),
        SUBACK => Packet::SubAck { id: word(0)?, granted: body.get(2..).ok_or(Malformed)?.iter().all(|&c| c < 0x80) },
        PINGRESP => Packet::PingResp,
        PUBLISH => {
            let len = usize::from(word(0)?);
            let topic = body.get(2..2 + len).ok_or(Malformed)?;
            let topic = core::str::from_utf8(topic).map_err(|_| Malformed)?;
            // A packet identifier follows the topic at QoS 1 and 2.
            let qos = (first >> 1) & 0x03;
            let start = 2 + len + if qos > 0 { 2 } else { 0 };
            Packet::Publish { topic, payload: body.get(start..).ok_or(Malformed)?, retain: first & 1 != 0 }
        }
        other => Packet::Other(other),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connect_is_as_the_standard_lays_it_out() {
        let mut out = [0u8; 128];
        let c = Connect {
            client_id: "hb",
            user: "u",
            password: "p",
            will: Some(Will { topic: "t", payload: b"off", retain: true }),
            keep_alive_s: 60,
        };
        let n = connect(&c, &mut out).unwrap();
        #[rustfmt::skip]
        let expected = [
            0x10, 28,
            0, 4, b'M', b'Q', b'T', b'T', 4,
            USER | PASSWORD | WILL_RETAIN | WILL | CLEAN_SESSION, 0, 60,
            0, 2, b'h', b'b',
            0, 1, b't', 0, 3, b'o', b'f', b'f',
            0, 1, b'u',
            0, 1, b'p',
        ];
        assert_eq!(&out[..n], expected);
        assert!(!format!("{c:?}").contains("password"), "the password is never shown");
        let bare = Connect { user: "", password: "", will: None, ..c };
        let n = connect(&bare, &mut out).unwrap();
        assert_eq!(out[9], CLEAN_SESSION);
        assert_eq!(n, 2 + 10 + 4);
        // [MQTT-3.1.2-22]: no password without a user.
        let nobody = Connect { user: "", ..c };
        connect(&nobody, &mut out).unwrap();
        assert_eq!(out[9] & (USER | PASSWORD), 0);
    }

    #[test]
    fn a_publish_carries_its_retain_flag_and_a_long_one_a_longer_length() {
        let mut out = [0u8; 400];
        let n = publish("a/b", b"{}", true, &mut out).unwrap();
        assert_eq!(&out[..n], [0x31, 7, 0, 3, b'a', b'/', b'b', b'{', b'}']);
        let payload = [b'x'; 200];
        let n = publish("t", &payload, false, &mut out).unwrap();
        assert_eq!(&out[..4], [0x30, 0x80 | (203 % 128) as u8, 1, 0], "203 in two bytes");
        assert_eq!(n, 3 + 203);
        assert_eq!(publish("t", &payload, false, &mut [0u8; 100]), None, "does not fit");
    }

    #[test]
    fn a_subscribe_lists_its_filters_at_qos_0() {
        let mut out = [0u8; 64];
        let n = subscribe(7, &["a/+/b", "c"], &mut out).unwrap();
        assert_eq!(&out[..n], [0x82, 14, 0, 7, 0, 5, b'a', b'/', b'+', b'/', b'b', 0, 0, 1, b'c', 0]);
    }

    #[test]
    fn the_reader_yields_whole_packets_however_the_bytes_arrive() {
        let mut stream = vec![0x20, 2, 0, 0, 0x90, 3, 0, 7, 0, 0xD0, 0];
        let mut publish_bytes = [0u8; 32];
        let n = publish("hb/zone/3/setpoint/set", b"21.5", false, &mut publish_bytes).unwrap();
        stream.extend_from_slice(&publish_bytes[..n]);
        // Byte by byte.
        let mut r = Reader::<64>::new();
        let mut seen = Vec::new();
        for &b in &stream {
            r.space()[0] = b;
            r.filled(1);
            while let Some(p) = r.packet().unwrap() {
                seen.push(format!("{p:?}"));
            }
        }
        assert_eq!(
            seen,
            [
                "ConnAck(0)",
                "SubAck { id: 7, granted: true }",
                "PingResp",
                "Publish { topic: \"hb/zone/3/setpoint/set\", payload: [50, 49, 46, 53], retain: false }",
            ]
        );
        // All at once.
        let mut r = Reader::<64>::new();
        r.space()[..stream.len()].copy_from_slice(&stream);
        r.filled(stream.len());
        let mut count = 0;
        while r.packet().unwrap().is_some() {
            count += 1;
        }
        assert_eq!(count, 4);
    }

    #[test]
    fn a_packet_too_large_is_skipped_and_garbage_refused() {
        let mut big = [0u8; 300];
        let n = publish("t", &[b'x'; 250], false, &mut big).unwrap();
        let mut stream = big[..n].to_vec();
        stream.extend_from_slice(&[0xD0, 0]);
        let mut r = Reader::<32>::new();
        let mut seen = Vec::new();
        for chunk in stream.chunks(20) {
            r.space()[..chunk.len()].copy_from_slice(chunk);
            r.filled(chunk.len());
            while let Some(p) = r.packet().unwrap() {
                seen.push(p == Packet::PingResp);
            }
        }
        assert_eq!(seen, [true], "the large one skipped, the next read");
        let mut r = Reader::<32>::new();
        r.space()[..6].copy_from_slice(&[0x30, 0xFF, 0xFF, 0xFF, 0xFF, 0x01]);
        r.filled(6);
        assert_eq!(r.packet(), Err(Malformed));
        let mut r = Reader::<32>::new();
        r.space()[..4].copy_from_slice(&[0x90, 2, 0, 1]);
        r.filled(4);
        assert_eq!(r.packet(), Ok(Some(Packet::SubAck { id: 1, granted: true })));
    }
}
