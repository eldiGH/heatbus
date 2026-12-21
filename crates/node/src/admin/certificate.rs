//! A certificate of the owner's own for the admin page (§4.9; a proposal,
//! 21.12.2026, `docs/notes/admin-page.md`): taken as PEM over HTTPS, from
//! the page or from a script that renews it, and stored in a region of its
//! own ([`Certificate`]).
//!
//! `POST /certificate` has the PEM files as its body, one behind the other
//! in any order: the chain, the certificates in any order, and its private
//! key. [`Bundle`] takes them in as they come, in whatever pieces, so that
//! nobody holds the text whole. What it can tell by itself it refuses
//! ([`Refused`]); whether the key is the certificate's, and what the
//! certificate says, needs X.509, which is `heatbus_tls::own`'s.
//!
//! The private key goes nowhere but into the flash: it is never read over
//! the bus, told to a page or kept in a backup.

use core::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use heatbus_store::entries::{EntryError, Settings, Writer, read};

use crate::network::KEY_BYTES;
use crate::stored;
use crate::text::Text;

/// The most bytes of a chain, as DER: a public CA's with two certificates
/// behind the server's takes about 3.3 KB. Each connection's handshake
/// takes about three times this from the platform's heap for a moment.
pub const MAX_CHAIN: usize = 3584;
/// The most bytes of a key's DER: a P-256 one's 138 as PKCS#8.
pub const MAX_KEY: usize = 256;
/// The longest body taken: the longest chain in base64, twice the text
/// tools put around it.
pub const MAX_PEM: usize = 8 * 1024;
/// The longest line that opens or ends a block of PEM.
const LINE: usize = 48;

/// Why a certificate is not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Refused {
    /// No PEM, or PEM that is damaged.
    NotPem,
    /// It holds no certificate.
    NoCertificate,
    /// It holds no private key.
    NoKey,
    /// It holds more than one private key.
    TwoKeys,
    /// Its private key is encrypted.
    Encrypted,
    /// Its private key is not ECDSA P-256.
    KeyType,
    /// The chain is longer than [`MAX_CHAIN`].
    TooLong,
    /// One of its certificates is none.
    Malformed,
    /// The key is none of the certificates'.
    Mismatch,
    /// The certificate has run out.
    Expired,
    /// Another one is being taken.
    Busy,
    /// The flash did not take it.
    Flash,
}

impl Refused {
    /// What the page and a script are told.
    pub const fn reason(self) -> &'static str {
        match self {
            Refused::NotPem => "this is not a certificate and its key as PEM",
            Refused::NoCertificate => "there is no certificate in it",
            Refused::NoKey => "the certificate's private key is missing",
            Refused::TwoKeys => "there is more than one private key in it",
            Refused::Encrypted => "the private key is encrypted: give it without a passphrase",
            Refused::KeyType => "the key is not ECDSA P-256, the only kind the coordinator takes",
            Refused::TooLong => "the certificates are longer than the coordinator holds, 3584 bytes",
            Refused::Malformed => "one of the certificates is damaged",
            Refused::Mismatch => "the private key belongs to none of the certificates",
            Refused::Expired => "the certificate has expired",
            Refused::Busy => "the coordinator is already taking a certificate",
            Refused::Flash => "the coordinator could not store the certificate",
        }
    }
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason())
    }
}

impl core::error::Error for Refused {}

/// What a block of PEM holds, by its label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Block {
    Certificate,
    Key,
    /// Something else, such as `EC PARAMETERS`: passed over.
    Other,
}

/// Bytes gathered up to `N`.
#[derive(Clone, Debug)]
struct Bytes<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> Bytes<N> {
    const EMPTY: Bytes<N> = Bytes { bytes: [0; N], len: 0 };

    fn push(&mut self, more: &[u8]) -> Option<()> {
        self.bytes.get_mut(self.len..self.len + more.len())?.copy_from_slice(more);
        self.len += more.len();
        Some(())
    }

    fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// The PEM of a certificate and its key, taken in as it comes.
#[derive(Clone)]
pub struct Bundle {
    chain: Bytes<MAX_CHAIN>,
    key: Bytes<MAX_KEY>,
    /// The block being read.
    block: Option<Block>,
    /// The line being read, where it starts with a dash.
    line: Option<Bytes<LINE>>,
    /// Whether the next byte starts a line.
    fresh: bool,
    /// Base64 characters not decoded yet, up to 4.
    quad: Bytes<4>,
    /// Whether the block's base64 has ended in padding.
    padded: bool,
}

impl core::fmt::Debug for Bundle {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Bundle({} bytes of certificates)", self.chain.len)
    }
}

