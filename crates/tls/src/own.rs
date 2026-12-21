//! A certificate of the owner's own for the admin page's server (§4.9),
//! read before it is taken: whether its key is one the server can sign
//! with and the certificate's own, for which names it is and until when.
//! No heap and no trust: whether a browser believes it is the browser's
//! matter.
//!
//! The reader takes what it needs of the DER and passes over the rest. It
//! runs on whatever a browser or a script sent, so anything that is not as
//! X.509 (RFC 5280) has it is [`Unfit::Malformed`], never a panic.

use core::fmt;
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use p256::ecdsa::SigningKey;

/// The bytes of a P-256 key's scalar.
pub const SCALAR_BYTES: usize = 32;

/// Why a certificate and a key cannot serve the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Unfit {
    /// The certificate, or one behind it, is no X.509 certificate.
    Malformed,
    /// The key is not ECDSA P-256, the one kind the server signs with.
    KeyType,
    /// The key is not the first certificate's; from [`arrange`], none's.
    Mismatch,
}

impl fmt::Display for Unfit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Unfit::Malformed => "not an X.509 certificate",
            Unfit::KeyType => "the key is not ECDSA P-256",
            Unfit::Mismatch => "the key is not the certificate's",
        })
    }
}

impl core::error::Error for Unfit {}

const INTEGER: u8 = 0x02;
const BIT_STRING: u8 = 0x03;
const OCTET_STRING: u8 = 0x04;
const OID: u8 = 0x06;
const UTC_TIME: u8 = 0x17;
const GENERALIZED_TIME: u8 = 0x18;
const SEQUENCE: u8 = 0x30;

/// 1.2.840.10045.2.1, id-ecPublicKey
const EC_PUBLIC_KEY: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01];
/// 1.2.840.10045.3.1.7, P-256
const PRIME256V1: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07];
/// 2.5.29.17, subjectAltName
const SUBJECT_ALT_NAME: &[u8] = &[0x55, 0x1D, 0x11];

/// DER values one after another, read from the front.
#[derive(Clone, Copy, Debug)]
struct Der<'a>(&'a [u8]);

impl<'a> Der<'a> {
    /// The next value: its tag, its content and the whole of it.
    fn next(&mut self) -> Option<(u8, &'a [u8], &'a [u8])> {
        let (&tag, rest) = self.0.split_first()?;
        let (&first, rest) = rest.split_first()?;
        let (len, header) = match first {
            0..=0x7F => (usize::from(first), 2),
            0x81 => (usize::from(*rest.first()?), 3),
            0x82 => (usize::from(u16::from_be_bytes([*rest.first()?, *rest.get(1)?])), 4),
            _ => return None,
        };
        let whole = self.0.get(..header + len)?;
        self.0 = &self.0[header + len..];
        Some((tag, &whole[header..], whole))
    }

    /// The next value's content, where it is of `tag`.
    fn take(&mut self, tag: u8) -> Option<&'a [u8]> {
        self.next().filter(|&(t, ..)| t == tag).map(|(_, content, _)| content)
    }

    /// The next value's content where it is of `tag`, left alone otherwise.
    fn maybe(&mut self, tag: u8) -> Option<&'a [u8]> {
        (self.0.first() == Some(&tag)).then(|| self.take(tag)).flatten()
    }
}

/// The certificates of `chain`, one DER after another, each whole; ends
/// early where what follows is none.
pub fn certificates(chain: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut der = Der(chain);
    core::iter::from_fn(move || der.next().filter(|&(tag, ..)| tag == SEQUENCE).map(|(.., whole)| whole))
}

/// The secret scalar in `der`, a private key as PKCS#8 (`PRIVATE KEY`) or
/// SEC1 (`EC PRIVATE KEY`) has it.
pub fn scalar(der: &[u8]) -> Result<[u8; SCALAR_BYTES], Unfit> {
    pkcs8(der).or_else(|| sec1(der)).filter(|scalar| SigningKey::from_slice(scalar).is_ok()).ok_or(Unfit::KeyType)
}

/// PKCS#8: the algorithm, then the SEC1 key, which need not name its curve
/// again.
fn pkcs8(der: &[u8]) -> Option<[u8; SCALAR_BYTES]> {
    let mut key = Der(Der(der).take(SEQUENCE)?);
    let _version = key.take(INTEGER)?;
    is_p256(&mut Der(key.take(SEQUENCE)?))?;
    let mut key = Der(Der(key.take(OCTET_STRING)?).take(SEQUENCE)?);
    let _version = key.take(INTEGER)?;
    key.take(OCTET_STRING)?.try_into().ok()
}

