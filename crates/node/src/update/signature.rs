//! Signed releases (§12.7): the root takes a coordinator's image only
//! with the release key's signature of it, so nothing else on the network
//! can put firmware into the heating once the admin page takes uploads.
//!
//! A proposal (review, 17.12.2026; built 20.12.2026): ECDSA P-256 with
//! SHA-256, which the TLS code already verifies; the public key compiled
//! into the firmware ([`RELEASE_KEY`], from `release-key.pub` beside this
//! file), the private one offline, with whoever makes releases
//! (`heatbus-release`). Devices below the root trust their parent, as
//! before: a child coordinator and a room unit take the image their
//! parent sends without a signature. No secure boot and no fuses, so
//! nothing can be locked out for good; a new key goes out in a release
//! signed with the old one.
//!
//! What is signed is the image as announced ([`message`]): a fixed
//! prefix, then its size, its `fw_version` and its SHA-256 as sent
//! (flagged for try before you buy and padded, `image::Image`). The
//! signature is checked at `update_begin`, before a byte of the image
//! arrives, and the transfer's own check of the SHA-256 at its end ties
//! the bytes to it. The prefix keeps a signature of anything else this
//! key might ever sign from passing for a release.
//!
//! The check itself, ECDSA, is the platform's ([`Checker`]): the
//! coordinator's is `heatbus_tls::release`, beside the TLS code's P-256,
//! so that a room unit, which never checks one, does not link it.
//!
//! The signature travels in `update_signature` (0x0FA0–0x0FBF), `r` then
//! `s`, 32 bytes each, big-endian.
//! Beside a release's file it is a text file of its own, `<image>.sig`
//! ([`Signed`]), which says what it signs, so that the tool sending the
//! image takes the version from it rather than from whoever types it.

use core::fmt;

use heatbus_registers::Release;

use super::Announced;

/// A signature's bytes: `r` then `s`.
pub const SIGNATURE_LEN: usize = 64;
/// Registers of `update_signature`.
pub const SIGNATURE_WORDS: usize = SIGNATURE_LEN / 2;
/// A public key's bytes, as SEC1 encodes an uncompressed point: 0x04, then
/// `x` and `y`.
pub const KEY_LEN: usize = 65;

/// What every signed message begins with.
pub const PREFIX: &[u8; 30] = b"heatbus coordinator release 1\0";
/// A signed message's length: the prefix, the size, the version, the hash.
pub const MESSAGE_LEN: usize = PREFIX.len() + 4 + 2 + 32;

/// The key releases are signed with, from `release-key.pub` (130 hex
/// digits, its SEC1 point). A fork makes its own (`heatbus-release
/// keygen`) and replaces the file.
pub const RELEASE_KEY: ReleaseKey = ReleaseKey::from_hex(include_str!("release-key.pub"));

/// A public key releases are checked with: a P-256 point, uncompressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReleaseKey([u8; KEY_LEN]);

impl ReleaseKey {
    /// The key whose SEC1 point is `bytes`. It is checked to be on the
    /// curve only when used.
    pub const fn new(bytes: [u8; KEY_LEN]) -> ReleaseKey {
        ReleaseKey(bytes)
    }

    /// The key from its point in hex, 130 digits, as `release-key.pub`
    /// holds it; trailing white space is ignored. For a key compiled in:
    /// anything else stops the build.
    pub const fn from_hex(hex: &str) -> ReleaseKey {
        const fn digit(c: u8) -> u8 {
            match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                b'A'..=b'F' => c - b'A' + 10,
                _ => panic!("a release key is hex digits"),
            }
        }
        let hex = hex.as_bytes();
        let mut end = hex.len();
        while end > 0 && hex[end - 1].is_ascii_whitespace() {
            end -= 1;
        }
        assert!(end == 2 * KEY_LEN, "a release key is 130 hex digits");
        let mut bytes = [0; KEY_LEN];
        let mut i = 0;
        while i < KEY_LEN {
            bytes[i] = (digit(hex[2 * i]) << 4) | digit(hex[2 * i + 1]);
            i += 1;
        }
        ReleaseKey(bytes)
    }

    /// Its SEC1 point.
    pub const fn bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }
}

/// What checks a release's signature, on a device that takes signed
/// releases only (the root): the release key's ECDSA check.
pub trait Checker {
    /// Whether `signature` is the release key's of [`message`]`(image)`.
    fn signed(&self, image: &Announced, signature: &[u8; SIGNATURE_LEN]) -> bool;
}