impl Default for Bundle {
    fn default() -> Self {
        Bundle::NEW
    }
}

impl Bundle {
    /// Nothing taken yet.
    pub const NEW: Bundle = Bundle {
        chain: Bytes::EMPTY,
        key: Bytes::EMPTY,
        block: None,
        line: None,
        fresh: true,
        quad: Bytes::EMPTY,
        padded: false,
    };

    /// Take the next `text`.
    pub fn take(&mut self, text: &[u8]) -> Result<(), Refused> {
        text.iter().try_for_each(|&byte| self.byte(byte))
    }

    fn byte(&mut self, byte: u8) -> Result<(), Refused> {
        if byte == b'\n' || byte == b'\r' {
            self.fresh = true;
            return self.line.take().map_or(Ok(()), |line| self.boundary(line.as_slice()));
        }
        if core::mem::take(&mut self.fresh) && byte == b'-' {
            self.line = Some(Bytes::EMPTY);
        }
        if let Some(line) = &mut self.line {
            if line.push(&[byte]).is_none() {
                // Longer than any boundary: text, which only a block refuses.
                self.line = None;
                return if self.block.is_none() { Ok(()) } else { Err(Refused::NotPem) };
            }
            return Ok(());
        }
        match (self.block, byte) {
            (None | Some(Block::Other), _) | (_, b' ' | b'\t') => Ok(()),
            // `Proc-Type: 4,ENCRYPTED`, an old encrypted key's headers.
            (Some(Block::Key), b':') => Err(Refused::Encrypted),
            (Some(block), _) => self.base64(block, byte),
        }
    }

    /// A character of `block`'s base64.
    fn base64(&mut self, block: Block, byte: u8) -> Result<(), Refused> {
        if self.padded {
            return Err(Refused::NotPem);
        }
        // Four are decoded at once below, so there is room.
        self.quad.push(&[byte]).ok_or(Refused::NotPem)?;
        if self.quad.len < 4 {
            return Ok(());
        }
        let quad = core::mem::replace(&mut self.quad, Bytes::EMPTY);
        let mut three = [0; 3];
        let n = STANDARD.decode_slice(quad.as_slice(), &mut three).map_err(|_| {
            // A header's `Proc-Type` is met before its colon.
            if block == Block::Key { Refused::Encrypted } else { Refused::NotPem }
        })?;
        self.padded = n < 3;
        match block {
            Block::Certificate => self.chain.push(&three[..n]).ok_or(Refused::TooLong),
            // An RSA key is longer.
            Block::Key => self.key.push(&three[..n]).ok_or(Refused::KeyType),
            Block::Other => Ok(()),
        }
    }

    /// A line that starts with a dash.
    fn boundary(&mut self, line: &[u8]) -> Result<(), Refused> {
        let line = line.trim_ascii_end();
        let label = |start: &[u8]| line.strip_prefix(start)?.strip_suffix(b"-----");
        if let Some(label) = label(b"-----BEGIN ") {
            if self.block.is_some() {
                return Err(Refused::NotPem);
            }
            self.padded = false;
            self.block = Some(match label {
                b"CERTIFICATE" => Block::Certificate,
                b"PRIVATE KEY" | b"EC PRIVATE KEY" if self.key.len > 0 => return Err(Refused::TwoKeys),
                b"PRIVATE KEY" | b"EC PRIVATE KEY" => Block::Key,
                b"ENCRYPTED PRIVATE KEY" => return Err(Refused::Encrypted),
                b"RSA PRIVATE KEY" => return Err(Refused::KeyType),
                _ => Block::Other,
            });
            Ok(())
        } else if label(b"-----END ").is_some() {
            let whole = self.block.take().is_some() && self.quad.len == 0;
            if whole { Ok(()) } else { Err(Refused::NotPem) }
        } else if self.block.is_some() {
            Err(Refused::NotPem)
        } else {
            // Text between the blocks.
            Ok(())
        }
    }

    /// Forget all of it, the key's bytes too.
    pub const fn clear(&mut self) {
        *self = Bundle::NEW;
    }

    /// All of it came: the certificates, one DER behind the other, and the
    /// key's DER.
    pub fn finish(&mut self) -> Result<(&mut [u8], &[u8]), Refused> {
        // The last line may lack its end.
        self.byte(b'\n')?;
        if self.block.is_some() {
            return Err(Refused::NotPem);
        }
        match (self.chain.len, self.key.len) {
            (0, 0) => Err(Refused::NotPem),
            (0, _) => Err(Refused::NoCertificate),
            (_, 0) => Err(Refused::NoKey),
            _ => Ok((&mut self.chain.bytes[..self.chain.len], self.key.as_slice())),
        }
    }
}

