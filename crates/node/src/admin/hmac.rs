//! HMAC-SHA-256 (RFC 2104) and PBKDF2 over it (RFC 8018), for the admin
//! page's sessions and its password ([`super::session`],
//! [`super::password`]; a proposal, 20.12.2026).
//!
//! Written here over the `sha2` this crate already takes, rather than
//! taking RustCrypto's `hmac` and `pbkdf2`, whose releases for this `sha2`
//! are not out: twenty lines, checked against the RFCs' test vectors.

use sha2::{Digest, Sha256};

/// SHA-256's block, in bytes.
const BLOCK: usize = 64;
/// An HMAC-SHA-256 tag's bytes.
pub const TAG_BYTES: usize = 32;

/// An HMAC-SHA-256 key, its inner and outer hashes started: each tag then
/// costs two compressions of its message and two of the hashes' ends.
#[derive(Clone)]
pub struct Hmac {
    inner: Sha256,
    outer: Sha256,
}

impl Hmac {
    /// The key `key`, of any length (a longer one than a block is hashed
    /// first, as RFC 2104 says).
    pub fn new(key: &[u8]) -> Hmac {
        let mut block = [0u8; BLOCK];
        if key.len() > BLOCK {
            block[..TAG_BYTES].copy_from_slice(&Sha256::digest(key));
        } else {
            block[..key.len()].copy_from_slice(key);
        }
        let pad = |byte: u8| {
            let mut hash = Sha256::new();
            hash.update(block.map(|b| b ^ byte));
            hash
        };
        Hmac { inner: pad(0x36), outer: pad(0x5C) }
    }

    /// The tag of the message made of `parts`, one after another.
    pub fn tag(&self, parts: &[&[u8]]) -> [u8; TAG_BYTES] {
        let mut inner = self.inner.clone();
        for part in parts {
            inner.update(part);
        }
        let mut outer = self.outer.clone();
        outer.update(inner.finalize());
        outer.finalize().into()
    }
}

/// PBKDF2-HMAC-SHA-256's first block of output: the 32 bytes of a key made
/// from `password` and `salt` in `iterations` rounds (at least 1).
pub fn pbkdf2(password: &[u8], salt: &[u8], iterations: u32) -> [u8; TAG_BYTES] {
    let prf = Hmac::new(password);
    let mut u = prf.tag(&[salt, &1u32.to_be_bytes()]);
    let mut out = u;
    for _ in 1..iterations {
        u = prf.tag(&[&u]);
        for (o, b) in out.iter_mut().zip(u) {
            *o ^= b;
        }
    }
    out
}

/// Whether `a` and `b` are equal, in a time that does not depend on where
/// they differ.
pub fn equal(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn hmac_gives_rfc_4231s_tags() {
        // Test cases 1, 2 and 6 (a key longer than a block).
        let tag = Hmac::new(&[0x0B; 20]).tag(&[b"Hi There"]);
        assert_eq!(tag.to_vec(), hex("b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"));
        let tag = Hmac::new(b"Jefe").tag(&[b"what do ya want ", b"for nothing?"]);
        assert_eq!(tag.to_vec(), hex("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"));
        let tag = Hmac::new(&[0xAA; 131]).tag(&[b"Test Using Larger Than Block-Size Key - Hash Key First"]);
        assert_eq!(tag.to_vec(), hex("60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"));
    }

    #[test]
    fn pbkdf2_gives_the_known_keys() {
        // RFC 7914 §11 (PBKDF2-HMAC-SHA-256, the first 32 bytes of its 64).
        let key = pbkdf2(b"passwd", b"salt", 1);
        assert_eq!(key.to_vec(), hex("55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc"));
        // The widely published vector for 4096 rounds.
        let key = pbkdf2(b"password", b"salt", 4096);
        assert_eq!(key.to_vec(), hex("c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a"));
    }

    #[test]
    fn equal_compares_whole_slices() {
        assert!(equal(b"abc", b"abc"));
        assert!(!equal(b"abc", b"abd"));
        assert!(!equal(b"abc", b"ab"));
    }
}