/// SEC1 (RFC 5915): the scalar, then its curve.
fn sec1(der: &[u8]) -> Option<[u8; SCALAR_BYTES]> {
    let mut key = Der(Der(der).take(SEQUENCE)?);
    let _version = key.take(INTEGER)?;
    let scalar = key.take(OCTET_STRING)?;
    (Der(key.take(0xA0)?).take(OID)? == PRIME256V1).then_some(())?;
    scalar.try_into().ok()
}

/// Whether `algorithm`'s values are an EC key's on P-256.
fn is_p256(algorithm: &mut Der<'_>) -> Option<()> {
    (algorithm.take(OID)? == EC_PUBLIC_KEY && algorithm.take(OID)? == PRIME256V1).then_some(())
}

/// What a certificate says of itself.
#[derive(Clone, Copy, Debug)]
pub struct Leaf<'a> {
    /// Its last second, in Unix seconds.
    pub not_after: u64,
    /// Its public key's algorithm and point, a `SubjectPublicKeyInfo`'s content.
    key: &'a [u8],
    /// Its subjectAltName's names, one DER value after another.
    names: &'a [u8],
}

/// A name a certificate is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Name<'a> {
    /// A host's name, which may start with `*.`.
    Dns(&'a str),
    /// An address.
    Ip(IpAddr),
}

impl fmt::Display for Name<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Name::Dns(name) => f.write_str(name),
            Name::Ip(address) => write!(f, "{address}"),
        }
    }
}