/// The owner's certificate and its key, as stored; or none.
#[derive(Clone, PartialEq, Eq)]
pub struct Certificate {
    chain: [u8; MAX_CHAIN],
    len: usize,
    key: [u8; KEY_BYTES],
}

impl core::fmt::Debug for Certificate {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Certificate({} bytes)", self.len)
    }
}

impl Certificate {
    /// None: the root serves its own, self-signed.
    pub const NONE: Certificate = Certificate { chain: [0; MAX_CHAIN], len: 0, key: [0; KEY_BYTES] };

    /// `chain`, one DER behind the other, with its key's scalar `key`; `None`
    /// where it is longer than [`MAX_CHAIN`].
    pub fn new(chain: &[u8], key: [u8; KEY_BYTES]) -> Option<Certificate> {
        let mut bytes = [0; MAX_CHAIN];
        bytes.get_mut(..chain.len())?.copy_from_slice(chain);
        Some(Certificate { chain: bytes, len: chain.len(), key })
    }

    /// The chain and its key's scalar, where there is one.
    pub fn get(&self) -> Option<(&[u8], &[u8; KEY_BYTES])> {
        (self.len > 0).then(|| (&self.chain[..self.len], &self.key))
    }
}

impl Settings for Certificate {
    fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        let Some((chain, key)) = self.get() else { return Ok(()) };
        w.put(stored::HTTPS_CHAIN, chain)?;
        w.put(stored::HTTPS_CHAIN_KEY, key)
    }

    fn from_payload(payload: &[u8]) -> Certificate {
        let stored = || {
            let entries = read(payload).entries()?;
            let key = entries.get(stored::HTTPS_CHAIN_KEY)?.try_into().ok()?;
            Certificate::new(entries.get(stored::HTTPS_CHAIN)?, key)
        };
        stored().unwrap_or(Certificate::NONE)
    }

    fn takes(tag: u16, value: &[u8]) -> bool {
        match tag {
            stored::HTTPS_CHAIN => (1..=MAX_CHAIN).contains(&value.len()),
            stored::HTTPS_CHAIN_KEY => value.len() == KEY_BYTES,
            _ => false,
        }
    }
}

/// The bytes of [`Served::names`].
pub const NAMES_BYTES: usize = 128;

/// What the owner's certificate, being served, says of itself: what the
/// page shows of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Served {
    /// The names it is for, as many as fit, with a space between.
    pub names: Text<NAMES_BYTES>,
    /// How many more there are.
    pub more: u16,
    /// Its last second, in Unix seconds.
    pub until: u64,
}

impl Served {
    /// A certificate for `names`, until `until`.
    pub fn new(names: impl Iterator<Item = impl fmt::Display>, until: u64) -> Served {
        let mut kept = Bytes::<NAMES_BYTES>::EMPTY;
        let mut more = 0u16;
        for name in names {
            let before = kept.len;
            let space = if before == 0 { "" } else { " " };
            if fmt::Write::write_fmt(&mut kept, format_args!("{space}{name}")).is_err() {
                kept.len = before;
                more = more.saturating_add(1);
            }
        }
        let names = core::str::from_utf8(kept.as_slice()).ok().and_then(Text::of).unwrap_or(Text::EMPTY);
        Served { names, more, until }
    }
}