/// What is signed for `image`: [`PREFIX`], its size and its version
/// big-endian, its SHA-256.
pub fn message(image: &Announced) -> [u8; MESSAGE_LEN] {
    let mut m = [0; MESSAGE_LEN];
    let (prefix, rest) = m.split_at_mut(PREFIX.len());
    prefix.copy_from_slice(PREFIX);
    rest[..4].copy_from_slice(&image.size.to_be_bytes());
    rest[4..6].copy_from_slice(&image.version.to_be_bytes());
    rest[6..].copy_from_slice(&image.sha256);
    m
}

/// A release's signature file, `<image>.sig`: what is signed, and the
/// signature, as text (`Display`, [`Signed::parse`]):
///
/// ```text
/// heatbus release signature 1
/// version 0.99
/// size 1452032
/// sha256 <64 hex digits>
/// signature <128 hex digits>
/// ```
///
/// The size and the SHA-256 are the image's as sent (`image::Image`), not
/// the file's. The same text begins the one file the admin page takes
/// (`super::upload::file_head`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signed {
    /// The image signed.
    pub image: Announced,
    /// The release key's signature of it.
    pub signature: [u8; SIGNATURE_LEN],
}

/// A signature file's first line.
pub const SIGNED_HEADER: &str = "heatbus release signature 1";

/// Why a signature file was not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// Its first line is not [`SIGNED_HEADER`].
    Header,
    /// A line is missing, out of order, or not `name value`; the name
    /// expected.
    Line(&'static str),
    /// A value is not what its line takes; the line's name.
    Value(&'static str),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::Header => write!(f, "not a signature file: its first line is not {SIGNED_HEADER:?}"),
            ParseError::Line(name) => write!(f, "the line {name:?} is missing or out of order"),
            ParseError::Value(name) => write!(f, "the value of {name:?} is not valid"),
        }
    }
}

impl core::error::Error for ParseError {}

impl Signed {
    /// Read a signature file's text.
    pub fn parse(text: &str) -> Result<Signed, ParseError> {
        let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
        if lines.next() != Some(SIGNED_HEADER) {
            return Err(ParseError::Header);
        }
        let mut field = |name: &'static str| {
            let line = lines.next().ok_or(ParseError::Line(name))?;
            match line.split_once(' ') {
                Some((n, value)) if n == name => Ok(value.trim()),
                _ => Err(ParseError::Line(name)),
            }
        };
        let version = field("version")?;
        let size = field("size")?;
        let sha256 = field("sha256")?;
        let signature = field("signature")?;
        let Release(version) = Release::parse(version).ok_or(ParseError::Value("version"))?;
        let size = size.parse().map_err(|_| ParseError::Value("size"))?;
        let sha256 = unhex(sha256).ok_or(ParseError::Value("sha256"))?;
        let signature = unhex(signature).ok_or(ParseError::Value("signature"))?;
        Ok(Signed { image: Announced { size, version, sha256 }, signature })
    }
}

impl fmt::Display for Signed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{SIGNED_HEADER}")?;
        writeln!(f, "version {}", Release(self.image.version))?;
        writeln!(f, "size {}", self.image.size)?;
        f.write_str("sha256 ")?;
        self.image.sha256.iter().try_for_each(|b| write!(f, "{b:02x}"))?;
        f.write_str("\nsignature ")?;
        self.signature.iter().try_for_each(|b| write!(f, "{b:02x}"))?;
        f.write_str("\n")
    }
}

/// `N` bytes from `2 N` hex digits.
fn unhex<const N: usize>(hex: &str) -> Option<[u8; N]> {
    let hex = hex.as_bytes();
    if hex.len() != 2 * N {
        return None;
    }
    let digit = |c: u8| char::from(c).to_digit(16).and_then(|d| u8::try_from(d).ok());
    let mut bytes = [0; N];
    for (b, pair) in bytes.iter_mut().zip(hex.chunks_exact(2)) {
        *b = (digit(pair[0])? << 4) | digit(pair[1])?;
    }
    Some(bytes)
}

