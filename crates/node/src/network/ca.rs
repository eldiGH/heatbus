//! The owner's root certificate for the MQTT broker (§13.12; a proposal,
//! 16.12.2026): a broker on the LAN with a certificate from a CA of the
//! owner's own, trusted beside the public root the firmware carries.
//!
//! It is served at 0x0A00–0x0BFF as bytes, two a register, the earlier in
//! the high byte, padded with 0 bytes, and written in as many requests as
//! its length takes; so no single write has to leave a whole certificate.
//! What counts is the DER its first bytes say ([`Ca::der`]); the TLS
//! client leaves out a root that is no certificate.

use heatbus_registers::coordinator as co;

/// The most bytes of the certificate: an ECDSA root is about 500 to 900.
pub const CA_BYTES: usize = 1024;

/// Where the certificate starts.
pub const MQTT_CA: u16 = co::RANGE_MQTT_CA.first;

const _: () = assert!(
    co::RANGE_MQTT_CA.last as usize + 1 - MQTT_CA as usize == CA_BYTES / 2,
    "the range holds the certificate, two bytes a register"
);

/// The owner's root certificate, as written; all 0 for none.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Ca {
    bytes: [u8; CA_BYTES],
}

impl core::fmt::Debug for Ca {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.der() {
            Some(der) => write!(f, "Ca({} bytes)", der.len()),
            None if self.is_empty() => f.write_str("Ca(none)"),
            None => f.write_str("Ca(not a certificate)"),
        }
    }
}

impl Ca {
    /// None.
    pub const NONE: Ca = Ca { bytes: [0; CA_BYTES] };

    /// Whether none is written.
    pub fn is_empty(&self) -> bool {
        self.bytes.iter().all(|&b| b == 0)
    }

    /// Register `i` of the range.
    pub fn word(&self, i: usize) -> u16 {
        u16::from_be_bytes([
            self.bytes.get(2 * i).copied().unwrap_or(0),
            self.bytes.get(2 * i + 1).copied().unwrap_or(0),
        ])
    }

    /// With `values` written from register `n`; `None` past the range.
    pub fn written(&self, n: usize, values: &[u16]) -> Option<Ca> {
        if 2 * (n + values.len()) > CA_BYTES {
            return None;
        }
        let mut ca = *self;
        for (i, value) in values.iter().enumerate() {
            let [high, low] = value.to_be_bytes();
            ca.bytes[2 * (n + i)] = high;
            ca.bytes[2 * (n + i) + 1] = low;
        }
        Some(ca)
    }

    /// The certificate: the DER SEQUENCE the first bytes start, where it
    /// fits; `None` for none, or for bytes that do not start one.
    pub fn der(&self) -> Option<&[u8]> {
        let (header, length) = match self.bytes {
            [0x30, n, ..] if n < 0x80 => (2, usize::from(n)),
            [0x30, 0x81, n, ..] => (3, usize::from(n)),
            [0x30, 0x82, high, low, ..] => (4, usize::from(u16::from_be_bytes([high, low]))),
            _ => return None,
        };
        self.bytes.get(..header + length)
    }

    /// The certificate `der`, whole: `None` where it is not one DER SEQUENCE
    /// that fits. Whether it is a certificate the TLS client can use is not
    /// told by that.
    pub fn of(der: &[u8]) -> Option<Ca> {
        Ca::from_bytes(der).filter(|ca| ca.der() == Some(der))
    }

    /// What is stored: the bytes up to the last that is not 0.
    pub fn stored(&self) -> &[u8] {
        let end = self.bytes.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        &self.bytes[..end]
    }

    /// From stored bytes; `None` for more than [`CA_BYTES`].
    pub fn from_bytes(stored: &[u8]) -> Option<Ca> {
        let mut ca = Ca::NONE;
        ca.bytes.get_mut(..stored.len())?.copy_from_slice(stored);
        Some(ca)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `der` written over the bus, a request of at most 100 registers.
    fn written(der: &[u8]) -> Ca {
        let mut padded = [0u8; CA_BYTES];
        padded[..der.len()].copy_from_slice(der);
        let words: [u16; CA_BYTES / 2] =
            core::array::from_fn(|i| u16::from_be_bytes([padded[2 * i], padded[2 * i + 1]]));
        words.chunks(100).enumerate().fold(Ca::NONE, |ca, (k, chunk)| ca.written(100 * k, chunk).unwrap())
    }

    #[test]
    fn a_certificate_written_in_pieces_reads_back_and_is_its_der() {
        let mut der = [0xAA; 300];
        der[..4].copy_from_slice(&[0x30, 0x82, 0x01, 0x28]);
        let ca = written(&der);
        assert_eq!(ca.der(), Some(&der[..]));
        assert_eq!(ca.word(0), 0x3082);
        assert_eq!(ca.stored(), &der[..]);
        assert_eq!(Ca::from_bytes(ca.stored()), Some(ca));
        assert!(Ca::NONE.written(CA_BYTES / 2 - 1, &[1, 2]).is_none(), "past the range");
    }

    #[test]
    fn bytes_that_start_no_sequence_or_run_past_the_range_are_no_certificate() {
        assert_eq!(Ca::NONE.der(), None);
        assert!(Ca::NONE.is_empty());
        assert_eq!(written(&[0x31, 0x03, 1, 2, 3]).der(), None);
        assert_eq!(written(&[0x30, 0x82, 0x10, 0x00]).der(), None, "4 KiB claimed");
        assert_eq!(written(&[0x30, 0x03, 1, 2, 3]).der(), Some(&[0x30, 0x03, 1, 2, 3][..]));
        assert!(Ca::from_bytes(&[1; CA_BYTES + 1]).is_none());
        assert_eq!(Ca::of(&[0x30, 0x03, 1, 2, 3]), Some(written(&[0x30, 0x03, 1, 2, 3])));
        for bad in [&[][..], &[0x30, 0x03, 1, 2], &[0x30, 0x03, 1, 2, 3, 4], &[0x31, 0x01, 1]] {
            assert_eq!(Ca::of(bad), None, "{bad:?}");
        }
    }
}