impl<const N: usize> fmt::Write for Bytes<N> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.push(text.as_bytes()).ok_or(fmt::Error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_store::entries::Stored;

    fn pem(label: &str, der: &[u8]) -> String {
        let mut text = vec![0; der.len().div_ceil(3) * 4];
        STANDARD.encode_slice(der, &mut text).unwrap();
        let text = String::from_utf8(text).unwrap();
        let lines: Vec<&str> = text.as_bytes().chunks(64).map(|l| core::str::from_utf8(l).unwrap()).collect();
        format!("-----BEGIN {label}-----\n{}\n-----END {label}-----\n", lines.join("\n"))
    }

    /// `text` taken in pieces of `size` bytes: the chain and the key.
    fn taken(text: &str, size: usize) -> Result<(Vec<u8>, Vec<u8>), Refused> {
        let mut bundle = Bundle::NEW;
        text.as_bytes().chunks(size).try_for_each(|piece| bundle.take(piece))?;
        bundle.finish().map(|(chain, key)| (chain.to_vec(), key.to_vec()))
    }

    #[test]
    fn a_chain_and_its_key_are_taken_in_any_order_and_any_pieces() {
        let (a, b, key) = (vec![1; 1000], vec![2; 700], vec![3; 138]);
        let whole = ([a.clone(), b.clone()].concat(), key.clone());
        let chain = pem("CERTIFICATE", &a) + &pem("CERTIFICATE", &b);
        let texts = [
            chain.clone() + &pem("PRIVATE KEY", &key),
            pem("EC PARAMETERS", &[9; 10]) + &pem("EC PRIVATE KEY", &key) + &chain,
            format!("subject=CN = heatbus\n - a note\n{chain}\n\n{}", pem("PRIVATE KEY", &key)),
            (chain.clone() + &pem("PRIVATE KEY", &key)).replace('\n', "\r\n"),
            chain.clone() + pem("PRIVATE KEY", &key).trim_end(),
            format!("{}\n{chain}{}", "-".repeat(LINE + 20), pem("PRIVATE KEY", &key)),
        ];
        for text in &texts {
            for size in [1, 3, 64, 100_000] {
                assert_eq!(taken(text, size), Ok(whole.clone()), "{size}: {text}");
            }
        }
    }

    #[test]
    fn what_is_not_a_certificate_and_a_key_says_why() {
        let (certificate, key) = (pem("CERTIFICATE", &[1; 100]), pem("PRIVATE KEY", &[2; 138]));
        let old = "-----BEGIN EC PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\nDEK-Info: AES\n\nAAAA\n-----END EC PRIVATE KEY-----\n";
        for (text, why) in [
            (String::new(), Refused::NotPem),
            ("\u{0}\u{1}rubbish".into(), Refused::NotPem),
            (certificate.clone(), Refused::NoKey),
            (key.clone(), Refused::NoCertificate),
            (key.clone() + &key, Refused::TwoKeys),
            (certificate.clone() + &pem("ENCRYPTED PRIVATE KEY", &[2; 138]), Refused::Encrypted),
            (certificate.clone() + old, Refused::Encrypted),
            (certificate.clone() + &pem("RSA PRIVATE KEY", &[2; 138]), Refused::KeyType),
            (certificate.clone() + &pem("PRIVATE KEY", &[2; 1200]), Refused::KeyType),
            (pem("CERTIFICATE", &[1; MAX_CHAIN + 1]) + &key, Refused::TooLong),
            (certificate.replace("-----END CERTIFICATE-----\n", "") + &key, Refused::NotPem),
            (certificate.replace("AQEB", "AQ?B") + &key, Refused::NotPem),
            (key + certificate.trim_end().trim_end_matches('-'), Refused::NotPem),
        ] {
            assert_eq!(taken(&text, 7), Err(why), "{text}");
        }
        assert_eq!(
            taken(&(pem("CERTIFICATE", &[1; MAX_CHAIN]) + &pem("PRIVATE KEY", &[2; 138])), 50).map(drop),
            Ok(())
        );
    }

    #[test]
    fn it_is_stored_whole_or_not_at_all_and_fits_its_slot() {
        type Slot = heatbus_store::journal::Journal<4096, 4096>;
        let one = Certificate::new(&[5; MAX_CHAIN], [6; KEY_BYTES]).unwrap();
        let mut buf = [0; Slot::MAX_PAYLOAD];
        let mut w = Writer::new(&mut buf).unwrap();
        one.encode(&mut w).unwrap();
        let payload = w.finish();
        assert_eq!(Certificate::from_payload(payload), one);
        let Stored::Entries(entries) = read(payload) else { panic!() };
        assert!(entries.into_iter().all(|e| Certificate::takes(e.tag, e.value)), "dropped once it is removed");
        // The chain alone, its key lost.
        assert_eq!(Certificate::from_payload(&payload[..payload.len() - 1]), Certificate::NONE);
        assert_eq!(Certificate::from_payload(&[]).get(), None);
        assert_eq!(Certificate::new(&[5; MAX_CHAIN + 1], [6; KEY_BYTES]), None);
        assert_eq!(format!("{one:?}"), "Certificate(3584 bytes)", "its key is never shown");
    }

    #[test]
    fn the_reason_names_the_longest_chain() {
        assert!(Refused::TooLong.reason().ends_with(&format!(" {MAX_CHAIN} bytes")));
    }

    #[test]
    fn the_names_that_do_not_fit_are_counted() {
        let served = Served::new(["heatbus.example.com", "192.0.2.7"].iter(), 7);
        assert_eq!((served.names.as_str(), served.more), ("heatbus.example.com 192.0.2.7", 0));
        let long = "x".repeat(120);
        let served = Served::new([long.as_str(), "heatbus.example.com", "a.bc"].iter(), 7);
        assert_eq!((served.names.as_str(), served.more), (format!("{long} a.bc").as_str(), 1));
    }
}
