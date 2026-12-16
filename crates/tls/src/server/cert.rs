//! The admin page's own certificate (§4.9; owner, 16.12.2026: self-signed
//! by default, made on the board): an X.509 v3 certificate for [`NAMES`],
//! signed by its own P-256 key, DER-encoded into a fixed buffer.
//!
//! It depends on the key alone: the same key gives the same certificate,
//! byte for byte (ECDSA signs deterministically, RFC 6979, and the serial
//! number and validity are fixed or come from the key). So the board keeps
//! only the 32-byte key, and makes its certificate at every start, and its
//! [`fingerprint`], which a browser shows, stays the same until the key is
//! renewed.
//!
//! It is valid from 2025 to the end of 9999 (RFC 5280's "no expiry"), so a
//! board whose clock is not set yet serves it as well, and nobody has to
//! accept a new one every year. A browser asks once whether to trust it; a
//! reverse proxy is pointed at it by name (`heatbus`) and given it as the
//! root to trust, or told to skip the check.

use p256::ecdsa::signature::Signer as _;
use sha2_0_10::{Digest, Sha256};

use super::crypto::P256Signing;

/// The names the certificate is for (its subjectAltName): the board's host
/// name, as its DHCP client gives it, and that name on mDNS.
pub const NAMES: [&str; 2] = ["heatbus", "heatbus.local"];
/// The most a certificate takes; it takes about 420 bytes.
pub const MAX_BYTES: usize = 512;

/// The certificate did not fit in [`MAX_BYTES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TooLong;

impl core::fmt::Display for TooLong {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "the certificate is longer than {MAX_BYTES} bytes")
    }
}

impl core::error::Error for TooLong {}

/// The certificate's SHA-256 fingerprint, as browsers show it.
pub fn fingerprint(der: &[u8]) -> [u8; 32] {
    Sha256::digest(der).into()
}

/// The self-signed certificate of `key`, written into `out`: its length.
pub fn self_signed(key: &P256Signing, out: &mut [u8; MAX_BYTES]) -> Result<usize, TooLong> {
    let point = key.0.verifying_key().to_encoded_point(false);
    let point = point.as_bytes();
    // A serial number from the key: positive, 16 bytes, its first not 0.
    let digest: [u8; 32] = Sha256::digest(point).into();
    let mut serial = [0; 16];
    serial.copy_from_slice(&digest[..16]);
    serial[0] = (serial[0] & 0x7F) | 0x40;

    let mut tbs = [0; MAX_BYTES];
    let mut d = Der::new(&mut tbs);
    d.tlv(SEQUENCE, |d| {
        d.tlv(0xA0, |d| d.tlv(INTEGER, |d| d.bytes(&[2]))); // v3
        d.tlv(INTEGER, |d| d.bytes(&serial));
        d.tlv(SEQUENCE, |d| d.tlv(OID, |d| d.bytes(ECDSA_WITH_SHA256)));
        name(d);
        d.tlv(SEQUENCE, |d| {
            d.tlv(UTC_TIME, |d| d.bytes(b"250101000000Z"));
            d.tlv(GENERALIZED_TIME, |d| d.bytes(b"99991231235959Z"));
        });
        name(d);
        d.tlv(SEQUENCE, |d| {
            d.tlv(SEQUENCE, |d| {
                d.tlv(OID, |d| d.bytes(EC_PUBLIC_KEY));
                d.tlv(OID, |d| d.bytes(PRIME256V1));
            });
            d.tlv(BIT_STRING, |d| {
                d.bytes(&[0]);
                d.bytes(point);
            });
        });
        d.tlv(0xA3, |d| {
            d.tlv(SEQUENCE, |d| {
                // basicConstraints, critical: no CA.
                extension(d, BASIC_CONSTRAINTS, true, |d| d.tlv(SEQUENCE, |_| {}));
                // keyUsage, critical: digitalSignature.
                extension(d, KEY_USAGE, true, |d| d.tlv(BIT_STRING, |d| d.bytes(&[7, 0x80])));
                // extKeyUsage: serverAuth.
                extension(d, EXT_KEY_USAGE, false, |d| d.tlv(SEQUENCE, |d| d.tlv(OID, |d| d.bytes(SERVER_AUTH))));
                // subjectAltName: the names, as dNSNames.
                extension(d, SUBJECT_ALT_NAME, false, |d| {
                    d.tlv(SEQUENCE, |d| {
                        for n in NAMES {
                            d.tlv(0x82, |d| d.bytes(n.as_bytes()));
                        }
                    });
                });
            });
        });
    });
    let tbs = d.finish()?;

    let signature: p256::ecdsa::Signature = key.0.sign(tbs);
    let signature = signature.to_der();
    let mut d = Der::new(out);
    d.tlv(SEQUENCE, |d| {
        d.bytes(tbs);
        d.tlv(SEQUENCE, |d| d.tlv(OID, |d| d.bytes(ECDSA_WITH_SHA256)));
        d.tlv(BIT_STRING, |d| {
            d.bytes(&[0]);
            d.bytes(signature.as_bytes());
        });
    });
    Ok(d.finish()?.len())
}