impl<'a> Leaf<'a> {
    /// The certificate `der`.
    pub fn read(der: &'a [u8]) -> Result<Leaf<'a>, Unfit> {
        Leaf::parse(der).ok_or(Unfit::Malformed)
    }

    fn parse(der: &'a [u8]) -> Option<Leaf<'a>> {
        let mut tbs = Der(Der(Der(der).take(SEQUENCE)?).take(SEQUENCE)?);
        let _version = tbs.maybe(0xA0);
        let _serial = tbs.take(INTEGER)?;
        let _algorithm = tbs.take(SEQUENCE)?;
        let _issuer = tbs.take(SEQUENCE)?;
        let mut validity = Der(tbs.take(SEQUENCE)?);
        let _not_before = time(&mut validity)?;
        let not_after = time(&mut validity)?;
        let _subject = tbs.take(SEQUENCE)?;
        let key = tbs.take(SEQUENCE)?;
        // The issuer's and the subject's unique ids, which nobody uses.
        let (_, _) = (tbs.maybe(0x81), tbs.maybe(0x82));
        let names = tbs.maybe(0xA3).and_then(alt_names).unwrap_or_default();
        Some(Leaf { not_after, key, names })
    }

    /// The names it is for: hosts' and addresses, the others left out.
    pub fn names(&self) -> impl Iterator<Item = Name<'a>> + use<'a> {
        let mut names = Der(self.names);
        core::iter::from_fn(move || names.next()).filter_map(|(tag, content, _)| match tag {
            0x82 if content.iter().all(u8::is_ascii_graphic) => core::str::from_utf8(content).ok().map(Name::Dns),
            0x87 => match content.len() {
                4 => <[u8; 4]>::try_from(content).ok().map(|a| Name::Ip(Ipv4Addr::from(a).into())),
                16 => <[u8; 16]>::try_from(content).ok().map(|a| Name::Ip(Ipv6Addr::from(a).into())),
                _ => None,
            },
            _ => None,
        })
    }

    /// Whether `scalar` is its key's.
    fn has_key(&self, scalar: &[u8; SCALAR_BYTES]) -> Result<(), Unfit> {
        let key = SigningKey::from_slice(scalar).map_err(|_| Unfit::KeyType)?;
        let point = key.verifying_key().to_encoded_point(false);
        let mut info = Der(self.key);
        let mut algorithm = Der(info.take(SEQUENCE).ok_or(Unfit::Malformed)?);
        is_p256(&mut algorithm).ok_or(Unfit::Mismatch)?;
        // Its first byte counts the unused bits, none.
        let own = info.take(BIT_STRING).and_then(|bits| bits.strip_prefix(&[0])).ok_or(Unfit::Malformed)?;
        if own == point.as_bytes() { Ok(()) } else { Err(Unfit::Mismatch) }
    }
}

/// The subjectAltName's names in a certificate's `extensions`.
fn alt_names(extensions: &[u8]) -> Option<&[u8]> {
    let mut all = Der(Der(extensions).take(SEQUENCE)?);
    while let Some(extension) = all.take(SEQUENCE) {
        let mut extension = Der(extension);
        if extension.take(OID)? == SUBJECT_ALT_NAME {
            let _critical = extension.maybe(0x01);
            return Der(extension.take(OCTET_STRING)?).take(SEQUENCE);
        }
    }
    None
}

/// The next value as a time, in Unix seconds: `YYMMDDHHMMSSZ` or
/// `YYYYMMDDHHMMSSZ`, the two forms RFC 5280 allows.
fn time(der: &mut Der<'_>) -> Option<u64> {
    let (tag, content, _) = der.next()?;
    let digits = content.strip_suffix(b"Z")?;
    let mut pairs = [0u64; 7];
    let used = match (tag, digits.len()) {
        (GENERALIZED_TIME, 14) => &mut pairs[..],
        (UTC_TIME, 12) => &mut pairs[1..],
        _ => return None,
    };
    for (pair, two) in used.iter_mut().zip(digits.chunks_exact(2)) {
        let [tens, ones] = [two[0], two[1]].map(|b| char::from(b).to_digit(10));
        *pair = u64::from(tens? * 10 + ones?);
    }
    let [century, year, month, day, hour, minute, second] = pairs;
    let year = match tag {
        GENERALIZED_TIME => century * 100 + year,
        // RFC 5280 §4.1.2.5.1.
        _ if year >= 50 => 1900 + year,
        _ => 2000 + year,
    };
    let valid = year >= 1970 && (1..=12).contains(&month) && (1..=31).contains(&day);
    (valid && hour < 24 && minute < 60 && second <= 60).then_some(())?;
    // Days since 1970, the year counted from March so that a leap day ends it.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = y * 365 + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + day - 1 - 719_468;
    Some(((days * 24 + hour) * 60 + minute) * 60 + second)
}

/// Put the certificate of the key `scalar` first in `chain`, the others
/// after it in their order, and [`check`] it: files chosen together, or put
/// together by a script, come in any order.
pub fn arrange<'a>(chain: &'a mut [u8], scalar: &[u8; SCALAR_BYTES]) -> Result<Leaf<'a>, Unfit> {
    let mut start = 0;
    let found = certificates(chain).find_map(|der| {
        let end = start + der.len();
        start = end;
        let is_its = Leaf::read(der).is_ok_and(|leaf| leaf.has_key(scalar).is_ok());
        is_its.then_some((end, der.len()))
    });
    if let Some((end, len)) = found {
        chain[..end].rotate_right(len);
    }
    check(chain, scalar)
}