/// `update_signature`'s registers for `signature`, the first byte in the
/// high half.
pub fn words(signature: &[u8; SIGNATURE_LEN]) -> [u16; SIGNATURE_WORDS] {
    core::array::from_fn(|i| u16::from_be_bytes([signature[2 * i], signature[2 * i + 1]]))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use p256::ecdsa::signature::Signer;
    use p256::ecdsa::{Signature, SigningKey};

    /// A key of the tests' own, never the release key, checked as the
    /// coordinator checks one.
    pub(crate) struct TestKey(pub(crate) SigningKey);

    impl TestKey {
        pub(crate) fn new(seed: u8) -> TestKey {
            TestKey(SigningKey::from_slice(&[seed; 32]).unwrap())
        }

        pub(crate) fn public(&self) -> ReleaseKey {
            ReleaseKey::new(self.0.verifying_key().to_encoded_point(false).as_bytes().try_into().unwrap())
        }

        pub(crate) fn sign(&self, image: &Announced) -> [u8; SIGNATURE_LEN] {
            let signature: Signature = self.0.sign(&message(image));
            signature.to_bytes().into()
        }
    }

    impl Checker for TestKey {
        fn signed(&self, image: &Announced, signature: &[u8; SIGNATURE_LEN]) -> bool {
            heatbus_tls::release::verify(self.public().bytes(), &message(image), signature).is_ok()
        }
    }

    const IMAGE: Announced = Announced { size: 1_452_032, version: 0x0063, sha256: [0xA5; 32] };

    #[test]
    fn the_release_key_is_a_point() {
        // Any signature: a key off the curve says so before it is read.
        let error = heatbus_tls::release::verify(RELEASE_KEY.bytes(), b"", &[1; SIGNATURE_LEN]);
        assert_eq!(error, Err(heatbus_tls::release::Error::Mismatch));
    }

    #[test]
    fn a_signature_of_the_image_is_taken_and_of_anything_else_not() {
        let key = TestKey::new(7);
        let signature = key.sign(&IMAGE);
        assert!(key.signed(&IMAGE, &signature));
        for other in [
            Announced { size: IMAGE.size + 2, ..IMAGE },
            Announced { version: 0x0062, ..IMAGE },
            Announced { sha256: [0x5A; 32], ..IMAGE },
        ] {
            assert!(!key.signed(&other, &signature));
        }
        assert!(!key.signed(&IMAGE, &TestKey::new(9).sign(&IMAGE)), "another key's");
        let bare: Signature = key.0.sign(&message(&IMAGE)[PREFIX.len()..]);
        assert!(!key.signed(&IMAGE, &bare.to_bytes().into()), "the same without the prefix");
        assert!(!key.signed(&IMAGE, &[0; SIGNATURE_LEN]), "nothing written");
    }

    #[test]
    fn a_key_reads_from_hex() {
        let key = TestKey::new(7).public();
        let hex: String = key.bytes().iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().concat();
        assert_eq!(ReleaseKey::from_hex(&format!("{hex}\n")), key);
        assert_eq!(ReleaseKey::from_hex(&hex.to_uppercase()), key);
    }

    #[test]
    fn a_signature_file_reads_back_as_written() {
        let key = TestKey::new(7);
        let file = Signed { image: IMAGE, signature: key.sign(&IMAGE) };
        let text = file.to_string();
        assert!(text.starts_with("heatbus release signature 1\nversion 0.99\nsize 1452032\nsha256 a5a5"));
        assert_eq!(Signed::parse(&text), Ok(file));
        assert!(key.signed(&IMAGE, &Signed::parse(&text).unwrap().signature));
        assert_eq!(Signed::parse(&text.replace('\n', "\r\n")), Ok(file), "line ends of another system");
    }

    #[test]
    fn a_broken_signature_file_says_where() {
        let text = Signed { image: IMAGE, signature: [1; SIGNATURE_LEN] }.to_string();
        assert_eq!(Signed::parse("hello"), Err(ParseError::Header));
        assert_eq!(Signed::parse(&text.replace("size", "length")), Err(ParseError::Line("size")));
        assert_eq!(Signed::parse(&text.replace("0.99", "0.299")).map(|s| s.image.version), Ok(299));
        for bad in ["0.4096", "16.0", "99", "0.99x"] {
            assert_eq!(Signed::parse(&text.replace("0.99", bad)), Err(ParseError::Value("version")), "{bad}");
        }
        assert_eq!(Signed::parse(&text.replace("sha256 a5", "sha256 a")), Err(ParseError::Value("sha256")));
        let cut = &text[..text.len() - 3];
        assert_eq!(Signed::parse(cut), Err(ParseError::Value("signature")));
        assert_eq!(Signed::parse(&text.replace("signature 01", "signature 0g")), Err(ParseError::Value("signature")));
    }

    #[test]
    fn the_message_is_laid_out_as_documented() {
        let m = message(&IMAGE);
        assert_eq!(&m[..30], PREFIX);
        assert_eq!(m[30..34], 1_452_032u32.to_be_bytes());
        assert_eq!(m[34..36], [0x00, 0x63]);
        assert_eq!(m[36..], [0xA5; 32]);
    }
}