/// The certificate's subject, and so its issuer: CN=heatbus.
fn name(d: &mut Der<'_>) {
    d.tlv(SEQUENCE, |d| {
        d.tlv(SET, |d| {
            d.tlv(SEQUENCE, |d| {
                d.tlv(OID, |d| d.bytes(COMMON_NAME));
                d.tlv(UTF8_STRING, |d| d.bytes(NAMES[0].as_bytes()));
            });
        });
    });
}

/// One extension: its OID, whether critical, and its value's DER.
fn extension(d: &mut Der<'_>, oid: &[u8], critical: bool, value: impl FnOnce(&mut Der<'_>)) {
    d.tlv(SEQUENCE, |d| {
        d.tlv(OID, |d| d.bytes(oid));
        if critical {
            d.tlv(BOOLEAN, |d| d.bytes(&[0xFF]));
        }
        d.tlv(OCTET_STRING, value);
    });
}

const BOOLEAN: u8 = 0x01;
const INTEGER: u8 = 0x02;
const BIT_STRING: u8 = 0x03;
const OCTET_STRING: u8 = 0x04;
const OID: u8 = 0x06;
const UTF8_STRING: u8 = 0x0C;
const UTC_TIME: u8 = 0x17;
const GENERALIZED_TIME: u8 = 0x18;
const SEQUENCE: u8 = 0x30;
const SET: u8 = 0x31;

/// 1.2.840.10045.4.3.2
const ECDSA_WITH_SHA256: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02];
/// 1.2.840.10045.2.1
const EC_PUBLIC_KEY: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01];
/// 1.2.840.10045.3.1.7
const PRIME256V1: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07];
/// 2.5.4.3
const COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03];
/// 2.5.29.19
const BASIC_CONSTRAINTS: &[u8] = &[0x55, 0x1D, 0x13];
/// 2.5.29.15
const KEY_USAGE: &[u8] = &[0x55, 0x1D, 0x0F];
/// 2.5.29.37
const EXT_KEY_USAGE: &[u8] = &[0x55, 0x1D, 0x25];
/// 2.5.29.17
const SUBJECT_ALT_NAME: &[u8] = &[0x55, 0x1D, 0x11];
/// 1.3.6.1.5.5.7.3.1
const SERVER_AUTH: &[u8] = &[0x2B, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01];

/// A DER writer into a fixed buffer. Each value's length is written once
/// its content is: the content moves up to make room where the length
/// takes more than a byte. A write past the buffer is remembered, and
/// [`Der::finish`] reports it.
struct Der<'a> {
    buf: &'a mut [u8],
    len: usize,
    overflow: bool,
}