/// Whether the server can serve `chain`, its own certificate first and
/// each a whole DER, with the key `scalar`: that certificate as it reads.
pub fn check<'a>(chain: &'a [u8], scalar: &[u8; SCALAR_BYTES]) -> Result<Leaf<'a>, Unfit> {
    let mut read = 0;
    for der in certificates(chain) {
        Leaf::read(der)?;
        read += der.len();
    }
    if read != chain.len() {
        return Err(Unfit::Malformed);
    }
    let leaf = Leaf::read(chain)?;
    leaf.has_key(scalar)?;
    Ok(leaf)
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use std::string::{String, ToString as _};
    use std::vec;
    use std::vec::Vec;

    const LEAF: &[u8] = include_bytes!("../tests/data/leaf.der");
    const INTERMEDIATE: &[u8] = include_bytes!("../tests/data/intermediate.der");
    const KEY: &[u8; 32] = include_bytes!("../tests/data/leaf.key");
    /// `leaf.key` as `openssl pkcs8` and `openssl ec` write it.
    const PKCS8: &[u8] = include_bytes!("../tests/data/leaf.pkcs8.der");
    const SEC1: &[u8] = include_bytes!("../tests/data/leaf.sec1.der");
    /// For two names, an address and an IPv6 one, of `leaf.key`.
    const NAMED: &[u8] = include_bytes!("../tests/data/named.der");

    #[test]
    fn the_keys_certificate_is_put_first_wherever_it_came() {
        for chain in [[LEAF, INTERMEDIATE, NAMED], [INTERMEDIATE, LEAF, INTERMEDIATE]] {
            let mut bytes = chain.concat();
            assert!(arrange(&mut bytes, KEY).is_ok());
            assert_eq!(certificates(&bytes).next(), Some(LEAF));
            let mut before = chain.to_vec();
            before.retain(|&der| der != LEAF);
            assert_eq!(certificates(&bytes).skip(1).collect::<Vec<_>>(), before, "the rest in its order");
        }
        assert_eq!(arrange(&mut [INTERMEDIATE, INTERMEDIATE].concat(), KEY).unwrap_err(), Unfit::Mismatch);
        assert_eq!(arrange(&mut [LEAF, &LEAF[..50]].concat(), KEY).unwrap_err(), Unfit::Malformed);
    }

    #[test]
    fn a_key_is_read_from_either_form_and_only_on_p256() {
        assert_eq!(scalar(PKCS8), Ok(*KEY));
        assert_eq!(scalar(SEC1), Ok(*KEY));
        assert_eq!(scalar(include_bytes!("../tests/data/p384.pkcs8.der")), Err(Unfit::KeyType));
        assert_eq!(scalar(LEAF), Err(Unfit::KeyType));
        for n in 0..PKCS8.len() {
            assert_eq!(scalar(&PKCS8[..n]), Err(Unfit::KeyType), "cut at {n}");
        }
    }

    #[test]
    fn a_chain_with_its_key_is_taken() {
        let chain = [LEAF, INTERMEDIATE].concat();
        let leaf = check(&chain, KEY).unwrap();
        assert_eq!(leaf.names().collect::<Vec<_>>(), [Name::Dns("*.example.test")]);
        assert_eq!(certificates(&chain).collect::<Vec<_>>(), [LEAF, INTERMEDIATE]);
    }

    #[test]
    fn its_names_and_its_end_are_told() {
        let leaf = check(NAMED, KEY).unwrap();
        let names: Vec<String> = leaf.names().map(|n| n.to_string()).collect();
        assert_eq!(names, ["heatbus.example.test", "heatbus.local", "192.0.2.7", "2001:db8::7"]);
        // 2049-12-31 23:59:59 is the last UTCTime; this one is a second on.
        assert_eq!(leaf.not_after, 2_524_608_000);
    }

    #[test]
    fn times_are_as_rfc_5280_has_them() {
        let at = |tag: u8, text: &str| {
            let mut der = vec![tag, u8::try_from(text.len()).unwrap()];
            der.extend(text.bytes());
            time(&mut Der(&der))
        };
        assert_eq!(at(UTC_TIME, "700101000000Z"), Some(0));
        assert_eq!(at(UTC_TIME, "240229120000Z"), Some(1_709_208_000));
        assert_eq!(at(GENERALIZED_TIME, "99991231235959Z"), Some(253_402_300_799));
        for bad in ["241301000000Z", "2402290000Z", "240229000000", "24022900000aZ"] {
            assert_eq!(at(UTC_TIME, bad), None, "{bad}");
        }
        assert_eq!(at(GENERALIZED_TIME, "00000101000000Z"), None, "before 1970");
    }

    #[test]
    fn what_does_not_fit_together_is_refused() {
        assert_eq!(check(LEAF, &[7; 32]).unwrap_err(), Unfit::Mismatch);
        assert_eq!(check(INTERMEDIATE, KEY).unwrap_err(), Unfit::Mismatch, "a P-384 key's");
        assert_eq!(check(&[INTERMEDIATE, LEAF].concat(), KEY).unwrap_err(), Unfit::Mismatch, "out of order");
        assert_eq!(check(&[LEAF, b"junk"].concat(), KEY).unwrap_err(), Unfit::Malformed);
        assert_eq!(check(&[], KEY).unwrap_err(), Unfit::Malformed);
        assert_eq!(check(include_bytes!("../tests/data/rsa-root.der"), KEY).unwrap_err(), Unfit::Mismatch);
    }

    #[test]
    fn no_damage_makes_it_panic() {
        for n in 0..NAMED.len() {
            assert_eq!(check(&NAMED[..n], KEY).unwrap_err(), Unfit::Malformed, "cut at {n}");
            for change in [0x00, 0x7F, 0x80, 0x82, 0xFF] {
                let mut der = NAMED.to_vec();
                der[n] = change;
                if let Ok(leaf) = check(&der, KEY) {
                    let _ = leaf.names().count();
                }
            }
        }
    }
}