impl<'a> Der<'a> {
    const fn new(buf: &'a mut [u8]) -> Der<'a> {
        Der { buf, len: 0, overflow: false }
    }

    fn bytes(&mut self, bytes: &[u8]) {
        match self.buf.get_mut(self.len..self.len + bytes.len()) {
            Some(to) if !self.overflow => {
                to.copy_from_slice(bytes);
                self.len += bytes.len();
            }
            _ => self.overflow = true,
        }
    }

    /// A value of `tag` whose content `content` writes.
    fn tlv(&mut self, tag: u8, content: impl FnOnce(&mut Der<'a>)) {
        self.bytes(&[tag, 0]);
        let start = self.len;
        content(self);
        if self.overflow {
            return;
        }
        let n = self.len - start;
        let mut length = [0; 3];
        let length = match (u8::try_from(n), u16::try_from(n)) {
            (Ok(b), _) if b < 0x80 => {
                length[0] = b;
                &length[..1]
            }
            (Ok(b), _) => {
                length[..2].copy_from_slice(&[0x81, b]);
                &length[..2]
            }
            (_, Ok(w)) => {
                let [hi, lo] = w.to_be_bytes();
                length.copy_from_slice(&[0x82, hi, lo]);
                &length[..]
            }
            _ => {
                self.overflow = true;
                return;
            }
        };
        // The placeholder took one byte.
        let extra = length.len() - 1;
        if self.len + extra > self.buf.len() {
            self.overflow = true;
            return;
        }
        self.buf.copy_within(start..self.len, start + extra);
        self.buf[start - 1..start + extra].copy_from_slice(length);
        self.len += extra;
    }

    fn finish(self) -> Result<&'a [u8], TooLong> {
        if self.overflow { Err(TooLong) } else { Ok(&self.buf[..self.len]) }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use alloc::sync::Arc;
    use alloc::vec;
    use rustls::pki_types::{CertificateDer, ServerName};

    fn key(byte: u8) -> P256Signing {
        P256Signing::from_scalar(&[byte; 32]).unwrap()
    }

    fn cert(byte: u8) -> std::vec::Vec<u8> {
        let mut out = [0; MAX_BYTES];
        let n = self_signed(&key(byte), &mut out).unwrap();
        out[..n].to_vec()
    }

    #[test]
    fn a_long_value_s_length_takes_more_bytes() {
        let mut buf = [0; 700];
        let mut d = Der::new(&mut buf);
        d.tlv(SEQUENCE, |d| {
            d.tlv(OCTET_STRING, |d| d.bytes(&[1; 300]));
            d.tlv(OCTET_STRING, |d| d.bytes(&[2; 3]));
            d.tlv(OCTET_STRING, |d| d.bytes(&[3; 200]));
        });
        let der = d.finish().unwrap();
        assert_eq!(&der[..2], &[0x30, 0x82]);
        assert_eq!(usize::from(u16::from_be_bytes([der[2], der[3]])), (4 + 300) + (2 + 3) + (3 + 200));
        assert_eq!(&der[4..8], &[0x04, 0x82, 0x01, 0x2C]);
        assert_eq!(&der[308..313], &[0x04, 3, 2, 2, 2]);
        assert_eq!(&der[313..316], &[0x04, 0x81, 200]);
        let mut small = [0; 10];
        let mut d = Der::new(&mut small);
        d.tlv(OCTET_STRING, |d| d.bytes(&[0; 20]));
        assert_eq!(d.finish(), Err(TooLong));
    }

    #[test]
    fn the_same_key_gives_the_same_certificate_and_another_another() {
        assert_eq!(cert(7), cert(7));
        assert_ne!(fingerprint(&cert(7)), fingerprint(&cert(8)));
        assert!(cert(7).len() < MAX_BYTES - 32, "{} bytes", cert(7).len());
    }

    #[test]
    fn a_client_that_trusts_it_connects_by_either_name_and_only_those() {
        let der = cert(7);
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from(der.clone())).unwrap();
        let client = Arc::new(
            rustls::ClientConfig::builder_with_provider(Arc::new(super::super::tests::ring()))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        );
        let server = Arc::new(super::super::tests::server_config_with(vec![CertificateDer::from(der)], key(7)));
        for name in NAMES {
            let name = ServerName::try_from(name).unwrap();
            super::super::tests::handshake(&client, &server, name).unwrap();
        }
        let other = ServerName::try_from("other.example").unwrap();
        assert!(super::super::tests::handshake(&client, &server, other).is_err());
    }
}
